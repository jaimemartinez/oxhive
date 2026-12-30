// Spec: docs/engine-specs/virtio-input.md
//! The tablet: a pointer that says where in the screen it is: see [`crate::input`].
use crate::input::{Person, TABLET};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Person<TABLET>>>();
pub static PCI: [Kind; 1] = pci::kind::<Person<TABLET>>();
