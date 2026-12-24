//! Backup repository. See README.md for the format and its rules.
//!
//! Everything here is blocking: call it from its own thread.

mod key;
pub mod nbd;
mod repo;
mod sync;

pub use key::{Confirmed, Cost, RecoveryKey, Secret};
pub use repo::{Backup, CHUNK, Damage, Disk, Id, Listed, Meta, Repo, Report, Source, Verified};
pub use sync::{Selection, Step, Synced};
