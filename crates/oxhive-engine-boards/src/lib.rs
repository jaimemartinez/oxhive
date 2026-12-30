// Own
//! The machines: which parts each one has, where they are and how they are joined. README.md says how to make one.
#![forbid(unsafe_code)]

pub mod arm;
mod avr;
pub mod board;
mod found;
pub mod generic;
mod i440fx;
mod isapc;
pub mod loongarch;
pub mod microvm;
mod pc;
mod places;
pub mod program;
pub mod psci;
mod q35;
pub mod riscv;
mod root;
pub mod s390x;
mod slow;
pub mod small;
pub mod unpack;
pub mod versions;

pub use board::{BOARDS, Board};
pub use found::{Device, Found};
pub use i440fx::i440fx;
pub use isapc::isapc;
pub use pc::{Pc, Wanted};
pub use q35::q35;
pub use root::Root;
pub use slow::{APIC, TAKE};
pub use versions::Version;
