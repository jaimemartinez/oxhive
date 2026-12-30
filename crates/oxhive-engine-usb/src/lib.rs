// Own
//! USB. A controller and each device are apart, and they speak by the lines that join them: [`wire`] says how. [`Gadget`] is what a device of the bus is, and [`Usb`] makes a device of the engine of it.
#![forbid(unsafe_code)]

mod describe;
mod gadget;
pub mod hid;
mod known;
mod places;
mod several;
pub mod wire;

pub use ccid::CABLE as CARD_CABLE;
pub use describe::{Config, Description, End, Face, Microsoft, Shown};
pub use gadget::{Asked, Gadget, Reply, Usb, UsbState, Wire};
/// What goes between the ends of `usb-mtp` and who looks in the folder.
pub mod player {
    pub use crate::mtp::{MOST, says};
}
pub use known::{KNOWN, Known};
pub use several::Several;

include!(concat!(env!("OUT_DIR"), "/list.rs"));

/// All the kinds that there are: those of the list, that has one for each folder, and those that differ from one of them in little.
pub fn kinds() -> impl Iterator<Item = &'static oxhive_engine_base::Kind> {
    KINDS.iter().chain(&uhci::MORE).chain(&ehci::MORE).copied()
}
