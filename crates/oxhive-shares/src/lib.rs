//! Network drives for the VM manager, which has no privileges. This part has root, is small, and only
//! mounts in its own folder what `proto` can say. The design and what each one can do are in
//! docs/STORAGE.md.
//!
//! It is not in `oxhive-volumes` because they need opposite things: that one runs without network and
//! with a view of the file systems of its own; this one has to be seen by the others and keeps passwords.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod proto;

#[cfg(target_os = "linux")]
pub mod block;
#[cfg(target_os = "linux")]
pub mod mount;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(target_os = "linux")]
pub mod wires;
