//! Changes the version of Oxhive on a node. The design is in docs/UPDATES.md.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod engine;
pub mod proto;
#[cfg(unix)]
pub mod package;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(unix)]
pub mod sign;
#[cfg(target_os = "linux")]
pub mod system;
