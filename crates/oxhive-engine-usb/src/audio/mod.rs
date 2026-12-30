// From: hw/usb/dev-audio.c
// Public: Universal Serial Bus Device Class Definition for Audio Devices 1.0, USB-IF, March 1998
//
// Release 10.0.16 of QEMU. It says: "written by H. Peter Anvin and Gerd Hoffmann, lousely based on usb net device code".
//
// Copyright (c) 2006 Thomas Sailer
// Copyright (c) 2008 Andrzej Zaborowski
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
//! A sound card, of version 1 of the class of audio: 48000 frames in a second, with two sides, or also with six and with eight (`multi`).
//!
//! The guest gives a packet each millisecond. Each one has its moment, after that of the one before, and they go out several at a time. What the guest gives too soon has no room, as in one with a buffer of so many bytes.
use crate::describe::{Config, Description, End, Face, Shown, serial};
use crate::gadget::{Asked, Gadget, Reply, Usb, Wire, len};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Form, Kind, Ns, Opt, Options, Order, Refused, Reset, Sound, Tell, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Audio>();
pub type Audio = Usb<Card>;

/// One side in a packet: 48 samples of two bytes.
const SIDE: u32 = 96;
const PACKET: Ns = Ns(1_000_000);
/// So many go out together.
const TOGETHER: usize = 8;
/// How many the buffer has if nobody says otherwise.
const USUAL: u32 = 32;
/// More than a second of the widest.
const MOST: u32 = 1 << 20;
/// How many sides has each alternative of its interface.
const SIDES: [u8; 4] = [0, 2, 6, 8];
/// The volume at which it begins: 0 dB.
const BEGINS: u8 = 240;

state! {
    pub struct CardState: "usb-audio", version 1 {
        mute: bool,
        /// Of each side, up to 255.
        loud: [u8; 8],
        /// When the next packet is heard. What there was before is over if that has passed.
        next: Ns,
        /// What waits for others to go out with them. Its end is `next`.
        gathered: Vec<u8>,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub multi: bool,
    /// In bytes. With 0, as many as [`USUAL`] packets.
    pub buffer: u32,
    serial: Option<String>,
    place: Option<String>,
}
pub struct Card {
    setup: Setup,
    s: CardState,
}

fn new_state() -> CardState {
    CardState { mute: false, loud: [BEGINS; 8], next: Ns(0), gathered: vec![] }
}

impl Card {
    /// How many packets the guest may be ahead.
    fn room(&self, sides: u8) -> u64 {
        match self.setup.buffer / (SIDE * u32::from(sides)) {
            0 if self.setup.buffer == 0 => USUAL.into(),
            n => n.into(),
        }
    }
    /// If no more come, what waits goes out a little before it has to be heard.
    fn wait(&self, cx: &mut Wire<'_, '_>) {
        cx.wake(0, Some(Ns(self.s.next.0.saturating_sub(4 * PACKET.0))));
    }
    /// What waits goes out.
    fn flush(&mut self, sides: u8, cx: &mut Wire<'_, '_>) {
        cx.wake(0, None);
        if self.s.gathered.is_empty() || sides == 0 {
            return self.s.gathered.clear();
        }
        let packets = self.s.gathered.len() as u64 / u64::from(SIDE * u32::from(sides));
        let at = Ns(self.s.next.0.saturating_sub(packets * PACKET.0));
        let mut bytes = std::mem::take(&mut self.s.gathered);
        let whole = |v: u8| u16::from(v) * Sound::WHOLE / 255;
        let mut loud = [whole(self.s.loud[0]), whole(self.s.loud[1])];
        if self.s.mute {
            loud = [0; 2];
        } else if sides > 2 {
            // There are only two volumes outside: each side has its own here.
            loud = [Sound::WHOLE; 2];
            for frame in bytes.chunks_exact_mut(2 * usize::from(sides)) {
                for (s, v) in frame.as_chunks_mut::<2>().0.iter_mut().zip(self.s.loud) {
                    *s = ((i32::from(i16::from_le_bytes(*s)) * i32::from(v) / 255) as i16).to_le_bytes();
                }
            }
        }
        cx.tell(Tell::Sound(Sound { voice: 0, at, rate: 48000, sides, form: Form::S16(Order::Little), loud, bytes: bytes.into() }));
    }
    fn sides(cx: &Wire<'_, '_>) -> u8 {
        if cx.config() == 0 { 0 } else { SIDES.get(usize::from(cx.alternate(1))).copied().unwrap_or(0) }
    }
    /// Silence.
    fn stops(&mut self, cx: &mut Wire<'_, '_>) {
        cx.wake(0, None);
        self.s.gathered.clear();
        self.s.next = Ns(0);
    }
}

/// The two that are asked for, of the volume of a side: from 0x8000 to 0x0800, in parts of 256 of a dB.
fn as_decibels(v: u8) -> u16 {
    ((u32::from(v) * 0x8800 + 127) / 255 + 0x8000) as u16
}
fn from_decibels(v: u16) -> u8 {
    ((u32::from(v.wrapping_sub(0x8000)) * 255 + 0x4400) / 0x8800).min(255) as u8
}

impl Gadget for Card {
    const NAME: &'static str = "usb-audio";
    type Setup = Setup;
    type State = CardState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "multi", kind: "yes", about: "also with six sides and with eight (off)" },
        Opt { name: "buffer", kind: "number", about: "how many bytes the guest may be ahead (32 packets)" },
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let buffer = o.fitting("buffer")?.unwrap_or(0);
        let multi = o.yes("multi")?.unwrap_or(false);
        // With less than a packet nothing would ever be heard.
        let least = SIDE * if multi { 8 } else { 2 };
        if buffer != 0 && !(least..=MOST).contains(&buffer) {
            return Err(Refused::new(format!("buffer={buffer}: it is from {least} to {MOST} bytes")));
        }
        Ok(Setup { multi, buffer, serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Card { setup, s: new_state() })
    }

    fn about(&self) -> Description {
        // What enters it, with the places of its sides; its volumes, that of all of them only silences; and the loudspeakers.
        let (sides, places, volumes) = if self.setup.multi { (8, [0x3f, 6], 8) } else { (2, [3, 0], 2) };
        let mut unit = vec![9 + 2 * volumes, 0x24, 6, 2, 1, 2, 1, 0];
        for _ in 1..=volumes {
            unit.extend([2, 0]);
        }
        unit.push(7);
        let input = [12, 0x24, 2, 1, 1, 1, 0, sides, places[0], places[1], 0, 6];
        let output = [9, 0x24, 3, 3, 1, 3, 0, 2, 8];
        let all = (9 + input.len() + unit.len() + output.len()) as u8;
        let head = [9, 0x24, 1, 0, 1, all, 0, 1, 1];
        let control = Face { class: [1, 1, 0], name: 5, more: [&head[..], &input, &unit, &output].concat(), ..Face::default() };
        let off = Face { number: 1, class: [1, 2, 0], name: 9, ..Face::default() };
        let stream = |alternate: u8| {
            let sides = SIDES[usize::from(alternate)];
            let end = End { address: 1, attributes: 13, packet: SIDE as u16 * u16::from(sides), interval: 1, audio: Some([0, 0]), more: vec![7, 0x25, 1, 0, 0, 0, 0], ..End::default() };
            Face { alternate, name: 10, more: vec![7, 0x24, 1, 1, 0, 1, 0, 11, 0x24, 2, 1, sides, 2, 16, 1, 0x80, 0xbb, 0], ends: vec![end], ..off.clone() }
        };
        let mut faces = vec![control, off.clone(), stream(1)];
        if self.setup.multi {
            faces.extend([stream(2), stream(3)]);
        }
        let shown = Shown { usb: 0x100, class: [0; 3], packet: 64, configs: vec![Config { value: 1, name: 4, attributes: 0xc0, power: 50, faces }] };
        let its = serial("1", &self.setup.serial, &self.setup.place);
        let names = ["QEMU", "QEMU USB Audio", &its, "Audio Configuration", "Audio Device", "Audio Output Pipe", "Audio Output Volume Control", "Audio Output Terminal", "Audio Output - Disabled", "Audio Output - 48 kHz Stereo"];
        Description { vendor: 0x46f4, product: 2, release: 0, names: [1, 2, 3], speeds: [None, Some(shown), None, None], strings: (1..).zip(names.map(Into::into)).collect(), microsoft: None }
    }
    fn state(&mut self) -> &mut CardState {
        &mut self.s
    }
    fn check(&self, s: &CardState) -> Result<(), Refused> {
        // Which of its alternatives is in use is not seen here: when it goes out only whole frames do.
        if s.gathered.len() > TOGETHER * SIDE as usize * 8 || !s.gathered.len().is_multiple_of(2 * SIDE as usize) {
            return Err(Refused::new("it has more sound than it gathers"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        let sides = Self::sides(cx);
        let whole = sides != 0 && self.s.gathered.len().is_multiple_of(SIDE as usize * usize::from(sides));
        if !whole {
            self.s.gathered.clear();
        }
        if !self.s.gathered.is_empty() {
            self.wait(cx);
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        cx.wake(0, None);
        self.s = new_state();
    }
    /// The volumes stay.
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.stops(cx);
    }
    fn chosen(&mut self, face: Option<u8>, cx: &mut Wire<'_, '_>) {
        if face != Some(0) {
            self.stops(cx);
        }
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        const MUTE: u8 = 1;
        const VOLUME: u8 = 2;
        const UNIT: u16 = 0x200;
        let [side, control] = r.value.to_le_bytes();
        // The first one is that of all together, and it has no volume.
        let side = usize::from(side.wrapping_sub(1));
        if r.index != UNIT {
            return Reply::Stall;
        }
        let volume = control == VOLUME && side < if self.setup.multi { 8 } else { 2 };
        match r.what {
            0xa181 if control == MUTE => data.push(self.s.mute.into()),
            0xa181 if volume => data.extend(as_decibels(self.s.loud[side]).to_le_bytes()),
            0xa182 if volume => data.extend([1, 0x80]),
            0xa183 if volume => data.extend([0, 8]),
            0xa184 if volume => data.extend([0x88, 0]),
            0x2101 if control == MUTE || volume => {
                // What was given before is heard as it was.
                self.flush(Self::sides(cx), cx);
                match data[..] {
                    [b, ..] if control == MUTE => self.s.mute = b & 1 != 0,
                    [low, high, ..] => self.s.loud[side] = from_decibels(u16::from_le_bytes([low, high])),
                    _ => return Reply::Stall,
                }
            }
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }

    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        let sides = Self::sides(cx);
        if p.packet.way != Way::Out || p.packet.end != 1 || sides == 0 {
            return Reply::Stall;
        }
        let size = SIDE as usize * usize::from(sides);
        // One of another size is not heard, as in the original.
        if len(p.pieces) != size as u64 {
            return Reply::Done(0);
        }
        let now = cx.now();
        let room = self.room(sides);
        if self.s.next <= now || self.s.next.0 - now.0 > room * PACKET.0 {
            // It begins, or the guest was late: it starts again as far ahead as what is gathered needs.
            self.flush(sides, cx);
            self.s.next = now.after(PACKET.0 * (room / 2).clamp(1, 2 * TOGETHER as u64));
        }
        if self.s.next.0 - now.0 >= room * PACKET.0 {
            return Reply::Done(0);
        }
        let from = self.s.gathered.len();
        self.s.gathered.resize(from + size, 0);
        if cx.take(p.pieces, 0, &mut self.s.gathered[from..]).is_err() {
            self.s.gathered.truncate(from);
            return Reply::Failed;
        }
        if from == 0 {
            self.wait(cx);
        }
        self.s.next = self.s.next.after(PACKET.0);
        // With little room it cannot wait for others.
        if self.s.gathered.len() >= size * TOGETHER.min((room / 4).max(1) as usize) {
            self.flush(sides, cx);
        }
        Reply::Done(size as u32)
    }
    fn due(&mut self, _: u16, cx: &mut Wire<'_, '_>) {
        self.flush(Self::sides(cx), cx);
    }
}
