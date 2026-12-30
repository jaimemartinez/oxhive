// Own
//! The work of the passwords while it goes on. What makes a key from one is made to take long, and a header made to do harm may ask for hours: whoever asked
//! can leave it, is told that it will take long, and the others go on.
//!
//! Of all these works of the program only one goes on at a time, so they never take more than one processor. Every few milliseconds the turn goes to the one
//! that has worked the least, and among equals to the one that came first: a normal disk goes before those that have asked for hours, however many they are.
//! One of each eight goes to the one that has waited the most, so nobody is left for ever if new ones keep coming.
//! Whoever waits for the turn holds nothing that another disk needs.

use super::hash::processor_time;
use crate::{Error, Result};
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

pub const ECANCELED: i32 = 125;
/// For how long one goes on if others wait.
const TURN: Duration = Duration::from_millis(10);
/// How often who waits looks whether to stop.
const WAIT: Duration = Duration::from_millis(50);
/// One turn of so many is of the one that has waited the most.
const OLDEST: u64 = 8;
/// After so many nanoseconds of work its speed is known.
const KNOWN: u64 = 20_000_000;
/// From how much on it is told. A header with its eight passwords of two seconds, each one with its digest, takes 18 in the computer that made it.
const LONG: Duration = Duration::from_secs(20);

type Tell = Box<dyn Fn(Duration) + Send + Sync>;

#[derive(Default)]
struct Asked {
    stop: AtomicBool,
    told: AtomicBool,
    tell: Option<Tell>,
}

/// To leave a long work before it ends, from another thread. None of it goes in a thread that serves a guest. What was stopped gives an error with the code
/// [`ECANCELED`], and no other does.
#[derive(Clone, Default)]
pub struct Stop(Arc<Asked>);

impl fmt::Debug for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_tuple("Stop").field(&self.asked()).finish()
    }
}

impl Stop {
    /// `tell` is called once at the most, if the work will take more than 20 seconds of processor: up to how many, if the password is of the last slot.
    /// It is called by the thread that works, which waits for it.
    pub fn hearing(tell: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Asked { tell: Some(Box::new(tell)), ..Asked::default() }))
    }
    pub fn stop(&self) {
        self.0.stop.store(true, Relaxed);
    }
    fn asked(&self) -> bool {
        self.0.stop.load(Relaxed)
    }
    pub(super) fn check(&self) -> Result<()> {
        if self.asked() { Err(Error::new(ECANCELED, "The work was stopped")) } else { Ok(()) }
    }
}

/// All that one operation has to derive: several slots, and their digests.
#[derive(Clone)]
pub(super) struct Course(Rc<All>);

struct All {
    stop: Stop,
    /// In hashes of the password, up to how many.
    work: u64,
    done: Cell<u64>,
    began: u64,
    /// Whether it is worth being told is known, or nobody hears.
    known: Cell<bool>,
    /// How many turns it has had.
    turns: Cell<u64>,
}

impl Course {
    pub fn new(stop: &Stop, work: u64) -> Self {
        let known = stop.0.tell.is_none() || stop.0.told.load(Relaxed);
        Self(Rc::new(All { stop: stop.clone(), work, done: Cell::new(0), began: processor_time(), known: Cell::new(known), turns: Cell::new(0) }))
    }

    /// Waits for the turn.
    pub fn begin(&self) -> Result<Going> {
        Ok(Going { course: self.clone(), turn: Some(Turn::take(self.0.turns.get(), &self.0.stop)?) })
    }

    /// Without a turn, for what is short.
    pub fn alone() -> Going {
        Going { course: Self::new(&Stop::default(), 0), turn: None }
    }
}

/// One that has the turn.
pub(super) struct Going {
    course: Course,
    turn: Option<Turn>,
}

impl Going {
    /// To be called now and then, after `done` more hashes.
    pub fn look(&self, done: u32) -> Result<()> {
        let all = &*self.course.0;
        all.stop.check()?;
        all.done.set(all.done.get() + u64::from(done));
        if !all.known.get() {
            let took = processor_time().saturating_sub(all.began);
            if took >= KNOWN {
                all.known.set(true);
                let whole = u128::from(took) * u128::from(all.work) / u128::from(all.done.get().max(1));
                let whole = Duration::from_nanos(whole.min(u128::from(u64::MAX)) as u64);
                if whole >= LONG && !all.stop.0.told.swap(true, Relaxed) && let Some(tell) = &all.stop.0.tell {
                    tell(whole);
                }
            }
        }
        if let Some(t) = &self.turn
            && t.pass(&all.stop)?
        {
            all.turns.set(all.turns.get() + 1);
        }
        Ok(())
    }
}

struct Place {
    number: u64,
    turns: u64,
    /// The turn of the line in which it came, or worked for the last time.
    last: u64,
}

/// Those that want to work, in the order in which they came.
struct Line {
    all: Vec<Place>,
    /// The one that works.
    now: Option<u64>,
    /// How many turns there have been.
    count: u64,
}

static LINE: Mutex<Line> = Mutex::new(Line { all: Vec::new(), now: None, count: 0 });
static MOVED: Condvar = Condvar::new();

fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Line {
    fn another(&mut self) {
        self.count += 1;
        let (count, waited) = (self.count, self.count.is_multiple_of(OLDEST));
        let next = self.all.iter_mut().min_by_key(|p| if waited { p.last } else { p.turns });
        self.now = next.map(|p| {
            p.last = count;
            p.number
        });
        MOVED.notify_all();
    }
}

struct Turn {
    number: u64,
    since: Cell<Instant>,
}

impl Turn {
    fn take(turns: u64, stop: &Stop) -> Result<Self> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let turn = Self { number: NUMBER.fetch_add(1, Relaxed), since: Cell::new(Instant::now()) };
        let mut l = line();
        let last = l.count;
        l.all.push(Place { number: turn.number, turns, last });
        if l.now.is_none() {
            l.another();
        }
        turn.wait(l, stop)?;
        Ok(turn)
    }

    fn wait(&self, mut l: MutexGuard<Line>, stop: &Stop) -> Result<()> {
        while l.now != Some(self.number) {
            if let Err(e) = stop.check() {
                // What drops this one takes the lock.
                drop(l);
                return Err(e);
            }
            l = MOVED.wait_timeout(l, WAIT).unwrap_or_else(PoisonError::into_inner).0;
        }
        drop(l);
        self.since.set(Instant::now());
        stop.check()
    }

    /// Once this one has had its time, whoever has had less goes on. Whether it was so.
    fn pass(&self, stop: &Stop) -> Result<bool> {
        if self.since.get().elapsed() < TURN {
            return Ok(false);
        }
        let mut l = line();
        if let Some(p) = l.all.iter_mut().find(|p| p.number == self.number) {
            p.turns += 1;
        }
        if l.all.len() > 1 {
            l.another();
        }
        self.wait(l, stop).map(|()| true)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut l = line();
        l.all.retain(|p| p.number != self.number);
        if l.now == Some(self.number) {
            l.another();
        }
    }
}

/// Only one changes the passwords of a disk at a time, and the next one begins with what it left. Whoever waits can leave it.
pub(super) fn one_by_one<'a>(who: &'a Mutex<()>, stop: &Stop) -> Result<MutexGuard<'a, ()>> {
    loop {
        stop.check()?;
        match who.try_lock() {
            Ok(one) => return Ok(one),
            Err(TryLockError::Poisoned(one)) => return Ok(one.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(TURN),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_waits_for_the_turn_can_leave() {
        let never = Stop::default();
        let first = Turn::take(0, &never).unwrap();
        let stop = Stop::default();
        std::thread::scope(|s| {
            let second = s.spawn(|| Turn::take(0, &stop).map(drop).unwrap_err().code);
            while line().all.len() < 2 {
                std::thread::yield_now();
            }
            assert!(!second.is_finished());
            stop.stop();
            assert_eq!(second.join().unwrap(), ECANCELED);
        });
        // It was this one's all the time, and the next one gets it.
        assert_eq!(line().now, Some(first.number));
        drop(first);
        drop(Turn::take(0, &never).unwrap());
    }

    /// In each turn a new one comes, that has not worked yet, and goes when it has: the old ones work all the same, one after another.
    #[test]
    fn nobody_waits_for_ever() {
        const OLD: u64 = 5;
        let mut l = Line { all: (0..OLD).map(|number| Place { number, turns: 1_000_000, last: 0 }).collect(), now: None, count: 0 };
        let mut had = [0; OLD as usize];
        for number in OLD..OLD + 8 * OLD * 10 {
            let last = l.count;
            l.all.push(Place { number, turns: 0, last });
            l.another();
            match l.now.unwrap() {
                old @ 0..OLD => had[old as usize] += 1,
                new => l.all.retain(|p| p.number != new),
            }
        }
        assert!(had.iter().all(|&n| n >= 9), "{had:?}");
    }

    #[test]
    fn one_at_a_time_and_all_in_the_end() {
        let (never, most, now) = (Stop::default(), AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let turn = Turn::take(0, &never).unwrap();
                    let mut passed = 0;
                    while passed < 5 {
                        most.fetch_max(now.fetch_add(1, Relaxed) + 1, Relaxed);
                        std::thread::sleep(Duration::from_millis(1));
                        now.fetch_sub(1, Relaxed);
                        passed += u32::from(turn.pass(&never).unwrap());
                    }
                });
            }
        });
        assert_eq!(most.into_inner(), 1);
    }
}
