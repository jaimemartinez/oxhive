// Spec: docs/engine-specs/arm-npcm-io.md
//! The card of 10 and 100 megabits of the chips of Nuvoton: a list of descriptors to send, and another one to receive.
//!
//! Its driver may look at everything as soon as it asks, so all that is to send is taken in that same call.
use crate::leaves::{AT_ONCE, Leaves, REST};
use crate::wire::{Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::sum::crc;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Emc>();

/// Its lines.
pub const SENT: u16 = 0;
pub const RECEIVED: u16 = 1;

/// The places of the registers that are plain, in words.
const FILTER: usize = 0;
const FIRST_SENT: usize = 0x88 / 4;
const FIRST_RECEIVED: usize = 0x8c / 4;
const MODE: usize = 0x90 / 4;
const PHY: usize = 0x98 / 4;
const LONGEST: usize = 0xa8 / 4;
const ALLOWED: usize = 0xac / 4;
const STATE: usize = 0xb0 / 4;
const STOPPED: usize = 0xb4 / 4;
/// What it is at: the descriptor and the buffer of what is sent, and of what is received.
const NOW: usize = 0xcc / 4;
const REGISTERS: usize = 0xdc / 4;
const NEW: [(usize, u32); 6] = [(FIRST_SENT, 0xffff_fffc), (FIRST_RECEIVED, 0xffff_fffc), (PHY, 0x90_0000), (0x9c / 4, 0x101), (LONGEST, 0x800), (0xb8 / 4, 0x7fff)];
/// Those that keep what is written, besides the ones that do something.
const KEEP: [usize; 6] = [FILTER, FIRST_SENT, FIRST_RECEIVED, 0x9c / 4, ALLOWED, 0xb8 / 4];

mod filter {
    pub const ONE: u32 = 1;
    pub const SEVERAL: u32 = 1 << 1;
    pub const ALL: u32 = 1 << 2;
    pub const OPPOSITE: u32 = 1 << 3;
    pub const COMPARE: u32 = 1 << 4;
}
mod mode {
    pub const RECEIVE: u32 = 1;
    pub const LONG: u32 = 1 << 1;
    pub const NO_CHECK: u32 = 1 << 5;
    pub const SEND: u32 = 1 << 8;
    pub const RESET: u32 = 1 << 24;
    /// What a reset by it keeps.
    pub const KEPT: u32 = 3 << 20;
}
mod state {
    pub const BAD_SENT: u32 = 1 << 24;
    pub const NONE_SENT: u32 = 1 << 23;
    pub const GONE: u32 = 1 << 18;
    pub const SENT: u32 = 1 << 16;
    pub const BAD_RECEIVED: u32 = 1 << 11;
    pub const NONE_RECEIVED: u32 = 1 << 10;
    pub const CAME: u32 = 1 << 9;
    pub const PAST: u32 = 1 << 8;
    pub const GOOD: u32 = 1 << 4;
    pub const LONG: u32 = 1 << 3;
    pub const RECEIVED: u32 = 1;
    pub const SUMS: u32 = SENT | RECEIVED;
}
/// The card has stopped one of the two.
const STOP: u32 = 1 << 11;
/// The longest that is no long one, with its check.
const NORMAL: usize = 1518;
const CHECK: usize = 4;

state! {
    pub struct EmcState: "npcm7xx-emc", version 1 {
        words: Vec<u32>,
        /// Whether the address is looked at, and which one.
        own: bool,
        mac: [u32; 2],
        /// It goes on until it finds a descriptor that is not of the card.
        sends: bool,
        receives: bool,
        wire: Wire,
        leaves: Leaves,
    }
}
pub struct Emc {
    mac: [u8; 6],
    s: EmcState,
}

fn new_state(mac: &[u8; 6], wire: Wire, leaves: Leaves) -> EmcState {
    let mut words = vec![0; REGISTERS];
    NEW.iter().for_each(|(n, value)| words[*n] = *value);
    let mac = [u32::from_be_bytes([mac[0], mac[1], mac[2], mac[3]]), u32::from_be_bytes([mac[4], mac[5], 0, 0])];
    EmcState { words, own: false, mac, sends: false, receives: false, wire, leaves }
}
/// Four words of a list.
fn descriptor(at: u32, cx: &mut Cx) -> Option<[u32; 4]> {
    let mut b = [0; 16];
    cx.memory().read(at.into(), &mut b).ok()?;
    let words = b.as_chunks::<4>().0;
    Some(std::array::from_fn(|n| u32::from_le_bytes(words[n])))
}

impl Emc {
    /// Something happened, and the sums follow.
    fn note(&mut self, what: u32) {
        let s = self.s.words[STATE] & !state::SUMS | what;
        let of = s & self.s.words[ALLOWED];
        let sent = of & (state::BAD_SENT | state::NONE_SENT | state::GONE) != 0;
        let received = of & (state::BAD_RECEIVED | state::NONE_RECEIVED | state::GOOD) != 0;
        self.s.words[STATE] = s | if sent { state::SENT } else { 0 } | if received { state::RECEIVED } else { 0 };
    }
    fn is_high(&self, sum: u32) -> bool {
        self.s.words[STATE] & self.s.words[ALLOWED] & sum != 0
    }

    /// Takes all that there is to send. Whether it has to go on later by itself.
    fn send(&mut self, cx: &mut Cx) -> bool {
        for _ in 0..AT_ONCE {
            if !self.s.sends || !self.s.leaves.has_room() {
                return false;
            }
            let at = self.s.words[NOW];
            let Some(d) = descriptor(at, cx) else {
                self.s.sends = false;
                self.note(state::BAD_SENT);
                return false;
            };
            if d[0] >> 31 == 0 {
                self.s.sends = false;
                self.note(state::NONE_SENT);
                return false;
            }
            self.s.words[NOW + 1] = d[1];
            let mut bytes = vec![0; (d[2] & 0xffff) as usize];
            let read = cx.memory().read(d[1].into(), &mut bytes).is_ok();
            let mut result = d[2] & 0xffff;
            if read {
                if d[0] & 1 != 0 && bytes.len() < 64 && !bytes.is_empty() {
                    bytes.resize(64, 0);
                }
                self.s.leaves.put(bytes);
                self.note(if d[0] & 4 != 0 { state::GONE } else { 0 });
                result |= 1 << 19;
            } else {
                self.note(state::BAD_SENT);
            }
            result |= u32::from(self.is_high(state::SENT)) << 16;
            let memory = cx.memory();
            if memory.store_u32(u64::from(at) + 8, result).is_err() || memory.store_u32(at.into(), d[0] & !(1 << 31)).is_err() {
                self.s.sends = false;
                self.note(state::BAD_SENT);
                return false;
            }
            self.s.words[NOW] = d[3] & !3;
        }
        self.s.sends
    }

    fn lets(&self, p: &[u8]) -> bool {
        let f = self.s.words[FILTER];
        let has = |bit| f & bit != 0;
        if p[..6] == [0xff; 6] {
            return has(filter::ALL | filter::OPPOSITE);
        }
        if p[0] & 1 != 0 {
            return has(filter::SEVERAL | filter::OPPOSITE);
        }
        let to = [u32::from_be_bytes([p[0], p[1], p[2], p[3]]), u32::from_be_bytes([p[4], p[5], 0, 0])];
        let mine = has(filter::COMPARE) && self.s.own && to == [self.s.mac[0], self.s.mac[1] & 0xffff_0000];
        has(filter::ONE) || mine != has(filter::OPPOSITE)
    }
    fn receive(&mut self, p: &[u8], cx: &mut Cx) {
        if p.len() < 14 {
            return;
        }
        let (whole, mode) = (p.len() + CHECK, self.s.words[MODE]);
        self.note(state::CAME);
        if !self.lets(p) {
            return;
        }
        if whole > self.s.words[LONGEST] as usize {
            return self.note(state::PAST);
        }
        if whole > NORMAL && mode & mode::LONG == 0 {
            return self.note(state::LONG);
        }
        let at = self.s.words[NOW + 2];
        let Some(d) = descriptor(at, cx) else {
            self.s.receives = false;
            return self.note(state::BAD_RECEIVED);
        };
        if d[0] >> 30 != 2 {
            self.s.receives = false;
            return self.note(state::NONE_RECEIVED);
        }
        self.s.words[NOW + 3] = d[1];
        let mut bytes = p.to_vec();
        if mode & mode::NO_CHECK == 0 {
            bytes.extend((!crc(p)).to_le_bytes());
        }
        if cx.memory().write(d[1].into(), &bytes).is_err() {
            return self.note(state::BAD_RECEIVED);
        }
        self.note(state::GOOD);
        let result = bytes.len() as u32 | 1 << 20 | u32::from(whole > NORMAL) << 19 | u32::from(self.is_high(state::RECEIVED)) << 16;
        if cx.memory().store_u32(at.into(), result).is_err() {
            self.s.receives = false;
            return self.note(state::BAD_RECEIVED);
        }
        self.s.words[NOW + 2] = d[3] & !3;
    }

    /// The end of every call.
    fn end(&mut self, cx: &mut Cx) {
        let more = self.send(cx);
        while self.s.receives && !self.s.wire.held.is_empty() {
            let p = self.s.wire.held.remove(0);
            self.receive(&p.bytes, cx);
        }
        self.s.leaves.go(&mut self.s.wire, cx);
        self.s.wire.listen(self.s.receives, Takes::default(), cx);
        let rest = cx.now().after(REST);
        cx.wake(0, more.then_some(rest));
        cx.set(SENT, self.is_high(state::SENT));
        cx.set(RECEIVED, self.is_high(state::RECEIVED));
    }

    fn set_mode(&mut self, value: u32) {
        if value & mode::RESET != 0 {
            let (wire, leaves) = (std::mem::take(&mut self.s.wire), std::mem::take(&mut self.s.leaves));
            self.s = new_state(&self.mac, wire, leaves);
            self.s.words[MODE] = value & mode::KEPT;
            return;
        }
        let old = std::mem::replace(&mut self.s.words[MODE], value);
        if old & !value & (mode::SEND | mode::RECEIVE) != 0 {
            self.s.words[STOPPED] |= STOP;
        }
        if value & !old & mode::SEND != 0 {
            self.s.words[NOW] = self.s.words[FIRST_SENT] & !3;
        }
        if value & !old & mode::RECEIVE != 0 {
            self.s.words[NOW + 2] = self.s.words[FIRST_RECEIVED] & !3;
        }
        self.s.sends &= value & mode::SEND != 0;
        self.s.receives = value & mode::RECEIVE != 0;
    }
}

impl Device for Emc {
    const NAME: &'static str = "npcm7xx-emc";
    type Setup = [u8; 6];
    type State = EmcState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Emc { mac, s: new_state(&mac, Wire::default(), Leaves::default()) })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("npcm7xx-emc", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: SENT, count: 2 }] }
    }
    fn state(&mut self) -> &mut EmcState {
        &mut self.s
    }
    fn check(&self, s: &EmcState) -> Result<(), Refused> {
        s.wire.check()?;
        s.leaves.check()?;
        let on = |bit| s.words.get(MODE).is_some_and(|m| m & bit != 0);
        let good = s.words.len() == REGISTERS && (!s.sends || on(mode::SEND)) && (!s.receives || on(mode::RECEIVE));
        if good { Ok(()) } else { Err(Refused::new("npcm7xx-emc: that is not a state of this card")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.s.wire.resume(cx);
        self.end(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = new_state(&self.mac, wire, Leaves::default());
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.s.wire.answered(ask, answer, cx);
        self.end(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.end(cx);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match place.at {
            4 => self.s.own.into(),
            8 => self.s.mac[0].into(),
            0xc => self.s.mac[1].into(),
            at => self.s.words.get(at as usize / 4).copied().unwrap_or(0).into(),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (n, value) = ((place.at / 4) as usize, value as u32);
        match n {
            1 => self.s.own = value & 1 != 0,
            2 => self.s.mac[0] = value,
            3 => self.s.mac[1] = value & 0xffff_0000,
            MODE => self.set_mode(value),
            // There is nobody at the other side: it is done at once.
            PHY => self.s.words[PHY] = value & !(1 << 17),
            0x28 => self.s.sends = self.s.words[MODE] & mode::SEND != 0,
            0x29 => self.s.receives = self.s.words[MODE] & mode::RECEIVE != 0,
            LONGEST => self.s.words[LONGEST] = value & 0xffff,
            STATE => {
                self.s.words[STATE] &= !value;
                self.note(0);
            }
            STOPPED => self.s.words[STOPPED] &= !(value & STOP),
            _ if KEEP.contains(&n) => {
                self.s.words[n] = value;
                self.note(0);
            }
            _ => {}
        }
        self.end(cx);
    }
}
