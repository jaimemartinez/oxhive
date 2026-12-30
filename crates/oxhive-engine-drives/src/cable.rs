// From: hw/ide/core.c
// From: hw/ide/pci.c
// Public: Programming Interface for Bus Master IDE Controller, Intel, revision 1.0
//
// Release 10.0.16 of QEMU.
//
// QEMU IDE disk and CD/DVD-ROM Emulator
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2006 Openedhand Ltd.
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
//! A cable of IDE: the ports of its two drives, and the engine that moves their bytes without the program (bus master).
//!
//! What was asked of a drive before a reset is waited for, and until then the drive says that it is busy.
use crate::around::{Around, Writes, gather};
use crate::ata::{self, Act, AtaState, CD_SECTOR, Drive, MOST_MULTIPLE, RAW_SECTOR, SECTOR, TO_GUEST, status};
use crate::job::{self, Job, Went, What};
use oxhive_engine_base::{Answer, Ask, Beyond, Buffer, Pieces, Refused, Request, Tell, choice, state};

/// The most that goes in one piece by program.
const ROOM: usize = 1 << 16;
const PACKET: usize = 12;

mod control {
    pub const QUIET: u8 = 2;
    pub const RESET: u8 = 4;
    /// The registers show what was written before.
    pub const BEFORE: u8 = 0x80;
}
mod master {
    pub const START: u8 = 1;
    pub const OF_GUEST: u8 = 9;
    pub const ACTIVE: u8 = 1;
    pub const ERROR: u8 = 2;
    pub const SAYS: u8 = 4;
    /// Which drives can do it, as the guest noted.
    pub const NOTES: u8 = 0x60;
    /// The table of pieces has one page at most.
    pub const TABLE: u32 = 4096;
}

choice! {
    /// How far the command under way is.
    enum How {
        /// The guest is to write a packet, to take bytes or to give them.
        Packet = 0,
        Gives = 1,
        Takes = 2,
        /// The drive below was asked for bytes, or given them, or told to make them safe.
        Brings = 3,
        Puts = 4,
        Saves = 5,
        /// By bus master: the guest has not started it, or it is under way.
        Waits = 6,
        Moves = 7,
        /// Without bytes.
        Empties = 8,
    }
}
choice! {
    enum Source { Drive = 0, Reply = 1, GivenBack = 2 }
}
state! {
    /// A command under way.
    struct Doing: "ide-doing", version 1 {
        unit: u8,
        packet: bool,
        how: How,
        source: Source,
        write: bool,
        raw: bool,
        safe: bool,
        /// Of the drive, in bytes.
        at: u64,
        /// Those of the guest: all, and how many went.
        len: u64,
        done: u64,
        /// The most in each piece, by program.
        block: u32,
        /// The table of the guest had more than was needed.
        longer: bool,
    }
}
state! {
    pub struct CableState: "ide", version 1 {
        /// Also one that is not there has registers.
        drives: Vec<AtaState>,
        looks: [Option<Ask>; 2],
        unit: u8,
        control: u8,
        /// It wants the attention of the processor.
        pub says: bool,
        doing: Option<Doing>,
        job: Option<Job>,
        /// What the guest does not want any more and has not ended.
        /// And of which drive.
        waits: Vec<(u8, Job)>,
        resetting: bool,
        bytes: Buffer,
        from: u32,
        to: u32,
        command: u8,
        status: u8,
        table: u32,
        /// The next piece of the table.
        next: u32,
    }
}

impl Doing {
    fn new(unit: u8, packet: bool, how: How) -> Doing {
        Doing { unit, packet, how, source: Source::Drive, write: false, raw: false, safe: false, at: 0, len: 0, done: 0, block: 0, longer: false }
    }
    /// How many bytes go in the next piece by program.
    fn piece(&self) -> u64 {
        let left = self.len.saturating_sub(self.done);
        // Only the last one may be odd.
        if left <= self.block.into() { left } else { u64::from(self.block & !1).max(2) }
    }
    /// The sectors of a CD that the next piece touches, and how many bytes each one gives.
    fn sectors(&self) -> (u64, u64, u64) {
        let size = if self.raw { RAW_SECTOR } else { CD_SECTOR };
        let first = self.done / size;
        (first, (self.done + self.piece()).div_ceil(size) - first, size)
    }
}

/// One that is not there.
fn nobody() -> ata::Setup {
    ata::Setup::default()
}

impl CableState {
    pub fn new(setup: &[Option<ata::Setup>]) -> CableState {
        let mut s = CableState {
            drives: (0..2).map(|n| AtaState::new(setup.get(n).and_then(Option::as_ref).unwrap_or(&nobody()))).collect(),
            looks: [None; 2],
            unit: 0,
            control: 0,
            says: false,
            doing: None,
            job: None,
            waits: Vec::new(),
            resetting: false,
            bytes: Buffer::new(0),
            from: 0,
            to: 0,
            command: 0,
            status: 0,
            table: 0,
            next: 0,
        };
        s.unsigned(setup);
        s
    }
    /// What is read where there is no drive.
    fn unsigned(&mut self, setup: &[Option<ata::Setup>]) {
        for (n, d) in self.drives.iter_mut().enumerate() {
            if setup.get(n).is_none_or(Option::is_none) {
                (d.low[0], d.high[0]) = (0xff, 0xff);
            }
        }
    }
    pub fn check(&self, setup: &[Option<ata::Setup>]) -> Result<(), Refused> {
        self.drives.iter().try_for_each(AtaState::check)?;
        let room = self.bytes.as_slice().len();
        let there = |n: u8| setup.get(usize::from(n)).is_some_and(Option::is_some);
        let doing = |d: &Doing| {
            let program = matches!(d.how, How::Gives | How::Takes | How::Brings | How::Puts | How::Saves);
            let own = d.how == How::Packet && d.packet && room >= PACKET || !program || d.source == Source::Reply || d.block > 0 && d.block as usize <= ROOM;
            // What is asked for is known only with it.
            let asks = matches!(d.how, How::Brings | How::Puts | How::Saves | How::Moves | How::Empties);
            there(d.unit) && own && asks == self.job.is_some() && d.at <= job::FARTHEST && d.len <= job::LONGEST && d.done <= d.len && (d.source != Source::Reply || d.len <= room as u64)
        };
        let good = self.drives.len() == 2
            && self.unit < 2
            && room <= ROOM
            && self.from <= self.to
            && self.to as usize <= room
            && self.waits.len() <= 2
            && self.job.iter().chain(self.waits.iter().map(|w| &w.1)).all(|j| j.good(room))
            && self.waits.iter().all(|w| there(w.0))
            && self.doing.as_ref().map_or(self.job.is_none(), doing)
            && (0..2).all(|n| self.looks[usize::from(n)].is_none() || there(n));
        if good { Ok(()) } else { Err(Refused::new("a cable of IDE has under way what none has")) }
    }
    /// The status of a drive, with what the channel knows.
    fn status(&self, setup: &[Option<ata::Setup>], unit: u8) -> u8 {
        let n = usize::from(unit);
        let (Some(Some(_)), Some(d)) = (setup.get(n), self.drives.get(n)) else { return 0 };
        let busy = d.medium.is_none() || self.resetting || !self.waits.is_empty();
        let doing = match &self.doing {
            Some(d) if d.unit == unit => match d.how {
                How::Packet | How::Gives | How::Takes | How::Waits | How::Moves => status::DATA,
                _ => status::BUSY,
            },
            _ => 0,
        };
        d.status | doing | if busy { status::BUSY } else { 0 }
    }
}

/// A cable while something is done with it.
pub struct Cable<'a, A> {
    /// Its number: its drives are twice this, and the next one.
    pub n: u8,
    pub setup: &'a [Option<ata::Setup>],
    pub s: &'a mut CableState,
    /// How many things its controller has asked for.
    pub asked: &'a mut u64,
    pub cx: &'a mut A,
    pub writes: &'a mut Writes,
}

impl<A: Around> Cable<'_, A> {
    fn status(&self) -> u8 {
        self.s.status(self.setup, self.s.unit)
    }
    fn drive<R>(&mut self, unit: u8, call: impl FnOnce(&mut Drive<'_>) -> R) -> Option<R> {
        let n = usize::from(unit);
        let (setup, s) = (self.setup.get(n)?.as_ref()?, self.s.drives.get_mut(n)?);
        let before = (s.open, s.locked);
        let r = call(&mut Drive { setup, s });
        let (open, locked) = (s.open, s.locked);
        if before != (open, locked) {
            self.cx.tell(Tell::Of { drive: self.n * 2 + unit, what: Box::new(Tell::Tray { open, locked }) });
        }
        Some(r)
    }
    fn say(&mut self) {
        if self.s.control & control::QUIET == 0 {
            self.s.status |= master::SAYS;
            self.s.says = true;
        }
    }
    fn number(&mut self) -> Ask {
        let n = *self.asked;
        *self.asked = n.wrapping_add(1);
        Ask(n << 1 | u64::from(self.n))
    }
    fn ask(&mut self, how: How, mut job: Job) {
        job.ask = self.number();
        let Some(d) = &mut self.s.doing else { return };
        d.how = how;
        self.cx.ask(job.ask, job.request(self.n * 2 + d.unit, self.s.bytes.as_slice()));
        self.s.job = Some(job);
    }
    fn look(&mut self, unit: u8) {
        let n = usize::from(unit);
        if self.setup.get(n).is_none_or(Option::is_none) {
            return;
        }
        let seen = self.s.drives[n].medium.as_ref().map_or(0, |m| m.change);
        let ask = self.number();
        self.s.looks[n] = Some(ask);
        self.cx.ask(ask, Request::Of { drive: self.n * 2 + unit, what: Box::new(Request::Medium { seen }) });
    }

    /// One of the eight registers, by one byte.
    pub fn read(&mut self, register: u8) -> u8 {
        let before = usize::from(self.s.control & control::BEFORE != 0);
        let unit = usize::from(self.s.unit);
        if self.setup.iter().all(Option::is_none) {
            self.s.says &= register != 7;
            return 0;
        }
        let there = self.setup.get(unit).is_some_and(Option::is_some);
        let d = &self.s.drives[unit];
        match register {
            // Some loaders take a word with a byte.
            0 => self.data() as u8,
            1 if !there => 0,
            1 if before == 0 => d.error,
            1 => d.feature[1],
            2 if before == 0 => d.count as u8,
            2 => d.count_before,
            3 => d.sector[before],
            4 => d.low[before],
            5 => d.high[before],
            6 => d.select,
            7 => {
                self.s.says = false;
                self.status()
            }
            _ => 0xff,
        }
    }
    /// The status, and it goes on calling for attention.
    pub fn peek(&self) -> u8 {
        self.status()
    }
    pub fn write(&mut self, register: u8, value: u8) {
        if register == 0 || register != 7 && self.status() & (status::BUSY | status::DATA) != 0 {
            return;
        }
        self.s.control &= !control::BEFORE;
        if register == 7 {
            self.s.says = false;
            return self.command(value);
        }
        self.s.drives.iter_mut().for_each(|d| d.set(register, value));
        if register == 6 {
            self.s.unit = value >> 4 & 1;
        }
    }
    pub fn control(&mut self, value: u8) {
        let resets = value & !self.s.control & control::RESET != 0;
        self.s.control = value;
        if resets {
            self.abandon();
            self.s.resetting = true;
            self.settle();
        }
    }

    /// The guest does not want what is under way any more.
    fn abandon(&mut self) {
        let unit = self.s.doing.take().map_or(0, |d| d.unit);
        self.s.waits.extend(self.s.job.take().map(|j| (unit, j)));
        self.s.status &= !master::ACTIVE;
        (self.s.from, self.s.to) = (0, 0);
    }
    /// Ends the reset that the guest asked for, when nothing of before is under way.
    fn settle(&mut self) {
        if !self.s.resetting || !self.s.waits.is_empty() {
            return;
        }
        self.s.resetting = false;
        for (n, s) in self.s.drives.iter_mut().enumerate() {
            let (open, locked) = (s.open, s.locked);
            let none = nobody();
            let setup = self.setup.get(n).and_then(Option::as_ref);
            let mut d = Drive { setup: setup.unwrap_or(&none), s };
            d.reset();
            d.diagnosed();
            if setup.is_some() && (open, locked) != (false, false) {
                self.cx.tell(Tell::Of { drive: self.n * 2 + n as u8, what: Box::new(Tell::Tray { open: false, locked: false }) });
            }
        }
        self.s.unsigned(self.setup);
        self.s.unit = 0;
        self.say();
    }

    fn command(&mut self, code: u8) {
        let unit = self.s.unit;
        let Some(Some(setup)) = self.setup.get(usize::from(unit)) else { return };
        if self.status() & (status::BUSY | status::DATA) != 0 {
            // A CD can be reset in the middle of something.
            if !setup.cd || code != 0x08 || self.s.resetting || !self.s.waits.is_empty() {
                return;
            }
            self.abandon();
        }
        let block = match code {
            0x29 | 0x39 | 0xc4 | 0xc5 => self.s.drives[usize::from(unit)].multiple.max(1),
            _ => 1,
        };
        if let Some(act) = self.drive(unit, |d| d.command(code)) {
            self.act(act, unit, false, u32::from(block) * SECTOR as u32);
        }
    }
    fn act(&mut self, act: Act, unit: u8, packet: bool, block: u32) {
        let d = &self.s.drives[usize::from(unit)];
        let by_master = packet && d.feature[0] & 1 != 0;
        let mut doing = Doing::new(unit, packet, How::Waits);
        match act {
            Act::End { tells } => {
                self.s.doing = None;
                if tells {
                    self.say();
                }
            }
            Act::Packet => {
                doing.how = How::Packet;
                self.s.doing = Some(doing);
                self.window(0, PACKET);
            }
            Act::Give(bytes) => {
                (doing.source, doing.len) = (Source::Reply, bytes.len() as u64);
                self.fill(&bytes);
                if by_master {
                    self.s.doing = Some(doing);
                    return self.start();
                }
                doing.block = if packet { self.limit(unit) } else { ROOM as u32 };
                self.s.doing = Some(doing);
                self.give();
            }
            Act::Move(m) => {
                (doing.write, doing.raw, doing.safe, doing.at, doing.len) = (m.write, m.raw, m.safe, m.at, m.len);
                if m.dma {
                    self.s.doing = Some(doing);
                    return self.start();
                }
                doing.block = if packet { self.limit(unit) } else { block };
                let write = m.write;
                self.s.doing = Some(doing);
                if write { self.take() } else { self.bring() }
            }
            Act::Flush => {
                self.s.doing = Some(doing);
                self.ask(How::Empties, Job::new(What::Flush, 0, 0));
            }
            Act::GiveBack(count) => {
                (doing.source, doing.write, doing.len) = (Source::GivenBack, true, u64::from(count) * SECTOR);
                self.s.doing = Some(doing);
                self.start();
            }
        }
    }
    fn limit(&mut self, unit: u8) -> u32 {
        self.drive(unit, |d| d.limit()).map_or(2, |n| u32::from(n).max(1))
    }

    /// Makes room for so many bytes. What was there is lost if there was less.
    fn window(&mut self, from: usize, to: usize) {
        let to = to.min(ROOM);
        if self.s.bytes.as_slice().len() < to {
            self.s.bytes = Buffer::new(to.next_power_of_two().max(MOST_MULTIPLE as usize * SECTOR as usize));
        }
        (self.s.from, self.s.to) = (from.min(to) as u32, to as u32);
    }
    fn fill(&mut self, bytes: &[u8]) {
        self.window(0, bytes.len());
        if let Some(to) = self.s.bytes.piece(0, bytes.len()) {
            to.copy_from_slice(bytes);
        }
    }

    /// A word of what the drive gives.
    fn data(&mut self) -> u16 {
        if !matches!(&self.s.doing, Some(d) if d.how == How::Gives) {
            return 0;
        }
        let b = &self.s.bytes.as_slice()[self.s.from as usize..self.s.to as usize];
        let word = u16::from_le_bytes([b.first().copied().unwrap_or(0), b.get(1).copied().unwrap_or(0)]);
        self.s.from = (self.s.from + 2).min(self.s.to);
        if self.s.from == self.s.to {
            self.given();
        }
        word
    }
    /// By the first port, with 2 or 4 bytes.
    /// What a guest reads in its registers, or in the one of control.
    pub fn read_at(&mut self, control: bool, at: u8, len: usize) -> u64 {
        if control {
            return self.peek().into();
        }
        if at == 0 && len > 1 {
            return self.read_data(len).into();
        }
        (0..len as u8).fold(0, |all, n| all | u64::from(self.read(at + n)) << (8 * n))
    }
    pub fn write_at(&mut self, control: bool, at: u8, len: usize, value: u64) {
        if control {
            self.control(value as u8);
        } else if at == 0 && len > 1 {
            self.write_data(len, value as u32);
        } else {
            (0..).zip(&value.to_le_bytes()[..len]).for_each(|(n, b)| self.write(at + n, *b));
        }
    }
    pub fn read_data(&mut self, len: usize) -> u32 {
        let low = u32::from(self.data());
        // The other half does not begin the next piece.
        if len < 4 || self.s.from == 0 || self.s.from == self.s.to { low } else { low | u32::from(self.data()) << 16 }
    }
    pub fn write_data(&mut self, len: usize, value: u32) {
        if !matches!(&self.s.doing, Some(d) if matches!(d.how, How::Packet | How::Takes)) {
            return;
        }
        let len = len.min((self.s.to - self.s.from) as usize);
        if let Some(to) = self.s.bytes.piece(self.s.from as usize, len) {
            to.copy_from_slice(&value.to_le_bytes()[..len]);
        }
        self.s.from += len as u32;
        if self.s.from == self.s.to {
            self.taken();
        }
    }

    /// The next piece of a reply that is here whole.
    fn give(&mut self) {
        let Some(d) = &mut self.s.doing else { return };
        let (from, n) = (d.done as usize, d.piece() as usize);
        d.how = How::Gives;
        let (unit, packet) = (d.unit, d.packet);
        self.window(from, from + n);
        self.offered(unit, packet, n as u64);
    }
    /// The guest can take so many bytes.
    fn offered(&mut self, unit: u8, packet: bool, n: u64) {
        if packet {
            let s = &mut self.s.drives[usize::from(unit)];
            s.count = s.count & !7 | TO_GUEST;
            (s.low[0], s.high[0]) = (n as u8, (n >> 8) as u8);
        }
        self.say();
    }
    fn bring(&mut self) {
        let Some(d) = &self.s.doing else { return };
        let job = if d.packet {
            let (first, count, _) = d.sectors();
            Job::new(What::Bring, d.at + first * CD_SECTOR, count * CD_SECTOR)
        } else {
            Job::new(What::Bring, d.at + d.done, d.piece())
        };
        self.ask(How::Brings, job);
    }
    fn take(&mut self) {
        let Some(d) = &mut self.s.doing else { return };
        d.how = How::Takes;
        let n = d.piece() as usize;
        self.window(0, n);
    }
    /// The guest took all of a piece.
    fn given(&mut self) {
        let Some(d) = &mut self.s.doing else { return };
        d.done += d.piece();
        let (unit, packet, source) = (d.unit, d.packet, d.source);
        if d.done < d.len {
            return if source == Source::Reply { self.give() } else { self.bring() };
        }
        self.s.doing = None;
        self.drive(unit, |d| if packet { d.packet_given() } else { d.given() });
        if packet {
            self.say();
        }
    }
    /// The guest gave all of a piece.
    fn taken(&mut self) {
        let Some(d) = &self.s.doing else { return };
        if d.how == How::Packet {
            let unit = d.unit;
            let mut packet = [0; PACKET];
            packet.copy_from_slice(&self.s.bytes.as_slice()[..PACKET]);
            if let Some(act) = self.drive(unit, |d| d.packet(&packet)) {
                self.act(act, unit, true, 0);
            }
            return;
        }
        let job = Job::new(What::Take, d.at + d.done, d.piece());
        self.ask(How::Puts, job);
    }

    /// The command goes by bus master, and begins if the guest has started it.
    fn start(&mut self) {
        if self.s.status & master::ACTIVE == 0 {
            return;
        }
        let Some(d) = self.s.doing.take_if(|d| d.how == How::Waits) else { return };
        let (mut d, unit) = (d.clone(), d.unit);
        let Ok((pieces, all)) = self.pieces(d.len, !d.write) else { return self.beyond(&d) };
        d.longer = all > d.len && !d.packet;
        if d.source == Source::Reply {
            let bytes = self.s.bytes.as_slice()[..d.len as usize].to_vec();
            self.writes.spread(&pieces, 0, &bytes);
        }
        if all < d.len {
            // The guest gave less than it asked for: it is stopped, and nothing calls.
            self.s.status &= !master::ACTIVE;
            return;
        }
        let job = match d.source {
            Source::Reply => return self.ended(&d, true),
            Source::GivenBack => {
                let Ok(list) = self.cx.memory().and_then(|m| gather(m, &pieces)) else { return self.beyond(&d) };
                match self.drive(unit, |d| d.ranges(&list)).flatten() {
                    None => return self.ended(&d, false),
                    Some(ranges) if ranges.is_empty() => return self.ended(&d, true),
                    Some(ranges) => Job::back(ranges, d.len),
                }
            }
            Source::Drive => Job { safe: d.safe, pieces, ..Job::new(if d.write { What::Write } else if d.raw { What::Raw } else { What::Read }, d.at, d.len) },
        };
        self.s.doing = Some(d);
        self.ask(How::Moves, job);
    }
    /// The next `want` bytes of the table of the guest, and how many it has in all.
    fn pieces(&mut self, want: u64, to_write: bool) -> Result<(Pieces, u64), Beyond> {
        let memory = self.cx.memory()?;
        let (mut list, mut have, mut all) = (Vec::new(), 0, 0);
        while self.s.next.wrapping_sub(self.s.table) < master::TABLE {
            let mut e = [0; 8];
            memory.read(self.s.next.into(), &mut e)?;
            self.s.next = self.s.next.wrapping_add(8);
            let at = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
            let len = match u32::from(u16::from_le_bytes([e[4], e[5]]) & !1) {
                0 => 1 << 16,
                n => n,
            };
            all += u64::from(len);
            let now = u64::from(len).min(want - have);
            if now > 0 {
                if !memory.inside(at.into(), now, to_write) {
                    return Err(Beyond);
                }
                list.push((u64::from(at), now as u32));
                have += now;
            }
            if e[7] & 0x80 != 0 {
                break;
            }
        }
        Ok((list.into(), all))
    }
    fn beyond(&mut self, d: &Doing) {
        self.s.status |= master::ERROR;
        self.ended(d, false);
    }
    /// A command by bus master is over.
    fn ended(&mut self, d: &Doing, well: bool) {
        self.s.doing = None;
        let (packet, moves, count) = (d.packet, d.source == Source::Drive, (d.len / SECTOR) as u32);
        self.drive(d.unit, |d| match (well, packet) {
            (true, true) => d.packet_given(),
            (true, false) if moves => d.moved(count),
            (true, false) => d.flushed(),
            (false, true) => d.packet_failed(&Answer::Failed),
            (false, false) => d.abort(),
        });
        if !(well && d.longer && self.s.command & master::START != 0) {
            self.s.status &= !master::ACTIVE;
        }
        self.say();
    }

    /// The registers of the bus master.
    pub fn read_master(&self, at: u8) -> u8 {
        match at {
            0 => self.s.command,
            2 => self.s.status,
            4..=7 => self.s.table.to_le_bytes()[usize::from(at - 4)],
            _ => 0xff,
        }
    }
    pub fn write_master(&mut self, at: u8, value: u8) {
        match at {
            0 => {
                let was = std::mem::replace(&mut self.s.command, value & master::OF_GUEST);
                let moves = matches!(&self.s.doing, Some(d) if d.how == How::Moves);
                match (was & master::START != 0, value & master::START != 0) {
                    // What is under way cannot be cut: it is active until it ends.
                    (true, false) if !moves => self.s.status &= !master::ACTIVE,
                    (false, true) => {
                        self.s.next = self.s.table;
                        self.s.status |= master::ACTIVE;
                        self.start();
                    }
                    _ => {}
                }
            }
            2 => {
                let s = self.s.status;
                self.s.status = value & master::NOTES | s & master::ACTIVE | s & !value & (master::ERROR | master::SAYS);
            }
            4..=7 => {
                let mut table = self.s.table.to_le_bytes();
                table[usize::from(at - 4)] = value;
                self.s.table = u32::from_le_bytes(table) & !3;
            }
            _ => {}
        }
    }

    pub fn answered(&mut self, ask: Ask, answer: &Answer) {
        if let Some(unit) = self.s.looks.iter().position(|l| *l == Some(ask)) {
            self.s.looks[unit] = None;
            self.drive(unit as u8, |d| d.found(answer));
            if matches!(answer, Answer::Medium { .. } | Answer::OpenPlease { .. }) {
                self.look(unit as u8);
            }
        } else if let Some(n) = self.s.waits.iter().position(|w| w.1.ask == ask) {
            self.s.waits.remove(n);
            self.settle();
        } else if let Some(job) = self.s.job.take_if(|j| j.ask == ask) {
            self.went(job, answer);
        }
    }
    fn went(&mut self, mut job: Job, answer: &Answer) {
        let went = job.answered(answer, self.writes);
        let Some(d) = self.s.doing.clone() else { return };
        if went == Went::On {
            return self.ask(d.how, job);
        }
        let (well, unit, packet) = (went == Went::Well, d.unit, d.packet);
        match (d.how, answer) {
            (How::Moves, _) => self.ended(&d, well),
            (How::Brings, Answer::Bytes(bytes)) if well => {
                let n = d.piece();
                if packet {
                    let (first, _, size) = d.sectors();
                    let skip = (d.done - first * size) as usize;
                    let raw = d.raw.then(|| job::whole(d.at / CD_SECTOR + first, bytes));
                    let bytes = raw.as_deref().unwrap_or(bytes);
                    self.fill(bytes.get(skip..skip + n as usize).unwrap_or(&[]));
                } else {
                    self.fill(bytes);
                    self.drive(unit, |d| d.moved((n / SECTOR) as u32));
                }
                if let Some(d) = &mut self.s.doing {
                    d.how = How::Gives;
                }
                self.offered(unit, packet, n);
            }
            (How::Puts, _) if well && d.safe => self.ask(How::Saves, Job::new(What::Flush, 0, 0)),
            (How::Puts | How::Saves, _) if well => {
                let n = d.piece();
                self.drive(unit, |d| d.moved((n / SECTOR) as u32));
                let left = self.s.doing.as_mut().is_some_and(|d| {
                    d.done += n;
                    d.done < d.len
                });
                if left {
                    self.take();
                } else {
                    self.s.doing = None;
                }
                self.say();
            }
            _ => {
                self.s.doing = None;
                self.drive(unit, |d| match (well, packet) {
                    (true, _) => d.flushed(),
                    (false, true) => d.packet_failed(answer),
                    (false, false) => d.failed(answer),
                });
                self.say();
            }
        }
    }

    /// The machine starts, or starts again, or its slot is reset: nothing of before counts.
    pub fn anew(&mut self) {
        for ask in self.s.job.iter().chain(self.s.waits.iter().map(|w| &w.1)).map(|j| j.ask).chain(self.s.looks.into_iter().flatten()) {
            self.cx.forget(ask);
        }
        *self.s = CableState::new(self.setup);
        (0..2).for_each(|n| self.look(n));
    }
    /// Asks again for all that has no answer.
    pub fn resume(&mut self) {
        let now = self.s.doing.as_ref().map_or(0, |d| d.unit);
        for (unit, j) in self.s.waits.iter().map(|w| (w.0, &w.1)).chain(self.s.job.iter().map(|j| (now, j))) {
            self.cx.ask(j.ask, j.request(self.n * 2 + unit, self.s.bytes.as_slice()));
        }
        for (n, look) in self.s.looks.into_iter().enumerate() {
            if let Some(ask) = look {
                let seen = self.s.drives[n].medium.as_ref().map_or(0, |m| m.change);
                self.cx.ask(ask, Request::Of { drive: self.n * 2 + n as u8, what: Box::new(Request::Medium { seen }) });
            }
        }
    }
}
