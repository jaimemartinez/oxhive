//! What the drive has, and not what the memory of the system says that it has.
//!
//! After an error Linux forgets what it could not write out, goes on showing it to whoever reads, and
//! says yes to the next one that waits for the drive. A process that opens the database then would answer
//! for votes and entries that a power cut takes away. So before it is opened, that memory is dropped and
//! what is read afterwards is compared with a reading that does not go through it.
//!
//! Where there is no such reading, what is left is the mark of the last process that heard an error. It is
//! kept in memory, and so it lasts as long as what it warns of: until the node is started again.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const AGAIN: &str = "Restarting this node cures it. Until then its machines without high availability go on running: move them or shut them down first";

/// Stays with the database while it is open, and hears the errors that nobody else tells.
pub struct Watch {
    file: File,
    mark: Option<PathBuf>,
    /// What was compared, for whoever starts the service.
    pub compared: Option<String>,
}

impl Watch {
    fn new(file: File, folder: Option<PathBuf>) -> io::Result<Self> {
        let mark = folder.map(|f| Ok::<_, io::Error>(f.join(format!("cluster-drive-error-{}", number(&file)?)))).transpose()?;
        Ok(Self { file, mark, compared: None })
    }

    /// The drive did not keep something that was written.
    pub fn failed(&self, why: &dyn std::fmt::Display) {
        eprintln!("The drive of the cluster database gave an error: {why}");
        if let Some(Err(e)) = self.mark.as_ref().map(std::fs::File::create) {
            eprintln!("WARNING: it could not be noted for the next start: {e}");
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // What the database wrote when it was closed, which does not say whether it could.
        if let Err(e) = self.file.sync_all() {
            self.failed(&e);
        }
    }
}

/// Of the file, and not of its name: a copy put in its place is another one.
#[cfg(unix)]
fn number(file: &File) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok(format!("{}-{}", m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn number(_: &File) -> io::Result<String> {
    Ok("0".into())
}

/// Folder that the restart of the node empties, and nothing before that.
fn folder() -> Option<PathBuf> {
    ["RUNTIME_DIRECTORY", "XDG_RUNTIME_DIR"].iter().find_map(std::env::var_os).map(PathBuf::from).filter(|p| p.is_absolute() && p.is_dir())
}

/// Leaves in the memory of the system what the drive has, or fails.
pub fn check(path: &Path) -> io::Result<Watch> {
    check_with(path, folder(), direct, Duration::from_secs(5))
}

/// Without a direct reading, None.
type Direct = fn(&Path) -> io::Result<Option<Vec<u8>>>;

fn check_with(path: &Path, folder: Option<PathBuf>, direct: Direct, patience: Duration) -> io::Result<Watch> {
    let began = std::time::Instant::now();
    let mut watch = Watch::new(File::open(path)?, folder)?;
    let mut differs = None;
    loop {
        // Nobody is told this error twice. What it means is seen below.
        if let Err(e) = watch.file.sync_all() {
            watch.failed(&e);
        }
        drop_memory(&watch.file)?;
        let Some(there) = direct(path)? else {
            if watch.mark.as_ref().is_some_and(|m| m.exists()) {
                return Err(io::Error::other(format!("the drive of the cluster database gave an error, and here it cannot be read without going through the memory of the system, which may say what the drive does not have. {AGAIN}")));
            }
            eprintln!("WARNING: the cluster database cannot be read here without going through the memory of the system, so it was not compared with what the drive has.");
            return Ok(watch);
        };
        if there == std::fs::read(path)? {
            // The memory no longer says anything else.
            if let Some(m) = watch.mark.as_ref().filter(|m| m.exists()) {
                std::fs::remove_file(m)?;
            }
            watch.compared = Some(format!("The cluster database, {} KiB, is what the drive has: checked in {:.2} s.", there.len() / 1024, began.elapsed().as_secs_f64()));
            return Ok(watch);
        }
        // Whoever is reading it now keeps it there: a backup, for example. A slow drive uses up no patience.
        if differs.get_or_insert_with(std::time::Instant::now).elapsed() >= patience {
            return Err(io::Error::other(format!("the memory of the system says that the cluster database has something that its drive does not have, and does not let go of it. {AGAIN}")));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(target_os = "linux")]
fn drop_memory(file: &File) -> io::Result<()> {
    Ok(rustix::fs::fadvise(file, 0, None, rustix::fs::Advice::DontNeed)?)
}

#[cfg(not(target_os = "linux"))]
fn drop_memory(_: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn direct(path: &Path) -> io::Result<Option<Vec<u8>>> {
    use rustix::fs::{Mode, OFlags};
    use rustix::io::Errno;
    // The memory where it is read has to be aligned as the drive asks, which is never more than this.
    const ALIGN: usize = 4096;
    const PIECE: usize = 1 << 20;
    let none = |e: Errno| matches!(e, Errno::INVAL | Errno::OPNOTSUPP);
    let file = match rustix::fs::open(path, OFlags::RDONLY | OFlags::DIRECT | OFlags::CLOEXEC, Mode::empty()) {
        Err(e) if none(e) => return Ok(None),
        r => r?,
    };
    let len = rustix::fs::fstat(&file)?.st_size as usize;
    let mut memory = vec![0; PIECE + ALIGN];
    let start = memory.as_ptr().align_offset(ALIGN);
    let piece = &mut memory[start..start + PIECE];
    let mut all = Vec::with_capacity(len);
    while all.len() < len {
        match rustix::io::pread(&file, &mut *piece, all.len() as u64) {
            Ok(0) => break,
            Ok(n) => all.extend_from_slice(&piece[..n]),
            Err(Errno::INTR) => {}
            Err(e) if none(e) && all.is_empty() => return Ok(None),
            Err(e) => return Err(io::Error::other(format!("the drive does not let the cluster database be read: {e}"))),
        }
    }
    Ok(Some(all))
}

#[cfg(not(target_os = "linux"))]
fn direct(_: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("r");
        std::fs::write(&path, vec![7; (3 << 20) + 4096]).unwrap();
        (d, path)
    }

    const NOW: Duration = Duration::from_millis(500);

    #[test]
    fn what_the_drive_lacks_is_not_opened() {
        let (d, path) = made();
        let at = || Some(d.path().to_path_buf());
        let said = |r: io::Result<Watch>| r.map(drop).unwrap_err().to_string();
        assert!(said(check_with(&path, at(), |p| std::fs::read(p).map(|mut v| { v[4096] = 0; Some(v) }), NOW)).contains("Restarting this node"));
        assert!(said(check_with(&path, at(), |_| Err(io::Error::other("unreadable")), NOW)).contains("unreadable"));
        // Whoever held it lets go of it.
        check_with(&path, at(), |p| std::fs::read(p).map(|mut v| {
            static LEFT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
            v[0] = LEFT.try_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed, |n| n.checked_sub(1)).map_or(v[0], |_| 0);
            Some(v)
        }), Duration::from_secs(30)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_mark_counts_where_nothing_better_can_be_known() {
        let (d, path) = made();
        let at = || Some(d.path().to_path_buf());
        let w = check_with(&path, at(), |_| Ok(None), NOW).unwrap();
        w.failed(&"test");
        drop(w);
        assert!(check_with(&path, at(), |_| Ok(None), NOW).is_err());
        assert!(check_with(&path, at(), |_| Ok(None), NOW).is_err(), "it stays");
        // Another file with that name was never in that memory. The old one is kept, for its number not to be given again.
        std::fs::rename(&path, d.path().join("old")).unwrap();
        std::fs::copy(d.path().join("old"), &path).unwrap();
        check_with(&path, at(), |_| Ok(None), NOW).unwrap();
        std::fs::rename(d.path().join("old"), &path).unwrap();
        // With a reading of the drive it is known, and the mark is no longer needed.
        check_with(&path, at(), |p| std::fs::read(p).map(Some), NOW).unwrap();
        check_with(&path, at(), |_| Ok(None), NOW).unwrap();
    }
}
