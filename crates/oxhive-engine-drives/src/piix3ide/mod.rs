// Own
//! `piix3-ide`. What it does is in `crate::piix`.
use crate::piix::PiixIde;
use oxhive_engine_base::Kind;
use oxhive_engine_pci::Pci;

pub static KIND: Kind = Kind::of::<Pci<PiixIde<false>>>();
