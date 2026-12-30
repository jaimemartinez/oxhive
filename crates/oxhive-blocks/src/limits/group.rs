// Own
//! Disks that share their limits, and whose turn it is.
//!
//! Reads and writes wait in a line each. At the front of a line there is one request, that sleeps until the accounts let it start; all others sleep until they
//! are called. When the one at the front starts, the front is for the next disk of the circle that has something waiting, and within a disk for the oldest.

use super::account::{Account, UNIT};
use super::{Clock, Config};
use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Read,
    Write,
}

/// What a request takes from the accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    bytes: u64,
    /// It is a request, and not the rest of one that has already been counted.
    counts: bool,
}

struct Ticket {
    bell: Condvar,
    cost: Cost,
    /// It goes out now and is already charged. Changed and looked at with the lock of the group.
    free: AtomicBool,
}

#[derive(Default)]
struct Member {
    /// How many are draining it: meanwhile it is not limited.
    drained: usize,
    waiting: [VecDeque<Arc<Ticket>>; 2],
}

#[derive(Default)]
struct Line {
    /// The disks with something waiting.
    disks: BTreeSet<u64>,
    front: Option<(u64, Arc<Ticket>)>,
    /// Who had the last turn.
    turn: u64,
    /// The one at the front could start, and left the other line before.
    gave_way: bool,
}

struct State {
    config: Config,
    /// As the limits of the configuration.
    accounts: [Account; 6],
    now: u64,
    members: BTreeMap<u64, Member>,
    next: u64,
    lines: [Line; 2],
    last: Way,
}

/// Which accounts each way has to do with.
fn accounts(way: Way) -> [usize; 4] {
    match way {
        Way::Read => [0, 1, 3, 4],
        Way::Write => [0, 2, 3, 5],
    }
}

fn other(way: Way) -> Way {
    match way {
        Way::Read => Way::Write,
        Way::Write => Way::Read,
    }
}

impl State {
    fn at(&mut self, now: u64) {
        let gone = now.saturating_sub(self.now);
        if gone > 0 {
            self.accounts.iter_mut().for_each(|a| a.pass(gone));
            self.now = now;
        }
    }

    fn is_limited(&self, way: Way) -> bool {
        accounts(way).iter().any(|&i| self.accounts[i].is_limited())
    }

    /// Nanoseconds. Something without bytes does not wait because of them.
    fn wait(&self, way: Way, cost: Cost) -> u64 {
        accounts(way).iter().filter(|&&i| if i < 3 { cost.bytes > 0 } else { cost.counts }).map(|&i| self.accounts[i].wait()).max().unwrap_or(0)
    }

    fn charge(&mut self, way: Way, cost: Cost) {
        let size = self.config.size;
        let count = match cost.counts {
            false => 0,
            true if size > 0 && cost.bytes > size => (u128::from(cost.bytes) * UNIT).div_ceil(size.into()),
            true => UNIT,
        };
        for i in accounts(way) {
            self.accounts[i].add(if i < 3 { u128::from(cost.bytes) * UNIT } else { count });
        }
    }

    /// The front of the other line could start too, and it is its turn: with limits for both, neither of the two is left behind.
    fn gives_way(&self, way: Way) -> bool {
        let front = &self.lines[other(way) as usize].front;
        self.last == way && front.as_ref().is_some_and(|(_, t)| self.wait(other(way), t.cost) == 0)
    }

    /// Calls the next of the circle to the front, if there is nobody.
    fn elect(&mut self, way: Way) {
        let line = &mut self.lines[way as usize];
        if line.front.is_some() {
            return;
        }
        let next = line.disks.range(line.turn + 1..).next().or_else(|| line.disks.first()).copied();
        let ticket = next.and_then(|id| Some((id, self.members.get(&id)?.waiting[way as usize].front()?.clone())));
        if let Some((_, t)) = &ticket {
            t.bell.notify_one();
        }
        line.front = ticket;
    }

    fn ring(&mut self) {
        for line in &mut self.lines {
            line.gave_way = false;
            if let Some((_, t)) = &line.front {
                t.bell.notify_one();
            }
        }
    }

    fn started(&mut self, way: Way, cost: Cost) {
        self.charge(way, cost);
        self.last = way;
        let line = &mut self.lines[other(way) as usize];
        if std::mem::take(&mut line.gave_way)
            && let Some((_, t)) = &line.front
        {
            t.bell.notify_one();
        }
    }

    /// All that this disk has waiting goes out at once, charged.
    fn release(&mut self, id: u64) {
        for way in [Way::Read, Way::Write] {
            let Some(m) = self.members.get_mut(&id) else { return };
            for t in std::mem::take(&mut m.waiting[way as usize]) {
                t.free.store(true, Relaxed);
                t.bell.notify_one();
                self.charge(way, t.cost);
            }
            let line = &mut self.lines[way as usize];
            line.disks.remove(&id);
            if line.front.as_ref().is_some_and(|(f, _)| *f == id) {
                line.front = None;
                self.elect(way);
            }
        }
        // Who had given way to one that has gone.
        self.ring();
    }
}

pub struct Group {
    name: String,
    clock: Clock,
    state: Mutex<State>,
}

impl Group {
    /// The limits have been checked.
    pub fn new(name: &str, config: &Config, clock: &Clock) -> Arc<Self> {
        let mut state = State {
            config: *config,
            accounts: Default::default(),
            now: clock.now(),
            members: BTreeMap::new(),
            next: 1,
            lines: Default::default(),
            last: Way::Write,
        };
        state.accounts.iter_mut().zip(&config.limits).for_each(|(a, l)| a.set(l));
        let group = Arc::new(Self { name: name.into(), clock: clock.clone(), state: Mutex::new(state) });
        clock.follow(&group);
        group
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn config(&self) -> Config {
        self.lock().config
    }

    /// Whole or not at all. What has already passed is not forgiven, and who waits looks again how long.
    pub fn change(&self, how: impl FnOnce(&mut Config) -> Result<()>) -> Result<()> {
        let mut s = self.lock();
        let mut config = s.config;
        how(&mut config)?;
        config.check()?;
        s.at(self.clock.now());
        s.config = config;
        s.accounts.iter_mut().zip(&config.limits).for_each(|(a, l)| a.set(l));
        s.ring();
        Ok(())
    }

    /// How many disks are in it.
    pub fn disks(&self) -> usize {
        self.lock().members.len()
    }

    /// How many requests wait.
    pub fn waiting(&self) -> usize {
        self.lock().members.values().flat_map(|m| &m.waiting).map(VecDeque::len).sum()
    }

    /// How long until one that waits can start. `None`: nobody waits.
    pub fn next(&self) -> Option<Duration> {
        let mut s = self.lock();
        s.at(self.clock.now());
        let wait = |way: Way| s.lines[way as usize].front.as_ref().map(|(_, t)| s.wait(way, t.cost));
        [wait(Way::Read), wait(Way::Write)].into_iter().flatten().min().map(Duration::from_nanos)
    }

    pub(super) fn look_again(&self) {
        self.lock().ring();
    }

    fn enter(&self, drained: usize) -> u64 {
        let mut s = self.lock();
        let id = s.next;
        s.next += 1;
        s.members.insert(id, Member { drained, ..Member::default() });
        id
    }

    fn leave(&self, id: u64) {
        let mut s = self.lock();
        s.at(self.clock.now());
        s.release(id);
        s.members.remove(&id);
    }

    fn drain(&self, id: u64, begin: bool) {
        let mut s = self.lock();
        s.at(self.clock.now());
        let Some(m) = s.members.get_mut(&id) else { return };
        if begin {
            m.drained += 1;
            s.release(id);
        } else {
            m.drained -= 1;
        }
    }

    /// Returns when the request can start.
    fn pass(&self, id: u64, way: Way, cost: Cost) {
        let mut s = self.lock();
        s.at(self.clock.now());
        // It has left in between.
        let Some(member) = s.members.get(&id) else { return };
        if member.drained > 0 || !s.is_limited(way) {
            return s.charge(way, cost);
        }
        if s.lines[way as usize].front.is_none() && s.wait(way, cost) == 0 && !s.gives_way(way) {
            return s.started(way, cost);
        }
        let ticket = Arc::new(Ticket { bell: Condvar::new(), cost, free: AtomicBool::new(false) });
        if let Some(m) = s.members.get_mut(&id) {
            m.waiting[way as usize].push_back(ticket.clone());
        }
        s.lines[way as usize].disks.insert(id);
        s.elect(way);
        loop {
            if ticket.free.load(Relaxed) {
                return;
            }
            if !s.lines[way as usize].front.as_ref().is_some_and(|(_, t)| Arc::ptr_eq(t, &ticket)) {
                s = ticket.bell.wait(s).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            s.at(self.clock.now());
            let wait = s.wait(way, cost);
            if wait > 0 {
                s = self.clock.wait(&ticket.bell, s, wait);
                continue;
            }
            if s.gives_way(way) {
                s.lines[way as usize].gave_way = true;
                if let Some((_, t)) = &s.lines[other(way) as usize].front {
                    t.bell.notify_one();
                }
                s = ticket.bell.wait(s).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let more = s.members.get_mut(&id).is_some_and(|m| {
                m.waiting[way as usize].pop_front();
                !m.waiting[way as usize].is_empty()
            });
            let line = &mut s.lines[way as usize];
            if !more {
                line.disks.remove(&id);
            }
            line.turn = id;
            line.front = None;
            line.gave_way = false;
            s.started(way, cost);
            return s.elect(way);
        }
    }
}

#[derive(Default)]
struct Seat {
    group: Option<(Arc<Group>, u64)>,
    drained: usize,
}

/// A disk, that may be in a group.
#[derive(Default)]
pub struct Disk(RwLock<Seat>);

impl Disk {
    pub fn new() -> Self {
        Self::default()
    }

    fn seat(&self) -> std::sync::RwLockWriteGuard<'_, Seat> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Out of the one where it was, if any. What it had waiting there goes out at once.
    pub fn join(&self, group: &Arc<Group>) {
        let mut seat = self.seat();
        if let Some((old, id)) = seat.group.take() {
            old.leave(id);
        }
        let id = group.enter(seat.drained);
        seat.group = Some((group.clone(), id));
    }

    /// What it had waiting goes out at once, and from now on it has no limits.
    pub fn leave(&self) {
        if let Some((group, id)) = self.seat().group.take() {
            group.leave(id);
        }
    }

    pub fn group(&self) -> Option<Arc<Group>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).group.as_ref().map(|(g, _)| g.clone())
    }

    /// Without limits until what it returns is dropped, and what waits goes out at once.
    pub fn drain(&self) -> Drained<'_> {
        self.count(true);
        Drained(self)
    }

    fn count(&self, begin: bool) {
        let mut seat = self.seat();
        seat.drained = if begin { seat.drained + 1 } else { seat.drained - 1 };
        if let Some((group, id)) = &seat.group {
            group.drain(*id, begin);
        }
    }

    fn pass(&self, way: Way, cost: Cost) {
        // Nobody can be waiting with the seat held: it is what is taken to let them go.
        let group = self.0.read().unwrap_or_else(PoisonError::into_inner).group.clone();
        if let Some((group, id)) = group {
            group.pass(id, way, cost);
        }
    }

    /// Each of these returns when the request can start.
    pub fn read(&self, bytes: u64) {
        self.pass(Way::Read, Cost { bytes, counts: true });
    }
    pub fn write(&self, bytes: u64) {
        self.pass(Way::Write, Cost { bytes, counts: true });
    }
    /// Zeros or a discard that move nothing.
    pub fn clear(&self) {
        self.pass(Way::Write, Cost { bytes: 0, counts: true });
    }
    /// The bytes of one that was counted with [`Disk::clear`] and has to be written after all.
    pub fn rest(&self, bytes: u64) {
        self.pass(Way::Write, Cost { bytes, counts: false });
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        self.leave();
    }
}

pub struct Drained<'a>(&'a Disk);

impl Drop for Drained<'_> {
    fn drop(&mut self) {
        self.0.count(false);
    }
}

/// The groups of a program, by their names.
pub struct Groups {
    clock: Clock,
    all: Mutex<HashMap<String, Held>>,
}

struct Held {
    group: Weak<Group>,
    /// Of an object: it stays although nobody uses it.
    kept: Option<Arc<Group>>,
}

impl Groups {
    pub fn new(clock: Clock) -> Self {
        Self { clock, all: Mutex::default() }
    }

    fn all(&self) -> MutexGuard<'_, HashMap<String, Held>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `Throttle group 'X' does not exist`
    pub fn get(&self, name: &str) -> Result<Arc<Group>> {
        self.all().get(name).and_then(|h| h.group.upgrade()).ok_or_else(|| Error::invalid(format!("Throttle group '{name}' does not exist")))
    }

    /// The one with that name, or a new one without limits that goes away with its last disk.
    pub fn named(&self, name: &str) -> Arc<Group> {
        let mut all = self.all();
        if let Some(g) = all.get(name).and_then(|h| h.group.upgrade()) {
            return g;
        }
        all.retain(|_, h| h.group.strong_count() > 0);
        let group = Group::new(name, &Config::default(), &self.clock);
        all.insert(name.into(), Held { group: Arc::downgrade(&group), kept: None });
        group
    }

    /// That of an object.
    pub fn create(&self, name: &str, config: &Config) -> Result<Arc<Group>> {
        config.check()?;
        let mut all = self.all();
        if all.get(name).is_some_and(|h| h.group.strong_count() > 0) {
            return Err(Error::invalid("A group with this name already exists"));
        }
        let group = Group::new(name, config, &self.clock);
        all.insert(name.into(), Held { group: Arc::downgrade(&group), kept: Some(group.clone()) });
        Ok(group)
    }

    /// Of an object, if no disk uses it.
    pub fn delete(&self, name: &str) -> Result<()> {
        use crate::options::objects::{in_use, not_found};
        let mut all = self.all();
        match all.get(name).and_then(|h| h.kept.as_ref()) {
            None => Err(not_found(name)),
            Some(g) if g.disks() > 0 => Err(in_use(name)),
            Some(_) => {
                all.remove(name);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
