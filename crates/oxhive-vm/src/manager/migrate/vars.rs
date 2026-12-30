//! What a machine with UEFI wrote in its flash memory while it was being copied. It has to be on the other node before it runs there: the
//! variables that say what it starts, and its keys of Secure Boot, are in it.
use super::super::{Entry, Manager};
use super::plain;
use crate::model::{Arch, Firmware};
use crate::qemu;
use anyhow::{Context, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

/// Why it was not moved. Then it is tried again: see `wait.rs`.
pub(super) const RESTLESS: &str = "Its firmware was writing its UEFI variables as it was stopped, and the other node would not have them whole";
/// How many times in all.
pub(in crate::manager) const TRIES: u32 = 4;
/// Since its last write, before the end of its memory is let go.
const QUIET: Duration = Duration::from_secs(1);
/// What is asked of QEMU at once, in bytes: its processors wait meanwhile.
const PIECE: usize = 32 << 10;

/// Of the whole file, the part with the variables: after it there may be the firmware, or nothing.
fn store(vars: &[u8]) -> &[u8] {
    // The header of the volume says how long it is.
    let long = vars.get(32..44).filter(|h| &h[8..] == b"_FVH").map(|h| u64::from_le_bytes(h[..8].try_into().unwrap()) as usize);
    &vars[..long.filter(|n| *n > 0 && *n <= vars.len()).unwrap_or(vars.len().min(1 << 20))]
}

fn sum(of: &[u8]) -> String {
    Sha256::digest(of).iter().map(|b| format!("{b:02x}")).collect()
}

/// What the machine that arrived has to have: how many bytes from the beginning, and what they add up to.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Seen {
    len: usize,
    sum: String,
}

impl Manager {
    /// Where its variables are in its memory.
    fn flash_at(&self, e: &Entry) -> anyhow::Result<u64> {
        let (vm, file) = (e.vm(), qemu::vars_path(&self.vm_dir(e.vm().id)));
        if vm.settings.arch() != Arch::X86_64 {
            return Ok(64 << 20);
        }
        let code = &self.tools.uefi.as_ref().context("there is no UEFI firmware here")?.0;
        let apart = if qemu::is_joined(&file, code) { 0 } else { std::fs::metadata(code)?.len() };
        Ok((4 << 30) - apart - std::fs::metadata(&file)?.len())
    }

    /// `len` bytes of it, as the machine sees them.
    pub(in crate::manager) async fn flash(&self, e: &Entry, len: usize) -> anyhow::Result<Vec<u8>> {
        let (at, mut all) = (self.flash_at(e)?, Vec::with_capacity(len));
        while all.len() < len {
            let words = (len - all.len()).min(PIECE).div_ceil(8);
            let line = format!("xp /{words}xg {:#x}", at + all.len() as u64);
            let said = e.qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.map_err(plain)?;
            let had = all.len();
            for w in said.as_str().unwrap_or_default().lines().filter_map(|l| l.split_once(": ")).flat_map(|(_, l)| l.split_whitespace()) {
                all.extend(u64::from_str_radix(w.trim_start_matches("0x"), 16).context("QEMU does not say what is in its flash memory")?.to_le_bytes());
            }
            ensure!(all.len() == had + words * 8, "QEMU does not say what is in its flash memory");
        }
        all.truncate(len);
        Ok(all)
    }

    /// Whether its firmware wrote there just now: it does it in many small writes, one after another.
    pub(in crate::manager) fn is_writing_vars(&self, e: &Entry) -> bool {
        e.vm().settings.firmware == Firmware::Uefi
            && std::fs::metadata(qemu::vars_path(&self.vm_dir(e.vm().id))).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t < QUIET))
    }

    /// With the machine stopped: what the other node has to check, or why it cannot be moved now. `before` is what its file had when
    /// its memory began to be sent.
    pub(super) async fn vars_to_check(&self, e: &Entry, before: &[u8]) -> anyhow::Result<Result<Option<Seen>, String>> {
        if e.vm().settings.firmware != Firmware::Uefi || before.is_empty() {
            return Ok(Ok(None));
        }
        let now = qemu::read_vars(&self.vm_dir(e.vm().id))?;
        let now = store(&now);
        // In the middle of a write it answers how the write goes, and not what there is.
        let halfway = self.flash(e, 16).await?.as_slice() != now.get(..16).context("The file of its UEFI variables is too short")?;
        Ok(match halfway {
            false => Ok(Some(Seen { len: now.len(), sum: sum(now) })),
            // Nothing was written, so nothing can be missing.
            true if now == store(before) => Ok(None),
            true => Err(RESTLESS.into()),
        })
    }

    /// In the node where it arrives, before it runs.
    pub(super) async fn check_vars(&self, e: &Entry, want: &Seen) -> anyhow::Result<()> {
        ensure!(want.len as u64 <= qemu::MAX_VARS, "Its UEFI variables are too large");
        let since = Instant::now();
        let same = sum(&self.flash(e, want.len).await?) == want.sum;
        println!("Machine {}: its UEFI variables were looked at in {} ms, and they are {}", e.vm().id, since.elapsed().as_millis(), if same { "as they were" } else { "not whole" });
        ensure!(same, RESTLESS);
        Ok(())
    }

    /// What `check_vars` will take, in ms, by what a small part takes here.
    pub(super) async fn time_of_vars(&self, e: &Entry, vars: &[u8]) -> f64 {
        if e.vm().settings.firmware != Firmware::Uefi || vars.is_empty() {
            return 0.0;
        }
        let since = Instant::now();
        match self.flash(e, PIECE.min(vars.len())).await {
            Ok(_) => since.elapsed().as_secs_f64() * 1e3 * (store(vars).len() as f64 / PIECE as f64),
            Err(_) => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_variables_are_looked_at() {
        let mut v = vec![0xffu8; 4 << 20];
        assert_eq!(store(&v).len(), 1 << 20, "without a header, no more than this");
        v[32..40].copy_from_slice(&0x84000u64.to_le_bytes());
        v[40..44].copy_from_slice(b"_FVH");
        assert_eq!(store(&v).len(), 0x84000);
        assert_eq!((store(&v[..100]).len(), store(&[]).len()), (100, 0), "one that was cut");
        assert_eq!(sum(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }
}
