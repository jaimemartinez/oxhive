// Spec: docs/engine-specs/tpm.md
// Public: Linux, Documentation/security/tpm and Documentation/ABI (/dev/tpmN, and /sys/class/tpm/tpmN/device/cancel); TCG Trusted Platform Module Library 2.0, part 3
//! The TPM of the node, given to one machine. The kernel lets only one program have it.
//!
//! It is not started again when the machine is: its registers go on with what the node and this machine put in them, and it cannot be moved. So it is for whoever wants that very chip; for all the rest, `swtpm`.
use crate::work::{AFTER_HURRY, Far, Wait, Woken};
use crate::words::{self, HEADER, Version};
use oxhive_engine_base::Secret;
use rustix::fs::{Mode, OFlags};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) struct Host {
    device: File,
    cancel: File,
    pub(crate) version: Version,
}

/// Where the kernel takes the order to end what runs.
fn cancel_path(device: &Path) -> Option<PathBuf> {
    let name = device.file_name()?.to_str()?;
    ["/sys/class/tpm", "/sys/class/misc"].iter().map(|c| Path::new(c).join(name).join("device/cancel")).find(|p| p.exists())
}

impl Host {
    pub(crate) fn open(path: &Path, cancel: Option<&Path>) -> Result<Host, String> {
        let open = |p: &Path, how| rustix::fs::open(p, how | OFlags::CLOEXEC, Mode::empty()).map(File::from).map_err(io::Error::from);
        let device = open(path, OFlags::RDWR | OFlags::NONBLOCK).map_err(|e| format!("Cannot access TPM device using '{}': {e}", path.display()))?;
        let cancel = match cancel {
            Some(p) => open(p, OFlags::WRONLY).map_err(|e| format!("tpm_passthrough: Could not open TPM cancel path: {e}"))?,
            None => {
                let guess = cancel_path(path).ok_or("tpm_passthrough: Could not guess TPM cancel path")?;
                open(&guess, OFlags::WRONLY).map_err(|e| format!("tpm_passthrough: Could not open TPM cancel path: {e}"))?
            }
        };
        let mut it = Host { device, cancel, version: Version::Two };
        // What it can do of its registers, in the way of each version.
        const TWO: [u8; 22] = [0x80, 1, 0, 0, 0, 22, 0, 0, 1, 0x7a, 0, 0, 0, 6, 0, 0, 1, 0, 0, 0, 0, 1];
        let mut wait = Wait::alone().map_err(|e| e.to_string())?;
        let answer = it.ask(&Secret::of(&TWO), 4096, &mut wait, Some(Duration::from_secs(5))).map_err(|e| format!("'{}' is not a TPM device: {e}", path.display()))?;
        it.version = match answer.as_ref().and_then(|a| a.as_slice().get(..2)) {
            Some([0x80, 1]) => Version::Two,
            Some([0, 0xc4]) => Version::Old,
            _ => return Err(format!("'{}' is not a TPM device.", path.display())),
        };
        Ok(it)
    }

    fn ask(&mut self, bytes: &Secret, most: usize, wait: &mut Wait, mut limit: Option<Duration>) -> io::Result<Option<Secret>> {
        // One order, whole, in one write; and its answer in one read.
        if self.device.write(bytes.as_slice())? != bytes.len() {
            return Ok(None);
        }
        while let Woken::Hurry = wait.wait(self.device.as_fd(), limit)? {
            limit = Some(AFTER_HURRY);
            let _ = self.cancel.write(b"-");
        }
        let mut all = Secret::new(most);
        let len = match all.piece(0, most) {
            Some(to) => self.device.read(to)?,
            None => 0,
        };
        let whole = |a: &[u8]| a.len() >= HEADER && words::length(a) == u32::try_from(a.len()).ok();
        Ok(all.as_slice().get(..len).filter(|a| whole(a)).map(Secret::of))
    }
}

const STAYS: &str = "Migration disabled: the TPM of the node stays in the node";

impl Far for Host {
    fn begin(&mut self, _most: u32) -> Result<bool, String> {
        Ok(false)
    }
    fn order(&mut self, place: u8, most: u32, bytes: &Secret, wait: &mut Wait) -> Option<Secret> {
        // The kernel speaks to it from the first place, and nobody can say another one.
        if place != 0 {
            return None;
        }
        self.ask(bytes, most as usize, wait, None).ok().flatten()
    }
    fn not_measured(&mut self, _place: u8) -> bool {
        false
    }
    fn take(&mut self) -> Result<Secret, String> {
        Err(STAYS.into())
    }
    fn put(&mut self, _state: &[u8]) -> Result<(), String> {
        Err(STAYS.into())
    }
    fn goes_on(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self) {}
}
