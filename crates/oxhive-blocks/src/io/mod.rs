// Own
//! The exerciser of disks: does to an image what a list of commands says, and tells what came out. `docs/engine-specs/QEMU-IO.md` says what is promised.
//!
//! [`command`] understands a line and touches nothing; [`session`] does it over the disk that is open; [`start`] is the program.
//! What waits for another part of this crate says `LATER(part)`.

pub mod amount;
pub mod command;
pub mod disk;
pub mod files;
pub mod getopt;
pub mod memory;
pub mod number;
pub mod out;
mod prompt;
pub mod queue;
pub mod session;
pub mod start;
pub mod table;
mod temporary;
#[cfg(test)]
mod tests;
mod work;

pub use start::main;
