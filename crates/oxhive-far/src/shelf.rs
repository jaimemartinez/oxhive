//! The folder of a bucket. It has the same files as a repository in a folder, so on this side it
//! can be checked, restored and cleaned with `oxhive-backup`, by whoever has its passphrase.

use crate::locks::{Promise, asked};
use oxhive_backup::term::short;
use std::fs::{self, File};
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Always left free: a full drive also stops whoever wants to put that right.
const RESERVE: u64 = 1 << 30;
/// What a key that only adds replaced, in case that was not what its owner wanted.
const KEPT: &str = "kept";
/// Names of what need not be locked.
const LOOSE: &str = "loose";
/// How the one that is in its place is called, among all that a name had.
pub const NOW: &str = "null";

#[derive(Debug)]
pub enum Refusal {
    Missing,
    Exists,
    Denied,
    Name,
    Full,
    Io(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            ErrorKind::NotFound => Self::Missing,
            ErrorKind::AlreadyExists => Self::Exists,
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::Full,
            _ => Self::Io(e),
        }
    }
}

pub struct Found {
    pub name: String,
    pub size: u64,
    pub modified: u64,
    pub loose: bool,
}

pub struct Shelf {
    pub dir: PathBuf,
    pub adds_only: bool,
    pub most: Option<u64>,
    /// For how long nobody can delete what arrives, if that was ever chosen for this bucket.
    pub promise: Option<Promise>,
    /// The time, if it is not that of the system.
    pub now: Option<u64>,
}

/// What a file of a repository is, which decides what can be done with it.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Chunk,
    Record,
    /// Which pieces are still needed, for those that are locked.
    Term,
    /// `format.json`: without it nothing can be read.
    Header,
    Guard,
    /// It is written again as many times as needed.
    Passing,
    /// Of the server that has the folder, for whoever comes to read.
    Ours,
}

/// The kind of a file, and the folder where its repository is.
fn kind(name: &str) -> Option<(Kind, &str)> {
    let parts: Vec<&str> = name.split('/').collect();
    let plain = |p: &&str| (1..=200).contains(&p.len()) && !p.starts_with('.') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if name.len() > 600 || !parts.iter().all(plain) {
        return None;
    }
    let (kind, own) = match parts[..] {
        [.., "chunks", shard, id] if shard.len() == 2 && (id.starts_with(shard) || id.starts_with("try-")) => (Kind::Chunk, 3),
        [.., "backups", id] if id.ends_with(".json") => (Kind::Record, 2),
        // Why a rule was stopped. It is not changed, and a key that only adds does not take it away.
        [.., "holds", id] if id.ends_with(".json") => (Kind::Record, 2),
        [.., "terms", _] => (Kind::Term, 2),
        [.., "guards", id] if id.ends_with(".json") => (Kind::Guard, 2),
        [.., "site", id] if id.starts_with("ours-") => (Kind::Ours, 2),
        [.., "locks" | "site" | "damaged" | "verified", _] => (Kind::Passing, 2),
        // Only whoever deletes writes it.
        [.., "cleaned"] => (Kind::Record, 1),
        [.., "format.json" | "format.copy.json"] => (Kind::Header, 1),
        _ => return None,
    };
    let len: usize = parts[parts.len() - own..].iter().map(|p| p.len() + 1).sum();
    Some((kind, name.get(..name.len() + 1 - len)?))
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn sync(dir: &Path) -> io::Result<()> {
    if cfg!(unix) { File::open(dir)?.sync_all() } else { Ok(()) }
}

/// Replacing and deleting go one at a time, so that nothing is decided on what just changed.
static CHANGE: Mutex<()> = Mutex::new(());

impl Shelf {
    fn tmp(&self) -> io::Result<PathBuf> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = self.dir.join(".tmp");
        match fs::create_dir(&dir) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        Ok(dir.join(format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))))
    }

    /// What says which pieces were needed, when it says nothing any more.
    fn ended(&self) -> io::Result<()> {
        let Some(p) = &self.promise else { return Ok(()) };
        for node in fs::read_dir(&self.dir)? {
            let Ok(all) = fs::read_dir(node?.path().join("terms")) else { continue };
            for f in all {
                let f = f?;
                if p.until(secs(f.metadata()?.modified()?), true) <= self.time() {
                    fs::remove_file(f.path())?;
                }
            }
        }
        Ok(())
    }

    pub fn tidy(&self) -> io::Result<()> {
        self.ended()?;
        let own = format!("{}-", std::process::id());
        let all = match fs::read_dir(self.dir.join(".tmp")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            all => all?,
        };
        for f in all {
            let f = f?;
            if !f.file_name().to_string_lossy().starts_with(&own) {
                fs::remove_file(f.path())?;
            }
        }
        Ok(())
    }

    /// By the clock that counts here.
    fn time(&self) -> u64 {
        self.now.unwrap_or_else(|| secs(SystemTime::now()))
    }

    /// Until when nobody can delete it, if that is not over. Whoever has the folder in their hands can, and this does not hide it.
    pub fn until(&self, name: &str) -> Result<Option<u64>, Refusal> {
        let Some(p) = &self.promise else { return Ok(None) };
        let (kind, root) = kind(name).ok_or(Refusal::Name)?;
        let (root, id) = (self.dir.join(root), name.rsplit('/').next().unwrap_or(""));
        let arrived = match fs::metadata(self.dir.join(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            m => secs(m?.modified()?),
        };
        let loose = || root.join(LOOSE).join(id).is_file();
        let until = match kind {
            // For ever, or almost: without it the rest cannot be opened.
            Kind::Header => self.time() + p.until(0, true),
            Kind::Term => p.until(arrived, true),
            Kind::Record if name.rsplit('/').nth(1) == Some("backups") && !loose() => p.until(arrived, false),
            Kind::Chunk if !id.starts_with("try-") => {
                let own = if loose() { 0 } else { p.until(arrived, true) };
                let needed = match blake3_of(id) {
                    Some(id) => asked(&root, &short(&id))?.map_or(0, |at| p.until(at, true)),
                    None => 0,
                };
                own.max(needed)
            }
            _ => 0,
        };
        Ok(Some(until).filter(|t| *t > self.time()))
    }

    /// The same for a backup, and nothing for the rest: of a piece that is only read nobody wants to know it.
    pub fn date(&self, name: &str) -> Result<Option<u64>, Refusal> {
        if name.rsplit('/').nth(1) == Some("backups") { self.until(name) } else { Ok(None) }
    }

    pub fn has(&self, name: &str) -> Result<(), Refusal> {
        kind(name).ok_or(Refusal::Name)?;
        if self.dir.join(name).is_file() { Ok(()) } else { Err(Refusal::Missing) }
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>, Refusal> {
        let (kind, _) = kind(name).ok_or(Refusal::Name)?;
        let path = self.dir.join(name);
        // Whoever asks for it may be looking for what this drive damaged.
        if kind == Kind::Chunk {
            oxhive_backup::refresh(&path);
        }
        Ok(fs::read(path)?)
    }

    pub fn write(&self, name: &str, data: &[u8], new: bool, loose: bool) -> Result<(), Refusal> {
        let (kind, root) = kind(name).ok_or(Refusal::Name)?;
        if kind == Kind::Ours {
            return Err(Refusal::Denied);
        }
        let path = self.dir.join(name);
        // The small ones pass, or nobody could even say that it is over.
        if data.len() > 4096 {
            self.has_room(data.len() as u64)?;
        }
        let tmp = self.tmp()?;
        let written = (|| {
            let mut f = File::create(&tmp)?;
            f.write_all(data)?;
            if let Some(now) = self.now {
                f.set_modified(UNIX_EPOCH + Duration::from_secs(now))?;
            }
            f.sync_all()
        })();
        let done = written.map_err(Refusal::from).and_then(|()| {
            let one = CHANGE.lock().unwrap();
            let parent = path.parent().expect("inside the bucket");
            if !parent.exists() {
                fs::create_dir_all(parent)?;
                parent.ancestors().take_while(|p| *p != self.dir).try_for_each(|p| p.parent().map_or(Ok(()), sync))?;
            }
            let there = path.exists();
            let mark = self.dir.join(root).join(LOOSE).join(name.rsplit('/').next().unwrap_or(""));
            if there {
                if new {
                    return Err(Refusal::Exists);
                }
                let locked = kind == Kind::Header && self.promise.is_some() || self.until(name)?.is_some();
                if (self.adds_only && kind != Kind::Passing || locked) && fs::read(&path)? != data {
                    self.keep(kind, root, name, &path)?;
                }
            }
            // One that was there without a lock and comes again to be locked has it from now on, and never the other way round.
            if loose && !there && self.promise.is_some() && matches!(kind, Kind::Chunk | Kind::Record) {
                fs::create_dir_all(mark.parent().expect("inside the bucket"))?;
                File::create(&mark)?;
            } else if !loose && self.promise.is_some() && matches!(kind, Kind::Chunk | Kind::Record) {
                let _ = fs::remove_file(&mark);
            }
            fs::rename(&tmp, &path)?;
            // Each one waits for its own, not for those of the others.
            drop(one);
            Ok(sync(parent)?)
        });
        if done.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        done
    }

    /// Before a key that only adds replaces something, if it can: what there was stays apart.
    fn keep(&self, kind: Kind, root: &str, name: &str, path: &Path) -> Result<(), Refusal> {
        let id = name.rsplit('/').next().unwrap_or("");
        // A damaged chunk is written again. Whoever says that it is damaged may be lying.
        let marked = || self.dir.join(root).join("damaged").join(id).is_file();
        if matches!(kind, Kind::Record | Kind::Term) || kind == Kind::Chunk && !marked() {
            return Err(Refusal::Denied);
        }
        let to = self.dir.join(root).join(KEPT);
        fs::create_dir_all(&to)?;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let to = to.join(format!("{id}.{at}"));
        fs::copy(path, &to)?;
        // With its own date, to know what there was at each moment.
        File::options().write(true).open(&to)?.set_modified(fs::metadata(path)?.modified()?)?;
        Ok(())
    }

    pub fn delete(&self, name: &str) -> Result<(), Refusal> {
        if kind(name).ok_or(Refusal::Name)?.0 == Kind::Ours {
            return Err(Refusal::Denied);
        }
        let lock = name.rsplit('/').nth(1) == Some("locks");
        if self.adds_only && !lock {
            return Err(Refusal::Denied);
        }
        let _one = CHANGE.lock().unwrap();
        if self.until(name)?.is_some() {
            return Err(Refusal::Denied);
        }
        let path = self.dir.join(name);
        if self.promise.is_some() && let Some((_, root)) = kind(name) {
            let _ = fs::remove_file(self.dir.join(root).join(LOOSE).join(name.rsplit('/').next().unwrap_or("")));
        }
        match fs::remove_file(&path) {
            // As S3 does: it is no longer there.
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            done => Ok(done.and_then(|()| sync(path.parent().expect("inside the bucket")))?),
        }
    }

    /// Up to `most` in order, after `after`, and whether there are more.
    pub fn list(&self, prefix: &str, after: Option<&str>, most: usize) -> Result<(Vec<Found>, bool), Refusal> {
        let folder = prefix.rsplit_once('/').map_or("", |p| p.0);
        if !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) || folder.split('/').any(|p| p.starts_with('.')) || prefix.starts_with('/') {
            return Err(Refusal::Name);
        }
        let (mut names, mut left) = (vec![], vec![folder.to_string()]);
        while let Some(at) = left.pop() {
            let read = match fs::read_dir(self.dir.join(&at)) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                r => r?,
            };
            for e in read {
                let e = e?;
                let own = e.file_name().to_string_lossy().into_owned();
                let name = if at.is_empty() { own } else { format!("{at}/{own}") };
                if e.file_type()?.is_dir() {
                    if name.starts_with(prefix) || prefix.starts_with(&format!("{name}/")) {
                        left.push(name);
                    }
                } else if name.starts_with(prefix) && kind(&name).is_some() && after.is_none_or(|a| *name > *a) {
                    names.push(name);
                }
            }
        }
        names.sort();
        let more = names.len() > most;
        names.truncate(most);
        let mut loose: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        let mut out = vec![];
        for name in names {
            match fs::metadata(self.dir.join(&name)) {
                Ok(m) => {
                    let root = self.dir.join(kind(&name).map_or("", |k| k.1));
                    let all = |root: &PathBuf| fs::read_dir(root.join(LOOSE)).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
                    let loose = self.promise.is_some() && loose.entry(root).or_insert_with_key(all).contains(name.rsplit('/').next().unwrap_or(""));
                    out.push(Found { size: m.len(), modified: secs(m.modified()?), loose, name });
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok((out, more))
    }

    /// The same with what each name had before, and how each one is called.
    pub fn versions(&self, prefix: &str, after: Option<&str>, most: usize) -> Result<(Vec<(Found, String)>, bool), Refusal> {
        let (now, more) = self.list(prefix, after, most)?;
        let mut kept: HashMap<PathBuf, Vec<(String, String, fs::Metadata)>> = HashMap::new();
        let mut out = vec![];
        for f in now {
            let root = self.dir.join(kind(&f.name).ok_or(Refusal::Name)?.1);
            if !kept.contains_key(&root) {
                let mut all = vec![];
                for e in fs::read_dir(root.join(KEPT)).into_iter().flatten() {
                    let e = e?;
                    if let Some((id, at)) = e.file_name().to_string_lossy().rsplit_once('.') {
                        all.push((id.to_string(), at.to_string(), e.metadata()?));
                    }
                }
                kept.insert(root.clone(), all);
            }
            let id = f.name.rsplit('/').next().unwrap_or("").to_string();
            let name = f.name.clone();
            out.push((f, NOW.into()));
            for (_, at, m) in kept[&root].iter().filter(|k| k.0 == id) {
                out.push((Found { name: name.clone(), size: m.len(), modified: secs(m.modified()?), loose: false }, format!("kept-{at}")));
            }
        }
        Ok((out, more))
    }

    /// One that something else was written over.
    pub fn before(&self, name: &str, id: &str) -> Result<Vec<u8>, Refusal> {
        let (_, root) = kind(name).ok_or(Refusal::Name)?;
        let at = id.strip_prefix("kept-").filter(|at| at.bytes().all(|b| b.is_ascii_digit())).ok_or(Refusal::Missing)?;
        Ok(fs::read(self.dir.join(root).join(KEPT).join(format!("{}.{at}", name.rsplit('/').next().unwrap_or(""))))?)
    }

    /// Bytes that still fit.
    pub fn room(&self) -> Result<u64, Refusal> {
        let free = fs4::available_space(&self.dir)?.saturating_sub(RESERVE);
        Ok(match self.most { Some(m) => free.min(m.saturating_sub(used(&self.dir)?)), None => free })
    }

    /// Measured at most once a minute for each bucket, and counting what arrives meanwhile.
    fn has_room(&self, more: u64) -> Result<(), Refusal> {
        type Seen = std::collections::HashMap<PathBuf, (SystemTime, u64, u64)>;
        static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
        let mut seen = SEEN.lock().unwrap();
        let seen = seen.get_or_insert_default();
        let old = |at: &SystemTime| at.elapsed().map_or(true, |e| e.as_secs() > 60);
        if seen.get(&self.dir).is_none_or(|s| old(&s.0)) {
            let used = if self.most.is_some() { used(&self.dir)? } else { 0 };
            seen.insert(self.dir.clone(), (SystemTime::now(), fs4::available_space(&self.dir)?, used));
        }
        let s = seen.get_mut(&self.dir).expect("just measured");
        if s.1 < RESERVE + more || self.most.is_some_and(|m| s.2 + more > m) {
            return Err(Refusal::Full);
        }
        s.1 -= more;
        s.2 += more;
        Ok(())
    }
}

fn blake3_of(id: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if id.len() != 64 || !id.is_ascii() {
        return None;
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn used(dir: &Path) -> io::Result<u64> {
    let (mut sum, mut left) = (0, vec![dir.to_path_buf()]);
    while let Some(dir) = left.pop() {
        for e in fs::read_dir(dir)? {
            let e = e?;
            if e.file_type()?.is_dir() {
                left.push(e.path());
            } else {
                sum += e.metadata().map_or(0, |m| m.len());
            }
        }
    }
    Ok(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_refused(r: Result<(), Refusal>, like: Refusal) {
        assert_eq!(format!("{:?}", r.unwrap_err()), format!("{like:?}"));
    }

    #[test]
    fn a_key_that_adds_neither_deletes_nor_replaces() {
        let dir = std::env::temp_dir().join(format!("oxhive-shelf-{}", crate::keys::random(6).unwrap()));
        fs::create_dir(&dir).unwrap();
        let adds = Shelf { dir: dir.clone(), adds_only: true, most: None, promise: None, now: None };
        let id = "ab".repeat(32);
        let (chunk, record, hold, lock, header) = (format!("n/chunks/ab/{id}"), "n/backups/100-1.json", "n/holds/m1.json", "n/locks/use-1", "n/format.json");
        for name in [&*chunk, record, hold, lock, header] {
            adds.write(name, b"one", true, false).unwrap();
            is_refused(adds.write(name, b"two", true, false), Refusal::Exists);
        }
        for name in [&*chunk, record, hold] {
            is_refused(adds.write(name, b"two", false, false), Refusal::Denied);
            is_refused(adds.delete(name), Refusal::Denied);
            adds.write(name, b"one", false, false).unwrap();
            assert_eq!(adds.read(name).unwrap(), b"one");
        }
        is_refused(adds.delete(header), Refusal::Denied);
        is_refused(adds.delete("n/guards/100-1.json"), Refusal::Denied);
        // What may be replaced leaves what there was.
        adds.write(header, b"two", false, false).unwrap();
        adds.write(&format!("n/damaged/{id}"), b"", false, false).unwrap();
        adds.write(&chunk, b"two", false, false).unwrap();
        let kept: Vec<_> = fs::read_dir(dir.join("n/kept")).unwrap().map(|f| fs::read(f.unwrap().path()).unwrap()).collect();
        assert_eq!(kept, [b"one", b"one"]);
        adds.write(lock, b"", false, false).unwrap();
        adds.delete(lock).unwrap();
        is_refused(adds.has(lock), Refusal::Missing);
        // The other kind can, and nobody sees more than the files of a repository.
        let all = Shelf { adds_only: false, dir: dir.clone(), most: Some(1), promise: None, now: None };
        all.delete(record).unwrap();
        assert!(all.list("", None, 100).unwrap().0.iter().all(|f| !f.name.contains("kept") && !f.name.contains("tmp")));
        is_refused(all.write(record, &[0; 5000], false, false), Refusal::Full);
        for bad in ["../x", "n/../../keys.json", "keys.json", "n/chunks/ab/cd", ".tmp/x", "n//format.json", "n/kept/x", "", "n/backups/a b.json"] {
            is_refused(all.write(bad, b"", false, false), Refusal::Name);
            is_refused(all.read(bad).map(|_| ()), Refusal::Name);
        }
        assert!(all.list("../", None, 9).is_err() && all.list("/", None, 9).is_err() && all.list(".tmp/", None, 9).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_in_pages() {
        let dir = std::env::temp_dir().join(format!("oxhive-shelf-{}", crate::keys::random(6).unwrap()));
        fs::create_dir(&dir).unwrap();
        let s = Shelf { dir: dir.clone(), adds_only: false, most: None, promise: None, now: None };
        for i in 0..25 {
            s.write(&format!("backups/{i:02}.json"), b"x", false, false).unwrap();
        }
        let (mut all, mut after) = (vec![], None);
        loop {
            let (part, more) = s.list("backups/", after.as_deref(), 10).unwrap();
            after = part.last().map(|f| f.name.clone());
            all.extend(part.into_iter().map(|f| f.name));
            if !more {
                break;
            }
        }
        assert_eq!(all, (0..25).map(|i| format!("backups/{i:02}.json")).collect::<Vec<_>>());
        assert_eq!(s.list("backups/1", None, 100).unwrap().0.len(), 10);
        assert!(s.list("chunks/00/", None, 9).unwrap().0.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
