//! A backup repository as the server uses it: open, with its key at hand, and never replaced on
//! its own when its drive is not there.

use super::*;
use anyhow::{bail, ensure};
use oxhive_backup::{Cost, RecoveryKey, Repo, Secret};

const FORMAT: &str = "format.json";
/// Time to print or write down a recovery key before typing it back.
const OFFER: Duration = Duration::from_secs(1800);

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
struct Offer {
    by: String,
    at: Instant,
    key: RecoveryKey,
}

pub(super) struct Vault {
    pub(super) dir: PathBuf,
    key_file: Option<PathBuf>,
    /// Folders where the key must not be.
    repos: Vec<PathBuf>,
    /// Remembers that the repository was here, to tell an unplugged drive from a new one.
    mark: PathBuf,
    /// Remembers the unencrypted or older repository this one took over from.
    previous: Option<PathBuf>,
    /// With the `format.json` it was opened with: a passphrase takes a while on purpose.
    open: Mutex<Option<(Vec<u8>, Arc<Repo>)>>,
    offer: Mutex<Option<Offer>>,
}

fn has_repo(dir: &Path) -> bool {
    [FORMAT, "format.copy.json"].iter().any(|f| dir.join(f).is_file())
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
    /// The first repository and, if there is one, the second.
    pub fn both(data: &Path, p: Places) -> anyhow::Result<(Arc<Self>, Option<Arc<Self>>)> {
        let repos: Vec<PathBuf> = [Some(&p.first), p.second.as_ref().map(|s| &s.0)].into_iter().flatten().cloned().collect();
        if let [a, b] = &repos[..] {
            ensure!(!a.starts_with(b) && !b.starts_with(a), "the second copy of the backups needs a folder apart from the first, better on another drive");
        }
        let new = |dir, key_file, mark, previous| {
            let previous = Option::map(previous, |f: &str| data.join(f));
            Arc::new(Self { dir, key_file, repos: repos.clone(), mark: data.join(mark), previous, open: Default::default(), offer: Default::default() })
        };
        let first = new(p.first, p.first_key, "backup-location", Some("backup-previous"));
        Ok((first, p.second.map(|(dir, key)| new(dir, Some(key), "backup-copy-location", None))))
    }

    /// It existed here the last time we looked.
    fn known(&self) -> bool {
        read_path(&self.mark).is_some_and(|p| p == self.dir)
    }

    fn secret(&self) -> anyhow::Result<Option<Secret>> {
        let repos: Vec<&Path> = self.repos.iter().map(PathBuf::as_path).collect();
        self.key_file.as_ref().map(|f| Secret::from_file(f, &repos)).transpose()
    }

    fn note(&self) -> anyhow::Result<()> {
        if self.known() {
            return Ok(());
        }
        if let (Some(file), Some(old)) = (&self.previous, read_path(&self.mark))
            && std::fs::read_dir(old.join("backups")).is_ok_and(|mut d| d.next().is_some())
        {
            write_atomic(file, old.to_string_lossy().as_bytes())?;
        }
        write_atomic(&self.mark, self.dir.to_string_lossy().as_bytes())
    }

    /// Opens it, or gives the one already open if it is still there. If it existed and is gone,
    /// its drive is probably not connected: creating another in its place would hide the problem.
    pub fn get(&self) -> anyhow::Result<Arc<Repo>> {
        let mut open = self.open.lock().unwrap();
        let format = std::fs::read(self.dir.join(FORMAT));
        // The contents also tell whether another repository, or another key, took its place.
        if let (Some((before, repo)), Ok(now)) = (&*open, &format)
            && before == now
        {
            return Ok(repo.clone());
        }
        *open = None;
        let at = self.dir.display();
        if !has_repo(&self.dir) {
            ensure!(!self.known(), "The backups are not in {at}: is that drive connected?");
            ensure!(self.key_file.is_none(), "There is no encrypted repository in {at} yet: create it in \"Backups\"");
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
        *open = Some((format.or_else(|_| std::fs::read(self.dir.join(FORMAT)))?, repo.clone()));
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
        let e = match self.get() {
            Ok(repo) => return (if repo.encrypted() { "ready" } else { "plain" }, None),
            Err(e) => e,
        };
        if has_repo(&self.dir) {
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

    pub fn free(&self) -> Option<u64> {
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
        let at = self.dir.display();
        if has_repo(&self.dir) {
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

    pub fn open_previous(&self) -> anyhow::Result<Repo> {
        let dir = self.previous().context("There is no previous repository")?;
        Repo::open_existing(&dir, None).or_else(|e| match self.secret()? {
            Some(s) => Repo::open_existing(&dir, Some(&s)),
            None => Err(e),
        })
    }

    pub fn forget_previous(&self) -> anyhow::Result<()> {
        match &self.previous {
            Some(f) if f.exists() => Ok(std::fs::remove_file(f)?),
            _ => Ok(()),
        }
    }
}
