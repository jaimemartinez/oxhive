//! Log of each module in a file rotated by size.
//!
//! The module writes straight to the file, without pipes: a grandchild (QEMU) that inherits the
//! output holds nobody up, and if the supervisor dies the module can keep writing.
//! Since the process keeps the file open, rotation copies and truncates.
//!
//! What it writes has no time, and we do not see it pass. So beside it, in `NAME.times`, goes how long
//! the file was and when: `BYTES SECONDS` in each line. What is before that point was written by then.

use crate::config::Log;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A module that never stops writing gets one mark in this time.
const APART: Duration = Duration::from_secs(10);

/// The last mark: how long the file was, and when it was made.
#[derive(Default)]
struct Mark {
    len: Option<u64>,
    at: Option<Instant>,
}

pub struct ModuleLog {
    path: PathBuf,
    cfg: Log,
    turn: Mutex<Mark>,
}

impl ModuleLog {
    pub fn new(dir: &Path, name: &str, cfg: Log) -> Self {
        Self { path: dir.join(format!("{name}.log")), cfg, turn: Mutex::default() }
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

    fn times(&self) -> PathBuf {
        self.path.with_extension("times")
    }

    /// Writes down until where the file had got by now.
    pub fn mark(&self) -> io::Result<()> {
        let mut last = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        self.mark_now(&mut last, false)
    }

    fn mark_now(&self, last: &mut Mark, always: bool) -> io::Result<()> {
        let len = match std::fs::metadata(&self.path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        // What was already there when we started was written by then.
        let before = match last.len {
            Some(n) => n,
            None => std::fs::read_to_string(self.times()).ok().and_then(|t| t.lines().last()?.split_once(' ')?.0.parse().ok()).unwrap_or(0),
        };
        if len == before || (!always && last.at.is_some_and(|t| t.elapsed() < APART) && len > before) {
            last.len = Some(before);
            return Ok(());
        }
        let mut o = OpenOptions::new();
        // A shorter file is another one.
        if len < before { o.write(true).truncate(true) } else { o.append(true) };
        o.create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        o.open(self.times())?.write_all(format!("{len} {now}\n").as_bytes())?;
        *last = Mark { len: Some(len), at: Some(Instant::now()) };
        Ok(())
    }

    /// The marks of the copy, which begins at `from`.
    fn copy_times(&self, from: u64) {
        let text = std::fs::read_to_string(self.times()).unwrap_or_default();
        let kept: String = text.lines().filter_map(|l| {
            let (len, at) = l.split_once(' ')?;
            Some(format!("{} {at}\n", len.parse::<u64>().ok()?.checked_sub(from)?))
        }).collect();
        let _ = std::fs::write(self.times().with_extension("times.1"), kept);
    }

    /// Rotates if over the limit. Anything written between the copy and the truncation is lost.
    pub fn rotate_if_needed(&self) -> io::Result<()> {
        let mut last = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        let len = match std::fs::metadata(&self.path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if len <= self.cfg.max_bytes {
            return Ok(());
        }
        // Without the marks the log is just as good.
        let _ = self.mark_now(&mut last, true);
        let copied = self.copy_old();
        // Better to lose logs than to fill the disk the VMs depend on.
        if copied.is_ok() || len > self.cfg.max_bytes.saturating_mul(4) {
            OpenOptions::new().write(true).open(&self.path)?.set_len(0)?;
            let _ = std::fs::remove_file(self.times());
            *last = Mark { len: Some(0), at: None };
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
            let times = |n: u32| self.times().with_extension(format!("times.{n}"));
            let _ = std::fs::remove_file(times(n + 1));
            let _ = std::fs::rename(times(n), times(n + 1));
        }
        let mut src = File::open(&self.path)?;
        // Only the tail: also bounds the copies if the module writes non-stop.
        let len = src.metadata()?.len();
        let from = len.saturating_sub(self.cfg.max_bytes);
        src.seek(SeekFrom::Start(from))?;
        self.copy_times(from);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_follow_the_file() {
        let dir = std::env::temp_dir().join(format!("oxhive-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = ModuleLog::new(&dir, "vm", Log { max_bytes: 1000, keep: 2 });
        let read = |f: &str| -> Vec<u64> { std::fs::read_to_string(dir.join(f)).unwrap_or_default().lines().map(|l| l.split_once(' ').unwrap().0.parse().unwrap()).collect() };
        let write = |n: usize| log.open().unwrap().write_all(&vec![b'x'; n]).unwrap();
        log.mark().unwrap();
        assert!(read("vm.times").is_empty(), "nothing was written");
        write(10);
        log.mark().unwrap();
        log.mark().unwrap();
        write(10);
        log.mark().unwrap();
        assert_eq!(read("vm.times"), [10], "one that never stops does not fill it with marks");
        // Another supervisor goes on where this one was.
        let again = ModuleLog::new(&dir, "vm", Log { max_bytes: 1000, keep: 2 });
        again.mark().unwrap();
        assert_eq!(read("vm.times"), [10, 20]);
        write(1480);
        again.rotate_if_needed().unwrap();
        // The copy keeps the last 1000 bytes of 1500, and only the marks inside them.
        assert_eq!((read("vm.times.1"), dir.join("vm.times").exists()), (vec![1000], false));
        write(5);
        again.mark().unwrap();
        assert_eq!(read("vm.times"), [5]);
        write(1500);
        again.rotate_if_needed().unwrap();
        assert_eq!((read("vm.times.2"), read("vm.times.1")), (vec![1000], vec![1000]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
