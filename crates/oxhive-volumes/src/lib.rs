//! LVM thin pools and ZFS datasets for the VM manager, which has no privileges. The part with
//! root is small, does only what `proto` says and touches nothing that it did not create.
//! The threat model is in docs/STORAGE.md.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod proto;

#[cfg(unix)]
pub mod config;
#[cfg(unix)]
mod lvm;
#[cfg(unix)]
mod run;
#[cfg(unix)]
pub mod serve;
#[cfg(unix)]
mod zfs;
