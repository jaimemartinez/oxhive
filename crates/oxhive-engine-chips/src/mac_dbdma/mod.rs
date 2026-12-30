// From: hw/misc/macio/mac_dbdma.c
//
// Release 10.0.16 of QEMU.
//
// PowerMac descriptor-based DMA emulation
//
// Copyright (c) 2005-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
// Copyright (c) 2009 Laurent Vivier
//
// some parts from linux-2.6.28, arch/powerpc/include/asm/dbdma.h
//
//   Definitions for using the Apple Descriptor-Based DMA controller
//   in Power Macintosh computers.
//
//   Copyright (C) 1996 Paul Mackerras.
//
// some parts from mol 0.9.71
//
//   Descriptor based DMA emulation
//
//   Copyright (C) 1998-2004 Samuel Rydh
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
// Public: "Macintosh Technology in the Common Hardware Reference Platform", "Descriptor-Based DMA"
//! The DMA of the Macs: 32 channels, each one with a program in the memory of the guest that says what to bring and to take, when to interrupt and where to go on.
//!
//! Whoever has a channel hears of each piece by a line: `cx.send` with where it is in memory, and [`Piece`] with the rest. It brings or takes the piece by itself and says by the same line how many bytes are left
//! of it. A piece of 0 bytes to nowhere means that it is to end at once what it has.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Dbdma>();

const CHANNELS: usize = 32;
/// Between one channel and the next, as a power of two.
const SHIFT: u32 = 7;
/// Its lines that go out: the interrupts, and after them those of whoever has each channel. That one answers by the line of the channel.
pub const PIECES: u16 = 32;

/// By 4 bytes.
mod register {
    pub const CONTROL: usize = 0;
    pub const STATUS: usize = 1;
    pub const NEXT: usize = 3;
    pub const INTERRUPT: usize = 4;
    pub const BRANCH: usize = 5;
    pub const WAIT: usize = 6;
    /// From here on there is nothing: these are read as 0.
    pub const NOTHING: [usize; 6] = [2, 7, 8, 9, 11, 12];
    pub const COUNT: usize = 16;
}
mod status {
    pub const RUN: u32 = 0x8000;
    pub const PAUSE: u32 = 0x4000;
    pub const FLUSH: u32 = 0x2000;
    pub const WAKE: u32 = 0x1000;
    pub const DEAD: u32 = 0x800;
    pub const ACTIVE: u32 = 0x400;
    pub const BRANCHED: u32 = 0x100;
}
mod order {
    pub const OUTPUT: u16 = 0;
    pub const OUTPUT_LAST: u16 = 1;
    pub const INPUT: u16 = 2;
    pub const INPUT_LAST: u16 = 3;
    pub const STORE: u16 = 4;
    pub const LOAD: u16 = 5;
    pub const NOTHING: u16 = 6;
    pub const STOP: u16 = 7;
}
/// Whose the address is: streams up to 3, and the memory. 4 is nobody's, and 5 and 7 are not in this chip.
const LAST_STREAM: u16 = 3;
const NOBODY: u16 = 4;
const REGISTERS: u16 = 5;
const SYSTEM: u16 = 6;
/// How many orders it does before it lets the rest of the machine go on, and for how long. The guest can write a program that never ends.
const AT_ONCE: usize = 64;
const REST: u64 = 10_000;
const GOES_ON: u16 = 0;

/// What goes with the address of a piece.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub len: u16,
    /// From the memory to the device.
    pub out: bool,
    pub last: bool,
    /// There is no piece: what was asked for before is to end now.
    pub flush: bool,
}
impl Piece {
    pub fn of(data: u64) -> Piece {
        Piece { len: data as u16, out: data & 1 << 16 != 0, last: data & 1 << 17 != 0, flush: data & 1 << 18 != 0 }
    }
    pub fn data(self) -> u64 {
        u64::from(self.len) | u64::from(self.out) << 16 | u64::from(self.last) << 17 | u64::from(self.flush) << 18
    }
}

state! {
    /// An order of the program, as it is in the memory: little endian.
    pub struct Order: "dbdma_cmd", version 1 {
        len: u16,
        what: u16,
        at: u32,
        /// Where to go on, or the word that is loaded or stored.
        with: u32,
        left: u16,
        status: u16,
    }
}
state! {
    pub struct Channel: "dbdma_channel", version 1 {
        registers: [u32; 16],
        order: Order,
        /// Whoever has it is at a piece.
        works: bool,
        last: bool,
        /// The status that it will have when that piece ends.
        then: Option<u32>,
    }
}
state! {
    pub struct DbdmaState: "dbdma", version 1 {
        channels: [Channel; 32],
        /// When it goes on.
        at: Option<Ns>,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// The channels that somebody has, one bit for each.
    pub used: u32,
}

pub struct Dbdma {
    used: u32,
    s: DbdmaState,
}

impl Order {
    const NEW: Order = Order { len: 0, what: 0, at: 0, with: 0, left: 0, status: 0 };
    fn read(at: u32, cx: &mut Cx) -> Order {
        let mut b = [0; 16];
        // What is no memory is read as zeros.
        if cx.memory().read(at.into(), &mut b).is_err() {
            b = [0; 16];
        }
        let half = |n: usize| u16::from_le_bytes([b[n], b[n + 1]]);
        let word = |n: usize| u32::from_le_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]);
        Order { len: half(0), what: half(2), at: word(4), with: word(8), left: half(12), status: half(14) }
    }
    fn write(&self, at: u32, cx: &mut Cx) {
        let mut b = [0; 16];
        b[..2].copy_from_slice(&self.len.to_le_bytes());
        b[2..4].copy_from_slice(&self.what.to_le_bytes());
        b[4..8].copy_from_slice(&self.at.to_le_bytes());
        b[8..12].copy_from_slice(&self.with.to_le_bytes());
        b[12..14].copy_from_slice(&self.left.to_le_bytes());
        b[14..].copy_from_slice(&self.status.to_le_bytes());
        let _ = cx.memory().write(at.into(), &b);
    }
}

impl Channel {
    const NEW: Channel = Channel { registers: [0; register::COUNT], order: Order::NEW, works: false, last: false, then: None };
    fn status(&mut self) -> &mut u32 {
        &mut self.registers[register::STATUS]
    }
    fn goes(&self) -> bool {
        const BOTH: u32 = status::RUN | status::ACTIVE;
        !self.works && self.registers[register::STATUS] & BOTH == BOTH
    }
    /// Two bits of the order say when: never, if the device says so, if it does not, and always.
    fn meets(&self, when: u16, select: usize) -> bool {
        let (mask, value) = (self.registers[select] >> 16 & 0xf, self.registers[select] & 0xf);
        let same = self.registers[register::STATUS] & mask == value & mask;
        match when & 3 {
            0 => false,
            1 => same,
            2 => !same,
            _ => true,
        }
    }
    fn waits(&self) -> bool {
        self.meets(self.order.what, register::WAIT)
    }
    fn load(&mut self, cx: &mut Cx) {
        self.order = Order::read(self.registers[register::NEXT], cx);
    }
    fn save(&mut self, cx: &mut Cx) {
        self.order.status = self.registers[register::STATUS] as u16;
        self.order.write(self.registers[register::NEXT], cx);
    }
    fn next(&mut self, cx: &mut Cx) {
        *self.status() &= !status::BRANCHED;
        self.registers[register::NEXT] = self.registers[register::NEXT].wrapping_add(16);
        self.load(cx);
    }
    fn branch(&mut self, cx: &mut Cx) {
        if self.meets(self.order.what >> 2, register::BRANCH) {
            // The original goes also to where no order can be.
            self.registers[register::NEXT] = self.order.with;
            *self.status() |= status::BRANCHED;
            self.load(cx);
        } else {
            self.next(cx);
        }
    }
}

impl Dbdma {
    fn interrupt(&self, n: usize, cx: &mut Cx) {
        // It only goes up here, and nobody at the other end can bring it down: what counts is that it went up.
        cx.set(n as u16, true);
        cx.set(n as u16, false);
    }
    fn told(&mut self, n: usize, cx: &mut Cx) {
        let c = &self.s.channels[n];
        if c.meets(c.order.what >> 4, register::INTERRUPT) {
            self.interrupt(n, cx);
        }
    }
    fn kill(&mut self, n: usize, cx: &mut Cx) {
        let s = self.s.channels[n].status();
        *s = *s & !status::ACTIVE | status::DEAD;
        self.interrupt(n, cx);
    }

    /// One order of a channel. Whether there may be another one at once.
    fn step(&mut self, n: usize, cx: &mut Cx) -> bool {
        let c = &mut self.s.channels[n];
        *c.status() &= !status::WAKE;
        let (what, key) = (c.order.what >> 12, c.order.what >> 8 & 7);
        match what {
            order::NOTHING => {
                if c.waits() {
                    return false;
                }
                c.save(cx);
                self.told(n, cx);
                self.s.channels[n].branch(cx);
                true
            }
            order::STOP => {
                *c.status() &= !status::ACTIVE;
                false
            }
            _ if key == NOBODY => {
                self.kill(n, cx);
                false
            }
            order::OUTPUT | order::OUTPUT_LAST | order::INPUT | order::INPUT_LAST => {
                if c.order.at == 0 || key > LAST_STREAM {
                    self.kill(n, cx);
                } else if self.used >> n & 1 != 0 {
                    c.last = matches!(what, order::OUTPUT_LAST | order::INPUT_LAST);
                    c.works = true;
                    let piece = Piece { len: c.order.len, out: what <= order::OUTPUT_LAST, last: c.last, flush: false };
                    cx.send(PIECES + n as u16, c.order.at.into(), piece.data());
                } else {
                    // Nobody has it: it stays there.
                    c.order.left = c.order.len;
                    c.save(cx);
                }
                false
            }
            order::STORE | order::LOAD => {
                if key >= REGISTERS && key != SYSTEM {
                    self.kill(n, cx);
                    return false;
                }
                let len = match c.order.len & 7 {
                    4.. => 4,
                    2 | 3 => 2,
                    _ => 1,
                };
                let at = u64::from(c.order.at & !(len as u32 - 1));
                let mut word = c.order.with.to_le_bytes();
                if what == order::LOAD {
                    let _ = cx.memory().read(at, &mut word[..len]);
                    c.order.with = u32::from_le_bytes(word);
                } else {
                    let _ = cx.memory().write(at, &word[..len]);
                }
                if c.waits() {
                    return false;
                }
                c.save(cx);
                *c.status() &= !status::FLUSH;
                self.told(n, cx);
                self.s.channels[n].next(cx);
                true
            }
            _ => false,
        }
    }
    fn run(&mut self, cx: &mut Cx) {
        for n in 0..CHANNELS {
            let mut more = AT_ONCE;
            while self.s.channels[n].goes() && self.step(n, cx) {
                more -= 1;
                if more == 0 {
                    self.later(REST, cx);
                    break;
                }
            }
        }
    }
    fn later(&mut self, ns: u64, cx: &mut Cx) {
        let at = cx.now().after(ns);
        self.s.at = Some(self.s.at.map_or(at, |a| a.min(at)));
        cx.wake(GOES_ON, self.s.at);
    }

    fn control(&mut self, n: usize, value: u32, cx: &mut Cx) {
        let c = &mut self.s.channels[n];
        let (mask, value) = (value >> 16, value & 0xffff);
        let on = |bit: u32| mask & value & bit != 0;
        // What it was going to have when the piece ends counts as what it has.
        let mut now = c.then.unwrap_or(*c.status());
        let mut flush = false;
        if on(status::RUN) {
            now |= status::RUN;
        } else if mask & status::RUN != 0 {
            now &= !(status::DEAD | status::RUN);
        }
        if on(status::WAKE) && now & status::RUN != 0 {
            now |= status::WAKE;
        }
        if mask & status::PAUSE != 0 {
            now = now & !status::PAUSE | value & status::PAUSE;
        }
        if on(status::FLUSH) {
            *c.status() |= status::FLUSH;
            flush = true;
        }
        if now & status::PAUSE != 0 || now & status::RUN == 0 {
            now &= !status::ACTIVE;
            // The piece ends while it is still seen to go on.
            flush = true;
        } else if mask & (status::RUN | status::PAUSE) != 0 || on(status::WAKE) {
            now |= status::ACTIVE;
        }
        if c.works && (flush || c.then.is_some()) {
            c.then = Some(now & !status::FLUSH);
            if flush {
                cx.send(PIECES + n as u16, 0, Piece { len: 0, out: false, last: false, flush: true }.data());
            }
            return;
        }
        *c.status() = now & !status::FLUSH;
    }
}

impl Device for Dbdma {
    const NAME: &'static str = "mac-dbdma";
    type Setup = Setup;
    type State = DbdmaState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Dbdma { used: setup.used, s: DbdmaState { channels: [const { Channel::NEW }; CHANNELS], at: None } })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("dbdma", (CHANNELS as u64) << SHIFT).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "piece-done", first: 0, count: CHANNELS as u16 }],
            lines_out: vec![Lines { name: "dbdma-irq", first: 0, count: CHANNELS as u16 }, Lines { name: "piece", first: PIECES, count: CHANNELS as u16 }],
        }
    }
    fn state(&mut self) -> &mut DbdmaState {
        &mut self.s
    }
    fn check(&self, s: &DbdmaState) -> Result<(), Refused> {
        let good = s.channels.iter().enumerate().all(|(n, c)| (!c.works || self.used >> n & 1 != 0) && (c.works || c.then.is_none()));
        if good { Ok(()) } else { Err(Refused::new("a channel that nobody has cannot be at work")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.wake(GOES_ON, self.s.at);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        // Whoever has a channel begins again too: a piece that it still ends is nobody's.
        self.s = DbdmaState { channels: [const { Channel::NEW }; CHANNELS], at: None };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let c = &self.s.channels[(place.at >> SHIFT) as usize % CHANNELS];
        let n = (place.at >> 2) as usize % register::COUNT;
        match n {
            // What it is told is read as what it is.
            register::CONTROL => c.registers[register::STATUS].into(),
            n if register::NOTHING.contains(&n) => 0,
            n => c.registers[n].into(),
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let n = (place.at >> SHIFT) as usize % CHANNELS;
        if place.at >> 6 & 1 != 0 {
            return;
        }
        let which = (place.at >> 2) as usize % register::COUNT;
        let c = &mut self.s.channels[n];
        if which == register::NEXT && *c.status() & status::ACTIVE != 0 {
            return;
        }
        c.registers[which] = value as u32;
        match which {
            register::CONTROL => self.control(n, value as u32, cx),
            register::NEXT => {
                c.registers[which] &= !0xf;
                c.load(cx);
            }
            _ => {}
        }
        // Also what it waits for may have changed.
        if self.s.channels[n].goes() {
            self.later(0, cx);
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.s.at = None;
        self.run(cx);
    }
    /// Whoever has the channel has ended a piece, and so many bytes of it are left.
    fn message(&mut self, line: u16, _: u64, left: u64, cx: &mut Cx) {
        let n = usize::from(line);
        let Some(c) = self.s.channels.get_mut(n).filter(|c| c.works) else { return };
        c.works = false;
        if !c.waits() {
            c.order.left = left as u16;
            c.save(cx);
            if c.last {
                *c.status() &= !status::FLUSH;
            }
            self.told(n, cx);
            self.s.channels[n].branch(cx);
        }
        let c = &mut self.s.channels[n];
        if let Some(then) = c.then.take() {
            *c.status() = then & !status::BRANCHED | *c.status() & status::BRANCHED;
        }
        if c.goes() {
            self.later(0, cx);
        }
    }
}
