//! A backup repository as the server uses it: open, with its key at hand, and never replaced on
//! its own when its drive is not there.

use super::*;
use super::far_place;
use crate::error::NotNow;
use anyhow::{bail, ensure};
use oxhive_backup::{Cost, RecoveryKey, Repo, Secret, refused};

/// How long what was seen far away is taken for what there is.
const SEEN: Duration = Duration::from_secs(45);
const FORMAT: &str = "format.json";
/// Time to print or write down a recovery key before typing it back.
pub(super) const OFFER: Duration = Duration::from_secs(1800);

/// Where the backups go. Each key is a file with a passphrase, outside the repositories.
#[derive(Default)]
pub struct Places {
    pub first: PathBuf,
    pub first_key: Option<PathBuf>,
    /// The second copy always has a key of its own.
    pub second: Option<(PathBuf, PathBuf)>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    First,
    Copy,
}

/// A recovery key that was shown and nobody has typed back yet.
pub(super) struct Offer {
    pub(super) by: String,
    pub(super) at: Instant,
    pub(super) key: RecoveryKey,
}

pub(super) struct Vault {
    /// A folder, or the file that says how to reach a place far away.
    pub(super) dir: PathBuf,
    /// For people, of a place far away.
    far: Option<String>,
    seen: Mutex<Option<(Instant, Vec<u8>)>>,
    key_file: Option<PathBuf>,
    /// Folders where the key must not be.
    repos: Vec<PathBuf>,
    /// Remembers that the repository was here, to tell an unplugged drive from a new one.
    mark: PathBuf,
    /// Remembers the unencrypted or older repository this one took over from.
    previous: Option<PathBuf>,
    /// With the `format.json` it was opened with: a passphrase takes a while on purpose.
    pub(super) open: Mutex<Option<(Vec<u8>, Arc<Repo>)>>,
    offer: Mutex<Option<Offer>>,
}

fn has_repo(dir: &Path) -> bool {
    [FORMAT, "format.copy.json"].iter().any(|f| dir.join(f).is_file())
}

/// Whether there are backups in a repository that is not used any more. None if it cannot be told: its
/// drive may only be disconnected.
fn has_backups(dir: &Path) -> Option<bool> {
    if !has_repo(dir) {
        return None;
    }
    match std::fs::read_dir(dir.join("backups")) {
        Ok(mut d) => d.next().map_or(Some(false), |f| f.ok().map(|_| true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Of the place of before, from when it changed until its backups are here or somebody leaves them.
#[derive(Serialize, Deserialize)]
struct Waits {
    dir: PathBuf,
    /// False if nobody could look.
    seen: bool,
}

fn read_path(file: &Path) -> Option<PathBuf> {
    std::fs::read_to_string(file).ok().map(PathBuf::from)
}

/// Whether both are in the same file system: together they would be lost, or one of them is
/// really the empty folder of a drive that is not mounted.
pub(super) fn same_drive(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let device = |p: &Path| p.ancestors().find_map(|p| std::fs::metadata(p).ok()).map(|m| m.dev());
        device(a) == device(b)
    }
    #[cfg(not(unix))]
    {
        a.components().next() == b.components().next()
    }
}

impl Vault {
    /// Where it is, and where its key is.
    pub(super) fn folders(&self) -> Vec<PathBuf> {
        let key = self.key_file.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        [self.dir.clone()].into_iter().chain(self.repos.iter().chain(&self.previous).cloned()).chain(key).collect()
    }

    /// The first repository and, if there is one, the second.
    pub fn both(data: &Path, p: Places) -> anyhow::Result<(Arc<Self>, Option<Arc<Self>>)> {
        let saved = if p.second.is_none() { far_place::saved(data) } else { None };
        let repos: Vec<PathBuf> = [Some(&p.first), p.second.as_ref().map(|s| &s.0)].into_iter().flatten().cloned().collect();
        if let [a, b] = &repos[..] {
            ensure!(!a.starts_with(b) && !b.starts_with(a), "the second copy of the backups needs a folder apart from the first, better on another drive");
        }
        let new = |dir, key_file, mark, previous| {
            let previous = Option::map(previous, |f: &str| data.join(f));
            Arc::new(Self { dir, far: None, seen: Default::default(), key_file, repos: repos.clone(), mark: data.join(mark), previous, open: Default::default(), offer: Default::default() })
        };
        let first = new(p.first, p.first_key, "backup-location", Some("backup-previous"));
        let second = p.second.map(|(dir, key)| new(dir, Some(key), "backup-copy-location", None));
        Ok((first, second.or_else(|| saved.map(|s| Self::far_away(data, s)))))
    }

    pub(super) fn far_away(data: &Path, s: far_place::Saved) -> Arc<Self> {
        Arc::new(Self {
            repos: vec![s.file.clone()],
            dir: s.file,
            far: Some(s.name),
            seen: Default::default(),
            key_file: Some(s.key_file),
            mark: data.join("backup-copy-location"),
            previous: None,
            open: Default::default(),
            offer: Default::default(),
        })
    }

    /// The repository of another server that is kept in this one.
    pub(super) fn site(data: &Path, name: &str, dir: PathBuf, key_file: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            repos: vec![dir.clone()],
            dir,
            far: None,
            seen: Default::default(),
            key_file: Some(key_file),
            mark: data.join(format!("site-{name}-location")),
            previous: None,
            open: Default::default(),
            offer: Default::default(),
        })
    }

    /// What tells it apart from others, also for people.
    pub(super) fn location(&self) -> PathBuf {
        self.far.as_ref().map_or_else(|| self.dir.clone(), PathBuf::from)
    }

    pub(super) fn is_far(&self) -> bool {
        self.far.is_some()
    }

    fn unreachable(&self, e: &std::io::Error) -> NotNow {
        NotNow(format!("{} cannot be used now: {e}", self.location().display()))
    }

    fn header(&self) -> std::io::Result<Vec<u8>> {
        if self.far.is_none() {
            return std::fs::read(self.dir.join(FORMAT));
        }
        let mut seen = self.seen.lock().unwrap();
        if let Some((at, b)) = &*seen
            && at.elapsed() < SEEN
        {
            return Ok(b.clone());
        }
        *seen = None;
        let b = Repo::header(&self.dir)?;
        *seen = Some((Instant::now(), b.clone()));
        Ok(b)
    }

    /// An error if the place cannot be reached: that is not the same as having nothing.
    fn has_repo(&self) -> anyhow::Result<bool> {
        if self.far.is_none() {
            return Ok(has_repo(&self.dir));
        }
        match self.header() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => bail!(self.unreachable(&e)),
        }
    }

    /// It existed here the last time we looked.
    fn known(&self) -> bool {
        read_path(&self.mark).is_some_and(|p| p == self.location())
    }

    fn secret(&self) -> anyhow::Result<Option<Secret>> {
        let repos: Vec<&Path> = self.repos.iter().map(PathBuf::as_path).collect();
        self.key_file.as_ref().map(|f| Secret::from_file(f, &repos)).transpose()
    }

    /// Where the drive it was on is mounted, for those that `fstab` does not have. Without it, an
    /// older repository left in the same folder of the system would be taken for this one.
    fn drive_file(&self) -> PathBuf {
        let mut name = self.mark.file_name().unwrap_or_default().to_owned();
        name.push("-drive");
        self.mark.with_file_name(name)
    }

    /// The place of its drive and why, if it should be on one that is not there now.
    fn without_drive(&self) -> Option<(PathBuf, bool)> {
        if self.is_far() {
            return None;
        }
        if let Some(p) = mounts::does_not_come(&self.dir, false).or_else(|| mounts::not_mounted(&self.dir)) {
            return Some((p, true));
        }
        let before = read_path(&self.drive_file()).filter(|p| self.known() && self.dir.starts_with(p))?;
        (!mounts::is_there(&before)).then_some((before, false))
    }

    /// Before a backup: a drive that is mounted when somebody looks may take a while to begin.
    pub(super) fn wait_for_its_drive(&self) {
        if !self.is_far() {
            mounts::does_not_come(&self.dir, true);
        }
    }

    /// Nothing can be read nor written in the folder of a drive that is not mounted: it is one of
    /// the drive of the system.
    fn on_its_drive(&self) -> anyhow::Result<()> {
        let Some((point, by_system)) = self.without_drive() else { return Ok(()) };
        let (at, point) = (self.location(), point.display());
        let moved = if by_system { String::new() } else { format!(" If you moved them to the drive of the system on purpose, delete {}", self.drive_file().display()) };
        bail!(NotNow(format!("The backups are not in {}: the drive of {point} is not mounted. Is it connected?{moved}", at.display())))
    }

    fn note(&self) -> anyhow::Result<()> {
        let (known, file) = (self.known(), self.drive_file());
        // Without its drive, what is in its folder is of the drive of the system.
        let lost = !known && self.previous.is_some() && read_path(&self.mark).zip(read_path(&file)).is_some_and(|(old, p)| old.starts_with(&p) && !mounts::is_there(&p));
        // One that has the data too is missed before any of this.
        let drive = if self.is_far() { None } else { mounts::drive_of(&self.dir).filter(|p| !self.mark.starts_with(p)) };
        // Forgotten before the place changes: what is said there is of the other one.
        match &drive {
            Some(p) if read_path(&file).as_ref() != Some(p) => write_atomic(&file, p.to_string_lossy().as_bytes())?,
            None if file.exists() => std::fs::remove_file(&file)?,
            _ => {}
        }
        if known {
            return Ok(());
        }
        if let (Some(file), Some(old)) = (&self.previous, read_path(&self.mark))
            && let seen = has_backups(&old).filter(|_| !lost)
            && seen != Some(false)
        {
            // Beside: an earlier version reads the other one, and only offers to bring them.
            write_atomic(&self.waits_file(), &serde_json::to_vec(&Waits { dir: old.clone(), seen: seen.is_some() })?)?;
            write_atomic(file, old.to_string_lossy().as_bytes())?;
        }
        write_atomic(&self.mark, self.location().to_string_lossy().as_bytes())
    }

    /// Opens it, or gives the one already open if it is still there. If it existed and is gone,
    /// its drive is probably not connected: creating another in its place would hide the problem.
    pub fn get(&self) -> anyhow::Result<Arc<Repo>> {
        let mut open = self.open.lock().unwrap();
        if let Err(e) = self.on_its_drive() {
            *open = None;
            return Err(e);
        }
        let format = self.header();
        // The contents also tell whether another repository, or another key, took its place.
        if let (Some((before, repo)), Ok(now)) = (&*open, &format)
            && before == now
        {
            return Ok(repo.clone());
        }
        // Without reaching it nothing says that it changed, but nothing can be done with it either.
        if let Err(e) = &format
            && self.is_far()
            && e.kind() != std::io::ErrorKind::NotFound
        {
            bail!(self.unreachable(e));
        }
        *open = None;
        // Its drive is there, and it is not that the backups are gone.
        if let Err(e) = &format
            && !self.is_far()
            && e.kind() == std::io::ErrorKind::PermissionDenied
        {
            bail!(NotNow(format!("{:#}", refused(&self.dir, &self.dir.join(FORMAT), std::io::Error::from(e.kind())))));
        }
        let (at, far) = (self.location(), self.is_far());
        let at = at.display();
        if !self.has_repo()? {
            ensure!(!self.known() || !far, NotNow(format!("The backups are no longer in {at}: somebody deleted them, or the storage lost them")));
            let stale = format.as_ref().is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound);
            let stale = if stale { " It does not answer. Connect it, and wait a minute. Only if it goes on like this with the drive connected, restart Oxhive" } else { "" };
            ensure!(!self.known(), NotNow(format!("The backups are not in {at}: is that drive connected?{stale}")));
            ensure!(self.key_file.is_none(), NotNow(format!("The encrypted repository in {at} has not been created yet, so there is nothing in it: create it in \"Backups\"")));
        }
        let repo = match self.secret()? {
            None => Repo::open(&self.dir)?,
            Some(_) if format.as_ref().is_ok_and(|b| serde_json::from_slice::<Value>(b).is_ok_and(|v| v["format"] == 1)) => {
                bail!("The backups in {at} are not encrypted, and a key was given for them. Give the server another folder: an encrypted repository can be created there, and these backups brought to it")
            }
            Some(secret) => Repo::open_existing(&self.dir, Some(&secret))?,
        };
        let repo = Arc::new(repo);
        self.note()?;
        *open = Some((format.or_else(|_| self.header())?, repo.clone()));
        Ok(repo)
    }

    pub(super) fn key_file(&self) -> Option<&PathBuf> {
        self.key_file.as_ref()
    }

    pub(super) fn repos(&self) -> &[PathBuf] {
        &self.repos
    }

    /// It has a key, whether or not the repository exists already.
    pub fn encrypted(&self) -> bool {
        self.key_file.is_some()
    }

    /// `plain`, `ready`, `new` (nothing created yet), `absent` (it was there) or `error`.
    pub fn state(&self) -> (&'static str, Option<String>) {
        if self.is_far()
            && let Err(e) = self.has_repo()
        {
            return ("absent", Some(format!("{e:#}")));
        }
        let e = match self.get() {
            Ok(repo) => return (if repo.encrypted() { "ready" } else { "plain" }, None),
            Err(e) => e,
        };
        if self.without_drive().is_some() {
            return ("absent", Some(format!("{e:#}")));
        }
        if self.has_repo().unwrap_or(true) {
            return ("error", Some(format!("{e:#}")));
        }
        if self.known() {
            return ("absent", Some(format!("{e:#}")));
        }
        match self.passphrase() {
            Ok(_) => ("new", None),
            Err(e) => ("error", Some(e.message)),
        }
    }

    /// Nobody says it of a place far away.
    pub fn free(&self) -> Option<u64> {
        if self.is_far() || self.without_drive().is_some() {
            return None;
        }
        self.dir.ancestors().find(|p| p.is_dir()).and_then(|p| free_space(p).ok())
    }

    // ---- Creation, once somebody proves that the recovery key was kept ----

    fn passphrase(&self) -> Result<Secret> {
        match self.secret()? {
            Some(Secret::Recovery(_)) => Err(Error::bad("The key file has a recovery key: put a passphrase of your own in it")),
            Some(s) => Ok(s),
            None => Err(Error::bad("Give the server a file with a passphrase first, with --backup-key-file")),
        }
    }

    /// `again` accepts that the one there was before is lost.
    fn creatable(&self, again: bool) -> Result<Secret> {
        // Another drive in its place is mounted in the same folder.
        if self.without_drive().is_some_and(|(_, by_system)| by_system || !again) {
            self.on_its_drive()?;
        }
        let at = self.location();
        let at = at.display();
        if self.has_repo()? {
            return Err(Error::conflict(format!("There is already a repository in {at}")));
        }
        if self.known() && !again {
            return Err(Error::conflict(format!("There was already a repository in {at}. If its drive is only disconnected, connect it")));
        }
        self.passphrase()
    }

    /// Shows a recovery key, only this time and only to `by`. Nothing is created yet.
    pub fn offer(&self, by: String, again: bool) -> Result<String> {
        self.creatable(again)?;
        let key = RecoveryKey::generate()?;
        let text = key.reveal().to_string();
        *self.offer.lock().unwrap() = Some(Offer { by, at: Instant::now(), key });
        Ok(text)
    }

    pub fn create(&self, by: &str, typed: &str, again: bool) -> Result<()> {
        let mut offer = self.offer.lock().unwrap();
        let passphrase = self.creatable(again)?;
        let Some(o) = offer.as_ref().filter(|o| o.by == by && o.at.elapsed() < OFFER) else {
            return Err(Error::conflict("That recovery key is no longer valid: start again to get another one"));
        };
        let confirmed = o.key.confirm(typed).map_err(|e| Error::bad(format!("{e:#}")))?;
        let cost = if cfg!(test) { Cost { memory_kib: 8, passes: 1 } } else { Cost::default() };
        Repo::create_encrypted(&self.dir, &passphrase, &confirmed, cost)?;
        *offer = None;
        Ok(self.note()?)
    }

    // ---- The repository that this one took over from ----

    /// Its folder, while there may be backups to bring from it.
    pub fn previous(&self) -> Option<PathBuf> {
        read_path(self.previous.as_ref()?).filter(|p| *p != self.dir)
    }

    fn waits_file(&self) -> PathBuf {
        self.mark.with_file_name("backup-previous-waits")
    }

    /// The place of before, if no automatic backup begins until somebody decides about it, and
    /// whether backups were seen there. Not of a change made by an earlier version, which did not
    /// stop them.
    pub fn waits(&self) -> Option<(PathBuf, bool)> {
        let previous = self.previous()?;
        let w: Waits = serde_json::from_slice(&std::fs::read(self.waits_file()).ok()?).ok()?;
        (w.dir == previous).then_some((previous, w.seen))
    }

    pub fn open_previous(&self) -> anyhow::Result<Repo> {
        let dir = self.previous().context("There is no previous repository")?;
        Repo::open_existing(&dir, None).or_else(|e| match self.secret()? {
            Some(s) => Repo::open_existing(&dir, Some(&s)),
            None => Err(e),
        })
        .with_context(|| format!("The backups in {} cannot be opened. If their drive is gone for good, leave them and begin here from nothing", dir.display()))
    }

    pub fn forget_previous(&self) -> anyhow::Result<()> {
        match &self.previous {
            Some(f) if f.exists() => Ok(std::fs::remove_file(f)?),
            _ => Ok(()),
        }
    }
}
