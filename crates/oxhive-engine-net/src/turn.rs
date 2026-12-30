// Own
//! The thread that waits for all the far ends of a program. It sleeps while nothing comes, and there is none until somebody makes one.
use crate::net::Net;
use oxhive_engine_base::{Answer, Back, Refused, Token};
use rustix::event::epoll::{self, CreateFlags, Event, EventData, EventFlags};
use rustix::event::{EventfdFlags, Timespec, eventfd};
use std::cell::Cell;
use std::fs::File;
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many times a device may read straight in one turn, before the rest have theirs.
const STRAIGHT: u32 = 16;
thread_local! {
    static LEFT: Cell<u32> = const { Cell::new(0) };
    static THREAD: Cell<bool> = const { Cell::new(false) };
    static SEEN: Cell<Vec<Event>> = const { Cell::new(Vec::new()) };
}
/// Whether whoever calls is that thread, which no processor waits for.
pub(crate) fn is_thread() -> bool {
    THREAD.get()
}
/// Whether whoever calls is this thread and may still read for itself.
pub(crate) fn straight() -> bool {
    LEFT.with(|n| match n.get().checked_sub(1) {
        Some(less) => {
            n.set(less);
            true
        }
        None => false,
    })
}

/// What has to be told to devices once no lock is held.
pub(crate) type Answers = Vec<(Back, Vec<(Token, Answer)>)>;

const BELL: u64 = u64::MAX;
/// How many files are looked at in one turn.
const EVENTS: usize = 64;

pub(crate) struct Shared {
    epoll: OwnedFd,
    bell: OwnedFd,
    ended: AtomicBool,
    nets: Mutex<Vec<Weak<Net>>>,
    later: Mutex<Answers>,
    /// The nets with packets that cards left for this thread.
    soon: Mutex<Vec<u32>>,
    /// When a far end is to be called again.
    calls: Mutex<Vec<(Instant, u32, u32)>>,
    whose: Mutex<Whose>,
    changed: Condvar,
}

/// Who does what there is to do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    Ours,
    /// Another thread wants it, and ours may still be in the middle of something.
    Asked,
    Theirs,
}

/// A file that says when there is something to do, and how to do it, holding no lock. It says whether there was anything, and may be called when the file says nothing.
pub type Ends = (File, Box<dyn Fn() -> bool + Send + Sync>);

/// While it lives another thread does the work of ours.
struct Served(Arc<Shared>);
impl Drop for Served {
    fn drop(&mut self) {
        *lock(&self.0.whose) = Whose::Ours;
        self.0.changed.notify_all();
    }
}

pub struct Turn {
    pub(crate) shared: Arc<Shared>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        // It may be that thread itself who lets go last, so nobody waits for it.
        self.shared.ended.store(true, Ordering::Release);
        self.shared.ring();
        self.shared.poke();
    }
}

impl Turn {
    pub fn new() -> Result<Arc<Turn>, Refused> {
        let bad = |e: io::Error| Refused::new(format!("the thread of the network: {e}"));
        let epoll = epoll::create(CreateFlags::CLOEXEC).map_err(|e| bad(e.into()))?;
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| bad(e.into()))?;
        epoll::add(&epoll, &bell, EventData::new_u64(BELL), EventFlags::IN).map_err(|e| bad(e.into()))?;
        let shared = Arc::new(Shared { epoll, bell, ended: AtomicBool::new(false), nets: Mutex::default(), later: Mutex::default(), soon: Mutex::default(), calls: Mutex::default(), whose: Mutex::new(Whose::Ours), changed: Condvar::new() });
        let mine = shared.clone();
        std::thread::Builder::new().name("net".into()).spawn(move || mine.run()).map_err(bad)?;
        Ok(Arc::new(Turn { shared }))
    }
    /// For a thread that already does something else for the only card of these nets, such as hearing its guest: from here on it does this too, until it lets go of what it is given. So what comes and what goes are of one
    /// thread: it is still awake when the guest answers, and two do not wait for each other at the same device. `None` if another one has it.
    pub fn lend(&self) -> Option<Ends> {
        let s = &self.shared;
        let file = File::from(s.epoll.try_clone().ok()?);
        let mut whose = lock(&s.whose);
        if *whose != Whose::Ours {
            return None;
        }
        *whose = Whose::Asked;
        s.ring();
        // Two at once would give the packets in another order.
        while *whose == Whose::Asked {
            whose = s.changed.wait(whose).unwrap_or_else(PoisonError::into_inner);
        }
        drop(whose);
        let served = Served(s.clone());
        let does = move || {
            THREAD.set(true);
            // The room for them is of the thread: they cannot go from one to another.
            let mut events = SEEN.take();
            events.clear();
            events.reserve(EVENTS);
            let any = served.0.step(&mut events, Some(Duration::ZERO)).unwrap_or(false);
            SEEN.set(events);
            any
        };
        Some((file, Box::new(does)))
    }
}

impl Shared {
    fn ring(&self) {
        // It only fails when the bell is already ringing.
        let _ = rustix::io::write(&self.bell, &1u64.to_ne_bytes());
    }
    /// Its number, by which its events come.
    pub fn enter(&self, net: Weak<Net>) -> u32 {
        let mut nets = lock(&self.nets);
        if let Some(n) = nets.iter().position(|w| w.strong_count() == 0) {
            nets[n] = net;
            return n as u32;
        }
        nets.push(net);
        nets.len() as u32 - 1
    }
    /// Has that thread tell these, for whoever holds the lock of a device.
    pub fn later(&self, answers: Answers) {
        if !answers.is_empty() {
            lock(&self.later).extend(answers);
            self.ring();
        }
    }
    /// Has it send what the cards of a net left.
    pub fn soon(&self, net: u32) {
        lock(&self.soon).push(net);
        self.ring();
    }
    pub fn call(&self, net: u32, port: usize, after: Duration) {
        lock(&self.calls).push((Instant::now() + after, net, port as u32));
        self.ring();
        self.poke();
    }

    /// What is waited for of a file: reading, writing. `was` is what it was before, `None` if it was not there.
    pub fn watch(&self, net: u32, port: usize, fd: BorrowedFd<'_>, was: Option<(bool, bool)>, now: (bool, bool)) -> io::Result<()> {
        let data = EventData::new_u64(u64::from(net) << 32 | port as u64);
        let mut flags = EventFlags::empty();
        flags.set(EventFlags::IN, now.0);
        flags.set(EventFlags::OUT, now.1);
        if was.is_some() { epoll::modify(&self.epoll, fd, data, flags) } else { epoll::add(&self.epoll, fd, data, flags) }?;
        Ok(())
    }
    pub fn unwatch(&self, fd: BorrowedFd<'_>) {
        // It may have gone by itself, when its file was closed.
        let _ = epoll::delete(&self.epoll, fd);
    }

    fn net(&self, n: u32) -> Option<Arc<Net>> {
        lock(&self.nets).get(n as usize)?.upgrade()
    }
    /// Those whose time came.
    fn due(&self) -> Vec<(u32, u32)> {
        let mut calls = lock(&self.calls);
        let now = Instant::now();
        let mut out = Vec::new();
        calls.retain(|(at, net, port)| {
            let due = *at <= now;
            if due {
                out.push((*net, *port));
            }
            !due
        });
        out
    }

    fn run(&self) {
        THREAD.set(true);
        let mut events = Vec::with_capacity(EVENTS);
        while !self.ended.load(Ordering::Acquire) {
            if self.is_ours() && self.step(&mut events, None).is_none() {
                return;
            }
        }
    }
    /// Whether our thread is to work. If it is not, it has waited until something changed, or until another one has to be told that the time of a call came: the file says nothing of time.
    fn is_ours(&self) -> bool {
        let mut whose = lock(&self.whose);
        if *whose == Whose::Ours {
            return true;
        }
        if *whose == Whose::Asked {
            *whose = Whose::Theirs;
            self.changed.notify_all();
        }
        if self.ended.load(Ordering::Acquire) {
            return false;
        }
        match self.next() {
            None => drop(self.changed.wait(whose)),
            Some(d) => {
                // Not at once again, while that one gets to it.
                let (whose, waited) = self.changed.wait_timeout(whose, d.max(Duration::from_millis(1))).unwrap_or_else(PoisonError::into_inner);
                drop(whose);
                if waited.timed_out() {
                    self.ring();
                }
            }
        }
        false
    }
    fn poke(&self) {
        let _whose = lock(&self.whose);
        self.changed.notify_all();
    }
    /// What there is to do now, or after having waited so long at most: whether there was anything. `None` if it can never do anything.
    fn step(&self, events: &mut Vec<Event>, most: Option<Duration>) -> Option<bool> {
        let due = self.due();
        let mut any = !due.is_empty();
        for (net, port) in due {
            if let Some(n) = self.net(net) {
                tell(n.again(port as usize));
            }
        }
        let wait = most.or_else(|| self.next()).map(|d| Timespec { tv_sec: d.as_secs() as i64, tv_nsec: d.subsec_nanos().into() });
        events.clear();
        match epoll::wait(&self.epoll, rustix::buffer::spare_capacity(events), wait.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            // Nothing else can happen with a file that is ours; without this it would go around for ever.
            Err(_) => return None,
        }
        any |= !events.is_empty();
        for e in events.iter() {
            let (data, flags) = (e.data.u64(), e.flags);
            if data == BELL {
                let _ = rustix::io::read(&self.bell, &mut [0; 8]);
                let all = std::mem::take(&mut *lock(&self.later));
                tell(all);
                let nets = std::mem::take(&mut *lock(&self.soon));
                for n in nets.into_iter().filter_map(|n| self.net(n)) {
                    tell(n.send_soon());
                }
            } else if let Some(n) = self.net((data >> 32) as u32) {
                let bad = flags.intersects(EventFlags::ERR | EventFlags::HUP);
                tell(n.event(data as u32 as usize, flags.contains(EventFlags::IN), flags.contains(EventFlags::OUT), bad));
            }
        }
        Some(any)
    }
    /// How long until the next one.
    fn next(&self) -> Option<Duration> {
        let now = Instant::now();
        lock(&self.calls).iter().map(|c| c.0.saturating_duration_since(now)).min()
    }
}

fn tell(answers: Answers) {
    for (back, all) in answers {
        LEFT.set(STRAIGHT);
        back.answer_all(all);
        LEFT.set(0);
    }
}
