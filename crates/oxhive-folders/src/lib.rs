//! Folders of the node inside its machines, through `virtiofsd`. The VM manager has no privileges, and
//! `virtiofsd` needs a user of its own and a view of the node with nothing else in it. This small part
//! with root gives it both, only for the folders that the administrator of the node wrote down.
//! The threat model is in docs/FOLDERS.md.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod proto;

#[cfg(target_os = "linux")]
pub mod alone;
#[cfg(target_os = "linux")]
pub mod config;
#[cfg(target_os = "linux")]
pub mod serve;
