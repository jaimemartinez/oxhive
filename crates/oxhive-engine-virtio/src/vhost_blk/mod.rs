// Spec: docs/engine-specs/vhost-user-front.md
//! A disk that another process serves: see [`crate::lent`].
use crate::lent::{BLK, Lent};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Lent<BLK>>>();
pub static PCI: [Kind; 3] = pci::kinds::<Lent<BLK>>();
