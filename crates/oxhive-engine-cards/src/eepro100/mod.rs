// Public: Intel, "8255x 10/100 Mbps Ethernet Controller Family Open Source Software Developer Manual"; FreeBSD 14.1, sys/dev/fxp (BSD), how a driver fills its blocks
// Spec: docs/engine-specs/eepro100.md
//! Intel's PRO/100: a list of orders that the card goes through, and another one of places for what comes.
//!
//! A packet that comes when the guest has given no place for it is said as the manual wants, and it waits instead of being lost.
use crate::eeprom::Writable;
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::sum;
use oxhive_engine_pci::{About, Bar, Cap, Cx, Function, Pci, Seat, Wide};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Eepro100>>();

state! {
    pub struct Eepro100State: "eepro100", version 1 {
        /// What is written and does nothing more, besides the pointer and the port.
        regs: [u8; 64],
        causes: u8,
        mask: u8,
        /// The last work of the PHY wanted to be told.
        phy_tells: bool,
        phy: [u16; 7],
        serial: Writable,
        words: [u16; 64],
        /// The address by which it receives.
        mac: [u8; 6],
        groups: u64,
        config: [u8; 22],
        /// The states of the unit of orders and of that which receives.
        orders: u8,
        receives: u8,
        order_base: u32,
        order_at: u32,
        receive_base: u32,
        receive_at: u32,
        counts_at: u32,
        counts: [u32; 20],
        wire: Wire,
        /// When it goes on with a list that was too long for one time.
        goes_on: Option<Ns>,
    }
}

/// The name of each one, its device and revision, and whether it can be put to sleep.
#[rustfmt::skip]
const MODELS: [(&str, u16, u8, bool); 13] = [
    ("i82550", 0x1209, 0x0e, true), ("i82551", 0x1209, 0x0f, true),
    ("i82557a", 0x1229, 0x01, false), ("i82557b", 0x1229, 0x02, false), ("i82557c", 0x1229, 0x03, false),
    ("i82558a", 0x1229, 0x04, true), ("i82558b", 0x1229, 0x05, true),
    ("i82559a", 0x1229, 0x06, true), ("i82559b", 0x1229, 0x07, true), ("i82559c", 0x1229, 0x0c, true), ("i82559er", 0x1209, 0x09, true),
    ("i82562", 0x1209, 0x0e, true), ("i82801", 0x2449, 0x03, true),
];

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    /// Its place in the list of them.
    model: u8,
}

pub struct Eepro100 {
    setup: Setup,
    s: Eepro100State,
    writes: Later,
}

#[rustfmt::skip]
mod names {
    /// Registers, by their byte.
    pub const CAUSES: usize = 1;
    pub const COMMAND: usize = 2;
    pub const MASK: usize = 3;
    pub const POINTER: usize = 4;
    pub const PORT: usize = 8;
    pub const EEPROM: usize = 14;
    pub const MDI: usize = 16;
    pub const POWER: usize = 27;
    pub const STATUS: usize = 29;

    pub const DONE: u8 = 0x80;
    pub const CAME: u8 = 0x40;
    pub const STOPPED: u8 = 0x20;
    pub const NO_ROOM: u8 = 0x10;
    pub const PHY: u8 = 0x08;
    pub const SOFTWARE: u8 = 0x04;

    /// States of the units.
    pub const IDLE: u8 = 0;
    pub const SUSPENDED: u8 = 1;
    pub const ACTIVE: u8 = 2;
    pub const NO_PLACE: u8 = 2;
    pub const READY: u8 = 4;

    /// The upper half of the first word of a block.
    pub const LAST: u16 = 0x8000;
    pub const SUSPEND: u16 = 0x4000;
    pub const TELL: u16 = 0x2000;
    pub const BARE: u16 = 0x0010;
    pub const PIECES: u16 = 0x0008;
    /// The upper byte of its status: done, and well.
    pub const ENDED: u8 = 0x80;
    pub const WELL: u8 = 0x20;

    /// Counters.
    pub const SENT: usize = 0;
    pub const RECEIVED: usize = 9;
    pub const NO_RESOURCES: usize = 12;
}
use names::*;

/// So many orders in one time, and then the others have their turn.
const AT_A_TIME: u32 = 64;
const REST: u64 = 50_000;
/// The most that goes out in a packet.
const LONGEST: usize = 2600;
const MODEL_559C: u8 = 9;

/// The bit of the table of groups of an address.
fn group(address: &[u8]) -> u64 {
    1 << (sum::crc(address) >> 2 & 63)
}
fn word(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn long(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl Setup {
    /// The first of the family has neither the longer blocks nor the longer counts.
    fn is_first(&self) -> bool {
        (2..5).contains(&self.model)
    }
    fn begin(&self, wire: Wire) -> Eepro100State {
        let mut regs = [0; 64];
        // It has no order of the PHY in course.
        (regs[MDI + 2], regs[MDI + 3]) = (0x20, 0x10);
        // What the manual says: blocks without what is longer.
        let mut config = [0; 22];
        (config[0], config[1], config[6]) = (22, 8, 0x32);
        let mut s = Eepro100State {
            regs,
            causes: 0,
            mask: 0,
            phy_tells: false,
            phy: [0x3000, 0x780d, 0x02a8, 0x0154, 0x05e1, 0x41fe, 0x0001],
            serial: Writable::default(),
            words: [0; 64],
            mac: self.mac,
            groups: 0,
            config,
            orders: IDLE,
            receives: IDLE,
            order_base: 0,
            order_at: 0,
            receive_base: 0,
            receive_at: 0,
            counts_at: 0,
            counts: [0; 20],
            wire,
            goes_on: None,
        };
        s.words[5] = if matches!(self.model, 3 | 4) { 0x0100 } else { 0x4000 };
        s.words[6] = 1;
        self.sign(&mut s.words);
        s
    }
    /// The address and the sum of its small memory.
    fn sign(&self, words: &mut [u16; 64]) {
        for (w, b) in words.iter_mut().zip(self.mac.as_chunks::<2>().0) {
            *w = u16::from_le_bytes(*b);
        }
        words[63] = 0xbabau16.wrapping_sub(words[..63].iter().fold(0, |a, w| a.wrapping_add(*w)));
    }
}

/// What a block was.
struct Did {
    well: bool,
    /// What goes out for it.
    sends: Option<Vec<u8>>,
}

impl Eepro100 {
    fn raise(&mut self, cause: u8) {
        self.s.causes |= cause;
    }
    fn is_high(&self) -> bool {
        let s = &self.s;
        let seen = 0xf0 & !s.mask | SOFTWARE | if s.phy_tells { PHY } else { 0 };
        s.mask & 1 == 0 && s.causes & seen != 0
    }

    /// The guest wants all as at the beginning, or all but what it has said once.
    fn restart(&mut self, whole: bool, cx: &mut Cx<'_, '_>) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.forget_sent(cx);
        wire.held.clear();
        let mut new = self.setup.begin(wire);
        let old = &self.s;
        (new.serial, new.words) = (old.serial, old.words);
        self.setup.sign(&mut new.words);
        if !whole {
            (new.mac, new.groups, new.config) = (old.mac, old.groups, old.config);
            (new.order_base, new.receive_base, new.counts_at) = (old.order_base, old.receive_base, old.counts_at);
        }
        self.s = new;
    }

    fn command(&mut self, value: u8) {
        let s = &mut self.s;
        let pointer = long(&s.regs, POINTER);
        match value & 7 {
            1 => (s.receives, s.receive_at) = (READY, pointer),
            2 if matches!(s.receives, SUSPENDED | NO_PLACE) => s.receives = READY,
            4 => s.receives = IDLE,
            6 => s.receive_base = pointer,
            _ => {}
        }
        match value >> 4 {
            1 => (s.orders, s.order_at) = (ACTIVE, pointer),
            2 => s.orders = ACTIVE,
            4 => s.counts_at = pointer & !3,
            5 => self.dump(false),
            6 => s.order_base = pointer,
            7 => self.dump(true),
            _ => {}
        }
    }
    /// The counts, and after them that they are there.
    fn dump(&mut self, clears: bool) {
        let how = self.s.config[6];
        // The newer ones have more of them, if the guest wants.
        let len = if self.setup.is_first() || how & 0x20 != 0 {
            16
        } else if how & 4 == 0 || self.setup.model < 7 {
            19
        } else {
            20
        };
        let at = u64::from(self.s.counts_at);
        for (n, c) in self.s.counts[..len].iter().enumerate() {
            self.writes.small(at + 4 * n as u64, &c.to_le_bytes());
        }
        self.writes.long(at + 4 * len as u64, if clears { 0xa007 } else { 0xa005 });
        if clears {
            self.s.counts = [0; 20];
        }
    }

    /// Goes through the orders, until one has to be waited for or it has been long enough.
    fn work(&mut self, cx: &mut Cx<'_, '_>) {
        let mut left = AT_A_TIME;
        while self.s.orders == ACTIVE && self.s.goes_on.is_none() && !self.s.wire.is_sending() {
            if left == 0 {
                self.s.goes_on = Some(cx.now().after(REST));
                return;
            }
            left -= 1;
            let Ok(memory) = cx.memory() else { return };
            let at = u64::from(self.s.order_base.wrapping_add(self.s.order_at));
            let mut b = [0; 32];
            if memory.read(at, &mut b[..16]).is_err() {
                self.s.orders = IDLE;
                self.raise(STOPPED);
                return;
            }
            let _ = memory.read(at + 16, &mut b[16..]);
            let order = word(&b, 2);
            let did = self.obey(order, at, &b, memory);
            self.writes.byte(at + 1, ENDED | if did.well { WELL } else { 0 });
            self.s.order_at = long(&b, 4);
            if order & TELL != 0 {
                self.raise(DONE);
            }
            if order & (LAST | SUSPEND) != 0 {
                self.s.orders = if order & LAST != 0 { IDLE } else { SUSPENDED };
                self.raise(STOPPED);
            }
            if let Some(bytes) = did.sends {
                self.s.counts[SENT] = self.s.counts[SENT].wrapping_add(1);
                self.s.wire.send(Packet { bytes: bytes.into(), work: Work::default() }, cx);
            }
        }
    }
    fn obey(&mut self, order: u16, at: u64, b: &[u8; 32], memory: &Memory) -> Did {
        let mut well = true;
        match order & 7 {
            1 => self.s.mac = [b[8], b[9], b[10], b[11], b[12], b[13]],
            2 => {
                let mut all = [0; 22];
                well = memory.read(at + 8, &mut all).is_ok();
                let n = usize::from(all[0] & 0x3f).min(22);
                if well {
                    self.s.config[..n].copy_from_slice(&all[..n]);
                }
            }
            3 => {
                let mut all = vec![0; usize::from(word(b, 8) & 0x3fff)];
                well = memory.read(at + 10, &mut all).is_ok();
                if well {
                    self.s.groups = all.as_chunks::<6>().0.iter().fold(0, |g, a| g | group(a));
                }
            }
            4 => {
                let bytes = if order & BARE == 0 { self.gather(order, at, b, memory) } else { None };
                return Did { well: bytes.is_some(), sends: bytes.filter(|p| p.len() >= 14) };
            }
            6 => well = false,
            _ => {}
        }
        Did { well, sends: None }
    }
    /// The bytes of a packet, from wherever they are.
    fn gather(&self, order: u16, at: u64, b: &[u8; 32], memory: &Memory) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut add = |from: u64, n: usize| {
            let had = bytes.len();
            bytes.resize((had + n).min(LONGEST), 0);
            memory.read(from, &mut bytes[had..]).is_ok()
        };
        let here = usize::from(word(b, 12) & 0x3fff);
        let within = !self.setup.is_first() && self.s.config[6] & 0x10 == 0;
        if order & PIECES == 0 {
            return add(at + 16, here).then_some(bytes);
        }
        if !within && !add(at + 16, here) {
            return None;
        }
        let pieces = u64::from(long(b, 8));
        for n in 0..u64::from(b[15]) {
            let mut piece = [0; 8];
            if within && n < 2 {
                piece.copy_from_slice(&b[16 + 8 * n as usize..][..8]);
            } else {
                memory.read(pieces + 8 * (n - if within { 2 } else { 0 }), &mut piece).ok()?;
            }
            if !add(long(&piece, 0).into(), usize::from(word(&piece, 4) & 0x7fff)) {
                return None;
            }
            if piece[6] & 1 != 0 {
                break;
            }
        }
        Some(bytes)
    }

    /// Whether a packet is for it, and what is said of why.
    fn is_for_us(&self, p: &[u8]) -> Option<u8> {
        let (to, c) = (&p[..6], &self.s.config);
        if c[8] & 0x80 != 0 || p.len() > 1518 && c[18] & 8 == 0 {
            None
        } else if *to == self.s.mac {
            Some(0)
        } else if *to == [0xff; 6] || to[0] & 1 != 0 && (c[21] & 8 != 0 || self.s.groups & group(to) != 0) {
            Some(2)
        } else if c[15] & 1 != 0 {
            Some(4)
        } else if to[0] & 1 == 0 && c[20] & 0x40 != 0 && self.s.groups & group(to) != 0 {
            Some(0)
        } else {
            None
        }
    }
    /// Those that wait, while there is where.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.receives == IDLE || cx.memory().is_err() {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }
    /// False if it has to wait.
    fn receive(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) -> bool {
        let p = &packet.bytes;
        if p.len() < 14 {
            return true;
        }
        let Some(why) = self.is_for_us(p) else { return true };
        if self.s.receives != READY {
            // The guest is told once for all those that wait behind this one.
            return false;
        }
        let Ok(memory) = cx.memory() else { return false };
        let at = u64::from(self.s.receive_base.wrapping_add(self.s.receive_at));
        let mut b = [0; 16];
        let there = memory.read(at, &mut b).is_ok();
        let (order, room) = (word(&b, 2), usize::from(word(&b, 14) & 0x3fff));
        if !there || room == 0 && order & LAST != 0 {
            // One of no size at the end holds the place of the end, and nothing goes in it.
            self.s.receives = NO_PLACE;
            self.raise(NO_ROOM);
            return false;
        }
        let bytes: Arc<[u8]> = if self.s.config[18] & 4 != 0 { [&p[..], &(!sum::crc(p)).to_le_bytes()].concat().into() } else { p.clone() };
        let len = bytes.len().min(room);
        self.writes.part(at + 16, &bytes, 0, len);
        self.writes.small(at + 12, &(len as u16).to_le_bytes());
        self.writes.byte(at, why);
        self.writes.byte(at + 1, ENDED | WELL);
        self.s.receive_at = long(&b, 4);
        self.s.counts[RECEIVED] = self.s.counts[RECEIVED].wrapping_add(1);
        self.raise(CAME);
        if order & LAST != 0 {
            self.s.receives = NO_PLACE;
            self.raise(NO_ROOM);
        } else if order & SUSPEND != 0 {
            self.s.receives = SUSPENDED;
        }
        true
    }

    /// The PHY is worked by one register, whose last byte says what.
    fn work_phy(&mut self) {
        let value = long(&self.s.regs, MDI);
        let (n, how) = (value as usize >> 16 & 31, value >> 26 & 3);
        let mut data = 0;
        if value >> 21 & 31 == 1 && n < 7 {
            let v = value as u16;
            match (how, n) {
                (1, 0) if v & 0x8000 != 0 => (self.s.phy[0], self.s.phy[1]) = (0x3000, 0x780d),
                (1, 0) => self.s.phy[0] = v & !0x0200,
                (1, 4) => self.s.phy[4] = self.s.phy[4] & !0x3fe0 | v & 0x3fe0,
                _ => {}
            }
            data = match n {
                _ if how != 2 => v,
                1 if self.s.wire.is_up() => self.s.phy[1] | 0x20,
                1 => self.s.phy[1] & !0x24,
                _ => self.s.phy[n],
            };
        }
        self.s.regs[MDI..MDI + 4].copy_from_slice(&(value & 0x2fff_0000 | 1 << 28 | u32::from(data)).to_le_bytes());
        self.s.phy_tells = value >> 29 & 1 == 1;
        self.raise(PHY);
    }
    fn port(&mut self, cx: &mut Cx<'_, '_>) {
        let value = long(&self.s.regs, PORT);
        let at = u64::from(value & !15);
        match value & 15 {
            0 => self.restart(true, cx),
            1 => {
                // It tried itself, and nothing is broken.
                self.writes.small(at + 4, &[0; 4]);
                self.writes.long(at, !0);
            }
            2 => self.restart(false, cx),
            _ => {}
        }
    }

    /// The end of each call: what follows from what the registers say now.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.work(cx);
        let listens = self.s.receives != IDLE && cx.memory().is_ok();
        self.s.wire.listen(listens, Takes::default(), cx);
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.is_high());
        cx.wake(0, self.s.goes_on);
    }
}

impl Function for Eepro100 {
    const NAME: &'static str = "eepro100";
    type Setup = Setup;
    type State = Eepro100State;

    /// What the guest wrote in its small memory.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" },
        Opt { name: "model", kind: "text", about: "i82550, i82551, i82557a, b or c, i82558a or b, i82559a, b, c or er, i82562 or i82801" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let name = options.text("model").unwrap_or("i82550");
        let model = MODELS.iter().position(|m| m.0 == name).ok_or_else(|| Refused::new(format!("model={name}: there is no such card of this family")))?;
        Ok(Setup { mac: address_of(options)?, model: model as u8 })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = setup.begin(Wire::default());
        Ok(Eepro100 { setup, s, writes: Later::default() })
    }
    fn about(&self, _: &Seat) -> About {
        let (_, device, revision, sleeps) = MODELS[usize::from(self.setup.model)];
        let power = Cap::Plain { id: 1, at: Some(0xdc), bytes: vec![0x21, 0x7e, 0, 0, 0, 0], mask: vec![0, 0, 3, 1, 0, 0], clears: vec![0, 0, 0, 0x80, 0, 0] };
        About {
            vendor: 0x8086,
            device,
            revision,
            class: 0x02_00_00,
            subsystem: (self.setup.model == MODEL_559C).then_some((0x8086, 0x0040)),
            pin: Some(0),
            bars: vec![
                Bar::new(0, Wide::Prefetch, Area::new("eepro100-mmio", 0x1000)),
                Bar::new(1, Wide::Ports, Area::new("eepro100-io", 64)),
                // There is no program in it, and its beginning is the same registers.
                Bar { number: 2, wide: Wide::Memory, size: 0x2_0000, parts: vec![(0, Area::new("eepro100-flash", 0x1000))] },
            ],
            caps: if sleeps { vec![power] } else { Vec::new() },
            // It answers in a middle time, how long it may have the bus, and how often and how long it wants it.
            begin: vec![(0x06, vec![0x80 | if sleeps { 0x10 } else { 0 }, 0x02]), (0x0d, vec![0x20]), (0x3e, vec![0x08, 0x18])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Eepro100State {
        &mut self.s
    }
    fn check(&self, s: &Eepro100State) -> Result<(), Refused> {
        if s.orders > ACTIVE || !matches!(s.receives, IDLE | SUSPENDED | NO_PLACE | READY) {
            return Err(Refused::new("the card is in a state that it has not"));
        }
        s.wire.check()
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        let mut new = self.setup.begin(wire);
        if why != Reset::On {
            new.words = self.s.words;
            self.setup.sign(&mut new.words);
        }
        self.s = new;
        self.say(cx);
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx<'_, '_>) -> u64 {
        let s = &self.s;
        let mut value = 0;
        for n in (0..size.bytes()).rev() {
            let b = match place.at as usize + n {
                0 => s.orders << 6 | s.receives << 2,
                CAUSES => s.causes,
                MASK => s.mask,
                COMMAND | POWER | 8..12 | 64.. => 0,
                EEPROM => s.regs[EEPROM] & 7 | if s.serial.is_high() { 8 } else { 0 },
                // 100 Mb/s in both ways at once, if there is a cable.
                STATUS => 6 | u8::from(s.wire.is_up()),
                at => s.regs[at],
            };
            value = value << 8 | u64::from(b);
        }
        value
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let at = place.at as usize;
        let bytes = value.to_le_bytes();
        let mut command = 0;
        for (n, b) in bytes[..size.bytes()].iter().enumerate() {
            match at + n {
                0 | STATUS | 64.. => {}
                CAUSES => self.s.causes &= !b,
                COMMAND => command = *b,
                MASK => {
                    self.s.mask = b & !2;
                    if b & 2 != 0 {
                        self.raise(SOFTWARE);
                    }
                }
                EEPROM => {
                    self.s.regs[EEPROM] = *b;
                    self.s.serial.set(b & 2 != 0, b & 1 != 0, b & 4 != 0, &mut self.s.words);
                }
                to => self.s.regs[to] = *b,
            }
        }
        // Those that are obeyed when they are whole.
        let ends = |last: usize| (at..at + size.bytes()).contains(&last);
        if ends(PORT + 3) {
            self.port(cx);
        }
        if ends(MDI + 3) {
            self.work_phy();
        }
        if command != 0 {
            self.command(command);
        }
        self.end(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.s.goes_on = None;
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if self.s.wire.answered(ask, answer, cx) == News::Came && matches!(self.s.receives, SUSPENDED | NO_PLACE) && self.s.wire.held.iter().any(|p| p.bytes.len() >= 14 && self.is_for_us(&p.bytes).is_some()) {
            self.s.counts[NO_RESOURCES] = self.s.counts[NO_RESOURCES].wrapping_add(1);
            self.raise(NO_ROOM);
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if at < 8 {
            self.end(cx);
        }
    }
}
