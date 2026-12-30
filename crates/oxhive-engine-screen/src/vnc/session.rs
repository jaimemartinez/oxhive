// From: ui/vnc.c
// From: ui/vnc.h
// From: ui/vnc-auth-vencrypt.c
// From: ui/vnc-clipboard.c
// Public: RFC 6143
//
// Release 10.0.16 of QEMU.
//
// QEMU VNC display driver
//
// Copyright (C) 2006 Anthony Liguori
// Copyright (C) 2006 Fabrice Bellard
// Copyright (C) 2009 Red Hat, Inc
// Copyright (C) 2021 Gerd Hoffmann
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What is spoken with one client, from its first byte on. It asks for nothing and waits for nobody: [`Session::give`] takes what came, [`Session::next`] says what has to be done because of it, one thing each time, and
//! what has to be sent is put in `out`.
//!
//! **Nothing that a client does fills the memory.** Only one message waits here at a time, and it is not kept before its length is known to be allowed; until somebody has said who they are the longest one has 16 bytes. A new
//! picture is made only when almost all of the one before has gone, and is cut where it is long enough: what is missing stays pending. Whoever makes us answer without reading the answers is closed.
use super::encode::{Encoder, Encoding};
use super::head;
use super::pixels::PixelFormat;
use crate::surface::{Changed, Rect, Surface};
use des::Des;
use des::cipher::{BlockCipherEncrypt, KeyInit};
use flate2::{Decompress, FlushDecompress, Status};
use std::fmt;
use std::io::Write;
use subtle::ConstantTimeEq;

/// While so much waits to be sent, there is no other picture.
const WAITS: usize = 1 << 20;
/// A picture ends after so much, and goes on with the next one.
const PICTURE: usize = 8 << 20;
/// Who has so much waiting is not reading.
const TOO_MUCH: usize = 2 * PICTURE + WAITS;
/// The longest text that comes from its clipboard.
const TEXT: usize = 1 << 20;
/// How many rows has a rectangle at the most, and how many rectangles there are before they are joined.
const ROWS: usize = 128;
const RECTANGLES: usize = 2000;

/// How somebody says who they are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Auth {
    None,
    /// The password of VNC.
    Password,
    /// First TLS (VeNCrypt), with certificates or without them, and inside it a password or nothing.
    Tls { certificates: bool, password: bool },
}

impl Auth {
    /// Its number, and that inside VeNCrypt.
    fn numbers(self) -> (u8, u32) {
        match self {
            Auth::None => (1, 0),
            Auth::Password => (2, 0),
            Auth::Tls { certificates: false, password } => (19, 257 + u32::from(password)),
            Auth::Tls { certificates: true, password } => (19, 260 + u32::from(password)),
        }
    }
}

/// Why it is closed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Closed(pub &'static str);

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// How a client wants its sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sound {
    /// 0 to 5: of 8, 16 and 32 bits, each without sign and with it.
    pub format: u8,
    pub channels: u8,
    pub frequency: u32,
}

/// What a client asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    /// TLS begins now, with nothing read before it. It goes on with [`Session::secured`].
    Secure,
    /// It answers for its password: [`Session::answered`].
    Answer([u8; 16]),
    /// It comes in, and wants to be alone or not: [`Session::enter`].
    Enter { shared: bool },
    /// The name of a key in X, and its number in a PC if the client knows it.
    Key { sym: u32, code: Option<u32>, down: bool },
    /// Where the pointer is, or how much it moved if it does not have a place, and its buttons, each one a bit: left, middle, right, wheel up and wheel down.
    Pointer { buttons: u8, x: i32, y: i32 },
    /// The text of its clipboard.
    Text(Vec<u8>),
    /// It has a text, that it gives if it is asked for with [`Session::ask_text`].
    HasText,
    /// It wants our text: [`Session::send_text`].
    WantsText,
    TurnOff,
    Reset,
    /// It wants a screen of that size: [`Session::sized`].
    Size { width: u16, height: u16 },
    Sound(bool),
    SoundFormat(Sound),
}

/// The picture of the pointer, with its points as 0xAARRGGBB.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Cursor {
    pub width: u16,
    pub height: u16,
    pub hot: (u16, u16),
    pub points: Vec<u32>,
}

/// What a server lets its clients do.
#[derive(Clone, Copy, Default, Debug)]
pub struct Lets {
    /// Pictures that lose something.
    pub lossy: bool,
    /// Turning the machine off.
    pub power: bool,
    pub sound: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Version,
    Method,
    TlsVersion,
    TlsMethod,
    /// Somebody else has to say something before it goes on.
    Waits,
    Response,
    Init,
    Speaks,
}

/// What a client understands.
#[derive(Clone, Copy, Default)]
struct Knows {
    size: bool,
    sizes: bool,
    place: bool,
    cursor: bool,
    alpha: bool,
    leds: bool,
    power: bool,
    text: bool,
    sound: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wants {
    Nothing,
    /// What changed, when something does.
    Changes,
    /// An answer now.
    Now,
}

pub struct Session {
    auth: Auth,
    lets: Lets,
    challenge: [u8; 16],
    step: Step,
    minor: u8,
    came: Vec<u8>,
    /// What waits to be sent. Whoever sends it takes it from its beginning.
    pub out: Vec<u8>,
    knows: Knows,
    encoder: Encoder,
    /// The size that it believes that the screen has.
    size: (u16, u16),
    /// What changed that it has not been told.
    pending: Changed,
    wants: Wants,
    leds: Option<u8>,
    /// Whether the pointer has a place in the screen, and what it was told.
    place: bool,
    place_told: Option<bool>,
    last: Option<(i32, i32)>,
}

impl Session {
    /// `challenge` has to be new and unknown to everybody.
    pub fn new(auth: Auth, lets: Lets, challenge: [u8; 16]) -> Session {
        Session {
            auth,
            lets,
            challenge,
            step: Step::Version,
            minor: 0,
            came: Vec::new(),
            out: b"RFB 003.008\n".to_vec(),
            knows: Knows::default(),
            encoder: Encoder::default(),
            size: (0, 0),
            pending: Changed::default(),
            wants: Wants::Nothing,
            leds: None,
            place: false,
            place_told: None,
            last: None,
        }
    }
    /// It is inside: it said who it is and sees the screen.
    pub fn is_in(&self) -> bool {
        self.step == Step::Speaks
    }
    /// Whether it waits for a picture and there is room for it: only then is it worth looking at the screen.
    pub fn wants_picture(&self) -> bool {
        self.is_in() && self.wants != Wants::Nothing && self.out.len() < WAITS
    }
    /// What came from it. After it, `next` has to be asked until it has nothing.
    pub fn give(&mut self, bytes: &[u8]) {
        self.came.extend_from_slice(bytes);
    }
    /// How much came that has not been looked at. Before TLS there can be nothing.
    pub fn waits(&self) -> usize {
        self.came.len()
    }

    /// The next thing that it asks for. After an error only what is in `out` is sent, if it can be, and it is closed.
    pub fn next(&mut self) -> Result<Option<Act>, Closed> {
        loop {
            if self.out.len() > TOO_MUCH {
                return Err(Closed("it does not read what it asks for"));
            }
            let Some(need) = self.length()? else { return Ok(None) };
            if self.came.len() < need {
                return Ok(None);
            }
            let rest = self.came.split_off(need);
            let message = std::mem::replace(&mut self.came, rest);
            if let Some(act) = self.hear(&message)? {
                return Ok(Some(act));
            }
        }
    }
    /// How long the message is that begins what came; more than what there is while it cannot be known. Nothing if it is not its turn.
    fn length(&self) -> Result<Option<usize>, Closed> {
        let b = &self.came;
        Ok(Some(match self.step {
            Step::Version => 12,
            Step::Method | Step::Init => 1,
            Step::TlsVersion => 2,
            Step::TlsMethod => 4,
            Step::Response => 16,
            Step::Waits => return Ok(None),
            Step::Speaks => match *b.as_slice() {
                [] => return Ok(None),
                [0, ..] => 20,
                [2, _, high, low, ..] => 4 + 4 * usize::from(u16::from_be_bytes([high, low])),
                [2, ..] => 4,
                [3, ..] => 10,
                [4, ..] => 8,
                [5, ..] => 6,
                [6, _, _, _, a, b, c, d, ..] => match i32::from_be_bytes([a, b, c, d]).unsigned_abs() as usize {
                    n if n > TEXT => return Err(Closed("its text is longer than 1 MiB")),
                    n => 8 + n,
                },
                [6, ..] => 8,
                [250, ..] if self.knows.power => 4,
                [250, ..] => return Err(Closed("it turns the machine off without being allowed")),
                [251, _, _, _, _, _, screens, ..] => 8 + 16 * usize::from(screens),
                [251, ..] => 8,
                [255] => 2,
                [255, 0, ..] => 12,
                [255, 1, ..] if !self.knows.sound => return Err(Closed("it asks for sound without being allowed")),
                [255, 1, 0, 2, ..] => 10,
                [255, 1, ..] => 4,
                _ => return Err(Closed("a message that is not known")),
            },
        }))
    }

    /// A whole message.
    fn hear(&mut self, m: &[u8]) -> Result<Option<Act>, Closed> {
        let u16_at = |n: usize| u16::from_be_bytes([m[n], m[n + 1]]);
        let u32_at = |n: usize| u32::from_be_bytes([m[n], m[n + 1], m[n + 2], m[n + 3]]);
        match self.step {
            Step::Waits => {}
            Step::Version => self.version(m)?,
            Step::Method if m[0] != self.auth.numbers().0 => return Err(self.refuse("it chooses another way to say who it is")),
            Step::Method => self.begin(self.auth),
            Step::TlsVersion if m != [0, 2] => {
                self.out.push(1);
                return Err(Closed("another version of VeNCrypt"));
            }
            Step::TlsVersion => {
                self.out.extend([0, 1]);
                self.out.extend(self.auth.numbers().1.to_be_bytes());
                self.step = Step::TlsMethod;
            }
            Step::TlsMethod if u32_at(0) != self.auth.numbers().1 => {
                self.out.push(0);
                return Err(Closed("it chooses another way of VeNCrypt"));
            }
            Step::TlsMethod if !self.came.is_empty() => return Err(Closed("it speaks before it is its turn")),
            Step::TlsMethod => {
                self.out.push(1);
                self.step = Step::Waits;
                return Ok(Some(Act::Secure));
            }
            Step::Response => {
                self.step = Step::Waits;
                return Ok(Some(Act::Answer(m.try_into().unwrap_or_default())));
            }
            Step::Init => {
                self.step = Step::Waits;
                return Ok(Some(Act::Enter { shared: m[0] != 0 }));
            }
            Step::Speaks => match m[0] {
                0 => {
                    let format: [u8; 16] = m[4..20].try_into().unwrap_or_default();
                    self.encoder.format = PixelFormat::of(&format).map_err(|_| Closed("points of a kind that is not there"))?;
                    if format[3] == 0 {
                        self.table();
                    }
                }
                2 => self.encodings(m[4..].as_chunks().0.iter().map(|e| i32::from_be_bytes(*e))),
                3 if m[1] == 0 => {
                    self.wants = Wants::Now;
                    self.pending.add(Rect { x: u16_at(2).into(), y: u16_at(4).into(), width: u16_at(6).into(), height: u16_at(8).into() });
                    if self.knows.sizes {
                        self.say_sizes(0, 0);
                    }
                }
                3 if self.wants == Wants::Nothing => self.wants = Wants::Changes,
                3 => {}
                4 => return Ok(Some(Act::Key { sym: u32_at(4), code: None, down: m[1] != 0 })),
                5 => return Ok(Some(self.pointer(m[1], u16_at(2).into(), u16_at(4).into()))),
                6 if m[4] & 0x80 != 0 => return self.other_text(&m[8..]),
                6 => return Ok(Some(Act::Text(m[8..].to_vec()))),
                250 => match (m[2], m[3]) {
                    (1, 2) => return Ok(Some(Act::TurnOff)),
                    (1, 4) => return Ok(Some(Act::Reset)),
                    (1, _) => self.out.extend([250, 0, 1, 0]),
                    _ => return Err(Closed("another version of xvp")),
                },
                251 => return Ok(Some(Act::Size { width: u16_at(2), height: u16_at(4) })),
                // Only these two of 255 have a length.
                _ if m[1] == 0 => return Ok(Some(Act::Key { sym: u32_at(4), code: Some(u32_at(8)), down: u16_at(2) != 0 })),
                _ => match u16_at(2) {
                    n @ (0 | 1) => return Ok(Some(Act::Sound(n == 0))),
                    2 if m[4] < 6 && matches!(m[5], 1 | 2) && (1..=48000).contains(&u32_at(6)) => return Ok(Some(Act::SoundFormat(Sound { format: m[4], channels: m[5], frequency: u32_at(6) }))),
                    _ => return Err(Closed("a sound that is not there")),
                },
            },
        }
        Ok(None)
    }

    // ------------------------------------------------------------ who it is

    fn version(&mut self, m: &[u8]) -> Result<(), Closed> {
        let number = |b: &[u8]| b.iter().try_fold(0, |n, b| b.is_ascii_digit().then(|| n * 10 + u32::from(b - b'0')));
        let (Some(major), Some(minor), true) = (number(&m[4..7]), number(&m[8..11]), m.starts_with(b"RFB ") && m[7] == b'.' && m[11] == b'\n') else {
            return Err(Closed("it does not speak VNC"));
        };
        self.minor = match (major, minor) {
            // Some say 4 or 5, and mean 3.
            (3, 3..=5) => 3,
            (3, 7) => 7,
            (3, 8) => 8,
            _ => {
                self.out.extend([0; 4]);
                return Err(Closed("a version that is not there"));
            }
        };
        let number = self.auth.numbers().0;
        if self.minor > 3 {
            self.out.extend([1, number]);
            self.step = Step::Method;
            return Ok(());
        }
        if matches!(self.auth, Auth::Tls { .. }) {
            self.out.extend([0; 4]);
            return Err(Closed("its version has no TLS"));
        }
        self.out.extend(u32::from(number).to_be_bytes());
        self.begin(self.auth);
        Ok(())
    }
    fn begin(&mut self, auth: Auth) {
        self.step = match auth {
            Auth::None => {
                // Inside TLS it is told always, and else only since the version 8.
                if self.minor >= 8 || self.auth != Auth::None {
                    self.out.extend([0; 4]);
                }
                Step::Init
            }
            Auth::Password => {
                self.out.extend(self.challenge);
                Step::Response
            }
            Auth::Tls { .. } => {
                self.out.extend([0, 2]);
                Step::TlsVersion
            }
        };
    }
    /// After [`Act::Secure`]: everything goes by TLS now.
    pub fn secured(&mut self) {
        if let Auth::Tls { password, .. } = self.auth {
            self.begin(if password { Auth::Password } else { Auth::None });
        }
    }
    /// Whether that is what the password answers. It takes as long whatever is wrong.
    pub fn is_right(&self, response: &[u8; 16], password: &[u8]) -> bool {
        answer(&self.challenge, password).ct_eq(response).into()
    }
    /// After [`Act::Answer`].
    pub fn answered(&mut self, right: bool) -> Result<(), Closed> {
        if !right {
            return Err(self.refuse("its password is not right"));
        }
        self.out.extend([0; 4]);
        self.step = Step::Init;
        Ok(())
    }
    fn refuse(&mut self, why: &'static str) -> Closed {
        const TOLD: &[u8] = b"Authentication failed";
        self.out.extend(1u32.to_be_bytes());
        if self.minor >= 8 {
            self.out.extend((TOLD.len() as u32).to_be_bytes());
            self.out.extend(TOLD);
        }
        Closed(why)
    }
    /// After [`Act::Enter`], if it may.
    pub fn enter(&mut self, screen: &Surface, name: &str) {
        self.size = size(screen);
        self.pending = Changed::whole(screen.width(), screen.height());
        self.out.extend(self.size.0.to_be_bytes());
        self.out.extend(self.size.1.to_be_bytes());
        self.out.extend(PixelFormat::OURS.to_bytes());
        self.out.extend((name.len() as u32).to_be_bytes());
        self.out.extend(name.as_bytes());
        self.step = Step::Speaks;
    }

    // ------------------------------------------------------------ what it understands

    fn encodings(&mut self, all: impl DoubleEndedIterator<Item = i32>) {
        let mut knows = Knows::default();
        let (mut keys, mut level, mut quality, mut has_zrle) = (false, 9, None, false);
        let mut chosen = Encoding::Raw;
        // The first ones are those that it likes most.
        for e in all.rev() {
            match e {
                0 => chosen = Encoding::Raw,
                5 => chosen = Encoding::Hextile,
                // The other one has less to send.
                6 if !has_zrle => chosen = Encoding::Zlib,
                7 => chosen = Encoding::Tight,
                16 => (chosen, has_zrle) = (Encoding::Zrle, true),
                -260 => chosen = Encoding::TightPng,
                -223 => knows.size = true,
                -308 => knows.sizes = true,
                -257 => knows.place = true,
                -239 => knows.cursor = true,
                -314 => knows.alpha = true,
                -258 => keys = true,
                -259 => knows.sound = self.lets.sound,
                -261 => knows.leds = true,
                -309 => knows.power = self.lets.power,
                CLIPBOARD => knows.text = true,
                -256..=-247 => level = (e + 256) as u32,
                -32..=-23 => quality = Some((e + 32) as u8).filter(|_| self.lets.lossy),
                _ => {}
            }
        }
        self.knows = knows;
        (self.encoder.encoding, self.encoder.quality) = (chosen, quality);
        self.encoder.set_level(level);
        // Each one is told once, however many times it was asked for.
        let whole = [0, 0, self.size.0, self.size.1];
        if keys {
            self.say(whole, -258);
        }
        if knows.sound {
            self.say(whole, -259);
        }
        if knows.power {
            self.out.extend([250, 0, 1, 1]);
        }
        if knows.text {
            self.text_flags(&[CAPS | REQUEST | NOTIFY | PROVIDE | OF_TEXT, 0]);
        }
        self.place_told = None;
        self.set_place(self.place);
        if let Some(leds) = self.leds.take() {
            self.set_leds(leds);
        }
    }
    /// A rectangle that has no picture, and says something else.
    fn say(&mut self, at: [u16; 4], what: i32) {
        self.out.extend([0, 0, 0, 1]);
        head(&mut self.out, at, what);
    }
    fn table(&mut self) {
        self.out.extend([1, 0, 0, 0, 1, 0]);
        for n in 0..256 {
            PixelFormat::TABLE.colour(n).iter().for_each(|c| self.out.extend(c.to_be_bytes()));
        }
    }
    fn say_sizes(&mut self, who: u16, how: u16) {
        let (w, h) = self.size;
        self.say([who, how, w, h], -308);
        self.out.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        self.out.extend(w.to_be_bytes());
        self.out.extend(h.to_be_bytes());
        self.out.extend([0; 4]);
    }
    /// After [`Act::Size`]: whether the card was asked for it. The new size comes by itself.
    pub fn sized(&mut self, asked: bool) {
        if self.knows.sizes {
            self.say_sizes(1, if asked { 4 } else { 3 });
        }
    }
    /// Which lamps of the keyboard are on: 1 is of the scroll, 2 of the numbers and 4 of the capitals.
    pub fn set_leds(&mut self, leds: u8) {
        if self.leds != Some(leds) {
            self.leds = Some(leds);
            if self.knows.leds {
                self.say([0, 0, 1, 1], -261);
                self.out.push(leds);
            }
        }
    }
    /// Whether it knows the lamps, and then its keys already count with them.
    pub fn knows_leds(&self) -> bool {
        self.knows.leds
    }
    /// Whether the machine has a pointer that goes to a place, or only one that moves.
    pub fn set_place(&mut self, place: bool) {
        self.place = place;
        if self.knows.place && self.place_told != Some(place) {
            self.place_told = Some(place);
            self.say([place.into(), 0, self.size.0, self.size.1], -257);
        }
    }
    fn pointer(&mut self, buttons: u8, x: i32, y: i32) -> Act {
        let (x, y) = match self.last.replace((x, y)) {
            _ if self.place => (x, y),
            _ if self.knows.place => (x - 0x7fff, y - 0x7fff),
            Some(last) => (x - last.0, y - last.1),
            None => (0, 0),
        };
        Act::Pointer { buttons, x, y }
    }
    pub fn set_cursor(&mut self, c: &Cursor) {
        let (w, h) = (usize::from(c.width), usize::from(c.height));
        if c.points.len() != w * h || !self.is_in() {
            return;
        }
        let at = [c.hot.0, c.hot.1, c.width, c.height];
        if self.knows.alpha {
            self.say(at, -314);
            // Its points go raw.
            self.out.extend([0; 4]);
            // Red, green, blue and how much is seen, with the colours already less for it.
            for p in &c.points {
                let [a, r, g, b] = p.to_be_bytes();
                let less = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
                self.out.extend([less(r), less(g), less(b), a]);
            }
        } else if self.knows.cursor {
            self.say(at, -239);
            let format = self.encoder.format;
            c.points.iter().for_each(|p| format.put(format.value(*p), &mut self.out));
            for eight in c.points.chunks(w.max(1)).flat_map(|row| row.chunks(8)) {
                self.out.push(eight.iter().enumerate().fold(0, |all, (n, p)| all | u8::from(p >> 31 != 0) << (7 - n)));
            }
        }
    }

    // ------------------------------------------------------------ the picture

    /// The screen changed there.
    pub fn changed(&mut self, what: &Changed) {
        self.pending.and(what);
    }
    /// Puts in `out` what it does not have yet, if it waits for it.
    pub fn picture(&mut self, screen: &Surface) {
        if !self.wants_picture() {
            return;
        }
        if self.pending.size() != (screen.width(), screen.height()) {
            self.pending = Changed::whole(screen.width(), screen.height());
        }
        if size(screen) != self.size && (self.knows.size || self.knows.sizes) {
            self.size = size(screen);
            if self.knows.sizes { self.say_sizes(0, 0) } else { self.say([0, 0, self.size.0, self.size.1], -223) }
            // This is an answer, and it asks again.
            self.wants = Wants::Nothing;
            return;
        }
        if self.wants == Wants::Changes && self.pending.is_empty() {
            return;
        }
        // Whoever does not know that the size changes sees what fits in the one that it had.
        let (w, h) = (usize::from(self.size.0), usize::from(self.size.1));
        let fits = |r: Rect| (r.x < w && r.y < h).then(|| Rect { width: r.width.min(w - r.x), height: r.height.min(h - r.y), ..r });
        let pending = std::mem::replace(&mut self.pending, Changed::none(screen.width(), screen.height()));
        let mut left = pending.few(ROWS, RECTANGLES).into_iter().filter_map(fits);
        let at = self.out.len();
        self.out.extend([0; 4]);
        let mut n = 0;
        for r in left.by_ref() {
            n += self.encoder.put(screen, r, &mut self.out);
            if self.out.len() - at > PICTURE || n > 40000 {
                break;
            }
        }
        left.for_each(|r| self.pending.add(r));
        self.out[at + 2..at + 4].copy_from_slice(&(n as u16).to_be_bytes());
        self.wants = Wants::Nothing;
    }

    // ------------------------------------------------------------ sound and text

    /// It begins (true) or ends.
    pub fn sound_is(&mut self, on: bool) {
        self.out.extend([255, 1, 0, on.into()]);
    }
    /// What does not fit is lost: a sound that comes late is worth nothing.
    pub fn sound(&mut self, bytes: &[u8]) {
        if self.out.len() + bytes.len() < WAITS {
            self.out.extend([255, 1, 0, 2]);
            self.out.extend((bytes.len() as u32).to_be_bytes());
            self.out.extend(bytes);
        }
    }
    fn text_flags(&mut self, all: &[u32]) {
        self.out.extend([3, 0, 0, 0]);
        self.out.extend((-4 * all.len() as i32).to_be_bytes());
        all.iter().for_each(|w| self.out.extend(w.to_be_bytes()));
    }
    /// Those whose length is less than nothing.
    fn other_text(&mut self, m: &[u8]) -> Result<Option<Act>, Closed> {
        let Some((flags, zipped)) = m.split_first_chunk::<4>() else { return Err(Closed("a text without its kind")) };
        if !self.knows.text {
            return Err(Closed("a text of a kind that it did not say"));
        }
        let flags = u32::from_be_bytes(*flags);
        let is = |what: u32| flags & what != 0 && flags & OF_TEXT != 0;
        Ok(match () {
            () if flags & CAPS != 0 => None,
            () if is(NOTIFY) => Some(Act::HasText),
            () if is(PROVIDE) => Some(Act::Text(unzip(zipped)?)),
            () if is(REQUEST | PEEK) => Some(Act::WantsText),
            () => None,
        })
    }
    /// Asks for the text that it said that it has.
    pub fn ask_text(&mut self) {
        if self.knows.text {
            self.text_flags(&[REQUEST | OF_TEXT]);
        }
    }
    /// Says that there is one.
    pub fn has_text(&mut self) {
        if self.knows.text {
            self.text_flags(&[NOTIFY | OF_TEXT]);
        }
    }
    pub fn send_text(&mut self, text: &[u8]) {
        if !self.knows.text || text.len() > TEXT {
            return;
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        // Nothing that is written in memory fails.
        let _ = z.write_all(&(text.len() as u32).to_be_bytes()).and_then(|()| z.write_all(text));
        let Ok(zipped) = z.finish() else { return };
        self.out.extend([3, 0, 0, 0]);
        self.out.extend((-4 - zipped.len() as i32).to_be_bytes());
        self.out.extend((PROVIDE | OF_TEXT).to_be_bytes());
        self.out.extend(zipped);
    }
}

/// What a password answers to a challenge: DES, with the bits of each letter the other way around.
pub(super) fn answer(challenge: &[u8; 16], password: &[u8]) -> [u8; 16] {
    let mut key = [0u8; 8];
    key.iter_mut().zip(password).for_each(|(k, p)| *k = p.reverse_bits());
    let des = Des::new(&key.into());
    let mut out = *challenge;
    for half in out.as_chunks_mut::<8>().0 {
        let mut block = (*half).into();
        des.encrypt_block(&mut block);
        half.copy_from_slice(&block);
    }
    out
}

/// The number of the clipboard that says what it has: 0xc0a1e5ce.
const CLIPBOARD: i32 = -0x3f5e_1a32;
const OF_TEXT: u32 = 1;
const CAPS: u32 = 1 << 24;
const REQUEST: u32 = 1 << 25;
const PEEK: u32 = 1 << 26;
const NOTIFY: u32 = 1 << 27;
const PROVIDE: u32 = 1 << 28;

/// The text inside of what was compressed: its length and it. No more than is allowed is ever made, whatever it says.
fn unzip(zipped: &[u8]) -> Result<Vec<u8>, Closed> {
    const BAD: Closed = Closed("a text that is not well compressed");
    const MOST: usize = TEXT + 4;
    let mut all = Vec::with_capacity((zipped.len() * 4).clamp(64, MOST));
    let mut z = Decompress::new(true);
    loop {
        let (from, before) = (z.total_in() as usize, all.len());
        let end = z.decompress_vec(&zipped[from..], &mut all, FlushDecompress::Sync).map_err(|_| BAD)?;
        if end == Status::StreamEnd || (all.len() == before && z.total_in() as usize == from) {
            break;
        }
        if all.len() == all.capacity() {
            if all.len() >= MOST {
                return Err(Closed("its text is longer than 1 MiB"));
            }
            all.reserve_exact(all.len().min(MOST - all.len()));
        }
    }
    let (n, text) = all.split_first_chunk::<4>().ok_or(BAD)?;
    text.get(..u32::from_be_bytes(*n) as usize).map(<[u8]>::to_vec).ok_or(BAD)
}

/// The size of a screen, as it can be told.
fn size(of: &Surface) -> (u16, u16) {
    (of.width().min(65535) as u16, of.height().min(65535) as u16)
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
