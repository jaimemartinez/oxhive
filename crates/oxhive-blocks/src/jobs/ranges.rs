// Own
//! Who is where in a disk: some places alone, and others together.

use std::sync::{Condvar, Mutex, MutexGuard};

#[derive(Clone, Copy)]
struct Stay {
    ticket: u64,
    at: u64,
    end: u64,
    alone: bool,
}

#[derive(Default)]
struct State {
    last: u64,
    /// In the order in which they came. Each one waits only for those before it, so nobody waits for ever and there is no circle.
    stays: Vec<Stay>,
    #[cfg(test)]
    open: bool,
}

/// Nobody may ask for a second stay while having one.
#[derive(Default)]
pub(super) struct Ranges {
    state: Mutex<State>,
    left: Condvar,
}

pub(super) struct Guard<'a> {
    ranges: &'a Ranges,
    ticket: u64,
}

impl State {
    fn before(&self, stay: Stay) -> bool {
        #[cfg(test)]
        if self.open {
            return false;
        }
        self.stays.iter().any(|s| s.ticket < stay.ticket && s.at < stay.end && stay.at < s.end && (s.alone || stay.alone))
    }
}

impl Ranges {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `unit`: the places are whole pieces of this size.
    fn enter(&self, at: u64, len: u64, unit: u64, alone: bool) -> Guard<'_> {
        let mut s = self.lock();
        s.last += 1;
        let stay = Stay { ticket: s.last, at: at - at % unit, end: (at + len).next_multiple_of(unit), alone };
        s.stays.push(stay);
        while s.before(stay) {
            s = self.left.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        Guard { ranges: self, ticket: stay.ticket }
    }

    pub fn alone(&self, at: u64, len: u64, unit: u64) -> Guard<'_> {
        self.enter(at, len, unit, true)
    }

    pub fn together(&self, at: u64, len: u64, unit: u64) -> Guard<'_> {
        self.enter(at, len, unit, false)
    }

    /// Whether `together` would wait now. For the tests of one thread.
    #[cfg(test)]
    pub fn would_wait(&self, at: u64, len: u64, unit: u64) -> bool {
        self.lock().before(Stay { ticket: u64::MAX, at: at - at % unit, end: (at + len).next_multiple_of(unit), alone: false })
    }

    /// From now on nobody waits: a fault that has to be found.
    #[cfg(test)]
    pub fn leave_open(&self) {
        self.lock().open = true;
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let mut s = self.ranges.lock();
        s.stays.retain(|s| s.ticket != self.ticket);
        // Nobody can be waiting for the last one.
        if !s.stays.is_empty() {
            self.ranges.left.notify_all();
        }
    }
}
