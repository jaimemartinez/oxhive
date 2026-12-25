//! Log of each module in a file rotated by size.
//!
//! The module writes straight to the file, without pipes: a grandchild (QEMU) that inherits the
//! output holds nobody up, and if the supervisor dies the module can keep writing.
//! Since the process keeps the file open, rotation copies and truncates.

use crate::config::Log;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct ModuleLog {
    path: PathBuf,
    cfg: Log,
    turn: Mutex<()>,
}

impl ModuleLog {
    pub fn new(dir: &Path, name: &str, cfg: Log) -> Self {
        Self { path: dir.join(format!("{name}.log")), cfg, turn: Mutex::new(()) }
    }

    /// Opens the file in append mode, so the module keeps writing correctly after truncation.
    pub fn open(&self) -> io::Result<File> {
        let mut o = OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600); // may contain initial passwords
        }
        o.open(&self.path)
    }

    fn old(&self, n: u32) -> PathBuf {
        self.path.with_extension(format!("log.{n}"))
    }

    /// Rotates if over the limit. Anything written between the copy and the truncation is lost.
    pub fn rotate_if_needed(&self) -> io::Result<()> {
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        let len = match std::fs::metadata(&self.path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if len <= self.cfg.max_bytes {
            return Ok(());
        }
        let copied = self.copy_old();
        // Better to lose logs than to fill the disk the VMs depend on.
        if copied.is_ok() || len > self.cfg.max_bytes.saturating_mul(4) {
            OpenOptions::new().write(true).open(&self.path)?.set_len(0)?;
        }
        copied
    }

    fn copy_old(&self) -> io::Result<()> {
        if self.cfg.keep == 0 {
            return Ok(());
        }
        for n in (1..self.cfg.keep).rev() {
            match std::fs::rename(self.old(n), self.old(n + 1)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let mut src = File::open(&self.path)?;
        // Only the tail: also bounds the copies if the module writes non-stop.
        let len = src.metadata()?.len();
        src.seek(SeekFrom::Start(len.saturating_sub(self.cfg.max_bytes)))?;
        let mut o = OpenOptions::new();
        o.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut dst = o.open(self.old(1))?;
        // Limit in case it grows during the copy.
        io::copy(&mut io::Read::take(src, self.cfg.max_bytes.saturating_mul(2)), &mut dst)?;
        Ok(())
    }
}
