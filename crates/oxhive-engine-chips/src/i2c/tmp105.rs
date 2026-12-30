// Spec: docs/engine-specs/i2c-sensors.md
// Public: Texas Instruments TMP105 data sheet, SLLS648
//! TMP105, a thermometer. How hot it is is said from outside, in thousandths of a degree. Its alarm is worked out, and there is no line for it yet.
use super::Chip;
use oxhive_engine_base::state;

/// What it can be given, in thousandths.
pub const LEAST: i64 = -128_000;
pub const MOST: i64 = 127_999;

mod config {
    pub const STOPPED: u8 = 1;
    /// The alarm goes on at both limits, and off when it is read.
    pub const BOTH: u8 = 2;
    pub const ONCE: u8 = 0x80;
}

state! {
    pub struct Tmp105: "tmp105", version 1 {
        /// In 256 parts of a degree, and so are the limits, the low one first.
        heat: i16,
        limits: [i16; 2],
        config: u8,
        register: u8,
        /// How many bytes have passed in this round, and the first one of two.
        passed: u8,
        high: u8,
        alarm: bool,
        /// It has reached the high limit, and what is waited for is that it falls under the low one.
        falls: bool,
    }
}
impl Default for Tmp105 {
    fn default() -> Self {
        Tmp105::new()
    }
}
impl Tmp105 {
    pub fn new() -> Tmp105 {
        Tmp105 { heat: 0, limits: [0x4b00, 0x5000], config: 0, register: 0, passed: 0, high: 0, alarm: false, falls: false }
    }
    /// It measures, and looks at its limits.
    fn look(&mut self, once: bool) {
        if self.config & config::STOPPED != 0 && !once {
            return;
        }
        let crosses = if self.falls { self.heat < self.limits[0] } else { self.heat >= self.limits[1] };
        if crosses {
            self.falls = !self.falls;
            self.alarm = self.falls || self.config & config::BOTH != 0;
        }
    }
    fn value(&self) -> [u8; 2] {
        match self.register {
            0 => (self.heat & (0xff80_u16 as i16 >> (self.config >> 5 & 3))).to_be_bytes(),
            1 => [self.config, 0xff],
            n => self.limits[usize::from(n & 1)].to_be_bytes(),
        }
    }
}
impl Chip for Tmp105 {
    fn called(&mut self, reads: bool) {
        self.passed = 0;
        if reads && self.config & config::BOTH != 0 {
            self.alarm = false;
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        let n = self.passed;
        self.passed = n.saturating_add(1);
        match (n, self.register) {
            (0, _) => self.register = byte & 3,
            (1, 1) => {
                self.config = byte & !config::ONCE;
                self.look(byte & config::ONCE != 0);
            }
            (1, 2 | 3) => self.high = byte,
            (2, 2 | 3) => {
                self.limits[usize::from(self.register & 1)] = i16::from_be_bytes([self.high, byte & 0xf0]);
                self.look(false);
            }
            _ => {}
        }
        true
    }
    fn read(&mut self) -> u8 {
        let n = self.passed;
        self.passed = n.saturating_add(1);
        self.value().get(usize::from(n)).copied().unwrap_or(0xff)
    }
    /// It is as hot as it was.
    fn reset(&mut self) {
        *self = Tmp105 { heat: self.heat, ..Tmp105::new() };
        self.look(false);
    }
    fn check(&self, _made: &Tmp105) -> bool {
        self.register < 4
    }
    fn get(&self, _n: usize) -> i64 {
        i64::from(self.heat) * 1000 / 256
    }
    fn set(&mut self, _n: usize, value: i64) {
        self.heat = (value.clamp(LEAST, MOST) * 256 / 1000) as i16;
        self.look(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(t: &mut Tmp105, register: u8) -> [u8; 3] {
        t.called(false);
        t.write(register);
        t.called(true);
        [t.read(), t.read(), t.read()]
    }
    fn write(t: &mut Tmp105, bytes: &[u8]) {
        t.called(false);
        bytes.iter().for_each(|b| _ = t.write(*b));
    }

    #[test]
    fn it_says_how_hot_it_is() {
        let mut t = Tmp105::new();
        assert_eq!([0, 1, 2, 3].map(|r| read(&mut t, r)), [[0, 0, 0xff], [0, 0xff, 0xff], [0x4b, 0, 0xff], [0x50, 0, 0xff]]);
        t.set(0, 20_938);
        for (config, low) in [(0x60, 0xf0), (0, 0x80), (0x20, 0xc0), (0x40, 0xe0)] {
            write(&mut t, &[1, config]);
            assert_eq!(read(&mut t, 0), [0x14, low, 0xff]);
        }
        assert!((t.get(0) - 20_938).abs() < 32);
        t.set(0, -1_500);
        write(&mut t, &[1, 0x60]);
        assert_eq!(read(&mut t, 0), [0xfe, 0x80, 0xff]);
        for (register, to) in [(2, 0x1234_u16), (3, 0x4231)] {
            let [high, low] = to.to_be_bytes();
            write(&mut t, &[register, high, low]);
            assert_eq!(read(&mut t, register), [high, low & 0xf0, 0xff]);
        }
        t.set(0, i64::MAX);
        assert_eq!(t.get(0), 127_996);
        t.set(0, i64::MIN);
        assert_eq!(t.get(0), -128_000);
    }

    #[test]
    fn its_alarm_goes_on_and_off() {
        let mut t = Tmp105::new();
        let mut heat = |t: &mut Tmp105, degrees: i64| {
            t.set(0, degrees * 1000);
            t.alarm
        };
        assert_eq!([79, 80, 76, 74, 79].map(|d| heat(&mut t, d)), [false, true, true, false, false]);
        // At both, and off when it is read.
        write(&mut t, &[1, 2]);
        assert!(heat(&mut t, 80));
        read(&mut t, 0);
        assert!(!t.alarm && !heat(&mut t, 90) && heat(&mut t, 70));
        // Stopped it does not look, but once if it is asked to.
        read(&mut t, 0);
        write(&mut t, &[1, 1]);
        assert!(!heat(&mut t, 90));
        write(&mut t, &[1, 0x81]);
        assert_eq!((t.alarm, read(&mut t, 1)[0]), (true, 1));
        t.reset();
        assert_eq!((t.alarm, t.get(0)), (true, 90_000));
    }
}
