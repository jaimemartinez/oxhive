//! Backup repository. See README.md for the format and its rules.
//!
//! Everything here is blocking: call it from its own thread.

mod compare;
mod far;
mod guard;
mod hold;
mod notes;
mod key;
pub mod nbd;
mod place;
mod reader;
mod repair;
mod repo;
pub mod retention;
pub mod s3;
pub mod serve;
mod sync;

pub use compare::Changes;
pub use far::{Powers, try_key};
pub use guard::{Guard, LONGEST, LONGEST_DAYS};
pub use key::{Confirmed, Cost, Key, RecoveryKey, Secret, hex, wrap};
pub use place::{refresh, refused};
pub use reader::Reader;
pub use repair::ReadAt;
pub use repo::{Backup, Base, CHUNK, Damage, Disk, Id, Listed, Meta, Repo, Report, Source, Unclear, Untold, Verified};
pub use s3::Bucket;
pub use sync::{Selection, Step, Synced};
