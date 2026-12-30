// Spec: docs/engine-specs/virtio-input.md
//! The keyboard: see [`crate::input`].
use crate::input::{Person, KEYBOARD};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Person<KEYBOARD>>>();
pub static PCI: [Kind; 1] = pci::kind::<Person<KEYBOARD>>();
