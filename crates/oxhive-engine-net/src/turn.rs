// Own
//! The thread that waits for all the far ends of a program. It sleeps while nothing comes, and there is none until somebody makes one.
use crate::net::Net;
use oxhive_engine_base::{Answer, Back, Refused, Token};
use rustix::event::epoll::{self, CreateFlags, Event, EventData, EventFlags};
use rustix::event::{EventfdFlags, Timespec, eventfd};
use std::cell::Cell;
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many times a device may read straight in one turn, before the rest have theirs.
const STRAIGHT: u32 = 16;
thread_local! {
    static LEFT: Cell<u32> = const { Cell::new(0) };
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

pub(crate) struct Shared {
    epoll: OwnedFd,
    bell: OwnedFd,
    ended: AtomicBool,
    nets: Mutex<Vec<Weak<Net>>>,
    later: Mutex<Answers>,
    /// When a far end is to be called again.
    calls: Mutex<Vec<(Instant, u32, u32)>>,
}

pub struct Turn {
    pub(crate) shared: Arc<Shared>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        // It may be that thread itself who lets go last, so nobody waits for it.
        self.shared.ended.store(true, Ordering::Release);
        self.shared.ring();
    }
}

impl Turn {
    pub fn new() -> Result<Arc<Turn>, Refused> {
        let bad = |e: io::Error| Refused::new(format!("the thread of the network: {e}"));
        let epoll = epoll::create(CreateFlags::CLOEXEC).map_err(|e| bad(e.into()))?;
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| bad(e.into()))?;
        epoll::add(&epoll, &bell, EventData::new_u64(BELL), EventFlags::IN).map_err(|e| bad(e.into()))?;
        let shared = Arc::new(Shared { epoll, bell, ended: AtomicBool::new(false), nets: Mutex::default(), later: Mutex::default(), calls: Mutex::default() });
        let mine = shared.clone();
        std::thread::Builder::new().name("net".into()).spawn(move || mine.run()).map_err(bad)?;
        Ok(Arc::new(Turn { shared }))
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
    pub fn call(&self, net: u32, port: usize, after: Duration) {
        lock(&self.calls).push((Instant::now() + after, net, port as u32));
        self.ring();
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
        let mut events: Vec<Event> = Vec::with_capacity(64);
        while !self.ended.load(Ordering::Acquire) {
            for (net, port) in self.due() {
                if let Some(n) = self.net(net) {
                    tell(n.again(port as usize));
                }
            }
            let wait = self.next().map(|d| Timespec { tv_sec: d.as_secs() as i64, tv_nsec: d.subsec_nanos().into() });
            events.clear();
            match epoll::wait(&self.epoll, rustix::buffer::spare_capacity(&mut events), wait.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                // Nothing else can happen with a file that is ours; without this it would go around for ever.
                Err(_) => return,
            }
            for e in &events {
                let (data, flags) = (e.data.u64(), e.flags);
                if data == BELL {
                    let _ = rustix::io::read(&self.bell, &mut [0; 8]);
                    let all = std::mem::take(&mut *lock(&self.later));
                    tell(all);
                } else if let Some(n) = self.net((data >> 32) as u32) {
                    let bad = flags.intersects(EventFlags::ERR | EventFlags::HUP);
                    tell(n.event(data as u32 as usize, flags.contains(EventFlags::IN), flags.contains(EventFlags::OUT), bad));
                }
            }
        }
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
