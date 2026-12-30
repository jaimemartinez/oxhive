// Own
//! The disks of the engine of Oxhive. `docs/BLOCKS.md` says what is wanted of them. Nothing of the product uses this yet.
//!
//! From the bottom to the top: [`bytes`] is where the bytes are (a file, or memory in the tests), [`node`] is a disk that a guest or a tool
//! sees (raw, qcow2, and what is behind it), [`open`] puts a chain of them together from their names, and `img` is the tool.

// A length of 64 bits, of an image or of a client, is used as one of memory all over: on another machine that would cut it without a word.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("the disks need a processor of 64 bits");

pub mod above;
pub mod again;
pub mod ahead;
pub mod away;
pub(crate) mod aligned;
pub mod bytes;
pub mod crypto;
pub mod debug;
pub mod door;
pub mod error;
pub mod faulty;
pub mod file;
pub mod img;
pub mod io;
pub mod jobs;
pub mod limits;
#[cfg(target_os = "linux")]
pub mod many;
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
