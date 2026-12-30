// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: STMicroelectronics, M41T80 data sheet
//! M41T80, a clock with a calendar. It says the date of the machine, and what a guest writes changes nothing.
use super::Chip;
use crate::rtc::date::{DAY, of_days};
use oxhive_engine_base::state;

state! {
    pub struct M41t80: "m41t80", version 1 {
        /// The register that comes next. `None`: none was said in this round.
        at: Option<u8>,
        /// The date, in seconds.
        now: i64,
    }
}
impl Default for M41t80 {
    fn default() -> Self {
        M41t80::new()
    }
}

impl M41t80 {
    pub fn new() -> M41t80 {
        M41t80 { at: None, now: 0 }
    }
    fn register(&self, n: u8) -> u8 {
        let (day, second) = (self.now.div_euclid(DAY), self.now.rem_euclid(DAY));
        let (year, month, date) = of_days(day);
        let value = match n {
            1 => second % 60,
            2 => second / 60 % 60,
            3 => second / 3600,
            // The first day of 1970 was a Thursday, and a week begins on Sunday.
            4 => (day + 4).rem_euclid(7) + 1,
            5 => date,
            6 => month,
            7 => year.rem_euclid(100),
            _ => 0,
        };
        (value / 10 * 16 + value % 10) as u8
    }
}

impl Chip for M41t80 {
    fn called(&mut self, reads: bool) {
        if !reads {
            self.at = None;
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        self.at = Some(self.at.map_or(byte, |at| at.saturating_add(1)));
        true
    }
    fn read(&mut self) -> u8 {
        let at = self.at.unwrap_or(0);
        self.at = Some(at.saturating_add(1));
        self.register(at)
    }
    fn date(&mut self, now: i64) {
        self.now = now;
    }
    fn reset(&mut self) {
        *self = M41t80::new();
    }
    fn check(&self, _: &Self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_the_date() {
        let mut c = M41t80::new();
        // 29 February 2024, a Thursday, at 13:05:09.
        c.date(19_782 * DAY + 13 * 3600 + 5 * 60 + 9);
        c.called(false);
        // The second byte only moves it forward.
        assert!(c.write(0) && c.write(0x55));
        c.called(true);
        assert_eq!([(); 8].map(|()| c.read()), [0x09, 0x05, 0x13, 5, 0x29, 2, 0x24, 0]);
        c.reset();
        c.called(true);
        assert_eq!([c.read(), c.read()], [0, 0]);
        for now in [i64::MAX / 2, i64::MIN / 2] {
            c.date(now);
            (0..300).for_each(|_| assert!(c.read() <= 0x99));
        }
    }
}
