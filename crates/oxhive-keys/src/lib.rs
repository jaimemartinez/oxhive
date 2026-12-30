//! Keys of the encrypted disks of machines. Nothing here opens a disk or knows about machines: it
//! makes keys, keeps them wrapped, and unwraps them. The formats are in `docs/ENCRYPTION.md`.
//!
//! The key of a disk is wrapped with that of its location, and goes inside the disk ([`tag`]). That
//! of a location is wrapped twice: with the one of the node, in the node ([`Ring`]), and with the
//! recovery key, in the location ([`place`]). So whoever only has the drive has nothing that opens
//! it, and whoever has it and the recovery key needs nothing of the node that made it.
//!
//! Everything here is blocking.

pub mod place;
mod ring;
pub mod tag;

pub use oxhive_backup::{Confirmed, Cost, Key, RecoveryKey, Secret};
pub use place::Place;
pub use ring::{By, Closed, How, Ring, With, look};
pub use tag::{Head, Tag};

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use zeroize::Zeroizing;

const FORMAT: u32 = 1;

/// What QEMU opens a disk with. It is random, so it needs none of the work that slows down whoever
/// tries passphrases of people.
pub struct DiskKey(Key);

impl DiskKey {
    /// For a file that is of no use once whoever made it ends: it is wrapped nowhere.
    pub fn passing() -> Result<Self> {
        Ok(Self(oxhive_backup::wrap::new_key()?))
    }

    /// As QEMU is given it. Never in a command line, a file or a log.
    pub fn reveal(&self) -> Zeroizing<String> {
        Zeroizing::new(oxhive_backup::hex(&*self.0))
    }
}

impl std::fmt::Debug for DiskKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DiskKey")
    }
}

fn new_id() -> Result<String> {
    let mut b = [0; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the system gives no random numbers: {e}"))?;
    Ok(oxhive_backup::hex(&b))
}

fn is_later(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes).is_ok_and(|v| v["format"].as_u64().is_some_and(|f| f > FORMAT.into()))
}

/// One of a later version says so, instead of seeming damaged.
fn parse<T: DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T> {
    ensure!(!is_later(bytes), "{what} was written by a later version of Oxhive");
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("{what} is damaged"))?;
    ensure!(v["format"] == FORMAT, "{what} is damaged");
    serde_json::from_value(v).map_err(|e| anyhow::anyhow!("{what} is damaged: {e}"))
}

/// All of it or what there was before, also after a power cut. Only its owner can read it.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = Path::new(&new);
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(new).with_context(|| format!("cannot write {}", new.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(new, path)?;
    #[cfg(unix)]
    File::open(path.parent().context("it has no folder")?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = File::options().write(true).open(path).and_then(|f| f.sync_all());
    Ok(())
}
