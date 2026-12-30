// Own
//! The machines: which parts each one has, where they are and how they are joined. README.md says how to make one.
#![forbid(unsafe_code)]

mod a9;
mod avr;
pub mod board;
mod found;
mod i440fx;
mod npcm7xx;
mod or1k;
mod pc;
mod places;
pub mod program;
mod q35;
pub mod riscv;
mod root;
mod slow;
pub mod small;
mod tricore;
mod xtensa;
pub mod versions;

pub use board::{BOARDS, Board};
pub use found::{Device, Found};
pub use i440fx::i440fx;
pub use pc::{Pc, Wanted};
pub use q35::q35;
pub use root::Root;
pub use slow::{APIC, TAKE};
pub use versions::Version;
