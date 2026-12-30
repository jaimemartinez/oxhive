// Own
//! A folder of the host inside a guest, with the 9P protocol. The server knows nothing of the engine nor of how the messages come: it is given their bytes, and gives back those of the answer.
//!
//! - `server`: who reads the messages, and what the guest has open.
//! - `tree`: what a share can do, whatever is behind it.
//! - `end`: joins a server to a device of the engine, with its threads.
//! - `synth`: files that are only in memory, for the tests.
//! - `local`: a folder of the host.
//! - `options`: what a person says of a share.
#![forbid(unsafe_code)]
pub mod end;
#[cfg(target_os = "linux")]
pub mod local;
pub mod options;
pub mod server;
pub mod synth;
#[cfg(test)]
mod tests;
pub mod tree;
pub mod wire;

pub use server::{Job, Limits, Reply, Server};
