//! Replicated blocks with checksums. Design and invariants are in the README.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod api;
pub mod client;
pub mod daemon;
pub mod disk;
pub mod engine;
pub mod export;
pub mod keeper;
pub mod link;
pub mod nbd;
pub mod node;
pub mod notes;
pub mod proto;
mod record;
#[cfg(unix)]
pub mod relay;
pub mod replica;
#[doc(hidden)]
pub mod sim;
#[cfg(unix)]
pub mod watchdog;
pub mod writer;

/// Block size, in bytes.
pub const BLOCK: usize = 4096;

/// Version of a block. The epoch tells writers apart; the version, their writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub epoch: u64,
    pub version: u64,
}

/// Random number from the system, to tell apart two writers with the same epoch.
pub fn random() -> std::io::Result<u64> {
    let mut b = [0; 8];
    getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(u64::from_le_bytes(b))
}
