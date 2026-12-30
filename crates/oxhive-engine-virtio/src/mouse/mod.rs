// Spec: docs/engine-specs/virtio-input.md
//! The mouse: see [`crate::input`].
use crate::input::{Person, MOUSE};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Person<MOUSE>>>();
pub static PCI: [Kind; 1] = pci::kind::<Person<MOUSE>>();
