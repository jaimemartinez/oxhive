// Own
//! The machines: which parts each one has, where they are and how they are joined. README.md says how to make one.
#![forbid(unsafe_code)]

mod avr;
pub mod board;
pub mod e500;
mod found;
pub mod generic;
mod i440fx;
pub mod loongarch;
mod pc;
pub mod program;
pub mod powernv;
pub mod ppc4xx;
pub mod pseries;
mod places;
mod q35;
pub mod riscv;
mod root;
mod slow;
pub mod small;
pub mod versions;
pub mod virtex;

pub use board::{BOARDS, Board};
pub use found::{Device, Found};
pub use i440fx::i440fx;
pub use pc::{Pc, Wanted};
pub use q35::q35;
pub use root::Root;
pub use slow::{APIC, TAKE};
pub use versions::Version;
