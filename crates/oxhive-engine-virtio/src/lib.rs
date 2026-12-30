// Own
//! VirtIO. [`Virtio`] is what one of its devices is, and [`Mmio`], [`VirtioPci`] or [`VirtioCcw`] makes a device of the engine of it. Each folder of `src` is a device, and `KINDS` has them all. README.md says how to write one.
#![deny(unsafe_code)]

mod agree;
mod bells;
pub mod bytes;
pub mod ccw;
pub mod mmio;
pub mod pci;
pub mod queue;
#[cfg(test)]
mod rules;
#[cfg(test)]
mod testing;
mod work;

pub use agree::{Agreed, Common, Config, Cx, Look, NEAR, Virtio, features, options};
pub use bells::{Bell, bells};
pub use ccw::VirtioCcw;
pub use mmio::Mmio;
pub use pci::VirtioPci;
pub use queue::{Chain, Fault, Tag, bytes_of};
pub use work::Work;

include!(concat!(env!("OUT_DIR"), "/list.rs"));
