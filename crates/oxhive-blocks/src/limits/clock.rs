// Own
//! The time of the limits.

use super::Group;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// It only goes forward. A machine that is paused does not stop it.
#[derive(Clone)]
pub struct Clock(Kind);

#[derive(Clone)]
enum Kind {
    Real(Instant),
    Hand(Arc<Hand>),
}

#[derive(Default)]
struct Hand {
    now: AtomicU64,
    /// Whom to tell that it has moved.
    groups: Mutex<Vec<Weak<Group>>>,
}

impl Clock {
    pub fn real() -> Self {
        Self(Kind::Real(Instant::now()))
    }

    /// It stands still until somebody moves it with [`Clock::advance`].
    pub fn by_hand() -> Self {
        Self(Kind::Hand(Arc::default()))
    }

    /// In nanoseconds, from any beginning.
    pub fn now(&self) -> u64 {
        match &self.0 {
            Kind::Real(begun) => u64::try_from(begun.elapsed().as_nanos()).unwrap_or(u64::MAX),
            Kind::Hand(h) => h.now.load(SeqCst),
        }
    }

    /// Of one that is moved by hand. The real one goes by itself, and this does nothing to it.
    pub fn advance(&self, by: Duration) {
        let Kind::Hand(h) = &self.0 else { return };
        let by = u64::try_from(by.as_nanos()).unwrap_or(u64::MAX);
        _ = h.now.fetch_update(SeqCst, SeqCst, |n| Some(n.saturating_add(by)));
        let groups: Vec<_> = {
            let mut all = h.groups.lock().unwrap_or_else(PoisonError::into_inner);
            all.retain(|g| g.strong_count() > 0);
            all.iter().filter_map(Weak::upgrade).collect()
        };
        // Each one takes the lock of the group first: whoever has just read the old time is asleep by then, and hears it.
        groups.iter().for_each(|g| g.look_again());
    }

    pub(super) fn follow(&self, group: &Arc<Group>) {
        if let Kind::Hand(h) = &self.0 {
            h.groups.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::downgrade(group));
        }
    }

    /// At most `nanos`, and less if the bell rings.
    pub(super) fn wait<'a, T>(&self, bell: &Condvar, held: MutexGuard<'a, T>, nanos: u64) -> MutexGuard<'a, T> {
        match self.0 {
            Kind::Real(_) => bell.wait_timeout(held, Duration::from_nanos(nanos)).unwrap_or_else(PoisonError::into_inner).0,
            Kind::Hand(_) => bell.wait(held).unwrap_or_else(PoisonError::into_inner),
        }
    }
}
