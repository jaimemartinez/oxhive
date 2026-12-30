//! What really goes by the card of a machine, when a person asks and for a short time. The design is in docs/TRAFFIC.md.

#[cfg(target_os = "linux")]
pub mod capture;
pub mod client;
pub mod frame;
pub mod proto;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(target_os = "linux")]
mod socket;
#[cfg(target_os = "linux")]
pub mod try_it;
pub mod trace;
