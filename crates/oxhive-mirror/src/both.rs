//! Keeps what both drives start with the same: after each update of the kernel or of the loader, each time that the node starts and
//! each time that a drive comes or goes. One drive at a time, the one that the node did not start from first.

use crate::array::Array;
use crate::disk::{Disk, Places, Result, tool};
use crate::efi::{self, Entry, Firmware};
use crate::half::{self, Half, choose};
use crate::start::{self, Known, Wanted};
use rustix::mount::{MountFlags, UnmountFlags, mount, unmount};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const CONFIG: &str = "/etc/oxhive/mirror.json";
pub const RUN: &str = "/run/oxhive-mirror";
pub const KEPT: &str = "/var/lib/oxhive-mirror";
pub const LABEL: &str = "OXHIVE-EFI";

/// Written when the node is installed. Without it nothing of this runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub mirror: String,
}

pub fn config() -> Result<[u8; 16]> {
    let b = std::fs::read(CONFIG).map_err(|e| format!("{CONFIG}: {e}"))?;
    let c: Config = serde_json::from_slice(&b).map_err(|e| format!("{CONFIG}: {e}"))?;
    half::from_uuid(&c.mirror).ok_or_else(|| format!("{CONFIG} does not say which mirror is the one of this node"))
}

/// The half that goes with the partition from which the loader took the kernel.
pub fn started_from() -> Option<String> {
    let t = std::fs::read_to_string("/proc/cmdline").ok()?;
    t.split_whitespace().find_map(|w| w.strip_prefix("oxhive.half=")).filter(|h| !h.is_empty()).map(String::from)
}

/// What was found in each drive, by the identity of its half.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub start: Vec<String>,
    pub entry: Option<bool>,
}

pub type Report = BTreeMap<String, Found>;

/// One drive of the mirror, with the partition of its half.
#[derive(Clone, Debug)]
pub struct Side {
    pub disk: Disk,
    pub part: String,
    pub half: Half,
}

impl Side {
    pub fn own(&self) -> String {
        half::uuid(&self.half.own)
    }
}

/// Those that the mirror uses now. While the node is being installed too.
pub fn sides(p: &Places, set: &[u8; 16]) -> Vec<Side> {
    sides_of(p, p.halves(set))
}

pub fn sides_of(p: &Places, halves: Vec<(String, Half)>) -> Vec<Side> {
    let used: Vec<String> = match Array::now(p) {
        Some(a) => a.members.into_iter().filter(|m| !m.failed && !m.away).map(|m| m.part).collect(),
        None => choose(&halves.iter().map(|h| h.1.clone()).collect::<Vec<_>>()).with.into_iter().map(|n| halves[n].0.clone()).collect(),
    };
    let disks = p.disks();
    halves.into_iter().filter(|(n, _)| used.contains(n)).filter_map(|(part, half)| {
        let on = p.disk_of(&part)?;
        Some(Side { disk: disks.iter().find(|d| d.name == on)?.clone(), part, half })
    }).collect()
}

/// From here on what this process mounts is seen by nobody else.
pub fn apart() -> Result<()> {
    use rustix::thread::{UnshareFlags, unshare_unsafe};
    // SAFETY: called before any other thread, and it only changes the view of the file systems.
    unsafe { unshare_unsafe(UnshareFlags::NEWNS) }.map_err(|e| format!("a view of its own of the file systems: {e}"))?;
    rustix::mount::mount_change("/", rustix::mount::MountPropagationFlags::DOWNSTREAM | rustix::mount::MountPropagationFlags::REC).map_err(|e| format!("a view of its own of the file systems: {e}"))
}

struct Mounted(PathBuf);

impl Mounted {
    fn new(dev: &Path, write: bool) -> Result<Self> {
        let at = Path::new(RUN).join(if write { "write" } else { "read" });
        std::fs::create_dir_all(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        let mut flags = MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC;
        if !write {
            flags |= MountFlags::RDONLY;
        }
        mount(dev, &at, "vfat", flags, Some(c"umask=0077,errors=remount-ro")).map_err(|e| format!("it cannot be opened: {e}"))?;
        Ok(Self(at))
    }

    fn close(self) -> Result<()> {
        let at = self.0.clone();
        std::mem::forget(self);
        unmount(&at, UnmountFlags::empty()).map_err(|e| format!("it could not be closed: {e}"))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = unmount(&self.0, UnmountFlags::DETACH);
    }
}

/// One at a time, also between the service and what the packages of the system run.
fn alone() -> Result<std::fs::File> {
    std::fs::create_dir_all(RUN).map_err(|e| format!("{RUN}: {e}"))?;
    let f = std::fs::File::create(Path::new(RUN).join("start.lock")).map_err(|e| format!("{RUN}: {e}"))?;
    rustix::fs::flock(&f, rustix::fs::FlockOperation::LockExclusive).map_err(|e| format!("{RUN}: {e}"))?;
    Ok(f)
}

pub fn put_file(path: &Path, what: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().expect("it has a folder"))?;
    let new = path.with_extension("new");
    let mut f = std::fs::File::create(&new)?;
    f.write_all(what)?;
    f.sync_all()?;
    std::fs::rename(new, path)
}

fn reported() -> PathBuf {
    Path::new(RUN).join("start.json")
}

pub fn report() -> Report {
    std::fs::read(reported()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn make_fat(dev: &Path) -> Result<()> {
    tool("mkfs.vfat", &["-F32", "-n", LABEL, &dev.to_string_lossy()], "", Duration::from_secs(120)).map(drop)
}

#[derive(Clone, Copy, Default)]
pub struct Way<'a> {
    pub write: bool,
    /// Reads everything from the drives, instead of only its size.
    pub deep: bool,
    /// Says again that these are the last that were in use: when the node starts, and when a drive goes.
    pub mark: bool,
    /// Partitions to start with that no longer count, because their drive was changed.
    pub gone: &'a [String],
}

/// Whether nobody closed it: there was a cut while something was written in it. The size of a file says nothing then.
fn left_open(dev: &Path) -> bool {
    crate::disk::direct(dev, 0, 4096).is_ok_and(|b| b[0x41] & 1 != 0)
}

fn esp(p: &Places, s: &Side) -> Result<crate::disk::Part> {
    p.parts(&s.disk).into_iter().find(|p| p.number == 2).ok_or_else(|| "the partition to start with is not there".into())
}

fn entry_of(p: &Places, s: &Side) -> Option<Entry> {
    let part = esp(p, s).ok()?;
    Some(efi::wanted(&s.disk.end(), 2, part.begins, part.size, &p.part_id(&s.disk, 2)?))
}

pub fn look(p: &Places, set: &[u8; 16], way: Way) -> Result<Report> {
    let _alone = alone()?;
    let mut sides = sides(p, set);
    if sides.is_empty() {
        return Err("no half of the mirror was found".into());
    }
    let from = started_from();
    sides.sort_by_key(|s| Some(s.own()) == from);
    let known_at = Path::new(KEPT).join("known.json");
    let mut known = Known::load(&known_at);
    let want = Wanted::now(&half::uuid(set), &mut known)?;
    let _ = put_file(&known_at, &serde_json::to_vec(&known).unwrap_or_default());
    let loader = start::bios(Path::new(RUN))?;

    let (mut out, mut life, mut wrong) = (Report::new(), 0, false);
    let mut cut = false;
    for s in &sides {
        let seen = esp(p, s).and_then(|e| {
            let dev = p.dev.join(&e.name);
            let open = left_open(&dev);
            cut |= open;
            let m = Mounted::new(&dev, false)?;
            life = life.max(Wanted::pointer(&m.0).map_or(0, |p| p.life));
            let d = want.differs(&m.0, &s.own(), way.deep || open);
            m.close()?;
            Ok(d)
        });
        let start = seen.unwrap_or_else(|e| vec![e]);
        wrong |= !start.is_empty();
        out.insert(s.own(), Found { start, entry: None });
    }
    if way.write && (wrong || cut || way.mark) {
        let life = start::next_life(life);
        for s in &sides {
            let once = |deep: bool| -> Result<()> {
                let dev = p.dev.join(esp(p, s)?.name);
                let deep = deep || left_open(&dev);
                // After a cut it says that it was open. What was left halfway is not used by anything.
                let _ = tool("fsck.fat", &["-a", &dev.to_string_lossy()], "", Duration::from_secs(120));
                let m = Mounted::new(&dev, true)?;
                let r = want.write(&m.0, &s.own(), life, deep);
                m.close().and(r)
            };
            // Everything in it can be made again from the system, so one that is damaged is made anew.
            let r = once(way.deep).or_else(|e| {
                eprintln!("What {} starts with: {e}. It is made again", s.disk.name);
                make_fat(&p.dev.join(esp(p, s)?.name))?;
                once(false)
            });
            let start = r.and_then(|()| {
                let m = Mounted::new(&p.dev.join(esp(p, s)?.name), false)?;
                let d = want.differs(&m.0, &s.own(), way.deep);
                m.close()?;
                Ok(d)
            });
            out.insert(s.own(), Found { start: start.unwrap_or_else(|e| vec![e]), entry: None });
        }
    }
    for s in &sides {
        // With other sectors no BIOS starts from it.
        if s.disk.sector == 512 {
            let r = p.parts(&s.disk).iter().find(|p| p.number == 1).ok_or_else(|| "the partition of the loader for BIOS is not there".to_string())
                .and_then(|one| start::bios_on(&p.dev.join(&s.disk.name), one.begins, &loader.0, &loader.1, way.write));
            let at = &mut out.get_mut(&s.own()).expect("it was put above").start;
            match r {
                Ok(true) => {}
                Ok(false) => at.push("the loader for BIOS".into()),
                Err(e) => at.push(e),
            }
        }
    }
    if let Some(f) = Firmware::of(&p.sys) {
        let want: Vec<Entry> = sides.iter().filter_map(|s| entry_of(p, s)).collect();
        if way.write && let Err(e) = f.make(&want, way.gone) {
            eprintln!("{e}");
        }
        for s in &sides {
            let has = entry_of(p, s).is_some_and(|e| f.has(std::slice::from_ref(&e)));
            out.get_mut(&s.own()).expect("it was put above").entry = Some(has);
        }
    }
    let _ = put_file(&reported(), &serde_json::to_vec(&out).unwrap_or_default());
    Ok(out)
}
