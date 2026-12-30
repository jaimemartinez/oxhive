//! For how long nobody can delete what arrives in each bucket, and the clock that counts it.
//!
//! Each file is locked from the moment it arrives. The days can be made more, and that counts for what is there too. If they are
//! made fewer, or none, that counts only for what arrives later. Whoever sends decides nothing here.

use crate::keys::private;
use anyhow::{Context, Result, ensure};
use oxhive_backup::LONGEST_LOCK;
use oxhive_backup::term::{Short, read_terms, spans};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 86400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Since {
    from: u64,
    days: u32,
}

/// What was chosen for a bucket, from the first time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Promise(Vec<Since>);

impl Promise {
    /// Of what arrives now.
    pub fn days(&self) -> u32 {
        self.0.last().map_or(0, |s| s.days)
    }

    /// Until when nobody can delete what arrived then: the longest of all that was chosen while it was there.
    pub fn until(&self, arrived: u64, piece: bool) -> u64 {
        let ends = self.0.iter().skip(1).map(|s| s.from).chain([u64::MAX]);
        let days = self.0.iter().zip(ends).filter(|(_, end)| *end >= arrived).map(|(s, _)| s.days).max().unwrap_or(0);
        if days == 0 {
            return 0;
        }
        let (backup, longer) = spans(days);
        arrived.saturating_add(if piece { longer } else { backup })
    }

    fn choose(&mut self, now: u64, days: u32) {
        if self.days() != days {
            self.0.push(Since { from: now, days });
        }
    }
}

/// `locked.json`. Apart from `keys.json`, which an earlier version does not open if it has something new.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Locked {
    pub buckets: BTreeMap<String, Promise>,
    /// Keys that may delete what is not locked. In `keys.json` they only add, so an earlier version deletes nothing.
    #[serde(default)]
    pub deletes: BTreeSet<String>,
}

const FILE: &str = "locked.json";

impl Locked {
    /// Not knowing it is an error: nothing may be deleted because of that.
    pub fn read(dir: &Path) -> Result<Self> {
        match std::fs::read(dir.join(FILE)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            b => serde_json::from_slice(&b.context("cannot read locked.json")?).context("locked.json is damaged"),
        }
    }

    pub fn write(&self, dir: &Path) -> Result<()> {
        private(&dir.join(FILE), &serde_json::to_vec_pretty(self)?)
    }

    /// With the clock already going, so that what arrives from now on goes by it.
    pub fn choose(&mut self, dir: &Path, bucket: &str, days: u32) -> Result<()> {
        ensure!(days <= LONGEST_LOCK, "what arrives can be locked for {LONGEST_LOCK} days at most");
        if days == 0 && !self.buckets.contains_key(bucket) {
            return Ok(());
        }
        let clock = Clock::new(dir);
        let now = match clock.now() {
            Some(now) => now,
            None => clock.start(self)?,
        };
        self.buckets.entry(bucket.into()).or_default().choose(now, days);
        Ok(())
    }
}

/// What this system says of the time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Told {
    /// Another one each time that it starts.
    pub boot: String,
    /// Seconds since then. Nobody can change them.
    pub up: u64,
    /// What the clock says, which anybody with the right to can change.
    pub wall: u64,
}

fn wall() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn told() -> Told {
    let read = |f| std::fs::read_to_string(f).ok();
    let real = (|| {
        let up = read("/proc/uptime")?.split('.').next()?.parse().ok()?;
        Some(Told { boot: read("/proc/sys/kernel/random/boot_id")?.trim().into(), up, wall: wall() })
    })();
    // Not Linux, which is only to try it.
    real.unwrap_or_else(|| Told { boot: String::new(), up: wall(), wall: wall() })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Mark {
    boot: String,
    up: u64,
    wall: u64,
    now: u64,
}

/// A clock that nobody puts forward by changing the time of the system. It counts the seconds that the system has been on. Of
/// those that it was off only the clock knows, and it is believed for a day: what is locked can last longer than was said, and
/// never less.
pub(crate) struct Clock {
    file: PathBuf,
}

impl Clock {
    pub fn new(dir: &Path) -> Self {
        Self { file: dir.join("clock.json") }
    }

    fn mark(&self) -> Option<Mark> {
        serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()
    }

    fn at(m: &Mark, t: &Told) -> u64 {
        let gone = if m.boot == t.boot { t.up.saturating_sub(m.up) } else { t.wall.saturating_sub(m.wall).min(DAY + t.up) };
        m.now + gone
    }

    /// None if nothing was ever locked here: then the clock of the system is the one that counts.
    pub fn now(&self) -> Option<u64> {
        self.mark().map(|m| Self::at(&m, &told()))
    }

    /// The first time. If there was one and it was lost, from the last moment that is known: nothing ends before its time.
    fn start(&self, all: &Locked) -> Result<u64> {
        let last = all.buckets.values().filter_map(|p| p.0.last()).map(|s| s.from).max();
        let now = last.map_or_else(wall, |l| l.min(wall()));
        self.write(&told(), now)?;
        Ok(now)
    }

    fn write(&self, t: &Told, now: u64) -> Result<()> {
        private(&self.file, &serde_json::to_vec(&Mark { boot: t.boot.clone(), up: t.up, wall: t.wall, now })?)
    }

    /// From time to time, or what happened since the last one would count as if the system had been off.
    pub fn tick(&self, dir: &Path) -> Result<()> {
        let all = Locked::read(dir)?;
        if all.buckets.is_empty() {
            return Ok(());
        }
        let t = told();
        match self.mark() {
            Some(m) => self.write(&t, Self::at(&m, &t)),
            None => self.start(&all).map(drop),
        }
    }
}

/// When the pieces of a repository were last asked for: the files of `terms/` that were read, and what they say.
#[derive(Default)]
struct Asked {
    files: HashSet<String>,
    of: HashMap<Short, u64>,
}

/// When somebody last said that this piece is needed, by when that arrived.
pub(crate) fn asked(root: &Path, id: &Short) -> io::Result<Option<u64>> {
    static SEEN: Mutex<Option<HashMap<PathBuf, Asked>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap();
    let known = seen.get_or_insert_default().entry(root.into()).or_default();
    let files = match std::fs::read_dir(root.join(oxhive_backup::term::FOLDER)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        f => f?,
    };
    for f in files {
        let f = f?;
        let name = f.file_name().to_string_lossy().into_owned();
        if known.files.contains(&name) {
            continue;
        }
        let (at, bytes) = (f.metadata()?.modified()?, std::fs::read(f.path())?);
        let at = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        for id in read_terms(&bytes).into_iter().flatten().flat_map(|t| t.1) {
            let old = known.of.entry(id).or_insert(at);
            *old = at.max(*old);
        }
        known.files.insert(name);
    }
    Ok(known.of.get(id).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_can_be_made_longer_and_never_shorter_for_what_is_there() {
        let mut p = Promise::default();
        assert_eq!(p.until(5, false), 0);
        p.choose(100 * DAY, 30);
        // What was there before the first time too.
        assert_eq!(p.until(90 * DAY, false), 120 * DAY);
        p.choose(110 * DAY, 60);
        assert_eq!([90, 105, 111].map(|d| p.until(d * DAY, false) / DAY), [150, 165, 171]);
        p.choose(120 * DAY, 7);
        assert_eq!([105, 115, 121].map(|d| p.until(d * DAY, false) / DAY), [165, 175, 128]);
        p.choose(130 * DAY, 0);
        assert_eq!([115, 125, 131].map(|d| p.until(d * DAY, false) / DAY), [175, 132, 0]);
        assert_eq!((p.days(), p.until(125 * DAY, true)), (0, 135 * DAY));
        // In the same second that it was made fewer, nobody knows which one was first.
        assert_eq!(p.until(120 * DAY, false), 180 * DAY);
    }

    #[test]
    fn nobody_ends_it_by_changing_the_clock() {
        let m = Mark { boot: "a".into(), up: 1000, wall: 1_000_000, now: 1_000_000 };
        let t = |boot: &str, up, wall| Told { boot: boot.into(), up, wall };
        // Ten years ahead, and behind.
        assert_eq!(Clock::at(&m, &t("a", 1060, 400_000_000)), 1_000_060);
        assert_eq!(Clock::at(&m, &t("a", 1060, 5)), 1_000_060);
        // It started again five minutes later, and with the clock ten years ahead.
        assert_eq!(Clock::at(&m, &t("b", 100, 1_000_300)), 1_000_300);
        assert_eq!(Clock::at(&m, &t("b", 100, 400_000_000)), 1_000_000 + DAY + 100);
        assert_eq!(Clock::at(&m, &t("b", 100, 5)), 1_000_000);
    }

    #[test]
    fn a_clock_that_was_lost_starts_from_the_last_moment_that_is_known() {
        let dir = std::env::temp_dir().join(format!("oxhive-clock-{}", crate::keys::random(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let c = Clock::new(&dir);
        c.tick(&dir).unwrap();
        assert_eq!(c.now(), None, "without anything locked there is none");
        let mut all = Locked::default();
        all.choose(&dir, "copies", 30).unwrap();
        assert!(c.now().unwrap().abs_diff(wall()) < 3);
        all.buckets.get_mut("copies").unwrap().0[0].from = 1000;
        all.write(&dir).unwrap();
        std::fs::write(dir.join("clock.json"), b"{").unwrap();
        c.tick(&dir).unwrap();
        assert!((1000..1003).contains(&c.now().unwrap()));
        assert!(all.choose(&dir, "copies", 367).is_err());
        std::fs::write(dir.join(FILE), b"{").unwrap();
        assert!(Locked::read(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
