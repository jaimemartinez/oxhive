// Own
//! The disks of the engine of Oxhive. `docs/BLOCKS.md` says what is wanted of them. Nothing of the product uses this yet.
//!
//! From the bottom to the top: [`bytes`] is where the bytes are (a file, or memory in the tests), [`node`] is a disk that a guest or a tool
//! sees (raw, qcow2, and what is behind it), [`open`] puts a chain of them together from their names, and `img` is the tool.

pub mod above;
pub mod again;
pub(crate) mod aligned;
pub mod bytes;
pub mod crypto;
pub mod debug;
pub mod error;
pub mod faulty;
pub mod file;
pub mod img;
pub mod io;
pub mod jobs;
pub mod limits;
pub mod memory;
pub mod nbd;
pub mod node;
pub mod null;
pub mod open;
pub mod options;
pub mod qcow2;
pub mod quorum;
pub mod raw;
#[cfg(target_os = "linux")]
pub mod sets;
pub mod verify;

pub use error::{Error, Result};
