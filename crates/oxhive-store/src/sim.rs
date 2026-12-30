//! Simulated disk and network, deterministic from a seed. For tests only.

use crate::disk::{Disk, Files};
use crate::engine::{Config, Engine, Error, Format};
use crate::proto::{Lease, NodeId, Request, Response, Transport};
use crate::replica::{Front, HISTORY, Plan, Replica, all_found};
use crate::writer::Aside;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

const SECTOR: usize = 512;

/// SplitMix64: good enough for tests and always the same for a given seed.
#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Integer in [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        self.draw() % n.max(1)
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

// ---- Disk ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Power fails halfway through the operation: nothing works until `power_cut`.
    Cut,
    /// The operation fails. For an fsync, part of the pending data is also marked clean without
    /// having reached the disk, as Linux does.
    Error,
    /// No space left from here on.
    Full,
}

/// Where a growing file may stop halfway: file systems grow them by whole sectors.
fn partial(from: usize, to: usize) -> usize {
    from.max(to / SECTOR * SECTOR)
}

#[derive(Clone, Default)]
struct Inode {
    /// What programs see.
    cache: Vec<u8>,
    /// What survives a power cut.
    durable: Vec<u8>,
    dirty: BTreeSet<usize>,
    resized: bool,
}

impl Inode {
    /// Takes the first `n` bytes of a sector to disk.
    fn flush(&mut self, sector: usize, n: usize) {
        let from = sector * SECTOR;
        let to = (from + n).min(self.cache.len()).min(self.durable.len());
        if from < to {
            self.durable[from..to].copy_from_slice(&self.cache[from..to]);
        }
    }

    /// Settles a random part of the pending data.
    fn flush_some(&mut self, rng: &mut Rng) {
        if self.resized {
            let (a, b) = (self.durable.len().min(self.cache.len()), self.durable.len().max(self.cache.len()));
            let len = match rng.below(4) {
                0 => self.durable.len(),
                1 => partial(a, a + rng.below((b - a) as u64 + 1) as usize),
                _ => self.cache.len(),
            };
            self.durable.resize(len, 0);
        }
        let mode = rng.below(4);
        for s in std::mem::take(&mut self.dirty) {
            match (mode, rng.below(8)) {
                (0, _) | (2.., 0..=2) => {}
                (1, _) | (_, 3..=6) => self.flush(s, SECTOR),
                _ => self.flush(s, rng.below(SECTOR as u64) as usize),
            }
        }
        self.resized = false;
    }
}

#[derive(Clone)]
struct DiskState {
    inodes: BTreeMap<u64, Inode>,
    cache: BTreeMap<String, u64>,
    durable: BTreeMap<String, u64>,
    dirty: BTreeSet<String>,
    next_inode: u64,
    ops: u64,
    fail_at: Option<(u64, Fault)>,
    dead: bool,
    full: bool,
    fired: bool,
    rng: Rng,
}

/// In-memory disk. Clones share contents; `snapshot` makes a separate copy.
#[derive(Clone)]
pub struct SimDisk(Arc<Mutex<DiskState>>);

fn gone() -> io::Error {
    io::Error::other("simulated power cut")
}

impl SimDisk {
    pub fn new(seed: u64) -> Self {
        Self(Arc::new(Mutex::new(DiskState {
            inodes: BTreeMap::new(),
            cache: BTreeMap::new(),
            durable: BTreeMap::new(),
            dirty: BTreeSet::new(),
            next_inode: 0,
            ops: 0,
            fail_at: None,
            dead: false,
            full: false,
            fired: false,
            rng: Rng(seed),
        })))
    }

    fn st(&self) -> MutexGuard<'_, DiskState> {
        self.0.lock().expect("simulated disk")
    }

    pub fn snapshot(&self) -> Self {
        Self(Arc::new(Mutex::new(self.st().clone())))
    }

    pub fn reseed(&self, seed: u64) {
        self.st().rng = Rng(seed);
    }

    /// Operations so far.
    pub fn ops(&self) -> u64 {
        self.st().ops
    }

    /// Causes a fault `n` operations from now (0: the next one).
    pub fn fail_in(&self, n: u64, fault: Fault) {
        let mut s = self.st();
        s.fail_at = Some((s.ops + n, fault));
        s.fired = false;
    }

    /// Whether the fault requested with `fail_in` actually happened.
    pub fn fired(&self) -> bool {
        self.st().fired
    }

    pub fn dead(&self) -> bool {
        self.st().dead
    }

    /// Program restart: the cache is kept and there is space again.
    pub fn restart(&self) {
        let mut s = self.st();
        s.fail_at = None;
        s.full = false;
    }

    /// Power cut: a random part of whatever was not fsynced remains.
    pub fn power_cut(&self) {
        self.restart();
        let mut s = self.st();
        let s = &mut *s;
        for i in s.inodes.values_mut() {
            i.flush_some(&mut s.rng);
            i.cache = i.durable.clone();
        }
        s.settle_names();
        s.cache = s.durable.clone();
        s.dead = false;
    }

    pub fn files(&self) -> Vec<(String, usize)> {
        let s = self.st();
        s.cache.iter().map(|(n, i)| (n.clone(), s.inodes[i].cache.len())).collect()
    }

    /// Flips a bit, both in the cache and on disk.
    pub fn flip(&self, name: &str, byte: usize, bit: u8) {
        let mut s = self.st();
        let id = s.cache[name];
        let i = s.inodes.get_mut(&id).expect("exists");
        i.cache[byte] ^= 1 << bit;
        if let Some(b) = i.durable.get_mut(byte) {
            *b ^= 1 << bit;
        }
    }

    pub fn delete(&self, name: &str) {
        let mut s = self.st();
        s.cache.remove(name);
        s.durable.remove(name);
    }
}

impl DiskState {
    /// Randomly settles file creations and removals, each on its own.
    fn settle_names(&mut self) {
        for n in std::mem::take(&mut self.dirty) {
            if self.rng.chance(50) {
                self.settle_name(&n);
            }
        }
    }

    fn settle_name(&mut self, n: &str) {
        match self.cache.get(n) {
            Some(i) => self.durable.insert(n.into(), *i),
            None => self.durable.remove(n),
        };
    }

    /// Counts the operation and says whether it must fail.
    fn op(&mut self, allocates: bool) -> io::Result<Option<Fault>> {
        if self.dead {
            return Err(gone());
        }
        let n = self.ops;
        self.ops += 1;
        let due = self.fail_at.filter(|(at, f)| if *f == Fault::Full { n >= *at && allocates } else { n == *at });
        if let Some((_, f)) = due {
            self.fail_at = None;
            self.fired = true;
            self.dead = f == Fault::Cut;
            self.full = f == Fault::Full;
            return Ok(Some(f));
        }
        Ok((self.full && allocates).then_some(Fault::Full))
    }

    /// For operations that happen entirely or not at all.
    fn atomic(&mut self, allocates: bool) -> io::Result<(bool, io::Result<()>)> {
        Ok(match self.op(allocates)? {
            None => (true, Ok(())),
            Some(Fault::Cut) => (self.rng.chance(50), Err(gone())),
            Some(Fault::Error) => (false, Err(io::Error::other("simulated I/O error"))),
            Some(Fault::Full) => (false, Err(io::ErrorKind::StorageFull.into())),
        })
    }

    fn inode(&mut self, name: &str) -> io::Result<&mut Inode> {
        let id = self.cache.get(name).ok_or(io::ErrorKind::NotFound)?;
        Ok(self.inodes.get_mut(id).expect("exists"))
    }
}

impl Disk for SimDisk {
    fn list(&mut self) -> io::Result<Vec<String>> {
        let mut s = self.st();
        s.atomic(false)?.1?;
        Ok(s.cache.keys().cloned().collect())
    }

    fn len(&mut self, name: &str) -> io::Result<u64> {
        let mut s = self.st();
        s.atomic(false)?.1?;
        Ok(s.inode(name)?.cache.len() as u64)
    }

    fn read(&mut self, name: &str, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut s = self.st();
        s.atomic(false)?.1?;
        let off = off as usize;
        let src = s.inode(name)?.cache.get(off..off + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(src);
        Ok(())
    }

    fn create(&mut self, name: &str) -> io::Result<()> {
        let mut s = self.st();
        if s.cache.contains_key(name) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (apply, result) = s.atomic(true)?;
        if apply {
            let id = s.next_inode;
            s.next_inode += 1;
            s.inodes.insert(id, Inode::default());
            s.cache.insert(name.into(), id);
            s.dirty.insert(name.into());
        }
        result
    }

    fn write(&mut self, name: &str, off: u64, data: &[u8]) -> io::Result<()> {
        let mut s = self.st();
        let fault = s.op(true)?;
        let n = if fault.is_some() { s.rng.below(data.len() as u64 + 1) as usize } else { data.len() };
        let off = off as usize;
        let n = if n < data.len() { partial(off, off + n) - off } else { n };
        let i = s.inode(name)?;
        assert!(off <= i.cache.len(), "the engine must not leave holes");
        if n > 0 {
            if off + n > i.cache.len() {
                i.cache.resize(off + n, 0);
                i.resized = true;
            }
            i.cache[off..off + n].copy_from_slice(&data[..n]);
            i.dirty.extend(off / SECTOR..=(off + n - 1) / SECTOR);
        }
        match fault {
            None => Ok(()),
            Some(Fault::Cut) => Err(gone()),
            Some(Fault::Error) => Err(io::Error::other("simulated write error")),
            Some(Fault::Full) => Err(io::ErrorKind::StorageFull.into()),
        }
    }

    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        let mut s = self.st();
        let (apply, result) = s.atomic(false)?;
        if apply {
            let i = s.inode(name)?;
            i.cache.truncate(len as usize);
            i.resized = true;
        }
        result
    }

    fn sync(&mut self, name: &str) -> io::Result<()> {
        let mut s = self.st();
        let s = &mut *s;
        let fault = s.op(false)?;
        let mut rng = s.rng.clone();
        let i = s.inode(name)?;
        match fault {
            None | Some(Fault::Full) => {
                i.durable.resize(i.cache.len(), 0);
                i.resized = false;
                for d in std::mem::take(&mut i.dirty) {
                    i.flush(d, SECTOR);
                }
                Ok(())
            }
            Some(f) => {
                i.flush_some(&mut rng);
                s.rng = rng;
                Err(if f == Fault::Cut { gone() } else { io::Error::other("simulated fsync failure") })
            }
        }
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        let mut s = self.st();
        let (apply, result) = s.atomic(false)?;
        if apply {
            s.cache.remove(name).ok_or(io::ErrorKind::NotFound)?;
            s.dirty.insert(name.into());
        }
        result
    }

    fn sync_dir(&mut self) -> io::Result<()> {
        let mut s = self.st();
        match s.op(false)? {
            None | Some(Fault::Full) => {
                for n in std::mem::take(&mut s.dirty) {
                    s.settle_name(&n);
                }
                Ok(())
            }
            Some(f) => {
                s.settle_names();
                Err(if f == Fault::Cut { gone() } else { io::Error::other("simulated directory fsync failure") })
            }
        }
    }

    fn random(&mut self) -> io::Result<u64> {
        Ok(self.st().rng.draw())
    }

    fn files(&self) -> Arc<dyn Files> {
        Arc::new(self.clone())
    }
}

impl Files for SimDisk {
    fn read(&self, name: &str, off: u64, buf: &mut [u8], _: bool) -> io::Result<()> {
        Disk::read(&mut self.clone(), name, off, buf)
    }
}

// ---- Network ----

pub type ActorId = usize;

/// What a replica is asked to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moment {
    /// Another writer takes the volume.
    Take,
    Seal,
    /// It is given what it lacks.
    Rebuild,
    /// It gives what it has, to a guest or for another one that lacks it.
    Read,
    Write,
}

impl Moment {
    fn of(req: &Request) -> Option<Self> {
        Some(match req {
            Request::Prepare { .. } => Self::Take,
            Request::Seal { .. } => Self::Seal,
            Request::Write { joining: true, .. } => Self::Rebuild,
            Request::Read { .. } => Self::Read,
            Request::Write { .. } => Self::Write,
            _ => return None,
        })
    }
}

/// Events scheduled before starting.
#[derive(Clone, Debug)]
pub enum Chaos {
    /// Cuts communication both ways between a writer and a replica.
    Block(ActorId, NodeId),
    /// All communication is restored.
    Unblock,
    PowerCut(NodeId),
    PowerCutAll,
    /// Disk fault n operations from now.
    DiskFault(NodeId, u64, Fault),
    /// The same, but from the next request of that kind that the replica gets.
    FaultAt(NodeId, Moment, u64, Fault),
    /// Percentage of openings that fail too.
    Rough(u64),
    /// Flips a random bit in the files of a replica.
    Flip(NodeId),
    /// The same in the last records that it wrote, where damage resembles a write that never ended.
    FlipEnd(NodeId),
    /// Swaps the disk for an empty one, formatted as a replacement.
    Replace(NodeId),
    /// The service of a node stops without ending: nothing is lost, not even what others send to it,
    /// and all of it goes on at `Wake`. With the writer that lives in it, if there is one.
    Hang(NodeId, Option<ActorId>),
    Wake(NodeId),
    /// The drive of a replica does not end what it was given to store, until `Flow`. With `SimNet::readers`, it goes on
    /// answering what does not wait for that.
    Stall(NodeId),
    Flow(NodeId),
    /// End of trouble: perfect network and all replicas running.
    Settle,
}

enum Event {
    Request { actor: ActorId, node: NodeId, id: u64, lease: Lease, req: Request },
    /// A thread that reads gets to the drive. Only if it is still the same process.
    Reading { life: u64, plan: Plan, actor: ActorId, node: NodeId, id: u64, lease: Lease, req: Request },
    /// The same as a request, for the thread that stores.
    Queued { actor: ActorId, node: NodeId, id: u64, lease: Lease, req: Request },
    Response { actor: ActorId, node: NodeId, id: u64, resp: Response },
    Restart { node: NodeId, power: bool },
    Chaos(Chaos),
}

#[derive(Clone, Copy, Debug)]
pub struct NetConfig {
    /// Maximum usual delay, in microseconds.
    pub delay: u64,
    pub drop: u64,
    pub duplicate: u64,
    /// Percentage of messages that take much longer, and so arrive out of order.
    pub straggle: u64,
}

impl NetConfig {
    pub const PERFECT: Self = Self { delay: 200, drop: 0, duplicate: 0, straggle: 0 };
}

struct Node {
    disk: SimDisk,
    engine: Config,
    replica: Option<Replica>,
    /// How many times it has started.
    life: u64,
    /// What waits for its drive, if it does not go on.
    stalled: Option<Vec<Event>>,
    restarting: bool,
    waiting: Vec<(Moment, u64, Fault)>,
    /// Bits were flipped in its disk, or it was replaced.
    hurt: bool,
}

#[derive(Default)]
struct Actor {
    inbox: VecDeque<(NodeId, u64, Response)>,
    /// When it wakes up if nothing arrives first.
    wake: Option<u64>,
    only_time: bool,
    done: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub power_cuts: u64,
    pub disk_faults: u64,
    pub flips: u64,
    pub messages: u64,
    pub dropped: u64,
    pub replaced: u64,
    pub hangs: u64,
    pub stalls: u64,
    /// Answered without waiting for what was being stored, those that then did not find it as it was, and those answered
    /// by a replica whose drive did not go on.
    pub fronted: u64,
    pub missed: u64,
    pub past: u64,
    /// Seals that arrived when another one at hand had data that was missing there, and had not when they were sent.
    pub late_seals: u64,
    /// Blocks written over after putting aside what was there.
    pub aside: u64,
    /// Opens that detected damage.
    pub corrupt_opens: u64,
    /// Digest of everything that happened, to check that it repeats exactly.
    pub trace: u64,
}

struct World {
    now: u64,
    seq: u64,
    stamp: u64,
    queue: BTreeMap<(u64, u64), Event>,
    nodes: BTreeMap<NodeId, Node>,
    actors: Vec<Actor>,
    blocked: BTreeSet<(ActorId, NodeId)>,
    /// The writer that hangs with each node, and what waits there.
    hung: BTreeMap<NodeId, (Option<ActorId>, Vec<Event>)>,
    net: NetConfig,
    turn: Option<ActorId>,
    settled: bool,
    rough: u64,
    rng: Rng,
    stats: Stats,
    /// A replica that nothing had damaged and said that it was, or that sealed without data that another one has.
    wronged: Option<String>,
    /// The orders to seal that were already looked at.
    seals: BTreeSet<(ActorId, u64)>,
    witness: Option<NodeId>,
    /// Percentage of the questions that are answered apart from what is stored, as `Keeper` does, and what decides which:
    /// the histories of before are the same without it.
    readers: u64,
    side: Rng,
}

/// Network with a virtual clock. Writers are threads, but only one advances at a time and
/// always in the same order for a given seed.
#[derive(Clone)]
pub struct SimNet {
    world: Arc<(Mutex<World>, Condvar)>,
}

/// A writer's end.
pub struct SimEndpoint {
    net: SimNet,
    actor: ActorId,
}

impl SimNet {
    pub fn new(seed: u64, net: NetConfig, disks: BTreeMap<NodeId, SimDisk>, engine: Config, actors: usize) -> Self {
        let nodes = disks.into_iter().map(|(n, disk)| (n, Node { disk, engine, replica: None, life: 0, stalled: None, restarting: false, waiting: Vec::new(), hurt: false })).collect();
        let mut w = World {
            now: 0,
            seq: 0,
            stamp: 0,
            queue: BTreeMap::new(),
            nodes,
            actors: (0..actors).map(|_| Actor { wake: Some(0), only_time: true, ..Actor::default() }).collect(),
            blocked: BTreeSet::new(),
            hung: BTreeMap::new(),
            net,
            turn: None,
            settled: false,
            rough: 15,
            rng: Rng(seed),
            stats: Stats::default(),
            wronged: None,
            seals: BTreeSet::new(),
            witness: None,
            readers: 0,
            side: Rng(!seed),
        };
        for n in w.nodes.keys().copied().collect::<Vec<_>>() {
            w.start(n);
        }
        w.turn = w.next_actor();
        Self { world: Arc::new((Mutex::new(w), Condvar::new())) }
    }

    /// Each writer must use its own from its own thread.
    pub fn endpoint(&self, actor: ActorId) -> SimEndpoint {
        SimEndpoint { net: self.clone(), actor }
    }

    pub fn schedule(&self, at: Duration, what: Chaos) {
        self.lock().push(at.as_micros() as u64, Event::Chaos(what));
    }

    /// Which one keeps no data, for whoever checks what the others seal.
    pub fn witness(&self, node: Option<NodeId>) {
        self.lock().witness = node;
    }

    /// How many questions are answered by other threads than the one that stores, in percentage.
    pub fn readers(&self, percent: u64) {
        self.lock().readers = percent;
    }

    pub fn wronged(&self) -> Option<String> {
        self.lock().wronged.clone()
    }

    pub fn stats(&self) -> Stats {
        self.lock().stats
    }

    fn lock(&self) -> MutexGuard<'_, World> {
        self.world.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl World {
    fn push(&mut self, at: u64, e: Event) {
        self.seq += 1;
        self.queue.insert((at, self.seq), e);
    }

    /// Queues a message, or not, depending on the network.
    fn deliver(&mut self, make: impl Fn() -> Event) {
        let NetConfig { delay, drop, duplicate, straggle } = self.net;
        self.stats.messages += 1;
        for _ in 0..1 + self.rng.chance(duplicate) as u64 {
            if self.rng.chance(drop) {
                self.stats.dropped += 1;
                continue;
            }
            let span = if self.rng.chance(straggle) { delay * 50 } else { delay };
            let at = self.now + 20 + self.rng.below(span);
            self.push(at, make());
        }
    }

    fn note(&mut self, what: u64) {
        self.stats.trace = Rng(self.stats.trace ^ what ^ (self.now << 8)).draw();
    }

    /// Advances until some writer can continue.
    fn next_actor(&mut self) -> Option<ActorId> {
        loop {
            if self.actors.iter().all(|a| a.done) {
                return None;
            }
            let hung: BTreeSet<ActorId> = self.hung.values().filter_map(|h| h.0).collect();
            let ready = |(i, a): (usize, &Actor)| !a.done && !hung.contains(&i) && ((!a.only_time && !a.inbox.is_empty()) || a.wake.is_some_and(|t| t <= self.now));
            if let Some(i) = self.actors.iter().enumerate().position(ready) {
                return Some(i);
            }
            let wake = self.actors.iter().enumerate().filter(|(i, a)| !a.done && !hung.contains(i)).filter_map(|(_, a)| a.wake).min();
            match self.queue.first_key_value().map(|(k, _)| *k) {
                Some(k) if wake.is_none_or(|w| k.0 <= w) => {
                    self.now = self.now.max(k.0);
                    let e = self.queue.remove(&k).expect("exists");
                    self.process(e);
                }
                _ => self.now = wake.expect("every waiting writer has a deadline"),
            }
        }
    }

    fn process(&mut self, e: Event) {
        match e {
            Event::Request { actor, node, id, lease, req } => {
                self.note(id << 3 | 1);
                if self.blocked.contains(&(actor, node)) {
                    return;
                }
                if let Some((_, waiting)) = self.hung.get_mut(&node) {
                    return waiting.push(Event::Request { actor, node, id, lease, req });
                }
                if let Some(req) = self.front(actor, node, id, lease, req) {
                    self.process(Event::Queued { actor, node, id, lease, req });
                }
            }
            Event::Reading { life, plan, actor, node, id, lease, req } => {
                self.note(id << 3 | 3);
                if let Some((_, waiting)) = self.hung.get_mut(&node) {
                    return waiting.push(Event::Reading { life, plan, actor, node, id, lease, req });
                }
                let n = &self.nodes[&node];
                if n.replica.is_none() || n.life != life {
                    return;
                }
                let read = plan.read(&n.disk, true).and_then(all_found);
                if n.disk.dead() {
                    self.nodes.get_mut(&node).expect("exists").replica = None;
                    self.stats.power_cuts += 1;
                    return self.restart_later(node, true);
                }
                match read {
                    Some(resp) => {
                        self.stats.past += n.stalled.is_some() as u64;
                        self.stats.fronted += 1;
                        self.deliver(|| Event::Response { actor, node, id, resp: resp.clone() });
                    }
                    None => {
                        self.stats.missed += 1;
                        self.process(Event::Queued { actor, node, id, lease, req });
                    }
                }
            }
            Event::Queued { actor, node, id, lease, req } => {
                let n = self.nodes.get_mut(&node).expect("exists");
                let Some(r) = &mut n.replica else { return };
                if let Some(waiting) = &mut n.stalled {
                    return waiting.push(Event::Queued { actor, node, id, lease, req });
                }
                if !self.settled && let Some(i) = n.waiting.iter().position(|w| Some(w.0) == Moment::of(&req)) {
                    let (_, ops, fault) = n.waiting.remove(i);
                    self.stats.disk_faults += 1;
                    n.disk.fail_in(ops, fault);
                }
                let seals = matches!(req, Request::Seal { .. });
                // Good data that is going to be told to be lost.
                let mut over = Vec::new();
                if let Request::Write { items, .. } = &req && !n.hurt {
                    for i in items.iter().filter(|i| i.data.is_none() && i.block < HISTORY) {
                        over.extend(r.engine.inventory(lease.vol, i.block, 1).into_iter().filter(|b| b.0 == i.block && b.2 && b.1 < i.key));
                    }
                }
                let resp = r.handle(lease, req);
                if resp == Response::Written {
                    let there = |place| r.engine.inventory(lease.vol, place, 1).first().is_some_and(|b| b.0 == place && b.2);
                    if let Some((b, key, _)) = over.iter().find(|(b, key, _)| !there(Aside::place(*b, *key)) || !there(Aside::place(*b, *key) + 1)) {
                        self.wronged.get_or_insert(format!("replica {node} writes over the data of block {b}, version {key:?}, without having put it aside"));
                    }
                    self.stats.aside += over.len() as u64;
                }
                let failed = r.engine.failure().is_some();
                let dead = n.disk.dead();
                // It was not so when it was sent: another one joined while this was on its way, or it came again.
                if seals && self.seals_without(actor, node, lease).is_some() {
                    self.stats.late_seals += 1;
                }
                if dead {
                    self.nodes.get_mut(&node).expect("exists").replica = None;
                    self.stats.power_cuts += 1;
                    self.restart_later(node, true);
                    return;
                }
                if failed {
                    // Someone restarts it after a while, sometimes power cycling the machine.
                    let power = self.rng.chance(30);
                    self.restart_later(node, power);
                }
                self.deliver(|| Event::Response { actor, node, id, resp: resp.clone() });
            }
            Event::Response { actor, node, id, resp } => {
                self.note(id << 3 | 2);
                if !self.blocked.contains(&(actor, node)) {
                    self.actors[actor].inbox.push_back((node, id, resp));
                }
            }
            Event::Restart { node, power } => {
                let n = self.nodes.get_mut(&node).expect("exists");
                n.restarting = false;
                n.replica = None;
                // A thread that reads may have found the power cut when it was already going to start again for something else.
                if power || n.disk.dead() { n.disk.power_cut() } else { n.disk.restart() }
                self.start(node);
            }
            Event::Chaos(c) => self.chaos(c),
        }
    }

    /// What `Keeper` does with a question before giving it to the thread that stores. Gives it back if it is for that one.
    fn front(&mut self, actor: ActorId, node: NodeId, id: u64, lease: Lease, req: Request) -> Option<Request> {
        if self.readers == 0 || !self.side.chance(self.readers) {
            return Some(req);
        }
        let n = &self.nodes[&node];
        let Some(r) = &n.replica else { return Some(req) };
        let (front, life, stalled) = (Front::new(r), n.life, n.stalled.is_some());
        match &req {
            Request::Beat => {
                let Some(resp) = front.beat(lease) else { return Some(req) };
                self.stats.past += stalled as u64;
                self.stats.fronted += 1;
                self.deliver(|| Event::Response { actor, node, id, resp: resp.clone() });
            }
            Request::Read { blocks } => {
                let after = n.stalled.iter().flatten().any(|e| matches!(e, Event::Queued { lease: l, req: Request::Write { .. }, .. } if l.vol == lease.vol));
                let Some(plan) = front.plan(lease, blocks).filter(|_| !after) else { return Some(req) };
                // Meanwhile what it was going to read may be written again, cleaned or cut short.
                let wait = if !self.settled && self.side.chance(20) { 30_000 } else { 300 };
                let at = self.now + self.side.below(wait);
                self.push(at, Event::Reading { life, plan, actor, node, id, lease, req });
            }
            _ => return Some(req),
        }
        None
    }

    /// To seal is to be up to date, except for what nobody at hand has. The writer cannot be asked who has it: it is
    /// what it knows that may be wrong. With a witness it needs to know what all the copies hold; without one, only
    /// those that have sealed the same epoch are surely at hand. An engine that failed does not count: when its disk
    /// dies, it takes for lost whatever it cannot read, and on the disk everything is as it was.
    fn seals_without(&self, actor: ActorId, node: NodeId, lease: Lease) -> Option<String> {
        let engine = |n: &Node| n.replica.as_ref().map(|r| &r.engine).filter(|e| !n.hurt && e.failure().is_none()).map(|e| (e.meta(lease.vol).unwrap_or_default(), e.inventory(lease.vol, 0, usize::MAX)));
        let (meta, inv) = engine(&self.nodes[&node])?;
        // One that has promised to another writer refuses it.
        let without: Vec<_> = inv.into_iter().filter(|b| !b.2 && meta.promised == (lease.epoch, lease.nonce)).collect();
        if without.is_empty() {
            return None;
        }
        self.nodes.iter().filter(|(o, n)| **o != node && !self.hung.contains_key(o) && n.stalled.is_none()).find_map(|(other, n)| {
            let (meta, inv) = engine(n)?;
            if self.witness.is_none() && (self.blocked.contains(&(actor, *other)) || meta.sealed != lease.epoch) {
                return None;
            }
            let (b, key, _) = without.iter().find(|b| inv.contains(&(b.0, b.1, true)))?;
            Some(format!("replica {node} seals epoch {} without the data of block {b}, version {key:?}, and replica {other} has it", lease.epoch))
        })
    }

    fn restart_later(&mut self, node: NodeId, power: bool) {
        let after = if self.settled { 1000 } else { 1000 + self.rng.below(200_000) };
        let n = self.nodes.get_mut(&node).expect("exists");
        if !n.restarting {
            n.restarting = true;
            let at = self.now + after;
            self.push(at, Event::Restart { node, power });
        }
    }

    fn start(&mut self, node: NodeId) {
        self.note(node as u64);
        // Sometimes startup fails too.
        let trouble = !self.settled && self.now > 0 && self.rng.chance(self.rough);
        let (at, fault) = (self.rng.below(30), if self.rng.chance(70) { Fault::Cut } else { Fault::Error });
        let n = self.nodes.get_mut(&node).expect("exists");
        n.life += 1;
        // Nothing of what waited there was answered.
        n.stalled = None;
        if trouble {
            n.disk.fail_in(at, fault);
        }
        match Engine::open(Box::new(n.disk.clone()), n.engine) {
            Ok(e) => {
                self.stats.corrupt_opens += !e.report().corruption.is_empty() as u64;
                if !n.hurt && self.wronged.is_none() && (e.suspicion() > 0 || !e.report().corruption.is_empty()) {
                    self.wronged = Some(format!("replica {node} says that it is damaged and nothing damaged it: {}", e.report().corruption.join("; ")));
                }
                n.replica = Some(Replica::new(e));
            }
            // A flipped bit in the only header leaves the directory unformatted.
            Err(Error::NoFormat) if self.stats.flips > 0 => self.replace(node),
            Err(e) => {
                assert!(n.disk.fired(), "replica {node} does not open although the disk did not fail: {e}");
                let power = n.disk.dead();
                self.stats.disk_faults += 1;
                self.restart_later(node, power);
            }
        }
    }

    fn replace(&mut self, node: NodeId) {
        self.stats.replaced += 1;
        let disk = SimDisk::new(self.rng.draw());
        Engine::format(Box::new(disk.clone()), Format::Replacement).expect("new disk");
        let n = self.nodes.get_mut(&node).expect("exists");
        n.disk = disk;
        n.replica = None;
        n.hurt = true;
        self.restart_later(node, false);
    }

    fn chaos(&mut self, c: Chaos) {
        self.note(7);
        match c {
            Chaos::Block(a, n) => _ = self.blocked.insert((a, n)),
            Chaos::Unblock => self.blocked.clear(),
            Chaos::Replace(n) => self.replace(n),
            Chaos::PowerCut(n) => self.power_off(n),
            Chaos::PowerCutAll => self.nodes.keys().copied().collect::<Vec<_>>().into_iter().for_each(|n| self.power_off(n)),
            Chaos::DiskFault(n, ops, f) => {
                self.stats.disk_faults += 1;
                self.nodes[&n].disk.fail_in(ops, f);
            }
            Chaos::FaultAt(n, moment, ops, f) => self.nodes.get_mut(&n).expect("exists").waiting.push((moment, ops, f)),
            Chaos::Rough(percent) => self.rough = percent,
            Chaos::Flip(n) => {
                self.nodes.get_mut(&n).expect("exists").hurt = true;
                let disk = &self.nodes[&n].disk;
                let files: Vec<_> = disk.files().into_iter().filter(|f| f.1 > 0).collect();
                if !files.is_empty() {
                    self.stats.flips += 1;
                    let (name, len) = &files[self.rng.below(files.len() as u64) as usize];
                    disk.flip(name, self.rng.below(*len as u64) as usize, self.rng.below(8) as u8);
                }
            }
            Chaos::FlipEnd(n) => {
                self.nodes.get_mut(&n).expect("exists").hurt = true;
                let disk = &self.nodes[&n].disk;
                if self.rng.chance(25) && let Some((name, _)) = disk.files().into_iter().find(|f| f.0 == "marks" && f.1 == 12288) {
                    self.stats.flips += 1;
                    let at = 4096 * (1 + self.rng.below(2)) + self.rng.below(128);
                    disk.flip(&name, at as usize, self.rng.below(8) as u8);
                } else if let Some((name, len)) = disk.files().into_iter().rfind(|f| f.1 > 0) {
                    self.stats.flips += 1;
                    disk.flip(&name, len - 1 - self.rng.below(len.min(512) as u64) as usize, self.rng.below(8) as u8);
                }
            }
            Chaos::Hang(n, actor) => {
                self.stats.hangs += 1;
                self.hung.entry(n).or_insert((actor, Vec::new()));
            }
            Chaos::Wake(n) => self.wake(n),
            Chaos::Stall(n) => {
                self.stats.stalls += 1;
                self.nodes.get_mut(&n).expect("exists").stalled.get_or_insert_default();
            }
            Chaos::Flow(n) => self.flow(n),
            Chaos::Settle => {
                self.hung.keys().copied().collect::<Vec<_>>().into_iter().for_each(|n| self.wake(n));
                self.nodes.keys().copied().collect::<Vec<_>>().into_iter().for_each(|n| self.flow(n));
                self.settled = true;
                self.net = NetConfig::PERFECT;
                self.blocked.clear();
                for n in self.nodes.keys().copied().collect::<Vec<_>>() {
                    let node = self.nodes.get_mut(&n).expect("exists");
                    let power = node.disk.dead();
                    node.replica = None;
                    node.restarting = false;
                    self.restart_later(n, power);
                }
            }
        }
    }

    fn wake(&mut self, n: NodeId) {
        let waiting = self.hung.remove(&n).map(|h| h.1).unwrap_or_default();
        waiting.into_iter().for_each(|e| self.push(self.now, e));
    }

    fn flow(&mut self, n: NodeId) {
        let waiting = self.nodes.get_mut(&n).expect("exists").stalled.take().unwrap_or_default();
        waiting.into_iter().for_each(|e| self.push(self.now, e));
    }

    fn power_off(&mut self, n: NodeId) {
        self.stats.power_cuts += 1;
        self.nodes.get_mut(&n).expect("exists").replica = None;
        self.restart_later(n, true);
    }
}

impl SimEndpoint {
    fn wait(&self, timeout: Duration, only_time: bool) -> MutexGuard<'_, World> {
        let mut w = self.net.lock();
        self.my_turn(&mut w);
        let wake = w.now + timeout.as_micros() as u64;
        let me = &mut w.actors[self.actor];
        me.wake = Some(wake);
        me.only_time = only_time;
        self.yield_turn(w)
    }

    fn my_turn(&self, w: &mut MutexGuard<'_, World>) {
        assert_eq!(w.turn, Some(self.actor), "start was not called");
    }

    fn yield_turn<'a>(&'a self, mut w: MutexGuard<'a, World>) -> MutexGuard<'a, World> {
        w.turn = w.next_actor();
        if w.turn != Some(self.actor) {
            self.net.world.1.notify_all();
        }
        self.await_turn(w)
    }

    fn await_turn<'a>(&'a self, mut w: MutexGuard<'a, World>) -> MutexGuard<'a, World> {
        while w.turn != Some(self.actor) {
            w = self.net.world.1.wait(w).unwrap_or_else(|e| e.into_inner());
        }
        w.actors[self.actor].wake = None;
        w
    }

    /// The first thing the writer's thread must call.
    pub fn start(&self) {
        drop(self.await_turn(self.net.lock()));
    }

    pub fn sleep(&self, d: Duration) {
        drop(self.wait(d, true));
    }

    /// Growing number that orders the events of all writers.
    pub fn stamp(&self) -> u64 {
        let mut w = self.net.lock();
        w.stamp += 1;
        w.stamp
    }
}

/// On finishing, even through a panic, the thread hands over the turn.
impl Drop for SimEndpoint {
    fn drop(&mut self) {
        let mut w = self.net.lock();
        w.actors[self.actor].done = true;
        if w.turn == Some(self.actor) {
            w.turn = w.next_actor();
        }
        self.net.world.1.notify_all();
    }
}

impl Transport for SimEndpoint {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        let actor = self.actor;
        let mut w = self.net.lock();
        // Where it is decided. Whatever is sent again keeps its number.
        if matches!(req, Request::Seal { .. }) && w.seals.insert((actor, id))
            && let Some(what) = w.seals_without(actor, node, lease)
        {
            w.wronged.get_or_insert(what);
        }
        w.deliver(|| Event::Request { actor, node, id, lease, req: req.clone() });
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        let mut w = self.wait(timeout, false);
        w.actors[self.actor].inbox.pop_front()
    }

    fn now(&self) -> Duration {
        Duration::from_micros(self.net.lock().now)
    }
}
