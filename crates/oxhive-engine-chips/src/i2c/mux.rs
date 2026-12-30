// Spec: docs/engine-specs/i2c-small.md
//! PCA9546 and PCA9548: a chip that joins the bus where it is with others, of four or of eight.
use super::Chip;
use oxhive_engine_base::state;

state! {
    pub struct Mux: "pca954x", version 1 {
        ways: u8,
        open: u8,
        /// What it was given in this round, and how many bytes.
        given: u8,
        count: u8,
    }
}
impl Mux {
    pub fn new(ways: u8) -> Mux {
        Mux { ways: ways.min(8), open: 0, given: 0, count: 0 }
    }
    pub(super) fn ways(&self) -> u8 {
        self.ways
    }
    pub(super) fn lets(&self, way: u8) -> bool {
        way < self.ways && self.open >> way & 1 != 0
    }
}
impl Chip for Mux {
    fn called(&mut self, _reads: bool) {
        self.stop();
    }
    fn write(&mut self, byte: u8) -> bool {
        self.given = byte;
        self.count = self.count.saturating_add(1);
        true
    }
    fn read(&mut self) -> u8 {
        self.open
    }
    /// What it was given counts when the round ends, and only if it was one byte.
    fn stop(&mut self) {
        if std::mem::take(&mut self.count) == 1 {
            self.open = self.given;
        }
    }
    fn reset(&mut self) {
        *self = Mux::new(self.ways);
    }
    fn check(&self, made: &Mux) -> bool {
        self.ways == made.ways
    }
}
