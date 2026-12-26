//! When: days, hours and places of the world, and the next dates that come out of them. It knows nothing
//! of machines, so anything that has to happen at an hour can use it. docs/SCHEDULE.md tells the rest.
//!
//! An hour is always done once a day: at the first moment when the clock on the wall has reached it.
//! So the one that does not exist, when the clock goes forward, is done as it jumps; and the one that
//! happens twice, when it goes back, only the first time.

use jiff::civil::{Date, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone, TimeZoneDatabase};
use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Said<T> = Result<T, String>;

/// Hour and minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hour(i8, i8);

impl TryFrom<String> for Hour {
    type Error = String;
    fn try_from(s: String) -> Said<Self> {
        let two = |s: &str| (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i8>().ok()).flatten();
        let read = s.split_once(':').and_then(|(h, m)| Some((two(h)?, two(m)?))).filter(|(h, m)| *h < 24 && *m < 60);
        read.map(|(h, m)| Self(h, m)).ok_or_else(|| "An hour is written as 08:00, up to 23:59".into())
    }
}

impl From<Hour> for String {
    fn from(h: Hour) -> Self {
        h.to_string()
    }
}

impl std::fmt::Display for Hour {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.0, self.1)
    }
}

impl Hour {
    pub fn minutes(self) -> u32 {
        self.0 as u32 * 60 + self.1 as u32
    }
}

/// Days of the week: 1 is Monday and 7 is Sunday.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "BTreeSet<i8>", into = "BTreeSet<i8>")]
pub struct Days(BTreeSet<i8>);

impl TryFrom<BTreeSet<i8>> for Days {
    type Error = String;
    fn try_from(d: BTreeSet<i8>) -> Said<Self> {
        if d.is_empty() || d.iter().any(|d| !(1..=7).contains(d)) {
            return Err("Choose at least one day of the week, from 1 (Monday) to 7 (Sunday)".into());
        }
        Ok(Self(d))
    }
}

impl From<Days> for BTreeSet<i8> {
    fn from(d: Days) -> Self {
        d.0
    }
}

const NAMES: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl Days {
    /// The day after each one.
    pub fn after(&self) -> Self {
        Self(self.0.iter().map(|d| d % 7 + 1).collect())
    }

    fn has(&self, d: Weekday) -> bool {
        self.0.contains(&d.to_monday_one_offset())
    }

    /// "every day", "from Monday to Friday", "every Monday and Thursday".
    pub fn words(&self) -> String {
        let all: Vec<i8> = self.0.iter().copied().collect();
        let name = |d: i8| NAMES[d as usize - 1];
        let (first, last) = (all[0], all[all.len() - 1]);
        if all.len() == 7 {
            return "every day".into();
        }
        if all.len() > 2 && (last - first) as usize == all.len() - 1 {
            return format!("from {} to {}", name(first), name(last));
        }
        let (most, end) = all.split_at(all.len() - 1);
        let most = most.iter().map(|d| name(*d)).collect::<Vec<_>>().join(", ");
        format!("every {most}{}{}", if most.is_empty() { "" } else { " and " }, name(end[0]))
    }
}

/// A day of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Day(Date);

impl TryFrom<String> for Day {
    type Error = String;
    fn try_from(s: String) -> Said<Self> {
        let d = (s.len() == 10).then(|| s.parse::<Date>().ok()).flatten().filter(|d| (2000..=2200).contains(&d.year()));
        d.map(Self).ok_or_else(|| "A day is written as 2030-01-31, and it has to exist".into())
    }
}

impl From<Day> for String {
    fn from(d: Day) -> Self {
        d.0.to_string()
    }
}

impl Day {
    /// "Saturday 26 December 2026".
    pub fn words(&self) -> String {
        self.0.strftime("%A %-d %B %Y").to_string()
    }

    pub fn plus(self, days: u32) -> Option<Self> {
        self.0.checked_add(i64::from(days).days()).ok().map(Self)
    }
}

/// The hour of a place, by its name in the database of the system.
#[derive(Clone, Debug)]
pub struct Zone(TimeZone);

impl Zone {
    /// Never another zone in its place: what does not know the hour does not run.
    pub fn named(name: &str) -> Said<Self> {
        let all = jiff::tz::db();
        // The one of the process was looked for when it began, and the package may have come later.
        if all.is_definitively_empty() { Self::from(&TimeZoneDatabase::from_env(), name) } else { Self::from(all, name) }
    }

    fn from(all: &TimeZoneDatabase, name: &str) -> Said<Self> {
        // The only one that is the same everywhere and needs no file.
        if name == "UTC" {
            return Ok(Self(TimeZone::UTC));
        }
        let shape = (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b));
        let found = shape.then(|| all.get(name).ok()).flatten().filter(|z| !z.is_unknown());
        found.map(Self).ok_or_else(|| match all.is_definitively_empty() {
            true => "This node has no list of the time zones: install its package tzdata".into(),
            false => format!("This node does not know the time zone {}", crate::audit::clean(name)),
        })
    }

    fn date(&self, at: u64) -> Option<Date> {
        Some(self.0.to_datetime(Timestamp::from_second(at.try_into().ok()?).ok()?).date())
    }

    /// Which day it is there at that moment.
    pub fn day(&self, at: u64) -> Option<Day> {
        self.date(at).map(Day)
    }

    /// The first moment when the clock there has reached that hour.
    fn reaches(&self, day: Date, h: Hour) -> Option<Moment> {
        let wall = day.at(h.0, h.1, 0, 0);
        let (at, note) = match self.0.to_ambiguous_timestamp(wall).offset() {
            AmbiguousOffset::Unambiguous { offset } => (offset.to_timestamp(wall).ok()?, None),
            AmbiguousOffset::Fold { before, .. } => (before.to_timestamp(wall).ok()?, Some(Note::Twice)),
            // With the hour of after the jump it is some time before it, and nothing else changes in between.
            AmbiguousOffset::Gap { after, .. } => (self.0.following(after.to_timestamp(wall).ok()?).next()?.timestamp(), Some(Note::Jumped)),
        };
        Some(Moment { at: at.as_second().try_into().ok()?, note })
    }

    /// "Monday 28 December 2026 at 08:00", by the clock there.
    pub fn words(&self, at: u64) -> String {
        let t = at.try_into().ok().and_then(|s| Timestamp::from_second(s).ok());
        t.map_or_else(|| "an unknown date".into(), |t| self.0.to_datetime(t).strftime("%A %-d %B %Y at %H:%M").to_string())
    }
}

/// What a date has that nobody expects.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Note {
    /// There is no such hour that day: it is done when the clock jumps over it.
    Jumped,
    /// That hour happens twice, and it is done the first time.
    Twice,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// Unix seconds.
    pub at: u64,
    pub note: Option<Note>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Weekly(Days, Hour),
    Once(Day, Hour),
}

/// Days that are looked at: a week and what a place can skip by changing its side of the world.
const AROUND: i64 = 16;

impl Plan {
    fn on(&self, z: &Zone, day: Date) -> Option<Moment> {
        match self {
            Self::Weekly(days, h) => days.has(day.weekday()).then(|| z.reaches(day, *h))?,
            Self::Once(d, h) => (d.0 == day).then(|| z.reaches(day, *h))?,
        }
    }

    /// The first one after that moment.
    pub fn next(&self, z: &Zone, after: u64) -> Option<Moment> {
        let near = match self {
            Self::Once(d, _) => return self.on(z, d.0).filter(|m| m.at > after),
            Self::Weekly(..) => z.date(after)?,
        };
        (-1..AROUND).filter_map(|n| self.on(z, near.checked_add(n.days()).ok()?)).find(|m| m.at > after)
    }

    /// The last one, that moment included.
    pub fn last(&self, z: &Zone, until: u64) -> Option<Moment> {
        let near = match self {
            Self::Once(d, _) => return self.on(z, d.0).filter(|m| m.at <= until),
            Self::Weekly(..) => z.date(until)?,
        };
        (-1..AROUND).filter_map(|n| self.on(z, near.checked_sub(n.days()).ok()?)).find(|m| m.at <= until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hour(s: &str) -> Hour {
        s.to_string().try_into().unwrap()
    }

    fn day(s: &str) -> Day {
        s.to_string().try_into().unwrap()
    }

    fn days(d: &[i8]) -> Days {
        d.iter().copied().collect::<BTreeSet<_>>().try_into().unwrap()
    }

    fn at(s: &str) -> u64 {
        s.parse::<Timestamp>().unwrap().as_second() as u64
    }

    fn zone(name: &str) -> Zone {
        Zone::named(name).unwrap_or_else(|e| panic!("these tests need tzdata: {e}"))
    }

    const EVERY: [i8; 7] = [1, 2, 3, 4, 5, 6, 7];

    #[test]
    fn what_is_written_wrong_is_refused() {
        for bad in ["", "8:00", "24:00", "08:60", "08:00:00", "+8:00", "ab:cd", "08.00", "٠٨:00"] {
            assert!(Hour::try_from(bad.to_string()).is_err(), "{bad}");
        }
        for bad in ["", "2027-02-29", "2026-13-01", "26-12-2026", "2026-1-1", "1900-01-01", "9999-01-01"] {
            assert!(Day::try_from(bad.to_string()).is_err(), "{bad}");
        }
        for bad in [&[][..], &[0], &[8], &[1, 9], &[-1]] {
            assert!(Days::try_from(bad.iter().copied().collect::<BTreeSet<_>>()).is_err(), "{bad:?}");
        }
        for bad in ["", "Mars/Olympus", "../../etc/passwd", "/etc/localtime", "Etc/Unknown", "UTC0", "a b"] {
            assert!(Zone::named(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn without_the_list_of_zones_only_utc_is_known() {
        let none = TimeZoneDatabase::none();
        assert!(Zone::from(&none, "Europe/Madrid").unwrap_err().contains("tzdata"));
        assert!(Zone::from(&none, "UTC").is_ok());
    }

    #[test]
    fn says_it_in_words() {
        for (d, words) in [(&EVERY[..], "every day"), (&[1, 2, 3, 4, 5], "from Monday to Friday"), (&[7], "every Sunday"), (&[6, 7], "every Saturday and Sunday"), (&[1, 3, 5], "every Monday, Wednesday and Friday")] {
            assert_eq!(days(d).words(), words);
        }
        assert_eq!(days(&[5, 7]).after(), days(&[6, 1]));
        assert_eq!(day("2026-12-26").words(), "Saturday 26 December 2026");
        assert_eq!(zone("Europe/Madrid").words(at("2026-12-28T07:00:00Z")), "Monday 28 December 2026 at 08:00");
    }

    #[test]
    fn the_hour_that_does_not_exist_and_the_one_that_happens_twice() {
        let one = |z: &str, d: &str, h: &str| Plan::Once(day(d), hour(h)).next(&zone(z), 0).unwrap();
        for (z, d, h, when, note) in [
            ("Europe/Madrid", "2027-03-28", "01:59", "2027-03-28T00:59:00Z", None),
            ("Europe/Madrid", "2027-03-28", "02:00", "2027-03-28T01:00:00Z", Some(Note::Jumped)),
            ("Europe/Madrid", "2027-03-28", "02:59", "2027-03-28T01:00:00Z", Some(Note::Jumped)),
            ("Europe/Madrid", "2027-03-28", "03:00", "2027-03-28T01:00:00Z", None),
            ("Europe/Madrid", "2027-10-31", "02:30", "2027-10-31T00:30:00Z", Some(Note::Twice)),
            ("Europe/Madrid", "2027-10-31", "03:00", "2027-10-31T02:00:00Z", None),
            ("America/New_York", "2027-03-14", "02:30", "2027-03-14T07:00:00Z", Some(Note::Jumped)),
            ("America/New_York", "2027-11-07", "01:30", "2027-11-07T05:30:00Z", Some(Note::Twice)),
            // Half an hour, in the other half of the world.
            ("Australia/Lord_Howe", "2027-10-03", "02:15", "2027-10-02T15:30:00Z", Some(Note::Jumped)),
            ("Australia/Lord_Howe", "2027-04-04", "01:45", "2027-04-03T14:45:00Z", Some(Note::Twice)),
            // A whole day that never was.
            ("Pacific/Apia", "2011-12-30", "08:00", "2011-12-30T10:00:00Z", Some(Note::Jumped)),
            ("UTC", "2028-02-29", "00:00", "2028-02-29T00:00:00Z", None),
        ] {
            assert_eq!(one(z, d, h), Moment { at: at(when), note }, "{z} {d} {h}");
        }
    }

    /// Against somebody who looks at the clock on the wall every minute, for more than a year.
    #[test]
    fn it_is_the_same_as_looking_at_the_clock_every_minute() {
        let (from, to) = (at("2027-01-01T00:00:00Z"), at("2028-03-05T00:00:00Z"));
        for name in ["Europe/Madrid", "America/New_York", "Australia/Lord_Howe", "UTC"] {
            let z = zone(name);
            let plans: Vec<_> = [(&EVERY[..], "02:15"), (&EVERY, "01:30"), (&EVERY, "00:00"), (&[1, 2, 3, 4, 5], "08:00"), (&[7], "23:59"), (&[2], "02:59")]
                .into_iter().map(|(d, h)| (days(d), hour(h))).collect();
            let mut seen = vec![vec![]; plans.len()];
            // Furthest that the clock has been: what it says again when it goes back does not count.
            let mut far = z.0.to_datetime(Timestamp::from_second(from as i64 - 60).unwrap());
            for t in (from..to).step_by(60) {
                let wall = z.0.to_datetime(Timestamp::from_second(t as i64).unwrap());
                if wall <= far {
                    continue;
                }
                for ((d, h), seen) in plans.iter().zip(&mut seen) {
                    let due = |day: Date| day.at(h.0, h.1, 0, 0);
                    if [far.date(), wall.date()].into_iter().any(|x| d.has(x.weekday()) && due(x) > far && due(x) <= wall) {
                        seen.push(t);
                    }
                }
                far = wall;
            }
            for ((d, h), seen) in plans.into_iter().zip(seen) {
                let plan = Plan::Weekly(d, h);
                let (mut t, mut got) = (from - 1, vec![]);
                while let Some(m) = plan.next(&z, t).filter(|m| m.at < to) {
                    got.push(m.at);
                    t = m.at;
                }
                assert_eq!(got, seen, "{name} {plan:?}");
                for two in got.windows(2) {
                    assert_eq!([two[0], two[1] - 1].map(|t| plan.last(&z, t).unwrap().at), [two[0]; 2], "{name} {plan:?}");
                }
            }
        }
    }

    #[test]
    fn once_is_once() {
        let (z, p) = (zone("Europe/Madrid"), Plan::Once(day("2026-12-26"), hour("06:00")));
        let t = at("2026-12-26T05:00:00Z");
        assert_eq!((p.next(&z, t - 1).unwrap().at, p.next(&z, t), p.last(&z, t - 1), p.last(&z, u32::MAX.into()).unwrap().at), (t, None, None, t));
    }
}
