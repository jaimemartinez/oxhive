//! A disk in use: its blocks are spread over several volumes, each with its writer in a thread,
//! so that many requests advance at once. A request that cannot be done now is tried again until
//! it can: the guest waits, it does not get an error.

use crate::BLOCK;
use crate::api::PutAside;
use crate::proto::{Lease, NodeId, Request, Response, Transport, farewell};
use crate::replica::{MAX_EMPTY, MAX_ITEMS};
use crate::writer::{EPOCH_STEP, Error, Status, Writer};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Volumes per disk, and consecutive blocks that go to the same one.
pub const SHARDS: u64 = 8;
const STRIPE: u64 = 64;
/// Maintenance is looked at this often even with the guest writing without pause.
const TICK: Duration = Duration::from_millis(5);
const CALM: Duration = Duration::from_millis(200);

/// Volume number of a part of a disk.
pub fn volume(disk: u64, shard: u64) -> u64 {
    disk << 16 | shard
}

/// Size in blocks of each part.
pub fn shard_blocks(blocks: u64) -> u64 {
    blocks.div_ceil(STRIPE * SHARDS) * STRIPE
}

fn place(block: u64) -> (usize, u64) {
    let stripe = block / STRIPE;
    ((stripe % SHARDS) as usize, stripe / SHARDS * STRIPE + block % STRIPE)
}

/// The other way round.
fn unplace(part: u64, block: u64) -> u64 {
    (block / STRIPE * SHARDS + part) * STRIPE + block % STRIPE
}

/// When the disk was taken, in Unix seconds.
fn taken(epoch: u64) -> u64 {
    (epoch / EPOCH_STEP) >> 8
}

/// How a request of the guest ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    NoSpace,
    /// The data is lost.
    Lost,
    /// Whoever has the data cannot give it now, and it may later.
    Away,
    /// This node no longer has the disk.
    Gone,
}

pub type Finish = Box<dyn FnOnce(Outcome, Vec<u8>) + Send>;

/// A request of the guest while its parts are being done.
struct Whole {
    left: AtomicUsize,
    result: Mutex<(Outcome, Vec<u8>)>,
    finish: Mutex<Option<Finish>>,
}

impl Whole {
    fn part(&self, outcome: Outcome) {
        if outcome != Outcome::Done {
            lock(&self.result).0 = outcome;
        }
        if self.left.fetch_sub(1, Ordering::AcqRel) == 1
            && let Some(f) = lock(&self.finish).take()
        {
            let (outcome, data) = std::mem::replace(&mut *lock(&self.result), (outcome, Vec::new()));
            f(outcome, data);
        }
    }
}

enum What {
    /// Where each block goes in the answer.
    Read(Vec<(u64, usize)>),
    Write(Vec<(u64, Vec<u8>)>),
    Zero(std::ops::Range<u64>),
    Aside(About, Sender<Result<Told, String>>),
}

/// What is asked of what was put aside in a part, by its places.
#[derive(Clone)]
enum About {
    List,
    Take(Vec<u64>),
    Discard(Vec<u64>),
}

enum Told {
    List(Vec<PutAside>),
    Data(Vec<u8>),
    Gone,
}

struct Op {
    what: What,
    whole: Arc<Whole>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What QEMU has at the other end of a connection.
pub trait Served: Send + Sync {
    fn blocks(&self) -> u64;
    fn read(&self, block: u64, count: usize, finish: Finish);
    fn write(&self, block: u64, data: &[u8], finish: Finish);
    /// Leaves a range as if it had never been written.
    fn zero(&self, block: u64, count: u64, finish: Finish);
}

pub struct Export {
    pub blocks: u64,
    shards: Vec<Mutex<Sender<Op>>>,
    shared: Arc<Shared>,
    /// Who remembered a use that the others had forgotten, if nobody had written since and it was taken back.
    pub recalled: Option<NodeId>,
}

struct Shared {
    status: Vec<Mutex<Option<Status>>>,
    /// Another writer took it, or it was closed.
    gone: AtomicBool,
    /// Requests that are being tried again because the disk is stopped.
    stuck: AtomicUsize,
    /// Still running.
    alive: AtomicUsize,
}

impl Export {
    /// Takes all the parts. If one of them cannot be had, none is kept.
    /// Nodes that take long are waited for up to `patience`: beginning again would lose what they did.
    pub fn open<T: Transport + Send + 'static>(blocks: u64, writers: Vec<Writer<T>>, me: NodeId, slots: Vec<NodeId>, patience: Duration) -> Result<Arc<Self>, Error> {
        let count = writers.len();
        // Nothing is sealed until it is known what all the parts have.
        let (mut ready, mut failed) = all_at_once(writers, patience, Writer::choose);
        let mut recalled = None;
        if let Some(Error::Forgotten(n)) = failed
            && ready.len() == count
            && let Some(last) = ready.iter().filter_map(|w| w.uses().0).max()
            // A part alone cannot go back: the disk would have pieces of two moments.
            && ready.iter().all(|w| w.uses().1 <= last)
        {
            (ready, failed) = all_at_once(ready, patience, move |w| w.back_to(last));
            match &failed {
                None => recalled = Some(n),
                Some(Error::Forgotten(_)) => failed = Some(Error::Forgotten(n)),
                Some(_) => {}
            }
        }
        if failed.is_none() {
            (ready, failed) = all_at_once(ready, patience, Writer::take);
        }
        if let Some(e) = failed {
            ready.iter_mut().for_each(|w| leave(w, me, &slots, false));
            return Err(e);
        }
        let shared = Arc::new(Shared { status: ready.iter().map(|w| Mutex::new(Some(w.status()))).collect(), gone: AtomicBool::new(false), stuck: AtomicUsize::new(0), alive: AtomicUsize::new(ready.len()) });
        let shards = ready.into_iter().enumerate().map(|(i, w)| {
            let (tx, rx) = channel();
            let (shared, slots) = (shared.clone(), slots.clone());
            std::thread::spawn(move || {
                Shard { w, i, shared: shared.clone(), told: None }.run(rx, me, &slots);
                shared.alive.fetch_sub(1, Ordering::AcqRel);
            });
            Mutex::new(tx)
        });
        Ok(Arc::new(Self { blocks, shards: shards.collect(), shared, recalled }))
    }

    fn submit(&self, parts: Vec<Option<What>>, answer: usize, finish: Finish) {
        let count = parts.iter().flatten().count();
        let whole = Arc::new(Whole { left: AtomicUsize::new(count + 1), result: Mutex::new((Outcome::Done, vec![0; answer])), finish: Mutex::new(Some(finish)) });
        for (i, what) in parts.into_iter().enumerate() {
            if let Some(what) = what {
                let op = Op { what, whole: whole.clone() };
                if let Err(e) = lock(&self.shards[i]).send(op) {
                    e.0.whole.part(Outcome::Gone);
                }
            }
        }
        whole.part(Outcome::Done);
    }

    /// Lets go of it. Whatever is still being done ends as `Gone`.
    pub fn close(&self) {
        self.shared.gone.store(true, Ordering::Release);
    }

    pub fn gone(&self) -> bool {
        self.shared.gone.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire) == 0
    }

    /// The guest is waiting for something that cannot be done now.
    pub fn stuck(&self) -> bool {
        self.shared.stuck.load(Ordering::Relaxed) > 0
    }

    fn about(&self, part: u64, what: About) -> Result<Told, String> {
        let (tx, rx) = channel();
        let mut parts: Vec<Option<What>> = (0..SHARDS).map(|_| None).collect();
        *parts.get_mut(part as usize).ok_or("there is no such part")? = Some(What::Aside(what, tx));
        self.submit(parts, 0, Box::new(|_, _| ()));
        rx.recv_timeout(Duration::from_secs(15)).map_err(|_| "the disk does not answer now".to_string())?
    }

    /// What was put aside, in the order of the disk.
    pub fn asides(&self) -> Result<Vec<PutAside>, String> {
        let mut out = Vec::new();
        for part in 0..SHARDS {
            if let Told::List(l) = self.about(part, About::List)? {
                out.extend(l);
            }
        }
        out.sort_by_key(|a| (a.at.is_none(), a.at, a.written, a.part, a.place));
        Ok(out)
    }

    /// Its data, one piece after another. If one is not as it was, none is given.
    pub fn take_aside(&self, pieces: &[(u64, u64)]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        for (part, place) in pieces {
            if let Told::Data(d) = self.about(*part, About::Take(vec![*place]))? {
                out.extend(d);
            }
        }
        Ok(out)
    }

    pub fn discard_aside(&self, pieces: &[(u64, u64)]) -> Result<(), String> {
        for part in 0..SHARDS {
            for some in pieces.iter().filter(|p| p.0 == part).map(|p| p.1).collect::<Vec<_>>().chunks(MAX_ITEMS) {
                self.about(part, About::Discard(some.to_vec()))?;
            }
        }
        Ok(())
    }

    pub fn status(&self) -> Vec<Status> {
        self.shared.status.iter().filter_map(|s| lock(s).clone()).collect()
    }
}

/// Does what `qemu-img bench` does, from here: "w" or "r", how many, at once, bytes of each, and from one to the next. What is read is
/// copied once to a place of its own, as whoever served a guest from this process would have to. It answers the seconds that it took.
pub fn measure(e: Arc<Export>, shape: &str) -> Result<String, String> {
    let (kind, rest) = shape.split_once(',').ok_or("no kind")?;
    let n: Vec<u64> = rest.split(',').map(|n| n.parse::<u64>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let [count, depth, size, step] = n[..] else { return Err("not four numbers".into()) };
    let each = size / BLOCK as u64;
    // As the bench: when it gets to the end, it begins again.
    let end = (1u64 << 30) / BLOCK as u64;
    let places: Vec<Arc<Mutex<Vec<u8>>>> = (0..depth).map(|_| Arc::new(Mutex::new(vec![0x5a; size as usize]))).collect();
    let (tx, rx) = channel::<Result<usize, Outcome>>();
    let (mut at, mut sent, mut got) = (0, 0, 0);
    let start = Instant::now();
    let mut ask = |slot: usize| {
        if sent == count {
            return;
        }
        sent += 1;
        let (tx, place) = (tx.clone(), places[slot].clone());
        let finish: Finish = Box::new(move |outcome, data| {
            if outcome == Outcome::Done && !data.is_empty() {
                lock(&place).copy_from_slice(&data);
            }
            _ = tx.send(if outcome == Outcome::Done { Ok(slot) } else { Err(outcome) });
        });
        if kind == "w" { e.write(at, &lock(&places[slot]), finish) } else { e.read(at, each as usize, finish) }
        at += step / BLOCK as u64;
        if at + each > end {
            at %= end;
            if at + each > end {
                at = 0;
            }
        }
    };
    (0..depth as usize).for_each(&mut ask);
    while got < count {
        let slot = rx.recv_timeout(Duration::from_secs(60)).map_err(|e| e.to_string())?.map_err(|o| format!("{o:?}"))?;
        got += 1;
        ask(slot);
    }
    Ok(format!("took {}", start.elapsed().as_secs_f64()))
}

impl Served for Export {
    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&self, block: u64, count: usize, finish: Finish) {
        let mut parts: Vec<Option<What>> = (0..SHARDS).map(|_| None).collect();
        for i in 0..count {
            let (s, b) = place(block + i as u64);
            match parts[s].get_or_insert_with(|| What::Read(Vec::new())) {
                What::Read(list) => list.push((b, i)),
                _ => unreachable!("they are all reads"),
            }
        }
        self.submit(parts, count * BLOCK, finish);
    }

    fn write(&self, block: u64, data: &[u8], finish: Finish) {
        let mut parts: Vec<Option<What>> = (0..SHARDS).map(|_| None).collect();
        for (i, d) in data.chunks(BLOCK).enumerate() {
            let (s, b) = place(block + i as u64);
            match parts[s].get_or_insert_with(|| What::Write(Vec::new())) {
                What::Write(list) => list.push((b, d.to_vec())),
                _ => unreachable!("they are all writes"),
            }
        }
        self.submit(parts, 0, finish);
    }

    fn zero(&self, block: u64, count: u64, finish: Finish) {
        let mut parts: Vec<Option<What>> = (0..SHARDS).map(|_| None).collect();
        let mut at = block;
        while at < block + count {
            let end = ((at / STRIPE + 1) * STRIPE).min(block + count);
            let (s, b) = place(at);
            let to = b + (end - at);
            // What falls in between, if anything, belongs to the same range.
            match parts[s].get_or_insert(What::Zero(b..to)) {
                What::Zero(r) => r.end = to,
                _ => unreachable!("they are all ranges"),
            }
            at = end;
        }
        self.submit(parts, 0, finish);
    }
}

/// Does something with all the parts, trying again for up to `patience` while there are not enough nodes. Says why, if one
/// could not.
fn all_at_once<T: Transport + Send + 'static>(writers: Vec<Writer<T>>, patience: Duration, f: impl Fn(&mut Writer<T>) -> Result<(), Error> + Copy + Send + 'static) -> (Vec<Writer<T>>, Option<Error>) {
    let threads: Vec<_> = writers
        .into_iter()
        .map(|mut w| {
            std::thread::spawn(move || {
                // Whoever was there may be answering its last requests.
                let start = Instant::now();
                loop {
                    let r = f(&mut w);
                    if !matches!(r, Err(Error::NoQuorum(_) | Error::Unconfirmed)) || start.elapsed() > patience {
                        return (w, r);
                    }
                }
            })
        })
        .collect();
    // That another one has it explains more than anything else. That something was forgotten is only said with all of them heard.
    let weight = |e: &Error| match e {
        Error::Fenced(_) => 3,
        Error::NoQuorum(_) | Error::Unconfirmed => 2,
        Error::Forgotten(_) => 0,
        _ => 1,
    };
    let (mut ready, mut failed) = (Vec::new(), None::<Error>);
    for t in threads {
        let e = match t.join() {
            Ok((w, r)) => {
                ready.push(w);
                r.err()
            }
            Err(_) => Some(Error::Invalid("internal error".into())),
        };
        if let Some(e) = e
            && failed.as_ref().is_none_or(|f| weight(&e) > weight(f))
        {
            failed = Some(e);
        }
    }
    (ready, failed)
}

/// Tells the replicas that nobody has it, so that another node can take it without asking.
fn leave<T: Transport>(w: &mut Writer<T>, me: NodeId, slots: &[NodeId], complete: bool) {
    let Some((vol, blocks, epoch)) = w.farewell() else { return };
    let nonce = farewell(me, crate::random().unwrap_or(0), complete);
    for n in slots {
        w.net().send(*n, 0, Lease { vol, epoch, nonce }, Request::Prepare { blocks, guard: None });
    }
    // They are sent by others, but whoever closes wants to know that they arrived.
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut left: BTreeSet<NodeId> = slots.iter().copied().filter(|n| w.net().reachable(*n)).collect();
    while !left.is_empty() && Instant::now() < deadline {
        if let Some((n, 0, Response::Ok(_) | Response::Fenced { .. } | Response::Failed(_) | Response::NoSpace)) = w.net().recv(Duration::from_millis(50)) {
            left.remove(&n);
        }
    }
}

struct Shard<T> {
    w: Writer<T>,
    i: usize,
    shared: Arc<Shared>,
    told: Option<Instant>,
}

impl<T: Transport> Shard<T> {
    fn run(mut self, rx: Receiver<Op>, me: NodeId, slots: &[NodeId]) {
        let mut held: Option<Op> = None;
        let (mut ticked, mut busy) = (Instant::now(), true);
        let mut recall: Option<Instant> = None;
        while !self.shared.gone.load(Ordering::Acquire) {
            let first = match held.take() {
                Some(op) => Some(op),
                None => match rx.recv_timeout(if busy { Duration::from_millis(1) } else { CALM / 4 }) {
                    Ok(op) => Some(op),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            match first {
                Some(op) => held = self.batch(op, &rx),
                None => ticked -= TICK,
            }
            if ticked.elapsed() >= TICK && !self.shared.gone.load(Ordering::Acquire) {
                ticked = Instant::now();
                match self.w.tick() {
                    Ok(b) => busy = b,
                    Err(e) => {
                        busy = false;
                        self.failed(&e);
                    }
                }
                // How many there are is told, and the discarded ones have to be told apart.
                if self.w.unread() && recall.is_none_or(|t| t.elapsed() > CALM * 10) {
                    recall = Some(Instant::now());
                    _ = self.w.asides();
                }
                self.tell(false);
            }
        }
        self.shared.gone.store(true, Ordering::Release);
        held.into_iter().chain(rx.try_iter()).for_each(|op| op.whole.part(Outcome::Gone));
        let complete = self.w.whole();
        leave(&mut self.w, me, slots, complete);
        // What arrived meanwhile.
        rx.try_iter().for_each(|op| op.whole.part(Outcome::Gone));
    }

    fn tell(&mut self, now: bool) {
        if now || self.told.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.told = Some(Instant::now());
            *lock(&self.shared.status[self.i]) = Some(self.w.status());
        }
    }

    fn failed(&mut self, e: &Error) {
        if let Error::Fenced(_) = e {
            self.shared.gone.store(true, Ordering::Release);
        }
        self.tell(true);
    }

    /// Does together the requests of the same kind that are waiting. Returns the first one that
    /// does not go with them.
    fn batch(&mut self, first: Op, rx: &Receiver<Op>) -> Option<Op> {
        if let What::Aside(what, to) = &first.what {
            let told = self.aside(what);
            if let Err(e) = &told {
                self.failed(e);
            }
            self.tell(true);
            _ = to.send(told.map_err(|e| e.to_string()));
            first.whole.part(Outcome::Done);
            return None;
        }
        let (mut ops, mut count, mut held) = (vec![first], 0, None);
        let size = |w: &What| match w {
            What::Read(l) => l.len(),
            What::Write(l) => l.len(),
            What::Zero(_) | What::Aside(..) => usize::MAX / 2,
        };
        count += size(&ops[0].what);
        let mut blocks: BTreeSet<u64> = if let What::Write(l) = &ops[0].what { l.iter().map(|b| b.0).collect() } else { BTreeSet::new() };
        while count < MAX_ITEMS {
            let op = match rx.try_recv() {
                Ok(op) => op,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            };
            let goes = count + size(&op.what) <= MAX_ITEMS
                && match (&ops[0].what, &op.what) {
                    (What::Read(_), What::Read(_)) => true,
                    // Each block once.
                    (What::Write(_), What::Write(l)) => l.iter().all(|b| !blocks.contains(&b.0)),
                    _ => false,
                };
            if !goes {
                held = Some(op);
                break;
            }
            count += size(&op.what);
            if let What::Write(l) = &op.what {
                blocks.extend(l.iter().map(|b| b.0));
            }
            ops.push(op);
        }
        let outcome = match &ops[0].what {
            What::Read(_) => {
                self.read(&ops);
                return held;
            }
            What::Write(_) => {
                let all: Vec<(u64, Vec<u8>)> = ops.iter_mut().flat_map(|o| if let What::Write(l) = &mut o.what { std::mem::take(l) } else { Vec::new() }).collect();
                all.chunks(MAX_ITEMS).map(|c| self.insist(|w| w.write_many(c.to_vec()))).find_map(Result::err)
            }
            What::Aside(..) => None,
            What::Zero(r) => {
                let all = self.w.written(r.clone());
                all.chunks(MAX_EMPTY).map(|c| self.insist(|w| w.write_many(c.iter().map(|b| (*b, Vec::new())).collect()))).find_map(Result::err)
            }
        };
        ops.iter().for_each(|o| o.whole.part(outcome.unwrap_or(Outcome::Done)));
        held
    }

    /// Nobody waits for it but a person, who can ask again.
    fn aside(&mut self, what: &About) -> Result<Told, Error> {
        let part = self.w.vol() & 0xffff;
        Ok(match what {
            About::List => {
                let all = self.w.asides()?;
                Told::List(all.into_iter().map(|(place, a)| PutAside { part, place, at: a.map(|a| unplace(part, a.block) * BLOCK as u64), node: a.map(|a| a.node), written: a.map_or(0, |a| taken(a.key.epoch)), kept: self.w.kept_at(place).map_or(0, |k| taken(k.epoch)) }).collect())
            }
            About::Take(places) => {
                let mut out = Vec::new();
                for p in places {
                    let mut d = self.w.put_aside(*p)?.1;
                    d.resize(BLOCK, 0);
                    out.extend(d);
                }
                Told::Data(out)
            }
            About::Discard(places) => {
                // Those that somebody discarded meanwhile are as they have to be.
                let there: BTreeSet<u64> = self.w.asides()?.into_iter().map(|a| a.0).collect();
                self.w.discard(&places.iter().copied().filter(|p| there.contains(p)).collect::<Vec<_>>())?;
                Told::Gone
            }
        })
    }

    fn read(&mut self, ops: &[Op]) {
        // Request, place in its answer and block.
        let all: Vec<(usize, usize, u64)> = ops.iter().enumerate().flat_map(|(i, o)| if let What::Read(l) = &o.what { l.iter().map(|(b, at)| (i, *at, *b)).collect() } else { Vec::new() }).collect();
        let mut outcomes = vec![Outcome::Done; ops.len()];
        for part in all.chunks(MAX_ITEMS) {
            let blocks: Vec<u64> = part.iter().map(|p| p.2).collect();
            let found = match self.insist(|w| w.read_many(&blocks)) {
                Err(Outcome::Lost) => blocks.iter().map(|b| self.insist(|w| w.read_many(&[*b])).map(|mut d| d.remove(0))).collect(),
                Err(e) => vec![Err(e); blocks.len()],
                Ok(d) => d.into_iter().map(Ok).collect::<Vec<_>>(),
            };
            for ((i, at, _), d) in part.iter().zip(found) {
                match d {
                    Ok(d) if d.is_empty() => {}
                    Ok(d) => lock(&ops[*i].whole.result).1[at * BLOCK..(at + 1) * BLOCK].copy_from_slice(&d),
                    Err(e) => outcomes[*i] = e,
                }
            }
        }
        ops.iter().zip(outcomes).for_each(|(o, r)| o.whole.part(r));
    }

    /// Tries until it is done, the disk is not ours or there is nothing to wait for.
    fn insist<R>(&mut self, f: impl Fn(&mut Writer<T>) -> Result<R, Error>) -> Result<R, Outcome> {
        let mut stuck = false;
        let r = loop {
            if self.shared.gone.load(Ordering::Acquire) {
                break Err(Outcome::Gone);
            }
            let e = match f(&mut self.w) {
                Ok(r) => break Ok(r),
                Err(e) => e,
            };
            self.failed(&e);
            match e {
                Error::Fenced(_) => break Err(Outcome::Gone),
                Error::NoSpace => break Err(Outcome::NoSpace),
                Error::Unreadable(_) | Error::Invalid(_) => break Err(Outcome::Lost),
                Error::NoQuorum(_) | Error::Unconfirmed | Error::Forgotten(_) => {}
            }
            if !std::mem::replace(&mut stuck, true) {
                eprintln!("Disk {:012x}, part {}: whoever uses it waits: {e}", self.w.vol() >> 16, self.w.vol() & 0xffff);
                self.shared.stuck.fetch_add(1, Ordering::Relaxed);
            }
            // Without this nobody would come back in.
            if let Err(e) = self.w.tick() {
                self.failed(&e);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if stuck {
            self.shared.stuck.fetch_sub(1, Ordering::Relaxed);
        }
        r
    }
}
