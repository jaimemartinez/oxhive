// Spec: docs/engine-specs/pcie.md
//! A bridge from PCI Express to a bus of PCI with 32 places, `pcie-pci-bridge`: that of `pcibridge`, with the capabilities of its place.
use crate::Pci;
use crate::pcibridge::{FROM_EXPRESS, PciBridge};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<PciBridge<FROM_EXPRESS>>>();
