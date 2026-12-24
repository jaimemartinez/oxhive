//! Backup repository. See README.md for the format and its rules.
//!
//! Everything here is blocking: call it from its own thread.

mod compare;
mod guard;
mod hold;
mod key;
pub mod nbd;
mod reader;
mod repo;
pub mod retention;
pub mod serve;
mod sync;

pub use compare::Changes;
pub use guard::{Guard, LONGEST};
pub use key::{Confirmed, Cost, RecoveryKey, Secret};
pub use reader::Reader;
pub use repo::{Backup, CHUNK, Damage, Disk, Id, Listed, Meta, Repo, Report, Source, Verified};
pub use sync::{Selection, Step, Synced};
