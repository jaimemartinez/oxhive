//! Backup repository. See README.md for the format and its rules.
//!
//! Everything here is blocking: call it from its own thread.

mod apart;
mod compare;
mod far;
mod guard;
mod hold;
mod notes;
mod past;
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
pub mod term;

pub use apart::{Apart, Limits, is_silent, no_answer, serve as keep_folder};
pub use compare::Changes;
pub use far::{Holds, Powers, lock_there, say_over, try_key, try_lock};
pub use guard::{Guard, LONGEST, LONGEST_DAYS};
pub use key::{Confirmed, Cost, Key, RecoveryKey, Secret, hex, wrap};
pub use past::{Back, Change, History, Point, history};
pub use place::{refresh, refused};
pub use reader::Reader;
pub use repair::ReadAt;
pub use repo::{Backup, Base, CHUNK, Damage, Disk, Id, Listed, Meta, Repo, Report, Source, Unclear, Untold, Verified};
pub use s3::Bucket;
pub use sync::{Selection, Step, Synced};
pub use term::{Cleaned, LONGEST_LOCK, USUAL_LOCK};
