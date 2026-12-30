// Own
//! Drives and what they are joined to. What a disk and a CD do is written once ([`ata`]); each folder is a controller, and `KINDS` has them all. README.md says how they go together.
#![forbid(unsafe_code)]

pub mod around;
pub mod ata;
mod cable;
mod job;
mod parts;
pub mod piix;
#[cfg(test)]
mod testing;

pub use parts::Parts;

/// What is done with the bytes of a fuzzer.
#[cfg(feature = "trials")]
pub type Trial = fn(&[u8]);
/// The laws for a fuzzer, with drives and with a guest that knows how to use them. By name.
#[cfg(feature = "trials")]
pub static TRIALS: &[(&str, Trial)] = &[
    ("ahci", |bytes| oxhive_engine_base::trial::trial::<oxhive_engine_pci::Pci<ahci::knows::Knows>>(&(ahci::knows::SEAT, ahci::knows::setup()), bytes)),
    ("ide", |bytes| oxhive_engine_base::trial::trial::<oxhive_engine_pci::Pci<piix::knows::Knows>>(&(piix::knows::SEAT, piix::knows::setup()), bytes)),
];

include!(concat!(env!("OUT_DIR"), "/list.rs"));
