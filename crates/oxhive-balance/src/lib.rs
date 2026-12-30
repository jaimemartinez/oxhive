//! Rules between machines, and which move between nodes is worth it. `judge` decides and has no clock, disk
//! or network; `gather` turns what the nodes say into what it needs. The design is in docs/BALANCE.md.
//!
//! It moves nothing unless somebody chooses that it does; then `mind` decides when, and only one node at a time can.
//! If it dies, high availability goes on meeting the rules, which are in the cluster.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod api;
pub mod gather;
pub mod judge;
pub mod mind;
pub mod model;
pub mod rest;
pub mod service;
pub mod source;

use anyhow::{Context, Result, anyhow, ensure};
use std::path::Path;

/// Only for our own user, and never half-written.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))
}

/// Reads a token, creating it the first time.
pub fn token(path: &Path) -> Result<String> {
    if !path.exists() {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| anyhow!("no system randomness: {e}"))?;
        write_private(path, b.iter().map(|x| format!("{x:02x}")).collect::<String>().as_bytes())?;
    }
    let t = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let t = t.trim();
    ensure!(t.len() >= 32 && t.bytes().all(|b| b.is_ascii_graphic()), "{} is damaged; delete it to create another", path.display());
    Ok(t.into())
}
