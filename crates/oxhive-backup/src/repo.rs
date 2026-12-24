use crate::guard::{Guard, LONGEST, steady};
use crate::key::{Confirmed, Cost, Header, Keys, Secret, hex, random};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CHUNK: usize = 1 << 20;
const PLAIN: u32 = 1;
const ENCRYPTED: u32 = 2;
const MARK: &str = "format.json";
/// Without the wrapped key not even the passphrase opens anything, so there are two copies.
const SPARE: &str = "format.copy.json";
const DIRS: [&str; 6] = ["chunks", "backups", "verified", "guards", "tmp", "damaged"];
const RAW: u8 = 0;
const LZ4: u8 = 1;

/// BLAKE3 of the plain contents, with a key if the repository is encrypted. All zeros means "a chunk full of zeros", which is not stored.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Id(pub(crate) [u8; 32]);

impl Id {
    pub(crate) const ZERO: Id = Id([0; 32]);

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
    pub(crate) index: Vec<Id>,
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
    pub(crate) format: u32,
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
    /// Only in copies: which backup it was, the same in every repository it reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<String>,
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
    /// The same for a backup and all its copies, whatever repository they are in.
    pub origin: String,
    /// What keeps it from being deleted.
    pub guard: Guard,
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

pub(crate) fn chunks(size: u64) -> impl Iterator<Item = (u64, u64)> {
    (0..size.div_ceil(CHUNK as u64)).map(move |i| (i * CHUNK as u64, ((i + 1) * CHUNK as u64).min(size)))
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(crate) fn safe(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// So that a rename survives a power cut. Windows offers nothing equivalent.
pub(crate) fn sync_dir(dir: &Path) -> Result<()> {
    if cfg!(unix) {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Can be kept open and shared between threads.
pub struct Repo {
    pub(crate) dir: PathBuf,
    pub(crate) keys: Option<Keys>,
}

fn header(path: &Path) -> Result<Header> {
    let h: Header = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(h.format == ENCRYPTED, "unknown format");
    Ok(h)
}

impl Repo {
    /// Opens an unencrypted repository, creating it if the folder is missing or empty.
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        if dir.join(MARK).exists() {
            return Self::open_existing(dir, None);
        }
        ensure!(!dir.join("backups").exists(), "{} has backups but no format.json", dir.display());
        let repo = Self { dir: dir.to_path_buf(), keys: None };
        for d in DIRS {
            fs::create_dir_all(dir.join(d))?;
        }
        repo.write(&dir.join(MARK), &serde_json::to_vec(&serde_json::json!({ "format": PLAIN }))?)?;
        Ok(repo)
    }

    /// Opens a repository that must be there, and never creates anything: an empty folder is
    /// probably a drive that is not mounted. `secret` says whether it has to be encrypted, so
    /// nobody can put an unencrypted one in its place and receive the next backups.
    pub fn open_existing(dir: &Path, secret: Option<&Secret>) -> Result<Self> {
        let (mark, spare) = (dir.join(MARK), dir.join(SPARE));
        let format = match fs::read(&mark) {
            Ok(b) => serde_json::from_slice::<serde_json::Value>(&b).ok().and_then(|v| v["format"].as_u64()),
            Err(e) if e.kind() == ErrorKind::NotFound && !spare.exists() => {
                bail!("{} is not a backup repository: is its drive connected?", dir.display())
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", mark.display())),
        };
        let encrypted = format == Some(ENCRYPTED.into()) || (format.is_none() && spare.exists());
        ensure!(encrypted || format.is_some(), "damaged format.json");
        ensure!(encrypted || format == Some(PLAIN.into()), "this repository uses a format that this version does not know");
        let keys = match (encrypted, secret) {
            (false, None) => None,
            (false, Some(_)) => bail!("{} is not encrypted, but a key was given for it", dir.display()),
            (true, None) => bail!("{} is encrypted: its passphrase or its recovery key is needed", dir.display()),
            (true, Some(secret)) => match header(&mark).context("damaged format.json").and_then(|h| h.unlock(secret)) {
                Ok(keys) => Some(keys),
                Err(_) if header(&spare).and_then(|h| h.unlock(secret)).is_ok() => {
                    bail!("format.json is damaged or out of date, but {SPARE} works: copy it over format.json")
                }
                Err(e) => return Err(e),
            },
        };
        Ok(Self { dir: dir.to_path_buf(), keys })
    }

    /// Creates an encrypted repository, never over another one. Without the passphrase and
    /// without the recovery key nobody can ever read it, hence the proof that it was kept.
    pub fn create_encrypted(dir: &Path, passphrase: &Secret, recovery: &Confirmed, cost: Cost) -> Result<Self> {
        ensure!(![MARK, SPARE].iter().any(|f| dir.join(f).exists()), "there is already a repository in {}", dir.display());
        let keys = Keys::generate()?;
        let header = Header::new(ENCRYPTED, &keys, passphrase, recovery, cost)?;
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        // Fails if it exists, so of two at once only one goes on.
        fs::create_dir(dir.join("backups")).with_context(|| format!("{} is already in use", dir.display()))?;
        for d in DIRS {
            fs::create_dir_all(dir.join(d))?;
        }
        let repo = Self { dir: dir.to_path_buf(), keys: Some(keys) };
        repo.write_header(&header)?;
        Ok(repo)
    }

    pub fn encrypted(&self) -> bool {
        self.keys.is_some()
    }

    /// The copy goes first: at any moment at least one of the two is whole.
    fn write_header(&self, h: &Header) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(h)?;
        self.write(&self.dir.join(SPARE), &bytes)?;
        self.write(&self.dir.join(MARK), &bytes)
    }

    fn change_header(&self, change: impl FnOnce(&mut Header, &Keys) -> Result<()>) -> Result<()> {
        let keys = self.keys.as_ref().context("this repository is not encrypted")?;
        self.present()?;
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("keys.lock"))?;
        lock.lock().context("cannot lock the keys")?;
        let mut h = header(&self.dir.join(MARK)).context("damaged format.json")?;
        change(&mut h, keys)?;
        self.write_header(&h)
    }

    /// Only wraps the key again: the data does not change, and neither does the recovery key.
    pub fn set_passphrase(&self, new: &Secret, cost: Cost) -> Result<()> {
        self.change_header(|h, keys| h.set_passphrase(keys, new, cost))
    }

    /// The previous recovery key stops working.
    pub fn set_recovery(&self, new: &Confirmed) -> Result<()> {
        self.change_header(|h, keys| h.set_recovery(keys, new))
    }

    pub(crate) fn format(&self) -> u32 {
        if self.keys.is_some() { ENCRYPTED } else { PLAIN }
    }

    pub(crate) fn name(&self, data: &[u8]) -> Id {
        self.keys.as_ref().map_or_else(|| Id::of(data), |k| Id(k.name(data)))
    }

    /// The drive may have been unmounted since the repository was opened.
    pub(crate) fn present(&self) -> Result<()> {
        ensure!(self.dir.join(MARK).is_file(), "the repository is no longer in {}: is its drive connected?", self.dir.display());
        Ok(())
    }

    /// Shared by whoever adds or reads; exclusive for whoever deletes chunks.
    fn lock_file(&self) -> Result<File> {
        self.present()?;
        Ok(OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("lock"))?)
    }

    pub(crate) fn shared(&self) -> Result<File> {
        let f = self.lock_file()?;
        f.lock_shared().context("cannot lock the repository")?;
        Ok(f)
    }

    fn tmp(&self) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        // Several machines may share the folder, so the process number is not enough.
        static PROCESS: OnceLock<String> = OnceLock::new();
        let process = PROCESS.get_or_init(|| random::<8>().map_or_else(|_| std::process::id().to_string(), |r| hex(&r)));
        self.dir.join("tmp").join(format!("{process}-{}", N.fetch_add(1, Ordering::Relaxed)))
    }

    /// Durable and atomic: afterwards there is either the old file or the whole new one.
    pub(crate) fn write(&self, path: &Path, data: &[u8]) -> Result<()> {
        let tmp = self.tmp();
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        sync_dir(path.parent().expect("always inside the repository"))
    }

    pub(crate) fn chunk_path(&self, id: &Id) -> PathBuf {
        let hex = id.hex();
        self.dir.join("chunks").join(&hex[..2]).join(hex)
    }

    /// Reads a chunk and checks that it is exactly what was saved.
    pub(crate) fn load(&self, id: &Id) -> Result<Vec<u8>> {
        let mut stored = fs::read(self.chunk_path(id))?;
        if let Some(k) = &self.keys {
            stored = k.open_chunk(&id.0, &stored)?;
        }
        let data = match stored.split_first() {
            Some((&RAW, d)) => d.to_vec(),
            Some((&LZ4, d)) => lz4_flex::block::decompress(d, CHUNK)?,
            _ => bail!("unknown chunk type"),
        };
        ensure!(self.name(&data) == *id, "the contents do not match their checksum");
        Ok(data)
    }

    pub(crate) fn index(&self, disk: &Disk) -> Result<Vec<Id>> {
        let mut ids = Vec::new();
        for id in &disk.index {
            let block = self.load(id).with_context(|| format!("the index of {} is damaged", disk.name))?;
            ids.extend(block.as_chunks::<32>().0.iter().map(|c| Id(*c)));
        }
        ensure!(ids.len() as u64 == disk.size.div_ceil(CHUNK as u64), "the index of {} is incomplete", disk.name);
        Ok(ids)
    }

    pub(crate) fn manifest_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(safe(id), "invalid backup id");
        Ok(self.dir.join("backups").join(format!("{id}.json")))
    }

    pub fn get(&self, id: &str) -> Result<Backup> {
        self.record(id).map(|(b, _)| b)
    }

    /// A backup and its origin, which tells it apart from any other in any repository.
    pub(crate) fn record(&self, id: &str) -> Result<(Backup, String)> {
        let stored = fs::read(self.manifest_path(id)?).with_context(|| format!("backup {id} does not exist"))?;
        let body = match &self.keys {
            Some(k) => k.open_record("backups", id, &stored).with_context(|| format!("the record of backup {id} is damaged"))?,
            None => {
                let at = stored.iter().position(|b| *b == b'\n').context("incomplete backup record")?;
                let body = &stored[at + 1..];
                ensure!(stored[..at] == *Id::of(body).hex().as_bytes(), "the record of backup {id} is damaged");
                body.to_vec()
            }
        };
        let b: Backup = serde_json::from_slice(&body)?;
        ensure!(b.format == self.format() && b.id == id, "the record of backup {id} does not belong to it");
        let origin = b.origin.clone().unwrap_or_else(|| hex(&blake3::derive_key("oxhive-backup origin of a copy", &body)));
        Ok((b, origin))
    }

    /// Everything the backup needs must be safely on disk already.
    pub(crate) fn write_record(&self, b: &Backup) -> Result<()> {
        self.write(&self.manifest_path(&b.id)?, &self.record_bytes(b)?)
    }

    fn record_bytes(&self, b: &Backup) -> Result<Vec<u8>> {
        let body = serde_json::to_string(b)?;
        Ok(match &self.keys {
            Some(k) => k.seal_record("backups", &b.id, body.as_bytes())?,
            None => format!("{}\n{body}", Id::of(body.as_bytes()).hex()).into_bytes(),
        })
    }

    /// The same, but never in the place of another. False if there is one with that name.
    fn write_new_record(&self, b: &Backup) -> Result<bool> {
        let (path, whole) = (self.manifest_path(&b.id)?, self.tmp());
        self.write(&whole, &self.record_bytes(b)?)?;
        let done = match fs::hard_link(&whole, &path) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
            // This file system has no links: the random part of the name is what is left.
            Err(_) if path.exists() => false,
            Err(_) => return fs::rename(&whole, &path).map_err(Into::into).and_then(|()| sync_dir(&self.dir.join("backups"))).map(|()| true),
        };
        fs::remove_file(&whole)?;
        sync_dir(&self.dir.join("backups"))?;
        Ok(done)
    }

    fn verified(&self, id: &str) -> Option<Verified> {
        let mut b = fs::read(self.dir.join("verified").join(format!("{id}.json"))).ok()?;
        if let Some(k) = &self.keys {
            b = k.open_record("verified", id, &b).ok()?;
        }
        serde_json::from_slice(&b).ok()
    }

    pub(crate) fn ids(&self) -> Result<Vec<String>> {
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
            match self.record(&id) {
                Ok((backup, origin)) => {
                    let verified = self.verified(&id);
                    let guard = self.guard(&id).unwrap_or(Guard { unreadable: true, ..Default::default() });
                    good.push(Listed { backup, verified, origin, guard });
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
    pub(crate) fn referenced(&self, strict: bool) -> Result<HashSet<Id>> {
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
        self.create_protected(meta, sources, None, progress)
    }

    /// The same, and nobody can delete it for `protect` seconds.
    pub fn create_protected(&self, meta: Meta, sources: Vec<Source>, protect: Option<u64>, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Backup> {
        ensure!(safe(&meta.owner), "invalid owner");
        ensure!(protect.is_none_or(|p| p <= LONGEST), "a backup can be protected for ten years at most");
        let _lock = self.shared()?;
        let mut w = Writer { repo: self, known: self.referenced(false)?, listed: false, new: vec![], added: 0 };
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
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let created = at.as_secs();
        let mut b = Backup { format: self.format(), id: String::new(), created, meta, disks, read, added: w.added, origin: None };
        for _ in 0..9 {
            // Two servers may each have a machine with this number, and end in the same second.
            // The first digits keep the order of those of one server.
            let tail = format!("{:08x}{}", at.subsec_nanos(), hex(&random::<4>()?));
            // The name of a file cannot be encrypted, so it must not tell whose backup it is.
            b.id = if self.encrypted() { format!("{created}-{tail}") } else { format!("{}-{created}-{tail}", b.meta.owner) };
            if self.manifest_path(&b.id)?.exists() {
                continue;
            }
            // Before the record: there is no moment in which it exists without its protection.
            self.guard_new(&b.id, protect.map(|p| steady() + p))?;
            if self.write_new_record(&b)? {
                return Ok(b);
            }
        }
        bail!("there is no free name for the backup")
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
        let mut bytes = serde_json::to_vec(&v)?;
        if let Some(k) = &self.keys {
            bytes = k.seal_record("verified", id, &bytes)?;
        }
        self.write(&self.dir.join("verified").join(format!("{id}.json")), &bytes)?;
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
        self.clean_guards()?;
        Ok(Some(freed))
    }

    /// Bytes that deleting these backups would free: those of what nothing else uses.
    pub fn would_free(&self, ids: &HashSet<String>) -> Result<u64> {
        let (mut theirs, mut others) = (HashSet::new(), HashSet::new());
        for id in self.ids()? {
            let set = if ids.contains(&id) { &mut theirs } else { &mut others };
            for d in self.get(&id)?.disks {
                set.extend(self.index(&d)?);
                set.extend(d.index);
            }
        }
        // One that is missing takes no space.
        Ok(theirs.difference(&others).filter_map(|id| fs::metadata(self.chunk_path(id)).ok()).map(|m| m.len()).sum())
    }
}

/// Every chunk in `known` is in a finished backup or in `new`, waiting to be fsynced.
pub(crate) struct Writer<'a> {
    pub repo: &'a Repo,
    pub known: HashSet<Id>,
    /// For copies: `known` was compared with the files that exist, and the remains of a previous
    /// attempt are used if they read back well.
    pub listed: bool,
    pub new: Vec<PathBuf>,
    pub added: u64,
}

impl Writer<'_> {
    pub fn put(&mut self, data: &[u8]) -> Result<Id> {
        let id = self.repo.name(data);
        let path = self.repo.chunk_path(&id);
        // It must also be there: verification sets the damaged ones aside.
        if self.known.contains(&id) && (self.listed || path.is_file()) {
            return Ok(id);
        }
        if self.listed && self.repo.load(&id).is_ok() {
            self.new.push(path);
            self.known.insert(id);
            return Ok(id);
        }
        let packed = lz4_flex::block::compress(data);
        let (kind, body) = if packed.len() < data.len() { (LZ4, &packed[..]) } else { (RAW, data) };
        let mut body = [&[kind], body].concat();
        if let Some(k) = &self.repo.keys {
            body = k.seal_chunk(&id.0, &body)?;
        }
        let tmp = self.repo.tmp();
        fs::write(&tmp, &body)?;
        // Not its parents: if the drive is gone, they must not appear where it was mounted.
        match fs::create_dir(path.parent().expect("chunks have a folder")) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        fs::rename(&tmp, &path)?;
        self.added += body.len() as u64;
        self.new.push(path);
        self.known.insert(id);
        Ok(id)
    }

    /// All the new chunks reach the disk together, which is much faster than one by one.
    pub fn sync(&mut self) -> Result<()> {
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
        sync_dir(&self.repo.dir.join("chunks"))?;
        self.new.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_never_replaces_another() {
        let dir = std::env::temp_dir().join(format!("oxhive-names-{}", hex(&random::<6>().unwrap())));
        let r = Repo::open(&dir).unwrap();
        let mut b = r.create(Meta { owner: "100".into(), label: "one".into(), automatic: false, config: Default::default() }, vec![], &mut |_| Ok(())).unwrap();
        b.meta.label = "two".into();
        assert!(!r.write_new_record(&b).unwrap());
        assert_eq!(r.get(&b.id).unwrap().meta.label, "one");
        b.id.push('x');
        assert!(r.write_new_record(&b).unwrap());
        assert_eq!((r.get(&b.id).unwrap().meta.label.as_str(), fs::read_dir(dir.join("tmp")).unwrap().count()), ("two", 0));
        fs::remove_dir_all(&dir).unwrap();
    }
}
