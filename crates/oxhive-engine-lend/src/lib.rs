// Own
//! A device of VirtIO whose queues are served by another process: `virtiofsd` for folders, SPDK for disks. The device itself, that the guest sees, is in `oxhive-engine-virtio` (`lent`): here is who speaks with the other process.
//!
//! - [`wire`]: the messages, and nothing of what they mean.
//! - [`front`]: what is said, and in which order.
//! - [`end`]: the thread of a device, that is its outside: it lends the queues, brings them back, and sees to it when the other one goes away.
//! - `log`: the pages that the other one writes, in a memory of both.
#![deny(unsafe_code)]
#![cfg(target_os = "linux")]

pub mod end;
pub mod front;
mod log;
#[cfg(test)]
mod tests;
pub mod wire;

pub use end::{Door, Lender, Setup, Told, What};
pub use front::{Front, Room};
