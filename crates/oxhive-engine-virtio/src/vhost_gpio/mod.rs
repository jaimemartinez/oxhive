// Spec: docs/engine-specs/vhost-user-front.md
//! Lines of a chip that another process serves: see [`crate::lent`].
use crate::lent::{GPIO, Lent};
use crate::{Mmio, pci};
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Mmio<Lent<GPIO>>>();
pub static PCI: [Kind; 1] = pci::kind::<Lent<GPIO>>();
