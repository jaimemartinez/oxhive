//! The thread that owns the data that this node keeps for a location. Whatever is waiting is
//! stored together, and with nothing to do it checks what is stored. Reads, and the question of whether a disk still
//! belongs to who reads it, do not wait for it unless there is something wrong: see `Way`.

use crate::disk::FileDisk;
use crate::engine::{Block, Config, Engine, Format};
use crate::proto::{Lease, Request, Response};
use crate::replica::{Front, Plan, Replica, all_found};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Requests stored together, at most.
const TOGETHER: usize = 64;
/// Bytes read at a time while scrubbing.
const SLICE: u64 = 256 << 10;
/// Threads that read from the drive, and reads that wait for one.
const READERS: usize = 16;
const READS: usize = 256;
/// With the thread of the data this long in the same thing, nobody says for it that all is well: its drive may not answer.
const STUCK: Duration = Duration::from_secs(1);

/// Before anything is known.
pub const READING: &str = "is still reading its data";

type Tell<'a> = &'a dyn Fn(&dyn Fn(&mut Facts));
pub type Done = Box<dyn FnOnce(Response) + Send>;

pub enum Job {
    Ask(Lease, Request, Done),
    /// Forgets a volume for ever.
    Drop(Vec<u64>),
}

/// What is known of the data without asking the thread.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// Why it does not work.
    pub problem: Option<String>,
    pub free: u64,
    pub total: u64,
    /// When the last complete scrub ended, in Unix seconds.
    pub scrubbed: Option<u64>,
    /// Damaged pieces found since the start.
    pub damaged: u64,
}

/// The way of what does not wait for the thread that owns the data.
struct Way {
    /// Once the data is open.
    front: OnceLock<Front>,
    /// Writes of each volume that the thread has not done yet. A read that comes after one of them follows it there, so
    /// that nobody is told that what was sent before is missing.
    writes: Mutex<HashMap<u64, usize>>,
    start: Instant,
    /// When the thread began what it is doing, in milliseconds since `start` and at least 1. 0 if it waits.
    busy: AtomicU64,
}

impl Way {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 + 1
    }

    fn beat(&self, lease: Lease) -> Option<Response> {
        let since = self.busy.load(Ordering::Acquire);
        let stuck = since > 0 && self.now() > since + STUCK.as_millis() as u64;
        self.front.get().filter(|_| !stuck)?.beat(lease)
    }

    fn plan(&self, lease: Lease, blocks: &[u64]) -> Option<Plan> {
        let after = self.writes.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&lease.vol);
        self.front.get().filter(|_| !after)?.plan(lease, blocks)
    }

    fn read(&self, plan: &Plan, wait: bool) -> Option<Vec<Option<Block>>> {
        plan.read(self.front.get()?.files(), wait)
    }

    fn queued(&self, vol: u64) {
        *self.writes.lock().unwrap_or_else(PoisonError::into_inner).entry(vol).or_default() += 1;
    }

    fn written(&self, vol: u64) {
        let mut writes = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = writes.get_mut(&vol) {
            *n -= 1;
            if *n == 0 {
                writes.remove(&vol);
            }
        }
    }
}

/// What a reader has to do.
struct Reading {
    plan: Plan,
    lease: Lease,
    req: Request,
    done: Done,
}

pub struct Keeper {
    tx: Mutex<Sender<Job>>,
    facts: Arc<Mutex<Facts>>,
    way: Arc<Way>,
    readers: SyncSender<Reading>,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Keeper {
    /// `scrub`: bytes per second, or 0 for none.
    pub fn start(dir: PathBuf, capacity: u64, scrub: Arc<AtomicU64>) -> Arc<Self> {
        let (tx, rx) = channel();
        let facts = Arc::new(Mutex::new(Facts { problem: Some(READING.into()), ..Facts::default() }));
        let known = facts.clone();
        let way = Arc::new(Way { front: OnceLock::new(), writes: Mutex::default(), start: Instant::now(), busy: AtomicU64::new(0) });
        let (readers, reads) = sync_channel::<Reading>(READS);
        let reads = Arc::new(Mutex::new(reads));
        for _ in 0..READERS {
            let (reads, way, tx) = (reads.clone(), way.clone(), tx.clone());
            std::thread::spawn(move || {
                loop {
                    let next = reads.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(r) = next else { return };
                    match way.read(&r.plan, true).and_then(all_found) {
                        Some(resp) => (r.done)(resp),
                        None => _ = tx.send(Job::Ask(r.lease, r.req, r.done)),
                    }
                }
            });
        }
        let shared = way.clone();
        std::thread::spawn(move || {
            let cfg = Config { capacity, ..Config::default() };
            // Creating the folder here would hide that its disk is not mounted.
            let engine = if dir.is_dir() { FileDisk::open(&dir).map_err(Into::into).and_then(|d| Engine::open(Box::new(d), cfg)).map_err(|e| e.to_string()) } else { Err(format!("the folder {} is not there: is its disk mounted?", dir.display())) };
            let set = |f: &dyn Fn(&mut Facts)| f(&mut known.lock().unwrap_or_else(PoisonError::into_inner));
            match engine {
                Err(e) => {
                    set(&|f| f.problem = Some(e.clone()));
                    for job in rx {
                        if let Job::Ask(_, _, done) = job {
                            done(Response::Failed(e.clone()));
                        }
                    }
                }
                Ok(e) => {
                    for c in &e.report().corruption {
                        eprintln!("DAMAGE DETECTED in {}: {c}", dir.display());
                    }
                    let r = Replica::new(e);
                    _ = shared.front.set(Front::new(&r));
                    work(r, rx, &scrub, &set, &shared)
                }
            }
        });
        Arc::new(Self { tx: Mutex::new(tx), facts, way, readers })
    }

    pub fn format(dir: &std::path::Path, mode: Format) -> Result<(), String> {
        crate::disk::make_folder(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let disk = FileDisk::open(dir).map_err(|e| format!("cannot use {}: {e}", dir.display()))?;
        Engine::format(Box::new(disk), mode).map_err(|e| e.to_string())
    }

    pub fn send(&self, job: Job) {
        match job {
            Job::Ask(lease, req, done) => self.ask(lease, req, done, false),
            job => self.queue(job),
        }
    }

    /// Without `here`, whoever calls is not held but for a moment. With it, what the system has in memory is read and
    /// checked before returning, by who is going to use it.
    pub fn ask(&self, lease: Lease, req: Request, done: Done, here: bool) {
        match &req {
            Request::Beat => {
                if let Some(resp) = self.way.beat(lease) {
                    return done(resp);
                }
            }
            Request::Read { blocks } => {
                if let Some(plan) = self.way.plan(lease, blocks) {
                    let read = if here { self.way.read(&plan, false) } else { None };
                    let Some(read) = read else {
                        // With no room it waits for the other thread, as what is wrong does.
                        if let Err(TrySendError::Full(r) | TrySendError::Disconnected(r)) = self.readers.try_send(Reading { plan, lease, req, done }) {
                            self.queue(Job::Ask(r.lease, r.req, r.done));
                        }
                        return;
                    };
                    if let Some(resp) = all_found(read) {
                        return done(resp);
                    }
                }
            }
            Request::Write { .. } => self.way.queued(lease.vol),
            _ => {}
        }
        self.queue(Job::Ask(lease, req, done));
    }

    fn queue(&self, job: Job) {
        let _ = self.tx.lock().unwrap_or_else(PoisonError::into_inner).send(job);
    }

    pub fn facts(&self) -> Facts {
        self.facts.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn work(mut r: Replica, rx: Receiver<Job>, scrub: &AtomicU64, set: Tell, way: &Way) {
    let (mut told, mut next, mut looks) = (None::<Instant>, Instant::now(), r.engine.looks());
    loop {
        if told.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            told = Some(Instant::now());
            let (free, total) = r.engine.space();
            let problem = r.engine.failure().map(|e| format!("has a disk error: {e}"));
            set(&|f| (f.problem, f.total, f.free) = (problem.clone(), total, free));
        }
        way.busy.store(0, Ordering::Release);
        let first = match rx.recv_timeout(Duration::from_millis(if r.engine.untidy() { 1 } else { 100 })) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => None,
        };
        way.busy.store(way.now(), Ordering::Release);
        let idle = first.is_none();
        let (mut reqs, mut done) = (Vec::new(), Vec::new());
        for job in first.into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok())).take(TOGETHER) {
            match job {
                Job::Ask(lease, req, d) => {
                    reqs.push((lease, req));
                    done.push(d);
                }
                Job::Drop(vols) => {
                    for v in vols {
                        if let Err(e) = r.engine.drop_volume(v) {
                            eprintln!("Cannot delete a volume: {e}");
                        }
                    }
                }
            }
        }
        let answers = r.handle_many(&reqs);
        reqs.iter().filter(|(_, req)| matches!(req, Request::Write { .. })).for_each(|(lease, _)| way.written(lease.vol));
        done.into_iter().zip(answers).for_each(|(d, resp)| d(resp));
        let rate = scrub.load(Ordering::Relaxed);
        if rate > 0 && Instant::now() >= next && r.engine.failure().is_none() {
            // A little even with work to do, or a busy node would never be checked.
            let slice = if idle { SLICE } else { SLICE / 4 };
            if let Ok(s) = r.engine.scrub(slice) {
                next = Instant::now() + Duration::from_secs_f64((s.read as f64 / rate as f64).clamp(0.01, 5.0));
            }
        }
        // Whoever has the disk asks for some of it too, and may be the one that gets to the end or finds something.
        if r.engine.looks() != looks {
            let (whole, found) = r.engine.looks();
            set(&|f| {
                f.damaged = found;
                if whole != looks.0 {
                    f.scrubbed = Some(now());
                }
            });
            looks = (whole, found);
        }
        if idle {
            let _ = r.engine.maintain(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Item;
    use crate::{BLOCK, Key};

    fn keeper(name: &str) -> (Arc<Keeper>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("oxhive-{name}-{:x}", crate::random().unwrap()));
        Keeper::format(&dir, Format::New).unwrap();
        (Keeper::start(dir.clone(), 1 << 30, Arc::new(AtomicU64::new(0))), dir)
    }

    fn ask(k: &Keeper, epoch: u64, req: Request, here: bool) -> Receiver<Response> {
        let (tx, rx) = channel();
        k.ask(Lease { vol: 1, epoch, nonce: 1 }, req, Box::new(move |r| _ = tx.send(r)), here);
        rx
    }

    fn told(rx: &Receiver<Response>) -> Response {
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    fn write(epoch: u64, version: u64) -> Request {
        let items = (0..8).map(|b| Item { block: b, key: Key { epoch, version }, data: Some(vec![version as u8 | 1; BLOCK]) }).collect();
        Request::Write { items, joining: true }
    }

    /// Whoever writes and then reads, without waiting for the first answer, is not told that what it sent is missing.
    #[test]
    fn a_read_does_not_overtake_a_write() {
        let (k, dir) = keeper("order");
        assert!(matches!(told(&ask(&k, 1, Request::Prepare { blocks: 10, guard: None }, false)), Response::Ok(_)));
        for version in 1..=300 {
            let wrote = ask(&k, 1, write(1, version), true);
            let read = ask(&k, 1, Request::Read { blocks: (0..8).collect() }, version % 2 == 0);
            let Response::Blocks(found) = told(&read) else { panic!("not read") };
            assert!(found.iter().all(|f| f.as_ref().is_some_and(|f| f.key.version == version)), "after version {version} came {:?}", found.iter().map(|f| f.as_ref().map(|f| f.key)).collect::<Vec<_>>());
            assert_eq!(told(&wrote), Response::Written);
        }
        assert!(k.way.writes.lock().unwrap().is_empty());
        drop(k);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// From the moment in which another writer is told that it has the disk, the one before is not told that it has it.
    #[test]
    fn a_promise_is_seen_at_once() {
        let (k, dir) = keeper("promise");
        // The last epoch that was promised, once its writer was told.
        let promised = AtomicU64::new(0);
        std::thread::scope(|s| {
            for here in [true, false, true] {
                let (k, promised) = (&k, &promised);
                s.spawn(move || {
                    let mut good = 0;
                    loop {
                        let epoch = promised.load(Ordering::SeqCst);
                        if epoch == u64::MAX {
                            break;
                        }
                        // Of the one before it, which is no longer the owner.
                        if epoch > 1 {
                            for req in [Request::Beat, Request::Read { blocks: vec![0] }] {
                                let r = told(&ask(k, epoch - 1, req, here));
                                assert!(matches!(r, Response::Fenced { .. }), "epoch {} was told {r:?} after {epoch} had the disk", epoch - 1);
                            }
                        }
                        good += (told(&ask(k, epoch, Request::Beat, here)) == Response::Ok(crate::proto::Standing { suspicion: 0, healthy: true, sealed: epoch })) as u64;
                    }
                    assert!(good > 0);
                });
            }
            for epoch in 1..=300 {
                assert!(matches!(told(&ask(&k, epoch, Request::Prepare { blocks: 10, guard: None }, false)), Response::Ok(_)));
                promised.store(epoch, Ordering::SeqCst);
                assert!(matches!(told(&ask(&k, epoch, Request::Seal { suspicion: 0 }, false)), Response::Ok(_)));
            }
            std::thread::sleep(Duration::from_millis(50));
            promised.store(u64::MAX, Ordering::SeqCst);
        });
        drop(k);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What is not right goes through the thread that corrects it, and one that does not go on says nothing.
    #[test]
    fn what_is_wrong_is_not_answered_apart() {
        let (k, dir) = keeper("wrong");
        assert!(matches!(told(&ask(&k, 1, Request::Prepare { blocks: 10, guard: None }, false)), Response::Ok(_)));
        assert!(matches!(told(&ask(&k, 1, Request::Seal { suspicion: 0 }, false)), Response::Ok(_)));
        assert_eq!(told(&ask(&k, 1, write(1, 3), true)), Response::Written);
        let lease = Lease { vol: 1, epoch: 1, nonce: 1 };
        assert!(k.way.beat(lease).is_some() && k.way.plan(lease, &[0, 7]).is_some());
        assert!(k.way.plan(lease, &[0, 9]).is_none(), "block 9 is not here");
        assert!(k.way.beat(Lease { nonce: 2, ..lease }).is_none());
        // One bit of the data of block 0, wherever it is.
        let file = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "log")).max().unwrap();
        let mut log = std::fs::read(&file).unwrap();
        let at = log.windows(64).position(|w| w == [3; 64]).unwrap();
        log[at] ^= 1;
        std::fs::write(&file, log).unwrap();
        for here in [true, false] {
            let Response::Blocks(found) = told(&ask(&k, 1, Request::Read { blocks: vec![0, 1] }, here)) else { panic!("not read") };
            assert!(found[0].as_ref().is_some_and(|f| f.data.is_none()), "damaged, and given");
            assert!(found[1].as_ref().is_some_and(|f| f.data.as_deref() == Some(&[3; BLOCK][..])));
        }
        std::thread::sleep(STUCK + Duration::from_millis(50));
        k.way.busy.store(1, Ordering::Release);
        assert!(k.way.beat(lease).is_none(), "its thread does not go on, and it said that all is well");
        drop(k);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The writer of a disk asks for a part of the look with each beat, and the last piece may be one of those.
    #[test]
    fn a_whole_look_counts_whoever_ends_it() {
        let dir = std::env::temp_dir().join(format!("oxhive-keeper-{:x}", crate::random().unwrap()));
        Keeper::format(&dir, Format::New).unwrap();
        let k = Keeper::start(dir.clone(), 1 << 30, Arc::new(AtomicU64::new(0)));
        let ask = |req| {
            let (tx, rx) = channel();
            k.send(Job::Ask(Lease { vol: 1, epoch: 1, nonce: 1 }, req, Box::new(move |r| _ = tx.send(r))));
            rx.recv_timeout(Duration::from_secs(20)).unwrap()
        };
        assert!(matches!(ask(Request::Prepare { blocks: 10, guard: None }), Response::Ok(_)));
        assert!(matches!(ask(Request::Seal { suspicion: 0 }), Response::Ok(_)));
        let items = (0..4).map(|b| Item { block: b, key: Key { epoch: 1, version: 1 }, data: Some(vec![7; BLOCK]) }).collect();
        assert_eq!(ask(Request::Write { items, joining: false }), Response::Written);
        let mut asked = 0;
        // It is told after the answer.
        while k.facts().scrubbed.is_none() {
            asked += 1;
            assert!(asked < 100, "all of it was looked at, and nobody knows");
            assert!(matches!(ask(Request::Scrub { bytes: 4096 }), Response::Scrubbed { .. }));
        }
        assert_eq!(k.facts().damaged, 0);
        drop(k);
        let _ = std::fs::remove_dir_all(dir);
    }
}
