// Own
//! The commands that are under way in the units of a bus, for a controller that has this inside. The controller gives each one a slot, and its data travel in as many portions as it likes, of any length: [`Bus::pass`] straight
//! to or from the memory of the guest, [`Bus::fetch`] and [`Bus::give`] through the controller. After each call [`News`] says what changed.
use super::commands::{Act, Cdb, Move, RANGES, Unit, Way};
use super::{Place, Sense, Setup, UnitState, status, why};
use crate::around::{Around, Writes, gather};
use crate::ata::SECTOR;
use crate::parts::Parts;
use oxhive_engine_base::{Answer, Ask, Pieces, Refused, Request, Tell, choice, state};

/// The most that goes through the controller in one portion, and that is asked of a drive for that.
pub const PART: u32 = 1 << 18;
/// The most that is made zeros, or given back, in one request.
const LONG: u64 = 1 << 30;
/// The most that is written of a block that repeats itself.
const REPEATED: u64 = 1 << 19;
/// The most commands at once.
pub const MOST_SLOTS: usize = 0xfff;
/// What is asked for a unit and not for a command.
const SHARED: u64 = 0xfff;
/// A command for a unit that is not there.
const NOBODY: u16 = u16::MAX;

choice! {
    pub enum What {
        /// Nobody has said yet what there is in the drive.
        Look = 0,
        /// The guest takes `held`.
        Give = 1,
        Read = 2,
        Write = 3,
        /// The guest gives what the command needs, and then it goes on.
        Take = 4,
        Flush = 5,
        Zero = 6,
        /// `held` over and over.
        Same = 7,
        Back = 8,
        Ended = 9,
    }
}
state! {
    pub struct Task: "scsi-task", version 1 {
        unit: u16,
        cdb: [u8; 16],
        what: What,
        /// Where its data are in the drive, in bytes, and how many; and those that have gone.
        at: u64,
        len: u64,
        went: u64,
        /// The portion that is under way, how much of it has gone, and where it is: through the controller if `own`.
        moving: u64,
        gone: u64,
        own: bool,
        pieces: Pieces,
        /// Bytes that are here. Of a write, those of a sector that is not whole yet, or those that are being written.
        held: Vec<u8>,
        ask: Option<Ask>,
        /// Before it begins, what was written is made safe.
        first: bool,
        safe: bool,
        /// Some of it was written without being made safe: that is done at its end.
        loose: bool,
        holes: bool,
        /// What is left of an order for several places: from where and how many, and how much of the first one is done.
        ranges: Vec<(u64, u64)>,
        turn: u64,
        status: u8,
        sense: [u8; 3],
        /// How it ends when all that is under way is done.
        ends: [u8; 3],
        /// The guest does not want it any more: it goes when the drive has answered.
        leaves: bool,
    }
}
state! {
    pub struct BusState: "scsi-bus", version 1 {
        next: u64,
        pub units: Parts<UnitState>,
        looks: Vec<Option<Ask>>,
        tasks: Parts<Option<Task>>,
    }
}

/// What a command waits for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// There is none in that slot.
    Free,
    Busy,
    /// It has so many bytes for the guest.
    ToGuest(u64),
    /// It wants so many of it.
    FromGuest(u64),
    /// [`Bus::take`] makes the slot free.
    Ended { status: u8, sense: Sense },
}
/// What changed in a call.
#[derive(Clone, PartialEq, Debug)]
pub enum News {
    /// The portion has gone. With its bytes if they were asked for with [`Bus::fetch`].
    Moved { slot: usize, bytes: Option<Vec<u8>> },
    /// It waits for something else: look at [`Bus::phase`].
    Phase { slot: usize },
    /// It was given up, and nothing of it is left.
    Left { slot: usize },
    /// Something happened to a unit that a controller may tell the guest without waiting for a command.
    Unit { unit: usize, what: Sense },
}
/// Who is at an address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    Unit(usize),
    /// The target is there, and has not that unit.
    NoUnit,
    NoTarget,
}

pub struct Bus<'a, A> {
    pub set: &'a [(Place, Setup)],
    pub s: &'a mut BusState,
    pub cx: &'a mut A,
    pub writes: &'a mut Writes,
    pub news: &'a mut Vec<News>,
}

pub fn who(set: &[(Place, Setup)], target: u16, unit: u16) -> Who {
    match set.iter().position(|(p, _)| *p == (target, unit)) {
        Some(n) => Who::Unit(n),
        None if set.iter().any(|(p, _)| p.0 == target) => Who::NoUnit,
        None => Who::NoTarget,
    }
}

/// So many bytes of a list of pieces, from there on.
fn part_of(pieces: &[(u64, u32)], mut from: u64, mut len: u64) -> Vec<(u64, u32)> {
    let mut list = Vec::new();
    for (at, size) in pieces {
        let size = u64::from(*size);
        if from >= size {
            from -= size;
            continue;
        }
        let now = len.min(size - from);
        if now == 0 {
            break;
        }
        list.push((at.wrapping_add(from), now as u32));
        (from, len) = (0, len - now);
    }
    list
}

impl Task {
    fn new(unit: u16, cdb: Cdb) -> Task {
        Task {
            unit,
            cdb,
            what: What::Look,
            at: 0,
            len: 0,
            went: 0,
            moving: 0,
            gone: 0,
            own: false,
            pieces: Pieces::default(),
            held: Vec::new(),
            ask: None,
            first: false,
            safe: false,
            loose: false,
            holes: false,
            ranges: Vec::new(),
            turn: 0,
            status: status::GOOD,
            sense: why::NONE,
            ends: why::NONE,
            leaves: false,
        }
    }
    /// What is left of the portion.
    fn left(&self) -> u64 {
        self.moving - self.gone
    }
    fn place(&self) -> u64 {
        self.at + self.went + self.gone
    }
    /// How much goes straight between the drive and the memory of the guest now: whole sectors.
    fn straight(&self) -> u64 {
        if self.own || !self.held.is_empty() || !self.place().is_multiple_of(SECTOR) { 0 } else { self.left() / SECTOR * SECTOR }
    }
    /// Of a read that is not straight: how far in its first sector it begins, how many bytes of it, and how many are asked for.
    fn round(&self) -> (usize, usize, u32) {
        let before = self.place() % SECTOR;
        let len = (before + self.left()).next_multiple_of(SECTOR).min(u64::from(PART) + SECTOR);
        (before as usize, (len - before).min(self.left()) as usize, len as u32)
    }
    /// How much is written in one request of a block that repeats itself.
    fn repeated(&self) -> u64 {
        let block = self.held.len().max(1) as u64;
        (REPEATED / block).max(1) * block
    }
    /// What it asks for now. `None` if it does not need a drive.
    fn request(&self) -> Option<Request> {
        if self.first {
            return Some(Request::Flush);
        }
        let range = |most: u64| self.ranges.first().map(|(at, len)| (at + self.turn, (len - self.turn).min(most)));
        Some(match self.what {
            What::Read if self.moving > 0 => match self.straight() {
                0 => Request::Read { at: self.place() / SECTOR * SECTOR, len: self.round().2 },
                len => Request::Fill { at: self.place(), to: part_of(&self.pieces, self.gone, len).into() },
            },
            What::Write if self.moving > 0 => match self.straight() {
                0 => Request::Write { at: self.place() - self.held.len() as u64, bytes: self.held[..self.held.len() / SECTOR as usize * SECTOR as usize].into() },
                len => Request::Drain { at: self.place(), from: part_of(&self.pieces, self.gone, len).into(), safe: self.safe },
            },
            What::Flush => Request::Flush,
            What::Zero => range(LONG).map(|(at, len)| Request::Zero { at, len, unmap: self.holes })?,
            What::Same => range(self.repeated()).map(|(at, len)| Request::Write { at, bytes: self.held.repeat(len as usize / self.held.len().max(1)).into() })?,
            What::Back => range(LONG).map(|(at, len)| Request::GiveBack { at, len })?,
            _ => return None,
        })
    }
    fn phase(&self) -> Phase {
        let left = self.len - self.went;
        match self.what {
            What::Ended => Phase::Ended { status: self.status, sense: self.sense },
            _ if self.ask.is_some() || self.leaves => Phase::Busy,
            What::Give | What::Read => Phase::ToGuest(left),
            What::Write | What::Take => Phase::FromGuest(left),
            _ => Phase::Busy,
        }
    }
    fn good(&self, set: &[(Place, Setup)]) -> bool {
        let held = self.held.len() as u64;
        let there = usize::from(self.unit) < set.len();
        let block = set.get(usize::from(self.unit)).map_or(SECTOR, |s| s.1.block.into());
        let moves = matches!(self.what, What::Give | What::Read | What::Write | What::Take);
        (there || self.unit == NOBODY && matches!(self.what, What::Give | What::Ended))
            && self.at <= 1 << 63
            && self.len <= 1 << 54
            && self.went <= self.len
            && self.moving <= self.len - self.went
            && self.gone <= self.moving
            && (moves || self.moving == 0)
            && (if self.own || self.moving == 0 { self.pieces.is_empty() } else { self.pieces.len_all() == self.moving })
            && (!self.own || self.moving <= PART.into())
            && (!self.first || self.what == What::Read && self.moving == 0)
            && match self.what {
                What::Give => held == self.len && self.len <= 1 << 16 && self.moving == 0,
                What::Take => held == self.went && self.len <= 1 << 21 && self.moving == 0,
                What::Read => held <= PART.into() && (held == 0 || self.own),
                // All of it was taken from the guest already but for what goes straight.
                What::Write if self.moving > 0 => held <= u64::from(PART) + SECTOR && held <= self.went + self.gone && (self.straight() > 0 || held >= SECTOR && (self.place() - held).is_multiple_of(SECTOR)),
                What::Write => held == self.place() % SECTOR,
                What::Same => held == block,
                _ => held == 0,
            }
            && match self.what {
                What::Zero | What::Same | What::Back => {
                    !self.ranges.is_empty()
                        && self.ranges.len() <= RANGES
                        && self.ranges.iter().all(|(at, len)| *at <= 1 << 63 && (1..=1 << 54).contains(len) && len.is_multiple_of(block))
                        && self.turn < self.ranges[0].1
                        && self.turn.is_multiple_of(block)
                }
                _ => self.ranges.is_empty() && self.turn == 0,
            }
            && (!self.loose || self.safe && self.what == What::Write)
            && self.ask.is_some() == self.request().is_some()
            && (!self.leaves || self.ask.is_some())
    }
}

impl BusState {
    pub fn new(set: &[(Place, Setup)], slots: usize) -> BusState {
        BusState {
            next: 0,
            units: Parts::new(set.iter().map(|(_, s)| UnitState::new(s)).collect()),
            looks: vec![None; set.len()],
            tasks: Parts::new(vec![None; slots.min(MOST_SLOTS)]),
        }
    }
    pub fn check(&self, set: &[(Place, Setup)], slots: usize) -> Result<(), Refused> {
        self.units.iter().try_for_each(UnitState::check)?;
        // Each one has the number of its place, and one that was given already.
        let own = |ask: &Option<Ask>, place: u64| ask.is_none_or(|a| a.0 & SHARED == place && a.0 >> 12 < self.next);
        let mut looks: Vec<Ask> = self.looks.iter().flatten().copied().collect();
        looks.sort_unstable();
        let good = self.next < 1 << 51
            && self.units.len() == set.len()
            && self.looks.len() == set.len()
            && self.tasks.len() == slots.min(MOST_SLOTS)
            && self.looks.iter().all(|l| own(l, SHARED))
            && looks.windows(2).all(|two| two[0] != two[1])
            && self.tasks.iter().enumerate().all(|(n, t)| t.as_ref().is_none_or(|t| own(&t.ask, n as u64) && t.good(set) && (t.what != What::Look || self.units[usize::from(t.unit)].medium.is_none())));
        if good { Ok(()) } else { Err(Refused::new("a SCSI bus has under way what none has")) }
    }
    /// Whether nothing is under way.
    pub fn idle(&self) -> bool {
        self.tasks.iter().all(Option::is_none)
    }
    pub fn phase(&self, slot: usize) -> Phase {
        self.tasks.get(slot).and_then(Option::as_ref).map_or(Phase::Free, Task::phase)
    }
    /// Of which unit is what there is in a slot, if it is of one that there is.
    pub fn unit_of(&self, slot: usize) -> Option<usize> {
        self.tasks.get(slot)?.as_ref().map(|t| usize::from(t.unit)).filter(|n| *n < self.units.len())
    }
}

impl<A: Around> Bus<'_, A> {
    fn number(&mut self, slot: u64) -> Ask {
        let n = self.s.next;
        // It does not come to its end in a thousand years.
        self.s.next = (n + 1) % (1 << 51);
        Ask(n << 12 | slot)
    }
    /// Something of a unit, and then the person is told if the tray moved.
    pub fn unit<R>(&mut self, n: usize, call: impl FnOnce(&mut Unit<'_>) -> R) -> Option<R> {
        let (setup, s) = (&self.set.get(n)?.1, self.s.units.touch(n)?);
        let before = (s.open, s.locked);
        let r = call(&mut Unit { setup, s });
        let (open, locked) = (s.open, s.locked);
        if before != (open, locked) {
            self.cx.tell(Tell::Of { drive: n as u8, what: Box::new(Tell::Tray { open, locked }) });
        }
        Some(r)
    }
    fn look(&mut self, n: usize) {
        let Some(s) = self.s.units.get(n) else { return };
        let seen = s.medium.as_ref().map_or(0, |m| m.change);
        let ask = self.number(SHARED);
        self.s.looks[n] = Some(ask);
        self.cx.ask(ask, Request::Of { drive: n as u8, what: Box::new(Request::Medium { seen }) });
    }

    /// Which way the bytes of a command go and how many, before it begins: a controller that knows how much room the guest gave looks at it first.
    pub fn way(&self, who: Who, cdb: &Cdb) -> Way {
        let set = match who {
            Who::Unit(n) => self.set.get(n),
            _ => None,
        };
        super::commands::way(cdb, set.map_or(SECTOR as u32, |s| s.1.block))
    }
    /// A command for a unit of a target that is there. The slot has to be free.
    pub fn begin(&mut self, slot: usize, target: u16, unit: u16, cdb: Cdb) {
        let who = who(self.set, target, unit);
        let n = if let Who::Unit(n) = who { n as u16 } else { NOBODY };
        let mut task = Task::new(n, cdb);
        if cdb[0] == 0xa0 && (n != NOBODY || unit == 0) {
            let act = self.units(target, &cdb);
            self.go(slot, task, act);
        } else if n == NOBODY {
            let act = self.nobody(unit, &cdb);
            self.go(slot, task, act);
        } else if self.s.units[usize::from(n)].medium.is_none() {
            task.what = What::Look;
            self.put(slot, Some(task));
        } else {
            self.start(slot, task);
        }
    }
    fn start(&mut self, slot: usize, task: Task) {
        let cdb = task.cdb;
        if let Some(act) = self.unit(task.unit.into(), |u| u.begin(&cdb)) {
            self.go(slot, task, act);
        }
    }
    /// REPORT LUNS: unit 0 goes first, also if there is none.
    fn units(&self, target: u16, p: &Cdb) -> Act {
        let room = u32::from_be_bytes([p[6], p[7], p[8], p[9]]);
        if p[2] > 2 || room < 16 {
            return Act::Wrong(why::FIELD);
        }
        let mut b = vec![0; 16];
        for ((_, n), _) in self.set.iter().filter(|(p, _)| p.0 == target && p.1 != 0) {
            // In one byte, or in two if it does not fit.
            b.extend([if *n < 256 { 0 } else { 0x40 | (n >> 8) as u8 }, *n as u8, 0, 0, 0, 0, 0, 0]);
        }
        let len = b.len() as u32 - 8;
        b[..4].copy_from_slice(&len.to_be_bytes());
        b.truncate(room as usize);
        Act::Give(b)
    }
    /// The target is there, and the unit is not.
    fn nobody(&self, unit: u16, p: &Cdb) -> Act {
        match p[0] {
            0x12 => {
                let asked = usize::from(p[3]) << 8 | usize::from(p[4]);
                let mut b = if p[1] & 1 != 0 {
                    if p[2] != 0 {
                        return Act::Wrong(why::FIELD);
                    }
                    vec![0, 0, 1, 0]
                } else if unit != 0 {
                    vec![0x7f; 1]
                } else {
                    let mut b = vec![0x3f, 0, 5, 0x12, 31, 0, 0, 0x12];
                    b.extend(b"QEMU    QEMU TARGET     2.5+");
                    b
                };
                if p[1] & 1 == 0 {
                    b.resize(36, 0);
                }
                b.truncate(asked);
                if b.is_empty() { Act::Good } else { Act::Give(b) }
            }
            0x03 => {
                let mut b = super::commands::sense_as(p, why::NO_UNIT);
                b.truncate(p[4].into());
                if b.is_empty() { Act::Good } else { Act::Give(b) }
            }
            _ => Act::Wrong(why::NO_UNIT),
        }
    }

    fn put(&mut self, slot: usize, task: Option<Task>) {
        if let Some(place) = self.s.tasks.touch(slot) {
            *place = task;
        }
    }
    /// It ends, and the controller is told.
    fn end(&mut self, slot: usize, mut task: Task, sense: Sense) {
        if sense != why::NONE {
            self.unit(task.unit.into(), |u| u.s.sense = sense);
        }
        task = Task { what: What::Ended, status: if sense == why::NONE { status::GOOD } else { status::CHECK }, sense, ..Task::new(task.unit, task.cdb) };
        self.put(slot, Some(task));
        self.news.push(News::Phase { slot });
    }
    fn go(&mut self, slot: usize, mut task: Task, act: Act) {
        task = Task::new(task.unit, task.cdb);
        match act {
            Act::Good => return self.end(slot, task, why::NONE),
            Act::Wrong(sense) => return self.end(slot, task, sense),
            Act::Give(b) => (task.what, task.len, task.held) = (What::Give, b.len() as u64, b),
            Act::Take(n) => (task.what, task.len) = (What::Take, n.into()),
            Act::Move(Move { write, at, len, safe }) => {
                (task.what, task.at, task.len) = (if write { What::Write } else { What::Read }, at, len);
                (task.safe, task.first) = (write && safe, !write && safe);
            }
            Act::Flush => task.what = What::Flush,
            Act::Zero { at, len, holes, safe } => (task.what, task.ranges, task.holes, task.safe) = (What::Zero, vec![(at, len)], holes, safe),
            Act::Same { at, len, block, safe } => (task.what, task.ranges, task.held, task.safe) = (What::Same, vec![(at, len)], block, safe),
            Act::Back { ranges, ends } => (task.what, task.ranges, task.ends) = (What::Back, ranges, ends),
        }
        self.news.push(News::Phase { slot });
        self.on(slot, task);
    }
    /// Asks for what it needs now, if it needs something, and leaves it in its place.
    fn on(&mut self, slot: usize, mut task: Task) {
        task.ask = task.request().map(|what| {
            let ask = self.number(slot as u64);
            self.cx.ask(ask, Request::Of { drive: task.unit as u8, what: Box::new(what) });
            ask
        });
        self.put(slot, Some(task));
    }

    /// The next portion, straight between the drive and those pieces of the memory of the guest. It says whether the command waited for one so long, or longer: if not, nothing is done.
    pub fn pass(&mut self, slot: usize, pieces: Pieces) -> bool {
        self.portion(slot, pieces.len_all(), Some(pieces), &[])
    }
    /// The next bytes for the guest, for the controller to give them: at most [`PART`]. They come in [`News::Moved`], perhaps before this ends.
    pub fn fetch(&mut self, slot: usize, len: u32) -> bool {
        matches!(self.s.phase(slot), Phase::ToGuest(_)) && len <= PART && self.portion(slot, len.into(), None, &[])
    }
    /// The next bytes of the guest, that the controller has: at most [`PART`].
    pub fn give(&mut self, slot: usize, bytes: &[u8]) -> bool {
        matches!(self.s.phase(slot), Phase::FromGuest(_)) && bytes.len() <= PART as usize && self.portion(slot, bytes.len() as u64, None, bytes)
    }
    fn portion(&mut self, slot: usize, len: u64, pieces: Option<Pieces>, bytes: &[u8]) -> bool {
        let (Phase::ToGuest(left) | Phase::FromGuest(left)) = self.s.phase(slot) else { return false };
        if len == 0 || len > left {
            return false;
        }
        let Some(mut task) = self.s.tasks.touch(slot).and_then(Option::take) else { return false };
        (task.moving, task.gone, task.own) = (len, 0, pieces.is_none());
        task.pieces = pieces.unwrap_or_default();
        if task.own && task.what == What::Write {
            task.held.extend(bytes);
            task.gone = len;
        }
        match task.what {
            What::Give => {
                let from = task.went as usize;
                let now = task.held[from..from + len as usize].to_vec();
                if !task.own {
                    self.writes.spread(&task.pieces, 0, &now);
                }
                self.moved(slot, task, now);
            }
            What::Take => {
                if task.own {
                    task.held.extend(bytes);
                } else {
                    match self.cx.memory().and_then(|m| gather(m, &task.pieces)) {
                        Ok(b) => task.held.extend(b),
                        Err(_) => {
                            self.end(slot, task, why::FAILED);
                            return true;
                        }
                    }
                }
                self.moved(slot, task, Vec::new());
            }
            _ => self.step(slot, task),
        }
        true
    }
    /// What comes next of a portion of a read or a write.
    fn step(&mut self, slot: usize, mut task: Task) {
        let sector = SECTOR as usize;
        if task.what == What::Write && task.left() > 0 && task.straight() == 0 {
            // Of a sector that is cut: what there is of it, until it is whole.
            let len = task.left().min(SECTOR - task.held.len() as u64);
            match self.cx.memory().and_then(|m| gather(m, &part_of(&task.pieces, task.gone, len))) {
                Ok(b) => task.held.extend(b),
                Err(_) => return self.end(slot, task, why::FAILED),
            }
            task.gone += len;
        }
        let writes = task.what == What::Write && task.held.len() >= sector;
        if task.left() == 0 && !writes {
            let bytes = if task.what == What::Read { std::mem::take(&mut task.held) } else { Vec::new() };
            return self.moved(slot, task, bytes);
        }
        self.on(slot, task);
    }
    /// The portion has gone.
    fn moved(&mut self, slot: usize, mut task: Task, bytes: Vec<u8>) {
        let own = task.own && matches!(task.what, What::Give | What::Read);
        task.went += task.moving;
        (task.moving, task.gone, task.own, task.pieces) = (0, 0, false, Pieces::default());
        self.news.push(News::Moved { slot, bytes: own.then_some(bytes) });
        if task.went < task.len {
            return self.put(slot, Some(task));
        }
        if task.loose {
            task = Task { what: What::Flush, ..Task::new(task.unit, task.cdb) };
            return self.on(slot, task);
        }
        if task.what != What::Take {
            return self.end(slot, task, why::NONE);
        }
        let (cdb, held) = (task.cdb, std::mem::take(&mut task.held));
        if let Some(act) = self.unit(task.unit.into(), |u| u.taken(&cdb, &held)) {
            self.go(slot, task, act);
        }
    }

    /// Makes the slot free of one that ended, and says how.
    pub fn take(&mut self, slot: usize) -> Option<(u8, Sense)> {
        let Phase::Ended { status, sense } = self.s.phase(slot) else { return None };
        self.put(slot, None);
        Some((status, sense))
    }
    /// The guest was told the sense with the end of the command: it does not have to ask for it, though it may.
    pub fn told(&mut self, unit: usize) {
        self.unit(unit, |u| u.was_told());
    }
    /// The guest does not want it any more. Whether it has gone; if not, [`News::Left`] says it when the drive has answered: until then it may still write, and in the memory of the guest too.
    pub fn abort(&mut self, slot: usize) -> bool {
        match self.s.tasks.touch(slot) {
            Some(Some(task)) if task.ask.is_some() => {
                task.leaves = true;
                false
            }
            Some(place) => {
                *place = None;
                true
            }
            None => true,
        }
    }
    /// The answer of a drive. Whether it was for this bus.
    pub fn answered(&mut self, ask: Ask, answer: &Answer) -> bool {
        if ask.0 & SHARED == SHARED {
            let Some(n) = self.s.looks.iter().position(|l| *l == Some(ask)) else { return false };
            self.s.looks[n] = None;
            if let Some(Some(what)) = self.unit(n, |u| u.medium(answer)) {
                self.news.push(News::Unit { unit: n, what });
            }
            // Any other answer is that nobody serves it, and it is not asked again.
            if matches!(answer, Answer::Medium { .. } | Answer::OpenPlease { .. }) {
                self.look(n);
            }
            for slot in 0..self.s.tasks.len() {
                if self.s.tasks[slot].as_ref().is_some_and(|t| t.what == What::Look && usize::from(t.unit) == n)
                    && self.s.units[n].medium.is_some()
                    && let Some(task) = self.s.tasks.touch(slot).and_then(Option::take)
                {
                    self.start(slot, task);
                }
            }
            return true;
        }
        let slot = (ask.0 & SHARED) as usize;
        if self.s.tasks.get(slot).and_then(Option::as_ref).is_none_or(|t| t.ask != Some(ask)) {
            return false;
        }
        let Some(mut task) = self.s.tasks.touch(slot).and_then(Option::take) else { return false };
        task.ask = None;
        if task.leaves {
            self.news.push(News::Left { slot });
            return true;
        }
        let round = task.what == What::Read && !task.first && task.straight() == 0;
        let well = match answer {
            Answer::Bytes(b) => round && b.len() as u64 == u64::from(task.round().2),
            Answer::Done => !round,
            _ => false,
        };
        if !well {
            let write = !matches!(task.what, What::Read) || task.first;
            let sense = self.unit(task.unit.into(), |u| u.failed(write, answer)).unwrap_or(why::FAILED);
            self.end(slot, task, sense);
            return true;
        }
        if std::mem::take(&mut task.first) {
            self.news.push(News::Phase { slot });
            self.put(slot, Some(task));
            return true;
        }
        match task.what {
            What::Read => {
                match answer {
                    Answer::Bytes(b) => {
                        let (from, len, _) = task.round();
                        let now = &b[from..from + len];
                        if task.own { task.held.extend(now) } else { self.writes.spread(&task.pieces, task.gone, now) }
                        task.gone += len as u64;
                    }
                    _ => task.gone += task.straight(),
                }
                self.step(slot, task);
            }
            What::Write => {
                match task.straight() {
                    0 => {
                        let whole = task.held.len() / SECTOR as usize * SECTOR as usize;
                        task.held.drain(..whole);
                        task.loose |= task.safe;
                    }
                    len => task.gone += len,
                }
                self.step(slot, task);
            }
            What::Zero | What::Same | What::Back => {
                let most = if task.what == What::Same { task.repeated() } else { LONG };
                let len = task.ranges[0].1;
                task.turn += (len - task.turn).min(most);
                if task.turn == len {
                    task.ranges.remove(0);
                    task.turn = 0;
                }
                if !task.ranges.is_empty() {
                    self.on(slot, task);
                } else if task.safe {
                    (task.what, task.safe) = (What::Flush, false);
                    task.held.clear();
                    self.on(slot, task);
                } else {
                    let ends = task.ends;
                    self.end(slot, task, ends);
                }
            }
            _ => {
                let ends = task.ends;
                self.end(slot, task, ends);
            }
        }
        true
    }

    /// The machine starts, or starts again, or its slot is reset: nothing of before counts.
    pub fn anew(&mut self) {
        for ask in self.s.tasks.iter().flatten().filter_map(|t| t.ask).chain(self.s.looks.iter().flatten().copied()) {
            self.cx.forget(ask);
        }
        for slot in 0..self.s.tasks.len() {
            self.put(slot, None);
        }
        for n in 0..self.set.len() {
            self.unit(n, |u| u.reset());
            self.look(n);
        }
    }
    /// The state came from another engine: nobody has what was asked. The same is asked, in the same order.
    pub fn resume(&mut self) {
        let mut all: Vec<(Ask, u8, Request)> = Vec::new();
        for task in self.s.tasks.iter().flatten() {
            if let (Some(ask), Some(what)) = (task.ask, task.request()) {
                all.push((ask, task.unit as u8, what));
            }
        }
        for (n, (look, s)) in self.s.looks.iter().zip(self.s.units.iter()).enumerate() {
            all.extend(look.map(|ask| (ask, n as u8, Request::Medium { seen: s.medium.as_ref().map_or(0, |m| m.change) })));
        }
        all.sort_by_key(|a| a.0);
        for (ask, drive, what) in all {
            self.cx.ask(ask, Request::Of { drive, what: Box::new(what) });
        }
    }
}
