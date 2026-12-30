// From: hw/block/fdc.c
// From: hw/block/fdc-isa.c
// From: hw/block/fdc-internal.h
// Public: 82078 CHMOS Single-Chip Floppy Disk Controller, Intel
//
// Copyright (c) 2003, 2007 Jocelyn Mayer
// Copyright (c) 2008 Hervé Poussineau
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
//! The controller of the floppy (82078) with its two drives.
//!
//! A command comes byte by byte, is carried out, and leaves its results to be read byte by byte. The sectors go by DMA (`crate::dma`), or by the port if the guest says so. Nobody waits for the drive of the
//! node: while a sector is on its way the controller says that it is busy, as a real one does while the disk turns.
//!
//! Each drive of `Request::Of` is one of the two, and what disk it has is asked with `Request::Medium`. A guest has no way to ask that what it wrote be safe: whoever serves the drive makes it so.
use crate::dma::Grant;
use oxhive_engine_base::*;

mod drive;
#[cfg(test)]
mod tests;

use drive::{Drive, SECTOR, Sought};
pub use drive::Takes;

pub static KIND: Kind = Kind::of::<Floppy>();

choice! {
    enum Phase { Command = 1, Execution = 2, Result = 3 }
}
choice! {
    /// What is done with the sectors.
    enum Way { Write = 0, Read = 1, Verify = 2, Equal = 3, LowOrEqual = 4, HighOrEqual = 5 }
}

state! {
    /// What a guest can notice of it.
    pub struct FloppyState: "isa-fdc", version 1 {
        interrupts: bool,
        /// Motors and drive, as they are read in the second register.
        motors: u8,
        /// The registers that the guest writes.
        output: u8,
        tape: u8,
        rate: u8,
        main: u8,
        status0: u8,
        /// The drive that is chosen.
        chosen: u8,
        phase: Phase,
        /// The command, or its results.
        bytes: [u8; 20],
        /// How many bytes of the command, of the results or of the sectors have gone, and how many there are.
        done: u32,
        all: u32,
        way: Way,
        /// It goes on on the other side.
        both_sides: bool,
        last: u8,
        /// One sector, whether it is the one that is under the head, and how many bytes of it are being written.
        sector: Buffer,
        loaded: bool,
        writing: u32,
        grant: Option<Grant>,
        /// The count of the 8237 has ended.
        counted: bool,
        /// When a sector passes under the head.
        passes: Option<Ns>,
        /// How many times it still has to say that it was reset.
        resets: u8,
        /// Only kept, to be given back.
        times: [u8; 2],
        config: u8,
        precompensation: u8,
        locked: bool,
        power: u8,
        drives: [Drive; 2],
        next: Ask,
        /// The request that is under way: for which drive, and where in it.
        work: Option<Ask>,
        work_for: u8,
        work_at: u64,
    }
}

mod output {
    pub const RUNS: u8 = 4;
    pub const DMA: u8 = 8;
    pub const MOTOR_0: u8 = 0x10;
    pub const MOTOR_1: u8 = 0x20;
}
/// The bit of the tape register that swaps the drives.
const SWAPS: u8 = 4;
mod rate {
    pub const RATE: u8 = 3;
    pub const SLEEPS: u8 = 0x40;
    pub const RESET: u8 = 0x80;
}
mod main {
    pub const BUSY: u8 = 0x10;
    pub const BY_PORT: u8 = 0x20;
    /// The next byte is for the guest.
    pub const TO_GUEST: u8 = 0x40;
    pub const READY: u8 = 0x80;
}
mod status0 {
    pub const SIDE: u8 = 4;
    pub const SOUGHT: u8 = 0x20;
    pub const FAILED: u8 = 0x40;
    pub const NO_COMMAND: u8 = 0x80;
    pub const CHANGED: u8 = 0xc0;
}
mod status1 {
    pub const NO_MARK: u8 = 1;
    pub const READ_ONLY: u8 = 2;
    pub const NO_SECTOR: u8 = 0x80;
}
mod status2 {
    pub const NOT_FOUND: u8 = 4;
    pub const EQUAL: u8 = 8;
}

/// What it says after it is reset, one for each drive that there could be.
const RESETS: u8 = 4;
const VERSION: u8 = 0x90;
const PART: u8 = 0x41;
/// Implied seeks, and no FIFO.
const CONFIG: u8 = 0x60;
/// Fifty sectors in a second pass under the head.
const PASS: u64 = Ns::SECOND / 50;

pub const IRQ: u16 = 0;
/// It asks for the DMA by this line, and says by it how much it copied.
pub const DMA: u16 = 1;

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// `None`: what the first disk is.
    pub drives: [Option<Takes>; 2],
    /// If there is no disk to know it by.
    pub fallback: Takes,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { drives: [None, Some(Takes::Nothing)], fallback: Takes::F288 }
    }
}

pub struct Floppy {
    setup: Setup,
    s: FloppyState,
}

/// How many bytes come after the first one.
fn more(command: u8) -> u32 {
    match command {
        0x4e => 17,
        0xcd => 10,
        0x13 => 3,
        0x8e => 5,
        0x0f | 0x03 | 0x17 | 0x8f | 0xcf => 2,
        0x07 | 0x04 | 0x12 | 0x33 => 1,
        0x08 | 0x2e | 0x0e | 0x10 | 0x18 | 0x14 | 0x94 => 0,
        _ => match command & 0xbf {
            0x0d => 5,
            0x02 => 8,
            0x0a => 1,
            _ => match command & 0x1f {
                0x05 | 0x06 | 0x09 | 0x0c | 0x11 | 0x16 | 0x19 | 0x1d => 8,
                _ => 0,
            },
        },
    }
}

fn new_state(setup: &Setup, next: Ask) -> FloppyState {
    FloppyState {
        interrupts: false,
        motors: 0,
        output: 0,
        tape: 0,
        rate: 0,
        main: 0,
        status0: 0,
        chosen: 0,
        phase: Phase::Command,
        bytes: [0; 20],
        done: 0,
        all: 1,
        way: Way::Write,
        both_sides: false,
        last: 0,
        sector: Buffer::new(SECTOR),
        loaded: false,
        writing: 0,
        grant: None,
        counted: false,
        passes: None,
        resets: 0,
        times: [0; 2],
        config: CONFIG,
        precompensation: 0,
        locked: false,
        power: 0,
        drives: setup.drives.map(|d| Drive::new(d.unwrap_or(setup.fallback))),
        next,
        work: None,
        work_for: 0,
        work_at: 0,
    }
}

impl Floppy {
    /// Which drive answers to that number.
    fn drive_of(&self, n: u8) -> usize {
        usize::from((n & 1) ^ u8::from(self.s.tape & SWAPS != 0))
    }
    fn drive(&mut self) -> &mut Drive {
        let n = self.drive_of(self.s.chosen);
        &mut self.s.drives[n]
    }

    fn interrupt(&mut self, cx: &mut Cx) {
        self.s.interrupts = true;
        self.s.resets = 0;
        cx.set(IRQ, true);
    }
    fn no_interrupt(&mut self, cx: &mut Cx) {
        self.s.status0 = 0;
        self.s.interrupts = false;
        cx.set(IRQ, false);
    }

    fn wait_for_command(&mut self) {
        self.s.phase = Phase::Command;
        (self.s.done, self.s.all) = (0, 1);
        self.s.main = self.s.main & !(main::BUSY | main::TO_GUEST) | main::READY;
    }
    fn results(&mut self, bytes: &[u8]) {
        self.s.bytes[..bytes.len()].copy_from_slice(bytes);
        self.s.phase = Phase::Result;
        (self.s.done, self.s.all) = (0, bytes.len() as u32);
        self.s.main |= main::BUSY | main::READY | main::TO_GUEST;
    }

    /// The controller begins again. The disks stay where they are.
    fn restart(&mut self, interrupts: bool, cx: &mut Cx) {
        self.no_interrupt(cx);
        self.leave_work(cx);
        self.s.motors = 0xc0;
        self.s.chosen = 0;
        self.s.output = output::RUNS | output::DMA;
        self.s.main = main::READY;
        self.s.resets = 0;
        self.s.both_sides = false;
        self.s.way = Way::Write;
        self.s.passes = None;
        cx.wake(0, None);
        for d in &mut self.s.drives {
            d.seek(0, 0, 1);
        }
        self.wait_for_command();
        if interrupts {
            self.s.status0 = status0::CHANGED;
            self.interrupt(cx);
            self.s.resets = RESETS;
        }
    }
    /// What was under way does not matter any more.
    fn leave_work(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.work.take() {
            cx.forget(ask);
        }
        self.s.grant = None;
        self.s.loaded = false;
        self.s.writing = 0;
        cx.set(DMA, false);
    }

    fn watch(&mut self, n: usize, cx: &mut Cx) {
        let ask = self.s.next.take();
        self.s.drives[n].asked = Some(ask);
        self.ask_medium(n, ask, cx);
    }
    fn ask_medium(&self, n: usize, ask: Ask, cx: &mut Cx) {
        cx.ask(ask, Request::Of { drive: n as u8, what: Box::new(Request::Medium { seen: self.s.drives[n].seen }) });
    }

    /// The end of a transfer, well or badly.
    fn stop(&mut self, how: u8, status1: u8, status2: u8, cx: &mut Cx) {
        let drive = self.drive();
        let (track, side, sector) = (drive.track, drive.side, drive.sector);
        self.stop_at([track, side, sector], how, status1, status2, cx);
    }
    fn stop_at(&mut self, at: [u8; 3], how: u8, status1: u8, status2: u8, cx: &mut Cx) {
        let side = if self.drive().side != 0 { status0::SIDE } else { 0 };
        self.s.status0 = self.s.status0 & !7 | self.s.chosen | side | how;
        self.leave_work(cx);
        self.s.main &= !main::BY_PORT;
        self.results(&[self.s.status0, status1, status2, at[0], at[1], at[2], 2]);
        self.interrupt(cx);
    }

    /// The head goes to the next sector. False at the end of the track, or of the cylinder.
    fn next_sector(&mut self) -> bool {
        let (last, both) = (self.s.last, self.s.both_sides);
        let d = self.drive();
        let (mut side, mut track, mut sector) = (d.side, d.track, d.sector);
        let (mut goes_on, mut sought) = (true, false);
        if sector < d.sectors && sector != last {
            sector += 1;
        } else {
            sector = 1;
            if both && side == 0 && d.two_sides {
                side = 1;
            } else {
                goes_on = both && d.two_sides;
                if both {
                    side = 0;
                }
                track = track.wrapping_add(1);
                sought = true;
            }
        }
        d.seek(side, track, sector);
        if sought {
            self.s.status0 |= status0::SOUGHT;
        }
        self.s.loaded = false;
        goes_on
    }

    fn start(&mut self, way: Way, cx: &mut Cx) {
        let c = self.s.bytes;
        self.s.chosen = c[1] & 1;
        let at = [c[2], c[3], c[4]];
        let rate = self.s.rate & rate::RATE;
        let d = self.drive();
        let (sought, wrong_rate, read_only) = (d.seek(c[3], c[2], c[4]), d.rate != rate, d.read_only);
        match sought {
            Sought::NoTrack => return self.stop_at(at, status0::FAILED, 0, 0, cx),
            Sought::NoSector => return self.stop_at(at, status0::FAILED, status1::NO_SECTOR, 0, cx),
            Sought::Moved => self.s.status0 |= status0::SOUGHT,
            Sought::Here => {}
        }
        if wrong_rate {
            return self.stop_at(at, status0::FAILED, status1::NO_MARK, 0, cx);
        }
        self.s.way = way;
        self.s.both_sides = c[0] & 0x80 != 0;
        self.s.last = c[6];
        self.s.done = 0;
        self.s.all = if c[5] == 0 {
            c[8].into()
        } else {
            // Up to the last sector that it says, and all of the other side.
            let Some(sectors) = (u32::from(c[6]) + 1).checked_sub(c[4].into()) else {
                return self.stop_at(at, status0::FAILED, status1::NO_MARK, 0, cx);
            };
            (128 << c[5].min(7)) * (sectors + if self.s.both_sides { u32::from(c[6]) } else { 0 })
        };
        if way == Way::Write && read_only {
            return self.stop(status0::FAILED | status0::SOUGHT, status1::READ_ONLY, 0, cx);
        }
        (self.s.loaded, self.s.counted, self.s.writing) = (false, false, 0);
        self.s.main &= !main::READY;
        if self.s.output & output::DMA != 0 {
            if way != Way::Verify {
                cx.set(DMA, true);
            }
            return self.go(cx);
        }
        self.s.main |= main::BY_PORT;
        if self.s.all == 0 {
            return self.stop(0, 0, 0, cx);
        }
        if way == Way::Write {
            if let Some(s) = self.s.sector.piece(0, SECTOR) {
                s.fill(0);
            }
            self.s.main |= main::READY;
            self.interrupt(cx);
        } else {
            self.s.main |= main::TO_GUEST;
            self.load(cx);
        }
    }

    fn is_by_port(&self) -> bool {
        self.s.main & main::BY_PORT != 0
    }

    /// Brings the sector that is under the head.
    fn load(&mut self, cx: &mut Cx) {
        match self.drive().at() {
            Some(at) => self.work(at, cx),
            None => self.loaded(None, cx),
        }
    }
    fn loaded(&mut self, bytes: Option<&[u8]>, cx: &mut Cx) {
        if let Some(sector) = self.s.sector.piece(0, SECTOR) {
            match bytes.filter(|b| b.len() == SECTOR) {
                Some(b) => sector.copy_from_slice(b),
                // The disk is smaller than its form.
                None => sector.fill(0),
            }
        }
        self.s.loaded = true;
        if self.is_by_port() {
            self.s.main |= main::READY;
            if self.s.done == 0 {
                self.interrupt(cx);
            }
        }
    }
    /// Writes the sector where the head is, with so many bytes that are new.
    fn store(&mut self, new: usize, cx: &mut Cx) {
        self.s.writing = new as u32;
        match self.drive().at() {
            Some(at) => self.work(at, cx),
            None => self.stop(status0::FAILED | status0::SOUGHT, 0, 0, cx),
        }
    }
    fn work(&mut self, at: u64, cx: &mut Cx) {
        self.s.work = Some(self.s.next.take());
        (self.s.work_for, self.s.work_at) = (self.drive_of(self.s.chosen) as u8, at);
        self.ask_work(cx);
    }
    /// If there are new bytes it is to write them, and to write the same once more in the same place does no harm.
    fn ask_work(&self, cx: &mut Cx) {
        let Some(ask) = self.s.work else { return };
        let at = self.s.work_at;
        let what = if self.s.writing != 0 { Request::Write { at, bytes: self.s.sector.as_slice().into() } } else { Request::Read { at, len: SECTOR as u32 } };
        cx.ask(ask, Request::Of { drive: self.s.work_for, what: Box::new(what) });
    }

    /// Goes on with a transfer by DMA, as far as it can go now.
    fn go(&mut self, cx: &mut Cx) {
        while self.s.phase == Phase::Execution && self.s.passes.is_none() && !self.is_by_port() && self.s.work.is_none() {
            let compares = matches!(self.s.way, Way::Equal | Way::LowOrEqual | Way::HighOrEqual);
            if self.s.done >= self.s.all || self.s.counted {
                return self.stop(0, 0, if compares { status2::NOT_FOUND } else { 0 }, cx);
            }
            let from = self.s.done as usize % SECTOR;
            let mut n = (SECTOR - from).min((self.s.all - self.s.done) as usize);
            if self.s.way != Way::Verify {
                let Some(left) = self.s.grant.as_ref().map(Grant::left) else { return };
                n = n.min(left);
                if !self.s.loaded && (self.s.way != Way::Write || n < SECTOR) {
                    self.load(cx);
                    continue;
                }
                let s = &mut self.s;
                let Some(grant) = &mut s.grant else { return };
                let mut hers = [0; SECTOR];
                match s.way {
                    Way::Read => grant.write(cx.memory(), &s.sector.as_slice()[from..from + n]),
                    Way::Write => match s.sector.piece(from, n) {
                        Some(piece) => grant.read(cx.memory(), piece),
                        None => return,
                    },
                    _ => grant.read(cx.memory(), &mut hers[..n]),
                };
                s.counted = grant.left() == 0;
                grant.moved(cx, DMA, n);
                if s.way == Way::Write {
                    self.store(n, cx);
                    continue;
                }
                if compares {
                    let mine = &s.sector.as_slice()[from..from + n];
                    let all = |f: fn(u8, u8) -> bool| mine.iter().zip(&hers).all(|(m, h)| *m == 0xff || *h == 0xff || f(*m, *h));
                    let found = if all(|m, h| m == h) {
                        Some(status2::EQUAL)
                    } else {
                        (s.way == Way::LowOrEqual && all(|m, h| m <= h) || s.way == Way::HighOrEqual && all(|m, h| m >= h)).then_some(0)
                    };
                    if let Some(status2) = found {
                        return self.stop(0, 0, status2, cx);
                    }
                }
            }
            self.s.done += n as u32;
            if (self.s.done as usize).is_multiple_of(SECTOR) && !self.next_sector() {
                return self.stop(0, 0, if compares { status2::NOT_FOUND } else { 0 }, cx);
            }
        }
    }

    /// The sector has been written.
    fn stored(&mut self, cx: &mut Cx) {
        self.s.done = self.s.done.saturating_add(std::mem::take(&mut self.s.writing));
        let goes_on = !(self.s.done as usize).is_multiple_of(SECTOR) || self.next_sector();
        if self.s.done >= self.s.all || !goes_on {
            return self.stop(0, 0, 0, cx);
        }
        if self.is_by_port() {
            self.s.main |= main::READY;
        } else {
            self.go(cx);
        }
    }

    fn read_data(&mut self, cx: &mut Cx) -> u8 {
        self.s.rate &= !rate::SLEEPS;
        if self.s.main & (main::READY | main::TO_GUEST) != main::READY | main::TO_GUEST {
            return 0;
        }
        let at = self.s.done as usize;
        self.s.done += 1;
        let ends = self.s.done >= self.s.all;
        if self.s.phase == Phase::Result {
            if ends {
                self.wait_for_command();
                self.no_interrupt(cx);
            }
            return self.s.bytes[at % 20];
        }
        let value = self.s.sector.as_slice()[at % SECTOR];
        if ends {
            self.stop(0, 0, 0, cx);
        } else if (at + 1).is_multiple_of(SECTOR) {
            if self.next_sector() {
                self.s.main &= !main::READY;
                self.load(cx);
            } else {
                self.stop(status0::FAILED, status1::NO_SECTOR, 0, cx);
            }
        }
        value
    }

    fn write_data(&mut self, value: u8, cx: &mut Cx) {
        if self.s.output & output::RUNS == 0 || self.s.main & (main::READY | main::TO_GUEST) != main::READY {
            return;
        }
        self.s.rate &= !rate::SLEEPS;
        let at = self.s.done as usize;
        if self.s.phase == Phase::Execution {
            let at = (at % SECTOR + self.s.writing as usize) % SECTOR;
            if let Some([b]) = self.s.sector.piece(at, 1) {
                *b = value;
            }
            self.s.writing += 1;
            if at + 1 == SECTOR || self.s.done + self.s.writing >= self.s.all {
                self.s.main &= !main::READY;
                self.store(self.s.writing as usize, cx);
            }
            return;
        }
        self.s.bytes[at % 20] = value;
        self.s.done += 1;
        if at == 0 {
            self.s.all = more(value) + 1;
            self.s.main |= main::BUSY;
        }
        if self.s.done >= self.s.all {
            self.s.main &= !main::READY;
            self.s.phase = Phase::Execution;
            self.command(cx);
        }
    }
    fn command(&mut self, cx: &mut Cx) {
        let c = self.s.bytes;
        let tracks = [0, 1].map(|n| self.s.drives[self.drive_of(n)].track);
        let sectors = self.drive().sectors;
        let locked = u8::from(self.s.locked) << 7 | self.drive().perpendicular << 2;
        match c[0] {
            // Without a sector: it only says so.
            0x0f | 0x8f | 0xcf | 0x07 => {
                self.s.chosen = c[1] & 1;
                let d = self.drive();
                match c[0] {
                    0x0f => d.seek(d.side, c[2], d.sector),
                    0x8f => d.seek(d.side, d.track.saturating_sub(c[2]), d.sector),
                    0xcf => {
                        let most = d.tracks.saturating_sub(1);
                        d.seek(d.side, d.track.saturating_add(c[2]).min(most), d.sector)
                    }
                    _ => d.seek(0, 0, 1),
                };
                self.wait_for_command();
                self.s.status0 |= status0::SOUGHT;
                self.interrupt(cx);
            }
            0x08 => {
                let track = self.drive().track;
                let status = if self.s.resets > 0 {
                    self.s.resets -= 1;
                    status0::CHANGED + RESETS - 1 - self.s.resets
                } else if !self.s.interrupts {
                    return self.results(&[status0::NO_COMMAND]);
                } else {
                    self.s.status0 & !7 | self.s.chosen
                };
                self.results(&[status, track]);
                self.no_interrupt(cx);
                self.s.status0 = status0::CHANGED;
            }
            0x4e => {
                for (n, track) in [(0, c[3]), (1, c[4])] {
                    let n = self.drive_of(n);
                    self.s.drives[n].track = track;
                }
                self.s.times = [c[7], c[8]];
                self.s.locked = c[10] & 0x80 != 0;
                (self.s.config, self.s.precompensation, self.s.power) = (c[11], c[12], c[13]);
                let d = self.drive();
                (d.sectors, d.perpendicular) = (c[9], c[10] >> 2 & 15);
                self.wait_for_command();
            }
            0x2e => {
                let [a, b] = self.s.times;
                self.results(&[0, 0, tracks[0], tracks[1], 0, 0, a, b, sectors, locked, self.s.config, self.s.precompensation, self.s.power, 0, 0]);
            }
            0x0e => {
                let [a, b] = self.s.times;
                let dma = u8::from(self.s.output & output::DMA != 0);
                self.results(&[tracks[0], tracks[1], 0, 0, a, b << 1 | dma, sectors, locked, self.s.config, self.s.precompensation]);
            }
            0x03 => {
                self.s.times = [c[1] >> 4, c[2] >> 1];
                self.s.output = if c[2] & 1 != 0 { self.s.output & !output::DMA } else { self.s.output | output::DMA };
                self.wait_for_command();
            }
            0x04 => {
                self.s.chosen = c[1] & 1;
                let chosen = self.s.chosen;
                let d = self.drive();
                d.side = c[1] >> 2 & 1;
                let status = u8::from(d.read_only) << 6 | u8::from(d.track == 0) << 4 | d.side << 2 | chosen | 0x28;
                self.results(&[status]);
            }
            0x12 => {
                if c[1] & 0x80 != 0 {
                    self.drive().perpendicular = c[1] & 7;
                }
                self.wait_for_command();
            }
            0x13 => {
                (self.s.config, self.s.precompensation) = (c[2], c[3]);
                self.wait_for_command();
            }
            0x17 => {
                self.s.power = c[1];
                self.results(&[c[1]]);
            }
            0x33 => self.wait_for_command(),
            0x8e if c[5] & 0xc0 == 0xc0 => self.results(&[c[1], c[1], 0, 0]),
            0x8e => self.wait_for_command(),
            0x14 | 0x94 => {
                self.s.locked = c[0] & 0x80 != 0;
                self.results(&[u8::from(self.s.locked) << 4]);
            }
            0x10 => self.results(&[VERSION]),
            0x18 => self.results(&[PART]),
            n if n & 0xbf == 0x0d => {
                // The sectors are left as they are: the original does not write them either.
                self.s.chosen = c[1] & 1;
                self.drive().sectors = c[3];
                self.stop(0, 0, 0, cx);
            }
            n if n & 0xbf == 0x0a => {
                self.drive().side = c[1] >> 2 & 1;
                self.s.passes = Some(cx.now().after(PASS));
                cx.wake(0, self.s.passes);
            }
            n if n & 0xbf == 0x02 => self.start(Way::Read, cx),
            n => match n & 0x1f {
                0x06 => self.start(Way::Read, cx),
                0x05 => self.start(Way::Write, cx),
                0x16 => self.start(Way::Verify, cx),
                0x11 => self.start(Way::Equal, cx),
                0x19 => self.start(Way::LowOrEqual, cx),
                0x1d => self.start(Way::HighOrEqual, cx),
                // Sectors marked as deleted: there are none.
                0x09 | 0x0c => self.stop(status0::FAILED | status0::SOUGHT, 0, 0, cx),
                _ => self.results(&[status0::NO_COMMAND]),
            },
        }
    }

    fn write_output(&mut self, value: u8, cx: &mut Cx) {
        if value & output::RUNS != 0 && self.s.output & output::RUNS == 0 {
            self.restart(true, cx);
            self.s.rate &= !rate::SLEEPS;
        } else if value & output::RUNS == 0 && self.s.phase == Phase::Execution {
            // It stops as soon as it is told to, and not when it is let go: nothing goes to memory in between.
            self.leave_work(cx);
            self.s.main &= !main::BY_PORT;
            self.s.passes = None;
            cx.wake(0, None);
            self.wait_for_command();
        }
        let one = |bit: u8, as_bit: u8| if value & bit != 0 { as_bit } else { 0 };
        self.s.motors = self.s.motors & !0x23 | one(output::MOTOR_0, 1) | one(output::MOTOR_1, 2) | one(1, 0x20);
        self.s.chosen = value & 1;
        self.s.output = value;
    }
}

impl Device for Floppy {
    const NAME: &'static str = "isa-fdc";
    type Setup = Setup;
    type State = FloppyState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "fdtypeA", kind: "text", about: "the first drive: 144, 288, 120, none, or auto, what its first disk is (auto)" },
        Opt { name: "fdtypeB", kind: "text", about: "the second one (none)" },
        Opt { name: "fallback", kind: "text", about: "what auto is without a disk (288)" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let usual = Setup::default();
        let one = |name: &str, usual: Option<Takes>| match options.text(name) {
            None => Ok(usual),
            Some("auto") => Ok(None),
            Some(text) => Takes::of(text).map(Some).ok_or_else(|| Refused::new(format!("{name}={text}: it is 144, 288, 120, none or auto"))),
        };
        let fallback = one("fallback", Some(usual.fallback))?.ok_or_else(|| Refused::new("Cannot choose a fallback FDrive type of 'auto'"))?;
        Ok(Setup { drives: [one("fdtypeA", usual.drives[0])?, one("fdtypeB", usual.drives[1])?], fallback })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Floppy { s: new_state(&setup, Ask(1)), setup })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        Shape {
            // The first port of the eight is of nobody, and the seventh is of the IDE.
            areas: vec![area("fdc", 5), area("fdc-7", 1)],
            lines_in: vec![Lines { name: "dack", first: 0, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: IRQ, count: 1 }, Lines { name: "dreq", first: DMA, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut FloppyState {
        &mut self.s
    }

    fn check(&self, s: &FloppyState) -> Result<(), Refused> {
        let asks = [s.work, s.drives[0].asked, s.drives[1].asked];
        let counts = match s.phase {
            Phase::Command | Phase::Result => s.done < s.all && s.all <= 20 && s.work.is_none() && s.main & main::BY_PORT == 0,
            Phase::Execution => s.done as usize / SECTOR <= 0x1_0000 && s.all as usize / SECTOR <= 0x1_0000,
        };
        let good = counts
            && s.sector.as_slice().len() == SECTOR
            && s.writing as usize <= SECTOR - s.done as usize % SECTOR
            && s.chosen < 2
            && s.work_for < 2
            && s.resets <= RESETS
            && s.drives.iter().all(Drive::check)
            && asks.iter().flatten().all(|a| *a < s.next)
            && (0..3).all(|n| asks[n].is_none() || !asks[..n].contains(&asks[n]));
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.set(IRQ, self.s.interrupts);
        cx.set(DMA, self.s.phase == Phase::Execution && self.s.passes.is_none() && !self.is_by_port() && self.s.way != Way::Verify);
        cx.wake(0, self.s.passes);
        for n in 0..2 {
            if let Some(ask) = self.s.drives[n].asked {
                self.ask_medium(n, ask, cx);
            }
        }
        self.ask_work(cx);
    }

    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.work, self.s.drives[0].asked, self.s.drives[1].asked].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(&self.setup, self.s.next);
        self.restart(false, cx);
        for n in 0..2 {
            if self.s.drives[n].is_there() {
                self.watch(n, cx);
            }
        }
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let value = match (place.area, place.at) {
            (0, 0) => self.s.motors,
            (0, 1) => self.s.output | self.s.chosen,
            (0, 2) => self.s.tape,
            (0, 3) => {
                self.s.rate &= !rate::SLEEPS;
                self.s.output |= output::RUNS;
                self.s.main
            }
            (0, _) => self.read_data(cx),
            _ => u8::from(self.drive().changed) << 7,
        };
        value.into()
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        let runs = self.s.output & output::RUNS != 0;
        match (place.area, place.at) {
            (0, 1) => self.write_output(value, cx),
            (0, 2) if runs => self.s.tape = value & SWAPS,
            (0, 3) if runs => {
                if value & (rate::RESET | rate::SLEEPS) != 0 {
                    self.restart(true, cx);
                }
                self.s.rate = value;
            }
            (0, 4) => self.write_data(value, cx),
            (1, _) if runs => self.s.rate = self.s.rate & !rate::RATE | value & rate::RATE,
            _ => {}
        }
    }

    fn message(&mut self, _line: u16, at: u64, data: u64, cx: &mut Cx) {
        self.s.grant = Grant::of(at, data);
        self.go(cx);
    }

    /// A sector passes under the head, and says which one it is.
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.s.passes = None;
        let rate = self.s.rate & rate::RATE;
        let d = self.drive();
        if d.sectors != 0 {
            d.sector = d.sector % d.sectors + 1;
        }
        if d.rate == rate { self.stop(0, 0, 0, cx) } else { self.stop(status0::FAILED, status1::NO_MARK, 0, cx) }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.work == Some(ask) {
            self.s.work = None;
            if self.s.writing == 0 {
                self.loaded(if let Answer::Bytes(b) = answer { Some(b) } else { None }, cx);
                self.go(cx);
            } else if *answer == Answer::Done {
                self.stored(cx);
            } else {
                self.stop(status0::FAILED | status0::SOUGHT, 0, 0, cx);
            }
        } else if let Some(n) = (0..2).find(|n| self.s.drives[*n].asked == Some(ask)) {
            self.s.drives[n].asked = None;
            match *answer {
                Answer::Medium { change, bytes, read_only } => {
                    let any = self.setup.drives[n].is_none() && self.s.drives[n].seen == 0;
                    self.s.drives[n].put_in(change, bytes, read_only, any);
                }
                // It has nothing that keeps the disk in.
                Answer::OpenPlease { .. } => {}
                // There is nobody: the drive stays as it is.
                _ => return,
            }
            self.watch(n, cx);
        }
    }
}
