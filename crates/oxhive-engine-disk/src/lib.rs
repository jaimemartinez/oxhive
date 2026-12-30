// Own
//! The outside of a device that is a disk: what the device asks is done with a [`Node`], in threads of its own. No processor and no device waits for a drive, however late it answers, or if it never does.
//!
//! - What a device forgets does not touch the memory of the guest from then on, and nothing that is asked later begins until it has ended: so an old write never comes after a new one.
//! - What goes wrong is told to the device, or kept until somebody says to try again, with the machine stopped by whoever is told ([`Trouble`]).
//!
//! A disk that is a file without anything between, opened without cache ([`Node::plain`]), goes by a shorter way: whoever asks gives the request to the kernel, and one thread hears of the end of
//! all of them. What the kernel would not do without waiting goes to the threads, as everything else.
#![deny(unsafe_code)]
use oxhive_blocks::error::code::{EIO, ENOMEDIUM, ENOMEM, ENOSPC};
use aio::{Aio, Room};
use oxhive_blocks::node::{Node, Plain, Zeros};
use store::{REST, Store};
use oxhive_engine_base::{Answer, Back, Machine, Memory, Outside, Pieces, Request, Slot, Tell, Token};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

mod aio;
mod store;
#[cfg(test)]
mod tests;

/// The most that one thread has in its memory at once. What is longer is done in parts.
const PART: usize = store::WHOLE;
/// The longest request that goes straight to the kernel, and how many may be there. Their memory is ours, so that nothing of an old one is ever written in the guest.
const SHORT: u64 = store::WHOLE as u64;
const MOST: u32 = 256;
/// Where our memory begins, so that a drive without cache can use it as it is.
const ALIGN: usize = 4096;
/// The longest request whose bytes go with it, and not in the memory of the guest: what a drive gives by program, or raw from a CD, is far less.
const CARRIED: usize = 256 << 10;

/// What to do with an error of the drive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum On {
    /// The guest is told.
    #[default]
    Say,
    /// The request is kept, and done again when somebody says so.
    Stop,
    /// The second if there is no room left, and the first if it is anything else.
    StopIfFull,
    /// The guest is told that it went well.
    Pass,
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// How many requests are done at once.
    pub threads: usize,
    /// The short way may be used.
    pub straight: bool,
    /// The kernel reads and writes in the memory of the guest, with no copy, where the drive can use it as it is. One that is under way goes on doing so when it is forgotten: whoever resets the
    /// machine, or gives that memory another use, waits until [`Disk::lends`] is 0.
    ///
    /// It is only for an image that is its file and nothing else (`Node::plain`). The guest may change the bytes meanwhile, so whatever looks at them twice (a cipher, a sum, compression, a search
    /// for zeros, a copy that goes to another place too) has a copy, as before.
    pub lent: bool,
    /// A second thread begins long requests too while there is a line of them, if this drive does them before the call returns, as one in memory does: then one processor is what holds them back.
    pub second: bool,
    pub read_error: On,
    pub write_error: On,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { threads: 64, straight: true, lent: true, second: true, read_error: On::Say, write_error: On::StopIfFull }
    }
}

/// An error of the drive, for a person and for whoever stops the machine.
#[derive(Clone, Debug)]
pub struct Trouble {
    pub writing: bool,
    /// The request waits: the machine has to stop, and somebody has to call [`Disk::again`].
    pub kept: bool,
    pub full: bool,
    pub text: String,
}
/// How the device says that its tray is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tray {
    pub open: bool,
    /// The guest does not let a person open it.
    pub locked: bool,
}
/// A file that says when there is something, and what to do then. See [`Disk::hear`].
pub type Ends = (std::fs::File, Box<dyn Fn() -> bool + Send + Sync>);
/// It is called by a thread of the disk that holds no lock.
pub type Told = Box<dyn Fn(&Trouble) + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether what a thread does is still wanted. It is held while the memory of the guest is touched, and only then.
type Wanted = Arc<Mutex<bool>>;

struct Running {
    token: Token,
    wanted: Wanted,
    /// It was forgotten.
    old: bool,
}

#[derive(Default)]
struct Work {
    queue: VecDeque<(Token, Request)>,
    running: Vec<Running>,
    /// Of those, how many were forgotten. Until they end nothing else begins.
    old: usize,
    /// These wait for somebody to say what to do.
    kept: Vec<(Token, Request)>,
    threads: usize,
    idle: usize,
    /// The last thread waits without looking at the clock.
    asleep: bool,
    /// Nothing begins until `go`.
    held: bool,
    end: bool,
    node: Option<Arc<dyn Node>>,
    /// The short way, if this image has it.
    plain: Option<Plain>,
    change: u64,
    /// The one that waits for the drive to be another.
    medium: Option<Token>,
    tray: Tray,
}

impl Work {
    fn ready(&self) -> bool {
        !self.held && self.old == 0 && !self.queue.is_empty()
    }
    fn medium(&self) -> Answer {
        Answer::Medium { change: self.change, bytes: self.node.as_ref().map(|n| n.len()), read_only: self.node.as_ref().is_some_and(|n| !n.writable()) }
    }
}

/// What goes with a request to the kernel.
struct Flight {
    token: Token,
    what: Request,
    wanted: Wanted,
    plain: Plain,
}
impl aio::Holds for Flight {
    fn file(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.plain.fd()
    }
}

/// How many requests went each way, to know what a measure measures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ways {
    /// The kernel did them by the short way.
    pub short: u64,
    /// Of those, with no copy.
    pub lent: u64,
    /// The kernel would not begin them without waiting.
    pub refused: u64,
    /// It began them and did not do them.
    pub back: u64,
    /// The threads did them, also those of the two above.
    pub threads: u64,
}
#[derive(Default)]
struct Counts {
    short: AtomicU64,
    lent: AtomicU64,
    refused: AtomicU64,
    back: AtomicU64,
    threads: AtomicU64,
}

/// The thread that helps while there is a line.
#[derive(Default)]
struct Second {
    there: bool,
    called: bool,
    end: bool,
}
/// Long requests begin by so many bytes at once, so that somebody else can take the next ones.
const HEAVY: usize = 1 << 20;
/// A drive that takes longer than this for each MiB does it before the call returns. One that has a processor of its own only has to be told where the memory is.
const SLOW: u64 = 40_000;

struct Shared {
    counts: Counts,
    setup: Setup,
    aio: Option<Aio<Flight>>,
    second: Mutex<Second>,
    line: Condvar,
    /// What the last long ones took to begin, in ns for each MiB.
    pace: AtomicU64,
    /// How many requests the kernel has with memory of the guest.
    out: AtomicUsize,
    /// The thread that hears of the ends is not ours.
    others: AtomicBool,
    /// That thread is over, so nothing goes the short way any more. It changes with `work` in the hand.
    over: AtomicBool,
    store: Store,
    told: Told,
    work: Mutex<Work>,
    more: Condvar,
    /// Something ended.
    less: Condvar,
    memory: Mutex<Memory>,
    back: Mutex<Option<Back>>,
}

/// A drive with its image. When this goes nothing new begins.
pub struct Disk(Arc<Shared>);

impl Disk {
    pub fn new(node: Option<Arc<dyn Node>>, setup: Setup, told: Told) -> std::io::Result<Disk> {
        let plain = straight(&node);
        // Without it everything goes by the threads.
        let aio = if setup.straight { Aio::new(MOST).ok() } else { None };
        let shared = Arc::new(Shared {
            counts: Counts::default(),
            aio,
            second: Mutex::default(),
            line: Condvar::new(),
            pace: AtomicU64::new(0),
            out: AtomicUsize::new(0),
            others: AtomicBool::new(false),
            over: AtomicBool::new(false),
            store: Store::default(),
            setup: Setup { threads: setup.threads.max(1), ..setup },
            told,
            work: Mutex::new(Work { node, plain, change: 1, threads: 1, ..Work::default() }),
            more: Condvar::new(),
            less: Condvar::new(),
            memory: Mutex::default(),
            back: Mutex::new(None),
        });
        // There is always one, so that nothing depends on whether there can be another later.
        Shared::thread(&shared)?;
        if shared.aio.is_some() {
            let s = shared.clone();
            std::thread::Builder::new().name("disk ends".into()).spawn(move || s.hear())?;
        }
        Ok(Disk(shared))
    }

    /// Joins it to a device. Only one.
    pub fn join(&self, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| Box::new(self.end(machine, back)));
    }
    /// Joins several to a device that has them all, each one by the number with which it asks for it ([`Request::Of`]).
    pub fn join_all<'a>(all: impl IntoIterator<Item = (u8, &'a Disk)>, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| Box::new(Several(all.into_iter().map(|(n, d)| (n, d.end(machine, back.clone()))).collect())));
    }
    fn end(&self, machine: &Arc<Machine>, back: Back) -> End {
        // The machine may live longer than the drive.
        let s = Arc::downgrade(&self.0);
        machine.watch_open_memory(Arc::new(move |m| {
            if let Some(s) = s.upgrade() {
                *lock(&s.memory) = m.clone();
            }
        }));
        *lock(&self.0.back) = Some(back);
        End(self.0.clone())
    }

    /// Nothing new begins, and it waits until what is under way has ended, for so long at the most. False if something still is: then whoever takes the machine to
    /// another place has to know that this drive may still change.
    pub fn hold(&self, most: Duration) -> bool {
        let until = Instant::now() + most;
        let mut w = lock(&self.0.work);
        w.held = true;
        while !w.running.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            w = self.0.less.wait_timeout(w, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }
    /// Before another process has the image: nothing new begins, all that is under way has ended, and what the image keeps in the memory of this one, such as its tables, is in its file. If the
    /// time passes first it is an error, and nobody else may have the image: `go` lets it go on here.
    pub fn let_go(&self, most: Duration) -> Result<(), String> {
        let until = Instant::now() + most;
        if !self.hold(most) {
            return Err(format!("{} of its requests did not end", self.under_way()));
        }
        let Some(node) = lock(&self.0.work).node.clone().filter(|n| n.writable()) else { return Ok(()) };
        // A drive that does not answer does not keep whoever asks.
        let (tell, hear) = std::sync::mpsc::channel();
        let all = std::thread::Builder::new().name("disk let go".into()).spawn(move || tell.send(node.flush()));
        all.map_err(|e| e.to_string())?;
        match hear.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(done) => done.map_err(|e| e.to_string()),
            Err(_) => Err("what it had was not written in time".into()),
        }
    }
    pub fn go(&self) {
        lock(&self.0.work).held = false;
        self.0.start_all();
    }

    /// What was kept by an error is done again.
    pub fn again(&self) {
        let mut w = lock(&self.0.work);
        let kept = std::mem::take(&mut w.kept);
        // Before the rest.
        for one in kept.into_iter().rev() {
            w.queue.push_front(one);
        }
        drop(w);
        self.0.start_all();
    }

    /// Another image, or none: the device is told. What is under way ends with the one from before.
    pub fn replace(&self, node: Option<Arc<dyn Node>>) {
        let mut w = lock(&self.0.work);
        w.plain = straight(&node);
        let before = std::mem::replace(&mut w.node, node);
        self.0.changed(w);
        drop(before);
    }
    /// The size of its image is another one.
    pub fn resized(&self) {
        let mut w = lock(&self.0.work);
        w.plain = straight(&w.node);
        self.0.changed(w);
    }
    /// For a thread that already does something else for this disk, such as hearing the guest: it hears of the end of the requests too, and ours does not. So one thread does all of a request and
    /// nobody has to wake up another. The file says when, and it has to be read; then it calls the other thing, holding no lock, that says whether any had ended. It can be called at any time. `None` if there is no short way, or something is under way.
    /// It is for this disk. When a drive gets another one with the machine going, that one hears with its own thread until somebody asks it this again: it is as right, and somewhat slower.
    pub fn hear(&self) -> Option<Ends> {
        let aio = self.0.aio.as_ref()?;
        let w = lock(&self.0.work);
        if aio.len() > 0 {
            return None;
        }
        let told = aio.tells().ok()?;
        self.0.others.store(true, Relaxed);
        drop(w);
        let _ = aio.stop();
        let s = Left(Arc::downgrade(&self.0));
        let hear = move || {
            let (mut any, mut all) = (false, Vec::new());
            let Some(s) = s.0.upgrade() else { return any };
            let Some(aio) = &s.aio else { return any };
            while aio.len() > 0 {
                aio.look(&mut all);
                if all.is_empty() {
                    break;
                }
                any = true;
                s.land(&mut all);
            }
            any
        };
        Some((told, Box::new(hear)))
    }
    pub fn ways(&self) -> Ways {
        let c = &self.0.counts;
        Ways { short: c.short.load(Relaxed), lent: c.lent.load(Relaxed), refused: c.refused.load(Relaxed), back: c.back.load(Relaxed), threads: c.threads.load(Relaxed) }
    }
    pub fn tray(&self) -> Tray {
        lock(&self.0.work).tray
    }
    /// How many of its requests the kernel does in the memory of the guest itself, also those that nobody wants any more. No new one begins between `hold` and `go`.
    pub fn lends(&self) -> usize {
        self.0.out.load(SeqCst)
    }
    /// How many are asked and not answered.
    pub fn under_way(&self) -> usize {
        let w = lock(&self.0.work);
        w.queue.len() + w.running.len() + w.kept.len()
    }
}

/// Whoever heard of the ends for a disk. When it goes before the disk, such as with a device that is taken out, what is under way still ends, and the rest goes by the threads.
struct Left(Weak<Shared>);
impl Drop for Left {
    fn drop(&mut self) {
        let Some(s) = self.0.upgrade() else { return };
        let w = lock(&s.work);
        s.over.store(true, Relaxed);
        drop(w);
        let rest = {
            let s = s.clone();
            move || s.rest()
        };
        if std::thread::Builder::new().name("disk ends".into()).spawn(rest).is_err() {
            s.rest();
        }
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        lock(&self.0.work).end = true;
        self.0.more.notify_all();
        lock(&self.0.second).end = true;
        self.0.line.notify_all();
        if let Some(aio) = &self.0.aio {
            let _ = aio.stop();
        }
    }
}

/// The short way of an image, if memory and places of ours fit it.
fn straight(node: &Option<Arc<dyn Node>>) -> Option<Plain> {
    // If the memory of the system is between, the kernel would do it while the guest waits.
    node.as_ref()?.plain().filter(|p| p.align_offset > 1 && p.align_memory as usize <= ALIGN)
}

struct End(Arc<Shared>);

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut w = lock(&self.0.work);
        match what {
            Request::Medium { seen } if seen == w.change => {
                w.medium = Some(token);
                None
            }
            Request::Medium { .. } => Some(w.medium()),
            Request::Fill { .. } | Request::Drain { .. } | Request::Read { .. } | Request::Write { .. } | Request::Zero { .. } | Request::GiveBack { .. } | Request::Flush if !w.end => {
                if let Some(what) = self.0.fly(&mut w, token, what) {
                    w.queue.push_back((token, what));
                    self.0.start(w);
                }
                None
            }
            _ => Some(Answer::Failed),
        }
    }
    fn asked(&mut self) {
        self.0.depart();
    }
    fn forget(&mut self, token: Token) {
        let mut w = lock(&self.0.work);
        if let Some((_, room)) = self.0.aio.as_ref().and_then(|a| a.take(|f| f.token == token)) {
            // The kernel did not have it yet: it never began.
            self.0.back(room, false);
            self.0.ended(&mut w, token);
            drop(w);
            return self.0.less.notify_all();
        }
        w.medium.take_if(|t| *t == token);
        w.queue.retain(|(t, _)| *t != token);
        w.kept.retain(|(t, _)| *t != token);
        let Some(one) = w.running.iter_mut().find(|r| r.token == token && !r.old) else { return };
        one.old = true;
        let wanted = one.wanted.clone();
        w.old += 1;
        drop(w);
        // It waits at the most for a copy of PART bytes, never for the drive.
        *lock(&wanted) = false;
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Tray { open, locked } = what {
            lock(&self.0.work).tray = Tray { open, locked };
        }
    }
}

/// Those of a device with several drives. The number of a request is one for them all.
struct Several(Vec<(u8, End)>);

impl Outside for Several {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Of { drive, what } => match self.0.iter_mut().find(|(n, _)| *n == drive) {
                Some((_, end)) => end.ask(token, *what),
                None => Some(Answer::Failed),
            },
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.0.iter_mut().for_each(|(_, end)| end.forget(token));
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Of { drive, what } = what
            && let Some((_, end)) = self.0.iter_mut().find(|(n, _)| *n == drive)
        {
            end.tell(*what);
        }
    }
}

/// Goes over the pieces of the guest.
struct Cursor<'a> {
    pieces: &'a [(u64, u32)],
    inside: u32,
}
impl Cursor<'_> {
    /// With each piece of the memory of the guest that goes with `len` more bytes: where it is, and which of those bytes.
    fn each(&mut self, len: usize, mut f: impl FnMut(u64, std::ops::Range<usize>) -> bool) -> bool {
        let mut done = 0;
        while done < len {
            let Some((at, n)) = self.pieces.first() else { return false };
            let now = (len - done).min((n - self.inside) as usize);
            if now > 0 && !f(at + u64::from(self.inside), done..done + now) {
                return false;
            }
            done += now;
            self.inside += now as u32;
            if self.inside == *n {
                (self.pieces, self.inside) = (&self.pieces[1..], 0);
            }
        }
        true
    }
}

/// How one went.
enum How {
    Well,
    /// And these are the bytes that were asked for.
    Bytes(Box<[u8]>),
    /// Nobody wants it any more, or there is no such memory in the guest: it is not of the drive.
    Beyond,
    Wrong(oxhive_blocks::Error),
}
impl From<oxhive_blocks::Result<()>> for How {
    fn from(r: oxhive_blocks::Result<()>) -> How {
        r.map_or_else(How::Wrong, |()| How::Well)
    }
}

impl Shared {
    fn thread(s: &Arc<Self>) -> std::io::Result<()> {
        let s = s.clone();
        std::thread::Builder::new().name("disk".into()).spawn(move || s.serve()).map(drop)
    }
    /// Wakes a thread, or makes one, if there is something for it.
    fn start(self: &Arc<Self>, mut w: MutexGuard<'_, Work>) {
        if !w.ready() {
            return;
        }
        let more = w.idle < w.queue.len() && w.threads < self.setup.threads;
        w.threads += usize::from(more);
        drop(w);
        if !more {
            self.more.notify_one();
        } else if Shared::thread(self).is_err() {
            // Those that there are do it.
            lock(&self.work).threads -= 1;
            self.more.notify_one();
        }
    }
    fn start_all(self: &Arc<Self>) {
        self.more.notify_all();
        self.start(lock(&self.work));
    }

    /// The memory of the guest as it is, for a drive that wants it to begin and end at multiples of so many bytes. None if it does not, or is not all of it memory.
    fn lent(&self, pieces: &[(u64, u32)], align: u32, to_write: bool) -> Option<Room> {
        let memory = lock(&self.memory);
        let mut of = Vec::new();
        let mut pieces = pieces.iter().filter(|p| p.1 > 0).map(|&(at, len)| (at, u64::from(len)));
        let (mut at, mut len) = pieces.next()?;
        for (next, more) in pieces {
            // A guest gives a page for each piece, and most of them are one after another.
            if at.checked_add(len) == Some(next) {
                len += more;
                continue;
            }
            memory.lend_all(at, len, to_write, &mut of).ok()?;
            if of.len() > Room::MOST {
                return None;
            }
            (at, len) = (next, more);
        }
        memory.lend_all(at, len, to_write, &mut of).ok()?;
        Room::lent(of, align)
    }
    /// The memory of one that ended, or that never began; and whether the kernel may have written in it.
    fn back(&self, room: Room, written: bool) {
        if written {
            room.written();
        }
        match room {
            Room::Ours(buffer) => self.store.back(buffer),
            Room::Lent { .. } => {
                drop(room);
                self.out.fetch_sub(1, SeqCst);
            }
        }
    }
    /// Notes a request for the kernel, that has it with the next `depart`. It comes back if it has to go the other way.
    fn fly(&self, w: &mut Work, token: Token, what: Request) -> Option<Request> {
        let (Some(aio), Some(plain)) = (&self.aio, &w.plain) else { return Some(what) };
        let (at, pieces, write, safe) = match &what {
            Request::Fill { at, to } => (*at, to, false, false),
            Request::Drain { at, from, safe } => (*at, from, true, *safe),
            _ => return Some(what),
        };
        let (len, align) = (pieces.len_all(), u64::from(plain.align_offset));
        let whole = at.is_multiple_of(align) && len.is_multiple_of(align) && at.checked_add(len).is_some_and(|end| end <= plain.len);
        if len == 0 || len > SHORT || !whole || self.over.load(Relaxed) || w.held || w.old > 0 || write && !plain.writable {
            return Some(what);
        }
        let lent = if self.setup.lent { self.lent(pieces, plain.align_memory, !write) } else { None };
        let room = match lent {
            Some(lent) => {
                self.out.fetch_add(1, SeqCst);
                lent
            }
            None => {
                // If there is no memory now, a thread waits for it.
                let Some(mut buffer) = self.store.now(len as usize) else { return Some(what) };
                if write {
                    let memory = lock(&self.memory);
                    if !(Cursor { pieces, inside: 0 }).each(len as usize, |at, range| memory.read(at, &mut buffer.as_mut_slice()[range]).is_ok()) {
                        self.store.back(buffer);
                        return Some(what);
                    }
                }
                Room::Ours(buffer)
            }
        };
        let wanted: Wanted = Arc::new(Mutex::new(true));
        let place = plain.at + at;
        let flight = Flight { token, what, wanted: wanted.clone(), plain: plain.clone() };
        match aio.add(write, safe, place, room, flight) {
            Ok(()) => {
                w.running.push(Running { token, wanted, old: false });
                None
            }
            Err((flight, room)) => {
                self.back(room, false);
                Some(flight.what)
            }
        }
    }
    /// Gives the kernel all that `fly` noted. What it does not want goes to the threads.
    fn depart(self: &Arc<Self>) {
        let Some(aio) = &self.aio else { return };
        let noted = aio.noted();
        if noted <= HEAVY {
            return self.begin(aio, HEAVY);
        }
        if self.setup.second && self.pace.load(Relaxed) > SLOW {
            self.call();
        }
        while aio.noted() > 0 {
            self.begin(aio, HEAVY);
        }
    }
    /// The first ones of what was noted, so many bytes.
    fn begin(self: &Arc<Self>, aio: &Aio<Flight>, most: usize) {
        let mut refused = Vec::new();
        let began = Instant::now();
        let bytes = aio.go(most, &mut refused);
        if bytes >= HEAVY / 2 && refused.is_empty() {
            self.pace.store(began.elapsed().as_nanos() as u64 * (1 << 20) / bytes as u64, Relaxed);
        }
        for (flight, room) in refused {
            self.counts.refused.fetch_add(1, Relaxed);
            self.back(room, false);
            let mut w = lock(&self.work);
            if !self.ended(&mut w, flight.token) {
                w.queue.push_back((flight.token, flight.what));
                self.start(w);
            }
        }
    }
    /// The second thread, for what is noted now.
    fn call(self: &Arc<Self>) {
        let mut s = lock(&self.second);
        s.called = true;
        if s.there {
            return self.line.notify_one();
        }
        if s.end {
            return;
        }
        let me = self.clone();
        // Without it the first one does all, as before.
        s.there = std::thread::Builder::new().name("disk 2".into()).spawn(move || me.help()).is_ok();
    }
    fn help(self: Arc<Self>) {
        let Some(aio) = &self.aio else { return };
        let mut ended = Vec::new();
        loop {
            {
                let mut s = lock(&self.second);
                while !s.called && !s.end {
                    let (again, how) = self.line.wait_timeout(s, REST).unwrap_or_else(PoisonError::into_inner);
                    s = again;
                    if how.timed_out() && !s.called {
                        s.there = false;
                        return;
                    }
                }
                if s.end {
                    s.there = false;
                    return;
                }
                s.called = false;
            }
            while aio.noted() > 0 {
                self.begin(aio, HEAVY);
                // What this drive has done already is told now, and not when the first thread comes to it.
                aio.look(&mut ended);
                self.land(&mut ended);
            }
        }
    }
    /// Hears of what the kernel has ended, until the disk goes and nothing is left.
    fn hear(self: Arc<Self>) {
        let Some(aio) = &self.aio else { return };
        let mut ended = Vec::new();
        let mut goes_on = true;
        while (goes_on || aio.len() > 0) && !self.others.load(Relaxed) {
            goes_on &= aio.wait(&mut ended);
            self.land(&mut ended);
        }
    }
    /// The last ones of whoever heard of them before.
    fn rest(self: &Arc<Self>) {
        let Some(aio) = &self.aio else { return };
        let mut ended = Vec::new();
        while aio.len() > 0 {
            aio.look(&mut ended);
            if ended.is_empty() {
                std::thread::sleep(Duration::from_micros(200));
            }
            self.land(&mut ended);
        }
    }
    /// What the kernel ended goes to the guest.
    fn land(self: &Arc<Self>, ended: &mut Vec<(Flight, Room, Result<usize, i32>)>) {
        let mut answers = Vec::with_capacity(ended.len());
        {
            let memory = lock(&self.memory).clone();
            for (flight, room, how) in ended.drain(..) {
                let Flight { token, what, wanted, plain } = flight;
                let mut good = how == Ok(room.len());
                let lent = matches!(room, Room::Lent { .. });
                let read = if let Request::Fill { to, .. } = &what { Some(to) } else { None };
                match (read, &room) {
                    (Some(to), Room::Ours(buffer)) => {
                        let wanted = lock(&wanted);
                        let mut cursor = Cursor { pieces: to, inside: 0 };
                        // The threads say what is wrong with it.
                        good = good && *wanted && cursor.each(buffer.as_slice().len(), |at, range| memory.write(at, &buffer.as_slice()[range]).is_ok());
                    }
                    (Some(_), Room::Lent { .. }) => {}
                    (None, _) => plain.wrote(),
                }
                self.back(room, read.is_some());
                let mut w = lock(&self.work);
                if self.ended(&mut w, token) {
                    continue;
                }
                (if good { &self.counts.short } else { &self.counts.back }).fetch_add(1, Relaxed);
                self.counts.lent.fetch_add(u64::from(good && lent), Relaxed);
                if good {
                    answers.push((token, Answer::Done));
                } else {
                    // Also what could not be done without waiting. The threads do it again, or say what is wrong.
                    w.queue.push_front((token, what));
                    self.start(w);
                }
            }
        }
        self.less.notify_all();
        // Somebody has to look at the memory that is left. With the lock, so that it is not between looking and waiting.
        if lock(&self.work).asleep {
            self.more.notify_all();
        }
        let back = lock(&self.back).clone();
        if let Some(back) = back {
            back.answer_all(answers);
        }
    }
    /// It is not under way any more. True if it had been forgotten.
    fn ended(&self, w: &mut Work, token: Token) -> bool {
        let old = w.running.iter().position(|r| r.token == token).is_none_or(|n| w.running.swap_remove(n).old);
        if old {
            w.old -= 1;
            if w.old == 0 {
                self.more.notify_all();
            }
        }
        old
    }

    fn serve(self: Arc<Self>) {
        let mut w = lock(&self.work);
        while !w.end {
            if !w.ready() {
                w.idle += 1;
                // Without work it is of use only while there are more, or memory to give back.
                w.asleep = w.threads == 1 && !self.store.keeps();
                let late;
                if w.asleep {
                    w = self.more.wait(w).unwrap_or_else(PoisonError::into_inner);
                    late = false;
                } else {
                    let (again, how) = self.more.wait_timeout(w, REST).unwrap_or_else(PoisonError::into_inner);
                    (w, late) = (again, how.timed_out());
                }
                w.asleep = false;
                w.idle -= 1;
                self.store.rest();
                if late && !w.ready() && w.threads > 1 {
                    break;
                }
                continue;
            }
            let Some((token, what)) = w.queue.pop_front() else { continue };
            self.counts.threads.fetch_add(1, Relaxed);
            let wanted: Wanted = Arc::new(Mutex::new(true));
            w.running.push(Running { token, wanted: wanted.clone(), old: false });
            let node = w.node.clone();
            // If there is more, somebody else sees to it meanwhile.
            self.start(w);

            let work = std::panic::AssertUnwindSafe(|| match &node {
                Some(node) => self.one(&**node, &what, &wanted),
                None => How::Wrong(oxhive_blocks::Error::code(ENOMEDIUM)),
            });
            let how = std::panic::catch_unwind(work).unwrap_or_else(|_| How::Wrong(oxhive_blocks::Error::new(EIO, "the image failed inside")));
            drop(node);
            let (answer, trouble) = self.judge(&what, how);

            w = lock(&self.work);
            let old = self.ended(&mut w, token);
            if !old && answer.is_none() {
                w.kept.push((token, what));
            }
            drop(w);
            self.less.notify_all();
            if !old {
                if let Some(trouble) = trouble {
                    (self.told)(&trouble);
                }
                let back = lock(&self.back).clone();
                if let (Some(answer), Some(back)) = (answer, back) {
                    back.answer(token, answer);
                }
            }
            w = lock(&self.work);
        }
        w.threads -= 1;
    }

    fn judge(&self, what: &Request, how: How) -> (Option<Answer>, Option<Trouble>) {
        let e = match how {
            How::Well => return (Some(Answer::Done), None),
            How::Bytes(all) => return (Some(Answer::Bytes(all)), None),
            How::Beyond => return (Some(Answer::Failed), None),
            How::Wrong(e) => e,
        };
        let writing = !matches!(what, Request::Fill { .. } | Request::Read { .. });
        let full = e.code == ENOSPC;
        let answer = match if writing { self.setup.write_error } else { self.setup.read_error } {
            On::Stop => None,
            On::StopIfFull if full => None,
            On::Pass => Some(match what {
                Request::Read { len, .. } => Answer::Bytes(vec![0; (*len as usize).min(CARRIED)].into()),
                _ => Answer::Done,
            }),
            On::Say | On::StopIfFull => Some(Answer::Failed),
        };
        let kept = answer.is_none();
        (answer, Some(Trouble { writing, kept, full, text: e.to_string() }))
    }

    fn one(&self, node: &dyn Node, what: &Request, wanted: &Wanted) -> How {
        let whole = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= node.len());
        match what {
            Request::Fill { at, to } if whole(*at, to.len_all()) => self.copy(*at, to, wanted, true, |at, part| node.read(at, part)),
            Request::Drain { at, from, safe } if whole(*at, from.len_all()) => {
                let at_once = *safe && from.len_all() <= PART as u64;
                match self.copy(*at, from, wanted, false, |at, part| if at_once { node.write_through(at, part) } else { node.write(at, part) }) {
                    How::Well if *safe && !at_once => node.flush().into(),
                    how => how,
                }
            }
            Request::Read { at, len } if whole(*at, u64::from(*len)) && *len as usize <= CARRIED => {
                let mut all = vec![0; *len as usize];
                let read = self.parts(all.len(), |range, part| {
                    node.read(at + range.start as u64, part)?;
                    all[range].copy_from_slice(part);
                    Ok(())
                });
                if let How::Wrong(e) = read {
                    return How::Wrong(e);
                }
                How::Bytes(all.into())
            }
            Request::Write { at, bytes } if whole(*at, bytes.len() as u64) => {
                self.parts(bytes.len(), |range, part| {
                    let from = at + range.start as u64;
                    part.copy_from_slice(&bytes[range]);
                    node.write(from, part)
                })
            }
            Request::Zero { at, len, unmap } if whole(*at, *len) => node.zero(*at, *len, Zeros { unmap: *unmap, fast: false }).into(),
            Request::GiveBack { at, len } if whole(*at, *len) => node.discard(*at, *len).into(),
            Request::Flush => node.flush().into(),
            _ => How::Wrong(oxhive_blocks::Error::code(EIO)),
        }
    }

    /// Memory of ours for each part of so many bytes, one after another.
    fn parts(&self, len: usize, mut each: impl FnMut(std::ops::Range<usize>, &mut [u8]) -> oxhive_blocks::Result<()>) -> How {
        if len == 0 {
            return How::Well;
        }
        let mut lent = match self.store.wait(len.min(PART)) {
            Ok(lent) => lent,
            Err(e) => return How::Wrong(oxhive_blocks::Error::new(ENOMEM, e.to_string())),
        };
        let mut done = 0;
        while done < len {
            let now = PART.min(len - done);
            if let Err(e) = each(done..done + now, lent.part(now)) {
                return How::Wrong(e);
            }
            done += now;
        }
        How::Well
    }

    /// Between the drive and the guest, by parts.
    fn copy(&self, mut at: u64, pieces: &Pieces, wanted: &Wanted, to_guest: bool, mut drive: impl FnMut(u64, &mut [u8]) -> oxhive_blocks::Result<()>) -> How {
        let memory = lock(&self.memory).clone();
        let mut cursor = Cursor { pieces, inside: 0 };
        let mut left = pieces.len_all();
        if left == 0 {
            return How::Well;
        }
        let mut lent = match self.store.wait(left.min(PART as u64) as usize) {
            Ok(lent) => lent,
            Err(e) => return How::Wrong(oxhive_blocks::Error::new(ENOMEM, e.to_string())),
        };
        while left > 0 {
            let part = lent.part(left.min(PART as u64) as usize);
            if to_guest && let Err(e) = drive(at, part) {
                return How::Wrong(e);
            }
            {
                let wanted = lock(wanted);
                let good = *wanted && cursor.each(part.len(), |at, range| if to_guest { memory.write(at, &part[range]) } else { memory.read(at, &mut part[range]) }.is_ok());
                if !good {
                    return How::Beyond;
                }
            }
            if !to_guest && let Err(e) = drive(at, part) {
                return How::Wrong(e);
            }
            at += part.len() as u64;
            left -= part.len() as u64;
        }
        How::Well
    }

    fn changed(&self, mut w: MutexGuard<'_, Work>) {
        w.change += 1;
        let (medium, answer) = (w.medium.take(), w.medium());
        drop(w);
        let back = lock(&self.back).clone();
        if let (Some(token), Some(back)) = (medium, back) {
            back.answer(token, answer);
        }
    }
}
