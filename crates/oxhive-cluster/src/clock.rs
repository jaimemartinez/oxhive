//! Local monotonic clock. Moments from different nodes are never compared: only durations.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(Duration);

impl Moment {
    #[cfg(test)]
    pub fn since_the_beginning(d: Duration) -> Self {
        Self(d)
    }

    pub fn plus(self, d: Duration) -> Self {
        Self(self.0.saturating_add(d))
    }

    /// Time left until `future`; zero if it has already passed.
    pub fn until(self, future: Self) -> Duration {
        future.0.saturating_sub(self.0)
    }
}

/// On Linux, `Instant` stops while the host is suspended, and a node waking up would believe a
/// lease that already moved is still valid. CLOCK_BOOTTIME does count that time.
#[cfg(target_os = "linux")]
pub fn now() -> Moment {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    Moment(Duration::new(t.tv_sec as u64, t.tv_nsec as u32))
}

/// On Windows, `Instant` already includes suspended time.
#[cfg(not(target_os = "linux"))]
pub fn now() -> Moment {
    use std::{sync::OnceLock, time::Instant};
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    Moment(ORIGIN.get_or_init(Instant::now).elapsed())
}
