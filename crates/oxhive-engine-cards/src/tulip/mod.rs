// Public: Intel, "21143 PCI/CardBus 10/100Mb/s Ethernet LAN Controller Hardware Reference Manual"; Digital, "21X4 Serial ROM Format", version 4
// Spec: docs/engine-specs/tulip.md
//! The DEC 21143, which is in the machines of HP with PA-RISC.
//!
//! A packet that does not fit in what the guest has given waits, and is not cut. Groups are also filtered by a table, and what the guest writes in its PHY is of this card only.
use crate::eeprom::Writable;
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::sum;
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};
use std::sync::Arc;

mod mii;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Tulip>>();

state! {
    pub struct TulipState: "tulip", version 1 {
        csr: [u32; 16],
        serial: Writable,
        words: [u16; 64],
        mii: mii::Mii,
        /// The last packet of setup: addresses, or a table and an address. Each word of 32 bits has two bytes.
        filters: [u16; 48],
        /// How it filters: bits 0, 2 and 4 of the mode.
        how: u8,
        /// The next descriptor of each way.
        receive_at: u32,
        send_at: u32,
        /// It has not found yet one that is not its own.
        more: bool,
        /// The beginning of the packet that goes out, and that it does not fit.
        packet: Vec<u8>,
        too_long: bool,
        wire: Wire,
        /// When it goes on with a list that was too long for one time, and when it looks if there is room again.
        goes_on: Option<Ns>,
        looks: Option<Ns>,
        /// The guest knows that there is no room.
        told: bool,
    }
}

pub struct Tulip {
    mac: [u8; 6],
    s: TulipState,
    writes: Later,
    /// The descriptors that this call gives back: until its end the memory says still that they are of the card.
    taken: Vec<u32>,
}

#[rustfmt::skip]
mod names {
    pub const SENT: u32 = 1 << 0;
    pub const NONE_TO_SEND: u32 = 1 << 2;
    pub const CAME: u32 = 1 << 6;
    pub const NO_ROOM: u32 = 1 << 7;
    pub const ABNORMAL: u32 = 1 << 15;
    pub const NORMAL: u32 = 1 << 16;
    /// Causes that the first sum has, and all of them.
    pub const NORMALS: u32 = 1 << 0 | 1 << 2 | 1 << 6 | 1 << 11 | 1 << 14;
    pub const CAUSES: u32 = 0x7fff;
    pub const WAITS: u32 = 3 << 17;
    pub const SUSPENDED: u32 = 6 << 20;

    /// Bits of the mode.
    pub const RECEIVES: u32 = 1 << 1;
    pub const INVERSE: u32 = 1 << 4;
    pub const EVERYTHING: u32 = 1 << 6 | 1 << 30;
    pub const ALL_GROUPS: u32 = 1 << 7;
    pub const LOOP: u32 = 3 << 10;
    pub const SENDS: u32 = 1 << 13;
    pub const BY_TABLE: u32 = 1 << 0;
    pub const ONLY_TABLE: u32 = 1 << 2;

    /// Of the first word of a descriptor.
    pub const OURS: u32 = 1 << 31;
    /// Of the second one.
    pub const TELL: u32 = 1 << 31;
    pub const LAST: u32 = 1 << 30;
    pub const FIRST: u32 = 1 << 29;
    pub const INVERTS: u32 = 1 << 28;
    pub const SETUP: u32 = 1 << 27;
    pub const END: u32 = 1 << 25;
    pub const CHAINED: u32 = 1 << 24;
    pub const TABLE: u32 = 1 << 22;
}
use names::*;

const AT_A_TIME: u32 = 64;
const REST: u64 = 50_000;
/// With packets that wait it looks so often at the memory of the guest, that says nothing when it gives room.
const LOOKS: u64 = 1_000_000;
const LONGEST: usize = 2048;
/// More descriptors than these for one packet are for none.
const MOST: usize = 128;

struct Descriptor {
    at: u32,
    /// The second word.
    how: u32,
    first: u32,
    second: u32,
}
impl Descriptor {
    /// Its two buffers.
    fn parts(&self) -> [(u64, usize); 2] {
        let len = |shift: u32| (self.how >> shift & 0x7ff) as usize;
        // Of a chained one the second address is that of the next one.
        [(self.first.into(), len(0)), (self.second.into(), if self.how & CHAINED != 0 { 0 } else { len(11) })]
    }
}

impl Tulip {
    fn begin(mac: &[u8; 6], wire: Wire) -> TulipState {
        let mut s = TulipState {
            csr: [0; 16],
            serial: Writable::default(),
            words: words(mac),
            mii: mii::Mii::default(),
            filters: [0; 48],
            how: 0,
            receive_at: 0,
            send_at: 0,
            more: false,
            packet: Vec::new(),
            too_long: false,
            wire,
            goes_on: None,
            looks: None,
            told: false,
        };
        first(&mut s.csr);
        s
    }
    /// The guest wants its registers as at the beginning.
    fn restart(&mut self, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        first(&mut s.csr);
        s.wire.forget_sent(cx);
        s.wire.held.clear();
        s.packet.clear();
        (s.how, s.more, s.too_long, s.goes_on, s.looks, s.told) = (0, false, false, None, None, false);
    }

    /// At the beginning of each call.
    fn first(&mut self) {
        self.writes.begin();
        self.taken.clear();
    }
    fn mode(&self) -> u32 {
        self.s.csr[6] | u32::from(self.s.how)
    }
    /// A word of a descriptor, in the order that the guest wants.
    fn turned(&self, v: u32) -> u32 {
        if self.s.csr[0] & 1 << 20 != 0 { v.swap_bytes() } else { v }
    }
    /// The descriptor there, if it is of the card.
    fn load(&self, at: u32, memory: &Memory) -> Option<Descriptor> {
        // First whose it is, and then the rest.
        let state = memory.load_u32(at.into()).ok()?;
        if self.turned(state) & OURS == 0 {
            return None;
        }
        let mut b = [0; 12];
        memory.read(u64::from(at) + 4, &mut b).ok()?;
        let word = |n: usize| self.turned(u32::from_le_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]));
        Some(Descriptor { at, how: word(0), first: word(4), second: word(8) })
    }
    fn after(&self, d: &Descriptor, base: u32) -> u32 {
        if d.how & END != 0 {
            base
        } else if d.how & CHAINED != 0 {
            d.second & !3
        } else {
            d.at.wrapping_add(16 + (self.s.csr[0] >> 2 & 31) * 4)
        }
    }

    /// Goes through what the guest gave to go out, until one has to be waited for or it has been long enough.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        let mut left = AT_A_TIME;
        while self.s.more && self.s.csr[6] & SENDS != 0 && self.s.goes_on.is_none() && !self.s.wire.is_sending() {
            if left == 0 || self.taken.contains(&self.s.send_at) {
                self.s.goes_on = Some(cx.now().after(REST));
                return;
            }
            left -= 1;
            let Ok(memory) = cx.memory() else { return };
            let Some(d) = self.load(self.s.send_at, memory) else {
                self.s.more = false;
                self.s.csr[5] |= NONE_TO_SEND | SUSPENDED;
                return;
            };
            self.s.csr[5] &= !(7 << 20);
            self.s.send_at = self.after(&d, self.s.csr[4]);
            let parts = d.parts();
            let state = if d.how & SETUP != 0 {
                self.set_filters(&d, memory);
                0x7fff_ffff
            } else {
                if d.how & FIRST != 0 {
                    self.s.packet.clear();
                    self.s.too_long = false;
                }
                for (at, len) in parts {
                    let had = self.s.packet.len();
                    self.s.too_long |= had + len > LONGEST;
                    if !self.s.too_long {
                        self.s.packet.resize(had + len, 0);
                        self.s.too_long = memory.read(at, &mut self.s.packet[had..]).is_err();
                    }
                }
                if self.s.too_long {
                    // An error, and that it ran out of bytes.
                    0x8002
                } else if parts.iter().all(|p| p.1 == 0) {
                    0x7fff_ffff
                } else {
                    0
                }
            };
            self.writes.long(d.at.into(), self.turned(state));
            self.taken.push(d.at);
            if d.how & TELL != 0 {
                self.s.csr[5] |= SENT;
            }
            if d.how & (LAST | SETUP) == LAST {
                let packet = std::mem::take(&mut self.s.packet);
                if !std::mem::take(&mut self.s.too_long) && packet.len() >= 14 {
                    let packet = Packet { bytes: packet.into(), work: Work::default() };
                    if self.s.csr[6] & LOOP == 0 {
                        self.s.wire.send(packet, cx);
                    } else if self.s.csr[6] & RECEIVES != 0 {
                        // Without room it is lost: there is no cable where it could wait.
                        self.receive(&packet, cx);
                    }
                }
            }
        }
    }
    fn set_filters(&mut self, d: &Descriptor, memory: &Memory) {
        let mut b = [0; 192];
        if d.how & 0x7ff != 192 || memory.read(d.first.into(), &mut b).is_err() {
            return;
        }
        for (f, w) in self.s.filters.iter_mut().zip(b.as_chunks::<4>().0) {
            *f = u16::from_le_bytes([w[0], w[1]]);
        }
        self.s.how = match (d.how & INVERTS != 0, d.how & TABLE != 0) {
            (false, false) => 0,
            (false, true) => BY_TABLE,
            (true, false) => INVERSE,
            (true, true) => BY_TABLE | ONLY_TABLE,
        } as u8;
    }

    /// Whether a packet is for it, and what is said of why.
    fn is_for_us(&self, p: &[u8]) -> Option<u32> {
        let (mode, to) = (self.mode(), &p[..6]);
        let is = |n: usize| self.s.filters[n..n + 3].iter().zip(to.as_chunks::<2>().0).all(|(f, a)| *f == u16::from_le_bytes(*a));
        let grouped = to[0] & 1 != 0;
        let known = if mode & BY_TABLE != 0 {
            let n = sum::crc(to) as usize & 511;
            // A single address is looked for in the table only if there is nothing else.
            if grouped || mode & ONLY_TABLE != 0 { self.s.filters[n >> 4] >> (n & 15) & 1 == 1 } else { is(39) }
        } else {
            (0..16).any(|n| is(3 * n)) != (mode & INVERSE != 0)
        };
        if *to == [0xff; 6] || known {
            Some(0)
        } else if grouped && mode & ALL_GROUPS != 0 {
            Some(1 << 10)
        } else {
            (mode & EVERYTHING != 0).then_some(1 << 30)
        }
    }
    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        self.s.looks = None;
        if self.s.wire.held.is_empty() || self.s.csr[6] & RECEIVES == 0 || cx.memory().is_err() {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
        if !self.s.wire.held.is_empty() {
            // What this call has given back is seen in the next one.
            let full = self.taken.is_empty();
            if full && !self.s.told {
                self.s.told = true;
                self.s.csr[5] |= NO_ROOM;
            }
            self.s.looks = Some(cx.now().after(if full { LOOKS } else { REST }));
        }
    }
    /// False if there is no room for it now.
    fn receive(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) -> bool {
        let p = &packet.bytes;
        if !(14..=2044).contains(&p.len()) {
            return true;
        }
        let Some(why) = self.is_for_us(p) else { return true };
        let Ok(memory) = cx.memory() else { return false };
        let bytes: Arc<[u8]> = [&p[..], &(!sum::crc(p)).to_le_bytes()].concat().into();
        // All the room first: nothing is touched if it is not enough.
        let (mut at, mut room, mut all) = (self.s.receive_at, 0, Vec::new());
        while room < bytes.len() {
            if self.taken.len() >= MOST || self.taken.contains(&at) {
                return false;
            }
            let Some(d) = self.load(at, memory) else {
                return false;
            };
            at = self.after(&d, self.s.csr[3]);
            room += d.parts().iter().map(|p| p.1).sum::<usize>();
            all.push(d);
            if room < bytes.len() && (at == self.s.receive_at || all.len() == MOST) {
                // The whole ring is not enough, nor will it ever be.
                return true;
            }
        }
        self.s.receive_at = at;
        let mut from = 0;
        for (to, len) in all.iter().flat_map(Descriptor::parts) {
            let end = (from + len).min(bytes.len());
            self.writes.part(to, &bytes, from, end);
            from = end;
        }
        // The first one is given back after the others: who sees it sees the whole packet.
        for (n, d) in all.iter().enumerate().rev() {
            let mut state = if n == 0 { 1 << 9 } else { 0 };
            if n + 1 == all.len() {
                state |= 1 << 8 | (bytes.len() as u32) << 16 | why;
            }
            self.writes.long(d.at.into(), self.turned(state));
            self.taken.push(d.at);
        }
        self.s.told = false;
        self.s.csr[5] |= CAME;
        true
    }

    fn write_register(&mut self, n: usize, value: u32, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        match n {
            0 if value & 1 != 0 => self.restart(cx),
            1 => s.more = true,
            // What waited is looked at in the end of each call.
            2 | 8 | 12 => {}
            3 => (s.csr[3], s.receive_at) = (value & !3, value & !3),
            4 => {
                (s.csr[4], s.send_at) = (value & !3, value & !3);
                s.more = true;
            }
            5 => s.csr[5] &= !(value & CAUSES),
            6 => {
                s.csr[6] = value;
                s.csr[5] = s.csr[5] & !(7 << 17) | if value & RECEIVES != 0 { WAITS } else { 0 };
                if value & SENDS != 0 {
                    s.more = true;
                } else {
                    s.csr[5] &= !(7 << 20);
                    s.packet.clear();
                    s.too_long = false;
                }
            }
            9 => {
                s.csr[9] = value;
                if value & 1 << 11 != 0 {
                    s.serial.set(value & 1 != 0, value & 2 != 0, value & 4 != 0, &mut s.words);
                }
                s.mii.set(value & 1 << 16 != 0, (value & 1 << 18 == 0).then_some(value & 1 << 17 != 0), s.wire.is_up());
            }
            _ => s.csr[n] = value,
        }
    }

    /// The end of each call: what follows from what the registers say now.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.s.csr[6] & RECEIVES != 0 && cx.memory().is_ok();
        self.s.wire.listen(listens, Takes::default(), cx);
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.causes() & self.s.csr[7] & (NORMAL | ABNORMAL) != 0);
        cx.wake(0, self.s.goes_on);
        cx.wake(1, self.s.looks);
    }
    /// With the two sums, of those that the guest wants to know.
    fn causes(&self) -> u32 {
        let (all, on) = (self.s.csr[5], self.s.csr[5] & self.s.csr[7] & CAUSES);
        all | if on & NORMALS != 0 { NORMAL } else { 0 } | if on & !NORMALS != 0 { ABNORMAL } else { 0 }
    }
}

/// The registers after a reset. Those that are not here stay.
#[rustfmt::skip]
fn first(csr: &mut [u32; 16]) {
    for (n, v) in [
        (0, 0xfe00_0000), (1, !0), (2, !0), (5, 0xf000_0000), (6, 0x3200_0040), (7, 0xf3fe_0000), (8, 0xe000_0000),
        (9, 0xfff4_83ff), (11, 0xfffe_0000), (12, 0xc6), (13, 0xffff_0000), (14, !0), (15, 0x8ff0_0000),
    ] {
        csr[n] = v;
    }
}

/// The small memory of the card of HP.
fn words(mac: &[u8; 6]) -> [u16; 64] {
    let mut b = [0; 128];
    for (at, bytes) in [
        (0, &[0x3c, 0x10, 0x4f, 0x10][..]),
        // The kind of the list, how many cards, its address, and where what is of it is.
        (17, &[8, 4, 1]),
        (20, mac),
        (26, &[0, 30, 0]),
        // It chooses by itself, and has one PHY.
        (30, &[0, 8, 1, 0x8d, 3, 0, 0, 0, 0, 0x78, 0xe0, 1, 0, 0x50, 0, 0x18]),
        (94, &[0xe8, 0x6b]),
        (103, &[0x80, 0x48, 0xb3, 0x0e, 0xa7, 0x40]),
    ] {
        b[at..at + bytes.len()].copy_from_slice(bytes);
    }
    let identity = b[..16].as_chunks::<2>().0.iter().flat_map(|w| [w[1], w[0]]).chain([b[17]]);
    b[16] = identity.fold(0xff, |crc: u8, v| (0..8).fold(crc ^ v, |c, _| c << 1 ^ if c & 0x80 != 0 { 7 } else { 0 }));
    let crc = !sum::crc(&b[..126]);
    b[126..].copy_from_slice(&(crc as u16).to_le_bytes());
    std::array::from_fn(|n| u16::from_le_bytes([b[2 * n], b[2 * n + 1]]))
}

impl Function for Tulip {
    const NAME: &'static str = "tulip";
    type Setup = [u8; 6];
    type State = TulipState;

    /// What the guest wrote in its small memory.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Tulip { mac, s: Tulip::begin(&mac, Wire::default()), writes: Later::default(), taken: Vec::new() })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1011,
            device: 0x0019,
            class: 0x02_00_00,
            subsystem: Some((0x103c, 0x104f)),
            pin: Some(0),
            bars: vec![
                Bar::new(0, Wide::Ports, Area::new("tulip-io", 128).works(Size::Four, Size::Four)),
                Bar::new(1, Wide::Memory, Area::new("tulip-mmio", 128).works(Size::Four, Size::Four)),
            ],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut TulipState {
        &mut self.s
    }
    fn check(&self, s: &TulipState) -> Result<(), Refused> {
        if s.packet.len() > LONGEST {
            return Err(Refused::new("the packet that goes out is longer than the card takes"));
        }
        s.wire.check()
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.first();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>) {
        self.first();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        let new = Tulip::begin(&self.mac, wire);
        self.s = if why == Reset::On { new } else { TulipState { words: self.s.words, ..new } };
        self.say(cx);
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx<'_, '_>) -> u64 {
        if !place.at.is_multiple_of(8) {
            return 0;
        }
        let s = &self.s;
        let value = match (place.at / 8) as usize {
            5 => self.causes(),
            6 => self.mode(),
            9 => s.csr[9] & !(1 << 3 | 1 << 19) | u32::from(s.serial.is_high()) << 3 | u32::from(s.mii.high) << 19,
            // Both ends have agreed.
            12 => 0x5000,
            n => s.csr.get(n).copied().unwrap_or(0),
        };
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.first();
        if place.at.is_multiple_of(8) && place.at < 128 {
            self.write_register((place.at / 8) as usize, value as u32, cx);
            self.end(cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.first();
        if timer == 0 {
            self.s.goes_on = None;
        }
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.first();
        let _: News = self.s.wire.answered(ask, answer, cx);
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.first();
        if at < 8 {
            self.end(cx);
        }
    }
}
