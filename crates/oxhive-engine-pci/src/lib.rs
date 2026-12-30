// Own
//! PCI. [`Function`] is what a device of the bus is, [`Pci`] makes a device of the engine of it, and `src/sample` is the example to copy. README.md says how.
#![forbid(unsafe_code)]

mod about;
mod bridge;
mod function;
pub mod host;
mod layout;
mod messages;
mod power;
pub mod regs;
mod reserve;
pub mod rom;
mod shpc;
mod smbus;
mod tco;
mod virtuals;

pub use about::{About, Bar, Cap, Extended, Wide};
pub use function::{Bus, Cx, Function, FunctionLines, Link, Messages, Older, Pci, PciState, Seat, Whole};
pub use rom::Rom;
pub use virtuals::Virtuals;

include!(concat!(env!("OUT_DIR"), "/list.rs"));
