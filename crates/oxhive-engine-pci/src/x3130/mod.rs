// Spec: docs/engine-specs/pcie-more.md
//! The port of a switch towards the machine, `x3130-upstream`: that of `rootport` without a slot. Behind it there is the bus of the switch, with its other ports.
use crate::Pci;
use crate::rootport::{UP, RootPort};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<RootPort<UP>>>();
