//! When to retry a failing module. Pure logic: the clock and the randomness come from outside.

use crate::config::Policy;
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, Instant};

pub struct Retry {
    pub delay: Duration,
    /// It has failed too often: it is only retried once in a while.
    pub failed: bool,
}

#[derive(Default)]
pub struct Backoff {
    recent: VecDeque<Instant>,
    streak: u32,
    failed: bool,
}

impl Backoff {
    /// Records a failure. `jitter` goes from 0 to 1 and keeps several modules from retrying at once.
    pub fn failure(&mut self, p: &Policy, now: Instant, jitter: f64) -> Retry {
        self.streak = self.streak.saturating_add(1);
        self.recent.push_back(now);
        while self.recent.front().is_some_and(|t| now.duration_since(*t) > p.failure_window()) {
            self.recent.pop_front();
        }
        // Once "failed", only a healthy period gets it out, even if the window empties.
        self.failed |= self.recent.len() >= p.max_failures as usize;
        while self.recent.len() > p.max_failures as usize {
            self.recent.pop_front();
        }
        let base = if self.failed {
            p.failed_retry_secs
        } else {
            (p.restart_base_secs * 2f64.powi(self.streak.min(64) as i32 - 1)).min(p.restart_max_secs)
        };
        // Between half and the full value: there is always a minimum wait.
        Retry { delay: Duration::from_secs_f64(base * (0.5 + jitter.clamp(0.0, 1.0) / 2.0)), failed: self.failed }
    }

    /// The module has been healthy for a while: the past is forgotten.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn streak(&self) -> u32 {
        self.streak
    }
}

/// Random enough to spread retries (not suitable for anything cryptographic).
pub fn jitter() -> f64 {
    std::hash::RandomState::new().build_hasher().finish() as f64 / u64::MAX as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            restart_base_secs: 1.0,
            restart_max_secs: 5.0,
            max_failures: 5,
            failure_window_secs: 100.0,
            failed_retry_secs: 300.0,
            ..Policy::default()
        }
    }

    #[test]
    fn grows_is_capped_and_becomes_failed() {
        let (p, t, mut b) = (policy(), Instant::now(), Backoff::default());
        let r: Vec<_> = (0..6).map(|_| b.failure(&p, t, 1.0)).map(|r| (r.delay.as_secs(), r.failed)).collect();
        assert_eq!(r, [(1, false), (2, false), (4, false), (5, false), (300, true), (300, true)]);
        // Still "failed" even when the old failures leave the window.
        assert!(b.failure(&p, t + Duration::from_secs(1000), 1.0).failed);
        b.reset();
        let r = b.failure(&p, t + Duration::from_secs(1001), 1.0);
        assert_eq!((r.delay.as_secs(), r.failed), (1, false));
    }

    #[test]
    fn spaced_out_failures_do_not_count() {
        let (p, t, mut b) = (policy(), Instant::now(), Backoff::default());
        assert!((0..50).all(|i| !b.failure(&p, t + Duration::from_secs(i * 60), 1.0).failed));
    }

    #[test]
    fn jitter_stays_in_range() {
        let (p, t) = (policy(), Instant::now());
        assert_eq!(Backoff::default().failure(&p, t, 0.0).delay, Duration::from_millis(500));
        let v: Vec<_> = (0..100).map(|_| jitter()).collect();
        assert!(v.iter().all(|j| (0.0..=1.0).contains(j)));
        assert!(v.iter().any(|j| *j < 0.5) && v.iter().any(|j| *j > 0.5));
    }
}
