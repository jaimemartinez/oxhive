//! Backup repository. See README.md for the format and its rules.
//!
//! Everything here is blocking: call it from its own thread.

pub mod nbd;
mod repo;

pub use repo::{Backup, CHUNK, Damage, Disk, Id, Listed, Meta, Repo, Report, Source, Verified};
