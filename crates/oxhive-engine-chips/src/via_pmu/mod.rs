// From: hw/misc/macio/pmu.c
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerMac PMU device support
//
// Copyright (c) 2016 Benjamin Herrenschmidt, IBM Corp.
// Copyright (c) 2018 Mark Cave-Ayland
//
// Based on the CUDA device by:
//
// Copyright (c) 2004-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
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
// Spec: docs/engine-specs/mac.md
//! The PMU, the chip of the power of the newer Macs: what Cuda is for the older ones, with other orders and another way to pass each byte.
use crate::adb::{Adb, Reply};
use crate::mos6522::{Mos6522, Port, REGISTERS, SHIFTS_OUT, Speed, line};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<ViaPmu>();

choice! {
    /// What it is at.
    pub enum At {
        Waits = 0,
        Order = 1,
        Reply = 2,
    }
}

state! {
    pub struct ViaPmuState: "pmu", version 1 {
        via: Mos6522,
        bus: Adb,
        last: u8,
        at: At,
        order: u8,
        /// How many bytes go with it, and how many come back, once they are known.
        sends: Option<u8>,
        gets: Option<u8>,
        /// Those that went, and how many.
        hears: [u8; 128],
        heard: u8,
        /// Those that come, and how many the guest has taken.
        says: Fifo<128>,
        taken: u8,
        /// Why it interrupts, and for what the guest wants it.
        why: u8,
        mask: u8,
        /// The date at the beginning of the machine, in seconds since 1904.
        date: u32,
        second: Ns,
        /// What the desktop bus said.
        reply: Fifo<32>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// It has a desktop bus.
    pub bus: bool,
}

/// Of the port B, and each one is so when it is 0.
mod wire {
    pub const TAKEN: u8 = 8;
    pub const ASKS: u8 = 0x10;
}
mod order {
    pub const BUS: u8 = 0x20;
    pub const BUS_QUIET: u8 = 0x21;
    pub const SET_TIME: u8 = 0x30;
    pub const GET_TIME: u8 = 0x38;
    pub const MASK: u8 = 0x70;
    pub const WHY: u8 = 0x78;
    pub const TURN_OFF: u8 = 0x7e;
    pub const POWER_EVENTS: u8 = 0x8f;
    pub const RESTART: u8 = 0xd0;
    pub const COVER: u8 = 0xdc;
    pub const READY: u8 = 0xdf;
    pub const DOWNLOAD: u8 = 0xe2;
    pub const MEMORY: u8 = 0xe8;
    pub const VERSION: u8 = 0xea;
}
mod why {
    pub const BY_ITSELF: u8 = 4;
    pub const BUS: u8 = 0x10;
    pub const SECOND: u8 = 0x80;
}
/// The two numbers that begin the order for the bus to ask by itself.
const ASKS_BY_ITSELF: [u8; 2] = [0, 0x86];
const SIGNATURE: &[u8] = b"MATT";
/// From 1904 to 1970.
const TO_1970: u32 = 2_082_844_800;
const SPEEDS: [u64; 2] = [4_700_000 / 6, 1000 * 6000 / 4700];
/// Its lines: that of the 6522, and the pin of the interrupts.
pub const PIN: u16 = 1;
/// Its timers, after the two of the 6522.
const ASKS: u16 = 2;
const SECOND: u16 = 3;

/// How many bytes go and come with each order. `None`: a byte before them says it.
fn lengths(order: u8) -> [Option<u8>; 2] {
    const L: Option<u8> = None;
    let n = Some;
    match order {
        0x1f | 0x21 | 0x51 | 0x82 | 0xa5 | 0xd0 | 0xef => [n(0), n(0)],
        0x18 | 0x19 | 0x48 | 0x49 | 0x58 | 0x98 | 0x99 | 0xdc | 0xe2 | 0xea => [n(0), n(1)],
        0x5a | 0x5b | 0x6a => [n(0), n(2)],
        0x68 | 0x69 => [n(0), n(3)],
        0x38 => [n(0), n(4)],
        0x88 => [n(0), n(5)],
        0x6b => [n(0), n(8)],
        0x39 => [n(0), n(20)],
        0x28 | 0x29 | 0x2f | 0x5c | 0x6c | 0x6d | 0x78 | 0x79 | 0xdd | 0xec => [n(0), L],
        0x10 | 0x11 | 0x23 | 0x24 | 0x40 | 0x41 | 0x4b | 0x4c | 0x50 | 0x55 | 0x57 | 0x59 | 0x70..=0x72 | 0x90 | 0xa9 => [n(1), n(0)],
        0xa8 | 0xd8 | 0xd9 => [n(1), n(1)],
        0x22 | 0x52 | 0x53 | 0x60 | 0x91 | 0xa0..=0xa2 | 0xab => [n(2), n(0)],
        0x3b => [n(2), n(1)],
        0x3a => [n(2), L],
        0x33 | 0x56 | 0xaa => [n(3), n(0)],
        0x3c | 0xe8 => [n(3), L],
        0x30 | 0x3f | 0x80 | 0xa3 | 0xe1 | 0xe5 => [n(4), n(0)],
        0x7e | 0x7f => [n(4), n(1)],
        0x7d => [n(5), n(1)],
        0x31 => [n(20), n(0)],
        _ if order & 8 == 0 => [L, n(0)],
        _ => [L, L],
    }
}

pub struct ViaPmu {
    setup: Setup,
    s: ViaPmuState,
}

impl ViaPmu {
    fn speed() -> Speed {
        Speed::plain(SPEEDS)
    }
    fn tell(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.via.interrupts());
        cx.set(PIN, self.s.why & self.s.mask != 0);
        for (n, at) in (0..).zip(self.s.via.wakes()) {
            cx.wake(n, at);
        }
        cx.wake(ASKS, self.s.bus.at());
        cx.wake(SECOND, Some(self.s.second));
    }

    /// The guest moved the wires.
    fn look(&mut self, cx: &mut Cx) {
        let is = self.s.via.b();
        if is == self.s.last {
            return;
        }
        self.s.last = is;
        match is & (wire::ASKS | wire::TAKEN) {
            // It lets go, and so does this.
            wire::ASKS => {
                self.s.via.set_b(is | wire::TAKEN);
                self.s.last = is | wire::TAKEN;
            }
            wire::TAKEN => {
                self.s.via.set_b(is & !wire::TAKEN);
                self.s.last = is & !wire::TAKEN;
                self.byte(cx);
            }
            _ => {}
        }
    }
    /// One more byte goes or comes.
    fn byte(&mut self, cx: &mut Cx) {
        let out = self.s.via.control() & SHIFTS_OUT != 0;
        let s = &mut self.s;
        match s.at {
            At::Waits if out => {
                s.order = s.via.shift();
                [s.sends, s.gets] = lengths(s.order);
                (s.heard, s.taken) = (0, 0);
                s.at = At::Order;
                s.bus.set_quiet(true, cx.now());
                s.via.line(line::SHIFT, true);
            }
            At::Order if out => {
                let byte = s.via.shift();
                if s.sends.is_none() {
                    s.sends = Some(byte);
                } else if let Some(place) = s.hears.get_mut(usize::from(s.heard)) {
                    *place = byte;
                    s.heard += 1;
                }
                s.via.line(line::SHIFT, true);
            }
            At::Reply if !out => {
                if s.gets.is_none() {
                    let len = s.says.len() as u8;
                    s.via.set_shift(len);
                    s.gets = Some(len);
                } else if let Some(byte) = s.says.as_slice().get(usize::from(s.taken)) {
                    s.via.set_shift(*byte);
                    s.taken += 1;
                }
                s.via.line(line::SHIFT, true);
            }
            // One of the two is going the wrong way.
            _ => {}
        }
        if self.s.at == At::Order && self.s.sends == Some(self.s.heard) {
            let heard = self.s.hears;
            self.s.says.clear();
            self.order(&heard[..usize::from(self.s.heard).min(heard.len())], cx);
            self.s.at = At::Reply;
        }
        if self.s.at == At::Reply && self.s.gets == Some(self.s.taken) {
            self.s.bus.set_quiet(false, cx.now());
            self.s.at = At::Waits;
        }
    }

    fn order(&mut self, with: &[u8], cx: &mut Cx) {
        let now = cx.now();
        let since = (now.0 / Ns::SECOND) as u32;
        let s = &mut self.s;
        match (s.order, with) {
            (order::WHY, _) => {
                if s.why & why::BUS != 0 {
                    s.says.push(s.why & (why::BUS | why::BY_ITSELF));
                    for b in s.reply.as_slice() {
                        s.says.push(*b);
                    }
                    s.why &= !(why::BUS | why::BY_ITSELF);
                    s.reply.clear();
                } else {
                    s.says.push(std::mem::take(&mut s.why));
                }
            }
            (order::MASK, [mask]) => s.mask = *mask,
            (order::BUS, _) => self.bus(with, now),
            (order::BUS_QUIET, _) => s.bus.set_asks(false, now),
            (order::RESTART, _) => cx.tell(Tell::Restart),
            (order::TURN_OFF, _) => {
                s.says.push(0);
                if with == SIGNATURE {
                    cx.tell(Tell::PowerOff);
                }
            }
            (order::GET_TIME, _) => s.says = Fifo::of(&s.date.wrapping_add(since).to_be_bytes()),
            (order::SET_TIME, [a, b, c, d]) => s.date = u32::from_be_bytes([*a, *b, *c, *d]).wrapping_sub(since),
            // What turns it on and what wakes it up: nothing.
            (order::POWER_EVENTS, [0 | 3, ..]) => s.says = Fifo::of(&[0; 2]),
            (order::VERSION, _) => drop(s.says.push(1)),
            (order::COVER, _) => drop(s.says.push(0)),
            (order::DOWNLOAD, _) => drop(s.says.push(0x62)),
            (order::POWER_EVENTS | order::READY | order::MEMORY | order::SET_TIME | order::MASK, _) => {}
            // Of the others it says as many zeros as it has to.
            _ => s.says = Fifo::of(&[0; 32][..usize::from(s.gets.unwrap_or(0)).min(32)]),
        }
    }
    fn bus(&mut self, with: &[u8], now: Ns) {
        let s = &mut self.s;
        let [first, second, rest @ ..] = with else { return };
        if !self.setup.bus {
            return;
        }
        if [*first, *second] == ASKS_BY_ITSELF {
            if let [high, low] = rest {
                let mask = u16::from_be_bytes([*high, *low]);
                if mask != 0 {
                    s.bus.set_mask(mask, now);
                }
                s.bus.set_asks(mask != 0, now);
            }
            return;
        }
        let reply = match rest {
            [len, what @ ..] if usize::from(*len) <= what.len() => {
                let mut order = Fifo::<128>::of(&[*first]);
                for b in what {
                    order.push(*b);
                }
                s.bus.request(order.as_slice())
            }
            _ => Reply::Nobody,
        };
        s.reply = match reply {
            Reply::Two([a, b]) => Fifo::of(&[1, 2, a, b]),
            _ => Fifo::of(&[0]),
        };
        s.why |= why::BUS;
    }
}

impl Device for ViaPmu {
    const NAME: &'static str = "via-pmu";
    type Setup = Setup;
    type State = ViaPmuState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "has-adb", kind: "yes", about: "it has a desktop bus (on)" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { bus: options.yes("has-adb")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = ViaPmuState {
            via: Mos6522::new(),
            bus: Adb::new(),
            last: 0,
            at: At::Waits,
            order: 0,
            sends: Some(0),
            gets: Some(0),
            hears: [0; 128],
            heard: 0,
            says: Fifo::new(),
            taken: 0,
            why: 0,
            mask: 0,
            date: 0,
            second: Ns(Ns::SECOND),
            reply: Fifo::new(),
        };
        Ok(ViaPmu { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("via-pmu", REGISTERS << 9).accepts(Size::One, Size::Four).works(Size::One, Size::One).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }, Lines { name: "gpio", first: PIN, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut ViaPmuState {
        &mut self.s
    }
    fn check(&self, s: &ViaPmuState) -> Result<(), Refused> {
        let good = usize::from(s.heard) <= s.hears.len() && usize::from(s.taken) <= s.says.len() && s.bus.check();
        if good { Ok(()) } else { Err(Refused::new("it cannot have said more than there was")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        if self.setup.bus {
            self.s.bus.resume(cx);
        }
        self.tell(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let now = cx.now();
        if why == Reset::On {
            let date = cx.date().0.saturating_sub(now.0) / Ns::SECOND;
            self.s.date = (date as u32).wrapping_add(TO_1970);
            self.s.second = now.after(Ns::SECOND);
            self.s.via = Mos6522::new();
            self.s.reply.clear();
        }
        self.s.via.reset(Self::speed(), now);
        self.s.via.set_b(wire::TAKEN | wire::ASKS);
        if self.setup.bus {
            self.s.bus.reset(cx);
        }
        self.s.last = wire::TAKEN | wire::ASKS;
        self.s.at = At::Waits;
        // Mac OS 9 needs these from the beginning.
        (self.s.why, self.s.mask) = (0, why::BUS | why::SECOND);
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let value = self.s.via.read((place.at >> 9) as u8, Self::speed(), cx.now());
        self.tell(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if self.s.via.write((place.at >> 9) as u8, value as u8, Self::speed(), cx.now()) == Some(Port::B) {
            self.look(cx);
            if self.setup.bus {
                self.s.bus.ask(cx);
            }
        }
        self.tell(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let now = cx.now();
        match timer {
            ASKS => {
                // What the guest has not taken yet stays.
                if self.s.why & why::BUS != 0 {
                    self.s.bus.wait(now);
                } else if let Some(found) = self.s.bus.due(now) {
                    self.s.reply = Fifo::of(&found);
                    self.s.why |= why::BUS | why::BY_ITSELF;
                    self.s.bus.ask(cx);
                }
            }
            SECOND => {
                self.s.why |= why::SECOND;
                // If it was late, not all of them come one after another.
                self.s.second = self.s.second.after(Ns::SECOND).max(now);
                if self.s.second == now {
                    self.s.second = now.after(Ns::SECOND);
                }
            }
            n => self.s.via.due(n.into(), Self::speed(), now),
        }
        self.tell(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.s.bus.answered(ask, answer, cx);
    }
}
