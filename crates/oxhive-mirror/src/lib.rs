//! The mirror of the two drives of the system. A service of its own, because it writes to the drives: the one that only reads them
//! (`oxhive-node`) goes on without being able to. docs/ISO.md has the design, and why it is not as others do it.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod bios;
pub mod half;
pub mod proto;

#[cfg(target_os = "linux")]
pub mod array;
#[cfg(target_os = "linux")]
pub mod begin;
#[cfg(target_os = "linux")]
pub mod both;
#[cfg(target_os = "linux")]
pub mod disk;
#[cfg(target_os = "linux")]
pub mod efi;
#[cfg(target_os = "linux")]
pub mod keeper;
#[cfg(target_os = "linux")]
pub mod other;
#[cfg(target_os = "linux")]
pub mod start;
