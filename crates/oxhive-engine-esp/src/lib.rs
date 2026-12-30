// Own
//! The controllers with an NCR 53C9x, the ESP: one of PCI in two cards, and the one of the boards that are not PCs. README.md has the whole.
#![forbid(unsafe_code)]
mod chip;
#[cfg(test)]
mod disks;
#[allow(dead_code)]
mod eeprom;

include!(concat!(env!("OUT_DIR"), "/list.rs"));

/// The laws for a fuzzer, with a guest that knows how to use it.
#[cfg(feature = "trials")]
type Trial = fn(&[u8]);
/// By name.
#[cfg(feature = "trials")]
pub static TRIALS: &[(&str, Trial)] =
    &[("am53c974", |bytes| oxhive_engine_base::trial::trial::<oxhive_engine_pci::Pci<am53c974::knows::Knows>>(&(am53c974::knows::SEAT, am53c974::knows::setup()), bytes))];
