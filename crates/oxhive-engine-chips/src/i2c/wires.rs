// Public: NXP, "UM10204, I2C-bus specification and user manual"
//! The two wires of a bus of I2C that a guest moves by hand, one bit at a time: who listens at the other end, and gives each whole byte to the bus.
use super::Bus;
use oxhive_engine_base::{choice, state};

choice! {
    pub enum Step {
        /// Nobody is spoken to.
        Quiet = 0,
        /// The bits come from the guest: the first byte of a round, and the others.
        Calls = 1,
        Takes = 2,
        /// It has answered whether it took the byte, and what comes then: nothing, more from the guest, or bytes for it.
        Refused = 3,
        Taken = 4,
        Reads = 5,
        /// The bits go to the guest, and then it answers.
        Gives = 6,
        Asks = 7,
    }
}

state! {
    pub struct Wires: "i2c-wires", version 1 {
        /// As the guest has them.
        clock: bool,
        data: bool,
        /// What this end does with the data: low, or let go.
        ours: bool,
        step: Step,
        /// The byte that passes, and how many of its bits have.
        byte: u8,
        bits: u8,
        /// The guest wants another one.
        more: bool,
    }
}
impl Default for Wires {
    fn default() -> Self {
        Wires::new()
    }
}

impl Wires {
    pub const fn new() -> Wires {
        Wires { clock: true, data: true, ours: true, step: Step::Quiet, byte: 0, bits: 0, more: false }
    }
    pub fn check(&self) -> bool {
        self.bits <= 8
    }
    /// How the wire of data is, that is low while anybody has it low.
    pub fn level(&self) -> bool {
        self.data && self.ours
    }
    /// The guest moves the data. While the clock is high, that begins a round or ends it.
    pub fn data(&mut self, bus: &mut Bus, high: bool) -> bool {
        let was = std::mem::replace(&mut self.data, high);
        if self.clock && was != high {
            self.ours = true;
            (self.byte, self.bits) = (0, 0);
            if high {
                bus.stop();
                self.step = Step::Quiet;
            } else {
                self.step = Step::Calls;
            }
        }
        self.level()
    }
    pub fn clock(&mut self, bus: &mut Bus, high: bool) -> bool {
        if std::mem::replace(&mut self.clock, high) != high {
            if high { self.rises() } else { self.falls(bus) }
        }
        self.level()
    }
    /// Each end looks at what the other one says.
    fn rises(&mut self) {
        match self.step {
            Step::Calls | Step::Takes if self.bits < 8 => {
                self.byte = self.byte << 1 | u8::from(self.data);
                self.bits += 1;
            }
            Step::Asks => self.more = !self.data,
            _ => {}
        }
    }
    /// Each end says the next thing.
    fn falls(&mut self, bus: &mut Bus) {
        match self.step {
            Step::Calls | Step::Takes if self.bits == 8 => {
                let reads = self.step == Step::Calls && self.byte & 1 != 0;
                let taken = if self.step == Step::Calls { bus.start(self.byte >> 1, reads) } else { bus.write(self.byte) };
                self.step = match (taken, reads) {
                    (false, _) => Step::Refused,
                    (true, false) => Step::Taken,
                    (true, true) => Step::Reads,
                };
                self.ours = !taken;
            }
            Step::Refused => self.step = Step::Quiet,
            Step::Taken => {
                self.ours = true;
                (self.byte, self.bits) = (0, 0);
                self.step = Step::Takes;
            }
            Step::Reads => self.give(bus),
            Step::Gives => {
                self.bits = (self.bits + 1).min(8);
                self.ours = self.bits >= 8 || self.byte << self.bits & 0x80 != 0;
                if self.bits >= 8 {
                    self.step = Step::Asks;
                }
            }
            Step::Asks if self.more => self.give(bus),
            Step::Asks => self.step = Step::Quiet,
            _ => {}
        }
    }
    fn give(&mut self, bus: &mut Bus) {
        self.byte = bus.read();
        self.bits = 0;
        self.ours = self.byte & 0x80 != 0;
        self.step = Step::Gives;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::ds1338::Ds1338;

    /// A guest that moves the wires.
    struct Guest(Wires, Bus);
    impl Guest {
        fn data(&mut self, high: bool) {
            self.0.data(&mut self.1, high);
        }
        /// A whole turn of the clock, and what the data was in it.
        fn turn(&mut self, high: bool) -> bool {
            self.data(high);
            let was = self.0.clock(&mut self.1, true);
            self.0.clock(&mut self.1, false);
            was
        }
        fn begin(&mut self) {
            self.data(true);
            self.0.clock(&mut self.1, true);
            self.data(false);
            self.0.clock(&mut self.1, false);
        }
        fn end(&mut self) {
            self.data(false);
            self.0.clock(&mut self.1, true);
            self.data(true);
        }
        /// Whether it was taken.
        fn send(&mut self, byte: u8) -> bool {
            for n in (0..8).rev() {
                self.turn(byte >> n & 1 != 0);
            }
            !self.turn(true)
        }
        fn read(&mut self, more: bool) -> u8 {
            let byte = (0..8).fold(0, |b, _| b << 1 | u8::from(self.turn(true)));
            self.turn(!more);
            byte
        }
    }
    fn guest() -> Guest {
        let mut bus = Bus::new();
        bus.chip(0x68, None, Ds1338::new()).unwrap();
        Guest(Wires::new(), bus)
    }

    #[test]
    fn a_chip_is_written_and_read() {
        let mut g = guest();
        g.begin();
        assert!([0xd0, 8, 0x5a, 0xa5, 0x81].into_iter().all(|b| g.send(b)));
        g.end();
        g.begin();
        assert!(g.send(0xd0) && g.send(8));
        // It begins again without an end.
        g.begin();
        assert!(g.send(0xd1));
        assert_eq!([g.read(true), g.read(true), g.read(false)], [0x5a, 0xa5, 0x81]);
        g.end();
        assert!(!g.1.busy());
    }

    #[test]
    fn nobody_answers() {
        let mut g = guest();
        g.begin();
        assert!(!g.send(0xa0) && !g.send(8));
        g.end();
        g.begin();
        assert!(!g.send(0xa1));
        assert_eq!(g.read(true), 0xff);
    }

    /// Whatever it does, it stays in what can be.
    #[test]
    fn wires_moved_without_order() {
        let (mut g, mut n) = (guest(), 1u32);
        for _ in 0..200_000 {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if n >> 30 == 0 { g.data(n >> 20 & 1 != 0) } else { g.0.clock(&mut g.1, n >> 21 & 1 != 0); }
            assert!(g.0.check());
        }
    }
}
