// Own
//! The clock of a machine, and what is due on it.
use crate::lock;
use crate::words::{Ns, Refused};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// What the date goes with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dates {
    /// It is that of the node, also when somebody changes it.
    Node,
    /// It goes with this clock and stops with it. It was this when the clock was at 0.
    Machine(Ns),
    /// It is this now, and goes on evenly also while the machine is stopped, whatever happens to the date of the node.
    ///
    /// It is not in the state: who moves a machine to another node says it again there, with the date that it had plus what the move took. If nobody says it, it is as `Node`.
    Steady(Ns),
}

pub struct Clock {
    /// Stopped: the time, twice. Running: what has to be added to `begun`, twice, and one more.
    word: AtomicU64,
    begun: Instant,
    /// Only a test moves it.
    held: bool,
    dates: Mutex<Dates>,
    due: Mutex<Due>,
    bell: Condvar,
}

#[derive(Default)]
struct Due {
    /// When each device wants to be called, by its number. It may be too early, never too late.
    at: Vec<Ns>,
    /// Until when whoever waits is asleep.
    asleep: Option<Ns>,
    ended: bool,
}

impl Due {
    fn first(&self) -> Option<(Ns, u32)> {
        self.at.iter().enumerate().filter(|(_, at)| **at != Ns::NEVER).map(|(id, at)| (*at, id as u32)).min()
    }
}

impl Clock {
    /// It begins at 0 and stopped. If it is held, only `Machine::step` and `Machine::set_time` move it.
    pub fn new(held: bool) -> Clock {
        Clock { word: AtomicU64::new(0), begun: Instant::now(), held, dates: Mutex::new(Dates::Node), due: Mutex::default(), bell: Condvar::new() }
    }

    #[inline]
    pub fn now(&self) -> Ns {
        match self.word.load(Ordering::Acquire) {
            stopped if stopped & 1 == 0 => Ns(stopped >> 1),
            running => Ns(self.begun.elapsed().as_nanos() as u64).plus(running as i64 >> 1),
        }
    }
    pub fn runs(&self) -> bool {
        self.word.load(Ordering::Acquire) & 1 == 1
    }
    pub fn is_held(&self) -> bool {
        self.held
    }
    pub fn start(&self) {
        let _turn = lock(&self.due);
        if !self.held && !self.runs() {
            let add = self.now().0 as i64 - self.begun.elapsed().as_nanos() as i64;
            self.word.store((add << 1 | 1) as u64, Ordering::Release);
            self.bell.notify_all();
        }
    }
    pub fn stop(&self) {
        let _turn = lock(&self.due);
        if self.runs() {
            self.word.store(self.now().0 << 1, Ordering::Release);
            self.bell.notify_all();
        }
    }
    /// Of a clock that does not run: another time, also an earlier one, for a machine that is put back.
    pub fn set(&self, to: Ns) -> Result<(), Refused> {
        let _turn = lock(&self.due);
        if self.runs() {
            return Err(Refused::new("the clock runs"));
        }
        if to.0 >> 62 != 0 {
            return Err(Refused::new("that is after more than a hundred years"));
        }
        self.word.store(to.0 << 1, Ordering::Release);
        Ok(())
    }

    /// It begins with `Dates::Node`. One that a test holds is moved only by the test, and its `Dates::Steady` too.
    pub fn set_dates(&self, dates: Dates) {
        *lock(&self.dates) = match dates {
            Dates::Steady(at) => Dates::Steady(Ns(at.0.saturating_sub(self.steady()))),
            other => other,
        };
    }
    /// Nanoseconds since some moment, that go on also when it is stopped.
    fn steady(&self) -> u64 {
        if self.held { self.now().0 } else { self.begun.elapsed().as_nanos() as u64 }
    }
    /// The date, since 1970.
    pub fn date(&self) -> Ns {
        let dates = *lock(&self.dates);
        match dates {
            Dates::Node => Ns(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)),
            Dates::Machine(at) => at.after(self.now().0),
            Dates::Steady(at) => at.after(self.steady()),
        }
    }

    /// From now on that device wants to be called at `at`.
    pub(crate) fn wake(&self, id: u32, at: Ns) {
        let mut due = lock(&self.due);
        let id = id as usize;
        if due.at.len() <= id {
            if at == Ns::NEVER {
                return;
            }
            due.at.resize(id + 1, Ns::NEVER);
        }
        due.at[id] = at;
        if due.asleep.is_some_and(|until| at < until) {
            self.bell.notify_all();
        }
    }

    pub(crate) fn first(&self) -> Option<(Ns, u32)> {
        lock(&self.due).first()
    }

    /// Sleeps until something is due, and says whose it is. `None` when it is the end.
    pub(crate) fn wait(&self) -> Option<u32> {
        let mut due = lock(&self.due);
        loop {
            if due.ended {
                return None;
            }
            let first = due.first().filter(|_| self.runs());
            let now = self.now();
            due.asleep = Some(first.map_or(Ns::NEVER, |(at, _)| at));
            due = match first {
                Some((at, id)) if at <= now => {
                    due.asleep = None;
                    // It says again when, once it has been called.
                    due.at[id as usize] = Ns::NEVER;
                    return Some(id);
                }
                Some((at, _)) => self.bell.wait_timeout(due, Duration::from_nanos(at.since(now))).map_or_else(|e| e.into_inner().0, |r| r.0),
                None => self.bell.wait(due).unwrap_or_else(|e| e.into_inner()),
            };
            due.asleep = None;
        }
    }
    pub(crate) fn end(&self) {
        lock(&self.due).ended = true;
        self.bell.notify_all();
    }
}

impl Ns {
    fn plus(self, more: i64) -> Ns {
        Ns(self.0.saturating_add_signed(more))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stops_and_goes_on_where_it_was() {
        let c = Clock::new(false);
        assert_eq!(c.now(), Ns(0));
        c.start();
        std::thread::sleep(Duration::from_millis(3));
        c.stop();
        let stopped = c.now();
        assert!(stopped.0 >= 3_000_000);
        std::thread::sleep(Duration::from_millis(3));
        assert_eq!(c.now(), stopped);
        c.set(Ns(5)).unwrap();
        c.start();
        assert!(c.now() >= Ns(5) && c.now() < Ns(Ns::SECOND * 5));
        assert!(c.set(Ns(1)).is_err());
        let held = Clock::new(true);
        held.start();
        assert!(!held.runs());
        assert!(held.date() > Ns(Ns::SECOND));
        held.set(Ns(5)).unwrap();
        held.set_dates(Dates::Machine(Ns(100)));
        assert_eq!(held.date(), Ns(105));
        held.set_dates(Dates::Steady(Ns(100)));
        assert_eq!(held.date(), Ns(100));
        held.set(Ns(8)).unwrap();
        assert_eq!(held.date(), Ns(103));
    }

    #[test]
    fn a_steady_date_goes_on_while_it_is_stopped() {
        let c = Clock::new(false);
        let from = Ns(1000 * Ns::SECOND);
        c.set_dates(Dates::Steady(from));
        std::thread::sleep(Duration::from_millis(3));
        let stopped = c.date();
        assert!(stopped.since(from) >= 3_000_000 && stopped.since(from) < 500 * Ns::SECOND);
        c.start();
        std::thread::sleep(Duration::from_millis(3));
        assert!(c.date().since(stopped) >= 3_000_000);
        c.stop();
        c.set_dates(Dates::Machine(from));
        let of_machine = c.date();
        std::thread::sleep(Duration::from_millis(3));
        assert_eq!(c.date(), of_machine);
    }
}
