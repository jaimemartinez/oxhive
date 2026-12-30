// Own
//! `nec-usb-xhci`: the controller of [`crate::xhci`], as the chip of NEC. Windows 7 has a driver for it.
use crate::xhci::Xhci;
use oxhive_engine_base::Kind;
use oxhive_engine_pci::Pci;

pub static KIND: Kind = Kind::of::<Pci<Xhci<true>>>();
