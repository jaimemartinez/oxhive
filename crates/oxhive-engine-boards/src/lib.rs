// Own
//! The machines: which parts each one has, where they are and how they are joined. README.md says how to make one.
#![forbid(unsafe_code)]

mod avr;
pub mod amiga;
pub mod board;
pub mod e500;
mod found;
pub mod generic;
mod i440fx;
mod isapc;
pub mod loongarch;
pub mod mac;
pub mod microvm;
mod pc;
pub mod program;
pub mod powernv;
pub mod ppc4xx;
pub mod pseries;
mod places;
mod prep;
mod q35;
pub mod riscv;
mod root;
#[cfg(test)]
mod said;
mod slow;
pub mod small;
pub mod versions;
mod via;
pub mod virtex;

pub use board::{BOARDS, Board};
pub use found::{Device, Found};
pub use i440fx::i440fx;
pub use isapc::isapc;
pub use pc::{Pc, Wanted};
pub use q35::q35;
pub use root::Root;
pub use slow::{APIC, TAKE};
pub use versions::Version;
