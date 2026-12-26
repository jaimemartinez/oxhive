//! The control group of the modules that go first, beside `manager`, where systemd puts the rest of Oxhive, and
//! beside those of the machines. In `manager` they would share its tenth of the processor with the page, the copies and
//! everything that Oxhive starts for a while. See docs/RESOURCES.md.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};

/// `DelegateSubgroup=` of the unit.
const MANAGER: &str = "manager";
const FIRST: &str = "first";
/// The most that the kernel takes: as much as the largest machine.
const WEIGHT: &str = "10000";
/// Microseconds in which the limit is counted.
const PERIOD: u64 = 100_000;

/// The most that they take, in each period: a quarter of the processors, and one whole at least. With the weight alone
/// something wrong in them would leave the machines without what they were guaranteed.
fn limit(processors: usize) -> u64 {
    (processors as u64 * PERIOD / 4).max(PERIOD)
}

fn set(path: &Path, value: &str) -> Result<()> {
    // Everything at once: the kernel takes each write as a whole order.
    OpenOptions::new().write(true).truncate(true).open(path)?.write_all(value.as_bytes())
}

/// Where whoever starts one of them has to sit before anything else. None if systemd did not hand over the control group,
/// or if it was asked not to: to compare, and to leave it as it was.
pub fn seat() -> Result<Option<File>> {
    if std::env::var_os("OXHIVE_WITHOUT_FIRST").is_some() {
        return Ok(None);
    }
    let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    match given(Path::new("/sys/fs/cgroup"), &own) {
        Some(root) => make(&root, std::thread::available_parallelism().map_or(1, usize::from)).map(Some),
        None => Ok(None),
    }
}

fn given(mount: &Path, own: &str) -> Option<PathBuf> {
    let path = own.lines().find_map(|l| l.strip_prefix("0::/"))?;
    path.strip_suffix(MANAGER)?.strip_suffix('/').filter(|p| !p.is_empty()).map(|p| mount.join(p))
}

fn make(root: &Path, processors: usize) -> Result<File> {
    let dir = root.join(FIRST);
    match std::fs::create_dir(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    // Without this the group has nothing to write its part in.
    set(&root.join("cgroup.subtree_control"), "+cpu")?;
    set(&dir.join("cpu.max"), &format!("{} {PERIOD}", limit(processors)))?;
    set(&dir.join("cpu.weight"), WEIGHT)?;
    OpenOptions::new().write(true).open(dir.join("cgroup.procs"))
}

/// Between `fork` and `exec`. If it cannot, it starts where it was.
pub fn sit(seat: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: one system call, with memory that lasts forever. 0 is this process.
    unsafe { libc::write(seat.as_raw_fd(), b"0".as_ptr().cast(), 1) };
}

/// Whether this process is there.
pub fn holds(pid: u32) -> bool {
    let mut text = String::new();
    let read = File::open(format!("/proc/{pid}/cgroup")).and_then(|mut f| f.read_to_string(&mut text));
    read.is_ok() && text.lines().any(|l| l.starts_with("0::/") && l.ends_with(&format!("/{FIRST}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_beside_the_manager() {
        let root = |own: &str| given(Path::new("/m"), own);
        assert_eq!(root("0::/system.slice/oxhive.service/manager\n"), Some("/m/system.slice/oxhive.service".into()));
        for other in ["", "5:cpu:/a/manager\n", "0::/\n", "0::/manager\n", "0::/system.slice/oxhive.service\n", "0::/user.slice/other-manager\n"] {
            assert_eq!(root(other), None, "{other}");
        }
    }

    #[test]
    fn it_always_has_a_limit() {
        assert_eq!([1, 2, 4, 6, 64].map(limit), [100_000, 100_000, 100_000, 150_000, 1_600_000]);
        let root = std::env::temp_dir().join(format!("oxhive-first-{}", std::process::id()));
        let dir = root.join(FIRST);
        std::fs::create_dir_all(&dir).unwrap();
        for f in [root.join("cgroup.subtree_control"), dir.join("cpu.max"), dir.join("cpu.weight"), dir.join("cgroup.procs")] {
            std::fs::write(f, "").unwrap();
        }
        make(&root, 8).unwrap();
        make(&root, 8).unwrap();
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!((read("cpu.max").as_str(), read("cpu.weight").as_str()), ("200000 100000", "10000"));
        // Without a limit nobody sits there.
        std::fs::remove_file(dir.join("cpu.max")).unwrap();
        assert!(make(&root, 8).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
