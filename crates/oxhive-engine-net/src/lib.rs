// Own
//! What a network card is joined to. README.md says how.
//!
//! [`Net`] joins cards and [`Far`] ends: a tap, a socket, another machine. [`Turn`] is the thread that waits for all of them. The rest are functions about the bytes of a packet, without a state,
//! that the cards use too.
#![deny(unsafe_code)]

pub mod cut;
pub mod far;
pub mod filter;
pub mod hash;
pub mod heads;
pub mod kernel;
mod net;
pub mod script;
pub mod socket;
pub mod sum;
pub mod tap;
mod turn;

pub use far::{Far, Going};
pub use filter::{Filter, Verdict, Way};
pub use net::{Cable, Net, Port, Spot};
pub use tap::{HEAD, from_head, to_head};
pub use turn::{Ends, Turn};

/// The biggest packet that goes through: one of 64 KiB to be cut, with its headers and what goes before it.
pub const MOST: usize = 4096 + 65536;
/// What a packet of Ethernet has at least, without its CRC.
pub const LEAST: usize = 60;
