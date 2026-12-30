// Own
//! The machines: which parts each one has, where they are and how they are joined. README.md says how to make one.
#![forbid(unsafe_code)]

mod found;
mod i440fx;
mod isapc;
pub mod microvm;
mod pc;
mod q35;
mod slow;
pub mod versions;

pub use found::{Device, Found};
pub use i440fx::i440fx;
pub use isapc::isapc;
pub use pc::{Pc, Wanted};
pub use q35::q35;
pub use slow::{APIC, TAKE};
pub use versions::Version;
