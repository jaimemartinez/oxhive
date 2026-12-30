// Own
//! Floating point as the processor of a guest does it, whatever the one of the node: see README.md.
#![forbid(unsafe_code)]

pub mod curve;
pub mod decimal;
pub mod estimate;
mod format;
mod ops;
mod parts;
mod quick;
mod rules;
mod whole;
pub mod vax;
mod word;

pub use format::{Bf16, F16, F16Alt, F32, F64, F80, F128, Format};
pub use ops::{Extreme, Fused, add, add_to, compare, convert, div, div_to, extreme, log2, mul, mul_add, mul_add_to, mul_add_with, mul_to, rem, round_to_whole, scale, sqrt, sqrt_to, sub, sub_to};
pub use rules::{Digits80, End, Env, InfinityByZero, Pick, Quiet, Round, Rules, Small, SmallOut, Tiny, Whole, flag, nan};
pub use whole::{To, of_signed, of_unsigned, to_signed, to_turning, to_unsigned};
