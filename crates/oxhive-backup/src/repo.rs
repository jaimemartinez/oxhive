use crate::guard::{Guard, LONGEST, steady};
use crate::key::{Confirmed, Cost, Header, Keys, Secret, hex, random};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use crate::far::{FLYING, HANDS, LANES};
use crate::term::{Cleaned, Terms};
use std::collections::{HashMap, HashSet, VecDeque};
use crate::apart::{Apart, Through, no_answer};
use crate::place::{CHUNKS, Folder, Folders, Held, Lock, Place, place};
#[cfg(test)]
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CHUNK: usize = 1 << 20;
const PLAIN: u32 = 1;
pub(crate) const ENCRYPTED: u32 = 2;
pub(crate) const MARK: &str = "format.json";
/// Without the wrapped key not even the passphrase opens anything, so there are two copies.
pub(crate) const SPARE: &str = "format.copy.json";
/// Of all the damaged pieces of a backup, those that its result names: with a drive that dies they may be a million.
const NAMED: usize = 16;
/// For how long this system can believe that a file of a network drive is still there. Linux does for a second with SMB.
const REMEMBERED: Duration = Duration::from_millis(1500);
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

    pub(crate) fn parse(name: &str) -> Option<Self> {
        blake3::Hash::from_hex(name.as_bytes()).ok().map(|h| Self(*h.as_bytes()))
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
    /// Bytes that the disks have, not counting empty areas.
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
    /// What it shares with the backup before was not read this time but then, or even earlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_at: Option<u64>,
    /// It was not read: somebody read the backup made then, and found damaged something that both have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_with: Option<u64>,
    /// Some of the damaged pieces. When they are there again, this result says nothing any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pieces: Vec<Id>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Listed {
    pub backup: Backup,
    /// `None` until its contents have been read back once, and again when what was damaged was
    /// written again: nobody has read it since.
    pub verified: Option<Verified>,
    /// The same for a backup and all its copies, whatever repository they are in.
    pub origin: String,
    /// What keeps it from being deleted.
    pub guard: Guard,
    /// Until when nobody can delete it, whatever key they have, as whoever keeps it says. `guard` counts it too.
    pub locked: Option<u64>,
}

#[derive(Debug)]
pub struct Damage {
    pub disk: String,
    pub offset: u64,
    /// It is the list of its pieces, so nothing of the disk can be read.
    pub list: bool,
}

#[derive(Debug)]
pub struct Report {
    pub damage: Vec<Damage>,
    /// Those that were read well.
    pub(crate) read: HashSet<Id>,
    pub(crate) rest_at: Option<u64>,
}

type Read<'a> = Box<dyn FnMut(u64, &mut [u8]) -> Result<()> + Send + 'a>;

/// An earlier backup of the same disk, and all that changed since then.
#[derive(Clone, Debug)]
pub struct Base {
    pub disk: Disk,
    /// Sorted ranges (start, end). What is outside is not read again.
    pub changed: Vec<(u64, u64)>,
    /// Read everything all the same, and fail if something changed that is not in `changed`.
    pub check: bool,
}

/// Whether some of the sorted `ranges` touches this one.
fn touches(ranges: &[(u64, u64)], start: u64, end: u64) -> bool {
    ranges.get(ranges.partition_point(|r| r.1 <= start)).is_some_and(|r| r.0 < end)
}

/// `check` found that what was said to have changed is not all that changed.
#[derive(Debug)]
pub struct Untold {
    pub disk: String,
    pub at: u64,
}

impl std::fmt::Display for Untold {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} changed at {} without being noted", self.disk, self.at)
    }
}

impl std::error::Error for Untold {}

/// The backup that does not let anything be cleaned up: nobody knows what it needs.
#[derive(Debug)]
pub struct Unclear(pub String);

impl std::fmt::Display for Unclear {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "backup {} cannot be read, so nothing is cleaned up", self.0)
    }
}

impl std::error::Error for Unclear {}

/// What is going to be saved.
pub struct Source<'a> {
    pub name: String,
    pub size: u64,
    /// Sorted ranges (start, end) known to be zero, so that they are not even read.
    pub zeros: Vec<(u64, u64)>,
    /// With it only what changed is read.
    pub base: Option<Base>,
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

/// Can be kept open and shared between threads.
pub struct Repo {
    pub(crate) dir: PathBuf,
    pub(crate) at: Box<dyn Place>,
    pub(crate) keys: Option<Keys>,
    indexes: Mutex<HashMap<Id, Vec<u8>>>,
    records: Mutex<HashMap<String, Vec<u8>>>,
    pub(crate) terms: Mutex<Terms>,
}

fn header(at: &dyn Place, name: &str) -> Result<Header> {
    Header::read(&at.read(name)?)
}

impl Repo {
    /// Opens an unencrypted repository, creating it if the folder is missing or empty.
    pub fn open(dir: &Path) -> Result<Self> {
        ensure!(!dir.is_file(), "what leaves for another place must be encrypted");
        Self::open_at(dir, Box::new(Folder::new(dir)))
    }

    /// The same, with its folder in the hands of another process.
    pub fn open_through(dir: &Path, at: &Arc<Apart>) -> Result<Self> {
        Self::open_at(dir, Box::new(Through(at.clone())))
    }

    fn of(dir: &Path, at: Box<dyn Place>, keys: Option<Keys>) -> Self {
        Self { dir: dir.to_path_buf(), at, keys, indexes: Default::default(), records: Default::default(), terms: Default::default() }
    }

    fn open_at(dir: &Path, at: Box<dyn Place>) -> Result<Self> {
        at.folders(Folders::Itself)?;
        if at.exists(MARK).map_err(|e| at.refused(MARK, e))? {
            return Self::existing_at(dir, at, None);
        }
        let old = at.list("backups");
        ensure!(old.is_err_and(|e| e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::NotFound)), "{} has backups but no format.json", dir.display());
        let repo = Self::of(dir, at, None);
        repo.at.folders(Folders::All)?;
        repo.at.write(MARK, &serde_json::to_vec(&serde_json::json!({ "format": PLAIN }))?)?;
        Ok(repo)
    }

    /// Opens a repository that must be there, and never creates one: an empty folder is
    /// probably a drive that is not mounted. `secret` says whether it has to be encrypted, so
    /// nobody can put an unencrypted one in its place and receive the next backups.
    pub fn open_existing(dir: &Path, secret: Option<&Secret>) -> Result<Self> {
        Self::existing_at(dir, place(dir)?, secret)
    }

    pub fn open_existing_through(dir: &Path, at: &Arc<Apart>, secret: Option<&Secret>) -> Result<Self> {
        Self::existing_at(dir, Box::new(Through(at.clone())), secret)
    }

    pub(crate) fn existing_at(dir: &Path, at: Box<dyn Place>, secret: Option<&Secret>) -> Result<Self> {
        let spare = || at.exists(SPARE);
        let format = match at.read(MARK) {
            Ok(b) => serde_json::from_slice::<serde_json::Value>(&b).ok().and_then(|v| v["format"].as_u64()),
            Err(e) if e.kind() == ErrorKind::NotFound && !spare()? => {
                bail!("{} is not a backup repository: is its drive connected?", dir.display())
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) if e.kind() == ErrorKind::PermissionDenied && !at.far() => return Err(at.refused(MARK, e)),
            Err(e) => return Err(e).with_context(|| format!("cannot read {MARK} in {}", dir.display())),
        };
        let encrypted = format == Some(ENCRYPTED.into()) || (format.is_none() && spare()?);
        ensure!(encrypted || format.is_some(), "damaged format.json");
        ensure!(encrypted || format == Some(PLAIN.into()), "this repository uses a format that this version does not know");
        ensure!(encrypted || !at.far(), "what is there is not encrypted, so it is not the repository of this server");
        let keys = match (encrypted, secret) {
            (false, None) => None,
            (false, Some(_)) => bail!("{} is not encrypted, but a key was given for it", dir.display()),
            (true, None) => bail!("{} is encrypted: its passphrase or its recovery key is needed", dir.display()),
            (true, Some(secret)) => match header(&*at, MARK).map_err(|e| if no_answer(&e) { e } else { e.context("damaged format.json") }).and_then(|h| h.unlock(secret)) {
                Ok(keys) => Some(keys),
                // Whoever created it ended before the last step. In a folder it is said, below, and a
                // person can look at the files first.
                Err(_) if at.far() && !at.exists(MARK)? => {
                    let (h, bytes) = (header(&*at, SPARE)?, at.read(SPARE)?);
                    let keys = h.unlock(secret)?;
                    // Whoever creates it may be doing it now. Twice, it would look like something written over.
                    ensure!(at.write_new(MARK, &bytes)?, "somebody else has just changed what is there: try again");
                    Some(keys)
                }
                Err(_) if header(&*at, SPARE).and_then(|h| h.unlock(secret)).is_ok() => {
                    bail!("format.json is damaged or out of date, but {SPARE} works: copy it over format.json")
                }
                Err(e) => return Err(e),
            },
        };
        // One that came through the network only has the folders of what was sent. If this is not
        // allowed to write here, whoever tries later is told.
        at.folders(Folders::Missing)?;
        Ok(Self::of(dir, at, keys))
    }

    /// Creates an encrypted repository, never over another one. Without the passphrase and
    /// without the recovery key nobody can ever read it, hence the proof that it was kept.
    pub fn create_encrypted(dir: &Path, passphrase: &Secret, recovery: &Confirmed, cost: Cost) -> Result<Self> {
        Self::create_at(dir, place(dir)?, passphrase, recovery, cost)
    }

    pub fn create_encrypted_through(dir: &Path, at: &Arc<Apart>, passphrase: &Secret, recovery: &Confirmed, cost: Cost) -> Result<Self> {
        Self::create_at(dir, Box::new(Through(at.clone())), passphrase, recovery, cost)
    }

    fn create_at(dir: &Path, at: Box<dyn Place>, passphrase: &Secret, recovery: &Confirmed, cost: Cost) -> Result<Self> {
        for f in [MARK, SPARE] {
            ensure!(!at.exists(f)?, "there is already a repository in {}", dir.display());
        }
        let keys = Keys::generate()?;
        let header = Header::new(ENCRYPTED, &keys, passphrase, recovery, cost)?;
        if at.far() {
            // Of two at once only one goes on.
            let other = "somebody else has just created a repository there";
            let bytes = serde_json::to_vec_pretty(&header)?;
            ensure!(at.write_new(SPARE, &bytes)?, other);
            // Where the storage does not decide which one was first, the last one is.
            std::thread::sleep(if cfg!(debug_assertions) { Duration::from_millis(300) } else { Duration::from_secs(3) });
            ensure!(at.read(SPARE)? == bytes, other);
            // The other one is written already: again, it would look like a change where nothing is forgotten.
            let repo = Self::of(dir, at, Some(keys));
            // Whoever looked at it meanwhile has finished it already.
            ensure!(repo.at.write_new(MARK, &bytes)?, other);
            return Ok(repo);
        }
        at.folders(Folders::New)?;
        let repo = Self::of(dir, at, Some(keys));
        repo.write_header(&header)?;
        Ok(repo)
    }

    /// The header of what there is in a folder, or in the place that a file says. It changes with
    /// the keys. An error of kind `NotFound` means that there is no repository.
    pub fn header(at: &Path) -> std::io::Result<Vec<u8>> {
        let at = place(at).map_err(std::io::Error::other)?;
        match at.read(MARK) {
            Err(e) if e.kind() == ErrorKind::NotFound => at.read(SPARE),
            done => done,
        }
    }

    /// Not in a folder of this system.
    pub fn far(&self) -> bool {
        self.at.far()
    }

    pub fn encrypted(&self) -> bool {
        self.keys.is_some()
    }

    /// Bytes that are free where it is, if it is in the hands of another process.
    pub fn free(&self) -> Result<Option<u64>> {
        Ok(self.at.free()?)
    }

    /// Whether the two are the same one.
    pub(crate) fn is(&self, other: &Repo) -> Result<bool> {
        Ok(self.at.real()? == other.at.real()?)
    }

    /// The copy goes first: at any moment at least one of the two is whole.
    fn write_header(&self, h: &Header) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(h)?;
        self.at.write(SPARE, &bytes)?;
        self.at.write(MARK, &bytes)
    }

    fn change_header(&self, change: impl FnOnce(&mut Header, &Keys) -> Result<()>) -> Result<()> {
        let keys = self.keys.as_ref().context("this repository is not encrypted")?;
        self.present()?;
        let lock = self.held(Lock::Keys)?;
        let mut h = header(&*self.at, MARK).context("damaged format.json")?;
        change(&mut h, keys)?;
        lock.check()?;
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
        ensure!(self.at.exists(MARK)?, "the repository is no longer in {}: is its drive connected?", self.dir.display());
        Ok(())
    }

    /// Of a folder that is only made when there is something to put in it.
    pub(crate) fn list_if_any(&self, folder: &str) -> Result<Vec<(String, u64)>> {
        self.present()?;
        match self.at.list(folder) {
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => Ok(vec![]),
            all => all,
        }
    }

    /// Waits for it.
    pub(crate) fn held(&self, what: Lock) -> Result<Box<dyn Held>> {
        self.at.lock(what)?.context("the repository is in use")
    }

    /// For whoever adds or reads: nobody deletes chunks meanwhile.
    pub(crate) fn shared(&self) -> Result<Box<dyn Held>> {
        self.present()?;
        self.held(Lock::Use)
    }

    pub(crate) fn chunk_name(id: &Id) -> String {
        let hex = id.hex();
        format!("{CHUNKS}/{}/{hex}", &hex[..2])
    }

    /// Reads a chunk and checks that it is exactly what was saved.
    pub(crate) fn load(&self, id: &Id) -> Result<Vec<u8>> {
        self.fetch(id)?.1
    }

    /// With what it takes where it is stored.
    fn fetch(&self, id: &Id) -> Result<(usize, Result<Vec<u8>>)> {
        let read = || self.at.read(&Self::chunk_name(id)).map(|b| (b.len(), self.unpack(id, b)));
        let first = read()?;
        // The network can change something too, and that is not damage of what is there.
        if first.1.is_err() && self.far() { Ok(read()?) } else { Ok(first) }
    }

    pub(crate) fn has_keys(&self, k: &Keys) -> bool {
        self.keys.as_ref().is_some_and(|o| o.same(k))
    }

    pub(crate) fn unpack(&self, id: &Id, mut stored: Vec<u8>) -> Result<Vec<u8>> {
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

    /// In order, and many at once if they are far. `each` can stop it. With `drive`, not from what this system remembers.
    pub(crate) fn load_all<T: Copy + Sync>(&self, all: &[(T, Id)], drive: bool, each: &mut dyn FnMut(T, Id, Result<Vec<u8>>) -> Result<()>) -> Result<()> {
        if !self.far() {
            return all.iter().try_for_each(|(t, id)| {
                if drive {
                    self.at.refresh(&Self::chunk_name(id));
                }
                each(*t, *id, self.load(id))
            });
        }
        // What the last ones took says how many fit at once.
        let mut size = CHUNK;
        std::thread::scope(|s| {
            let mut coming = VecDeque::new();
            let mut left = all.iter();
            loop {
                while coming.len() < (FLYING / size).clamp(HANDS, LANES) && let Some((t, id)) = left.next() {
                    coming.push_back((*t, *id, s.spawn(move || self.fetch(id))));
                }
                let Some((t, id, got)) = coming.pop_front() else { return Ok(()) };
                let got = got.join().expect("only reads").and_then(|(n, data)| {
                    size = (size * 3 + n).div_ceil(4).max(1);
                    data
                });
                each(t, id, got)?;
            }
        })
    }

    /// Far away, not being able to read is not being damaged. Nor is a drive that does not answer.
    pub(crate) fn is_away(&self, e: &anyhow::Error) -> bool {
        no_answer(e) || self.far() && e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() != ErrorKind::NotFound)
    }

    /// What is wrong, unless it is only that the place does not answer.
    pub(crate) fn wrong(&self, e: impl Into<anyhow::Error>, what: String) -> anyhow::Error {
        let e = e.into();
        if self.is_away(&e) { e } else { e.context(what) }
    }

    /// It could not be read, which is not that it is damaged: another computer may have just deleted it, and a network drive go on
    /// saying for `REMEMBERED` that it is there.
    fn may_be_gone(&self, e: &anyhow::Error) -> bool {
        !self.is_away(e) && !self.far() && e.downcast_ref::<std::io::Error>().is_some()
    }

    /// The lists of chunks of far away are remembered: each copy needs those of all the backups.
    pub(crate) fn load_index(&self, id: &Id) -> Result<Vec<u8>> {
        if !self.far() {
            return self.load(id);
        }
        if let Some(b) = self.indexes.lock().unwrap().get(id) {
            return Ok(b.clone());
        }
        let b = self.load(id)?;
        let mut all = self.indexes.lock().unwrap();
        if all.len() >= 256 {
            all.clear();
        }
        all.insert(*id, b.clone());
        Ok(b)
    }

    pub(crate) fn index(&self, disk: &Disk) -> Result<Vec<Id>> {
        let mut ids = Vec::new();
        for id in &disk.index {
            let block = self.load_index(id).map_err(|e| self.wrong(e, format!("the index of {} is damaged", disk.name)))?;
            ids.extend(block.as_chunks::<32>().0.iter().map(|c| Id(*c)));
        }
        ensure!(ids.len() as u64 == disk.size.div_ceil(CHUNK as u64), "the index of {} is incomplete", disk.name);
        Ok(ids)
    }

    pub(crate) fn record_name(id: &str) -> Result<String> {
        ensure!(safe(id), "invalid backup id");
        Ok(format!("backups/{id}.json"))
    }

    fn forget(&self) {
        self.indexes.lock().unwrap().clear();
        self.records.lock().unwrap().clear();
    }

    /// A record never changes, so one of far away is only read once.
    fn read_record(&self, id: &str) -> Result<Vec<u8>> {
        let read = || self.at.read(&Self::record_name(id)?).map_err(|e| self.wrong(e, format!("backup {id} does not exist")));
        if !self.far() {
            return read();
        }
        if let Some(b) = self.records.lock().unwrap().get(id) {
            return Ok(b.clone());
        }
        let b = read()?;
        self.records.lock().unwrap().insert(id.into(), b.clone());
        Ok(b)
    }

    pub fn get(&self, id: &str) -> Result<Backup> {
        self.record(id).map(|(b, _)| b)
    }

    /// A backup and its origin, which tells it apart from any other in any repository.
    pub fn record(&self, id: &str) -> Result<(Backup, String)> {
        let stored = self.read_record(id)?;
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
    pub(crate) fn write_record(&self, b: &Backup, loose: bool) -> Result<()> {
        self.records.lock().unwrap().remove(&b.id);
        let (name, bytes) = (Self::record_name(&b.id)?, self.record_bytes(b)?);
        if loose { self.at.write_loose(&name, &bytes) } else { self.at.write(&name, &bytes) }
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
        self.at.write_new(&Self::record_name(&b.id)?, &self.record_bytes(b)?)
    }

    /// As it was written. One that cannot be understood says nothing.
    fn verified(&self, id: &str) -> Result<Option<Verified>> {
        let mut b = match self.at.read(&format!("verified/{id}.json")) {
            // Not knowing it is not that nobody read it.
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                let e = anyhow::Error::new(e);
                return if self.far() || self.is_away(&e) { Err(e) } else { Ok(None) };
            }
            Ok(b) => b,
        };
        if let Some(k) = &self.keys {
            let Ok(open) = k.open_record("verified", id, &b) else { return Ok(None) };
            b = open;
        }
        Ok(serde_json::from_slice(&b).ok())
    }

    /// Whether all of these are still there and what was said of each one, as `list` would say it now, is `good`.
    pub fn are_all(&self, ids: &[String], good: impl Fn(&Option<Verified>) -> bool) -> Result<bool> {
        for id in ids {
            if !self.has(id)? {
                return Ok(false);
            }
            let mut v = self.verified(id)?;
            if let Some(pieces) = v.as_ref().map(|v| v.pieces.iter().copied().collect::<HashSet<_>>()).filter(|p| !p.is_empty())
                && self.gone(&pieces)?.is_empty()
            {
                v = None;
            }
            if !good(&v) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn ids(&self) -> Result<Vec<String>> {
        let mut ids: Vec<String> = self.at.list("backups")?.iter().filter_map(|(n, _)| n.strip_suffix(".json").map(str::to_owned)).collect();
        ids.sort();
        Ok(ids)
    }

    /// Until when nobody can delete that backup, as whoever keeps it says.
    pub(crate) fn locked_until(&self, id: &str) -> Result<Option<u64>> {
        Ok(self.at.locked_until(&Self::record_name(id)?)?.filter(|t| *t > self.at.now()))
    }

    pub(crate) fn has(&self, id: &str) -> Result<bool> {
        Ok(self.at.exists(&Self::record_name(id)?)?)
    }

    /// Newest first, and apart, the ids whose record cannot be read.
    pub fn list(&self) -> Result<(Vec<Listed>, Vec<String>)> {
        let (mut good, mut bad): (Vec<Listed>, _) = (vec![], vec![]);
        let mut ids = self.ids()?;
        for last in [false, true] {
            let mut again = vec![];
            for id in ids {
                match self.record(&id) {
                    Ok((backup, origin)) => {
                        let verified = self.verified(&id)?;
                        let mut guard = self.guard(&id).unwrap_or(Guard { unreadable: true, ..Default::default() });
                        let locked = self.locked_until(&id)?;
                        guard.until = guard.until.max(locked);
                        good.push(Listed { backup, verified, origin, guard, locked });
                    }
                    // Deleted while we were listing.
                    Err(_) if !self.has(&id)? => {}
                    Err(e) if !last && self.may_be_gone(&e) => again.push(id),
                    Err(_) => bad.push(id),
                }
            }
            if again.is_empty() {
                break;
            }
            std::thread::sleep(REMEMBERED);
            ids = again;
        }
        let named: HashSet<Id> = good.iter().filter_map(|l| l.verified.as_ref()).flat_map(|v| &v.pieces).copied().collect();
        let gone = self.gone(&named)?;
        for l in &mut good {
            // Taken away: whoever looks at the list has nothing to do with them.
            let pieces = l.verified.as_mut().map(|v| std::mem::take(&mut v.pieces)).unwrap_or_default();
            if !pieces.is_empty() && !pieces.iter().any(|p| gone.contains(p)) {
                l.verified = None;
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
                // Deleted since they were listed: it needs nothing any more.
                Err(_) if !self.has(&id)? => {}
                Err(e) if strict => {
                    if self.may_be_gone(&e) {
                        std::thread::sleep(REMEMBERED);
                        if !self.has(&id)? {
                            continue;
                        }
                    }
                    return Err(e.context(Unclear(id)));
                }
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
        let lock = self.shared()?;
        // Asking one by one would take too long if it is far.
        let known = if self.far() { self.usable()? } else { self.referenced(false)? };
        let mut w = Writer { repo: self, known, listed: self.far(), new: vec![], batch: batch()?, added: 0, again: 0, loose: false };
        let (mut read, mut disks) = (0, vec![]);
        let mut buf = vec![0; CHUNK];
        for mut s in sources {
            // One that is damaged or of another size does not serve: then everything is read.
            let base = s.base.take().filter(|b| b.disk.size == s.size).and_then(|b| Some((self.index(&b.disk).ok()?, b.changed, b.check)));
            let mut ids = Vec::with_capacity(s.size.div_ceil(CHUNK as u64) as usize * 32);
            for (n, (start, end)) in chunks(s.size).enumerate() {
                let same = base.as_ref().filter(|b| !touches(&b.1, start, end)).map(|b| (b.0[n], b.2));
                let id = if let Some((id, false)) = same
                    && (id == Id::ZERO || w.has(&id)?)
                {
                    if id != Id::ZERO {
                        read += end - start;
                        progress(read)?;
                    }
                    id
                } else if s.is_zero(start, end) {
                    Id::ZERO
                } else {
                    let buf = &mut buf[..(end - start) as usize];
                    (s.read)(start, buf).with_context(|| format!("cannot read {} at {start}", s.name))?;
                    read += end - start;
                    progress(read)?;
                    if buf.iter().all(|b| *b == 0) { Id::ZERO } else { w.put(buf)? }
                };
                if let Some((before, true)) = same
                    && before != id
                {
                    return Err(Untold { disk: s.name.clone(), at: start }.into());
                }
                ids.extend_from_slice(&id.0);
            }
            let index = ids.chunks(CHUNK).map(|c| w.put(c)).collect::<Result<_>>()?;
            disks.push(Disk { name: s.name, size: s.size, index });
        }
        w.sync()?;
        let locked = self.keep(&disks)?;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let created = at.as_secs();
        let mut b = Backup { format: self.format(), id: String::new(), created, meta, disks, read, added: w.added, origin: None };
        for _ in 0..9 {
            // Two servers may each have a machine with this number, and end in the same second.
            // The first digits keep the order of those of one server.
            let tail = format!("{:08x}{}", at.subsec_nanos(), hex(&random::<4>()?));
            // The name of a file cannot be encrypted, so it must not tell whose backup it is.
            b.id = if self.encrypted() { format!("{created}-{tail}") } else { format!("{}-{created}-{tail}", b.meta.owner) };
            if self.has(&b.id)? {
                continue;
            }
            lock.check()?;
            // Before the record: there is no moment in which it exists without its protection.
            self.guard_new(&b.id, protect.map(|p| steady() + p).max(locked))?;
            if self.write_new_record(&b)? {
                return Ok(b);
            }
        }
        bail!("there is no free name for the backup")
    }

    /// Reads the whole backup again and records the result. Damaged chunks are set aside, so
    /// the next backup that contains the same data stores them again and repairs this one.
    /// All the backups that have one of them say it from that moment.
    pub fn verify(&self, id: &str, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Report> {
        self.verify_after(id, None, progress)
    }

    /// Reads back only what the backup `before` does not have, if that one was good. The result
    /// says since when the rest was not read.
    pub fn verify_new(&self, id: &str, before: &str, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Report> {
        let good = self.verified(before)?.filter(|v| v.damaged == 0);
        let read = good.and_then(|v| {
            let ids = self.get(before).and_then(|b| b.disks.iter().map(|d| self.index(d)).collect::<Result<Vec<_>>>()).ok()?;
            Some((ids.into_iter().flatten().collect(), Some(v.rest_at.unwrap_or(v.at))))
        });
        self.verify_after(id, read, progress)
    }

    /// `before` are pieces that need not be read, and since when.
    pub(crate) fn verify_after(&self, id: &str, before: Option<(HashSet<Id>, Option<u64>)>, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Report> {
        let _lock = self.shared()?;
        // From there, and not from what is remembered.
        self.forget();
        let b = self.get(id)?;
        let aside = self.aside()?;
        let (mut damage, mut done) = (vec![], 0);
        // Damaged ones that nobody has been told about, and those that were.
        let (mut found, mut pieces) = (HashSet::new(), vec![]);
        let mut told: Option<(Instant, Duration)> = None;
        let mut again = HashSet::new();
        let (mut seen, rest_at) = before.unwrap_or_default();
        // That result may be from before one of them was found damaged.
        seen.retain(|id| !aside.contains(id));
        for d in &b.disks {
            d.index.iter().for_each(|id| self.at.refresh(&Self::chunk_name(id)));
            let ids = match self.index(d) {
                Ok(ids) => ids,
                Err(e) if self.is_away(&e) => return Err(e.context("the repository cannot be read now, so nothing is said of this backup")),
                Err(_) => {
                    damage.push(Damage { disk: d.name.clone(), offset: 0, list: true });
                    found.extend(&d.index);
                    pieces.extend(self.condemn(&b, &mut found)?);
                    continue;
                }
            };
            let wanted: Vec<((u64, u64), Id)> = chunks(d.size).zip(ids).filter(|(_, id)| *id != Id::ZERO && seen.insert(*id)).collect();
            self.load_all(&wanted, true, &mut |(start, end), id, data| {
                match data {
                    Err(e) if self.is_away(&e) => return Err(e.context("the repository cannot be read now, so nothing is said of this backup")),
                    Ok(data) if data.len() as u64 == end - start => {}
                    _ => {
                        damage.push(Damage { disk: d.name.clone(), offset: start, list: false });
                        again.insert(id);
                        found.insert(id);
                        // The first one at once. Telling goes over the lists of all the backups, so if there
                        // are many it takes a tenth of the time at most.
                        if told.is_none_or(|(at, took)| at.elapsed() >= took * 10) {
                            let start = Instant::now();
                            pieces.extend(self.condemn(&b, &mut found)?);
                            told = Some((Instant::now(), start.elapsed()));
                        }
                    }
                }
                done += end - start;
                progress(done)
            })?;
            // Those are counted in each disk that has them.
            seen.retain(|id| !again.contains(id));
        }
        pieces.extend(self.condemn(&b, &mut found)?);
        pieces.truncate(NAMED);
        let there = self.write_verified(id, &Verified { at: now(), damaged: damage.len() as u64, rest_at, shared_with: None, pieces })?;
        ensure!(there, "backup {id} was deleted while it was read");
        if damage.is_empty() {
            // Another check may have found something after it was read here, and told this backup
            // before that result was written over it.
            let mut mine: HashSet<Id> = b.disks.iter().flat_map(|d| d.index.iter().copied()).collect();
            mine.extend(&seen);
            let mut lost = HashSet::new();
            for id in self.gone(&mine)? {
                if !aside.contains(&id) || !self.at.exists(&Self::chunk_name(&id))? {
                    lost.insert(id);
                }
            }
            ensure!(!self.tell(&b, &lost, None)?, "another check found it damaged while it was read");
        }
        Ok(Report { damage, read: seen, rest_at })
    }

    /// False if the backup was deleted meanwhile: then nobody would take this away.
    fn write_verified(&self, id: &str, v: &Verified) -> Result<bool> {
        let mut bytes = serde_json::to_vec(v)?;
        if let Some(k) = &self.keys {
            bytes = k.seal_record("verified", id, &bytes)?;
        }
        let name = format!("verified/{id}.json");
        self.at.write(&name, &bytes)?;
        let there = self.has(id)?;
        if !there {
            let _ = self.at.remove(&name);
        }
        Ok(there)
    }

    /// Sets aside those of `found` that are really damaged, and tells all the backups that have them.
    fn condemn(&self, by: &Backup, found: &mut HashSet<Id>) -> Result<Vec<Id>> {
        let bad: HashSet<Id> = found.drain().filter(|id| self.set_aside(id)).collect();
        if !bad.is_empty() {
            for id in self.ids()? {
                match self.get(&id) {
                    Ok(b) => _ = self.tell(&b, &bad, Some(by))?,
                    Err(e) if self.is_away(&e) => return Err(e),
                    // Nobody counts one without a record for good.
                    Err(_) => {}
                }
            }
        }
        Ok(bad.into_iter().collect())
    }

    /// Whether the backup has any of these pieces: then its result says from now on that it is damaged.
    fn tell(&self, b: &Backup, bad: &HashSet<Id>, by: Option<&Backup>) -> Result<bool> {
        if bad.is_empty() {
            return Ok(false);
        }
        let mut has: HashSet<Id> = b.disks.iter().flat_map(|d| &d.index).copied().filter(|id| bad.contains(id)).collect();
        let mut own = HashSet::new();
        for d in &b.disks {
            match self.index(d) {
                Ok(ids) => has.extend(ids.into_iter().filter(|id| bad.contains(id))),
                Err(e) if self.is_away(&e) => return Err(e),
                // It is not known what it shares, but without its list it cannot be restored.
                Err(_) => own.extend(d.index.iter().copied().filter(|id| !bad.contains(id) && self.set_aside(id))),
            }
        }
        let shared_with = by.filter(|by| by.id != b.id && !has.is_empty()).map(|by| by.created);
        has.extend(own);
        if has.is_empty() {
            return Ok(false);
        }
        let mut v = self.verified(&b.id)?.filter(|v| v.damaged > 0).unwrap_or(Verified { at: now(), damaged: 0, rest_at: None, shared_with, pieces: vec![] });
        has.retain(|id| !v.pieces.contains(id));
        if !has.is_empty() && v.pieces.len() < NAMED {
            v.damaged += has.len() as u64;
            v.pieces.extend(has);
            v.pieces.truncate(NAMED);
            // It could have been deleted meanwhile.
            if self.has(&b.id)? {
                self.write_verified(&b.id, &v)?;
            }
        }
        Ok(true)
    }

    /// Those that were ever set aside, also if they were written again.
    fn aside(&self) -> Result<HashSet<Id>> {
        Ok(self.list_if_any("damaged")?.iter().filter_map(|(n, _)| Id::parse(n)).collect())
    }

    /// Of these pieces that were put back, how many were found damaged again.
    pub fn lost_again(&self, back: &HashSet<Id>) -> Result<usize> {
        Ok(self.gone(back)?.len())
    }

    /// Of these, the ones that were set aside and nobody has written again.
    fn gone(&self, of: &HashSet<Id>) -> Result<HashSet<Id>> {
        let mut out = HashSet::new();
        if !of.is_empty() {
            for id in self.aside()?.into_iter().filter(|id| of.contains(id)) {
                if !self.at.is_back(&Self::chunk_name(&id), &id.hex())? {
                    out.insert(id);
                }
            }
        }
        Ok(out)
    }

    /// Only if it is really damaged: `index` fails as a whole, and most of its chunks may be fine.
    fn set_aside(&self, id: &Id) -> bool {
        let bad = self.load(id).is_err_and(|e| !self.is_away(&e));
        if bad {
            let name = Self::chunk_name(id);
            self.at.set_aside(&name, &id.hex());
            // Somebody may have put it back in between, and then it is the good one that was moved.
            if !self.far()
                && let Ok(b) = self.at.read(&format!("damaged/{}", id.hex()))
                && self.unpack(id, b.clone()).is_ok()
            {
                return self.at.write(&name, &b).is_err();
            }
        }
        bad
    }

    /// Hands over every chunk that is not zero, already checked.
    pub fn restore(&self, disk: &Disk, write: &mut dyn FnMut(u64, &[u8]) -> Result<()>) -> Result<()> {
        let _lock = self.shared()?;
        let wanted: Vec<((u64, u64), Id)> = chunks(disk.size).zip(self.index(disk)?).filter(|(_, id)| *id != Id::ZERO).collect();
        self.load_all(&wanted, false, &mut |(start, end), _, data| {
            let data = data.map_err(|e| self.wrong(e, format!("{} is damaged at {start}", disk.name)))?;
            ensure!(data.len() as u64 == end - start, "{} is damaged at {start}", disk.name);
            write(start, &data)
        })
    }

    /// Bytes of the disk that `restore` writes.
    pub fn data_in(&self, disk: &Disk) -> Result<u64> {
        Ok(chunks(disk.size).zip(self.index(disk)?).filter(|(_, id)| *id != Id::ZERO).map(|((start, end), _)| end - start).sum())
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
        Ok(self.clean_told()?.map(|c| c.freed))
    }

    /// The same, and it says too what nobody uses and cannot be deleted yet.
    pub fn clean_told(&self) -> Result<Option<Cleaned>> {
        self.present()?;
        let Some(lock) = self.at.lock(Lock::Clean)? else { return Ok(None) };
        // Before deleting anything: with a single unreadable backup we cannot know what is unused.
        let used = self.referenced(true)?;
        let mut done = Cleaned::default();
        let stored = self.stored()?;
        let held = self.held_pieces()?;
        self.at.cleaning()?;
        for (id, size) in stored {
            if used.contains(&id) {
                continue;
            }
            let name = Self::chunk_name(&id);
            let until = match held(&id) {
                None => {
                    lock.check()?;
                    match self.at.remove(&name) {
                        // Nobody had written down that it was locked.
                        Err(e) if e.kind() == ErrorKind::PermissionDenied && self.far() => match self.at.locked_until(&name)?.filter(|t| *t > self.at.now()) {
                            None => return Err(e.into()),
                            until => until,
                        },
                        gone => {
                            gone?;
                            done.freed += size;
                            continue;
                        }
                    }
                }
                until => until,
            };
            done.held += size;
            done.until = done.until.max(until);
        }
        self.at.sweep()?;
        self.clean_guards()?;
        Ok(Some(done))
    }

    /// Bytes that deleting these backups would free: those of what nothing else uses. `None` while
    /// it cannot be known what some backup uses.
    pub fn would_free(&self, ids: &HashSet<String>) -> Result<Option<u64>> {
        let (mut theirs, mut others) = (HashSet::new(), HashSet::new());
        for id in self.ids()? {
            let set = if ids.contains(&id) { &mut theirs } else { &mut others };
            let found = self.get(&id).and_then(|b| b.disks.iter().map(|d| Ok((self.index(d)?, d.index.clone()))).collect::<Result<Vec<_>>>());
            match found {
                Ok(disks) => disks.into_iter().for_each(|(a, b)| set.extend(a.into_iter().chain(b))),
                // Deleted since they were listed.
                Err(_) if !self.has(&id)? => {}
                Err(e) if self.is_away(&e) => return Err(e),
                Err(_) => return Ok(None),
            }
        }
        // One that is missing takes no space.
        let stored = self.stored()?;
        Ok(Some(theirs.difference(&others).filter_map(|id| stored.get(id)).sum()))
    }

    /// The chunks that are there and need not be written. Far away also those that an attempt that
    /// was cut left behind: there they arrive whole or not at all, and sending them again to be told
    /// that they are there would be sending everything.
    pub(crate) fn usable(&self) -> Result<HashSet<Id>> {
        let stored = self.stored()?;
        if self.far() {
            return Ok(stored.into_keys().collect());
        }
        Ok(self.referenced(false)?.into_iter().filter(|id| stored.contains_key(id)).collect())
    }

    /// The chunks that have a file, and its size. Much faster than asking one by one over a network.
    pub(crate) fn stored(&self) -> Result<HashMap<Id, u64>> {
        Ok(self.at.list(CHUNKS)?.iter().filter(|(_, size)| *size > 0).filter_map(|(n, size)| Some((Id::parse(n)?, *size))).collect())
    }
}

/// Every chunk in `known` is in a finished backup or in `new`, waiting to be fsynced.
pub(crate) struct Writer<'a> {
    pub repo: &'a Repo,
    pub known: HashSet<Id>,
    /// For copies: `known` was compared with the files that exist. What an attempt that failed left in a folder is written
    /// again even if it reads back well: after an error the system can show what the drive never got, and say yes to the next sync.
    pub listed: bool,
    pub new: Vec<String>,
    pub batch: u64,
    pub added: u64,
    pub again: usize,
    /// What it writes need not be locked.
    pub loose: bool,
}

pub(crate) fn batch() -> Result<u64> {
    Ok(u64::from_le_bytes(random()?))
}

impl Writer<'_> {
    /// It is there and may be used. Verification sets the damaged ones aside.
    fn has(&self, id: &Id) -> Result<bool> {
        let name = Repo::chunk_name(id);
        Ok(self.known.contains(id) && (self.listed || self.repo.at.exists(&name)? || self.repo.at.waits(self.batch, &name)))
    }

    pub fn put(&mut self, data: &[u8]) -> Result<Id> {
        let id = self.repo.name(data);
        let name = Repo::chunk_name(&id);
        if self.has(&id)? {
            return Ok(id);
        }
        let packed = lz4_flex::block::compress(data);
        let (kind, body) = if packed.len() < data.len() { (LZ4, &packed[..]) } else { (RAW, data) };
        let mut body = [&[kind], body].concat();
        if let Some(k) = &self.repo.keys {
            body = k.seal_chunk(&id.0, &body)?;
        }
        self.added += body.len() as u64;
        self.repo.at.store(self.batch, &name, body)?;
        self.new.push(name);
        self.known.insert(id);
        Ok(id)
    }

    pub fn sync(&mut self) -> Result<()> {
        self.again += self.repo.at.settle(self.batch, &self.new)?;
        if !self.loose {
            self.repo.just_written(&self.new)?;
        }
        self.new.clear();
        Ok(())
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        self.repo.at.forget(self.batch);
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
