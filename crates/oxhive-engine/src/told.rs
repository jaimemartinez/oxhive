// Own
// Spec: docs/engine-specs/command-line.md
//! What is told to whoever started the program, with what `-msg` puts before it.
use crate::line::Values;
use std::io::Write;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Default, PartialEq)]
pub struct How {
    time: bool,
    name: Option<String>,
}
static HOW: OnceLock<How> = OnceLock::new();

impl How {
    /// `name` is that of the machine.
    pub fn read(text: &str, name: Option<&str>) -> Result<How, String> {
        let v = Values::of(text, None);
        v.of_group("msg")?;
        let (time, named) = (v.yes("timestamp")? == Some(true), v.yes("guest-name")? == Some(true));
        Ok(How { time, name: name.filter(|_| named).map(String::from) })
    }
    /// For all that is told from now on.
    pub fn set(self) {
        let _ = HOW.set(self);
    }
    fn before(&self, now: Duration) -> String {
        let time = if self.time { date(now) + " " } else { String::new() };
        time + &self.name.iter().map(|n| format!("{n} ")).collect::<String>()
    }
}

/// `2006-06-17T16:01:21.000123Z`.
fn date(since_1970: Duration) -> String {
    let (mut days, second) = (since_1970.as_secs() / 86400, since_1970.as_secs() % 86400);
    // 400 years always have as many days.
    let mut year = 1970 + days / 146_097 * 400;
    days %= 146_097;
    let leap = |y: u64| u64::from(y.is_multiple_of(4) && !y.is_multiple_of(100) || y.is_multiple_of(400));
    while days >= 365 + leap(year) {
        days -= 365 + leap(year);
        year += 1;
    }
    let mut month = 1;
    for long in [31, 28 + leap(year), 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if days < long {
            break;
        }
        days -= long;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z", days + 1, second / 3600, second / 60 % 60, second % 60, since_1970.subsec_micros())
}

pub fn before() -> String {
    HOW.get().map(|h| h.before(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default())).unwrap_or_default()
}

/// In one piece, so that whoever reads it never finds half a line.
pub fn line(text: String) {
    let _ = std::io::stderr().write_all(text.as_bytes());
}
/// One line, for a person.
macro_rules! tell {
    ($($what:tt)*) => { $crate::told::line(format!("{}{}\n", $crate::told::before(), format_args!($($what)*))) };
}
pub(crate) use tell;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_before() {
        for (at, wanted) in [(0, "1970-01-01T00:00:00.000000Z"), (951_782_399, "2000-02-28T23:59:59.000000Z"), (951_782_400, "2000-02-29T00:00:00.000000Z"), (1_150_560_081, "2006-06-17T16:01:21.000000Z"), (1_735_689_599, "2024-12-31T23:59:59.000000Z")] {
            assert_eq!(date(Duration::from_secs(at)), wanted);
        }
        let how = How::read("timestamp=on,guest-name=on", Some("a")).unwrap();
        assert_eq!(how.before(Duration::from_micros(7)), "1970-01-01T00:00:00.000007Z a ");
        assert_eq!(How::read("guest-name=on", None).unwrap().before(Duration::ZERO), "");
        assert!(How::read("x=on", None).is_err() && How::read("guest-name=x", Some("a")).is_err());
    }
}
