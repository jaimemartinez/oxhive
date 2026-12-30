// Own
//! `-rtc`: from which date the clock of the guest starts, and what it follows.
use crate::line::Values;
use oxhive_engine_chips::rtc::{Follows, Setup};

const DAY: i64 = 86400;

pub fn read(v: &Values) -> Result<Setup, String> {
    v.only(&["base", "clock", "driftfix"])?;
    let mut setup = Setup { base_year: 2000, ..Setup::default() };
    match v.get("clock") {
        None | Some("host") => {}
        Some("vm") => setup.follows = Follows::Machine,
        Some("rt") => return Err("clock=rt is not there yet".into()),
        Some(other) => return Err(format!("invalid option value '{other}'")),
    }
    match v.get("driftfix") {
        None | Some("none") => {}
        Some("slew") => setup.slew = true,
        Some(other) => return Err(format!("invalid option value '{other}'")),
    }
    match v.get("base") {
        None | Some("utc") => {}
        Some("localtime") => return Err("base=localtime is not there yet".into()),
        Some(text) => setup.start = Some(date(text).ok_or("invalid datetime format")?),
    }
    Ok(setup)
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
        let of = |text: &str| read(&Values::of(text, None)).map(|s| (s.follows, s.start, s.slew));
        assert_eq!(of("base=utc"), Ok((Follows::Node, None, false)));
        assert_eq!(of("clock=vm,driftfix=slew,base=1970-01-02"), Ok((Follows::Machine, Some(DAY), true)));
        for wrong in ["clock=x", "base=x", "driftfix=x", "x=y"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
