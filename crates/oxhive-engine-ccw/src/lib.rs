// Own
//! The channels of s390x. [`Unit`] is what a device behind a channel is, and [`Ccw`] makes a device of the engine of it, with its subchannel. [`Css`] is what all of them share: the interrupts that wait and what has changed. README.md says how a processor speaks with them.
#![forbid(unsafe_code)]

pub mod chsc;
pub mod css;
pub mod program;
pub mod subchannel;
pub mod words;

pub use css::Css;
pub use program::{Bad, Data};
pub use subchannel::{Ccw, Cx, Seat, Unit};
