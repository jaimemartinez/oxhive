// Spec: docs/engine-specs/pcie-more.md
//! The port of a switch towards a device, `xio3130-downstream`: that of `rootport`, with its numbers.
use crate::Pci;
use crate::rootport::{DOWN, RootPort};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<RootPort<DOWN>>>();
