// Spec: docs/engine-specs/ahci.md
// Public: Serial ATA Advanced Host Controller Interface 1.3.1, Intel, 2011
// Public: Serial ATA Revision 3.0, for the messages between the controller and the drive (FIS)
//! The controller, wherever it is joined.
//!
//! A command that moves data by program goes the same way as the others: the guest only sees that the message at the end is another one.
//!
//! What was asked of a drive and the guest does not want any more (it stopped the port, or reset it) is waited for: until then it could still write in the memory of the guest, or the drive with something old after something
//! new. Meanwhile the port says that it runs, or that it is busy.
use crate::Parts;
use crate::around::{Around, Writes, gather};
use crate::ata::{self, Act, AtaState, Drive, Failure, SECTOR, status};
use crate::job::{Job, Went, What};
use oxhive_engine_base::{Answer, Ask, Beyond, Pieces, Refused, Request, Tell, state};

/// The number of a request has that of its port in these bits.
const PORT_BITS: u32 = 5;
const SLOTS: u32 = 32;

mod global {
    pub const CAPABILITIES: u64 = 0x00;
    pub const CONTROL: u64 = 0x04;
    pub const INTERRUPTS: u64 = 0x08;
    pub const PORTS: u64 = 0x0c;
    pub const VERSION: u64 = 0x10;
    /// 64 bits, a queue, only AHCI, first generation, 32 commands; and how many ports less one.
    pub const HAS: u32 = 0xc014_1f00;
    pub const AHCI: u32 = 1 << 31;
    pub const TELLS: u32 = 2;
    pub const RESET: u32 = 1;
}
mod port {
    pub const LIST: u64 = 0x00;
    pub const LIST_HIGH: u64 = 0x04;
    pub const RECEIVED: u64 = 0x08;
    pub const RECEIVED_HIGH: u64 = 0x0c;
    pub const INTERRUPTS: u64 = 0x10;
    pub const TELLS: u64 = 0x14;
    pub const COMMAND: u64 = 0x18;
    pub const TASK: u64 = 0x20;
    pub const SIGNATURE: u64 = 0x24;
    pub const LINK: u64 = 0x28;
    pub const LINK_CONTROL: u64 = 0x2c;
    pub const ACTIVE: u64 = 0x34;
    pub const ISSUED: u64 = 0x38;
}
mod command {
    pub const START: u32 = 1;
    /// It has power and it turns: always.
    pub const ON: u32 = 6;
    pub const FREE: u32 = 8;
    pub const RECEIVE: u32 = 0x10;
    pub const RECEIVES: u32 = 1 << 14;
    pub const RUNS: u32 = 1 << 15;
    /// Those that the guest changes: that there is a reader, and how it saves power.
    pub const OF_GUEST: u32 = START | RECEIVE | 0x0f82_0000;
}
mod cause {
    pub const ENDED: u32 = 1;
    pub const PROGRAM: u32 = 2;
    pub const QUEUE: u32 = 8;
    pub const TOO_MUCH: u32 = 1 << 24;
    pub const MEMORY: u32 = 1 << 29;
    pub const TASK: u32 = 1 << 30;
    pub const ALL: u32 = 0xfdc0_00ff;
}
const NOBODY: u32 = 0xffff_ffff;

state! {
    /// A command of the guest that is under way.
    pub struct Order: "ahci-order", version 1 {
        slot: u8,
        /// Where it is in the list of the guest.
        header: u64,
        /// Its number, if it is of the queue.
        tag: Option<u8>,
        program: bool,
        job: Job,
    }
}
state! {
    pub struct Port: "ahci-port", version 1 {
        list: u64,
        received: u64,
        interrupts: u32,
        tells: u32,
        command: u32,
        task: u32,
        signature: u32,
        link: u32,
        active: u32,
        issued: u32,
        /// Those that nobody will ever attend to: for a drive that is not there.
        left: u32,
        slot: u8,
        /// Where the list and the messages are, since they began.
        runs: Option<u64>,
        receives: Option<u64>,
        /// The drive said what it is.
        greeted: bool,
        /// Something failed: nothing more is done until the guest stops it.
        halted: bool,
        /// The guest is resetting it with a message.
        resetting: bool,
        drive: Option<AtaState>,
        medium: Option<Ask>,
        now: Option<Order>,
        queue: Vec<Order>,
        /// What the guest does not want any more and has not ended.
        waits: Vec<Job>,
    }
}
state! {
    pub struct HbaState: "ahci", version 1 {
        tells: bool,
        interrupts: u32,
        /// The guest reset it, and something has not ended.
        resetting: bool,
        asked: u64,
        ports: Parts<Port>,
    }
}

/// The drives of its ports.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub drives: Vec<Option<ata::Setup>>,
}

impl Setup {
    /// What each drive has of its port: its queue, and a number if it has none.
    pub fn ready(mut self) -> Result<Setup, Refused> {
        if self.drives.is_empty() || self.drives.len() > 32 {
            return Err(Refused::new(format!("{} ports: it has from 1 to 32", self.drives.len())));
        }
        for (n, d) in self.drives.iter_mut().enumerate() {
            if let Some(d) = d {
                d.queue = SLOTS as u8;
                d.serial.get_or_insert_with(|| format!("QM{:05}", 2 * n + 1));
            }
        }
        Ok(self)
    }
}

/// What a list of pieces of the guest was good for.
enum Short {
    /// Part of it is no memory.
    Beyond,
    /// It has less than was wanted.
    Little,
}
impl From<Beyond> for Short {
    fn from(_: Beyond) -> Short {
        Short::Beyond
    }
}

/// The first `want` bytes that the table of a command says. Those that follow each other in the memory are one piece.
fn pieces(cx: &mut impl Around, table: u64, count: u16, want: u64, to_write: bool, less: bool) -> Result<Pieces, Short> {
    let memory = cx.memory()?;
    let mut list: Vec<(u64, u32)> = Vec::new();
    let mut have = 0;
    let mut n = 0;
    let mut bytes = [0; 16 * 64];
    while have < want && n < count {
        let now = usize::from((count - n).min(64));
        let at = table.checked_add(0x80 + u64::from(n) * 16).ok_or(Beyond)?;
        memory.read(at, &mut bytes[..now * 16])?;
        for e in bytes[..now * 16].as_chunks::<16>().0 {
            let [a, b, _, c] = [0, 4, 8, 12].map(|n| u32::from_le_bytes([e[n], e[n + 1], e[n + 2], e[n + 3]]));
            let at = u64::from(b) << 32 | u64::from(a & !1);
            let len = (u64::from(c & 0x3f_ffff) + 1).min(want - have);
            if len == 0 {
                break;
            }
            if !memory.inside(at, len, to_write) {
                return Err(Short::Beyond);
            }
            have += len;
            match list.last_mut() {
                Some(last) if last.0.wrapping_add(last.1.into()) == at && last.1.checked_add(len as u32).is_some() => last.1 += len as u32,
                _ => list.push((at, len as u32)),
            }
        }
        n += now as u16;
    }
    if have < want && !less { Err(Short::Little) } else { Ok(list.into()) }
}

impl Port {
    fn new(setup: Option<&ata::Setup>) -> Port {
        Port {
            list: 0,
            received: 0,
            interrupts: 0,
            tells: 0,
            command: 0,
            task: 0x7f,
            signature: NOBODY,
            link: 0,
            active: 0,
            issued: 0,
            left: 0,
            slot: 0,
            runs: None,
            receives: None,
            greeted: false,
            halted: false,
            resetting: false,
            drive: setup.map(|setup| {
                let mut s = AtaState::new(setup);
                Drive { setup, s: &mut s }.diagnosed();
                s
            }),
            medium: None,
            now: None,
            queue: Vec::new(),
            waits: Vec::new(),
        }
    }
    /// All that has no answer.
    fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.now.iter().chain(&self.queue).map(|o| &o.job).chain(&self.waits)
    }
    fn read(&self, at: u64) -> u32 {
        match at {
            port::LIST => self.list as u32,
            port::LIST_HIGH => (self.list >> 32) as u32,
            port::RECEIVED => self.received as u32,
            port::RECEIVED_HIGH => (self.received >> 32) as u32,
            port::INTERRUPTS => self.interrupts,
            port::TELLS => self.tells,
            port::COMMAND => {
                let runs = self.runs.is_some() || !self.waits.is_empty();
                self.command
                    | command::ON
                    | if self.receives.is_some() { command::RECEIVES } else { 0 }
                    | if runs { command::RUNS } else { 0 }
                    | if self.runs.is_some() { u32::from(self.slot) << 8 } else { 0 }
            }
            port::TASK => {
                let busy = self.now.is_some() || !self.waits.is_empty() && !self.halted;
                self.task | if busy { status::BUSY.into() } else { 0 }
            }
            port::SIGNATURE => self.signature,
            port::LINK if self.drive.is_some() => 0x113,
            port::LINK_CONTROL => self.link,
            port::ACTIVE => self.active,
            port::ISSUED => self.issued,
            _ => 0,
        }
    }
    fn check(&self, setup: Option<&ata::Setup>) -> Result<(), Refused> {
        let bad = |why: &'static str| Err(Refused::new(why));
        if self.drive.is_some() != setup.is_some() {
            return bad("a port has a drive in the state and not in the machine, or the other way around");
        }
        if let Some(d) = &self.drive {
            d.check()?;
        }
        let good = |o: &Order| u32::from(o.slot) < SLOTS && o.tag.is_none_or(|t| u32::from(t) < SLOTS) && self.drive.is_some();
        if u32::from(self.slot) >= SLOTS || self.queue.len() > SLOTS as usize || self.waits.len() > 2 * SLOTS as usize || !self.now.iter().chain(&self.queue).all(good) || !self.jobs().all(|j| j.good(0)) {
            return bad("a port has under way what no port has");
        }
        Ok(())
    }
}

/// A port while something is done with it.
struct Work<'a, A: Around> {
    n: u8,
    p: &'a mut Port,
    setup: Option<&'a ata::Setup>,
    asked: &'a mut u64,
    cx: &'a mut A,
    writes: &'a mut Writes,
}

impl<A: Around> Work<'_, A> {
    fn number(&mut self) -> Ask {
        let n = *self.asked;
        *self.asked = n.wrapping_add(1);
        Ask(n << PORT_BITS | u64::from(self.n))
    }
    fn ask(&mut self, mut job: Job) -> Job {
        job.ask = self.number();
        self.cx.ask(job.ask, job.request(self.n, &[]));
        job
    }
    fn look(&mut self) {
        let Some(d) = &self.p.drive else { return };
        let seen = d.medium.as_ref().map_or(0, |m| m.change);
        let ask = self.number();
        self.p.medium = Some(ask);
        self.cx.ask(ask, Request::Of { drive: self.n, what: Box::new(Request::Medium { seen }) });
    }
    /// Something of the drive, and then the person is told if the tray moved.
    fn drive<R>(&mut self, call: impl FnOnce(&mut Drive<'_>) -> R) -> Option<R> {
        let (setup, s) = (self.setup?, self.p.drive.as_mut()?);
        let before = (s.open, s.locked);
        let r = call(&mut Drive { setup, s });
        let (open, locked) = (s.open, s.locked);
        if before != (open, locked) {
            self.cx.tell(Tell::Of { drive: self.n, what: Box::new(Tell::Tray { open, locked }) });
        }
        Some(r)
    }

    fn write(&mut self, at: u64, value: u32) {
        let p = &mut *self.p;
        let low = |old: u64, mask: u32| old & !0xffff_ffff | u64::from(value & mask);
        let high = |old: u64| old & 0xffff_ffff | u64::from(value) << 32;
        match at {
            port::LIST => p.list = low(p.list, !0x3ff),
            port::LIST_HIGH => p.list = high(p.list),
            port::RECEIVED => p.received = low(p.received, !0xff),
            port::RECEIVED_HIGH => p.received = high(p.received),
            port::INTERRUPTS => p.interrupts &= !value,
            port::TELLS => p.tells = value & cause::ALL,
            port::COMMAND => self.ordered(value),
            port::LINK_CONTROL => {
                let was = p.link & 0xf;
                p.link = value;
                if was == 1 && value & 0xf != 1 {
                    self.again();
                }
            }
            port::ACTIVE => p.active |= value,
            port::ISSUED if p.runs.is_some() => {
                p.issued |= value;
                self.go();
            }
            _ => {}
        }
    }
    fn ordered(&mut self, value: u32) {
        self.p.command = value & command::OF_GUEST;
        if value & command::FREE != 0 && self.p.runs.is_none() {
            self.p.task &= !u32::from(status::BUSY | status::DATA);
        }
        if value & command::RECEIVE == 0 {
            self.p.receives = None;
        } else if self.p.receives.is_none() {
            let at = self.p.received;
            if self.cx.memory().is_ok_and(|m| m.inside(at, 256, true)) {
                self.p.receives = Some(at);
            } else {
                self.p.command &= !command::RECEIVE;
            }
        }
        if value & command::START == 0 {
            if self.p.runs.take().is_some() {
                self.abandon();
                (self.p.issued, self.p.active, self.p.left, self.p.halted) = (0, 0, 0, false);
            }
        } else if self.p.runs.is_none() {
            let at = self.p.list;
            if self.cx.memory().is_ok_and(|m| m.inside(at, 1024, false)) {
                self.p.runs = Some(at);
            } else {
                self.p.command &= !command::START;
            }
        }
        self.go();
    }

    /// The guest does not want what is under way any more.
    fn abandon(&mut self) {
        let p = &mut *self.p;
        if let Some(o) = p.now.take() {
            p.waits.push(o.job);
            // The drive is free when it ends.
            if let Some(d) = &mut p.drive {
                d.status = status::READY | status::SEEK;
                p.task = u32::from(d.status);
            }
        }
        p.waits.extend(p.queue.drain(..).map(|o| o.job));
    }
    /// The drive starts again, asked for by the guest.
    fn again(&mut self) {
        self.abandon();
        let p = &mut *self.p;
        (p.active, p.halted, p.greeted, p.resetting) = (0, false, false, false);
        (p.task, p.signature) = (0x7f, NOBODY);
        self.drive(|d| {
            d.reset();
            d.diagnosed();
        });
        self.go();
    }

    /// Does what can be done now: the drive says what it is, and the commands that were given begin.
    fn go(&mut self) {
        if !self.p.waits.is_empty() || self.p.drive.as_ref().is_none_or(|d| d.medium.is_none()) {
            return;
        }
        if !self.p.greeted && self.p.receives.is_some() {
            self.p.greeted = true;
            self.p.signature = self.drive(|d| d.signature()).unwrap_or(NOBODY);
            self.greet();
        }
        // Each turn takes one from those that wait.
        for _ in 0..SLOTS {
            let waiting = self.p.issued & !self.p.left;
            let Some(list) = self.p.runs else { return };
            if waiting == 0 || self.p.halted || self.p.now.is_some() || !self.p.waits.is_empty() {
                return;
            }
            let slot = waiting.trailing_zeros() as u8;
            if !self.take(slot, list.wrapping_add(u64::from(slot) * 32)) {
                return;
            }
        }
    }

    /// One command begins. False if it has to wait for those of the queue.
    fn take(&mut self, slot: u8, header: u64) -> bool {
        let bit = 1 << slot;
        let mut head = [0; 16];
        let mut fis = [0; 80];
        let read = |cx: &mut A, head: &mut [u8; 16], fis: &mut [u8; 80]| {
            let memory = cx.memory()?;
            memory.read(header, head)?;
            let table = u64::from_le_bytes([head[8], head[9], head[10], head[11], head[12], head[13], head[14], head[15]]) & !0x7f;
            // What the packet of a CD is comes 64 bytes after the message.
            memory.read(table, fis)?;
            Ok::<u64, Beyond>(table)
        };
        self.p.slot = slot;
        let Ok(table) = read(self.cx, &mut head, &mut fis) else {
            self.beyond();
            return true;
        };
        let count = u16::from_le_bytes([head[2], head[3]]);
        // Only messages to the drive, and not to another one behind a port multiplier.
        if fis[0] != 0x27 || fis[1] & 0x0f != 0 {
            self.p.left |= bit;
            return true;
        }
        if fis[1] & 0x80 == 0 {
            self.p.issued &= !bit;
            let on = fis[15] & 4 != 0;
            let ends = self.p.resetting && !on;
            self.p.resetting = on;
            if ends {
                self.again();
            }
            return true;
        }
        let code = fis[2];
        let cd = self.setup.is_some_and(|s| s.cd);
        let mut order = Order { slot, header, tag: None, program: false, job: Job::new(What::Flush, 0, 0) };
        if matches!(code, 0x60 | 0x61) && !cd {
            order.tag = Some(fis[12] >> 3);
            self.queued(order, code == 0x61, &fis, (table, count));
            return true;
        }
        if !self.p.queue.is_empty() {
            return false;
        }
        let packet: [u8; 12] = std::array::from_fn(|n| fis[0x40 + n]);
        let act = self.drive(|d| {
            let s = &mut *d.s;
            (s.feature, s.sector, s.low, s.high) = ([fis[3], fis[11]], [fis[4], fis[8]], [fis[5], fis[9]], [fis[6], fis[10]]);
            (s.select, s.count, s.count_before) = (fis[7], fis[12].into(), fis[13]);
            match d.command(code) {
                Act::Packet => d.packet(&packet),
                act => act,
            }
        });
        self.act(act.unwrap_or(Act::End { tells: true }), order, code == 0xa0, (table, count));
        true
    }

    /// Does what the drive says. `at` is the table of the command, and how many pieces it has.
    fn act(&mut self, act: Act, mut order: Order, packet: bool, at: (u64, u16)) {
        let by_program = |d: &AtaState| packet && d.feature[0] & 1 == 0;
        match act {
            Act::Give(bytes) => {
                order.program = !packet || self.p.drive.as_ref().is_some_and(by_program);
                match pieces(self.cx, at.0, at.1, bytes.len() as u64, true, true) {
                    Ok(to) => {
                        let len = to.len_all();
                        self.writes.spread(&to, 0, &bytes);
                        if len < bytes.len() as u64 {
                            self.p.interrupts |= cause::TOO_MUCH;
                        }
                        self.given(packet);
                        self.end(&order, len);
                    }
                    Err(_) => self.beyond(),
                }
            }
            Act::Move(m) => {
                order.program = !m.dma;
                match pieces(self.cx, at.0, at.1, m.len, !m.write, false) {
                    Ok(pieces) => {
                        order.job = Job::of(&m, pieces);
                        self.begin(order);
                    }
                    Err(short) => self.short(&order, short),
                }
            }
            Act::GiveBack(count) => {
                let len = u64::from(count) * SECTOR;
                let list = pieces(self.cx, at.0, at.1, len, false, false).and_then(|from| {
                    Ok(gather(self.cx.memory()?, &from)?)
                });
                match list {
                    Ok(list) => {
                        let ranges = self.drive(|d| {
                            let r = d.ranges(&list);
                            if r.is_none() {
                                d.abort();
                            }
                            r
                        });
                        match ranges.flatten() {
                            Some(ranges) if !ranges.is_empty() => {
                                order.job = Job::back(ranges, len);
                                self.begin(order);
                            }
                            _ => self.end(&order, len),
                        }
                    }
                    Err(short) => self.short(&order, short),
                }
            }
            Act::Flush => self.begin(order),
            Act::End { .. } | Act::Packet => self.end(&order, 0),
        }
    }
    fn begin(&mut self, mut order: Order) {
        order.job = self.ask(order.job);
        self.p.now = Some(order);
    }
    fn given(&mut self, packet: bool) {
        self.drive(|d| if packet { d.packet_given() } else { d.given() });
    }

    /// The guest gave no room for what it asked for, or room that is no memory. Nothing was moved.
    fn short(&mut self, order: &Order, short: Short) {
        match short {
            Short::Beyond => self.beyond(),
            Short::Little => {
                self.p.interrupts |= cause::TOO_MUCH;
                self.drive(|d| d.abort());
                self.end(order, 0);
            }
        }
    }
    /// What the guest wrote is in no memory: the port stops there.
    fn beyond(&mut self) {
        self.drive(|d| d.abort());
        self.task();
        self.p.interrupts |= cause::MEMORY;
        self.p.halted = true;
    }
    fn task(&mut self) {
        if let Some(d) = &self.p.drive {
            self.p.task = u32::from(d.status) | u32::from(d.error) << 8;
        }
    }

    /// A command without a queue is over, and the registers of the drive say how.
    fn end(&mut self, order: &Order, moved: u64) {
        self.writes.add(order.header.wrapping_add(4), (moved as u32).to_le_bytes());
        let failed = self.p.drive.as_ref().is_some_and(|d| d.status & status::ERROR != 0);
        if failed {
            self.p.halted = true;
        } else {
            self.p.issued &= !(1 << order.slot);
            if order.program {
                self.by_program(moved);
            }
        }
        self.registers();
    }
    /// The registers of the drive, as it sends them.
    fn message(&self, kind: u8, flags: u8) -> [u8; 20] {
        let mut m = [0; 20];
        if let Some(d) = &self.p.drive {
            m[..8].copy_from_slice(&[kind, flags, d.status, d.error, d.sector[0], d.low[0], d.high[0], d.select]);
            m[8..11].copy_from_slice(&[d.sector[1], d.low[1], d.high[1]]);
            m[12..14].copy_from_slice(&(d.count as u16).to_le_bytes());
        }
        m
    }
    fn receive(&mut self, at: u64, message: &[u8]) {
        if let Some(to) = self.p.receives {
            self.writes.add(to.wrapping_add(at), message);
        }
    }
    /// The first message of a drive. Its status is the one that QEMU gives, and not the one of the standard (50 and 00).
    fn greet(&mut self) {
        let mut m = self.message(0x34, 0x40);
        (m[2], m[3]) = (if self.setup.is_some_and(|s| s.cd) { 0x70 } else { 0x30 }, 1);
        self.p.task = u32::from(m[2]) | u32::from(m[3]) << 8;
        self.receive(0x40, &m);
        self.p.interrupts |= cause::ENDED;
    }
    fn registers(&mut self) {
        self.task();
        let m = self.message(0x34, 0x40);
        self.receive(0x40, &m);
        // One or the other, as QEMU: a guest that looks for errors looks first at that one.
        self.p.interrupts |= if self.p.task & u32::from(status::ERROR) != 0 { cause::TASK } else { cause::ENDED };
    }
    /// The message that goes before the last piece of those that go by program.
    fn by_program(&mut self, moved: u64) {
        let mut m = self.message(0x5f, 0x40);
        m[2] |= status::DATA;
        m[15] = m[2];
        let last = if moved == 0 { 0 } else { (moved - 1) % SECTOR + 1 };
        m[16..18].copy_from_slice(&(last as u16).to_le_bytes());
        self.receive(0x20, &m);
        self.p.interrupts |= cause::PROGRAM;
    }

    /// One of the queue. The guest may give more as soon as it was taken.
    fn queued(&mut self, mut order: Order, write: bool, fis: &[u8; 80], at: (u64, u16)) {
        self.p.issued &= !(1 << order.slot);
        if self.p.queue.iter().any(|o| o.tag == order.tag) {
            return;
        }
        let first = u64::from_le_bytes([fis[4], fis[5], fis[6], fis[8], fis[9], fis[10], 0, 0]);
        let count = match u32::from(fis[11]) << 8 | u32::from(fis[3]) {
            0 => ata::MOST,
            n => n,
        };
        let len = u64::from(count) * SECTOR;
        order.job = Job::new(if write { What::Write } else { What::Read }, first * SECTOR, len);
        let can = self.drive(|d| {
            let may = d.inside(first, count.into()) && !(write && d.s.medium.as_ref().is_none_or(|m| m.read_only));
            may.then_some(write && (fis[7] & 0x80 != 0 || !d.s.keeps_writes))
        });
        let Some(Some(safe)) = can else { return self.queue_failed(&order) };
        match pieces(self.cx, at.0, at.1, len, !write, false) {
            Ok(pieces) => {
                order.job = self.ask(Job { safe, pieces, ..order.job });
                self.p.queue.push(order);
            }
            Err(short) => {
                self.p.interrupts |= if matches!(short, Short::Little) { cause::TOO_MUCH } else { cause::MEMORY };
                self.queue_failed(&order);
            }
        }
    }
    fn bits(&mut self, ended: u32) {
        let mut m = [0; 8];
        m[..4].copy_from_slice(&[0xa1, 0x40, self.p.task as u8 & 0x77, (self.p.task >> 8) as u8]);
        m[4..].copy_from_slice(&ended.to_le_bytes());
        self.receive(0x58, &m);
        self.p.interrupts |= if ended == 0 { cause::TASK } else { cause::QUEUE };
    }
    /// The drive forgets all the others too. The guest sees which ones were not done in the register of those that are active, and which one failed in the log.
    fn queue_failed(&mut self, order: &Order) {
        let failure = Failure { tag: order.tag.unwrap_or(0), at: order.job.at / SECTOR, count: (order.job.len / SECTOR) as u32 };
        self.drive(|d| {
            d.abort();
            d.s.failure = Some(failure);
        });
        self.task();
        self.bits(0);
        self.p.halted = true;
        self.abandon();
    }

    fn answered(&mut self, ask: Ask, answer: &Answer) {
        if self.p.medium == Some(ask) {
            self.p.medium = None;
            self.drive(|d| d.found(answer));
            if matches!(answer, Answer::Medium { .. } | Answer::OpenPlease { .. }) {
                self.look();
            }
        } else if let Some(n) = self.p.waits.iter().position(|j| j.ask == ask) {
            self.p.waits.remove(n);
        } else if self.p.now.as_ref().is_some_and(|o| o.job.ask == ask) {
            if let Some(order) = self.p.now.take() {
                self.went(order, answer);
            }
        } else if let Some(n) = self.p.queue.iter().position(|o| o.job.ask == ask) {
            let order = self.p.queue.remove(n);
            if *answer == Answer::Done {
                let bit = order.tag.map_or(0, |t| 1 << t);
                self.p.active &= !bit;
                // The error is the one that was told last: one of the queue that goes well does not touch it.
                self.p.task = self.p.task & 0xff00 | u32::from(status::READY | status::SEEK);
                self.bits(bit);
            } else {
                self.queue_failed(&order);
            }
        }
        self.go();
    }
    /// A step of the command without a queue.
    fn went(&mut self, mut order: Order, answer: &Answer) {
        let cd = self.setup.is_some_and(|s| s.cd);
        let went = order.job.answered(answer, self.writes);
        if went == Went::On {
            return self.begin(order);
        }
        let (good, what, len) = (went == Went::Well, order.job.what, order.job.len);
        self.drive(|d| match (good, what) {
            (false, What::Read | What::Raw) if cd => d.packet_failed(answer),
            (false, _) => d.failed(answer),
            (true, What::Read | What::Raw) if cd => d.packet_given(),
            (true, What::Read | What::Write) => d.moved((len / SECTOR) as u32),
            (true, _) => d.flushed(),
        });
        self.end(&order, if good { len } else { 0 });
    }
}

impl HbaState {
    /// With a setup that is `ready`.
    pub fn new(setup: &Setup) -> HbaState {
        HbaState { tells: false, interrupts: 0, resetting: false, asked: 0, ports: Parts::new(setup.drives.iter().map(|d| Port::new(d.as_ref())).collect()) }
    }
}

impl HbaState {
    pub fn check(&self, setup: &Setup) -> Result<(), Refused> {
        if self.ports.len() != setup.drives.len() {
            return Err(Refused::new(format!("it is of a controller with {} ports", self.ports.len())));
        }
        self.ports.iter().zip(&setup.drives).try_for_each(|(p, d)| p.check(d.as_ref()))
    }
}

/// The controller while something is done with it: its registers and its ports.
pub struct Hba<'a> {
    pub setup: &'a Setup,
    pub s: &'a mut HbaState,
}

impl Hba<'_> {
    /// Whether it has something to say.
    pub fn says(&self) -> bool {
        self.s.tells && self.s.interrupts != 0
    }

    fn with<A: Around, R>(&mut self, n: usize, cx: &mut A, writes: &mut Writes, call: impl FnOnce(&mut Work<'_, A>) -> R) -> Option<R> {
        let HbaState { asked, ports, .. } = &mut *self.s;
        let p = ports.touch(n)?;
        Some(call(&mut Work { n: n as u8, p, setup: self.setup.drives.get(n)?.as_ref(), asked, cx, writes }))
    }
    fn each<A: Around>(&mut self, cx: &mut A, writes: &mut Writes, mut call: impl FnMut(&mut Work<'_, A>)) {
        for n in 0..self.s.ports.len() {
            self.with(n, cx, writes, &mut call);
        }
    }

    /// A register, by its place. Its piece if it is not all of it.
    pub fn read(&self, at: u64) -> u32 {
        let whole = match at & !3 {
            global::CAPABILITIES => global::HAS | (self.s.ports.len() as u32 - 1),
            global::CONTROL => global::AHCI | if self.s.tells { global::TELLS } else { 0 } | if self.s.resetting { global::RESET } else { 0 },
            global::INTERRUPTS => self.s.interrupts,
            global::PORTS => (u32::MAX) >> (32 - self.s.ports.len() as u32),
            global::VERSION => 0x0001_0000,
            at @ 0x100.. => self.s.ports.get(((at - 0x100) >> 7) as usize).map_or(0, |p| p.read(at & 0x7f)),
            _ => 0,
        };
        whole >> (8 * (at & 3))
    }
    /// True if the guest has to be told now. What does not begin at a register is lost.
    pub fn write(&mut self, at: u64, value: u32, cx: &mut impl Around, writes: &mut Writes) -> bool {
        let before = (self.s.tells, self.s.interrupts);
        if at & 3 != 0 || self.s.resetting {
            return false;
        }
        match at {
            global::CONTROL if value & global::RESET != 0 => self.again(cx, writes),
            global::CONTROL => self.s.tells = value & global::TELLS != 0,
            global::INTERRUPTS => self.s.interrupts &= !value,
            0x100.. => {
                self.with(((at - 0x100) >> 7) as usize, cx, writes, |w| w.write(at & 0x7f, value));
            }
            _ => {}
        }
        // What is left after the guest cleared some is told again.
        self.after(before) || at == global::INTERRUPTS && self.says()
    }
    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut impl Around, writes: &mut Writes) -> bool {
        let before = (self.s.tells, self.s.interrupts);
        self.with((ask.0 & ((1 << PORT_BITS) - 1)) as usize, cx, writes, |w| w.answered(ask, answer));
        self.after(before)
    }
    /// What each port has to say is seen in the register of all of them, also if the guest had cleared it there. True if there is something new.
    fn after(&mut self, (told, before): (bool, u32)) -> bool {
        for (n, p) in self.s.ports.iter().enumerate() {
            if p.interrupts & p.tells != 0 {
                self.s.interrupts |= 1 << n;
            }
        }
        if self.s.resetting && self.s.ports.iter().all(|p| p.waits.is_empty()) {
            self.s.resetting = false;
        }
        self.says() && (!told || self.s.interrupts & !before != 0)
    }

    /// The guest resets all of it. It ends when nothing of before is under way. Where the lists are stays.
    pub fn again(&mut self, cx: &mut impl Around, writes: &mut Writes) {
        self.each(cx, writes, |w| {
            w.abandon();
            w.drive(|d| {
                d.reset();
                d.diagnosed();
            });
            let old = std::mem::replace(w.p, Port::new(None));
            *w.p = Port { list: old.list, received: old.received, waits: old.waits, medium: old.medium, drive: old.drive, ..Port::new(None) };
        });
        (self.s.tells, self.s.interrupts) = (false, 0);
        self.s.resetting = self.s.ports.iter().any(|p| !p.waits.is_empty());
    }
    /// The machine starts, or starts again, or its slot is reset: nothing of before counts.
    pub fn anew(&mut self, cx: &mut impl Around) {
        for ask in self.s.ports.iter().flat_map(|p| p.jobs().map(|j| j.ask).chain(p.medium)) {
            cx.forget(ask);
        }
        // Nothing is written: no command is under way.
        let mut writes = Writes::default();
        self.each(cx, &mut writes, |w| {
            w.drive(|d| d.reset());
            *w.p = Port::new(w.setup);
            w.look();
        });
        (self.s.tells, self.s.interrupts, self.s.resetting) = (false, 0, false);
    }
    /// Asks again for all that has no answer.
    pub fn resume(&self, cx: &mut impl Around) {
        for (n, p) in self.s.ports.iter().enumerate() {
            let mut jobs: Vec<&Job> = p.jobs().collect();
            jobs.sort_by_key(|j| j.ask);
            for j in jobs {
                cx.ask(j.ask, j.request(n as u8, &[]));
            }
            if let (Some(ask), Some(d)) = (p.medium, &p.drive) {
                let seen = d.medium.as_ref().map_or(0, |m| m.change);
                cx.ask(ask, Request::Of { drive: n as u8, what: Box::new(Request::Medium { seen }) });
            }
        }
    }
}
