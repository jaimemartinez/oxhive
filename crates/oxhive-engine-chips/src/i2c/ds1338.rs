// Spec: docs/engine-specs/e500.md
// Public: Maxim DS1338 data sheet
//! DS1338, a clock with a calendar and 56 bytes that last. It goes with the date of the machine, and what the guest writes is kept as how far it is from it.
use super::Chip;
use crate::rtc::date::{DAY, of_days, to_days};
use oxhive_engine_base::state;

/// All its registers, and where each one is.
const LEN: u8 = 0x40;
const HOUR: usize = 2;
const WEEK: usize = 3;
const CONTROL: usize = 7;
/// Hours of 12, and that it is in the second half of the day.
const TWELVE: u8 = 0x40;
const AFTERNOON: u8 = 0x20;
/// The oscillator was stopped: the guest can only clear it.
const STOPPED: u8 = 0x20;
/// In seconds, some thousands of years: more than all that can be written.
const FARTHEST: i64 = 1 << 40;

state! {
    pub struct Ds1338: "ds1338", version 1 {
        /// How far it is ahead of the date, in seconds, and how much is added to its day of the week.
        ahead: i64,
        week: u8,
        registers: [u8; 64],
        at: u8,
        /// The next byte says where.
        first: bool,
        /// The date, in seconds.
        now: i64,
    }
}
impl Default for Ds1338 {
    fn default() -> Self {
        Ds1338::new()
    }
}

fn digits(n: i64) -> u8 {
    (n / 10 * 16 + n % 10) as u8
}
fn number(b: u8) -> i64 {
    i64::from(b >> 4) * 10 + i64::from(b & 15)
}

impl Ds1338 {
    pub fn new() -> Ds1338 {
        Ds1338 { ahead: 0, week: 0, registers: [0; 64], at: 0, first: false, now: 0 }
    }
    /// Day, second of it, and day of the week, from 1.
    fn time(&self) -> (i64, i64, i64) {
        let all = self.now.saturating_add(self.ahead);
        let day = all.div_euclid(DAY);
        // The first day of 1970 was a Thursday, and a week begins on Sunday.
        (day, all.rem_euclid(DAY), (day + 4 + i64::from(self.week)).rem_euclid(7) + 1)
    }
    /// Takes the time all at once.
    fn take(&mut self) {
        let (days, second, week) = self.time();
        let (year, month, day) = of_days(days);
        let hour = second / 3600;
        let hours = if self.registers[HOUR] & TWELVE != 0 {
            TWELVE | if hour >= 12 { AFTERNOON } else { 0 } | digits((hour + 11) % 12 + 1)
        } else {
            digits(hour)
        };
        let now = [digits(second % 60), digits(second / 60 % 60), hours, digits(week), digits(day), digits(month), digits(year.rem_euclid(100))];
        self.registers[..now.len()].copy_from_slice(&now);
    }
    fn next(&mut self) {
        self.at = (self.at + 1) % LEN;
        if self.at == 0 {
            self.take();
        }
    }
    fn put(&mut self, byte: u8) {
        let at = usize::from(self.at);
        match at {
            WEEK => {
                let (_, _, week) = self.time();
                self.week = (i64::from(self.week) + i64::from(byte & 7) - week).rem_euclid(7) as u8;
            }
            0..CONTROL => {
                let (days, second, _) = self.time();
                let (mut year, mut month, mut day) = of_days(days);
                let (mut hour, mut minute, mut left) = (second / 3600, second / 60 % 60, second % 60);
                match at {
                    0 => left = number(byte & 0x7f),
                    1 => minute = number(byte & 0x7f),
                    HOUR => {
                        self.registers[HOUR] = byte;
                        hour = if byte & TWELVE != 0 { number(byte & 0x1f) % 12 + if byte & AFTERNOON != 0 { 12 } else { 0 } } else { number(byte & 0x3f) };
                    }
                    4 => day = number(byte & 0x3f),
                    5 => month = number(byte & 0x1f),
                    _ => year = 2000 + number(byte),
                }
                // The day of the week goes on as it was.
                let (_, _, week) = self.time();
                let then = to_days(year, month, day) * DAY + hour * 3600 + minute * 60 + left;
                self.ahead = (then - self.now).clamp(-FARTHEST, FARTHEST);
                let (_, _, moved) = self.time();
                self.week = (i64::from(self.week) + week - moved).rem_euclid(7) as u8;
            }
            CONTROL => self.registers[CONTROL] = byte & 0xb3 & (!STOPPED | self.registers[CONTROL]),
            _ => self.registers[at] = byte,
        }
        self.next();
    }
}

impl Chip for Ds1338 {
    fn called(&mut self, reads: bool) {
        self.first = !reads;
        if reads {
            self.take();
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        if std::mem::take(&mut self.first) {
            self.at = byte % LEN;
        } else {
            self.put(byte);
        }
        true
    }
    fn read(&mut self) -> u8 {
        let byte = self.registers[usize::from(self.at)];
        self.next();
        byte
    }
    fn date(&mut self, now: i64) {
        self.now = now;
    }
    fn reset(&mut self) {
        *self = Ds1338::new();
    }
    fn check(&self, _: &Self) -> bool {
        self.at < LEN && self.week < 7 && self.ahead.abs() <= FARTHEST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(c: &mut Ds1338, bytes: &[u8]) {
        c.called(false);
        assert!(bytes.iter().all(|b| c.write(*b)));
    }
    fn read<const N: usize>(c: &mut Ds1338, at: u8) -> [u8; N] {
        write(c, &[at]);
        c.called(true);
        [(); N].map(|()| c.read())
    }

    #[test]
    fn it_goes_with_the_date() {
        let mut c = Ds1338::new();
        // 29 February 2024, a Thursday, at 13:05:09.
        c.date(19_782 * DAY + 13 * 3600 + 5 * 60 + 9);
        assert_eq!(read(&mut c, 0), [0x09, 0x05, 0x13, 5, 0x29, 2, 0x24, 0]);
        write(&mut c, &[2, TWELVE | AFTERNOON | 1]);
        assert_eq!(read(&mut c, 2), [TWELVE | AFTERNOON | 1]);
        c.date(19_782 * DAY + 24 * 3600);
        assert_eq!(read(&mut c, 0), [0, 0, TWELVE | 0x12, 6, 1, 3, 0x24]);
    }

    #[test]
    fn what_is_written_goes_on_from_there() {
        let mut c = Ds1338::new();
        c.date(1_000_000_000);
        write(&mut c, &[0, 0x58, 0x59, 0x23, 2, 0x31, 0x12, 0x25, 0xff, 7]);
        assert_eq!(read(&mut c, 0), [0x58, 0x59, 0x23, 2, 0x31, 0x12, 0x25, 0x93, 7]);
        c.date(1_000_000_003);
        assert_eq!(read(&mut c, 0), [1, 0, 0, 3, 1, 1, 0x26]);
        // What lasts goes round to the time.
        write(&mut c, &[0x3f, 0xaa, 5]);
        assert_eq!(read(&mut c, 0x3f), [0xaa, 5]);
        c.reset();
        assert_eq!((c.ahead, read(&mut c, 0x3f)), (0, [0]));
    }

    /// A guest can write any number in each register, and nothing overflows.
    #[test]
    fn numbers_that_are_no_dates() {
        let mut c = Ds1338::new();
        for byte in 0..=255 {
            for at in 0..8 {
                c.date(if byte % 2 == 0 { i64::MAX / 4 } else { 0 });
                write(&mut c, &[at, byte]);
                read::<8>(&mut c, 0);
                assert!(c.check(&c));
            }
        }
    }
}
