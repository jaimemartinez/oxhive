// Own
//! What a machine says of itself to its firmware and to its guest: README.md says how to ask for it.
#![forbid(unsafe_code)]

pub mod aml;
mod dsdt;
mod files;
pub mod machine;
mod pci;
mod processors;
mod slots;
mod tables;
mod tpm;

pub use files::{Extra, Files, Placed};
pub use pci::{Way, plug_buses};
pub use tables::acpi;

#[cfg(test)]
mod tests;
