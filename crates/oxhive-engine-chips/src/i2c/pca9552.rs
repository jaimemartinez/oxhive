// Public: NXP PCA9552 data sheet, revision 7
// Spec: docs/engine-specs/ppc64-first.md
//! PCA9552: sixteen outputs for lights, that also say how their pins are. One that nobody pulls down is high.
use super::Chip;
use oxhive_engine_base::state;

const REGISTERS: usize = 10;
/// The first of the four that say what each output does, two bits each.
const SELECTORS: usize = 6;
/// The next byte is of the next register.
const GOES_ON: u8 = 0x10;

state! {
    pub struct Pca9552: "pca9552", version 1 {
        /// For each pin, the one that it is joined to outside of the chip.
        joined: [Option<u8>; 16],
        /// The first two are worked out.
        registers: [u8; 10],
        control: u8,
        /// The first byte of a round says which register.
        named: bool,
    }
}
impl Default for Pca9552 {
    fn default() -> Self {
        Pca9552::new()
    }
}
impl Pca9552 {
    pub fn new() -> Pca9552 {
        Pca9552 { joined: [None; 16], registers: [0, 0, 0, 0x80, 0, 0x80, 0x55, 0x55, 0x55, 0x55], control: 0, named: false }
    }
    /// The second pin is as the first one, unless the chip pulls it down.
    pub fn joining(mut self, from: u8, to: u8) -> Pca9552 {
        if let Some(j) = self.joined.get_mut(usize::from(to)).filter(|_| from < 16) {
            *j = Some(from);
        }
        self
    }
    /// The output is on, and so its pin is low. One that blinks is taken as let go.
    fn pulls(&self, pin: u8) -> bool {
        self.registers[SELECTORS + usize::from(pin / 4)] >> (pin % 4 * 2) & 3 == 0
    }
    fn is_high(&self, pin: u8) -> bool {
        // No further than one wire: the ones of a circle would never end.
        !self.pulls(pin) && self.joined[usize::from(pin)].is_none_or(|from| !self.pulls(from))
    }
    fn register(&self, n: usize) -> u8 {
        match n {
            0 | 1 => (0..8).filter(|bit| self.is_high(n as u8 * 8 + bit)).fold(0, |all, bit| all | 1 << bit),
            _ => self.registers[n],
        }
    }
    /// The register that the control names, and the next one for the next byte. `None` if there is none.
    fn next(&mut self) -> Option<usize> {
        let n = usize::from(self.control & 0xf);
        if n < REGISTERS && self.control & GOES_ON != 0 {
            self.control = GOES_ON | ((n + 1) % REGISTERS) as u8;
        }
        Some(n).filter(|n| *n < REGISTERS)
    }
}
impl Chip for Pca9552 {
    fn called(&mut self, reads: bool) {
        if !reads {
            self.named = false;
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        if !std::mem::replace(&mut self.named, true) {
            self.control = byte & (GOES_ON | 0xf);
        } else if let Some(n @ 2..) = self.next() {
            self.registers[n] = byte;
        }
        true
    }
    fn read(&mut self) -> u8 {
        self.next().map_or(0xff, |n| self.register(n))
    }
    fn reset(&mut self) {
        *self = Pca9552 { joined: self.joined, ..Pca9552::new() };
    }
    fn check(&self, made: &Self) -> bool {
        self.joined == made.joined && self.control & !(GOES_ON | 0xf) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(c: &mut Pca9552, control: u8) -> [u8; 2] {
        c.called(false);
        c.write(control);
        c.called(true);
        [c.read(), c.read()]
    }

    #[test]
    fn a_pin_that_is_joined_follows() {
        let mut c = Pca9552::new().joining(0, 5).joining(4, 9);
        assert_eq!(read(&mut c, 0x10), [0xff, 0xff]);
        for byte in [6, 0x54] {
            if byte == 6 {
                c.called(false);
            }
            c.write(byte);
        }
        assert_eq!(read(&mut c, 0), [0xde, 0xde]);
        // Output 4 is in the next register.
        for byte in [7, 0x54] {
            if byte == 7 {
                c.called(false);
            }
            c.write(byte);
        }
        assert_eq!(read(&mut c, 0x10), [0xce, 0xfd]);
        c.reset();
        assert_eq!(read(&mut c, 0x10), [0xff, 0xff]);
    }

    #[test]
    fn it_goes_round_its_registers() {
        let mut c = Pca9552::new();
        assert_eq!(read(&mut c, 0x19), [0x55, 0xff]);
        assert_eq!(read(&mut c, 0x3), [0x80, 0x80]);
        assert_eq!(read(&mut c, 0x1f), [0xff, 0xff]);
        // How a pin is is not written.
        c.called(false);
        assert!(c.write(0) && c.write(0));
        assert_eq!(read(&mut c, 0), [0xff, 0xff]);
    }
}
