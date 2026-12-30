// Own
//! `-rtc`: from which date the clock of the guest starts, and what it follows.
use crate::line::Values;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use oxhive_engine_base::clock::{Clock, Dates};
use oxhive_engine_base::Ns;
use oxhive_engine_chips::rtc::{Follows, Setup};
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::objects::Object;
use oxhive_engine_talk::qmp::Fault;
use std::sync::{Arc, Weak};

const DAY: i64 = 86400;

/// What the date of the guest is counted from.
#[derive(Clone, Default)]
pub struct Dated {
    /// It goes on evenly from the start, whatever happens to that of the node.
    steady: bool,
    /// The guest sees the time of this zone.
    zone: Option<TimeZone>,
    /// How many seconds before that of the node the date was that was asked for.
    behind: i64,
}

impl Dated {
    /// Before the first reset.
    pub fn begin(&self, clock: &Clock) {
        if self.steady {
            clock.set_dates(Dates::Steady(clock.date()));
        }
    }
    /// What `RTC_CHANGE` says when the guest leaves its clock `ahead` of that of the machine.
    pub fn changed(&self, ahead: i64, clock: &Clock) -> i64 {
        let guest = i64::try_from(clock.date().0 / Ns::SECOND).unwrap_or(i64::MAX).saturating_add(ahead);
        let guest = self.zone.as_ref().map_or(guest, |zone| {
            // Its own hour says which one of the two of the year it is, but for the one when it changes.
            let first = guest.saturating_sub(offset(zone, guest));
            guest.saturating_sub(offset(zone, first))
        });
        guest.saturating_sub(node()).saturating_add(self.behind)
    }
}

fn node() -> i64 {
    Timestamp::now().as_second()
}
/// How many seconds that zone is ahead then.
fn offset(zone: &TimeZone, at: i64) -> i64 {
    Timestamp::from_second(at).map_or(0, |at| zone.to_offset(at).seconds().into())
}
/// The zone of the node: what `TZ` says, a name or a rule, and without it the file of the system. If neither can be read, it is that of Greenwich, as in the C library.
fn zone() -> TimeZone {
    let file = |path: &str| TimeZone::tzif(path, &std::fs::read(path).ok()?).ok();
    let found = match std::env::var("TZ") {
        Err(_) => file("/etc/localtime"),
        Ok(text) => {
            let name = text.strip_prefix(':').unwrap_or(&text);
            if name.starts_with('/') { file(name) } else { TimeZone::get(name).or_else(|_| TimeZone::posix(name)).ok() }
        }
    };
    found.unwrap_or(TimeZone::UTC)
}

/// The clock with battery in the tree: its `date`, that `/machine` has too as `rtc-time`.
pub struct Battery {
    machine: Weak<oxhive_engine_base::Machine>,
    slot: Arc<oxhive_engine_base::Slot>,
    setup: Setup,
}
impl Battery {
    pub fn new(machine: &Arc<oxhive_engine_base::Machine>, setup: Option<Setup>) -> Option<Battery> {
        let setup = setup.unwrap_or(Setup { base_year: 2000, ..Setup::default() });
        Some(Battery { slot: machine.slot("rtc")?, machine: Arc::downgrade(machine), setup })
    }
    pub fn date(&self) -> Result<Json, Fault> {
        let gone = || Fault::from("the machine is no more");
        let machine = self.machine.upgrade().ok_or_else(gone)?;
        let [year, month, day, hour, minute, second] = oxhive_engine_chips::rtc::time(&machine.take_one(&self.slot), &self.setup, &machine.clock).map_err(|e| Fault::from(e.to_string()))?;
        Ok(object([("tm_year", (year - 1900).into()), ("tm_mon", (month - 1).into()), ("tm_mday", day.into()), ("tm_hour", hour.into()), ("tm_min", minute.into()), ("tm_sec", second.into())]))
    }
}
impl Object for Battery {
    fn kind(&self) -> &str {
        "mc146818rtc"
    }
    fn properties(&self) -> Vec<oxhive_engine_talk::objects::Property> {
        vec![oxhive_engine_talk::objects::Property::new("date", "struct tm")]
    }
    fn get(&self, _: &str) -> Result<Json, Fault> {
        self.date()
    }
}

pub fn read(v: &Values) -> Result<(Setup, Dated), String> {
    v.of_group("rtc")?;
    let mut dates = Dated::default();
    let mut setup = Setup { base_year: 2000, ..Setup::default() };
    match v.get("clock") {
        None | Some("host") => {}
        Some("vm") => setup.follows = Follows::Machine,
        Some("rt") => dates.steady = true,
        Some(other) => return Err(format!("invalid option value '{other}'")),
    }
    match v.get("driftfix") {
        None | Some("none") => {}
        Some("slew") => setup.slew = true,
        Some(other) => return Err(format!("invalid option value '{other}'")),
    }
    match v.get("base") {
        None | Some("utc") => {}
        Some("localtime") => {
            let zone = zone();
            setup.offset = offset(&zone, node());
            dates.zone = Some(zone);
        }
        Some(text) => {
            let start = date(text).ok_or("invalid datetime format")?;
            setup.start = Some(start);
            dates.behind = node() - start;
        }
    }
    Ok((setup, dates))
}

/// `2006-06-17` or `2006-06-17T16:01:21`, in seconds since 1970.
fn date(text: &str) -> Option<i64> {
    let numbers = |text: &str, by: char| -> Option<[i64; 3]> {
        let all: Option<Vec<i64>> = text.split(by).map(|n| n.parse::<u16>().ok().filter(|_| n.bytes().all(|b| b.is_ascii_digit())).map(i64::from)).collect();
        all?.try_into().ok()
    };
    let (day, time) = text.split_once('T').unwrap_or((text, "0:0:0"));
    let ([year, month, day], [hour, minute, second]) = (numbers(day, '-')?, numbers(time, ':')?);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let leaps = year % 4 == 0 && year % 100 != 0 || year % 400 == 0;
    let of = |month: i64| match month {
        2 => 28 + i64::from(leaps),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=of(month)).contains(&day) {
        return None;
    }
    // The leap days until the beginning of a year.
    let extra = |year: i64| (year - 1) / 4 - (year - 1) / 100 + (year - 1) / 400;
    let days = (year - 1970) * 365 + extra(year) - extra(1970) + (1..month).map(of).sum::<i64>() + day - 1;
    Some(days * DAY + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_in_seconds() {
        assert_eq!(date("1970-01-01"), Some(0));
        assert_eq!(date("2000-03-01T00:00:01"), Some(951_868_801));
        assert_eq!(date("2006-06-17T16:01:21"), Some(1_150_560_081));
        for wrong in ["", "now", "2006-06", "2006-02-29", "2006-13-01", "2006-06-17T24:00:00", "2006-06-17T1:2", "+2006-06-17", "1969-12-31"] {
            assert_eq!(date(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn what_is_asked_of_it() {
        let of = |text: &str| read(&Values::of(text, None)).map(|(s, _)| (s.follows, s.start, s.slew));
        assert_eq!(of("base=utc"), Ok((Follows::Node, None, false)));
        assert_eq!(of("clock=vm,driftfix=slew,base=1970-01-02"), Ok((Follows::Machine, Some(DAY), true)));
        assert_eq!((of("clock=rt"), read(&Values::of("clock=rt", None)).unwrap().1.steady), (Ok((Follows::Node, None, false)), true));
        for wrong in ["clock=x", "base=x", "driftfix=x", "x=y"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn how_far_the_guest_has_put_it() {
        let clock = Clock::new(true);
        let near = |n: i64, wanted: i64| assert!((n - wanted).abs() <= 1, "{n} {wanted}");
        near(Dated::default().changed(7, &clock), 7);
        // The guest has the date that was asked for, a day before that of the node, and then an hour more.
        near(Dated { behind: DAY, ..Dated::default() }.changed(-DAY + 3600, &clock), 3600);
        // It has the time of its zone, and that is no change.
        let zone = TimeZone::posix("XXX-2").unwrap();
        assert_eq!(offset(&zone, 0), 7200);
        near(Dated { zone: Some(zone), ..Dated::default() }.changed(7200 + 5, &clock), 5);
        // One that is steady does not follow the node.
        clock.set_dates(Dates::Node);
        Dated { steady: true, ..Dated::default() }.begin(&clock);
        let before = clock.date();
        clock.set(Ns(Ns::SECOND)).unwrap();
        assert_eq!(clock.date().since(before), Ns::SECOND);
    }
}
