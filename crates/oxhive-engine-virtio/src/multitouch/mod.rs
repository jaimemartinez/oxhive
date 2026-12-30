// Spec: docs/engine-specs/virtio-input.md
//! The touch screen: see [`crate::input`].
use crate::input::{Person, TOUCH};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Person<TOUCH>>>();
pub static PCI: [Kind; 1] = pci::kind::<Person<TOUCH>>();
