use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CHUNK: usize = 1 << 20;
const FORMAT: u32 = 1;
const RAW: u8 = 0;
const LZ4: u8 = 1;

/// BLAKE3 of the plain contents. All zeros means "a chunk full of zeros", which is not stored.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Id([u8; 32]);

impl Id {
    const ZERO: Id = Id([0; 32]);

    fn of(data: &[u8]) -> Self {
        Self(*blake3::hash(data).as_bytes())
    }

    fn hex(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex().to_string()
    }
}

impl Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        blake3::Hash::from_hex(&text).map(|h| Self(*h.as_bytes())).map_err(serde::de::Error::custom)
    }
}

/// A stream of bytes. `index` lists chunks which hold, in turn, the 32-byte ids of its chunks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub size: u64,
    index: Vec<Id>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    /// Whose backup this is. Letters, digits, dot, hyphen or underscore.
    pub owner: String,
    pub label: String,
    pub automatic: bool,
    /// Opaque configuration of the owner.
    pub config: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    format: u32,
    pub id: String,
    /// Unix seconds.
    pub created: u64,
    #[serde(flatten)]
    pub meta: Meta,
    pub disks: Vec<Disk>,
    /// Bytes read from the disks, not counting empty areas.
    pub read: u64,
    /// Bytes this backup added to the repository.
    pub added: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Verified {
    /// Unix seconds.
    pub at: u64,
    pub damaged: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Listed {
    pub backup: Backup,
    /// `None` until its contents have been read back once.
    pub verified: Option<Verified>,
}

#[derive(Debug)]
pub struct Damage {
    pub disk: String,
    pub offset: u64,
}

#[derive(Debug)]
pub struct Report {
    pub damage: Vec<Damage>,
}

type Read<'a> = Box<dyn FnMut(u64, &mut [u8]) -> Result<()> + Send + 'a>;

/// What is going to be saved.
pub struct Source<'a> {
    pub name: String,
    pub size: u64,
    /// Sorted ranges (start, end) known to be zero, so that they are not even read.
    pub zeros: Vec<(u64, u64)>,
    pub read: Read<'a>,
}

impl Source<'_> {
    fn is_zero(&self, start: u64, end: u64) -> bool {
        let i = self.zeros.partition_point(|r| r.1 < end);
        self.zeros.get(i).is_some_and(|r| r.0 <= start && r.1 >= end)
    }

    /// Bytes that will really be read.
    pub fn data(&self) -> u64 {
        chunks(self.size).filter(|(s, e)| !self.is_zero(*s, *e)).map(|(s, e)| e - s).sum()
    }
}

fn chunks(size: u64) -> impl Iterator<Item = (u64, u64)> {
    (0..size.div_ceil(CHUNK as u64)).map(move |i| (i * CHUNK as u64, ((i + 1) * CHUNK as u64).min(size)))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn safe(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// So that a rename survives a power cut. Windows offers nothing equivalent.
fn sync_dir(dir: &Path) -> Result<()> {
    if cfg!(unix) {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

pub struct Repo {
    dir: PathBuf,
}

impl Repo {
    /// Opens the repository, creating it if the folder is missing or empty.
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let repo = Self { dir: dir.to_path_buf() };
        let mark = dir.join("format.json");
        match fs::read(&mark) {
            Ok(b) => {
                let v: serde_json::Value = serde_json::from_slice(&b).context("damaged format.json")?;
                ensure!(v["format"] == FORMAT, "this repository uses a format that this version does not know");
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                ensure!(!dir.join("backups").exists(), "{} has backups but no format.json", dir.display());
                for d in ["chunks", "backups", "verified", "tmp", "damaged"] {
                    fs::create_dir_all(dir.join(d))?;
                }
                repo.write(&mark, &serde_json::to_vec(&serde_json::json!({ "format": FORMAT }))?)?;
            }
            Err(e) => return Err(e).context("cannot read format.json"),
        }
        Ok(repo)
    }

    /// Shared by whoever adds or reads; exclusive for whoever deletes chunks.
    fn lock_file(&self) -> Result<File> {
        Ok(OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("lock"))?)
    }

    fn shared(&self) -> Result<File> {
        let f = self.lock_file()?;
        f.lock_shared().context("cannot lock the repository")?;
        Ok(f)
    }

    fn tmp(&self) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        self.dir.join("tmp").join(format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
    }

    /// Durable and atomic: afterwards there is either the old file or the whole new one.
    fn write(&self, path: &Path, data: &[u8]) -> Result<()> {
        let tmp = self.tmp();
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        sync_dir(path.parent().expect("always inside the repository"))
    }

    fn chunk_path(&self, id: &Id) -> PathBuf {
        let hex = id.hex();
        self.dir.join("chunks").join(&hex[..2]).join(hex)
    }

    /// Reads a chunk and checks that it is exactly what was saved.
    fn load(&self, id: &Id) -> Result<Vec<u8>> {
        let stored = fs::read(self.chunk_path(id))?;
        let data = match stored.split_first() {
            Some((&RAW, d)) => d.to_vec(),
            Some((&LZ4, d)) => lz4_flex::block::decompress(d, CHUNK)?,
            _ => bail!("unknown chunk type"),
        };
        ensure!(Id::of(&data) == *id, "the contents do not match their checksum");
        Ok(data)
    }

    fn index(&self, disk: &Disk) -> Result<Vec<Id>> {
        let mut ids = Vec::new();
        for id in &disk.index {
            let block = self.load(id).with_context(|| format!("the index of {} is damaged", disk.name))?;
            ids.extend(block.as_chunks::<32>().0.iter().map(|c| Id(*c)));
        }
        ensure!(ids.len() as u64 == disk.size.div_ceil(CHUNK as u64), "the index of {} is incomplete", disk.name);
        Ok(ids)
    }

    fn manifest_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(safe(id), "invalid backup id");
        Ok(self.dir.join("backups").join(format!("{id}.json")))
    }

    pub fn get(&self, id: &str) -> Result<Backup> {
        let text = fs::read_to_string(self.manifest_path(id)?).with_context(|| format!("backup {id} does not exist"))?;
        let (sum, body) = text.split_once('\n').context("incomplete backup record")?;
        ensure!(sum == Id::of(body.as_bytes()).hex(), "the record of backup {id} is damaged");
        let b: Backup = serde_json::from_str(body)?;
        ensure!(b.format == FORMAT && b.id == id, "the record of backup {id} does not belong to it");
        Ok(b)
    }

    fn ids(&self) -> Result<Vec<String>> {
        let mut ids = vec![];
        for e in fs::read_dir(self.dir.join("backups"))? {
            let name = e?.file_name().to_string_lossy().into_owned();
            ids.extend(name.strip_suffix(".json").map(str::to_owned));
        }
        ids.sort();
        Ok(ids)
    }

    /// Newest first, and apart, the ids whose record cannot be read.
    pub fn list(&self) -> Result<(Vec<Listed>, Vec<String>)> {
        let (mut good, mut bad) = (vec![], vec![]);
        for id in self.ids()? {
            match self.get(&id) {
                Ok(backup) => {
                    let verified = fs::read(self.dir.join("verified").join(format!("{id}.json")));
                    let verified = verified.ok().and_then(|b| serde_json::from_slice(&b).ok());
                    good.push(Listed { backup, verified });
                }
                // Deleted while we were listing.
                Err(_) if !self.manifest_path(&id)?.exists() => {}
                Err(_) => bad.push(id),
            }
        }
        good.sort_by(|a, b| (b.backup.created, &b.backup.id).cmp(&(a.backup.created, &a.backup.id)));
        Ok((good, bad))
    }

    /// Chunks that finished backups rely on. Those were on disk before their record was written,
    /// so only they may be reused: any other file could be the remains of a power cut.
    fn referenced(&self, strict: bool) -> Result<HashSet<Id>> {
        let mut set = HashSet::new();
        for id in self.ids()? {
            let found = self.get(&id).and_then(|b| {
                b.disks.iter().map(|d| Ok((d.index.clone(), self.index(d)?))).collect::<Result<Vec<_>>>()
            });
            match found {
                Ok(disks) => disks.into_iter().for_each(|(a, b)| set.extend(a.into_iter().chain(b))),
                Err(e) if strict => return Err(e.context(format!("backup {id} cannot be read, so nothing is cleaned up"))),
                Err(_) => {}
            }
        }
        Ok(set)
    }

    /// Saves the sources. `progress` gets the bytes read so far and can cancel by failing.
    /// The backup exists only once everything it needs is safely on disk.
    pub fn create(&self, meta: Meta, sources: Vec<Source>, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Backup> {
        ensure!(safe(&meta.owner), "invalid owner");
        let _lock = self.shared()?;
        let mut w = Writer { repo: self, known: self.referenced(false)?, new: vec![], added: 0 };
        let (mut read, mut disks) = (0, vec![]);
        let mut buf = vec![0; CHUNK];
        for mut s in sources {
            let mut ids = Vec::with_capacity(s.size.div_ceil(CHUNK as u64) as usize * 32);
            for (start, end) in chunks(s.size) {
                let id = if s.is_zero(start, end) {
                    Id::ZERO
                } else {
                    let buf = &mut buf[..(end - start) as usize];
                    (s.read)(start, buf).with_context(|| format!("cannot read {} at {start}", s.name))?;
                    read += end - start;
                    progress(read)?;
                    if buf.iter().all(|b| *b == 0) { Id::ZERO } else { w.put(buf)? }
                };
                ids.extend_from_slice(&id.0);
            }
            let index = ids.chunks(CHUNK).map(|c| w.put(c)).collect::<Result<_>>()?;
            disks.push(Disk { name: s.name, size: s.size, index });
        }
        w.sync()?;
        let created = now();
        let mut id = format!("{}-{created}", meta.owner);
        for n in 2.. {
            if !self.manifest_path(&id)?.exists() {
                break;
            }
            id = format!("{}-{created}-{n}", meta.owner);
        }
        let b = Backup { format: FORMAT, id, created, meta, disks, read, added: w.added };
        let body = serde_json::to_string(&b)?;
        self.write(&self.manifest_path(&b.id)?, format!("{}\n{body}", Id::of(body.as_bytes()).hex()).as_bytes())?;
        Ok(b)
    }

    /// Reads the whole backup again and records the result. Damaged chunks are set aside, so
    /// the next backup that contains the same data stores them again and repairs this one.
    pub fn verify(&self, id: &str, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Report> {
        let _lock = self.shared()?;
        let b = self.get(id)?;
        let (mut damage, mut done) = (vec![], 0);
        let mut seen: HashSet<Id> = HashSet::new();
        for d in &b.disks {
            let ids = match self.index(d) {
                Ok(ids) => ids,
                Err(_) => {
                    d.index.iter().for_each(|id| self.set_aside(id));
                    damage.push(Damage { disk: d.name.clone(), offset: 0 });
                    continue;
                }
            };
            for ((start, end), id) in chunks(d.size).zip(ids) {
                if id == Id::ZERO || !seen.insert(id) {
                    continue;
                }
                if !self.load(&id).is_ok_and(|data| data.len() as u64 == end - start) {
                    self.set_aside(&id);
                    damage.push(Damage { disk: d.name.clone(), offset: start });
                    seen.remove(&id);
                }
                done += end - start;
                progress(done)?;
            }
        }
        let v = Verified { at: now(), damaged: damage.len() as u64 };
        self.write(&self.dir.join("verified").join(format!("{id}.json")), &serde_json::to_vec(&v)?)?;
        Ok(Report { damage })
    }

    /// Only if it is really damaged: `index` fails as a whole, and most of its chunks may be fine.
    fn set_aside(&self, id: &Id) {
        if self.load(id).is_err() {
            let _ = fs::rename(self.chunk_path(id), self.dir.join("damaged").join(id.hex()));
        }
    }

    /// Hands over every chunk that is not zero, already checked.
    pub fn restore(&self, disk: &Disk, write: &mut dyn FnMut(u64, &[u8]) -> Result<()>) -> Result<()> {
        let _lock = self.shared()?;
        for ((start, end), id) in chunks(disk.size).zip(self.index(disk)?) {
            if id != Id::ZERO {
                let data = self.load(&id).with_context(|| format!("{} is damaged at {start}", disk.name))?;
                ensure!(data.len() as u64 == end - start, "{} is damaged at {start}", disk.name);
                write(start, &data)?;
            }
        }
        Ok(())
    }

    /// A small file kept as a disk.
    pub fn read_all(&self, disk: &Disk) -> Result<Vec<u8>> {
        ensure!(disk.size <= 64 << 20, "{} is too big for this", disk.name);
        let mut out = vec![0; disk.size as usize];
        self.restore(disk, &mut |at, data| {
            out[at as usize..at as usize + data.len()].copy_from_slice(data);
            Ok(())
        })?;
        Ok(out)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let path = self.manifest_path(id)?;
        fs::remove_file(&path).with_context(|| format!("cannot delete backup {id}"))?;
        sync_dir(&self.dir.join("backups"))?;
        let _ = fs::remove_file(self.dir.join("verified").join(format!("{id}.json")));
        Ok(())
    }

    /// Deletes the chunks nobody uses and returns the bytes freed, or `None` if the repository
    /// is in use: then nothing is touched and the next cleanup will do it.
    pub fn clean(&self) -> Result<Option<u64>> {
        let lock = self.lock_file()?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(e)) => return Err(e).context("cannot lock the repository"),
        }
        // Before deleting anything: with a single unreadable backup we cannot know what is unused.
        let used = self.referenced(true)?;
        let mut freed = 0;
        for shard in fs::read_dir(self.dir.join("chunks"))? {
            for f in fs::read_dir(shard?.path())? {
                let f = f?;
                let id = blake3::Hash::from_hex(f.file_name().to_string_lossy().as_bytes()).map(|h| Id(*h.as_bytes()));
                if id.is_ok_and(|id| !used.contains(&id)) {
                    freed += f.metadata()?.len();
                    fs::remove_file(f.path())?;
                }
            }
        }
        for f in fs::read_dir(self.dir.join("tmp"))? {
            fs::remove_file(f?.path())?;
        }
        Ok(Some(freed))
    }
}

struct Writer<'a> {
    repo: &'a Repo,
    known: HashSet<Id>,
    new: Vec<PathBuf>,
    added: u64,
}

impl Writer<'_> {
    fn put(&mut self, data: &[u8]) -> Result<Id> {
        let id = Id::of(data);
        let path = self.repo.chunk_path(&id);
        // It must also be there: verification sets the damaged ones aside.
        if self.known.contains(&id) && path.is_file() {
            return Ok(id);
        }
        let packed = lz4_flex::block::compress(data);
        let (kind, body) = if packed.len() < data.len() { (LZ4, &packed[..]) } else { (RAW, data) };
        fs::create_dir_all(path.parent().expect("chunks have a folder"))?;
        let tmp = self.repo.tmp();
        let mut f = File::create(&tmp)?;
        f.write_all(&[kind])?;
        f.write_all(body)?;
        drop(f);
        fs::rename(&tmp, &path)?;
        self.added += body.len() as u64 + 1;
        self.new.push(path);
        self.known.insert(id);
        Ok(id)
    }

    /// All the new chunks reach the disk together, which is much faster than one by one.
    fn sync(&self) -> Result<()> {
        std::thread::scope(|s| {
            let jobs: Vec<_> = self
                .new
                .chunks(self.new.len().div_ceil(8).max(1))
                .map(|part| {
                    s.spawn(move || part.iter().try_for_each(|p| OpenOptions::new().write(true).open(p)?.sync_all()))
                })
                .collect();
            jobs.into_iter().try_for_each(|j| j.join().expect("only does I/O"))
        })
        .context("cannot save the backup to disk")?;
        let dirs: HashSet<_> = self.new.iter().filter_map(|p| p.parent()).collect();
        dirs.into_iter().try_for_each(sync_dir)?;
        sync_dir(&self.repo.dir.join("chunks"))
    }
}
