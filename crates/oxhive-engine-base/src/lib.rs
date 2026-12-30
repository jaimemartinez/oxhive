// Own
//! What all the parts of the engine speak: what a [`Device`] is, its [`state!`], and the [`Machine`] that holds them. README.md says how to write a device.
#![deny(unsafe_code)]

pub mod clock;
pub mod device;
pub mod keep;
pub mod machine;
pub mod memory;
pub mod packet;
pub mod secret;
pub mod state;
#[cfg(feature = "trials")]
pub mod trial;
pub mod view;
pub mod words;

pub use device::{Answer, Area, Cx, Device, Form, Input, Letters, Lines, Opt, Options, Parity, Pieces, Request, Reset, Shape, Shared, Sound, Tell, Tpm, inputs, lights, signals};
pub use keep::{Kind, Made};
pub use machine::{Back, Door, Finds, Machine, Outside, Setup, Shown, Sink, Slot, Spent, Token};
#[cfg(feature = "trials")]
pub use machine::OnAccess;
pub use memory::{Beyond, Lent, Memory, Part};
pub use packet::{Cut, Cutting, Frame, Packet, Takes, Work};
pub use secret::Secret;
pub use state::{Buffer, State, Value};
pub use view::{Behind, Behinds, Piece, View, Who};
pub use words::{Ask, Fifo, Ns, Order, Place, Refused, Size, Space, Window};

/// What a device does wrong is caught before it leaves its lock, so what is inside is always whole.
pub(crate) fn lock<T: ?Sized>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
