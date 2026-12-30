// Own
//! The slow chips. Each folder of `src` is one, and `KINDS` has them all: a new one is only its folder.
#![forbid(unsafe_code)]

include!(concat!(env!("OUT_DIR"), "/list.rs"));

pub mod adb;
pub mod i2c;
pub mod mos6522;
