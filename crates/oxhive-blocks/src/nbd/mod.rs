// Own
//! Disks over the net, with the NBD protocol: a server, its client, and the tool `qemu-nbd`.
//!
//! What comes from the other side is never believed: each length has a limit before it is used, and all the memory for data is counted together.

pub mod client;
pub mod export;
mod greet;
#[cfg(test)]
mod hostile;
mod kernel;
mod kept;
mod openssl;
mod priority;
pub mod proto;
mod remote;
pub mod room;
mod serve;
pub mod server;
pub mod session;
pub mod stream;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
pub mod tls;
pub mod tool;

pub use export::Dirty;
pub use remote::{Remote, is_name};
