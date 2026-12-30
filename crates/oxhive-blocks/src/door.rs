// Own
//! Who goes in to use a disk, and how all of them are waited for when the disk goes to another computer.

use crate::error::code::ETIMEDOUT;
use crate::{Error, Result};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// The steps of letting go of a disk. After an error of the first one, or if something else fails before the last, whoever asked says `Back`.
#[derive(Clone, Copy, Debug)]
pub enum Leave {
    /// Nobody new comes in, and those that are in end. It is an error if that takes longer. Only the disk that is asked, and not what is below: that may have
    /// others over it, whose requests end only if it still answers.
    Shut(Instant),
    /// The same, and all is on the drive, also what is below. Only when all that is over it is shut.
    Wait(Instant),
    /// All goes on as before, also what is below.
    Back,
    /// Another one may have it. Only after `Wait`, for whatever may be in use.
    Go,
}

/// What is said to whoever uses an image that was let go of.
pub(crate) fn gone() -> Error {
    Error::new(crate::error::code::EPERM, "The image was let go of, and another one may have it")
}

const SHUT: u64 = 1 << 63;
const GONE: u64 = 1 << 62;
const COUNT: u64 = GONE - 1;

/// Each request goes in and out. While it is shut they wait outside, until it is open again or nobody can use the disk any more.
#[derive(Debug, Default)]
pub struct Door {
    state: AtomicU64,
    lock: Mutex<()>,
    changed: Condvar,
}

/// A request that is in. It goes out when this is dropped.
#[derive(Debug)]
pub struct In<'a>(&'a Door);

impl Drop for In<'_> {
    fn drop(&mut self) {
        self.0.end(1);
    }
}

impl Door {
    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Who is in already does not come in again: if it were shut in between, each would wait for the other.
    pub fn enter(&self) -> Result<In<'_>> {
        self.begin(1)?;
        Ok(In(self))
    }

    /// The same for `n` requests that end somewhere else, each one with [`Self::end`].
    pub fn begin(&self, n: u64) -> Result<()> {
        while self.state.fetch_add(n, AcqRel) & (SHUT | GONE) != 0 {
            self.end(n);
            let mut g = self.lock();
            loop {
                let s = self.state.load(Acquire);
                if s & GONE != 0 {
                    return Err(gone());
                }
                if s & SHUT == 0 {
                    break;
                }
                g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
        Ok(())
    }

    pub fn end(&self, n: u64) {
        let s = self.state.fetch_sub(n, AcqRel);
        if s & SHUT != 0 && s & COUNT == n {
            // Whoever waits looks at it with this locked.
            drop(self.lock());
            self.changed.notify_all();
        }
    }

    /// It stays shut also after an error, until somebody opens it.
    pub fn shut(&self, until: Instant) -> Result<()> {
        self.state.fetch_or(SHUT, AcqRel);
        let mut g = self.lock();
        while self.state.load(Acquire) & COUNT != 0 {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::new(ETIMEDOUT, "A request to the disk did not end in time"));
            }
            g = self.changed.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        Ok(())
    }

    pub fn is_gone(&self) -> bool {
        self.state.load(Acquire) & GONE != 0
    }

    /// Unless nobody can use it any more.
    pub fn open(&self) {
        let _g = self.lock();
        if self.state.load(Acquire) & GONE == 0 {
            self.state.fetch_and(!SHUT, AcqRel);
        }
        self.changed.notify_all();
    }

    /// For ever.
    pub fn leave(&self) {
        let _g = self.lock();
        self.state.fetch_or(SHUT | GONE, AcqRel);
        self.changed.notify_all();
    }

    /// What a disk without anything to keep does for each step.
    pub fn step(&self, how: Leave) -> Result<()> {
        match how {
            Leave::Shut(until) | Leave::Wait(until) => return self.shut(until),
            Leave::Back => self.open(),
            Leave::Go => self.leave(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn who_is_in_is_waited_for_and_who_comes_waits() {
        let d = Door::default();
        let soon = || Instant::now() + Duration::from_millis(50);
        let long = || Instant::now() + Duration::from_secs(60);
        let one = d.enter().unwrap();
        d.begin(2).unwrap();
        assert_eq!(d.shut(soon()).unwrap_err().code, ETIMEDOUT);
        std::thread::scope(|s| {
            // It came while it was shut, and goes in when it is open again.
            let late = s.spawn(|| d.enter().map(drop));
            std::thread::sleep(Duration::from_millis(50));
            assert!(!late.is_finished());
            d.open();
            late.join().unwrap().unwrap();
            let all = s.spawn(|| d.shut(long()));
            drop(one);
            d.end(1);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!all.is_finished());
            d.end(1);
            all.join().unwrap().unwrap();
            let late = s.spawn(|| d.enter().map(drop));
            std::thread::sleep(Duration::from_millis(50));
            d.leave();
            assert_eq!(late.join().unwrap().unwrap_err().code, gone().code);
        });
        d.open();
        assert!(d.enter().is_err());
        d.shut(soon()).unwrap();
    }

    /// Nobody is in while it is shut, however many come and go.
    #[test]
    fn many_at_once() {
        let (d, inside, stop) = (Door::default(), AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while stop.load(Relaxed) == 0 {
                        let _in = d.enter().unwrap();
                        inside.fetch_add(1, SeqCst);
                        inside.fetch_sub(1, SeqCst);
                    }
                });
            }
            for _ in 0..2000 {
                d.shut(Instant::now() + Duration::from_secs(60)).unwrap();
                for _ in 0..20 {
                    assert_eq!(inside.load(SeqCst), 0);
                }
                d.open();
            }
            stop.store(1, Relaxed);
        });
    }
}
