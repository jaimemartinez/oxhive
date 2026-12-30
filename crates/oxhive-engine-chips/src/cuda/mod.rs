// From: hw/misc/macio/cuda.c
// From: include/hw/misc/macio/cuda.h
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerMac CUDA device support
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
//! Cuda, the small processor of the older Macs that has the desktop bus, the clock and the power button. The guest speaks with it by a 6522, a byte at a time.
use crate::adb::{Adb, Reply};
use crate::mos6522::{Mos6522, Port, REGISTERS, SHIFTS_OUT, Speed, line, register};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Cuda>();

state! {
    pub struct CudaState: "cuda", version 1 {
        via: Mos6522,
        bus: Adb,
        /// The port B as it was the last time that it was looked at.
        last: u8,
        /// What it says, and how much of it the guest has taken.
        says: Fifo<128>,
        taken: u8,
        /// What it is being told.
        hears: Fifo<16>,
        /// The date at the beginning of the machine, in seconds since 1904.
        date: u32,
        /// When the guest is told that the byte is there.
        tells: Option<Ns>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// How fast the clock of the processor goes, that the guest measures with a timer of this chip.
    pub timebase: u64,
}

/// Of the port B, and each one is so when it is 0: it has something to say, the guest has taken the byte, and there is a transfer.
mod wire {
    pub const ASKS: u8 = 8;
    pub const TAKEN: u8 = 0x10;
    pub const GOES: u8 = 0x20;
}
/// The first byte of what is said.
mod packet {
    pub const BUS: u8 = 0;
    pub const OWN: u8 = 1;
    pub const WRONG: u8 = 2;
}
mod order {
    pub const ASK: u8 = 1;
    pub const GET_TIME: u8 = 3;
    pub const SET_TIME: u8 = 9;
    pub const TURN_OFF: u8 = 0xa;
    pub const RESTART: u8 = 0x11;
    pub const FILE_SERVER: u8 = 0x13;
    pub const RATE: u8 = 0x14;
    pub const DEVICES: u8 = 0x19;
    pub const POWER_MESSAGES: u8 = 0x21;
}
/// What is wrong.
const UNKNOWN: u8 = 2;
const PARAMETERS: u8 = 5;
/// What the bus found by itself.
const FOUND: u8 = 0x40;

/// Its timers: the two of the 6522, the byte that is there and the bus.
const TELLS: u16 = 2;
const ASKS: u16 = 3;
/// Mac OS 9 needs to have it told a little later.
const LATER: u64 = 20_000;
/// From 1904 to 1970.
const TO_1970: u32 = 2_082_844_800;
/// Of the first timer, and what the original has for the second one.
const SPEEDS: [u64; 2] = [4_700_000 / 6, 1000 * 6000 / 4700];
/// The turns of the timers as they are read, in turns of the clock of the processor times 2^24 over its speed: the reverse of what Mac OS X works out.
const MEASURE: u128 = 0xbf4_0167_5e5d;

/// What came of an order.
enum Done {
    Well,
    Date(u32),
    Wrong(u8),
}

pub struct Cuda {
    setup: Setup,
    s: CudaState,
}

impl Cuda {
    fn speed(&self) -> Speed {
        // The clock of the processor is in both the turns and what they are measured with, and goes away.
        Speed { ends: SPEEDS, reads: [if self.setup.timebase == 0 { (0, 1) } else { (MEASURE, 1 << 24) }; 2] }
    }
    fn tell(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.via.interrupts());
        for (n, at) in (0..).zip(self.s.via.wakes()) {
            cx.wake(n, at);
        }
        cx.wake(TELLS, self.s.tells);
        cx.wake(ASKS, self.s.bus.at());
    }
    fn later(&mut self, now: Ns) {
        self.s.tells = Some(now.after(LATER));
    }
    fn waits(&self) -> bool {
        usize::from(self.s.taken) < self.s.says.len()
    }

    /// The guest moved the wires, or there is something to say.
    fn look(&mut self, cx: &mut Cx) {
        let now = cx.now();
        let (is, was) = (self.s.via.b(), self.s.last);
        let moved = (is ^ was) & (wire::TAKEN | wire::GOES) != 0;
        let mut whole = false;
        if is & wire::GOES == 0 {
            if self.s.via.control() & SHIFTS_OUT != 0 {
                if moved && !self.s.hears.is_full() {
                    if self.s.hears.is_empty() {
                        self.s.bus.set_quiet(true, now);
                    }
                    self.s.hears.push(self.s.via.shift());
                    self.later(now);
                }
            } else if moved && let Some(byte) = self.s.says.as_slice().get(usize::from(self.s.taken)).copied() {
                self.s.via.set_shift(byte);
                self.s.taken += 1;
                if !self.waits() {
                    self.s.via.set_b(is | wire::ASKS);
                    self.s.bus.set_quiet(false, now);
                }
                self.later(now);
            }
        } else if was & wire::GOES != 0 && (is ^ was) & wire::TAKEN != 0 {
            // With no transfer, the two find each other again.
            self.s.via.set_b(if is & wire::TAKEN != 0 { is | wire::ASKS } else { is & !wire::ASKS });
            self.later(now);
        } else {
            if was & wire::GOES == 0 {
                whole = !self.s.hears.is_empty();
                self.later(now);
            }
            if self.waits() {
                self.s.via.set_b(is & !wire::ASKS);
            }
        }
        self.s.last = self.s.via.b();
        if whole {
            let heard = std::mem::take(&mut self.s.hears);
            self.heard(heard.as_slice(), cx);
        }
    }
    fn say(&mut self, what: &[u8], cx: &mut Cx) {
        (self.s.says, self.s.taken) = (Fifo::of(what), 0);
        self.look(cx);
        let now = cx.now();
        self.later(now);
    }
    /// The guest told it something: a packet is never empty.
    fn heard(&mut self, what: &[u8], cx: &mut Cx) {
        let Some((kind, rest)) = what.split_first() else { return };
        let first = rest.first().copied().unwrap_or(0);
        match *kind {
            packet::BUS => match self.s.bus.request(rest) {
                Reply::Two([a, b]) => self.say(&[packet::BUS, 0, a, b], cx),
                Reply::Nothing => self.say(&[packet::BUS, 0, first], cx),
                Reply::Nobody => self.say(&[packet::BUS, 2, first], cx),
            },
            packet::OWN => match self.order(first, rest.get(1..).unwrap_or(&[]), cx) {
                Done::Well => self.say(&[packet::OWN, 0, first], cx),
                Done::Date(d) => {
                    let [a, b, c, d] = d.to_be_bytes();
                    self.say(&[packet::OWN, 0, first, a, b, c, d], cx);
                }
                Done::Wrong(why) => self.say(&[packet::WRONG, why, packet::OWN, first], cx),
            },
            _ => {}
        }
    }
    fn order(&mut self, order: u8, with: &[u8], cx: &mut Cx) -> Done {
        let now = cx.now();
        let since = (now.0 / Ns::SECOND) as u32;
        match (order, with) {
            (order::ASK, [asks]) => self.s.bus.set_asks(*asks != 0, now),
            (order::RATE, [rate @ 1..=u8::MAX]) => self.s.bus.set_rate(*rate, now),
            (order::DEVICES, [high, low]) => self.s.bus.set_mask(u16::from_be_bytes([*high, *low]), now),
            (order::TURN_OFF, []) => cx.tell(Tell::PowerOff),
            (order::RESTART, []) => cx.tell(Tell::Restart),
            // They would change nothing here.
            (order::FILE_SERVER | order::POWER_MESSAGES, [_]) => {}
            (order::GET_TIME, []) => return Done::Date(self.s.date.wrapping_add(since)),
            (order::SET_TIME, [a, b, c, d]) => self.s.date = u32::from_be_bytes([*a, *b, *c, *d]).wrapping_sub(since),
            (order::ASK | order::RATE | order::DEVICES | order::TURN_OFF | order::RESTART | order::FILE_SERVER | order::POWER_MESSAGES | order::GET_TIME | order::SET_TIME, _) => return Done::Wrong(PARAMETERS),
            _ => return Done::Wrong(UNKNOWN),
        }
        Done::Well
    }
}

impl Device for Cuda {
    const NAME: &'static str = "cuda";
    type Setup = Setup;
    type State = CudaState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "timebase-frequency", kind: "number", about: "how fast the clock of the processor goes, in turns in a second" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { timebase: options.number("timebase-frequency")?.unwrap_or(0) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = CudaState { via: Mos6522::new(), bus: Adb::new(), last: 0, says: Fifo::new(), taken: 0, hears: Fifo::new(), date: 0, tells: None };
        Ok(Cuda { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("cuda", REGISTERS << 9).accepts(Size::One, Size::One).works(Size::One, Size::One)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut CudaState {
        &mut self.s
    }
    fn check(&self, s: &CudaState) -> Result<(), Refused> {
        if usize::from(s.taken) <= s.says.len() && s.bus.check() { Ok(()) } else { Err(Refused::new("it cannot have said more than there was")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.s.bus.resume(cx);
        self.tell(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let now = cx.now();
        if why == Reset::On {
            let date = cx.date().0.saturating_sub(now.0) / Ns::SECOND;
            self.s.date = (date as u32).wrapping_add(TO_1970);
            self.s.via = Mos6522::new();
            self.s.last = 0;
        }
        self.s.via.reset(self.speed(), now);
        self.s.bus.reset(cx);
        self.s.says.clear();
        self.s.hears.clear();
        (self.s.taken, self.s.tells) = (0, None);
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let value = self.s.via.read((place.at >> 9) as u8, self.speed(), cx.now());
        self.tell(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if self.s.via.write((place.at >> 9) as u8, value as u8, self.speed(), cx.now()) == Some(Port::B) {
            self.look(cx);
            self.s.bus.ask(cx);
        }
        self.tell(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let now = cx.now();
        match timer {
            TELLS => {
                self.s.tells = None;
                self.s.via.line(line::SHIFT, true);
            }
            ASKS => {
                if let Some([order, a, b]) = self.s.bus.due(now) {
                    self.say(&[packet::BUS, FOUND, order, a, b], cx);
                    self.s.bus.ask(cx);
                }
            }
            n => self.s.via.due(n.into(), self.speed(), now),
        }
        self.tell(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.s.bus.answered(ask, answer, cx);
    }
}

/// Of the 6522, at which address of this chip.
pub const fn at(register: u8) -> u64 {
    (register as u64) << 9
}
const _: () = assert!(at(register::A_QUIET) < REGISTERS << 9);
