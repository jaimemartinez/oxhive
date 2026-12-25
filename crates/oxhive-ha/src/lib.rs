//! High availability and maintenance mode. The decisions are in `core`, which has no clock, disk
//! or network: `runner` gives it those, and the simulator of the tests gives it worse ones.
//! The design and why it never runs a machine twice are in docs/HA.md.

pub mod api;
pub mod clock;
pub mod core;
pub mod driver;
pub mod model;
pub mod past;
pub mod plan;
pub mod runner;
pub mod shared;
pub mod simulated;
#[cfg(test)]
mod sim;
