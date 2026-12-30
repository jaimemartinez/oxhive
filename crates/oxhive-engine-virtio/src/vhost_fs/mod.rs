// Spec: docs/engine-specs/vhost-user-front.md
//! A folder that another process serves: see [`crate::lent`].
use crate::lent::{FS, Lent};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Lent<FS>>>();
pub static PCI: [Kind; 1] = pci::kind::<Lent<FS>>();
