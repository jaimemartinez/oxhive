// Own
//! How a machine begins. Each folder of `src` is a device, as in the crates of devices, and `KINDS` has them; the rest is what is put in the memory before the first processor runs.
#![forbid(unsafe_code)]

pub mod given;
pub mod linux;
pub mod pc;

include!(concat!(env!("OUT_DIR"), "/list.rs"));
