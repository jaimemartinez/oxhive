//! How a node is set up, and how it should be. It makes the change that a person saw and accepted,
//! and no other: neither files, nor commands, nor text of anybody come in with a question.
//! The design is in docs/SETUP.md.

pub mod client;
pub mod proto;

#[cfg(target_os = "linux")]
pub mod engine;
#[cfg(target_os = "linux")]
pub mod host;
#[cfg(target_os = "linux")]
pub mod parts;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(target_os = "linux")]
pub mod things;
