// From: hw/misc/mos6522.c
// From: include/hw/misc/mos6522.h
//
// Release 10.0.16 of QEMU.
//
// QEMU MOS6522 VIA emulation
//
// Copyright (c) 2004-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
// Copyright (c) 2018 Mark Cave-Ayland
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
//! The 6522, a chip with two ports of 8 bits, two timers and a register that shifts. It is a part: who has it gives it its registers and its timers, and does what its ports are joined to.
use oxhive_engine_base::{Ns, state};

pub const REGISTERS: u64 = 16;

pub mod register {
    pub const B: u8 = 0;
    pub const A: u8 = 1;
    pub const B_OUT: u8 = 2;
    pub const A_OUT: u8 = 3;
    pub const T1_LOW: u8 = 4;
    pub const T1_HIGH: u8 = 5;
    pub const T1_LATCH_LOW: u8 = 6;
    pub const T1_LATCH_HIGH: u8 = 7;
    pub const T2_LOW: u8 = 8;
    pub const T2_HIGH: u8 = 9;
    pub const SHIFT: u8 = 0xa;
    pub const CONTROL: u8 = 0xb;
    pub const EDGES: u8 = 0xc;
    pub const FLAGS: u8 = 0xd;
    pub const ENABLED: u8 = 0xe;
    /// The port A, without telling the other end.
    pub const A_QUIET: u8 = 0xf;
}
/// Its lines that come in, by their bit in the flags.
pub mod line {
    pub const CA2: u8 = 0;
    pub const CA1: u8 = 1;
    pub const SHIFT: u8 = 2;
    pub const CB2: u8 = 3;
    pub const CB1: u8 = 4;
    pub const COUNT: u8 = 5;
}
const T2: u8 = 1 << 5;
const T1: u8 = 1 << 6;
/// In the flags as they are read, that there is any that interrupts; in what is enabled, that those are to be added.
const ANY: u8 = 1 << 7;
/// Of the control: the register shifts out, and the first timer goes on and on.
pub const SHIFTS_OUT: u8 = 0x10;
const T1_MODE: u8 = 0xc0;
const T1_GOES_ON: u8 = 0x40;
/// Of the edges: that it is the one that goes up, and, for the second lines, that the port does not clear it.
const UP: u8 = 2;
const ALONE: u8 = 1;

state! {
    pub struct Timer: "mos6522_timer", version 1 {
        latch: u16,
        /// What it had when it was loaded, and when that was.
        count: u16,
        loaded: Ns,
        /// When it comes to its end. `None`: never.
        ends: Option<Ns>,
    }
}
state! {
    pub struct Mos6522: "mos6522", version 1 {
        a: u8,
        b: u8,
        /// Which bits of each port go out.
        a_out: u8,
        b_out: u8,
        shift: u8,
        control: u8,
        edges: u8,
        flags: u8,
        enabled: u8,
        lines: u8,
        timers: [Timer; 2],
    }
}

/// How fast its timers go.
#[derive(Clone, Copy, Debug)]
pub struct Speed {
    /// What each one takes to come to its end, in turns in a second. 0: it never does.
    pub ends: [u64; 2],
    /// What is read of them, as a fraction: so many turns in so many seconds.
    pub reads: [(u128, u128); 2],
}
impl Speed {
    /// Read as they go, in turns in a second.
    pub fn plain(hertz: [u64; 2]) -> Speed {
        Speed { ends: hertz, reads: hertz.map(|h| (h.into(), 1)) }
    }
}

/// Whose port was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Port {
    A,
    B,
}

fn turns(ns: u64, hertz: u64) -> u64 {
    (u128::from(ns) * u128::from(hertz) / u128::from(Ns::SECOND)) as u64
}

impl Timer {
    const NEW: Timer = Timer { latch: 0xffff, count: 0, loaded: Ns(0), ends: Some(Ns(0)) };
    /// What it has after so many turns, if it begins again from its latch: it goes down to -1, and that takes the latch and two more.
    fn after(&self, turns: u64) -> u16 {
        match turns.checked_sub(u64::from(self.count) + 2) {
            None => self.count.wrapping_sub(turns as u16),
            Some(more) => self.latch.wrapping_sub(((more + 1) % (u64::from(self.latch) + 2)) as u16),
        }
    }
    /// When it comes to its end the next time.
    fn next(&mut self, hertz: u64, now: Ns) {
        self.ends = None;
        if hertz == 0 {
            return;
        }
        let gone = turns(now.0.saturating_sub(self.loaded.0), hertz);
        // The end is at 0.
        let left = match self.after(gone) {
            0xffff => u64::from(self.latch) + 1,
            0 => u64::from(self.latch) + 2,
            n => n.into(),
        };
        let then = u128::from(gone.saturating_add(left)) * u128::from(Ns::SECOND) / u128::from(hertz) + u128::from(self.loaded.0);
        self.ends = Some(Ns(u64::try_from(then).unwrap_or(u64::MAX).max(now.0.saturating_add(1))));
    }
}

impl Default for Mos6522 {
    fn default() -> Self {
        Mos6522::new()
    }
}

impl Mos6522 {
    pub const fn new() -> Mos6522 {
        Mos6522 { a: 0, b: 0, a_out: 0, b_out: 0xff, shift: 0, control: 0, edges: 0, flags: 0, enabled: 0, lines: 0, timers: [Timer::NEW, Timer::NEW] }
    }
    /// The lines that come in stay as they are, and the second timer goes on.
    pub fn reset(&mut self, speed: Speed, now: Ns) {
        let mut timers = std::mem::replace(&mut self.timers, [Timer::NEW, Timer::NEW]);
        timers.iter_mut().for_each(|t| t.latch = 0xffff);
        *self = Mos6522 { lines: self.lines, timers, ..Mos6522::new() };
        self.load(0, 0xffff, speed, now);
    }

    pub fn a(&self) -> u8 {
        self.a
    }
    pub fn b(&self) -> u8 {
        self.b
    }
    pub fn shift(&self) -> u8 {
        self.shift
    }
    pub fn control(&self) -> u8 {
        self.control
    }
    /// What comes in by its ports, for whoever is at the other end.
    pub fn set_a(&mut self, value: u8) {
        self.a = value;
    }
    pub fn set_b(&mut self, value: u8) {
        self.b = value;
    }
    pub fn set_shift(&mut self, value: u8) {
        self.shift = value;
    }

    /// Whether it interrupts.
    pub fn interrupts(&self) -> bool {
        self.flags & self.enabled != 0
    }
    /// When each timer has to be told that it is its time.
    pub fn wakes(&self) -> [Option<Ns>; 2] {
        let first = self.enabled & T1 != 0 && self.control & T1_MODE == T1_GOES_ON;
        [self.timers[0].ends.filter(|_| first), self.timers[1].ends.filter(|_| self.enabled & T2 != 0)]
    }
    pub fn due(&mut self, n: usize, speed: Speed, now: Ns) {
        if let Some(t) = self.timers.get_mut(n) {
            t.next(speed.ends[n], now);
            self.flags |= if n == 0 { T1 } else { T2 };
        }
    }
    /// One of the lines of [`line`] is so now.
    pub fn line(&mut self, n: u8, high: bool) {
        let bit = 1 << n;
        // What the register that shifts says is no edge, but that it is full or empty.
        if n != line::SHIFT && high == (self.lines & bit != 0) {
            return;
        }
        let wanted = match n {
            line::CA2 => self.edges >> 1 & UP != 0,
            line::CA1 => self.edges & 1 != 0,
            line::CB2 => self.edges >> 5 & UP != 0,
            line::CB1 => self.edges >> 4 & 1 != 0,
            line::SHIFT => high,
            _ => return,
        };
        if wanted == high || n == line::SHIFT {
            self.flags |= bit;
        }
        self.lines = if high { self.lines | bit } else { self.lines & !bit };
    }

    fn count(&self, n: usize, speed: Speed, now: Ns) -> u16 {
        let t = &self.timers[n];
        let (turns, seconds) = speed.reads[n];
        let gone = u128::from(now.0.saturating_sub(t.loaded.0)) * turns / (seconds.max(1) * u128::from(Ns::SECOND));
        if n == 0 { t.after(gone as u64) } else { t.count.wrapping_sub(gone as u16) }
    }
    fn load(&mut self, n: usize, count: u16, speed: Speed, now: Ns) {
        let t = &mut self.timers[n];
        (t.loaded, t.count) = (now, count);
        t.next(speed.ends[n], now);
    }
    /// The port was looked at or written: what its lines said is over.
    fn seen(&mut self, port: Port) {
        let (first, second, alone) = match port {
            Port::A => (line::CA1, line::CA2, self.edges >> 1 & ALONE != 0),
            Port::B => (line::CB1, line::CB2, self.edges >> 5 & ALONE != 0),
        };
        self.flags &= !(1 << first);
        if !alone {
            self.flags &= !(1 << second);
        }
    }

    pub fn read(&mut self, register: u8, speed: Speed, now: Ns) -> u8 {
        for n in 0..2 {
            if self.timers[n].ends.is_some_and(|at| now >= at) {
                self.due(n, speed, now);
            }
        }
        match register & 0xf {
            register::B => {
                self.seen(Port::B);
                self.b
            }
            register::A | register::A_QUIET => {
                self.seen(Port::A);
                self.a
            }
            register::B_OUT => self.b_out,
            register::A_OUT => self.a_out,
            register::T1_LOW => {
                self.flags &= !T1;
                self.count(0, speed, now) as u8
            }
            register::T1_HIGH => (self.count(0, speed, now) >> 8) as u8,
            register::T1_LATCH_LOW => self.timers[0].latch as u8,
            register::T1_LATCH_HIGH => (self.timers[0].latch >> 8) as u8,
            register::T2_LOW => {
                self.flags &= !T2;
                self.count(1, speed, now) as u8
            }
            register::T2_HIGH => (self.count(1, speed, now) >> 8) as u8,
            register::SHIFT => {
                self.flags &= !(1 << line::SHIFT);
                self.shift
            }
            register::CONTROL => self.control,
            register::EDGES => self.edges,
            register::FLAGS => self.flags | if self.interrupts() { ANY } else { 0 },
            _ => self.enabled | ANY,
        }
    }

    /// Whose port it was, for whoever is at the other end to look at it.
    pub fn write(&mut self, register: u8, value: u8, speed: Speed, now: Ns) -> Option<Port> {
        let low = |old: u16| old & 0xff00 | u16::from(value);
        let high = |old: u16| old & 0xff | u16::from(value) << 8;
        let first = self.timers[0].latch;
        match register & 0xf {
            register::B => {
                self.b = self.b & !self.b_out | value & self.b_out;
                self.seen(Port::B);
                return Some(Port::B);
            }
            register::A | register::A_QUIET => {
                self.a = self.a & !self.a_out | value & self.a_out;
                self.seen(Port::A);
                return Some(Port::A);
            }
            register::B_OUT => self.b_out = value,
            register::A_OUT => self.a_out = value,
            register::T1_LOW | register::T1_LATCH_LOW => {
                self.timers[0].latch = low(first);
                self.timers[0].next(speed.ends[0], now);
            }
            register::T1_HIGH => {
                self.timers[0].latch = high(first);
                self.flags &= !T1;
                self.load(0, high(first), speed, now);
            }
            register::T1_LATCH_HIGH => {
                self.timers[0].latch = high(first);
                self.flags &= !T1;
                self.timers[0].next(speed.ends[0], now);
            }
            register::T2_LOW => self.timers[1].latch = low(self.timers[1].latch),
            register::T2_HIGH => {
                let latch = high(self.timers[1].latch);
                self.timers[1].latch = latch;
                self.flags &= !T2;
                self.load(1, latch, speed, now);
            }
            register::SHIFT => self.shift = value,
            register::CONTROL => {
                self.control = value;
                self.timers[0].next(speed.ends[0], now);
            }
            register::EDGES => self.edges = value,
            register::FLAGS => self.flags &= !value,
            _ => {
                self.enabled = if value & ANY != 0 { self.enabled | value & !ANY } else { self.enabled & !value };
                (0..2).for_each(|n| self.timers[n].next(speed.ends[n], now));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn is a microsecond.
    const SPEED: Speed = Speed { ends: [1_000_000; 2], reads: [(1_000_000, 1); 2] };
    const fn us(n: u64) -> Ns {
        Ns(n * 1000)
    }

    #[test]
    fn its_first_timer_goes_on() {
        let mut c = Mos6522::new();
        c.reset(SPEED, us(0));
        c.write(register::CONTROL, T1_GOES_ON, SPEED, us(0));
        c.write(register::ENABLED, ANY | T1, SPEED, us(0));
        c.write(register::T1_LOW, 100, SPEED, us(0));
        c.write(register::T1_HIGH, 0, SPEED, us(0));
        assert_eq!((c.wakes(), c.read(register::T1_LOW, SPEED, us(40))), ([Some(us(100)), None], 60));
        c.due(0, SPEED, us(100));
        assert!(c.interrupts());
        // It goes to -1 and then begins again.
        assert_eq!((c.wakes()[0], c.read(register::T1_LOW, SPEED, us(102))), (Some(us(202)), 99));
        assert!(!c.interrupts());
        c.write(register::ENABLED, T1, SPEED, us(110));
        assert_eq!(c.wakes(), [None; 2]);
    }

    #[test]
    fn its_second_timer_ends() {
        let mut c = Mos6522::new();
        c.reset(SPEED, us(0));
        c.write(register::ENABLED, ANY | T2, SPEED, us(0));
        c.write(register::T2_LOW, 0x34, SPEED, us(0));
        c.write(register::T2_HIGH, 0x12, SPEED, us(10));
        assert_eq!(c.wakes(), [None, Some(us(10 + 0x1234))]);
        assert_eq!((c.read(register::T2_HIGH, SPEED, us(11)), c.read(register::T2_LOW, SPEED, us(11))), (0x12, 0x33));
        assert_eq!(c.read(register::FLAGS, SPEED, us(10 + 0x1234)) & (ANY | T2), ANY | T2);
    }

    #[test]
    fn its_lines_and_its_ports() {
        let mut c = Mos6522::new();
        c.write(register::ENABLED, 0xff, SPEED, us(0));
        c.write(register::FLAGS, 0xff, SPEED, us(0));
        // The first line of A when it goes up, that of B when it goes down.
        c.write(register::EDGES, 1, SPEED, us(0));
        c.line(line::CA1, true);
        c.line(line::CB1, true);
        assert_eq!(c.flags, 2);
        c.line(line::CB1, false);
        assert_eq!(c.flags, 0x12);
        c.set_b(0xf0);
        c.write(register::B_OUT, 0x0f, SPEED, us(0));
        assert_eq!(c.write(register::B, 0x55, SPEED, us(0)), Some(Port::B));
        assert_eq!((c.b(), c.flags), (0xf5, 2));
        c.line(line::SHIFT, true);
        c.line(line::SHIFT, true);
        assert_eq!((c.flags, c.read(register::SHIFT, SPEED, us(0)), c.flags & 4), (6, 0, 0));
    }

    /// Whatever the guest writes, at any time and with any speed.
    #[test]
    fn nothing_overflows() {
        let mut n = 1u32;
        for speed in [Speed::plain([0; 2]), Speed::plain([1; 2]), Speed::plain([u64::MAX; 2]), Speed { ends: [u64::MAX; 2], reads: [(1 << 60, 0); 2] }] {
            let mut c = Mos6522::new();
            for _ in 0..20_000 {
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let now = if n & 0x100 == 0 { Ns(u64::MAX - u64::from(n)) } else { Ns(n.into()) };
                c.write((n >> 16) as u8, (n >> 24) as u8, speed, now);
                c.read((n >> 20) as u8, speed, now);
                c.line((n >> 12) as u8 % line::COUNT, n >> 15 & 1 != 0);
            }
        }
    }
}
