// Spec: docs/engine-specs/vhost-user-front.md
//! The outside of a device whose queues are lent (`Request::Lend`): a thread of its own that speaks with the other process.
//!
//! **The other process is not trusted, and neither is it waited for with a lock.** What it may do is to write in the memory of the guest, that it shares; so what matters here is to know when it does not any more:
//!
//! - It says how far a queue got: it has ended with it.
//! - It closes its end of the connection: by the protocol it uses nothing more from then on. This program shuts its own end and waits for that.
//! - If it does neither in its time, `hold` says so, and whoever begins the machine again, moves it or takes the device out must not go on. The device is told `Failed`, and gets no other server until that one has gone.
//!
//! When it goes away with queues, what it had under way is known only if it noted it in the memory that the protocol has for that (`Front::start`): then the next one is given that memory, and goes on from what the guest sees as given back.
//! If it did not, nobody guesses: the device says to its guest that it has to begin again.
use crate::front::{Bells, Front, Room, UnderWay};
use crate::log::{Log, PAGE};
use crate::wire::{Broken, wait};
use oxhive_engine_base::{Answer, Back, Machine, Memory, Outside, Request, Shared, Slot, Tell, Token};
use rustix::event::{EventfdFlags, eventfd};
use std::fs::File;
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// Goes to the other process, or waits for it to come. It is called again after a while if it fails, so it must not take more than a second.
pub type Door = Box<dyn FnMut() -> io::Result<UnixStream> + Send>;
/// Who hears of what happens. Called with no lock.
pub type Told = Box<dyn Fn(&What) + Send + Sync>;
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum What {
    Here,
    Gone(String),
}

pub struct Setup {
    /// How many queues the device has, and how long its configuration is.
    pub queues: u16,
    pub config: u32,
    /// The features that the device was made with: another process that has less cannot take its place.
    pub features: u64,
    pub rooms: Vec<Room>,
    /// How long the other one has for each answer.
    pub time: Duration,
    /// The one that was asked before the device was made.
    pub first: Option<Front>,
}

/// Between one try and the next one, when nobody is there.
const AGAIN: Duration = Duration::from_secs(1);
/// How long a queue has to come back when it is the guest who wants it.
const BACK: Duration = Duration::from_secs(60);
/// The lines of the device, after those of its queues.
const GIVES: u16 = 0;
const CHANGES: u16 = 1;
const CHANGED: u16 = 2;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Work {
    /// The queues that the device lends, until they come back.
    lent: Option<(Token, u64, Arc<[Shared]>)>,
    /// Who wants them back.
    back: Option<Token>,
    writes: Vec<(Token, u32, Box<[u8]>)>,
    held: bool,
    /// How long the queues have to come back when the machine is held.
    limit: Duration,
    log: Option<Arc<Log>>,
    /// Whether the last one that came can say what it writes.
    notes: Option<bool>,
    rooms: Vec<Room>,
    /// These are others than those with which it was started.
    anew: bool,
    /// Somebody else may be writing in the memory of the guest now.
    out: bool,
    /// It was asked to stop and did not.
    late: bool,
    end: bool,
}

/// The device in its machine, and by where it is answered.
type Seat = (Weak<Machine>, Weak<Slot>, Back);

struct Inner {
    work: Mutex<Work>,
    /// Something of `out`, `late` or `anew` changed.
    less: Condvar,
    wake: File,
    bells: Vec<Bells>,
    memory: Mutex<Memory>,
    slot: Mutex<Option<Seat>>,
    told: Told,
    config: u32,
    features: u64,
    time: Duration,
}

/// What lends the queues of one device.
pub struct Lender(Arc<Inner>);

impl Lender {
    /// It is made held. `memory` is that of the machine, and `setup.rooms` those of its parts that can be shared.
    pub fn new(setup: Setup, memory: Memory, door: Door, told: Told) -> io::Result<Lender> {
        let bells = (0..setup.queues).map(|_| Bells::new()).collect::<io::Result<Vec<_>>>()?;
        let work = Work { held: true, notes: setup.first.as_ref().map(Front::notes), rooms: setup.rooms, ..Work::default() };
        let wake = File::from(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        let inner = Arc::new(Inner {
            work: Mutex::new(work),
            less: Condvar::new(),
            wake,
            bells,
            memory: Mutex::new(memory),
            slot: Mutex::new(None),
            told,
            config: setup.config,
            features: setup.features,
            time: setup.time,
        });
        let s = Serving { inner: inner.clone(), door, front: setup.first, token: None, under_way: None, old: None, config: None, next: Instant::now() };
        std::thread::Builder::new().name("lender".into()).spawn(move || s.run())?;
        Ok(Lender(inner))
    }
    pub fn join(&self, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        let inner = self.0.clone();
        machine.set_outside(slot, |back| {
            *lock(&inner.slot) = Some((Arc::downgrade(machine), Arc::downgrade(slot), back));
            Box::new(End(inner.clone()))
        });
    }
    /// The files of the bells of a queue, for a kernel that rings them by itself: that of the guest, and that of who gave something back.
    pub fn bells(&self, queue: u16) -> Option<(BorrowedFd<'_>, BorrowedFd<'_>)> {
        self.0.bells.get(usize::from(queue)).map(|b| (b.rang.as_fd(), b.gave.as_fd()))
    }

    fn change(&self, what: impl FnOnce(&mut Work)) {
        what(&mut lock(&self.0.work));
        self.0.wake();
    }
    /// The processors are stopped: the queues come back, and how far they got is in the state of the device when this ends. An error, with its reason, if somebody may still be writing in the memory of the
    /// guest after `limit`: then the machine must not be moved, nor begin again, nor lose the device or its memory.
    pub fn hold(&self, limit: Duration) -> Result<(), String> {
        self.change(|w| (w.held, w.limit) = (true, limit));
        // Somewhat more than the other one has, to hear that it did not.
        self.settled(limit + AGAIN)
    }
    fn settled(&self, limit: Duration) -> Result<(), String> {
        let w = lock(&self.0.work);
        let (w, _) = self.0.less.wait_timeout_while(w, limit, |w| w.out && !w.late).unwrap_or_else(PoisonError::into_inner);
        if w.out { Err("the process that serves its queues has not finished, and may still write in the memory of the guest".into()) } else { Ok(()) }
    }
    pub fn go(&self) {
        self.change(|w| w.held = false);
    }
    /// The memory of the guest is another one. Those of before that are not there any more are not used from when this ends, with the same error as `hold`.
    pub fn memory(&self, memory: Memory, rooms: Vec<Room>, limit: Duration) -> Result<(), String> {
        *lock(&self.0.memory) = memory;
        self.change(|w| (w.rooms, w.anew, w.limit) = (rooms, true, limit));
        let w = lock(&self.0.work);
        let (w, _) = self.0.less.wait_timeout_while(w, limit + AGAIN, |w| w.anew && !w.late).unwrap_or_else(PoisonError::into_inner);
        if w.anew { Err("the process that serves its queues still has the memory of before".into()) } else { Ok(()) }
    }
    /// From now on the pages that the other one writes are noted, or not any more. It is taken after `Memory::log`. An error if somebody writes and cannot say where: then the machine stays.
    pub fn log(&self, on: bool, limit: Duration) -> Result<(), String> {
        let end = {
            let w = lock(&self.0.work);
            if on && w.notes == Some(false) {
                return Err("the process that serves its queues cannot say which memory it writes".into());
            }
            if w.log.is_some() == on {
                return Ok(());
            }
            w.rooms.iter().map(|r| r.start + r.len).max().unwrap_or(0)
        };
        let log = if on { Some(Arc::new(Log::new(end).map_err(|e| format!("the memory for the pages that are written: {e}"))?)) } else { None };
        self.change(|w| (w.log, w.anew, w.limit) = (log, true, limit));
        let w = lock(&self.0.work);
        let (w, _) = self.0.less.wait_timeout_while(w, limit + AGAIN, |w| w.anew && !w.late).unwrap_or_else(PoisonError::into_inner);
        if w.anew { Err("the process that serves its queues has not begun to note what it writes".into()) } else { Ok(()) }
    }
    /// What it wrote since the last time goes with the rest, in `Memory::changed`. It is called before that one.
    pub fn gather(&self) {
        let memory = lock(&self.0.memory).clone();
        self.0.gather(&lock(&self.0.work), &memory);
    }
    /// Why the machine cannot be moved with this device.
    pub fn stays(&self) -> Option<&'static str> {
        let w = lock(&self.0.work);
        if w.late {
            return Some("the process that serves its queues does not answer");
        }
        (w.notes == Some(false)).then_some("the process that serves its queues cannot say which memory it writes: use one that has VHOST_USER_PROTOCOL_F_LOG_SHMFD")
    }
}
impl Drop for Lender {
    fn drop(&mut self) {
        self.change(|w| w.end = true);
    }
}

impl Inner {
    fn wake(&self) {
        Bells::ring(&self.wake);
    }
    fn gather(&self, w: &Work, memory: &Memory) {
        if let Some(log) = &w.log {
            log.take(|page| {
                if let Ok(lent) = memory.lend(page, PAGE as usize, true) {
                    lent.wrote(0, PAGE as usize);
                }
            });
        }
    }
    fn answer(&self, all: Vec<(Token, Answer)>) {
        let back = lock(&self.slot).as_ref().map(|s| s.2.clone());
        if let Some(back) = back
            && !all.is_empty()
        {
            back.answer_all(all);
        }
    }
    fn message(&self, line: u16, at: u64, data: u64) {
        let there = lock(&self.slot).as_ref().and_then(|s| Some((s.0.upgrade()?, s.1.upgrade()?)));
        if let Some((machine, slot)) = there {
            machine.message(&slot, self.bells.len() as u16 + line, at, data);
        }
    }
}

struct End(Arc<Inner>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut w = lock(&self.0.work);
        match what {
            Request::Lend { queues, .. } if queues.is_empty() => w.back = Some(token),
            Request::Lend { features, queues } => w.lent = Some((token, features, queues)),
            Request::Write { at, bytes } if at < 256 => w.writes.push((token, at as u32, bytes)),
            _ => return Some(Answer::Failed),
        }
        drop(w);
        self.0.wake();
        None
    }
    fn forget(&mut self, token: Token) {
        let mut w = lock(&self.0.work);
        w.lent.take_if(|l| l.0 == token);
        w.back.take_if(|b| *b == token);
        w.writes.retain(|o| o.0 != token);
        drop(w);
        self.0.wake();
    }
    fn tell(&mut self, what: Tell) {
        // A guest can ring without rest: it is a count in a file, and never a list.
        if let Tell::Rang(queue) = what
            && let Some(b) = self.0.bells.get(usize::from(queue))
        {
            Bells::ring(&b.rang);
        }
    }
}

/// What only the thread has.
struct Serving {
    inner: Arc<Inner>,
    door: Door,
    front: Option<Front>,
    /// The request with which it was started.
    token: Option<Token>,
    under_way: Option<UnderWay>,
    /// One that has to go, and has not closed its end yet.
    old: Option<UnixStream>,
    /// The last configuration that it said.
    config: Option<Vec<u8>>,
    /// When the door is tried again.
    next: Instant,
}

/// What there is to do, as it was seen with the lock.
enum Do {
    End,
    Stop(Duration),
    /// It has no queue. Those that were lent come back as they went.
    GiveBack,
    Start(Token, u64, Arc<[Shared]>),
    Write(Token, u32, Box<[u8]>),
    Wait,
}

impl Serving {
    fn runs(&self) -> bool {
        self.token.is_some()
    }
    fn next(&self) -> Do {
        let mut w = lock(&self.inner.work);
        if self.runs() {
            let same = w.lent.as_ref().map(|l| l.0) == self.token;
            if !same || w.held || w.back.is_some() || w.anew || w.end {
                return Do::Stop(if w.held || w.anew { w.limit } else { BACK });
            }
        } else if self.old.is_none() {
            if w.anew {
                w.anew = false;
                self.inner.less.notify_all();
            }
            if w.end {
                return Do::End;
            }
            if w.back.is_some() {
                return Do::GiveBack;
            }
            if let Some((token, features, queues)) = &w.lent
                && !w.held
                && (self.front.is_some() || Instant::now() >= self.next)
            {
                return Do::Start(*token, *features, queues.clone());
            }
        } else if w.end {
            return Do::End;
        }
        if self.front.is_some() && !w.writes.is_empty() {
            let (token, at, bytes) = w.writes.remove(0);
            return Do::Write(token, at, bytes);
        }
        Do::Wait
    }

    fn run(mut self) {
        loop {
            match self.next() {
                Do::End => return,
                Do::Stop(limit) => self.stop(limit),
                Do::GiveBack => {
                    let mut all = Vec::new();
                    {
                        let mut w = lock(&self.inner.work);
                        if let Some((token, _, queues)) = w.lent.take() {
                            all.push((token, Answer::Places(queues.iter().map(|q| q.next).collect())));
                        }
                        all.extend(w.back.take().map(|b| (b, Answer::Done)));
                    }
                    // The guest begins from the beginning: nothing is under way.
                    self.under_way = None;
                    self.inner.answer(all);
                }
                Do::Start(token, features, queues) => self.start(token, features, &queues),
                Do::Write(token, at, bytes) => {
                    let how = self.front.as_mut().map(|f| f.write_config(at, &bytes));
                    self.inner.answer(vec![(token, if matches!(how, Some(Ok(()))) { Answer::Done } else { Answer::Failed })]);
                    if let Some(Err(e @ (Broken::Gone(_) | Broken::Late))) = how {
                        self.lost(&e);
                    }
                }
                Do::Wait => self.wait(),
            }
            self.look_at_config();
        }
    }

    fn wait(&mut self) {
        let waits = {
            let w = lock(&self.inner.work);
            w.lent.is_some() && !w.held && self.front.is_none() && self.old.is_none()
        };
        let until = waits.then(|| self.next.max(Instant::now()));
        let mut files = vec![self.inner.wake.as_fd()];
        let bells = if self.runs() { &self.inner.bells[..] } else { &[] };
        files.extend(bells.iter().map(|b| b.gave.as_fd()));
        let others = files.len();
        if let Some(f) = &self.front {
            let (wire, says) = f.files();
            files.push(wire);
            files.extend(says);
        } else if let Some(old) = &self.old {
            files.push(old.as_fd());
        }
        let Ok(there) = wait(&files, until) else { return std::thread::sleep(Duration::from_millis(10)) };
        if there[0] {
            Bells::hush(&self.inner.wake);
        }
        let gave: Vec<usize> = (0..bells.len()).filter(|n| there[n + 1] && Bells::hush(&bells[*n].gave)).collect();
        for n in gave {
            self.inner.message(GIVES, n as u64, 0);
        }
        if there.get(others + 1) == Some(&true)
            && let Some(f) = &mut self.front
        {
            f.hear();
        }
        if there.get(others) == Some(&true) {
            if self.front.is_some() {
                // Nothing was asked: it has gone, or says what it should not.
                let mut b = [0];
                let how = self.front.as_ref().map(|f| {
                    let _ = f.stream().set_read_timeout(Some(Duration::from_millis(1)));
                    f.stream().read(&mut b)
                });
                match how {
                    Some(Err(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                    Some(Err(e)) => self.lost(&Broken::Gone(e)),
                    Some(Ok(0)) => self.lost(&Broken::Gone(io::ErrorKind::UnexpectedEof.into())),
                    _ => self.lost(&Broken::Wrong("it answered what nobody asked".into())),
                }
            } else {
                self.farewell();
            }
        }
    }
    /// One that had to go: whether it has closed its end.
    fn farewell(&mut self) {
        let Some(old) = &self.old else { return };
        let _ = old.set_read_timeout(Some(Duration::from_millis(1)));
        let gone = match (&mut &*old).read(&mut [0; 512]) {
            Ok(n) => n == 0,
            Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted),
        };
        if gone {
            self.old = None;
            let mut w = lock(&self.inner.work);
            (w.out, w.late) = (false, false);
            self.inner.less.notify_all();
        }
    }

    fn start(&mut self, token: Token, features: u64, queues: &[Shared]) {
        if self.front.is_none() {
            self.next = Instant::now() + AGAIN;
            let Ok(stream) = (self.door)() else { return };
            match Front::new(stream, self.inner.bells.len() as u16, self.inner.time) {
                Ok(f) if self.inner.features & !f.features == 0 => self.front = Some(f),
                Ok(_) => return (self.inner.told)(&What::Gone("it does not offer what the one before it did".into())),
                Err(e) => return (self.inner.told)(&What::Gone(e.to_string())),
            }
            if let Some(f) = &mut self.front {
                // It may have changed while nobody was there.
                f.changed = true;
                lock(&self.inner.work).notes = Some(f.notes());
            }
            (self.inner.told)(&What::Here);
        }
        let Some(f) = &mut self.front else { return };
        let (rooms, log) = {
            let mut w = lock(&self.inner.work);
            if w.held || w.anew {
                return;
            }
            if w.log.is_some() && !f.notes() {
                // It came while the pages are noted, and could write without saying where. It waits until that is over.
                drop(w);
                return std::thread::sleep(Duration::from_millis(50));
            }
            // From here on somebody has the memory of the guest, whatever happens.
            (w.out, w.late) = (true, false);
            (w.rooms.clone(), w.log.clone())
        };
        self.token = Some(token);
        if let Err(e) = f.start(features, queues, &self.inner.bells, &rooms, log.as_deref(), &mut self.under_way) {
            self.lost(&e);
        }
    }

    fn stop(&mut self, limit: Duration) {
        let Some(f) = &mut self.front else { return self.token = None };
        match f.stop(limit) {
            Err(e) => self.lost(&e),
            Ok(places) => {
                let token = self.token.take();
                let mut w = lock(&self.inner.work);
                // What it wrote until now is of this memory.
                self.inner.gather(&w, &lock(&self.inner.memory).clone());
                let lent = w.lent.take_if(|l| Some(l.0) == token);
                drop(w);
                self.inner.answer(lent.into_iter().map(|l| (l.0, Answer::Places(places.clone().into()))).collect());
                // The device has it in its state before anybody is told that it stopped.
                self.settled();
            }
        }
    }
    fn settled(&self) {
        let there = lock(&self.inner.slot).as_ref().and_then(|s| Some((s.0.upgrade()?, s.1.upgrade()?)));
        if let Some((machine, slot)) = there {
            // To go through the device is to wait for what it was told before.
            machine.message(&slot, self.inner.bells.len() as u16 + GIVES, u64::MAX, 0);
        }
        let mut w = lock(&self.inner.work);
        (w.out, w.late) = (false, false);
        self.inner.less.notify_all();
    }

    /// There is nothing more to do with this one.
    fn lost(&mut self, why: &Broken) {
        let (front, token) = (self.front.take(), self.token.take());
        self.next = Instant::now() + AGAIN;
        // It closed its end, so by the protocol it writes no more.
        let gone = matches!(why, Broken::Gone(_));
        // Before it had the first queue nothing was done: the next one begins from the same places. What is wrong may be of the guest, and that would be so with the next one too.
        let had = front.as_ref().is_some_and(Front::runs) || matches!(why, Broken::Wrong(_));
        let mut answers = Vec::new();
        if token.is_some() {
            let memory = lock(&self.inner.memory).clone();
            let mut w = lock(&self.inner.work);
            self.inner.gather(&w, &memory);
            if let Some((token, features, queues)) = w.lent.take_if(|l| had && Some(l.0) == token) {
                // In a queue of one ring what the guest sees does not say how far it got.
                let known = gone && self.under_way.is_some() && features >> 34 & 1 == 0;
                let places: Option<Box<[u32]>> = if known { queues.iter().map(|q| memory.load_u16(q.device + 2).ok().map(u32::from)).collect() } else { None };
                answers.push((token, places.map_or(Answer::Failed, Answer::Places)));
            }
            if gone {
                (w.out, w.late) = (false, false);
            } else {
                w.late = true;
            }
            if !gone && let Some(back) = w.back.take() {
                answers.push((back, Answer::Failed));
            }
        }
        if !gone && let Some(f) = &front {
            let _ = f.stream().shutdown(Shutdown::Write);
            self.old = f.stream().try_clone().ok();
        }
        drop(front);
        self.inner.answer(answers);
        self.inner.less.notify_all();
        (self.inner.told)(&What::Gone(why.to_string()));
    }

    fn look_at_config(&mut self) {
        let Some(f) = self.front.as_mut().filter(|f| f.changed) else { return };
        match f.config(self.inner.config) {
            Err(e) => self.lost(&e),
            Ok(None) => {}
            Ok(Some(new)) => {
                if self.config.as_ref() != Some(&new) {
                    for (n, eight) in new.chunks(8).enumerate() {
                        let mut b = [0; 8];
                        b[..eight.len()].copy_from_slice(eight);
                        self.inner.message(CHANGES, n as u64 * 8, u64::from_le_bytes(b));
                    }
                    let first = self.config.replace(new).is_none();
                    if !first {
                        self.inner.message(CHANGED, 0, 0);
                    }
                }
            }
        }
    }
}
