// Public: IEEE 802.3, clause 22: the frames by which a PHY is worked with two wires
// Spec: docs/engine-specs/tulip.md
//! The PHY of the card, which the guest works wire by wire.
use oxhive_engine_base::state;

state! {
    pub struct Mii: "tulip mii", version 1 {
        clock: bool,
        /// How many bits of a frame have entered, and the last 32 of them.
        bits: u8,
        frame: u32,
        /// What the wire that goes out says.
        pub high: bool,
        regs: [u16; 32],
    }
}

/// The bits of a frame, and where its data begin: before them are 2 of its beginning, 2 of the order, 5 of the PHY, 5 of the register and 2 to turn around.
const ALL: u8 = 32;
const HEAD: u8 = 14;
const DATA: u8 = 16;

impl Default for Mii {
    fn default() -> Self {
        let mut regs = [0; 32];
        for (n, v) in [(0, 0x3100), (1, 0xf02c), (2, 0x7810), (4, 0x0501), (5, 0x4181), (16, 3), (18, 1), (20, 0x3b40)] {
            regs[n] = v;
        }
        Mii { clock: false, bits: 0, frame: 0, high: true, regs }
    }
}

impl Mii {
    /// The wires that enter are so now. `data` is `None` while the guest lets the PHY speak; `up`: there is a cable.
    pub fn set(&mut self, clock: bool, data: Option<bool>, up: bool) {
        let rises = clock && !self.clock;
        self.clock = clock;
        if !rises {
            return;
        }
        let bit = data.unwrap_or(true);
        self.high = true;
        // Ones until it begins, with a 0 and a 1.
        if self.bits == 0 && bit || self.bits == 1 && !bit {
            return;
        }
        self.frame = self.frame << 1 | u32::from(bit);
        self.bits += 1;
        let done = self.bits;
        let head = if done >= HEAD { self.frame >> (done - HEAD) } else { return };
        let (order, phy, n) = (head >> 10 & 3, head >> 5 & 31, head as usize & 31);
        if order == 2 && (HEAD + 1..ALL).contains(&done) {
            // Each one goes out after the clock that is before it: a 0, and the data.
            let value = if phy == 1 { self.read(n, up) } else { 0 };
            self.high = done >= DATA && value >> (ALL - 1 - done) & 1 == 1;
        }
        if done == ALL {
            if order == 1 && phy == 1 {
                self.write(n, self.frame as u16);
            }
            (self.bits, self.frame) = (0, 0);
        }
    }
    fn read(&self, n: usize, up: bool) -> u16 {
        // Its link, and that both ends have agreed.
        if n == 1 && !up { self.regs[1] & !0x24 } else { self.regs[n] }
    }
    fn write(&mut self, n: usize, value: u16) {
        match n {
            0 if value & 0x8000 != 0 => *self = Mii { clock: self.clock, ..Mii::default() },
            // To agree again goes off by itself, and it ends at once.
            0 => self.regs[0] = value & 0x7d80,
            4 => self.regs[4] = value & 0x2fe0 | 1,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(m: &mut Mii, order: u32, phy: u32, n: u32, data: u16) -> u16 {
        let mut clock = |bit| {
            let before = m.high;
            m.set(false, bit, true);
            m.set(true, bit, true);
            before
        };
        (0..32).for_each(|_| _ = clock(Some(true)));
        let head = 1 << 12 | order << 10 | phy << 5 | n;
        (0..14).rev().for_each(|k| _ = clock(Some(head >> k & 1 == 1)));
        let reads = order == 2;
        (0..2).for_each(|k| _ = clock(if reads { None } else { Some(k == 0) }));
        (0..16).rev().fold(0, |v, k| v << 1 | u16::from(clock(if reads { None } else { Some(data >> k & 1 == 1) })))
    }

    #[test]
    fn a_phy_by_two_wires() {
        let mut m = Mii::default();
        assert_eq!([0, 1, 2, 5, 20].map(|n| work(&mut m, 2, 1, n, 0)), [0x3100, 0xf02c, 0x7810, 0x4181, 0x3b40]);
        assert_eq!(work(&mut m, 2, 3, 1, 0), 0);
        work(&mut m, 1, 1, 4, 0x01e1);
        work(&mut m, 1, 1, 2, 0x1234);
        work(&mut m, 1, 2, 4, 0xffff);
        assert_eq!([4, 2].map(|n| work(&mut m, 2, 1, n, 0)), [0x01e1, 0x7810]);
        work(&mut m, 1, 1, 0, 0x8000);
        assert_eq!(work(&mut m, 2, 1, 4, 0), 0x0501);
    }
}
