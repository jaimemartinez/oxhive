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
mod smbus;

pub use about::{About, Bar, Cap, Extended, Wide};
pub use function::{Bus, Cx, Function, FunctionLines, Link, Messages, Pci, PciState, Seat, Whole};

include!(concat!(env!("OUT_DIR"), "/list.rs"));
