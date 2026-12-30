//! Linux containers for the VM manager: always unprivileged, found again after a restart, and with
//! limits that the kernel enforces. See docs/CONTAINERS.md.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod platform;
pub mod proto;
pub mod reference;

#[cfg(target_os = "linux")]
pub mod boxes;
#[cfg(target_os = "linux")]
pub mod config;
#[cfg(target_os = "linux")]
#[path = "../../oxhive-supervisor/src/shared/connections.rs"]
#[allow(dead_code)]
mod connections;
#[cfg(target_os = "linux")]
pub mod disk;
#[cfg(target_os = "linux")]
pub mod fetch;
#[cfg(target_os = "linux")]
pub mod image;
#[cfg(target_os = "linux")]
pub mod keep;
#[cfg(target_os = "linux")]
pub mod net;
#[cfg(target_os = "linux")]
pub mod run;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(target_os = "linux")]
pub mod spec;
#[cfg(target_os = "linux")]
#[path = "../../oxhive-supervisor/src/shared/tables.rs"]
mod tables;
#[cfg(target_os = "linux")]
pub mod term;
#[cfg(target_os = "linux")]
pub mod translate;
#[cfg(target_os = "linux")]
pub mod unpack;
