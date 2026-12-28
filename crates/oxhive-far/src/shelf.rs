//! The folder of a bucket. It has the same files as a repository in a folder, so on this side it
//! can be checked, restored and cleaned with `oxhive-backup`, by whoever has its passphrase.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Always left free: a full drive also stops whoever wants to put that right.
const RESERVE: u64 = 1 << 30;
/// What a key that only adds replaced, in case that was not what its owner wanted.
const KEPT: &str = "kept";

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
}

pub struct Shelf {
    pub dir: PathBuf,
    pub adds_only: bool,
    pub most: Option<u64>,
}

/// What a file of a repository is, which decides what can be done with it.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Chunk,
    Record,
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

    pub fn tidy(&self) -> io::Result<()> {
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

    pub fn write(&self, name: &str, data: &[u8], new: bool) -> Result<(), Refusal> {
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
            f.sync_all()
        })();
        let done = written.map_err(Refusal::from).and_then(|()| {
            let one = CHANGE.lock().unwrap();
            let parent = path.parent().expect("inside the bucket");
            if !parent.exists() {
                fs::create_dir_all(parent)?;
                parent.ancestors().take_while(|p| *p != self.dir).try_for_each(|p| p.parent().map_or(Ok(()), sync))?;
            }
            if path.exists() {
                if new {
                    return Err(Refusal::Exists);
                }
                if self.adds_only && kind != Kind::Passing && fs::read(&path)? != data {
                    self.keep(kind, root, name, &path)?;
                }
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
        if kind == Kind::Record || kind == Kind::Chunk && !marked() {
            return Err(Refusal::Denied);
        }
        let to = self.dir.join(root).join(KEPT);
        fs::create_dir_all(&to)?;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        fs::copy(path, to.join(format!("{id}.{at}")))?;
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
        let path = self.dir.join(name);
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
        let mut out = vec![];
        for name in names {
            match fs::metadata(self.dir.join(&name)) {
                Ok(m) => out.push(Found { name, size: m.len(), modified: secs(m.modified()?) }),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok((out, more))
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

fn used(dir: &Path) -> io::Result<u64> {
    let mut sum = 0;
    for e in fs::read_dir(dir)? {
        let e = e?;
        sum += if e.file_type()?.is_dir() { used(&e.path())? } else { e.metadata().map_or(0, |m| m.len()) };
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
        let adds = Shelf { dir: dir.clone(), adds_only: true, most: None };
        let id = "ab".repeat(32);
        let (chunk, record, hold, lock, header) = (format!("n/chunks/ab/{id}"), "n/backups/100-1.json", "n/holds/m1.json", "n/locks/use-1", "n/format.json");
        for name in [&*chunk, record, hold, lock, header] {
            adds.write(name, b"one", true).unwrap();
            is_refused(adds.write(name, b"two", true), Refusal::Exists);
        }
        for name in [&*chunk, record, hold] {
            is_refused(adds.write(name, b"two", false), Refusal::Denied);
            is_refused(adds.delete(name), Refusal::Denied);
            adds.write(name, b"one", false).unwrap();
            assert_eq!(adds.read(name).unwrap(), b"one");
        }
        is_refused(adds.delete(header), Refusal::Denied);
        is_refused(adds.delete("n/guards/100-1.json"), Refusal::Denied);
        // What may be replaced leaves what there was.
        adds.write(header, b"two", false).unwrap();
        adds.write(&format!("n/damaged/{id}"), b"", false).unwrap();
        adds.write(&chunk, b"two", false).unwrap();
        let kept: Vec<_> = fs::read_dir(dir.join("n/kept")).unwrap().map(|f| fs::read(f.unwrap().path()).unwrap()).collect();
        assert_eq!(kept, [b"one", b"one"]);
        adds.write(lock, b"", false).unwrap();
        adds.delete(lock).unwrap();
        is_refused(adds.has(lock), Refusal::Missing);
        // The other kind can, and nobody sees more than the files of a repository.
        let all = Shelf { adds_only: false, dir: dir.clone(), most: Some(1) };
        all.delete(record).unwrap();
        assert!(all.list("", None, 100).unwrap().0.iter().all(|f| !f.name.contains("kept") && !f.name.contains("tmp")));
        is_refused(all.write(record, &[0; 5000], false), Refusal::Full);
        for bad in ["../x", "n/../../keys.json", "keys.json", "n/chunks/ab/cd", ".tmp/x", "n//format.json", "n/kept/x", "", "n/backups/a b.json"] {
            is_refused(all.write(bad, b"", false), Refusal::Name);
            is_refused(all.read(bad).map(|_| ()), Refusal::Name);
        }
        assert!(all.list("../", None, 9).is_err() && all.list("/", None, 9).is_err() && all.list(".tmp/", None, 9).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_in_pages() {
        let dir = std::env::temp_dir().join(format!("oxhive-shelf-{}", crate::keys::random(6).unwrap()));
        fs::create_dir(&dir).unwrap();
        let s = Shelf { dir: dir.clone(), adds_only: false, most: None };
        for i in 0..25 {
            s.write(&format!("backups/{i:02}.json"), b"x", false).unwrap();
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
