// Spec: docs/engine-specs/pcie.md
//! The bridge of a chip of Intel to a bus of PCI with 32 places, `i82801b11-bridge`: that of `pcibridge`, without plugging.
use crate::Pci;
use crate::pcibridge::{I82801B11, PciBridge};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<PciBridge<I82801B11>>>();
