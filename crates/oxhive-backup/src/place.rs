//! Where the files of a repository are: a folder, or something far away. A repository only needs
//! what is here. Names always go with `/` and start at the repository: `backups/ID.json`.

use crate::apart::{along, step};
use crate::far::{self, Far, Post};
use crate::s3::{Bucket, Object};
use crate::key::{hex, random};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const CHUNKS: &str = "chunks";
/// Written before chunks are deleted, so that whoever remembers what there was asks again.
pub(crate) const CLEANED: &str = "cleaned";

/// The folders of a repository.
const DIRS: [&str; 6] = [CHUNKS, "backups", "verified", "guards", "tmp", "damaged"];

/// Which ones are made.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) enum Folders {
    /// Only the one of the repository.
    Itself,
    All,
    /// All of a new one: it fails if there was another.
    New,
    /// Those that a repository lacks, if it can be written.
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Lock {
    /// Whoever adds or reads.
    Use,
    /// Whoever deletes chunks. Never waits.
    Clean,
    /// Whoever changes what protects the backups.
    Guards,
    /// Whoever changes the passphrase.
    Keys,
}

/// A lock, until it is dropped.
pub(crate) trait Held: Send + Sync {
    /// Far away it can be lost while the network is down. Before writing a record or deleting.
    fn check(&self) -> Result<()>;
}

pub(crate) trait Place: Send + Sync {
    fn read(&self, name: &str) -> io::Result<Vec<u8>>;
    fn exists(&self, name: &str) -> io::Result<bool>;
    /// What is read next of it is what the drive has. Far away it is up to whoever answers.
    fn refresh(&self, _name: &str) {}
    /// Durable and atomic: afterwards there is either the old file or the whole new one.
    fn write(&self, name: &str, data: &[u8]) -> Result<()>;
    /// The same, but false if there is already one with that name, which stays.
    fn write_new(&self, name: &str, data: &[u8]) -> Result<bool>;
    /// Not durable until `settle`, and it may fail there. `batch` tells apart those who write.
    fn store(&self, batch: u64, name: &str, data: Vec<u8>) -> Result<()>;
    /// All that was stored is durable, `names` too. Says how many had to be sent more than once.
    fn settle(&self, batch: u64, names: &[String]) -> Result<usize>;
    /// Stored by this batch, and not under its name yet.
    fn waits(&self, _batch: u64, _name: &str) -> bool {
        false
    }
    /// Whoever stored it is gone, and needs none of what still waits.
    fn forget(&self, _batch: u64) {}
    /// The last part of each name, and its size. All the chunks at once.
    fn list(&self, folder: &str) -> Result<Vec<(String, u64)>>;
    fn remove(&self, name: &str) -> io::Result<()>;
    /// So that the next backup with the same data stores this chunk again.
    fn set_aside(&self, chunk: &str, id: &str);
    /// Of one that was set aside: whether somebody wrote it after that.
    fn is_back(&self, chunk: &str, id: &str) -> io::Result<bool>;
    /// None if somebody has it, for those that do not wait.
    fn lock(&self, what: Lock) -> Result<Option<Box<dyn Held>>>;
    /// With the lock to clean, before the first one is deleted.
    fn cleaning(&self) -> Result<()>;
    /// What was left halfway. Only while nobody writes.
    fn sweep(&self) -> Result<()>;
    /// Far away: many things at once, and an error may be only of the network.
    fn far(&self) -> bool;
    /// Far away there are none.
    fn folders(&self, _: Folders) -> Result<()> {
        Ok(())
    }
    /// Why that cannot be used, for people.
    fn refused(&self, name: &str, e: io::Error) -> anyhow::Error {
        anyhow::Error::new(e).context(format!("cannot use {name}"))
    }
    /// The same for two that are the same.
    fn real(&self) -> io::Result<PathBuf>;
    /// Bytes, where somebody says it.
    fn free(&self) -> io::Result<Option<u64>> {
        Ok(None)
    }
    /// Days during which nobody can delete the backups that are added now, if whoever keeps them makes sure of it. A folder never does.
    fn lock_days(&self) -> Result<Option<u32>> {
        Ok(None)
    }
    /// It counts those days itself, by what `terms/` says. Otherwise each file has its own date.
    fn counts(&self) -> bool {
        false
    }
    /// By the clock of whoever counts those days.
    fn now(&self) -> u64 {
        crate::repo::now()
    }
    /// When a chunk of the last list was written, by that clock.
    fn written(&self, _: &[u8; 32]) -> Option<u64> {
        None
    }
    /// Nobody can delete these before then.
    fn retain(&self, _names: &[String], _until: u64) -> Result<()> {
        Ok(())
    }
    /// Until when nobody can delete it, as whoever keeps it says.
    fn locked_until(&self, _: &str) -> io::Result<Option<u64>> {
        Ok(None)
    }
    /// The files of `terms/`, and when they were written.
    fn terms(&self) -> Result<Vec<(String, u64)>> {
        Ok(vec![])
    }
    /// Whether what this batch stores from now on need not be locked.
    fn loose(&self, _batch: u64, _: bool) {}
    /// As `write`, and it need not be locked.
    fn write_loose(&self, name: &str, data: &[u8]) -> Result<()> {
        self.write(name, data)
    }
}

/// A file that says how to reach a bucket, or a folder.
pub(crate) fn place(at: &Path) -> Result<Box<dyn Place>> {
    if !at.is_file() {
        return Ok(Box::new(Folder::new(at)));
    }
    Ok(Box::new(Far::new(Bucket::read(at)?)?))
}

/// Why something of the repository in `dir` cannot be used. If it is for lack of permission, whose it is and what to do: the
/// folder may have been of another installation, and a new one has another number.
pub fn refused(dir: &Path, at: &Path, e: io::Error) -> anyhow::Error {
    #[cfg(unix)]
    if e.kind() == ErrorKind::PermissionDenied {
        use std::os::unix::fs::MetadataExt;
        // Without permission in a folder, not even what is inside can be asked.
        let owner = fs::metadata(at).or_else(|_| fs::metadata(dir)).map(|m| m.uid());
        let me = fs::metadata("/proc/self").map(|m| m.uid());
        let (at, all) = (at.display(), dir.display());
        return match (owner, me) {
            // A network drive may take a minute to say that it is of somebody else, or never say it.
            (Ok(owner), Ok(me)) if owner != me => anyhow::anyhow!("there is no permission to use {at}: it belongs to user number {owner}, and Oxhive is user number {me} here. If another installation still uses this folder, choose another one: only one user can use it, and to give it to this one shuts the other out. If nobody uses it any more, give this folder and nothing else to this one, in the computer that has it: chown -R {me} {all}"),
            (_, Ok(me)) => anyhow::anyhow!("there is no permission to use {at}. In the computer that has {all}, that folder and what is in it have to belong to user number {me}, which is Oxhive here, and it has to be able to write there. If another installation still uses this folder, choose another one: only one user can use it"),
            _ => anyhow::Error::new(e).context(format!("cannot use {at}")),
        };
    }
    let _ = dir;
    anyhow::Error::new(e).context(format!("cannot use {}", at.display()))
}

/// This system forgets what it remembers of a file, which can be good when what the drive has is not. What is not synced yet
/// stays, and in a network drive the other computer may remember it as well.
pub fn refresh(at: &Path) {
    #[cfg(target_os = "linux")]
    let _ = File::open(at).map(|f| rustix::fs::fadvise(&f, 0, None, rustix::fs::Advice::DontNeed));
    #[cfg(not(target_os = "linux"))]
    let _ = at;
}

/// An SMB server forgets the locks when it starts again, and Linux only asks for them again when somebody uses the file.
fn forgets_locks(dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        rustix::fs::statfs(dir).is_ok_and(|s| [0xff53_4d42, 0xfe53_4d42].contains(&(s.f_type as u32)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        false
    }
}

/// So that a rename survives a power cut. Windows offers nothing equivalent.
pub(crate) fn sync_dir(dir: &Path) -> Result<()> {
    if cfg!(unix) {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// How many chunks wait to be synced together. On a drive that takes 10 ms more for each thing, a copy of 1500 MiB took 67 s
/// one by one, 17 with 16, 16 with 64 and with 256, and 12 when all were synced at the end.
const TOGETHER: usize = 64;

/// How long a lock is asked for again after a server that started again let go of it, counted from the first time.
const LET_GO: Duration = Duration::from_secs(10 * 60);

/// It stays open until it is synced: if the system cannot write it out, it says so only to those who have it open, and forgets
/// it with the file when it lacks memory.
struct Waiting {
    file: File,
    tmp: PathBuf,
    name: String,
}

pub(crate) struct Folder(PathBuf, Mutex<HashMap<u64, Vec<Waiting>>>);

impl Folder {
    pub fn new(at: &Path) -> Self {
        Self(at.into(), Mutex::default())
    }

    /// Each one gets its name once the drive has it, so that a bad one never takes the place of a good one.
    /// It is closed before: SMB does not let another one take the place of a file that somebody has open, and one that is given up has them
    /// open for as long as the kernel holds it. Then the next one could not write the same piece.
    fn land(&self, all: Vec<Waiting>) -> Result<()> {
        let left: Vec<PathBuf> = all.iter().map(|w| w.tmp.clone()).collect();
        let each = all.len().div_ceil(8).max(1);
        let part = |part: Vec<Waiting>| {
            part.into_iter().try_for_each(|w| {
                w.file.sync_all()?;
                drop(w.file);
                step()?;
                let path = self.at(&w.name);
                Self::folder_of(&path)?;
                fs::rename(&w.tmp, path)
            })
        };
        std::thread::scope(|s| {
            let mut all = all.into_iter();
            let parts = std::iter::from_fn(|| Some(all.by_ref().take(each).collect::<Vec<_>>()).filter(|p| !p.is_empty()));
            let jobs: Vec<_> = parts.map(|p| s.spawn(along(move || part(p)))).collect();
            jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<Vec<_>>().into_iter().collect::<io::Result<()>>()
        })
        .inspect_err(|_| left.iter().for_each(|f| drop(fs::remove_file(f))))
        .context("cannot save the backup to disk")
    }

    /// Other servers use it through `oxhive-far`, which does not see the locks of this system, or those of this system are not enough.
    fn door(&self) -> Option<Door> {
        self.0.join("locks").is_dir().then(|| Door(Folder::new(&self.0)))
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn tmp(&self) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        // Several machines may share the folder, so the process number is not enough.
        static PROCESS: OnceLock<String> = OnceLock::new();
        let process = PROCESS.get_or_init(|| random::<8>().map_or_else(|_| std::process::id().to_string(), |r| hex(&r)));
        self.0.join("tmp").join(format!("{process}-{}", N.fetch_add(1, Ordering::Relaxed)))
    }

    fn written(&self, data: &[u8]) -> Result<PathBuf> {
        let tmp = self.tmp();
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        step()?;
        Ok(tmp)
    }

    /// Repositories of earlier versions lack some. Not its parents: if the drive is gone, they
    /// must not appear where it was mounted.
    fn folder_of(path: &Path) -> io::Result<()> {
        match fs::create_dir(path.parent().expect("always inside the repository")) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    }
}

/// A lock of this system and, if that is not enough, a file that says it. The file goes first: whoever gets the lock looks for it.
struct Both(Option<Box<dyn Held>>, #[allow(dead_code)] File);

impl Held for Both {
    fn check(&self) -> Result<()> {
        self.0.as_ref().map_or(Ok(()), |h| h.check())
    }
}

/// The folder as those who come from outside see it.
struct Door(Folder);

impl Post for Door {
    fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let tmp = self.0.tmp();
        fs::write(&tmp, data)?;
        fs::rename(&tmp, self.0.at(name))
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        fs::remove_file(self.0.at(name))
    }

    fn list(&self, prefix: &str) -> io::Result<(Vec<Object>, u64)> {
        let secs = |t: SystemTime| t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut all = vec![];
        for f in fs::read_dir(self.0.at(prefix.trim_end_matches('/')))? {
            step()?;
            let f = f?;
            match f.metadata() {
                Ok(m) => all.push(Object { name: format!("{prefix}{}", f.file_name().to_string_lossy()), size: m.len(), modified: secs(m.modified()?), loose: false }),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        // The drive may be of a server with another clock, and whoever locks has just written there. Of the two the earlier one, which
        // takes nobody for dead too soon.
        let now = all.iter().map(|o| o.modified).max().unwrap_or(u64::MAX).min(secs(SystemTime::now()));
        Ok((all, now))
    }

    fn near(&self) -> bool {
        true
    }
}

fn parent(path: &Path) -> &Path {
    path.parent().expect("always inside the repository")
}

/// Without waiting for who really has it. But whoever has just let it go may be starting a program, which holds a copy of the lock for an instant.
fn at_once(f: &File) -> Result<(), TryLockError> {
    for _ in 0..20 {
        match f.try_lock() {
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            done => return done,
        }
    }
    f.try_lock()
}

impl Place for Folder {
    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.at(name))
    }

    fn refresh(&self, name: &str) {
        refresh(&self.at(name));
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        // That it cannot be known is not that it is not there.
        match fs::metadata(self.at(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            // An empty piece is what a cut leaves in a drive that did not keep it: no good one is empty. It is written again.
            m => Ok(m?).map(|m| m.is_file() && (m.len() > 0 || !name.starts_with(CHUNKS))),
        }
    }

    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        let (path, tmp) = (self.at(name), self.written(data)?);
        if !parent(&path).exists() {
            Self::folder_of(&path)?;
            sync_dir(&self.0)?;
        }
        fs::rename(&tmp, &path)?;
        sync_dir(parent(&path))
    }

    fn write_new(&self, name: &str, data: &[u8]) -> Result<bool> {
        let (path, tmp) = (self.at(name), self.written(data)?);
        let new = match fs::hard_link(&tmp, &path) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
            Err(_) if path.exists() => false,
            // This file system has no links: the random part of the name is what is left.
            Err(_) => {
                fs::rename(&tmp, &path)?;
                sync_dir(parent(&path))?;
                return Ok(true);
            }
        };
        fs::remove_file(&tmp)?;
        sync_dir(parent(&path))?;
        Ok(new)
    }

    fn store(&self, batch: u64, name: &str, data: Vec<u8>) -> Result<()> {
        let tmp = self.tmp();
        let mut file = File::create(&tmp)?;
        if let Err(e) = file.write_all(&data) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        let full = {
            let mut all = self.1.lock().unwrap();
            let mine = all.entry(batch).or_default();
            mine.push(Waiting { file, tmp, name: name.into() });
            if mine.len() < TOGETHER { vec![] } else { std::mem::take(mine) }
        };
        self.land(full)
    }

    fn waits(&self, batch: u64, name: &str) -> bool {
        self.1.lock().unwrap().get(&batch).is_some_and(|all| all.iter().any(|w| w.name == name))
    }

    fn forget(&self, batch: u64) {
        let left = self.1.lock().unwrap().remove(&batch);
        left.iter().flatten().for_each(|w| drop(fs::remove_file(&w.tmp)));
    }

    fn settle(&self, batch: u64, names: &[String]) -> Result<usize> {
        let left = self.1.lock().unwrap().remove(&batch).unwrap_or_default();
        self.land(left)?;
        let paths: Vec<PathBuf> = names.iter().map(|n| self.at(n)).collect();
        let dirs: HashSet<&Path> = paths.iter().map(|p| parent(p)).collect();
        for dir in dirs {
            sync_dir(dir)?;
            step()?;
        }
        sync_dir(&self.0.join(CHUNKS))?;
        Ok(0)
    }

    fn list(&self, folder: &str) -> Result<Vec<(String, u64)>> {
        let files = |dir: &Path| -> Result<Vec<(String, u64)>> {
            let mut all = vec![];
            for f in fs::read_dir(dir)? {
                step()?;
                let f = f?;
                match f.metadata() {
                    Ok(m) => all.push((f.file_name().to_string_lossy().into_owned(), m.len())),
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(all)
        };
        let dir = self.0.join(folder);
        if folder != CHUNKS {
            return files(&dir);
        }
        let mut all = vec![];
        for shard in fs::read_dir(dir)? {
            all.extend(files(&shard?.path())?);
        }
        Ok(all)
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        let path = self.at(name);
        fs::remove_file(&path)?;
        // Chunks that come back after a power cut hurt nobody.
        if name.starts_with(CHUNKS) { Ok(()) } else { sync_dir(parent(&path)).map_err(io::Error::other) }
    }

    fn set_aside(&self, chunk: &str, id: &str) {
        let to = self.0.join("damaged").join(id);
        // One that is missing is written down too.
        if fs::rename(self.at(chunk), &to).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
            let _ = OpenOptions::new().create(true).append(true).open(to);
        }
    }

    fn is_back(&self, chunk: &str, _: &str) -> io::Result<bool> {
        self.exists(chunk)
    }

    fn lock(&self, what: Lock) -> Result<Option<Box<dyn Held>>> {
        let name = match what {
            Lock::Use | Lock::Clean => "lock",
            Lock::Guards => "guards.lock",
            Lock::Keys => "keys.lock",
        };
        // NFS 4 gives a shared lock only to who can read the file, and one of its own only to who can write it.
        let path = self.at(name);
        let open = || OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).map_err(|e| refused(&self.0, &path, e));
        let mut f = open()?;
        // An SMB server that starts again lets go of whoever waited for it, and what was open before (9, EBADF) locks nothing any more.
        let let_go = |e: &io::Error| (e.kind() == ErrorKind::WouldBlock || e.raw_os_error() == Some(9)) && forgets_locks(&self.0);
        let begun = Instant::now();
        let mut wait = |ask: fn(&File) -> io::Result<()>| -> Result<()> {
            loop {
                match ask(&f) {
                    Err(e) if begun.elapsed() < LET_GO && let_go(&e) => {
                        std::thread::sleep(Duration::from_millis(200));
                        f = open()?;
                    }
                    done => return Ok(done?),
                }
            }
        };
        match what {
            Lock::Use => wait(File::lock_shared).context("cannot lock the repository")?,
            Lock::Guards => wait(File::lock).context("cannot lock the protection of the backups")?,
            Lock::Keys => wait(File::lock).context("cannot lock the keys")?,
            Lock::Clean => match at_once(&f) {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(None),
                // How SMB says that somebody has it. The file is open to write already.
                Err(TryLockError::Error(e)) if e.kind() == ErrorKind::PermissionDenied || let_go(&e) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(e).context("cannot lock the repository"),
            },
        }
        if forgets_locks(&self.0) {
            fs::create_dir_all(self.0.join("locks"))?;
        }
        let Some(door) = self.door() else { return Ok(Some(Box::new(Both(None, f)))) };
        fs::create_dir_all(self.0.join("tmp"))?;
        let at: Arc<dyn Post> = Arc::new(door);
        Ok(far::lock(&at, what)?.map(|l| Box::new(Both(Some(l), f)) as Box<dyn Held>))
    }

    fn cleaning(&self) -> Result<()> {
        if self.door().is_some() { self.write(CLEANED, hex(&random::<8>()?).as_bytes()) } else { Ok(()) }
    }

    fn sweep(&self) -> Result<()> {
        if let Some(d) = self.door() {
            far::sweep(&d)?;
        }
        for f in fs::read_dir(self.0.join("tmp"))? {
            step()?;
            match fs::remove_file(f?.path()) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    fn far(&self) -> bool {
        false
    }

    fn folders(&self, how: Folders) -> Result<()> {
        let no = |e| refused(&self.0, &self.0, e);
        if let Folders::Missing = how {
            DIRS.iter().for_each(|d| drop(fs::create_dir(self.at(d))));
            return Ok(());
        }
        fs::create_dir_all(&self.0).map_err(no)?;
        if let Folders::Itself = how {
            return Ok(());
        }
        if let Folders::New = how {
            // Fails if it exists, so of two at once only one goes on.
            fs::create_dir(self.at("backups")).map_err(|e| match e.kind() {
                ErrorKind::AlreadyExists => anyhow::anyhow!("{} is already in use", self.0.display()),
                _ => no(e),
            })?;
        }
        DIRS.iter().try_for_each(|d| fs::create_dir_all(self.at(d)).map_err(no))
    }

    fn refused(&self, name: &str, e: io::Error) -> anyhow::Error {
        refused(&self.0, &self.at(name), e)
    }

    fn real(&self) -> io::Result<PathBuf> {
        self.0.canonicalize()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// As when a server of SMB starts again.
    #[test]
    fn who_uses_it_is_seen_when_the_system_lost_the_lock() {
        let dir = std::env::temp_dir().join(format!("oxhive-lost-{}", hex(&random::<6>().unwrap())));
        fs::create_dir_all(dir.join("locks")).unwrap();
        fs::create_dir_all(dir.join("tmp")).unwrap();
        let f = Folder::new(&dir);
        let door: Arc<dyn Post> = Arc::new(f.door().unwrap());
        let one = far::lock(&door, Lock::Use).unwrap().unwrap();
        assert!(f.lock(Lock::Clean).unwrap().is_none());
        assert!(f.lock(Lock::Use).unwrap().is_some());
        // The clock of the drive is two hours behind.
        let mark = fs::read_dir(dir.join("locks")).unwrap().next().unwrap().unwrap().path();
        let behind = SystemTime::now() - std::time::Duration::from_secs(7200);
        File::options().write(true).open(mark).unwrap().set_modified(behind).unwrap();
        assert_eq!(door.list("locks/").unwrap().1, behind.duration_since(UNIX_EPOCH).unwrap().as_secs());
        drop(one);
        assert!(f.lock(Lock::Clean).unwrap().is_some());
        assert_eq!(fs::read_dir(dir.join("locks")).unwrap().count(), 0, "nothing is left of whoever ended");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_permission_it_says_whose_it_is() {
        let no = || io::Error::from(ErrorKind::PermissionDenied);
        let mine = std::env::temp_dir().join(format!("oxhive-refused-{}", std::process::id()));
        fs::create_dir(&mine).unwrap();
        // One that is not there is asked by its folder.
        let said = refused(&mine, &mine.join("lock"), no()).to_string();
        fs::remove_dir(&mine).unwrap();
        assert!(said.contains("have to belong to user number"), "{said}");
        let me = std::os::unix::fs::MetadataExt::uid(&fs::metadata("/proc/self").unwrap());
        if me != 0 {
            let said = refused(Path::new("/proc/1"), Path::new("/proc/1/lock"), no()).to_string();
            assert!(said.contains("user number 0,") && said.ends_with(&format!("chown -R {me} /proc/1")), "{said}");
        }
        let other = format!("{:#}", refused(&mine, &mine, io::Error::from(ErrorKind::StorageFull)));
        assert!(other.starts_with("cannot use ") && !other.contains("chown"), "{other}");
    }
}
