//! The control groups of the machines, inside the one that systemd hands over to `oxhive.service`
//! (`Delegate=`). No privilege is needed for that. See docs/RESOURCES.md.
//!
//! All of them hang directly from the one of the service: if they were in one of their own, an earlier
//! version, which does not ask for the control group, could not start again on top of them.

use crate::confine::Seat;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `DelegateSubgroup=` of the unit: where systemd puts the service itself.
const OURS: &str = "manager";
const PREFIX: &str = "machine-";
/// Microseconds in which a limit of processor is counted. Shorter than usual: a machine that has used up
/// its part waits less for the next one.
const PERIOD: u64 = 50_000;

/// What the group of a machine has to have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub weight: u32,
    /// In percent of a core.
    pub cpu_limit: Option<u32>,
    /// In bytes. None for one whose memory was taken before it was in its group.
    pub ceiling: Option<u64>,
}

/// Counters that only grow, and the memory now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub at: Instant,
    /// Microseconds with something that wanted the processor and did not have it. None if the kernel does
    /// not say.
    pub waited: Option<u64>,
    /// Microseconds of processor that it has used.
    pub used: u64,
    /// Microseconds of the periods in which its own limit stopped it. Not `throttled_usec`, which adds up
    /// those of every processor.
    pub held: u64,
    /// What it takes, with the cache of its files.
    pub memory: u64,
}

/// Why a machine ended, if the kernel ended it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Killed {
    /// It went past its own ceiling.
    Ceiling,
    /// The node had no memory left.
    Node,
    /// `systemd-oomd` chose it before the node had none left.
    Early,
}

pub struct Groups {
    root: PathBuf,
}

fn number(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' ')?.trim().parse().ok())
}

/// The first microseconds of `cpu.pressure`, those of `some`.
fn pressure(text: &str) -> Option<u64> {
    text.lines().find(|l| l.starts_with("some "))?.split_whitespace().find_map(|w| w.strip_prefix("total="))?.parse().ok()
}

fn set(path: &Path, value: &str) -> std::io::Result<()> {
    // Everything at once: the kernel takes each write as a whole order.
    OpenOptions::new().write(true).truncate(true).open(path)?.write_all(value.as_bytes())
}

fn get(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    File::open(path)?.read_to_string(&mut text)?;
    Ok(text.trim().into())
}

/// What `systemd-oomd` writes on a group before it kills what is inside. Anybody who can read the group can read it.
fn chosen(dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut text = [0; 24];
        rustix::fs::getxattr(dir, "user.oomd_ooms", &mut text[..]).ok().and_then(|n| std::str::from_utf8(&text[..n]).ok()?.trim().parse::<u64>().ok()).is_some_and(|n| n > 0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        false
    }
}

impl Groups {
    /// The one that this service was given, or why there is none.
    pub fn find() -> Result<Self, String> {
        let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        Self::given(Path::new("/sys/fs/cgroup"), &own)
    }

    /// In a folder with plain files, which limit nothing, to look at what is written.
    #[cfg(test)]
    pub fn pretend(root: PathBuf) -> Self {
        std::fs::create_dir_all(root.join(OURS)).unwrap();
        std::fs::write(root.join(OURS).join("cpu.weight"), "100").unwrap();
        Self { root }
    }

    #[cfg(test)]
    pub fn pretend_for(&self, id: u32, pid: u32) {
        std::fs::create_dir_all(self.of(id)).unwrap();
        for (f, v) in [("cpu.weight", "100".into()), ("cpu.max", "max 100000".into()), ("memory.max", "max".into()), ("memory.swap.max", "max".into()), ("cgroup.procs", pid.to_string())] {
            std::fs::write(self.of(id).join(f), v).unwrap();
        }
    }

    fn given(mount: &Path, own: &str) -> Result<Self, String> {
        if !mount.join("cgroup.controllers").is_file() {
            return Err("This node has no control groups of version 2".into());
        }
        let path = own.lines().find_map(|l| l.strip_prefix("0::/")).ok_or("This node has no control groups of version 2")?;
        let not = "The system did not hand over its control group to this service. It takes the service of the package and systemd 254 or later";
        let above = path.strip_suffix(OURS).and_then(|p| p.strip_suffix('/')).filter(|p| !p.is_empty()).ok_or(not)?;
        let g = Self { root: mount.join(above) };
        g.prepare().map_err(|e| format!("The control group of this service cannot be used: {e}"))?;
        Ok(g)
    }

    fn prepare(&self) -> std::io::Result<()> {
        // What an earlier version left running is here, and a group with processes cannot have others that
        // are limited inside. The machines among them go to their own later.
        let ours = self.root.join(OURS).join("cgroup.procs");
        for _ in 0..5 {
            let here = get(&self.root.join("cgroup.procs"))?;
            if here.is_empty() {
                break;
            }
            for pid in here.lines() {
                match set(&ours, pid) {
                    // It ended meanwhile.
                    Err(e) if e.raw_os_error() != Some(3) => return Err(e),
                    _ => {}
                }
            }
        }
        for c in ["cpu", "memory"] {
            set(&self.root.join("cgroup.subtree_control"), &format!("+{c}"))?;
        }
        Ok(())
    }

    fn of(&self, id: u32) -> PathBuf {
        self.root.join(format!("{PREFIX}{id}"))
    }

    /// A new group for a machine about to start.
    pub fn open(&self, id: u32) -> std::io::Result<()> {
        match std::fs::create_dir(self.of(id)) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    }

    /// For whoever starts it to sit in it before anything else.
    pub fn seat(&self, id: u32) -> std::io::Result<Seat> {
        OpenOptions::new().write(true).open(self.of(id).join("cgroup.procs"))
    }

    pub fn holds(&self, id: u32, pid: u32) -> bool {
        get(&self.of(id).join("cgroup.procs")).is_ok_and(|t| t.lines().any(|l| l == pid.to_string()))
    }

    /// One that was already running. The memory that it had taken stays counted where it was.
    pub fn bring(&self, id: u32, pid: u32) -> std::io::Result<()> {
        self.open(id)?;
        // Nothing else says later that this happened.
        set(&self.of(id).join("memory.max"), "max")?;
        set(&self.of(id).join("cgroup.procs"), &pid.to_string())
    }

    /// In bytes. None if its memory is not counted, and so not limited.
    pub fn ceiling(&self, id: u32) -> Option<u64> {
        get(&self.of(id).join("memory.max")).ok()?.parse().ok()
    }

    /// Only writes what is different.
    pub fn apply(&self, id: u32, r: &Rule) -> std::io::Result<()> {
        let quota = r.cpu_limit.map_or("max".into(), |l| (u64::from(l) * PERIOD / 100).to_string());
        self.settle(&self.of(id), "cpu.weight", &r.weight.to_string())?;
        self.settle(&self.of(id), "cpu.max", &format!("{quota} {PERIOD}"))?;
        if let Some(c) = r.ceiling {
            // The kernel counts whole pages.
            let c = (c & !0xffff).to_string();
            // As much again of swap, which is where a machine out of control goes on when it cannot take more.
            match self.settle(&self.of(id), "memory.swap.max", &c) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            self.settle(&self.of(id), "memory.max", &c)?;
        }
        Ok(())
    }

    pub fn weigh_ours(&self, weight: u32) -> std::io::Result<()> {
        self.settle(&self.root.join(OURS), "cpu.weight", &weight.to_string())
    }

    fn settle(&self, dir: &Path, file: &str, value: &str) -> std::io::Result<()> {
        let path = dir.join(file);
        if get(&path)? == value { Ok(()) } else { set(&path, value) }
    }

    pub fn read(&self, id: u32) -> Option<Reading> {
        let text = |f: &str| get(&self.of(id).join(f)).ok();
        let stat = text("cpu.stat")?;
        Some(Reading {
            at: Instant::now(),
            used: number(&stat, "usage_usec")?,
            waited: text("cpu.pressure").and_then(|t| pressure(&t)),
            held: number(&stat, "nr_throttled").unwrap_or(0) * PERIOD,
            memory: text("memory.current")?.parse().ok()?,
        })
    }

    pub fn killed(&self, id: u32) -> Option<Killed> {
        let t = get(&self.of(id).join("memory.events")).ok()?;
        let n = |k| number(&t, k).unwrap_or(0);
        match () {
            _ if n("oom_kill") > 0 => Some(if n("oom") > 0 { Killed::Ceiling } else { Killed::Node }),
            _ if chosen(&self.of(id)) => Some(Killed::Early),
            _ => None,
        }
    }

    /// Whether something above the machines has a limit of memory.
    pub fn is_limited(&self) -> bool {
        // The group of the whole system has no such file, and there it ends.
        self.root.ancestors().map_while(|d| get(&d.join("memory.max")).ok()).any(|m| m != "max")
    }

    /// Removes it if nothing is left in it. `Ok` also if it was not there.
    pub fn close(&self, id: u32) -> std::io::Result<()> {
        match std::fs::remove_dir(self.of(id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// The machines that have one.
    pub fn all(&self) -> Vec<u32> {
        let of = |e: std::fs::DirEntry| e.file_name().to_str()?.strip_prefix(PREFIX)?.parse().ok();
        std::fs::read_dir(&self.root).into_iter().flatten().flatten().filter_map(of).collect()
    }
}

/// Who goes first when the memory of the node runs out.
pub fn first_to_go(pid: u32, how: i32) -> std::io::Result<()> {
    let path = PathBuf::from(format!("/proc/{pid}/oom_score_adj"));
    // A service that was already moved by its administrator keeps that as the least.
    let least: i32 = get(Path::new("/proc/self/oom_score_adj"))?.parse().unwrap_or(0);
    let want = how.max(least).to_string();
    if get(&path)? == want { Ok(()) } else { set(&path, &want) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_kernel_writes() {
        assert_eq!(pressure("some avg10=0.00 avg60=0.12 avg300=0.05 total=123456\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=9\n"), Some(123456));
        assert_eq!(pressure(""), None);
        let events = "low 0\nhigh 0\nmax 12\noom 1\noom_kill 1\noom_group_kill 0\n";
        assert_eq!((number(events, "oom"), number(events, "oom_kill"), number(events, "none")), (Some(1), Some(1), None));
    }

    #[test]
    fn a_limit_above_is_not_the_memory_of_the_node() {
        let dir = std::env::temp_dir().join(format!("oxhive-above-{}", crate::auth::random_hex(6).unwrap()));
        let root = dir.join("some.slice/oxhive.service");
        std::fs::create_dir_all(root.join("machine-1")).unwrap();
        let g = Groups { root: root.clone() };
        std::fs::write(root.join("memory.max"), "max\n").unwrap();
        std::fs::write(dir.join("some.slice/memory.max"), "max\n").unwrap();
        assert!(!g.is_limited());
        for (events, said) in [("oom 0\noom_kill 0\n", None), ("oom 0\noom_kill 1\n", Some(Killed::Node)), ("oom 2\noom_kill 1\n", Some(Killed::Ceiling))] {
            std::fs::write(root.join("machine-1/memory.events"), events).unwrap();
            assert_eq!(g.killed(1), said);
        }
        #[cfg(target_os = "linux")]
        for (events, mark, said) in [("oom 0\noom_kill 0\n", "0", None), ("oom 0\noom_kill 0\n", "1", Some(Killed::Early)), ("oom 0\noom_kill 1\n", "1", Some(Killed::Node))] {
            std::fs::write(root.join("machine-1/memory.events"), events).unwrap();
            rustix::fs::setxattr(root.join("machine-1"), "user.oomd_ooms", mark.as_bytes(), rustix::fs::XattrFlags::empty()).unwrap();
            assert_eq!(g.killed(1), said, "{events} {mark}");
        }
        std::fs::write(dir.join("some.slice/memory.max"), "1073741824\n").unwrap();
        assert!(g.is_limited());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn says_why_there_is_none() {
        let dir = std::env::temp_dir().join(format!("oxhive-groups-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("system.slice/oxhive.service")).unwrap();
        let why = |own: &str| Groups::given(&dir, own).err().unwrap();
        assert!(why("0::/system.slice/oxhive.service/manager\n").contains("version 2"));
        std::fs::write(dir.join("cgroup.controllers"), "cpu memory").unwrap();
        assert!(why("5:cpu:/a\n").contains("version 2"));
        for own in ["0::/\n", "0::/manager\n", "0::/system.slice/oxhive.service\n", "0::/user.slice/other-manager\n"] {
            assert!(why(own).contains("did not hand over"), "{own}");
        }
        assert!(why("0::/system.slice/oxhive.service/manager\n").contains("cannot be used"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
