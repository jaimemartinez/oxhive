// Own
//! What a machine says of itself to its firmware and to its guest: README.md says how to ask for it.
#![forbid(unsafe_code)]

pub mod aml;
pub mod arm;
pub mod arm_acpi;
mod dsdt;
mod erst;
mod express;
pub mod fdt;
mod files;
mod iommu;
pub mod loongarch;
pub mod machine;
pub mod microvm;
mod numa;
mod nvdimm;
pub mod own;
mod pci;
mod processors;
pub mod riscv;
pub mod riscv_acpi;
mod slots;
pub mod smbios;
mod tables;
mod tpm;

pub use files::{Extra, Files, Placed};
pub use pci::{Way, plug_buses};
pub use tables::acpi;

#[cfg(test)]
mod tests;
