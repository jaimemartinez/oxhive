//! Which backups stay and which go, and why. Only decides: it deletes nothing.
//!
//! It counts days, weeks and months that have a backup, never ages. So a machine that was off
//! for a year loses nothing, and neither does anybody when the clock of the node jumps.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How many good backups stay: the newest ones, and the newest of each of the last days, weeks,
/// months and years that have one. A backup stays if any of them wants it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keep {
    pub last: u32,
    pub daily: u32,
    pub weekly: u32,
    pub monthly: u32,
    pub yearly: u32,
}

impl Keep {
    pub fn last(last: u32) -> Self {
        Self { last, ..Default::default() }
    }

    /// Something always stays, and nobody needs a thousand years.
    pub fn is_valid(&self) -> bool {
        let all = [self.last, self.daily, self.weekly, self.monthly, self.yearly];
        all.iter().any(|n| *n > 0) && all.iter().all(|n| *n <= 1000)
    }
}

/// What has to be known of a backup of one machine.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: String,
    pub created: u64,
    /// Read back, and whole.
    pub good: bool,
    pub automatic: bool,
    /// Nobody may delete it now, whatever the reason.
    pub guarded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fate {
    Goes,
    Last,
    Day,
    Week,
    Month,
    Year,
    /// Somebody made it by hand, and only somebody deletes it.
    Manual,
    /// Protected until a date, or in use.
    Guarded,
    /// Dated after now: some clock was wrong, so nothing is decided about it.
    Future,
    /// Not known to be good, and there are not enough newer ones that are.
    Unsure,
    /// Too old for the rule, and the newest one that was read and is whole: none that stays is.
    Whole,
}

const DAY: u64 = 86400;
/// Two nodes that share a folder may differ by this much.
const SLACK: u64 = 3600;

/// Year and month of a day counted from 1970, in UTC.
fn month(day: u64) -> (u64, u64) {
    // Years that begin in March, so that the odd day is the last one.
    let z = day + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mp = (5 * (doe - (365 * yoe + yoe / 4 - yoe / 100)) + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(m <= 2), m)
}

/// What happens to each backup of a machine, newest first. Days begin at 00:00 UTC, and weeks on Monday.
pub fn decide(mut all: Vec<Candidate>, keep: &Keep, now: u64) -> Vec<(Candidate, Fate)> {
    all.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
    let mut seen: [HashSet<(u64, u64)>; 4] = Default::default();
    let mut good = 0;
    all.into_iter()
        .map(|c| {
            if c.created > now + SLACK {
                return (c, Fate::Future);
            }
            if !c.automatic {
                return (c, Fate::Manual);
            }
            let fate = if c.good {
                good += 1;
                let day = c.created / DAY;
                let (y, m) = month(day);
                // 1970 began on a Thursday.
                let spans = [((day, 0), keep.daily, Fate::Day), (((day + 3) / 7, 0), keep.weekly, Fate::Week), ((y, m), keep.monthly, Fate::Month), ((y, 0), keep.yearly, Fate::Year)];
                let mut fate = if good <= keep.last { Fate::Last } else { Fate::Goes };
                for (seen, (span, count, why)) in seen.iter_mut().zip(spans) {
                    if seen.insert(span) && seen.len() <= count as usize && fate == Fate::Goes {
                        fate = why;
                    }
                }
                // Whatever is asked for, the newest good one is never the one to go.
                if good == 1 && fate == Fate::Goes { Fate::Last } else { fate }
            } else if good < keep.last.max(1) {
                Fate::Unsure
            } else {
                Fate::Goes
            };
            let fate = if fate == Fate::Goes && c.guarded { Fate::Guarded } else { fate };
            (c, fate)
        })
        .collect()
}

/// For those who count as good also what is not known: of what goes, the newest that was read and
/// is whole stays unless another one does. `all` begins with the newest.
pub fn spare(all: &mut [(Candidate, Fate)], whole: impl Fn(&Candidate) -> bool) {
    if !all.iter().any(|(c, f)| *f != Fate::Goes && whole(c))
        && let Some(last) = all.iter_mut().find(|(c, _)| whole(c))
    {
        last.1 = Fate::Whole;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(created: u64) -> Candidate {
        Candidate { id: format!("b{created}"), created, good: true, automatic: true, guarded: false }
    }

    /// 2026-12-24, a Thursday, at noon.
    const NOW: u64 = 1_798_113_600;

    fn kept(all: Vec<Candidate>, keep: Keep) -> Vec<(u64, Fate)> {
        let d = decide(all, &keep, NOW);
        d.into_iter().filter(|(_, f)| *f != Fate::Goes).map(|(c, f)| ((NOW - c.created) / DAY, f)).collect()
    }

    #[test]
    fn months_are_those_of_the_calendar() {
        for (day, want) in [(0, (1970, 1)), (31, (1970, 2)), (59, (1970, 3)), (11016, (2000, 2)), (11017, (2000, 3)), (NOW / DAY, (2026, 12)), (NOW / DAY + 7, (2026, 12)), (NOW / DAY + 8, (2027, 1))] {
            assert_eq!(month(day), want, "{day}");
        }
        // Every day of eight centuries follows the one before.
        let mut before = month(0);
        for day in 1..292_194 {
            let now = month(day);
            assert!(now == before || now == (before.0, before.1 + 1) || now == (before.0 + 1, 1) && before.1 == 12, "{day}");
            before = now;
        }
    }

    #[test]
    fn keeps_the_newest_of_each_span() {
        let all = || (0..400).flat_map(|d| [at(NOW - d * DAY), at(NOW - d * DAY - 3600)]).collect::<Vec<_>>();
        let k = kept(all(), Keep { last: 1, daily: 3, weekly: 3, monthly: 3, yearly: 2 });
        // The Sundays are the 20th and the 13th; then the last days of November and October, and of 2025.
        assert_eq!(k, [(0, Fate::Last), (1, Fate::Day), (2, Fate::Day), (4, Fate::Week), (11, Fate::Week), (24, Fate::Month), (54, Fate::Month), (358, Fate::Year)]);
        assert_eq!(kept(all(), Keep::last(2)), [(0, Fate::Last), (0, Fate::Last)]);
        assert_eq!(kept(all(), Keep { monthly: 1, ..Default::default() }), [(0, Fate::Month)]);
        // One a month for two years, and it stays off for long: they count by days that have one.
        let slow: Vec<_> = (10..34).map(|m| at(NOW - m * 31 * DAY)).collect();
        assert_eq!(kept(slow, Keep { daily: 5, ..Default::default() }).len(), 5);
    }

    #[test]
    fn applied_every_day_it_ends_like_applied_once() {
        let keep = Keep { last: 2, daily: 7, weekly: 4, monthly: 6, yearly: 0 };
        let start = NOW - 730 * DAY;
        let mut left: Vec<Candidate> = vec![];
        for d in 0..=730 {
            left.push(at(start + d * DAY));
            left = decide(left, &keep, start + d * DAY).into_iter().filter(|(_, f)| *f != Fate::Goes).map(|(c, _)| c).collect();
        }
        let once: Vec<_> = kept((0..=730).map(|d| at(start + d * DAY)).collect(), keep);
        assert_eq!(kept(left, keep), once);
        assert!((12..=17).contains(&once.len()), "{once:?}");
    }

    #[test]
    fn what_is_not_known_to_be_useless_stays() {
        let bad = |c: Candidate| Candidate { good: false, ..c };
        let all = vec![bad(at(NOW)), at(NOW - 10), bad(at(NOW - 20)), at(NOW - 30), bad(at(NOW - 40)), Candidate { automatic: false, ..at(NOW - 50) }, Candidate { guarded: true, ..at(NOW - 60) }, at(NOW - 70)];
        let fates: Vec<Fate> = decide(all, &Keep::last(2), NOW).into_iter().map(|d| d.1).collect();
        assert_eq!(fates, [Fate::Unsure, Fate::Last, Fate::Unsure, Fate::Last, Fate::Goes, Fate::Manual, Fate::Guarded, Fate::Goes]);
        // Without a good one, nothing goes.
        assert!(decide((0..9).map(|d| bad(at(NOW - d * DAY))).collect(), &Keep::last(1), NOW).iter().all(|d| d.1 == Fate::Unsure));
        assert!(!Keep::default().is_valid() && Keep::last(1).is_valid());
        assert_eq!(kept(vec![at(NOW)], Keep::default()), [(0, Fate::Last)], "not even with a rule that keeps nothing");
    }

    #[test]
    fn the_last_whole_one_stays_although_it_is_old() {
        let fates = |whole: &[u64]| {
            let mut all = decide((0..5).map(|d| at(NOW - d * DAY)).collect(), &Keep::last(2), NOW);
            spare(&mut all, |c| whole.iter().any(|d| c.created == NOW - d * DAY));
            all.into_iter().map(|(_, f)| f).collect::<Vec<_>>()
        };
        use Fate::{Goes, Last, Whole};
        assert_eq!(fates(&[]), [Last, Last, Goes, Goes, Goes]);
        assert_eq!(fates(&[1, 3]), [Last, Last, Goes, Goes, Goes]);
        assert_eq!(fates(&[3, 4]), [Last, Last, Goes, Whole, Goes]);
    }

    #[test]
    fn a_clock_that_jumps_loses_nothing() {
        let real: Vec<_> = (0..5).map(|d| at(NOW - d * DAY)).collect();
        // Some made while the clock was years ahead take the place of nobody.
        let mut all = real.clone();
        all.extend((0..5).map(|d| at(NOW + 5000 * DAY + d * DAY)));
        assert!(decide(all, &Keep::last(5), NOW).iter().all(|d| d.1 != Fate::Goes));
        // And seen from that future, the real ones are not old: they are the last ones.
        assert!(decide(real, &Keep { daily: 5, ..Default::default() }, NOW + 5000 * DAY).iter().all(|d| d.1 == Fate::Day));
    }
}
