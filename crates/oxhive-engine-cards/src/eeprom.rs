// Public: Microchip 93C46B, "1K Microwire Compatible Serial EEPROM" (DS21749); National Semiconductor NM93C46
//! The small memory that a card has for its address and its beginnings: 64 words that go in and out by one wire, bit by bit.
use oxhive_engine_base::state;

state! {
    /// The words are not here: they are of the card.
    #[derive(Copy, Eq, Default)]
    pub struct Serial: "serial eeprom", version 1 {
        chosen: bool,
        clock: bool,
        /// What entered from the first 1 on, and how many bits: that one, two of the order and six of the word.
        order: u16,
        bits: u8,
        /// What goes out, the highest bit first, and how many bits are left of it.
        out: u16,
        left: u8,
        /// What the wire that goes out says.
        pub high: bool,
    }
}

const BITS: u8 = 9;
/// An order to read, before its address.
const READ: u16 = 0b110;

impl Serial {
    /// The three wires that enter are so now. Only when the clock goes up something happens. Orders that write are heard and nothing is done.
    pub fn set(&mut self, chosen: bool, clock: bool, data: bool, words: &[u16; 64]) {
        let up = clock && !self.clock;
        self.clock = clock;
        if !chosen {
            *self = Serial { clock, ..Serial::default() };
            return;
        }
        self.chosen = true;
        if !up {
            return;
        }
        if self.bits < BITS {
            // Nothing begins until the first 1.
            if self.bits > 0 || data {
                self.order = self.order << 1 | u16::from(data);
                self.bits += 1;
            }
            // The wire is of nobody, and so high, until a 0 goes out after the last bit of the address: there are drivers that count the bits of an address by it.
            self.high = self.bits < BITS;
            return;
        }
        if self.order >> 6 != READ {
            // One that writes says that it has ended.
            self.high = true;
            return;
        }
        if self.left == 0 {
            // It goes on with the next one while it is chosen.
            self.out = words[usize::from(self.order & 63)];
            self.order = READ << 6 | (self.order + 1) & 63;
            self.left = 16;
        }
        self.left -= 1;
        self.high = self.out >> self.left & 1 == 1;
    }
}

state! {
    /// One whose card lets the guest write its words.
    #[derive(Copy, Eq, Default)]
    pub struct Writable: "writable serial eeprom", version 1 {
        serial: Serial,
        /// The guest has said that it wants to write.
        allowed: bool,
        /// What entered after the order, and how many bits, up to 16.
        data: u16,
        got: u8,
    }
}

impl Writable {
    /// As [`Serial::set`]. What is written is so when it stops being chosen.
    pub fn set(&mut self, chosen: bool, clock: bool, data: bool, words: &mut [u16; 64]) {
        let s = self.serial;
        let whole = s.bits == BITS;
        if !chosen {
            if s.chosen && whole {
                self.done(words);
            }
            (self.data, self.got) = (0, 0);
        } else if clock && !s.clock && whole && s.order >> 6 != READ && self.got < 16 {
            self.data = self.data << 1 | u16::from(data);
            self.got += 1;
        }
        self.serial.set(chosen, clock, data, words);
    }
    /// What the wire that goes out says: nobody holds it low while it is not chosen.
    pub fn is_high(&self) -> bool {
        !self.serial.chosen || self.serial.high
    }
    fn done(&mut self, words: &mut [u16; 64]) {
        let at = usize::from(self.serial.order & 63);
        let (whole, order) = (self.got == 16, self.serial.order >> 6 & 3);
        match (order, at >> 4) {
            (0, 0) => self.allowed = false,
            (0, 3) => self.allowed = true,
            _ if !self.allowed => {}
            (0, 1) if whole => words.fill(self.data),
            (0, 2) => words.fill(0xffff),
            (1, _) if whole => words[at] = self.data,
            (3, _) => words[at] = 0xffff,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_one_after_another() {
        let words = std::array::from_fn(|n| 0x1234 ^ (n as u16).wrapping_mul(0x0911));
        let mut s = Serial::default();
        let bit = |s: &mut Serial, data| {
            s.set(true, true, data, &words);
            let high = s.high;
            s.set(true, false, false, &words);
            high
        };
        for at in [0u16, 5, 62] {
            // Two zeros before it begins change nothing.
            for b in [false, false, true, true, false] {
                bit(&mut s, b);
            }
            for n in (0..6).rev() {
                // A 0 after the last one only.
                assert_eq!(bit(&mut s, at >> n & 1 == 1), n != 0);
            }
            for next in 0..3 {
                let word = (0..16).fold(0, |w, _| w << 1 | u16::from(bit(&mut s, false)));
                assert_eq!(word, words[usize::from(at + next) % 64]);
            }
            s.set(false, false, false, &words);
        }
    }

    #[test]
    fn words_that_are_written() {
        let mut words = [7; 64];
        let mut s = Writable::default();
        assert!(s.is_high());
        let mut order = |bits: u32, n: u32| {
            let mut out = 0;
            for k in (0..n).rev() {
                s.set(true, false, bits >> k & 1 == 1, &mut words);
                s.set(true, true, bits >> k & 1 == 1, &mut words);
                out = out << 1 | u32::from(s.is_high());
            }
            s.set(false, false, false, &mut words);
            out
        };
        let write = |at: u32, v: u32| (0b101 << 6 | at) << 16 | v;
        let read = |at: u32| (0b110 << 6 | at) << 16;
        order(write(5, 0x1234), 25);
        assert_eq!(order(read(5), 25) & 0xffff, 7, "it was not allowed");
        order(0b1_0011_0000, 9);
        order(write(5, 0x1234), 25);
        order(write(6, 0x1234) >> 1, 24);
        assert_eq!([5, 6].map(|n| order(read(n), 25) & 0xffff), [0x1234, 7], "the second one was not whole");
        order(0b111 << 6 | 5, 9);
        assert_eq!(order(read(5), 25) & 0xffff, 0xffff);
        order(0b1_0000_0000, 9);
        order(write(5, 1), 25);
        assert_eq!(order(read(5), 25) & 0xffff, 0xffff);
    }
}
