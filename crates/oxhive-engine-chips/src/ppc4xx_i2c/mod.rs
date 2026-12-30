// From: hw/i2c/ppc4xx_i2c.c
// Public: IBM, "PPC405GP Embedded Processor User's Manual", "IIC Bus Interface"
//
// Release 10.0.16 of QEMU.
//
// PPC4xx I2C controller emulation
//
// Copyright (c) 2007 Jocelyn Mayer
// Copyright (c) 2012 François Revol
// Copyright (c) 2016-2018 BALATON Zoltan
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
//! The controller of I2C of the 4xx PowerPC. It passes up to four bytes at once, or lets the guest move the wires by hand.
use crate::i2c::Bus;
use crate::i2c::wires::Wires;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc4xxI2c>();

state! {
    pub struct Ppc4xxI2cState: "ppc4xx-i2c", version 1 {
        bus: Bus,
        wires: Wires,
        /// The bytes that wait, and how many there are.
        data: [u8; 4],
        held: u8,
        /// Who is called, and its own address: low and high.
        called: [u8; 2],
        own: [u8; 2],
        control: u8,
        mode: u8,
        status: u8,
        divisor: u8,
        interrupts: u8,
        /// How many bytes passed.
        passed: u8,
        direct: u8,
        line: bool,
    }
}

mod register {
    pub const DATA: u64 = 0;
    pub const CALLED_LOW: u64 = 4;
    pub const CALLED_HIGH: u64 = 5;
    pub const CONTROL: u64 = 6;
    pub const MODE: u64 = 7;
    pub const STATUS: u64 = 8;
    pub const MORE_STATUS: u64 = 9;
    pub const OWN_LOW: u64 = 10;
    pub const OWN_HIGH: u64 = 11;
    pub const DIVISOR: u64 = 12;
    pub const INTERRUPTS: u64 = 13;
    pub const PASSED: u64 = 14;
    pub const RESETS: u64 = 15;
    pub const DIRECT: u64 = 16;
}
mod control {
    pub const GO: u8 = 1;
    pub const READS: u8 = 2;
    /// The round goes on after these.
    pub const CHAIN: u8 = 4;
    pub const AGAIN: u8 = 8;
    pub const HALT: u8 = 0x80;
}
mod mode {
    pub const INTERRUPTS: u8 = 4;
    pub const FLUSH: u8 = 0x40;
    pub const KEPT: u8 = 0x3d;
}
mod status {
    pub const INTERRUPT: u8 = 2;
    pub const ERROR: u8 = 4;
    pub const FULL: u8 = 0x10;
    pub const SOME: u8 = 0x20;
    /// The guest clears them by writing a 1.
    pub const CLEARS: u8 = 0xa;
}
/// Which interrupts there are: when the bytes passed, and when it is halted.
const DONE: u8 = 1;
const HALTED: u8 = 8;
/// The state of the bus.
const FREE: u8 = 4 << 4;
const BUSY: u8 = 5 << 4;
/// The wires by hand: as the guest wants them, and as they are.
mod direct {
    pub const DATA: u8 = 8;
    pub const CLOCK: u8 = 4;
    pub const DATA_IS: u8 = 2;
    pub const CLOCK_IS: u8 = 1;
    pub const ALL: u8 = 0xf;
}
/// The chips that describe the modules of memory, that give one byte in each round.
const MODULES: std::ops::Range<u8> = 0x50..0x58;

pub struct Ppc4xxI2c {
    made: Bus,
    s: Ppc4xxI2cState,
}

impl Ppc4xxI2c {
    fn fresh(bus: Bus) -> Ppc4xxI2cState {
        Ppc4xxI2cState { bus, wires: Wires::new(), data: [0; 4], held: 0, called: [0; 2], own: [0; 2], control: 0, mode: 0, status: 0, divisor: 0, interrupts: 0, passed: 0, direct: direct::ALL, line: false }
    }
    /// The addresses, the bus and its wires stay as they are.
    fn restart(&mut self) {
        let was = std::mem::replace(&mut self.s, Ppc4xxI2c::fresh(Bus::new()));
        let fresh = Ppc4xxI2c::fresh(was.bus);
        self.s = Ppc4xxI2cState { wires: was.wires, called: was.called, own: was.own, line: was.line, ..fresh };
    }
    fn interrupt(&mut self, which: u8) {
        if self.s.mode & mode::INTERRUPTS != 0 && self.s.interrupts & which != 0 {
            self.s.status |= status::INTERRUPT;
            self.s.line = true;
        }
    }
    fn take(&mut self) -> u8 {
        let s = &mut self.s;
        if s.held == 0 {
            return 0xff;
        }
        if s.held == 4 {
            s.status &= !status::FULL;
        } else if s.held == 1 {
            s.status &= !status::SOME;
        }
        let first = s.data[0];
        s.held -= 1;
        s.data.copy_within(1..=usize::from(s.held), 0);
        first
    }
    fn put_byte(&mut self, byte: u8) {
        let s = &mut self.s;
        if let Some(place) = s.data.get_mut(usize::from(s.held)) {
            *place = byte;
            s.held += 1;
            s.status |= match s.held {
                1 => status::SOME,
                4 => status::FULL,
                _ => 0,
            };
        }
    }
    fn control(&mut self, value: u8) {
        self.s.control = value & !control::GO;
        if value & control::HALT != 0 && self.s.bus.busy() {
            self.s.bus.stop();
            self.interrupt(HALTED);
        } else if value & control::GO != 0 {
            self.go(value);
        }
    }
    fn go(&mut self, value: u8) {
        let s = &mut self.s;
        let reads = value & control::READS != 0;
        let address = s.called[0] >> 1;
        let ends = value & control::AGAIN != 0 || value & control::CHAIN == 0 || reads && MODULES.contains(&address);
        let mut passed = 0;
        for place in s.data.iter_mut().take(usize::from(value >> 4 & 3) + 1) {
            if !s.bus.busy() {
                if !s.bus.start(address, reads) {
                    s.status |= status::ERROR;
                    break;
                }
                s.status &= !status::ERROR;
            }
            if s.status & status::ERROR == 0 {
                if reads {
                    *place = s.bus.read();
                } else if !s.bus.write(*place) {
                    s.status |= status::ERROR;
                    break;
                }
            }
            if ends {
                s.bus.stop();
            }
            passed += 1;
        }
        s.passed = passed;
        s.held = passed;
        if reads && passed > 0 {
            s.status |= status::SOME;
        }
        if reads && passed == 4 {
            s.status |= status::FULL;
        }
        if passed > 0 {
            self.interrupt(DONE);
        }
    }
    fn by_hand(&mut self, value: u8) {
        let s = &mut self.s;
        let clock = value & direct::CLOCK != 0;
        s.wires.clock(&mut s.bus, clock);
        let data = s.wires.data(&mut s.bus, value & direct::DATA != 0);
        s.direct = if clock { direct::CLOCK_IS } else { 0 } | if data { direct::DATA_IS } else { 0 };
    }
}

impl Device for Ppc4xxI2c {
    const NAME: &'static str = "ppc4xx-i2c";
    /// Its bus, with the chips.
    type Setup = Bus;
    type State = Ppc4xxI2cState;

    fn setup(_: &Options) -> Result<Bus, Refused> {
        Ok(Bus::new())
    }
    fn new(bus: Bus) -> Result<Self, Refused> {
        Ok(Ppc4xxI2c { made: bus.clone(), s: Ppc4xxI2c::fresh(bus) })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("ppc4xx-i2c", 18).accepts(Size::One, Size::Four).works(Size::One, Size::One).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Ppc4xxI2cState {
        &mut self.s
    }
    fn check(&self, s: &Ppc4xxI2cState) -> Result<(), Refused> {
        if s.held > 4 || !s.wires.check() {
            return Err(Refused::new("it cannot hold so many bytes, nor so many bits"));
        }
        s.bus.check(&self.made)
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.line);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.restart();
        self.s.bus.reset();
        self.s.wires = Wires::new();
        self.s.line = false;
        cx.set(0, false);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let s = &self.s;
        let value = match place.at {
            register::DATA => self.take(),
            register::CALLED_LOW => s.called[0],
            register::CALLED_HIGH => s.called[1],
            register::CONTROL => s.control,
            register::MODE => s.mode,
            register::STATUS => s.status,
            register::MORE_STATUS => if s.bus.busy() { BUSY } else { FREE },
            register::OWN_LOW => s.own[0],
            register::OWN_HIGH => s.own[1],
            register::DIVISOR => s.divisor,
            register::INTERRUPTS => s.interrupts,
            register::PASSED => s.passed,
            register::DIRECT => s.direct,
            // What it asks to clear and to reset reads as nothing.
            _ => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        self.s.bus.date(cx.date());
        let s = &mut self.s;
        match place.at {
            register::DATA => self.put_byte(value),
            register::CALLED_LOW => s.called[0] = value,
            register::CALLED_HIGH => s.called[1] = value,
            register::CONTROL => self.control(value),
            register::MODE => {
                s.mode = value & mode::KEPT;
                if value & mode::FLUSH != 0 {
                    (s.held, s.data) = (0, [0; 4]);
                    s.status &= !(status::FULL | status::SOME);
                }
            }
            register::STATUS => {
                s.status &= !(value & status::CLEARS);
                if value & status::INTERRUPT != 0 && s.mode & mode::INTERRUPTS != 0 {
                    s.line = false;
                }
            }
            register::OWN_LOW => s.own[0] = value,
            register::OWN_HIGH => s.own[1] = value,
            register::DIVISOR => s.divisor = value,
            register::INTERRUPTS => s.interrupts = value,
            register::PASSED => s.passed = value & 0x77,
            register::RESETS if value & 1 != 0 => self.restart(),
            register::DIRECT => self.by_hand(value),
            _ => {}
        }
        cx.set(0, self.s.line);
    }
}
