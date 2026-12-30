// Spec: docs/engine-specs/arm-npcm-io.md
// Public: Synopsys DesignWare Ethernet MAC 3.x, as the manuals of the chips that have one tell it
//! The gigabit card of the chips of Nuvoton, that is one of Synopsys with descriptors of the plain kind, and its PHY.
use crate::leaves::{AT_ONCE, Leaves, REST};
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::heads::Heads;
use oxhive_engine_net::sum::{self, crc};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Gmac>();

/// The registers, by words.
const CONTROL: usize = 0;
const PHY_ADDRESS: usize = 0x10 / 4;
const PHY_DATA: usize = 0x14 / 4;
const BUS: usize = 0x1000 / 4;
const ASK_SEND: usize = 0x1004 / 4;
const ASK_RECEIVE: usize = 0x1008 / 4;
const FIRST_RECEIVED: usize = 0x100c / 4;
const FIRST_SENT: usize = 0x1010 / 4;
const STATE: usize = 0x1014 / 4;
const MODE: usize = 0x1018 / 4;
const ALLOWED: usize = 0x101c / 4;
const NOW_SENT: usize = 0x1048 / 4;
const NOW_RECEIVED: usize = 0x104c / 4;
const REGISTERS: usize = 0x1060 / 4;
const NEW: [(usize, u32); 13] = [
    (0x20 / 4, 0x1032),
    (0x34 / 4, 0x03e8_0000),
    (0x40 / 4, 0x8000_ffff),
    (0x44 / 4, u32::MAX),
    (0x48 / 4, 0xffff),
    (0x4c / 4, u32::MAX),
    (0x50 / 4, 0xffff),
    (0x54 / 4, u32::MAX),
    (0x58 / 4, 0xffff),
    (0x5c / 4, u32::MAX),
    (0x700 / 4, 0x2000),
    (BUS, 0x2_0100),
    (0x1058 / 4, 0x100d_4f37),
];
/// Whether what is written there is lost.
fn is_only_read(n: usize) -> bool {
    matches!(4 * n, 0x20 | 0x38 | 0xd8 | 0x708 | 0x70c | 0x1020 | 0x1048..=0x1058)
}

mod state {
    pub const SENT: u32 = 1;
    pub const NONE_SENT: u32 = 1 << 2;
    /// What is to be sent cannot be.
    pub const LOST: u32 = 1 << 5;
    pub const CAME: u32 = 1 << 6;
    pub const NONE_RECEIVED: u32 = 1 << 7;
    pub const BUS: u32 = 1 << 13;
    pub const BAD: u32 = 1 << 15;
    pub const GOOD: u32 = 1 << 16;
    pub const OF_GOOD: u32 = 1 | 1 << 2 | 1 << 6 | 1 << 14;
    pub const OF_BAD: u32 = 1 << 1 | 1 << 3 | 1 << 4 | 1 << 5 | 7 << 7 | 1 << 10 | 1 << 13;
    pub const CLEARS: u32 = 0x1_e7ff;
    /// What each side is at.
    pub const RECEIVES: u32 = 17;
    pub const SENDS: u32 = 20;
}
mod step {
    pub const STOPPED: u32 = 0;
    pub const WAITS_FRAME: u32 = 3;
    pub const RECEIVE_NONE: u32 = 4;
    pub const SEND_NONE: u32 = 6;
}
const SEND: u32 = 1 << 13;
const RECEIVE: u32 = 1 << 1;
const EMPTY: u32 = 1 << 24;
/// Of `CONTROL`.
const LISTENS: u32 = 1 << 2;

/// Of the first word of a descriptor.
const OWNED: u32 = 1 << 31;
const CUT: u32 = 1 << 14;
const FIRST: u32 = 1 << 9;
const LAST: u32 = 1 << 8;
const KNOWN: u32 = 1 << 5;
/// Of the second one.
const QUIET: u32 = 1 << 31;
const TELLS: u32 = 1 << 31;
const LAST_PIECE: u32 = 1 << 30;
const FIRST_PIECE: u32 = 1 << 29;
const END: u32 = 1 << 25;
const CHAINED: u32 = 1 << 24;

/// The longest that it sends.
const LONGEST: usize = 16 << 10;
/// How many registers a PHY has, and how many of them there could be.
const EACH: usize = 32;
const PHYS: usize = 32;
const PHY: [(usize, u16); 11] = [(0, 0x1140), (1, 0x790d), (2, 0x362), (3, 0x5e6a), (4, 0x1e1), (5, 0x45e1), (6, 0x65), (7, 0x2001), (9, 0x200), (10, 0x800), (15, 0x3000)];
/// Of its register 1.
const PHY_JOINED: u16 = 1 << 2;
const PHY_AGREED: u16 = 1 << 5;

state! {
    pub struct GmacState: "npcm-gmac", version 1 {
        words: Vec<u32>,
        phys: Vec<u16>,
        /// The guest has given no more to send, or no place more.
        sends: bool,
        receives: bool,
        /// The pieces of the one that is being put together, which of its sums are to be put, and whether it is too long.
        pieces: Vec<u8>,
        sums: u8,
        lost: bool,
        wire: Wire,
        leaves: Leaves,
    }
}
pub struct Gmac(GmacState);

fn new_words() -> Vec<u32> {
    let mut words = vec![0; REGISTERS];
    NEW.iter().for_each(|(n, value)| words[*n] = *value);
    words
}
fn new_state(wire: Wire) -> GmacState {
    let mut phys = vec![0; PHYS * EACH];
    PHY.iter().for_each(|(n, value)| phys[*n] = *value);
    GmacState { words: new_words(), phys, sends: false, receives: false, pieces: Vec::new(), sums: 0, lost: false, wire, leaves: Leaves::default() }
}

struct Descriptor([u32; 4]);
impl Descriptor {
    fn read(at: u32, cx: &mut Cx) -> Option<Descriptor> {
        let mut b = [0; 16];
        cx.memory().read(at.into(), &mut b).ok()?;
        let words = b.as_chunks::<4>().0;
        Some(Descriptor(std::array::from_fn(|n| u32::from_le_bytes(words[n]))))
    }
    fn is_owned(&self) -> bool {
        self.0[0] & OWNED != 0
    }
    /// The one or two buffers: where, and how long.
    fn buffers(&self) -> [(u32, usize); 2] {
        let size = |shift: u32| (self.0[1] >> shift & 0x7ff) as usize;
        [(self.0[2], size(0)), (self.0[3], if self.0[1] & CHAINED != 0 { 0 } else { size(11) })]
    }
    fn next(&self, at: u32, first: u32) -> u32 {
        if self.0[1] & CHAINED != 0 {
            self.0[3]
        } else if self.0[1] & END != 0 {
            first
        } else {
            at.wrapping_add(16)
        }
    }
}

impl Gmac {
    fn note(&mut self, what: u32) {
        let s = self.0.words[STATE] | what;
        let of = s & self.0.words[ALLOWED];
        self.0.words[STATE] = s | if of & state::OF_GOOD != 0 { state::GOOD } else { 0 } | if of & state::OF_BAD != 0 { state::BAD } else { 0 };
    }
    fn at_step(&mut self, side: u32, step: u32) {
        let s = &mut self.0.words[STATE];
        *s = *s & !(7 << side) | step << side;
    }
    fn is_high(&self) -> bool {
        self.0.words[STATE] & self.0.words[ALLOWED] & (state::GOOD | state::BAD) != 0
    }
    /// Where one of the two sides is.
    fn now(&self, now: usize, first: usize) -> u32 {
        Some(self.0.words[now]).filter(|at| *at != 0).unwrap_or(self.0.words[first]) & !3
    }

    fn stop_sending(&mut self, why: u32) -> bool {
        self.0.sends = false;
        self.at_step(state::SENDS, if why == state::BUS { step::STOPPED } else { step::SEND_NONE });
        self.note(why);
        false
    }
    /// Takes all that there is to send. Whether it has to go on later by itself.
    fn send(&mut self, cx: &mut Cx) -> bool {
        for _ in 0..AT_ONCE {
            if !self.0.sends || !self.0.leaves.has_room() {
                return false;
            }
            let at = self.now(NOW_SENT, FIRST_SENT);
            let Some(d) = Descriptor::read(at, cx) else { return self.stop_sending(state::BUS) };
            if !d.is_owned() {
                self.0.words[NOW_SENT] = at;
                return self.stop_sending(state::NONE_SENT);
            }
            if d.0[1] & FIRST_PIECE != 0 {
                (self.0.pieces, self.0.lost) = (Vec::new(), false);
                self.0.sums = (d.0[1] >> 27 & 3) as u8;
            }
            for (from, len) in d.buffers() {
                let old = self.0.pieces.len();
                if self.0.lost || old + len > LONGEST {
                    (self.0.pieces, self.0.lost) = (Vec::new(), true);
                } else if len > 0 {
                    self.0.pieces.resize(old + len, 0);
                    if cx.memory().read(from.into(), &mut self.0.pieces[old..]).is_err() {
                        return self.stop_sending(state::BUS);
                    }
                }
            }
            if cx.memory().store_u32(at.into(), d.0[0] & !OWNED).is_err() {
                return self.stop_sending(state::BUS);
            }
            self.0.words[NOW_SENT] = d.next(at, self.0.words[FIRST_SENT]) & !3;
            if d.0[1] & LAST_PIECE != 0 {
                let mut whole = std::mem::take(&mut self.0.pieces);
                if std::mem::take(&mut self.0.lost) {
                    self.note(state::LOST);
                } else {
                    if let Some(ip) = Some(self.0.sums).filter(|s| *s != 0).and_then(|_| Heads::of(&whole).ip) {
                        sum::put_v4(&mut whole, &ip);
                        if self.0.sums > 1 {
                            sum::put_carried(&mut whole, &ip);
                        }
                    }
                    self.0.leaves.put(whole);
                }
                if d.0[1] & TELLS != 0 {
                    self.note(state::SENT);
                }
            }
        }
        self.0.sends
    }

    fn stop_receiving(&mut self, why: u32) {
        self.0.receives = false;
        self.at_step(state::RECEIVES, if why == state::BUS { step::STOPPED } else { step::RECEIVE_NONE });
        self.note(why);
    }
    /// Whether the first one that waits could be given, or is lost: with no place for it, it waits.
    fn receive(&mut self, p: &[u8], cx: &mut Cx) -> bool {
        let mut at = self.now(NOW_RECEIVED, FIRST_RECEIVED);
        let Some(mut d) = Descriptor::read(at, cx) else {
            self.stop_receiving(state::BUS);
            return false;
        };
        if !d.is_owned() {
            self.0.words[NOW_RECEIVED] = at;
            self.stop_receiving(state::NONE_RECEIVED);
            return false;
        }
        let whole = [p, &(!crc(p)).to_le_bytes()].concat();
        // One that says its length has it where others have their kind.
        let known = p.get(12..14).is_some_and(|k| u16::from_be_bytes([k[0], k[1]]) >= 0x600);
        let mut done = 0;
        for n in 0..AT_ONCE {
            for (to, len) in d.buffers() {
                let len = len.min(whole.len() - done);
                if cx.memory().write(to.into(), &whole[done..done + len]).is_err() {
                    self.stop_receiving(state::BUS);
                    return true;
                }
                done += len;
            }
            let next = d.next(at, self.0.words[FIRST_RECEIVED]) & !3;
            let after = if done < whole.len() && n + 1 < AT_ONCE { Descriptor::read(next, cx).filter(|d| next != at && d.is_owned()) } else { None };
            let first = if n == 0 { FIRST } else { 0 };
            let last = match (&after, done < whole.len()) {
                (Some(_), _) => 0,
                (None, true) => LAST | CUT,
                (None, false) => LAST | if known { KNOWN } else { 0 },
            };
            if cx.memory().store_u32(at.into(), (done as u32) << 16 | first | last).is_err() {
                self.stop_receiving(state::BUS);
                return true;
            }
            self.0.words[NOW_RECEIVED] = next;
            let Some(after) = after else {
                if done < whole.len() {
                    self.stop_receiving(state::NONE_RECEIVED);
                } else if d.0[1] & QUIET == 0 {
                    self.note(state::CAME);
                }
                return true;
            };
            (at, d) = (next, after);
        }
        true
    }

    fn end(&mut self, cx: &mut Cx) {
        let more = self.send(cx);
        while self.0.receives && !self.0.wire.held.is_empty() {
            let p = self.0.wire.held[0].bytes.clone();
            if self.receive(&p, cx) {
                self.0.wire.held.remove(0);
            }
        }
        self.0.leaves.go(&mut self.0.wire, cx);
        self.0.wire.listen(self.0.receives, Takes::default(), cx);
        let rest = cx.now().after(REST);
        cx.wake(0, more.then_some(rest));
        cx.set(0, self.is_high());
    }
    /// The guest asks to go on, or changes who works.
    fn go(&mut self, sending: bool, receiving: bool) {
        let (mode, listens) = (self.0.words[MODE], self.0.words[CONTROL] & LISTENS != 0);
        if mode & SEND == 0 {
            self.0.sends = false;
            self.at_step(state::SENDS, step::STOPPED);
        } else if sending {
            self.0.sends = true;
        }
        if mode & RECEIVE == 0 || !listens {
            self.0.receives = false;
            self.at_step(state::RECEIVES, step::STOPPED);
        } else if receiving {
            self.0.receives = true;
            self.at_step(state::RECEIVES, step::WAITS_FRAME);
        }
    }

    /// An order for a PHY, that is done at once.
    fn phy(&mut self, value: u32) {
        self.0.words[PHY_ADDRESS] = value & !1;
        if value & 1 == 0 {
            return;
        }
        let (phy, n) = ((value >> 11 & 0x1f) as usize, (value >> 6 & 0x1f) as usize);
        let its = &mut self.0.phys[EACH * phy..][..EACH];
        if value & 2 == 0 {
            self.0.words[PHY_DATA] = its[n].into();
            return;
        }
        let data = self.0.words[PHY_DATA] as u16;
        its[n] = data;
        if n == 0 {
            its[0] = data & !(1 << 15 | 1 << 9);
            if data & 1 << 12 != 0 && its[1] & PHY_AGREED == 0 {
                its[1] |= PHY_AGREED;
                its[5] = 0;
            }
        }
    }
    fn cable(&mut self, up: bool) {
        let s = &mut self.0.phys[1];
        *s = if up { *s | PHY_JOINED | PHY_AGREED } else { *s & !(PHY_JOINED | PHY_AGREED) };
    }
}

impl Device for Gmac {
    const NAME: &'static str = "npcm-gmac";
    type Setup = [u8; 6];
    type State = GmacState;

    /// The guest is who writes it in the card, from what its board says.
    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(_: [u8; 6]) -> Result<Self, Refused> {
        Ok(Gmac(new_state(Wire::default())))
    }
    fn shape(&self) -> Shape {
        let area = Area::new("npcm-gmac", 0x2000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut GmacState {
        &mut self.0
    }
    fn check(&self, s: &GmacState) -> Result<(), Refused> {
        s.wire.check()?;
        s.leaves.check()?;
        let good = s.words.len() == REGISTERS && s.phys.len() == PHYS * EACH && s.pieces.len() <= LONGEST && s.sums < 4;
        if good { Ok(()) } else { Err(Refused::new("npcm-gmac: that is not a state of this card")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.0.wire.resume(cx);
        self.end(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        let mut wire = std::mem::take(&mut self.0.wire);
        wire.reset(cx);
        self.0 = new_state(wire);
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if let News::Cable(up) = self.0.wire.answered(ask, answer, cx) {
            self.cable(up);
        }
        self.end(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.end(cx);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.0.words.get(place.at as usize / 4).copied().unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (n, value) = ((place.at / 4) as usize, value as u32);
        match n {
            _ if is_only_read(n) || n >= REGISTERS => {}
            PHY_ADDRESS => self.phy(value),
            BUS if value & 1 != 0 => {
                // The card but not its PHY, nor what it has already said that is gone.
                self.0 = GmacState { words: new_words(), phys: std::mem::take(&mut self.0.phys), wire: std::mem::take(&mut self.0.wire), leaves: std::mem::take(&mut self.0.leaves), ..new_state(Wire::default()) };
            }
            ASK_SEND => self.go(true, false),
            ASK_RECEIVE => self.go(false, true),
            STATE => {
                self.0.words[STATE] &= !(value & state::CLEARS);
                self.note(0);
            }
            FIRST_RECEIVED | FIRST_SENT => {
                self.0.words[n] = value;
                self.0.words[if n == FIRST_SENT { NOW_SENT } else { NOW_RECEIVED }] = 0;
            }
            _ => {
                self.0.words[n] = if n == MODE { value & !EMPTY } else { value };
                match n {
                    MODE => self.go(true, true),
                    CONTROL => self.go(false, true),
                    ALLOWED => self.note(0),
                    _ => {}
                }
            }
        }
        self.end(cx);
    }
}
