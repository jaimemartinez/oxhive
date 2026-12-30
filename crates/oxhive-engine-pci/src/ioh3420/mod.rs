// Spec: docs/engine-specs/pcie.md
//! The port of a chip of Intel, `ioh3420`: that of `rootport`, with its numbers and two messages of the other kind.
use crate::Pci;
use crate::rootport::{IOH, RootPort};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<RootPort<IOH>>>();
