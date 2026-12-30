// Public: Intel I/O Controller Hub 9 (ICH9) Family Datasheet, 316972, 13.9
// Spec: docs/engine-specs/acpi-devices.md
//! The watchdog of ICH9 (TCO): a count that the guest has to load again before it ends. The first time that it ends it is told by SMI; the second in a row it bites.
//!
//! Different from QEMU 10.0.16: a reset of the machine clears it, with its lock, as in the chip; the bits of its state are cleared by writing 1; and the second byte of each
//! register is read and written by itself.
use crate::regs::number;
use oxhive_engine_base::{Ns, Size, state};

/// How long a count is.
const COUNT: u64 = 600_000_000;
pub(crate) const LEN: usize = 32;

const TO_SMI: usize = 2;
const FROM_SMI: usize = 3;

/// In the first state.
const BY_PROGRAM: u16 = 1 << 1;
const BY_SMI: u16 = 1 << 2;
const ENDED: u16 = 1 << 3;
/// In the second one.
const TWICE: u16 = 1 << 1;
const BITTEN: u16 = 1 << 2;
/// In the control.
const NOW: u16 = 1 << 8;
const HALT: u16 = 1 << 11;
const LOCK: u16 = 1 << 12;

state! {
    pub struct Tco: "ich9-tco", version 1 {
        /// What was written to load it.
        load: u16,
        /// To the program of SMI, and from it.
        data: [u8; 2],
        status: [u16; 2],
        control: [u16; 2],
        /// Two messages and one of the state of the guest, that nobody looks at.
        notes: [u16; 2],
        interrupt: u8,
        value: u16,
        /// When the count ends, if it runs.
        end: Option<Ns>,
        /// It has ended once, and nobody has loaded it since.
        once: bool,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Asks {
    Nothing,
    /// An SMI, whatever is enabled.
    Smi,
    /// One if it is enabled.
    Ended,
    Bite,
}

impl Default for Tco {
    fn default() -> Tco {
        Tco { load: 0, data: [0; 2], status: [0; 2], control: [0, 8], notes: [0; 2], interrupt: 3, value: 4, end: None, once: false }
    }
}

impl Tco {
    pub fn locked(&self) -> bool {
        self.control[0] & LOCK != 0
    }
    pub fn end(&self) -> Option<Ns> {
        self.end
    }
    fn whole(&self) -> u64 {
        u64::from(self.value & 0x3ff)
    }
    /// Begins to count from the whole value. One of 0 or 1 does not count.
    fn start(&mut self, now: Ns) {
        if self.control[0] & HALT == 0 && self.whole() > 1 {
            self.end = Some(now.after(self.whole() * COUNT));
        }
    }
    fn left(&self, now: Ns) -> u16 {
        self.end.map_or(self.load, |end| end.since(now).div_ceil(COUNT) as u16)
    }

    pub fn read(&self, at: usize, size: Size, now: Ns) -> u64 {
        let mut all = [0; LEN];
        let words = [(0, self.left(now)), (4, self.status[0]), (6, self.status[1]), (8, self.control[0]), (0x0a, self.control[1]), (0x0c, self.notes[0]), (0x0e, self.notes[1]), (0x12, self.value)];
        for (to, word) in words {
            all[to..to + 2].copy_from_slice(&word.to_le_bytes());
        }
        (all[TO_SMI], all[FROM_SMI], all[0x10]) = (self.data[0], self.data[1], self.interrupt);
        number(&all, at, size.bytes())
    }

    pub fn write(&mut self, at: usize, size: Size, value: u64, now: Ns) -> Asks {
        // As a write of the word that has it, of which only `mask` was written.
        let high = 8 * (at & 1);
        let mask = ((size.mask() as u32) << high) as u16;
        let value = ((value as u32) << high) as u16 & mask;
        let joined = |old: u16| old & !mask | value;
        match at & !1 {
            0 => {
                self.load = joined(self.load);
                self.once = false;
                self.start(now);
            }
            2 => {
                let [low, high] = value.to_le_bytes();
                if mask & 0xff00 != 0 {
                    self.data[1] = high;
                    self.status[0] |= BY_SMI;
                }
                if mask & 0xff != 0 {
                    self.data[0] = low;
                    self.status[0] |= BY_PROGRAM;
                    return Asks::Smi;
                }
            }
            4 => self.status[0] &= !value,
            6 => self.status[1] &= !value,
            8 => {
                self.control[0] = joined(self.control[0]) & !NOW | self.control[0] & LOCK;
                self.load = self.left(now);
                self.end = None;
                self.start(now);
            }
            0x0a => self.control[1] = joined(self.control[1]),
            0x0c => self.notes[0] = joined(self.notes[0]),
            0x0e => self.notes[1] = joined(self.notes[1]),
            0x10 if mask & 0xff != 0 => self.interrupt = value as u8,
            0x12 => self.value = joined(self.value),
            _ => {}
        }
        Asks::Nothing
    }

    /// What is asked for by a count that has ended by `now`. `bites`: it may restart the machine. It is called again until it is nothing.
    pub fn due(&mut self, bites: bool, now: Ns) -> Asks {
        let Some(end) = self.end.filter(|end| *end <= now) else { return Asks::Nothing };
        self.status[0] |= ENDED;
        self.end = None;
        self.load = 0;
        if self.once {
            self.status[1] |= TWICE | BITTEN;
            self.once = false;
            if bites {
                return Asks::Bite;
            }
            // If the computer was stopped for long, it does not go through all that it missed.
            self.start(now);
        } else {
            self.once = true;
            self.start(end);
        }
        Asks::Ended
    }
}
