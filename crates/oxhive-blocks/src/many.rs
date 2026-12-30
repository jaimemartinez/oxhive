// Public: Linux manual pages io_setup(2), io_submit(2), io_getevents(2), io_destroy(2); include/uapi/linux/aio_abi.h (names and numbers of the interface)
//! Many requests from one thread. See `docs/BLOCKS-MANY.md`.
//!
//! What has its place in a file without the memory of the system goes to the kernel with one call for all, and nobody waits for each one. The rest goes the usual way,
//! in a few threads that are only there while there is work.
//!
//! The memory of a request goes with it and comes back with its end, so nobody else can look at it, or let it go, while the drive uses it.

use crate::aligned::Room;
use crate::door::Pass;
use crate::node::{Node, Straight, Way, Zeros};
use crate::{Error, Result};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub enum What {
    /// All of the memory.
    Read,
    /// The same. `through`: it survives a power cut when it ends.
    Write { through: bool },
    Zero { len: u64, how: Zeros },
    Discard { len: u64 },
    /// It covers what was collected before it was submitted.
    Flush,
}

pub struct Asked {
    /// Whatever who asks wants, to know which one ended.
    pub number: u64,
    pub what: What,
    pub at: u64,
    pub memory: Room,
}

pub struct End {
    pub number: u64,
    /// After a read that failed, what it has is not known.
    pub memory: Room,
    pub done: Result<()>,
}

/// How long to wait for the first one.
#[derive(Clone, Copy, Debug)]
pub enum Wait {
    No,
    Until(Instant),
    One,
}

/// The most threads for what does not go straight.
const HELPERS: usize = 64;
/// A thread without work waits so long for more before it goes.
const IDLE: Duration = Duration::from_millis(500);
/// Whoever lets go of a queue waits so long; after that a thread stays with what has not ended.
const LEFT: Duration = Duration::from_secs(5);
/// Whoever waits in the kernel looks again by itself after so long, in case the kernel could not look at the bell. In the tests it is long, so that a bell that is
/// lost is seen there.
const AGAIN: Duration = if cfg!(test) { Duration::from_secs(300) } else { Duration::from_millis(500) };
/// The number of the order that looks at the bell.
const BELL: u64 = u64::MAX;

/// `struct iocb`, with the lowest byte first.
#[repr(C)]
#[derive(Default)]
struct Order {
    data: u64,
    key: u32,
    rw_flags: i32,
    what: u16,
    priority: i16,
    file: u32,
    memory: u64,
    len: u64,
    at: i64,
    reserved: u64,
    flags: u32,
    event: u32,
}
/// `struct io_event`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ended {
    data: u64,
    order: u64,
    how: i64,
    how2: i64,
}
const _: () = assert!(size_of::<Order>() == 64 && size_of::<Ended>() == 32);
const READ: u16 = 0;
const WRITE: u16 = 1;
const POLL: u16 = 5;
/// It fails instead of waiting in the call.
const NO_WAIT: i32 = 8;

fn call(n: libc::c_long) -> std::io::Result<usize> {
    usize::try_from(n).map_err(|_| std::io::Error::last_os_error())
}

struct Flight {
    asked: Asked,
    way: Straight,
}

/// What goes the usual way, with its place in the disk: whoever wants that nothing is under way waits for it, also if nobody has begun it.
struct Job {
    asked: Asked,
    pass: Option<Pass>,
}

#[derive(Default)]
struct State {
    slots: Vec<Option<Flight>>,
    free: Vec<usize>,
    done: Vec<End>,
    /// Those that go the usual way and nobody has begun.
    jobs: VecDeque<Job>,
    /// Submitted and not collected yet.
    held: usize,
    /// How many threads there are, and how many of them wait for work.
    helpers: usize,
    idle: usize,
    /// Somebody waits in the kernel for the first one to end.
    waiting: usize,
    /// The kernel looks at the bell.
    armed: bool,
    closed: bool,
}

struct Inner {
    me: Weak<Self>,
    node: Arc<dyn Node>,
    context: libc::c_ulong,
    /// Something in it ends the wait of who waits in the kernel.
    bell: File,
    most: usize,
    state: Mutex<State>,
    work: Condvar,
    /// What the kernel does wrong, for the tests: 1, it takes nothing; 2, it says that all failed; 3, that nothing was done.
    #[cfg(test)]
    wrong: std::sync::atomic::AtomicU8,
    /// The disk keeps nothing, and what it is asked has ended when it is submitted.
    at_once: bool,
}

/// Whoever waits for all that is under way in a disk moves the ends of all these: the thread that would collect them may be that same one, or be stopped.
static ALL: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);

/// Takes from the kernel what has ended in any queue. False: there are none.
pub(crate) fn advance() -> bool {
    if !ANY.load(Acquire) {
        return false;
    }
    let all: Vec<_> = {
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|q| q.strong_count() > 0);
        ANY.store(!all.is_empty(), Release);
        all.iter().filter_map(Weak::upgrade).collect()
    };
    for q in &all {
        q.reap(0, Some(Duration::ZERO), false);
        // Also one that was left for who collects.
        q.help(&mut q.lock());
    }
    !all.is_empty()
}

/// In how many threads, each with a queue of its own, so many requests at once of that size go best. A second one costs processor for each request, so it is only for
/// many small ones, where nothing has to be looked up first: that is what was measured to pay.
pub fn threads(node: &dyn Node, depth: usize, size: usize) -> usize {
    let spare = std::thread::available_parallelism().is_ok_and(|n| n.get() > 2);
    if spare && depth >= 16 && size <= 16 << 10 && node.format() == "raw" && node.goes_straight() { 2 } else { 1 }
}

/// For as many as `most` requests under way at once. To let go of it waits for them, but not for ever.
pub struct Queue(Arc<Inner>);

impl Queue {
    /// None: that disk gains nothing with it, or the system does not let it, and the usual way is as good.
    pub fn new(node: &Arc<dyn Node>, most: usize) -> Option<Self> {
        if most == 0 || !node.goes_straight() {
            return None;
        }
        // SAFETY: it makes a file, or fails.
        let bell = call(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) }.into()).ok()?;
        // SAFETY: it has just been made, and nobody else has it.
        let bell = unsafe { File::from_raw_fd(bell as i32) };
        let mut context: libc::c_ulong = 0;
        // SAFETY: it writes one number where it is told, that is ours. One more, for the bell.
        call(unsafe { libc::syscall(libc::SYS_io_setup, most as libc::c_ulong + 1, &raw mut context) }).ok()?;
        let at_once = matches!(node.straight(0, 0, true), Way::Nothing);
        let inner = Arc::new_cyclic(|me| Inner {
            me: me.clone(),
            node: node.clone(),
            context,
            bell,
            most,
            state: Mutex::default(),
            work: Condvar::new(),
            #[cfg(test)]
            wrong: Default::default(),
            at_once,
        });
        // Without it nobody could be told of what goes the usual way.
        if !inner.arm(&mut inner.lock()) {
            return None;
        }
        ALL.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(&inner));
        ANY.store(true, Release);
        Some(Self(inner))
    }

    /// Takes them from the beginning of the list, as many as there is room for, and says how many. It does not wait for the data. One that is alone may begin only
    /// with `collect`.
    pub fn submit(&self, list: &mut Vec<Asked>) -> usize {
        let q = &*self.0;
        let n = {
            let mut s = q.lock();
            let n = list.len().min(q.most - s.held);
            s.held += n;
            if n == 1 && s.held == 1 && !q.at_once {
                // Whoever collects does it by itself: with nothing else under way that is the shortest.
                s.jobs.extend(list.drain(..1).map(|asked| Job { asked, pass: q.node.pass() }));
                return 1;
            }
            n
        };
        let (mut fly, mut slow, mut ends) = (Vec::with_capacity(n), Vec::new(), Vec::new());
        for mut asked in list.drain(..n) {
            let write = matches!(asked.what, What::Write { .. });
            let way = match asked.what {
                What::Read | What::Write { through: false } => q.node.straight(asked.at, asked.memory.len() as u64, write),
                _ => Way::Usual,
            };
            match way {
                Way::File(way) if way.takes(&asked.memory) => fly.push(Flight { asked, way }),
                Way::Zeros | Way::Nothing => {
                    if !write {
                        asked.memory.fill(0);
                    }
                    ends.push(End { number: asked.number, memory: asked.memory, done: Ok(()) });
                }
                Way::File(way) => slow.push(Job { asked, pass: Some(way.pass()) }),
                Way::Usual => slow.push(Job { asked, pass: q.node.pass() }),
            }
        }
        let mut orders = Vec::with_capacity(fly.len());
        {
            let mut s = q.lock();
            for mut f in fly {
                let i = s.free.pop().unwrap_or(s.slots.len());
                orders.push(Order {
                    data: i as u64,
                    rw_flags: NO_WAIT,
                    what: if matches!(f.asked.what, What::Read) { READ } else { WRITE },
                    file: f.way.number() as u32,
                    memory: f.asked.memory.as_mut_ptr() as u64,
                    len: f.asked.memory.len() as u64,
                    at: f.way.at() as i64,
                    ..Order::default()
                });
                if i == s.slots.len() {
                    s.slots.push(Some(f));
                } else {
                    s.slots[i] = Some(f);
                }
            }
            q.ended(&mut s, ends);
            s.jobs.extend(slow);
            q.help(&mut s);
        }
        let mut from = 0;
        while from < orders.len() {
            match q.order(&mut orders[from..]) {
                Ok(n) if n > 0 => from += n,
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => {}
                // This one never began.
                _ => {
                    let i = orders[from].data as usize;
                    let mut s = q.lock();
                    let never = s.slots[i].take();
                    s.free.push(i);
                    drop(s);
                    if let Some(Flight { asked, way }) = never {
                        let pass = Some(way.pass());
                        drop(way);
                        let mut s = q.lock();
                        s.jobs.push_back(Job { asked, pass });
                        q.help(&mut s);
                    }
                    from += 1;
                }
            }
        }
        n
    }

    /// Adds to `ends` all that have ended.
    pub fn collect(&self, ends: &mut Vec<End>, wait: Wait) {
        let q = &*self.0;
        loop {
            let mut s = q.lock();
            if s.take(ends) || s.held == 0 {
                return;
            }
            if let Wait::One = wait
                && s.held == 1
                && let Some(job) = s.jobs.pop_front()
            {
                drop(s);
                ends.push(q.usual(job));
                q.lock().held -= 1;
                return;
            }
            q.help(&mut s);
            let limit = match wait {
                Wait::No => Some(Duration::ZERO),
                Wait::One => None,
                Wait::Until(t) => Some(t.saturating_duration_since(Instant::now())),
            };
            if limit.is_some_and(|l| l.is_zero()) {
                drop(s);
                q.reap(0, limit, false);
                q.lock().take(ends);
                return;
            }
            // If the kernel cannot look at the bell now, whoever waits looks by itself now and then.
            let limit = if s.armed || q.arm(&mut s) { limit } else { Some(limit.unwrap_or(IDLE).min(Duration::from_millis(1))) };
            s.waiting += 1;
            drop(s);
            q.reap(1, Some(limit.unwrap_or(AGAIN).min(AGAIN)), true);
        }
    }

    /// Waits until nothing is under way, or until then, and says how many have not ended. The ends can still be collected.
    pub fn settle(&self, until: Instant) -> usize {
        self.0.settle(Some(until))
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let q = &self.0;
        if q.settle(Some(Instant::now() + LEFT)) > 0 {
            let left = q.clone();
            // If there cannot be another thread, whoever lets go of it waits.
            if std::thread::Builder::new().spawn(move || left.settle(None)).is_err() {
                q.settle(None);
            }
        }
        q.lock().closed = true;
        q.work.notify_all();
    }
}

impl State {
    fn take(&mut self, ends: &mut Vec<End>) -> bool {
        self.held -= self.done.len();
        let any = !self.done.is_empty();
        ends.append(&mut self.done);
        any
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives them to the kernel, and says how many it took, from the first one on. An error is of the first one.
    fn order(&self, orders: &mut [Order]) -> std::io::Result<usize> {
        #[cfg(test)]
        if self.wrong.load(Acquire) == 1 {
            return Err(std::io::Error::from_raw_os_error(libc::EAGAIN));
        }
        let list: Vec<*mut Order> = orders.iter_mut().map(|o| &raw mut *o).collect();
        // SAFETY: the kernel copies the orders before it returns. The memory that they name is in `slots`, where nobody touches it until the kernel says that it
        // ended: what a `Room` has does not move when the `Room` does. The files stay open as long as `slots` has them.
        call(unsafe { libc::syscall(libc::SYS_io_submit, self.context, list.len() as libc::c_long, list.as_ptr()) })
    }

    fn arm(&self, s: &mut State) -> bool {
        let look = Order { data: BELL, what: POLL, file: self.bell.as_raw_fd() as u32, memory: libc::POLLIN as u64, ..Order::default() };
        s.armed = matches!(self.order(&mut [look]), Ok(1));
        s.armed
    }

    fn ended(&self, s: &mut State, ends: impl IntoIterator<Item = End>) {
        let before = s.done.len();
        s.done.extend(ends);
        if s.waiting > 0 && s.done.len() > before {
            self.ring();
        }
    }

    fn ring(&self) {
        // If it is full it rings already.
        _ = (&self.bell).write(&1u64.to_ne_bytes());
    }

    /// Takes from the kernel what has ended, at least so many if they come in that time. `waits`: who calls was counted among those that wait, and is not any more.
    fn reap(&self, least: usize, limit: Option<Duration>, waits: bool) {
        let mut ends = [Ended::default(); 64];
        let mut limit = limit.map(|l| libc::timespec { tv_sec: l.as_secs().min(1 << 30) as _, tv_nsec: l.subsec_nanos() as _ });
        let at = limit.as_mut().map_or(std::ptr::null_mut(), |l| &raw mut *l);
        // SAFETY: it writes up to as many as it is told, that is how many there are, and the time is there, or nothing.
        let n = call(unsafe { libc::syscall(libc::SYS_io_getevents, self.context, least as libc::c_long, ends.len() as libc::c_long, ends.as_mut_ptr(), at) });
        let ends = &ends[..n.unwrap_or(0).min(64)];
        if ends.is_empty() {
            if waits {
                self.lock().waiting -= 1;
            }
            return;
        }
        let mut flights = Vec::with_capacity(ends.len());
        {
            let mut s = self.lock();
            for e in ends {
                if e.data == BELL {
                    // Emptied before it is looked at again: whoever rings from now on is heard.
                    _ = (&self.bell).read(&mut [0; 8]);
                    s.armed = false;
                } else if let Some(f) = s.slots.get_mut(e.data as usize).and_then(Option::take) {
                    s.free.push(e.data as usize);
                    #[cfg(test)]
                    let e = Ended { how: [e.how, e.how, -i64::from(libc::EIO), 0][usize::from(self.wrong.load(Acquire))], ..*e };
                    flights.push((f, e.how));
                }
            }
        }
        let (mut done, mut again) = (Vec::with_capacity(flights.len()), Vec::new());
        for (Flight { asked, way }, how) in flights {
            let whole = how == asked.memory.len() as i64;
            let pass = (!whole).then(|| way.pass());
            // Before anybody is told: a flush that comes after has to cover it, and who waits for the disk to be quiet may go on.
            drop(way);
            if whole {
                done.push(End { number: asked.number, memory: asked.memory, done: Ok(()) });
            } else {
                // Not all of it, or it would have waited, or an error: the usual way does it again and says what there is to say.
                again.push(Job { asked, pass });
            }
        }
        let mut s = self.lock();
        if waits {
            s.waiting -= 1;
        }
        self.ended(&mut s, done);
        // The bell may have rung for another one that still waits: what wakes it was taken here.
        if s.waiting > 0 && !s.armed {
            if !s.done.is_empty() {
                self.ring();
            }
            self.arm(&mut s);
        }
        s.jobs.extend(again);
        self.help(&mut s);
    }

    fn usual(&self, Job { mut asked, pass }: Job) -> End {
        let done = match pass {
            Some(p) => p.with(|| self.ask(&mut asked)),
            None => self.ask(&mut asked),
        };
        End { number: asked.number, memory: asked.memory, done }
    }

    fn ask(&self, asked: &mut Asked) -> Result<()> {
        let n = &*self.node;
        match asked.what {
            What::Read => n.read(asked.at, &mut asked.memory),
            What::Write { through: false } => n.write(asked.at, &asked.memory),
            What::Write { through: true } => n.write_through(asked.at, &asked.memory),
            What::Zero { len, how } => n.zero(asked.at, len, how),
            What::Discard { len } => n.discard(asked.at, len),
            What::Flush => n.flush(),
        }
    }

    /// Sees to it that somebody does the jobs that there are.
    fn help(&self, s: &mut State) {
        if s.jobs.is_empty() {
            return;
        }
        for _ in 0..s.jobs.len().min(s.idle) {
            self.work.notify_one();
        }
        while s.jobs.len() > s.idle && s.helpers < HELPERS.min(self.most) {
            let Some(me) = self.me.upgrade() else { break };
            if std::thread::Builder::new().stack_size(512 << 10).spawn(move || me.helper()).is_err() {
                break;
            }
            s.helpers += 1;
            // It takes one as soon as it begins.
            s.idle += 1;
        }
        if s.helpers == 0 {
            // No thread can be had: an error is better than nobody.
            let jobs = std::mem::take(&mut s.jobs);
            self.ended(s, jobs.into_iter().map(|Job { asked: a, .. }| End { number: a.number, memory: a.memory, done: Err(Error::code(crate::error::code::EAGAIN)) }));
        }
    }

    fn helper(&self) {
        let mut s = self.lock();
        loop {
            if let Some(job) = s.jobs.pop_front() {
                s.idle -= 1;
                drop(s);
                // A disk that fails in a way that nobody thought of must not leave who waits without an end. The memory is lost with it.
                let number = job.asked.number;
                let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.usual(job)));
                let end = end.unwrap_or_else(|_| End { number, memory: Room::default(), done: Err(Error::code(crate::error::code::EIO)) });
                s = self.lock();
                s.idle += 1;
                self.ended(&mut s, [end]);
                continue;
            }
            let mut late = s.closed;
            if !late {
                let (g, t) = self.work.wait_timeout(s, IDLE).unwrap_or_else(|e| e.into_inner());
                (s, late) = (g, t.timed_out());
            }
            if late && s.jobs.is_empty() {
                s.idle -= 1;
                s.helpers -= 1;
                return;
            }
        }
    }

    fn settle(&self, until: Option<Instant>) -> usize {
        loop {
            let left = {
                let mut s = self.lock();
                self.help(&mut s);
                s.held - s.done.len()
            };
            let time = until.map(|u| u.saturating_duration_since(Instant::now()));
            if left == 0 || time.is_some_and(|t| t.is_zero()) {
                return left;
            }
            // What the threads do does not ring for this one.
            self.reap(1, Some(time.unwrap_or(IDLE).min(Duration::from_millis(5))), false);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: it is ours and nobody else has it any more. Nothing is under way but the look at the bell, which this call takes back.
        unsafe { libc::syscall(libc::SYS_io_destroy, self.context) };
    }
}

#[cfg(test)]
mod tests;
