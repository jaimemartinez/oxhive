// Own
//! One limit: an account that goes up with what passes and down with time.
//!
//! What is in it is counted in units (bytes or operations) times 10^9, so a rate of R units each second is R in each nanosecond, and nothing is ever rounded.

use super::Limit;

pub const UNIT: u128 = 1_000_000_000;

/// Something that fills and empties at a rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bucket {
    level: u128,
    /// 0: there is none.
    rate: u64,
    allowance: u128,
}

impl Bucket {
    /// Nanoseconds until it is not above its allowance.
    fn wait(&self) -> u64 {
        let excess = self.level.saturating_sub(self.allowance);
        if self.rate == 0 || excess == 0 {
            return 0;
        }
        u64::try_from(excess.div_ceil(self.rate.into())).unwrap_or(u64::MAX)
    }

    fn pass(&mut self, nanos: u64) {
        self.level = self.level.saturating_sub(u128::from(nanos) * u128::from(self.rate));
    }

    fn add(&mut self, cost: u128) {
        if self.rate > 0 {
            self.level = self.level.saturating_add(cost);
        }
    }

    /// Other numbers. What was within the allowance stays, down to the new one. A debt is paid at the new rate, but it does not last longer than before.
    fn change(&mut self, rate: u64, allowance: u128) {
        let old = *self;
        *self = Self { level: 0, rate, allowance };
        if rate == 0 || old.rate == 0 {
            return;
        }
        let debt = old.level.saturating_sub(old.allowance);
        self.level = if debt == 0 {
            old.level.min(allowance)
        } else if old.level <= allowance {
            old.level
        } else {
            let (new, was) = (u128::from(rate), u128::from(old.rate));
            let same_time = if new >= was { debt } else { debt / was * new + debt % was * new / was };
            allowance + same_time.min(old.level - allowance)
        };
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Account {
    main: Bucket,
    /// Only for a burst of more than a second: it stops all of it from passing in the first instant.
    burst: Bucket,
}

impl Account {
    pub fn set(&mut self, limit: &Limit) {
        let (rate, max) = (u128::from(limit.rate), u128::from(limit.max));
        // A tenth of a second of work, if there is no burst.
        self.main.change(limit.rate, if max > 0 { max * u128::from(limit.length) * UNIT } else { rate * (UNIT / 10) });
        let long = limit.rate > 0 && limit.max > 0 && limit.length > 1;
        self.burst.change(if long { limit.max } else { 0 }, max * (UNIT / 10));
    }

    pub fn is_limited(&self) -> bool {
        self.main.rate > 0
    }

    pub fn wait(&self) -> u64 {
        self.main.wait().max(self.burst.wait())
    }

    pub fn pass(&mut self, nanos: u64) {
        self.main.pass(nanos);
        self.burst.pass(nanos);
    }

    pub fn add(&mut self, cost: u128) {
        self.main.add(cost);
        self.burst.add(cost);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    fn account(rate: u64, max: u64, length: u64) -> Account {
        let mut a = Account::default();
        a.set(&Limit { rate, max, length });
        a
    }

    /// How many of `size` pass in the time, when there is always another one waiting.
    fn passed(a: &mut Account, size: u64, mut time: u64) -> u64 {
        let mut n = 0;
        loop {
            let wait = a.wait();
            if wait > time {
                a.pass(time);
                return n;
            }
            a.pass(wait);
            assert_eq!(a.wait(), 0);
            time -= wait;
            a.add(u128::from(size) * UNIT);
            n += 1;
        }
    }

    #[test]
    fn exact_over_long_times() {
        // A rate that nothing divides. After hours, not one is missing or too many: the first second has the tenth and the one that begins it.
        for rate in [1, 3, 7, 999, 1013] {
            let mut a = account(rate, 0, 1);
            assert_eq!(passed(&mut a, 1, 20_000 * SECOND), rate * 20_000 + rate / 10 + 1);
            assert_eq!(passed(&mut a, 1, 1000 * SECOND), rate * 1000);
        }
        let mut a = account(1 << 20, 0, 1);
        a.add((10 << 20) * UNIT);
        assert_eq!(a.wait(), 9_900_000_000);
        // Nothing is saved up by being idle.
        a.pass(1000 * SECOND);
        assert_eq!(passed(&mut a, 512, SECOND), 2048 + 204 + 1);
    }

    #[test]
    fn bursts() {
        // All at once.
        let mut a = account(100, 1000, 1);
        assert_eq!(passed(&mut a, 1, 0), 1001);
        assert_eq!(passed(&mut a, 1, 10 * SECOND), 1000);
        // Not all at once: 1000 each second for as long as the account lasts, 5000 / (1000 - 100).
        let mut a = account(100, 1000, 5);
        assert_eq!(passed(&mut a, 1, 0), 101);
        assert_eq!(passed(&mut a, 1, 5 * SECOND), 5000);
        let rest = passed(&mut a, 1, 5 * SECOND);
        assert!((899..=902).contains(&rest), "{rest}");
    }

    /// What the original was seen to do.
    #[test]
    fn as_the_original() {
        let mut a = account(100, 0, 1);
        assert_eq!((passed(&mut a, 1, 0), passed(&mut a, 1, SECOND / 100), passed(&mut a, 1, SECOND / 10)), (11, 1, 10));
        assert_eq!(passed(&mut account(10, 20, 1), 1, 0), 21);
        let mut a = account(10, 20, 2);
        assert_eq!((passed(&mut a, 1, 0), passed(&mut a, 1, SECOND)), (3, 20));
    }

    #[test]
    fn changes() {
        // The same again gives nothing new.
        for (rate, max, length) in [(100, 0, 1), (100, 1000, 1), (100, 1000, 5)] {
            let mut a = account(rate, max, length);
            passed(&mut a, 7, SECOND);
            let before = a;
            a.set(&Limit { rate, max, length });
            assert_eq!(a, before);
        }
        let mut a = account(1000, 0, 1);
        a.add(10_100 * UNIT);
        assert_eq!(a.wait(), 10 * SECOND);
        // Slower: as long as before. Faster: what is left, at the new rate.
        a.set(&Limit { rate: 10, max: 0, length: 1 });
        assert_eq!(a.wait(), 10 * SECOND);
        a.set(&Limit { rate: 1000, max: 0, length: 1 });
        assert!(a.wait() <= SECOND / 10);
        // None, and again: from the beginning.
        a.set(&Limit::default());
        assert_eq!((a.wait(), a.is_limited()), (0, false));
        a.add(UNIT);
        assert_eq!(a, account(0, 0, 1));
    }

    #[test]
    fn largest() {
        let mut a = account(1, 0, 1);
        a.add(u128::MAX);
        a.add(u128::MAX);
        assert_eq!(a.wait(), u64::MAX);
        a.set(&Limit { rate: 1_000_000_000_000_000, max: 1_000_000_000_000_000, length: 1 });
        a.set(&Limit { rate: 1, max: 1_000_000_000, length: 1_000_000 });
        a.pass(u64::MAX);
        assert!(a.wait() > 0);
    }
}
