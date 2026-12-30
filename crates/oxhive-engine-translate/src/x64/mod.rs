// Own
//! What writes for nodes with x86-64. It needs what has been in all of them since 2009 (SSE4.2, POPCNT), and uses BMI if it is there.
pub mod asm;
mod emit;
mod ops;
mod stubs;

pub use emit::{At as Flags, Fixed, Input, Lower, Point};
pub use stubs::{Stubs, stubs};

use asm::Reg;

/// The registers of the node that hold those of the guest, always the same ones.
pub const HOMES: [Reg; 11] = [3, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// Those for what is in between: RAX, RCX, RDX, RBP.
pub(crate) const FREE: [Reg; 4] = [0, 2, 5, 1];
pub const HOMES_V: usize = 13;
pub(crate) const NOWHERE: u8 = 0xff;

/// Where an architecture wants its registers.
#[derive(Clone, Copy)]
pub struct Homes {
    /// The most used first, up to 11.
    pub whole: &'static [u8],
    /// The same with vectors (from 64 on), up to 13.
    pub vectors: &'static [u8],
    /// Whether it has flags at all. If not, those of an operation are only for what comes after it in the same region, and nobody else looks at them: they are never kept.
    pub flags: bool,
    /// Whether the flags go from a region to another in those of the node. If not, they go in the state.
    pub flags_in_node: bool,
    /// Low bits of an address that are always 0.
    pub shift: u8,
}

pub(crate) struct Map {
    pub home: [u8; 128],
    pub homes: Homes,
}

impl Map {
    pub fn new(homes: Homes) -> Map {
        assert!(homes.whole.len() <= HOMES.len() && homes.vectors.len() <= HOMES_V);
        let mut home = [NOWHERE; 128];
        for (i, &g) in homes.whole.iter().enumerate() {
            home[g as usize] = HOMES[i];
        }
        for (i, &g) in homes.vectors.iter().enumerate() {
            home[g as usize] = 16 + i as u8;
        }
        Map { home, homes }
    }

    /// Pairs of a register of the guest and its home, vectors apart.
    pub fn pairs(&self) -> impl Iterator<Item = (u8, Reg)> + '_ {
        self.homes.whole.iter().map(|&g| (g, self.home[g as usize]))
    }
    pub fn pairs_v(&self) -> impl Iterator<Item = (u8, Reg)> + '_ {
        self.homes.vectors.iter().map(|&g| (g, self.home[g as usize] - 16))
    }
}
