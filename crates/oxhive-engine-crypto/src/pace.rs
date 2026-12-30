// Own
//! How many operations and bytes there may be in a second. Each request begins when those before it have had their time, so they keep their order.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Most {
    /// 0 for no limit.
    pub bytes: u64,
    pub operations: u64,
}
#[derive(Default)]
pub struct Pace {
    pub most: Most,
    next: Option<Instant>,
}
impl Pace {
    pub fn new(most: Most) -> Pace {
        Pace { most, next: None }
    }
    /// How long this one waits before it begins.
    pub fn wait(&mut self, now: Instant, bytes: u64) -> Duration {
        let each = |n: u64, most: u64| if most == 0 { 0 } else { u128::from(n) * 1_000_000_000 / u128::from(most) };
        let cost = each(1, self.most.operations).max(each(bytes, self.most.bytes));
        // With 1 MiB at one byte each second they are days, that an `Instant` holds.
        let cost = Duration::from_nanos(u64::try_from(cost).unwrap_or(u64::MAX));
        let at = self.next.map_or(now, |n| n.max(now));
        self.next = (!cost.is_zero()).then(|| at.checked_add(cost).unwrap_or(at));
        at - now
    }
}
