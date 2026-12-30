//! The mirror as the kernel has it now, and what is asked of it.

use crate::disk::{Places, Result, number, text, tool};
use std::path::PathBuf;
use std::time::Duration;

/// It is the only one that this service puts together, so it has always the same name.
pub const NAME: &str = "md0";
pub const DEV: &str = "/dev/md0";
const LIMIT: Duration = Duration::from_secs(60);
/// The files of the node could name another array, or say that this one is not to be touched.
const PLAIN: &str = "--config=/dev/null";

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub part: String,
    pub place: Option<u32>,
    pub good: bool,
    pub failed: bool,
    /// The device is no longer there.
    pub away: bool,
    pub lost: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub places: u32,
    /// Bytes.
    pub size: u64,
    pub members: Vec<Member>,
    pub action: String,
    /// In sectors of 512 bytes.
    pub done: Option<(u64, u64)>,
    /// Bytes each second.
    pub speed: u64,
    pub differs: u64,
}

fn at(p: &Places) -> PathBuf {
    p.sys.join("block").join(NAME).join("md")
}

impl Array {
    /// None if it is not running.
    pub fn now(p: &Places) -> Option<Self> {
        let md = at(p);
        let state = text(md.join("array_state"))?;
        if matches!(state.as_str(), "clear" | "inactive") {
            return None;
        }
        let mut members: Vec<Member> = std::fs::read_dir(&md).ok()?.flatten().filter_map(|e| {
            let d = e.path();
            let part = e.file_name().to_str()?.strip_prefix("dev-")?.to_string();
            let state = text(d.join("state")).unwrap_or_default();
            let has = |w: &str| state.split(',').any(|s| s == w);
            Some(Member {
                place: text(d.join("slot")).and_then(|s| s.parse().ok()),
                good: has("in_sync") && !has("faulty"),
                // Both words together: it found a bad place and has not written it down yet, or it has just failed. A moment later it is known.
                failed: has("faulty") && !has("blocked"),
                away: !d.join("block").exists() || !p.dev.join(&part).exists(),
                // `sector length` in each line.
                lost: std::fs::read_to_string(d.join("bad_blocks")).unwrap_or_default().lines().filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).sum(),
                part,
            })
        }).collect();
        members.sort_by_key(|m| (m.place.unwrap_or(u32::MAX), m.part.clone()));
        Some(Self {
            places: number(md.join("raid_disks")).unwrap_or(0) as u32,
            size: number(p.sys.join("block").join(NAME).join("size")).unwrap_or(0) * 512,
            members,
            action: text(md.join("sync_action")).unwrap_or_else(|| "idle".into()),
            done: text(md.join("sync_completed")).and_then(|t| {
                let (a, b) = t.split_once(" / ")?;
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            }),
            speed: number(md.join("sync_speed")).unwrap_or(0) * 1024,
            differs: number(md.join("mismatch_cnt")).unwrap_or(0),
        })
    }

    pub fn good(&self) -> usize {
        self.members.iter().filter(|m| m.good && !m.failed && !m.away).count()
    }
}

pub fn set(p: &Places, file: &str, value: &str) -> Result<()> {
    std::fs::write(at(p).join(file), value).map_err(|e| format!("the mirror did not take {file} = {value}: {e}"))
}

pub fn mdadm(args: &[&str]) -> Result<String> {
    tool("mdadm", args, "", LIMIT)
}

/// Puts it together with those partitions and no other. Not being whole does not stop it.
pub fn assemble(parts: &[String]) -> Result<()> {
    let devs: Vec<String> = parts.iter().map(|p| format!("/dev/{p}")).collect();
    let mut a = vec!["--assemble", PLAIN, "--run", DEV];
    a.extend(devs.iter().map(String::as_str));
    mdadm(&a).map(drop)
}

/// Those that failed, and those that somebody pulled out.
pub fn forget_gone() -> Result<()> {
    // One that was pulled out without the system asking it anything still counts as good.
    let _ = mdadm(&[DEV, "--fail", "detached"]);
    let a = mdadm(&[DEV, "--remove", "detached"]);
    let b = mdadm(&[DEV, "--remove", "failed"]);
    a.and(b).map(drop)
}

pub fn fail(part: &str) -> Result<()> {
    mdadm(&[DEV, "--fail", &format!("/dev/{part}")]).map(drop)
}

/// It may still be finishing something.
pub fn remove(part: &str) -> Result<()> {
    let dev = format!("/dev/{part}");
    let mut last = Ok(());
    for _ in 0..20 {
        last = mdadm(&[DEV, "--remove", &dev]).map(drop);
        if last.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    last
}

/// Only what changed while it was away is written again: the kernel keeps a map of it.
pub fn again(part: &str) -> Result<()> {
    mdadm(&[DEV, "--re-add", &format!("/dev/{part}")]).map(drop)
}

/// A new one, that has nothing of the mirror.
pub fn add(p: &Places, part: &str, old: Option<&str>) -> Result<()> {
    let now = Array::now(p).ok_or("the mirror is not running")?;
    let dev = format!("/dev/{part}");
    // If the good one has bad places written down, mdadm says in the new one that it has a list of them too, and does not write that list:
    // the kernel reads what there was, and with zeros it does not take the drive. All ones is a list with nothing in it.
    // The list is always before the data, and those of the new one begin where they do in one of the good ones.
    let begins = now.members.iter().filter(|m| m.good).filter_map(|m| p.half(&m.part)).map(|h| h.begins).max().ok_or("there is no good half to copy from")?;
    ones(&p.dev.join(part), crate::half::AT + crate::half::SIZE as u64, begins * 512).map_err(|e| format!("{dev}: {e}"))?;
    if now.places < 2 {
        // With the map from the start, a cut in the middle does not begin again.
        if !has_map(p) {
            mdadm(&["--grow", DEV, "--bitmap=internal"])?;
        }
        mdadm(&[DEV, "--add", &dev])?;
        return mdadm(&["--grow", DEV, "--raid-devices=2"]).map(drop);
    }
    mdadm(&[DEV, "--add", &dev])?;
    if let Some(old) = old {
        mdadm(&[DEV, "--replace", &format!("/dev/{old}"), "--with", &dev])?;
    }
    Ok(())
}

/// From one byte to another, and it is in the drive when it returns. If a mirror, a volume or a file system uses that partition, the
/// kernel does not open it this way, so no half in use is ever written here.
fn ones(path: &std::path::Path, from: u64, to: u64) -> std::io::Result<()> {
    use std::{io::{Seek, SeekFrom, Write}, os::unix::fs::OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new().write(true).custom_flags(rustix::fs::OFlags::EXCL.bits() as i32).open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let (all, mut left) = (vec![0xffu8; 1 << 20], to.saturating_sub(from));
    while left > 0 {
        let n = left.min(all.len() as u64);
        f.write_all(&all[..n as usize])?;
        left -= n;
    }
    f.sync_all()
}

pub fn has_map(p: &Places) -> bool {
    text(at(p).join("bitmap/location")).is_some_and(|t| t != "none")
}

/// How fast it fills or compares, in bytes each second: at least `low` even if the machines ask for the drives, and at most `high`.
pub fn pace(p: &Places, low: u64, high: u64) -> Result<()> {
    let k = |b: u64| (b / 1024).max(1).to_string();
    // The kernel does not take a least that is over the most.
    set(p, "sync_speed_min", "1")?;
    set(p, "sync_speed_max", &k(high))?;
    set(p, "sync_speed_min", &k(low.min(high)))
}

const M: u64 = 1_000_000;

/// For how it is now. Filling ends in a day, or little more with the largest ones, however busy the machines are: until then one more fault loses everything.
/// Comparing is in no hurry. `wanted`: somebody else is using the drives. The kernel looks at that too, but it takes a few small reads for
/// nothing, and those are what a machine waits for: a hard disk would be kept busy with the copy.
pub fn how_fast(filling: bool, fast: bool, wanted: bool, rotates: bool, size: u64) -> (u64, u64) {
    let most = if rotates { 90 * M } else { 400 * M };
    let low = (size / 86_400).clamp(10 * M, most / 3);
    match (filling, fast) {
        (_, true) => (most, 20_000 * M),
        (true, false) => (low, if wanted { low.max(most / 5) } else { most }),
        (false, false) => (M, if wanted { most / 9 } else { most / 3 }),
    }
}

/// How many times something was read from the mirror or written to it. What the mirror itself copies is not in it.
pub fn asked(p: &Places) -> u64 {
    let all: Vec<u64> = text(p.sys.join("block").join(NAME).join("stat")).unwrap_or_default().split_whitespace().map(|n| n.parse().unwrap_or(0)).collect();
    all.first().unwrap_or(&0) + all.get(4).unwrap_or(&0)
}

/// The most that a drive may think about a place that it cannot read, before the system gives it up. A drive for desks tries for
/// minutes, the system believes that it hung, and a drive that only had one bad place is thrown out of the mirror.
pub fn patience(p: &Places, disk: &str) {
    if !disk.starts_with("sd") {
        return;
    }
    let short = tool("smartctl", &["-l", "scterc,70,70", &format!("/dev/{disk}")], "", LIMIT).is_ok_and(|t| t.contains("set to"));
    if !short {
        let _ = std::fs::write(p.sys.join("block").join(disk).join("device/timeout"), "180");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mirror_is_read() {
        let dir = std::env::temp_dir().join(format!("oxhive-array-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = Places { sys: dir.join("sys"), dev: dir.join("dev") };
        assert!(Array::now(&p).is_none());
        let put = |f: &str, t: &str| {
            let f = dir.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        };
        for (f, t) in [("size", "2048"), ("md/array_state", "clean\n"), ("md/raid_disks", "2\n"), ("md/sync_action", "recover\n"), ("md/sync_completed", "512 / 2048\n"), ("md/sync_speed", "1000\n"), ("md/mismatch_cnt", "0\n"),
            ("md/dev-sda3/state", "in_sync\n"), ("md/dev-sda3/slot", "0\n"), ("md/dev-sda3/bad_blocks", ""), ("md/dev-sda3/block/dev", "8:3"),
            ("md/dev-sdb3/state", "spare\n"), ("md/dev-sdb3/slot", "1\n"), ("md/dev-sdb3/bad_blocks", "1024 8\n4096 16\n"), ("md/dev-sdb3/block/dev", "8:19")] {
            put(&format!("sys/block/md0/{f}"), t);
        }
        put("dev/sda3", "");
        let a = Array::now(&p).unwrap();
        assert_eq!((a.places, a.size, a.done, a.speed, a.good()), (2, 1 << 20, Some((512, 2048)), 1_024_000, 1));
        assert_eq!((a.members[1].lost, a.members[1].good, a.members[1].away, a.members[0].away), (24, false, true, false));
        put("sys/block/md0/stat", "     100        0     8000       12       25        0      200        3        0       10       15\n");
        assert_eq!(asked(&p), 125);
        put("sys/block/md0/md/sync_completed", "none\n");
        assert_eq!(Array::now(&p).unwrap().done, None);
        for (state, good, failed) in [("faulty,in_sync,blocked\n", false, false), ("faulty\n", false, true), ("in_sync,write_error\n", true, false)] {
            put("sys/block/md0/md/dev-sda3/state", state);
            let m = &Array::now(&p).unwrap().members[0];
            assert_eq!((m.good, m.failed), (good, failed), "{state}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_what_is_before_the_data_is_filled_with_ones() {
        let at = std::env::temp_dir().join(format!("oxhive-ones-{}", std::process::id()));
        std::fs::write(&at, vec![7u8; 3 << 20]).unwrap();
        ones(&at, 8192, (2 << 20) + 512).unwrap();
        let b = std::fs::read(&at).unwrap();
        std::fs::remove_file(&at).unwrap();
        assert!(b.len() == 3 << 20 && b[..8192].iter().chain(&b[(2 << 20) + 512..]).all(|x| *x == 7) && b[8192..(2 << 20) + 512].iter().all(|x| *x == 0xff));
    }

    #[test]
    fn filling_ends_in_a_day_and_comparing_does_not_hurry() {
        for (size, rotates) in [(500_000 * M, false), (4_000_000 * M, true), (30_000_000 * M, false)] {
            for wanted in [false, true] {
                let (low, high) = how_fast(true, false, wanted, rotates, size);
                assert!(low <= high && (size / low < 90_000 || low >= 30 * M), "{size}");
                let slow = how_fast(false, false, wanted, rotates, size);
                assert!(slow.0 < low && slow.1 < high);
            }
            assert!(how_fast(true, false, true, rotates, size).1 < how_fast(true, false, false, rotates, size).1);
        }
    }
}
