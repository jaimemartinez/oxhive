// Public: NXP PCA9554 data sheet, revision 10
// Spec: docs/engine-specs/ppc64-first.md
//! PCA9554: eight pins, each one an input or an output. An input that nobody is joined to is high.
use super::Chip;
use oxhive_engine_base::state;

const INPUT: usize = 0;
const OUTPUT: usize = 1;
const INVERTED: usize = 2;
const INPUTS: usize = 3;

state! {
    pub struct Pca9554: "pca9554", version 1 {
        /// The first one is worked out.
        registers: [u8; 4],
        register: u8,
        /// The first byte of a round says which register.
        named: bool,
    }
}
impl Default for Pca9554 {
    fn default() -> Self {
        Pca9554::new()
    }
}
impl Pca9554 {
    pub fn new() -> Pca9554 {
        Pca9554 { registers: [0, 0xff, 0, 0xff], register: 0, named: false }
    }
}
impl Chip for Pca9554 {
    fn called(&mut self, reads: bool) {
        if !reads {
            self.named = false;
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        if !std::mem::replace(&mut self.named, true) {
            self.register = byte & 3;
        } else if usize::from(self.register) != INPUT {
            self.registers[usize::from(self.register & 3)] = byte;
        }
        true
    }
    fn read(&mut self) -> u8 {
        match usize::from(self.register & 3) {
            INPUT => (self.registers[INPUTS] | self.registers[OUTPUT]) ^ self.registers[INVERTED],
            n => self.registers[n],
        }
    }
    fn reset(&mut self) {
        *self = Pca9554::new();
    }
    fn check(&self, _: &Self) -> bool {
        self.register < 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_its_pins_say() {
        let mut c = Pca9554::new();
        let mut put = |register: u8, byte: u8| {
            c.called(false);
            c.write(register);
            c.write(byte);
            c.called(false);
            c.write(0);
            c.called(true);
            c.read()
        };
        // All are inputs, and high; then half of them are outputs.
        assert_eq!([put(1, 0), put(3, 0xf0), put(1, 5), put(2, 0x81), put(0, 0)], [0xff, 0xf0, 0xf5, 0x74, 0x74]);
        c.reset();
        assert_eq!(c.read(), 0xff);
    }
}
