//! When each movement of a finger was made. The browser says it with its own clock, because the way here may hold several and
//! let them go together: with the moment in which they arrive, an Android works out another speed from them, even to the other side.
//!
//! The hands inside do the same with what this says (`moment` in `packaging/phone`), because the way there may hold them too.

/// Nothing is told as older than this, in milliseconds, whatever is said.
const OLDEST: i64 = 2000;

/// Of one browser. It is as late as the message that took least to arrive, and all of a gesture is moved the same.
#[derive(Default)]
pub struct Pace {
    /// What has to be added to its clock to have ours: as the last gesture said it, as this one says it, and as it is done in this one.
    before: Option<i64>,
    least: Option<i64>,
    from: i64,
    last: i64,
    heard: i64,
}

impl Pace {
    /// The moment in our clock of what it says to have been at `said`. Never in the future, nor before the last one.
    /// `begins` if there was no finger. One that only says its clock begins too.
    pub fn told(&mut self, said: u32, now: i64, begins: bool) -> i64 {
        let way = now - i64::from(said);
        if begins {
            // Two clocks do not go exactly the same: after a long while it could seem older than it is.
            self.before = self.least.map(|l| l + ((now - self.heard) >> 12));
            self.least = None;
            self.from = self.before.map_or(way, |b| b.clamp(way - OLDEST, way));
        }
        self.least = Some(self.least.map_or(way, |l| l.min(way)));
        self.from = self.from.min(way);
        self.heard = now;
        self.last = (i64::from(said) + self.from).max(now - OLDEST).max(self.last);
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gesture that begins at `at` of its clock, which is 5000 behind ours, with the moment in which each message arrives.
    fn gesture(p: &mut Pace, at: u32, arrive: impl Fn(u32) -> u32) -> Vec<i64> {
        (0..=12).map(|i| i * 16).map(|t| p.told(at + t, i64::from(at + arrive(t)) + 5000, t == 0)).collect()
    }

    fn even(all: &[i64]) -> bool {
        all.windows(2).all(|w| w[1] - w[0] == 16)
    }

    #[test]
    fn what_was_held_on_the_way_keeps_its_pace() {
        let mut p = Pace::default();
        p.told(100, 5103, true);
        let holds: [fn(u32) -> u32; 6] = [|t| t + 3, |t| t.next_multiple_of(60) + 3, |t| t.max(80) + 3, |t| t.max(150) + 3, |t| if t < 80 { t + 3 } else { t.max(220) + 3 }, |_| 250];
        for (n, hold) in holds.into_iter().enumerate() {
            let at = 1000 * (n as u32 + 1);
            let all = gesture(&mut p, at, hold);
            assert!(even(&all) && all[0] == i64::from(at) + 5003, "{n}: {all:?}");
        }
        // Nobody had said anything before: from there on it cannot be known better.
        let all = gesture(&mut Pace::default(), 1000, |t| t.next_multiple_of(60));
        assert!(all.windows(2).all(|w| w[0] <= w[1]), "{all:?}");
    }

    #[test]
    fn nonsense_does_not_leave_its_limits() {
        let mut p = Pace::default();
        let mut last = 0;
        for (i, said) in [0, u32::MAX, 5, 5, u32::MAX / 2, 0, 0, u32::MAX, 1 << 31, 7].into_iter().cycle().take(400).enumerate() {
            let now = 10_000 + i as i64 * 37;
            let at = p.told(said, now, i % 3 == 0);
            assert!(at >= last && at <= now && at >= now - OLDEST, "{said} at {now}: {at}");
            last = at;
        }
        // And once it speaks well, it is right from its second gesture on.
        for at in [100_000, 101_000] {
            gesture(&mut p, at, |t| t);
        }
        let all = gesture(&mut p, 102_000, |t| t.max(100));
        assert!(even(&all) && all[0] == 107_000, "{all:?}");
    }

    #[test]
    fn a_clock_that_goes_a_little_faster_is_followed() {
        let mut p = Pace::default();
        p.told(0, 0, true);
        // A day later, and four seconds behind.
        let day = 86_400_000;
        assert_eq!(p.told(day - 4000, i64::from(day), true), i64::from(day));
    }
}
