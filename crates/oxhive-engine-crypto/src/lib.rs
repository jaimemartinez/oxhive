// Spec: docs/engine-specs/virtio-crypto.md
//! Who ciphers for a guest: it is given the bytes of a request and gives back those of its answer.
//!
//! - `cipher`: AES and 3DES, in each of their modes.
//! - `rsa`: RSA. The only file with `unsafe`: it calls the library.
//! - `keeper`: the requests, and the sessions with their keys.
//! - `pace`: how many operations and bytes there may be in a second.
//! - `end`: joins all that to a device of the engine, with a thread.
#![deny(unsafe_code)]
pub mod cipher;
pub mod end;
pub mod keeper;
pub mod pace;
pub mod rsa;
#[cfg(test)]
mod tests;

pub use end::Crypto;
pub use keeper::{Counts, Keeper, LONGEST};
