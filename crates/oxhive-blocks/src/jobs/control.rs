// Spec: docs/engine-specs/JOBS.md
//! What whoever asked for a work says to it while it goes on.

use crate::Error;
use std::sync::{Condvar, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Read,
    Write,
}

/// What to do with a piece that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Fail,
    /// Whoever answers this has waited first, or a drive that always fails takes a whole processor.
    Again,
    /// Go on with the others. The work will fail when it gets to the end.
    Skip,
}

/// Several threads call at once. An engine touches the disks only between `begin` and `end`: where nobody is there, they are quiet.
pub trait Control: Sync {
    /// How much there is to go through.
    fn total(&self, _bytes: u64) {}
    /// Before each piece. It may take as long as it wants: a pause and a limit of speed are here. No: the work stops.
    fn begin(&self) -> bool {
        true
    }
    /// Once for each `begin` that said yes, also after an error.
    fn end(&self) {}
    /// So much more has been gone through. `written`: it was not a place where there was nothing to do, so it counts for the speed.
    fn passed(&self, _bytes: u64, _written: bool) {}
    fn failed(&self, _side: Side, _error: &Error) -> Answer {
        Answer::Fail
    }
    /// What it copies is up to date, and from now on it only follows.
    fn ready(&self) {}
    /// Something for the log.
    fn note(&self, _what: &str) {}
}

/// Nobody stops it, and the first error ends it.
pub struct Free;

impl Control for Free {}

#[derive(Default)]
struct State {
    paused: bool,
    stop: bool,
    under_way: usize,
    total: u64,
    passed: u64,
}

/// Pause, stop and how far it is.
#[derive(Default)]
pub struct Reins {
    state: Mutex<State>,
    changed: Condvar,
}

impl Reins {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// When it returns nothing is under way, and nothing will be until `resume`.
    pub fn pause(&self) {
        let mut s = self.lock();
        s.paused = true;
        while s.under_way > 0 && s.paused {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn resume(&self) {
        self.lock().paused = false;
        self.changed.notify_all();
    }

    /// Also when it is paused. What is under way ends first.
    pub fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }

    /// (gone through, in all).
    pub fn progress(&self) -> (u64, u64) {
        let s = self.lock();
        (s.passed, s.total)
    }
}

impl Control for Reins {
    fn total(&self, bytes: u64) {
        self.lock().total = bytes;
    }

    fn begin(&self) -> bool {
        let mut s = self.lock();
        while s.paused && !s.stop {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if !s.stop {
            s.under_way += 1;
        }
        !s.stop
    }

    fn end(&self) {
        let mut s = self.lock();
        s.under_way -= 1;
        if s.under_way == 0 && s.paused {
            self.changed.notify_all();
        }
    }

    fn passed(&self, bytes: u64, _written: bool) {
        self.lock().passed += bytes;
    }
}
