// Spec: docs/engine-specs/i2c-small.md
//! A memory that lasts, as 24C02 or 24C64: one or two bytes of address, the high one first, and then the data.
use super::Chip;
use oxhive_engine_base::{Buffer, Refused, state};

state! {
    pub struct Eeprom: "at24c-eeprom", version 1 {
        bytes: Buffer,
        /// How many bytes has an address, and how many of them have come.
        wide: u8,
        have: u8,
        at: u16,
        writable: bool,
    }
}
impl Eeprom {
    /// With what it begins with. What there is no more of is 0.
    pub fn new(size: usize, wide: u8, writable: bool, begins: &[u8]) -> Result<Eeprom, Refused> {
        if !size.is_power_of_two() || !(2..=1 << 16).contains(&size) || !matches!(wide, 1 | 2) {
            return Err(Refused::new(format!("there is no memory of I2C of {size} bytes with {wide} of address")));
        }
        if begins.len() > size {
            return Err(Refused::new(format!("at24c-eeprom: init rom is larger than rom: {} > {size}", begins.len())));
        }
        let mut e = Eeprom { bytes: Buffer::new(size), wide, have: wide, at: 0, writable };
        e.burn(0, begins);
        Ok(e)
    }
    /// Puts bytes there, from outside.
    pub fn burn(&mut self, at: usize, bytes: &[u8]) {
        if let Some(to) = self.bytes.piece(at, bytes.len()) {
            to.copy_from_slice(bytes);
        }
    }
    fn len(&self) -> usize {
        self.bytes.as_slice().len()
    }
    /// How many bytes are written together: after the last one comes the first one of them.
    fn page(&self) -> u16 {
        match self.len() {
            ..=256 => 8,
            257..=2048 => 16,
            2049..=8192 => 32,
            8193..=32768 => 64,
            _ => 128,
        }
    }
    /// The size is a power of two, and it is never empty.
    fn place(&self) -> usize {
        usize::from(self.at) & self.len().saturating_sub(1)
    }
}
impl Chip for Eeprom {
    fn called(&mut self, reads: bool) {
        if !reads {
            self.have = 0;
        }
    }
    fn write(&mut self, byte: u8) -> bool {
        if self.have < self.wide {
            self.at = if self.have == 0 { byte.into() } else { self.at << 8 | u16::from(byte) };
            self.have += 1;
            return true;
        }
        if self.writable {
            let at = self.place();
            self.burn(at, &[byte]);
        }
        let last = self.page() - 1;
        self.at = self.at & !last | self.at.wrapping_add(1) & last;
        true
    }
    fn read(&mut self) -> u8 {
        // With only a part of an address it does not know where.
        if self.have != 0 && self.have < self.wide {
            return 0xff;
        }
        let byte = self.bytes.as_slice().get(self.place()).copied().unwrap_or(0xff);
        self.at = self.at.wrapping_add(1);
        byte
    }
    fn reset(&mut self) {
        (self.at, self.have) = (0, self.wide);
    }
    fn check(&self, made: &Eeprom) -> bool {
        self.len() == made.len() && self.wide == made.wide && self.writable == made.writable && self.have <= self.wide
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(e: &mut Eeprom, address: &[u8], n: usize) -> Vec<u8> {
        e.called(false);
        address.iter().for_each(|b| _ = e.write(*b));
        e.called(true);
        (0..n).map(|_| e.read()).collect()
    }

    #[test]
    fn it_is_written_and_read() {
        let mut e = Eeprom::new(8192, 2, true, &[1, 2]).unwrap();
        assert_eq!(read(&mut e, &[0, 0], 3), [1, 2, 0]);
        // At the end of a page it goes back to its beginning; a read goes on, and from the end to 0.
        e.called(false);
        [0x1f, 0xfe, 7, 8, 9].iter().for_each(|b| _ = e.write(*b));
        assert_eq!(read(&mut e, &[0x1f, 0xfe], 4), [7, 8, 1, 2]);
        assert_eq!(read(&mut e, &[0x1f, 0xe0], 1), [9]);
        assert_eq!(read(&mut e, &[0x1f], 2), [0xff; 2]);
        // It goes on from where it was, over a reset only what it has.
        read(&mut e, &[0, 0], 1);
        e.called(true);
        assert_eq!(e.read(), 2);
        e.reset();
        e.called(true);
        assert_eq!(e.read(), 1);
        let mut fixed = Eeprom::new(256, 1, false, &[5]).unwrap();
        fixed.called(false);
        [0, 6].iter().for_each(|b| _ = fixed.write(*b));
        assert_eq!(read(&mut fixed, &[0], 1), [5]);
    }

    #[test]
    fn one_that_there_is_not_is_refused() {
        for (size, wide, begins) in [(0, 1, 0), (1, 1, 0), (300, 1, 0), (1 << 17, 2, 0), (256, 0, 0), (256, 3, 0), (256, 1, 257)] {
            assert!(Eeprom::new(size, wide, true, &vec![0; begins]).is_err());
        }
    }
}
