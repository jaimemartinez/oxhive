//! The keys of the encrypted disks of this node: which disk needs one, and where it comes from.
//! What they are and how they are kept is in `oxhive-keys` and in `docs/ENCRYPTION.md`.

use super::storage::{PATIENCE, Site, aside, open_disk};
use super::vault::{OFFER, Offer, same_drive};
use super::*;
use oxhive_backup::hex;
use oxhive_keys::{By, Closed, Confirmed, Cost, DiskKey, How, Place, RecoveryKey, Ring, Secret, Tag, With, tag};
use oxhive_node::client::ask_to;
use oxhive_node::proto::SealAsk;
use std::fs::File;
use zeroize::Zeroizing;

/// What the data folder is called among the locations. No other can be: theirs are random.
const HERE: &str = "data";
const NEVER: &str = "Nobody has said yet how this node opens encrypted disks after a restart: say it first, in the settings of encryption";
const SEALER: &str = "the service that uses the TPM (oxhive-seal)";
/// The TPM may be busy, or slow.
const SEAL_LIMIT: Duration = Duration::from_secs(130);
const RETRIES: [u64; 5] = [2, 5, 15, 30, 60];
/// How often it is seen whether a location that was away has come back.
const BEHIND: Duration = Duration::from_secs(300);

enum State {
    Never,
    /// Waiting for somebody, or because of something that failed.
    Closed(Closed, Option<String>),
    Open(Ring),
    /// They are there and cannot be read: nobody may make others.
    Lost(String),
}

/// How a person wants this node to open its disks.
#[derive(Deserialize)]
#[serde(tag = "by", rename_all = "lowercase", deny_unknown_fields)]
pub enum Opens {
    Tpm {},
    Passphrase { passphrase: String },
    /// A new file, which is made here.
    File { path: PathBuf },
}

pub(super) struct Keys {
    dir: PathBuf,
    state: RwLock<State>,
    /// Held by whoever changes them, even if nobody waits for it any more.
    turn: Arc<tokio::sync::Mutex<()>>,
    offer: Mutex<Option<Offer>>,
    sealer: RwLock<PathBuf>,
    /// Told each time that they are opened.
    opened: tokio::sync::Notify,
}

fn unseal(sealer: &Path, blob: &str) -> anyhow::Result<Zeroizing<Vec<u8>>> {
    let key: Zeroizing<String> = ask_to::<String>(SEALER, sealer, &SealAsk::Open { blob: blob.into() }, SEAL_LIMIT)?.into();
    let digit = |b: &u8| (*b as char).to_digit(16).map(|d| d as u8);
    let pairs = key.as_bytes().chunks(2).map(|p| Some(digit(&p[0])? << 4 | digit(p.get(1)?)?));
    Ok(Zeroizing::new(pairs.collect::<Option<_>>().context("what was unsealed is not a key")?))
}

impl Opens {
    fn how<T>(&self, sealer: &Path, f: impl FnOnce(How) -> anyhow::Result<T>) -> anyhow::Result<T> {
        match self {
            Self::Tpm {} => f(How::Sealed(&|key| Ok(ask_to(SEALER, sealer, &SealAsk::Seal { key: hex(key) }, SEAL_LIMIT)?))),
            Self::Passphrase { passphrase } => match Secret::parse(passphrase)? {
                Secret::Recovery(_) => anyhow::bail!("That is a recovery key: write a passphrase of your own"),
                p => f(How::Passphrase(&p, if cfg!(test) { Cost { memory_kib: 64, passes: 1 } } else { Cost::default() })),
            },
            Self::File { path } => f(How::File(path)),
        }
    }
}

fn plain(e: anyhow::Error) -> Error {
    Error::conflict(storage::capital(&format!("{e:#}")))
}

fn busy() -> Error {
    Error::conflict("The keys of the encrypted disks are being changed, and a storage location does not answer")
}

impl Keys {
    /// Never a reason not to start: what is not encrypted has nothing to do with them.
    pub(super) fn load(data: &Path) -> Arc<Self> {
        let dir = data.join("keys");
        let state = match oxhive_keys::look(&dir) {
            Ok(None) => State::Never,
            Ok(Some(c)) => State::Closed(c, None),
            Err(e) => State::Lost(format!("{e:#}")),
        };
        if let State::Lost(e) = &state {
            eprintln!("Warning: the keys of the encrypted disks cannot be read: {e}");
        }
        let sealer = RwLock::new("/run/oxhive-seal/vm.sock".into());
        Arc::new(Self { dir, state: RwLock::new(state), turn: Default::default(), offer: Mutex::default(), sealer, opened: Default::default() })
    }

    /// With the keys open, and for no longer than it takes: nothing in it may touch a drive.
    pub(super) fn with<T>(&self, f: impl FnOnce(&Ring) -> anyhow::Result<T>) -> Result<T> {
        match &*self.state.read().unwrap() {
            State::Open(r) => f(r).map_err(plain),
            State::Never => Err(Error::conflict(NEVER)),
            State::Closed(_, None) => Err(Error::conflict("The keys of the encrypted disks of this node are closed: open them first, in the settings of encryption")),
            State::Closed(_, Some(why)) | State::Lost(why) => Err(Error::conflict(format!("The keys of the encrypted disks of this node cannot be opened: {why}"))),
        }
    }

    fn is_closed(&self) -> bool {
        matches!(&*self.state.read().unwrap(), State::Closed(..))
    }

    /// Whoever changes them does it away from here: it may wait for a drive that never answers.
    async fn alone<T: Send + 'static>(self: &Arc<Self>, limit: Duration, f: impl FnOnce(&Self) -> anyhow::Result<T> + Send + 'static) -> Result<T> {
        let turn = tokio::time::timeout(PATIENCE, self.turn.clone().lock_owned()).await.map_err(|_| busy())?;
        let this = self.clone();
        let done = aside(limit, move || {
            let _turn = turn;
            f(&this)
        });
        done.await.ok_or_else(busy)?.map_err(plain)
    }

    /// Changes them on a copy, so that whoever is starting machines goes on.
    async fn change<T: Send + 'static>(self: &Arc<Self>, limit: Duration, f: impl FnOnce(&mut Ring) -> anyhow::Result<T> + Send + 'static) -> Result<T> {
        self.with(|_| Ok(()))?;
        self.alone(limit, move |this| {
            let mut ring = this.with(|r| Ok(r.clone())).map_err(|e| anyhow::anyhow!(e.message))?;
            let done = f(&mut ring);
            // Also if it failed: it knows what it wrote.
            *this.state.write().unwrap() = State::Open(ring);
            done
        }).await
    }

    /// Without `secret`, as the node does it by itself.
    async fn open(self: &Arc<Self>, secret: Option<String>) -> Result<()> {
        self.alone(SEAL_LIMIT, move |this| {
            let closed = match &*this.state.read().unwrap() {
                State::Closed(c, _) => c.clone(),
                State::Open(_) => return Ok(()),
                State::Never => anyhow::bail!(NEVER),
                State::Lost(why) => anyhow::bail!("the keys of this node cannot be read: {why}"),
            };
            let (sealer, alone) = (this.sealer.read().unwrap().clone(), secret.is_none());
            let opened = match (secret, closed.by()) {
                (Some(s), _) => closed.open(With::Secret(&Secret::parse(&s)?)),
                (None, By::Sealed) => closed.open(With::Sealed(&|blob| unseal(&sealer, blob))),
                (None, By::File) => closed.open(With::File),
                (None, By::Passphrase) => return Ok(()),
            };
            // If a person was wrong, why the node cannot do it alone is still the same.
            let state = match opened {
                Ok(r) => State::Open(r),
                Err(e) => {
                    if let State::Closed(_, why) = &mut *this.state.write().unwrap()
                        && alone
                    {
                        *why = Some(format!("{e:#}"));
                    }
                    return Err(e);
                }
            };
            *this.state.write().unwrap() = state;
            this.opened.notify_waiters();
            Ok(())
        }).await
    }

    /// The recovery key that somebody was shown and has typed back.
    fn confirmed(&self, by: &str, typed: &str) -> Result<Confirmed> {
        let offer = self.offer.lock().unwrap();
        let Some(o) = offer.as_ref().filter(|o| o.by == by && o.at.elapsed() < OFFER) else {
            return Err(Error::conflict("That recovery key is no longer valid: start again to get another one"));
        };
        o.key.confirm(typed).map_err(|e| Error::bad(format!("{e:#}")))
    }
}

impl Site {
    /// By which its keys are known, wherever it is mounted.
    fn key_name(&self) -> String {
        self.name().map_or(HERE.into(), |_| self.mark().into())
    }
}

/// What the header of a disk says, if it is encrypted. Blocks.
pub(super) fn head(disk: &Path) -> std::io::Result<Option<tag::Head>> {
    use std::io::Read;
    let mut b = vec![];
    File::open(disk)?.take(36).read_to_end(&mut b)?;
    if b.len() < 36 || !b.starts_with(b"QFI\xfb") || b[32..] == [0; 4] {
        return Ok(None);
    }
    tag::read(disk).map(Some).map_err(|e| std::io::Error::other(format!("{e:#}")))
}

impl Manager {
    /// The key of a disk, for whoever is going to open it. None if it is not encrypted.
    pub(super) fn key_of(&self, number: usize, head: Option<tag::Head>) -> Result<Option<qemu::Lock>> {
        let Some(head) = head else { return Ok(None) };
        let tag = head.tag.filter(|_| head.luks).ok_or_else(|| Error::conflict(format!("Disk {number} is encrypted, but not by Oxhive: nothing here has its key")))?;
        self.keys.with(|r| r.disk(&tag)).map(|k| Some(qemu::Lock::new(k))).map_err(|e| Error { message: format!("Disk {number} is encrypted. {}", e.message), ..e })
    }

    /// Before it is used: whoever can write in its location could have put another one there.
    pub(super) fn check_encrypted(&self, number: usize, disk: &Disk, drive: &qemu::Drive) -> Result<()> {
        match (disk.encrypted, drive.key.is_some()) {
            (true, false) => Err(Error::conflict(format!("Disk {number} should be encrypted, and the one that is there is not. Somebody has changed it, so it is not used: {}", drive.path.display()))),
            (false, true) => Err(Error::conflict(format!("Disk {number} is encrypted, and this machine does not say so. Somebody has changed it, so it is not used: {}", drive.path.display()))),
            _ => Ok(()),
        }
    }

    /// A key for a new disk there. Its location has what opens it before the disk exists.
    pub(super) async fn new_key(self: &Arc<Self>, location: Option<&str>) -> Result<(DiskKey, Tag)> {
        let site = self.ready(location).await?;
        if site.is_replicated() {
            return Err(site.no_keys());
        }
        let file = self.keys.with(|r| Ok(r.key_file().map(Path::to_path_buf)))?;
        if let Some(f) = file {
            let root = site.root().to_path_buf();
            let together = !site.is_pool() && aside(PATIENCE, move || same_drive(&f, &root)).await.unwrap_or(true);
            if together {
                return Err(Error::conflict(format!("The file that opens the disks of this node is in the same drive as {}: whoever took it would have both, so encrypting there protects from nothing", site.words())));
            }
        }
        let name = site.key_name();
        self.prepare(&site).await?;
        self.keys.with(|r| r.new_disk(&name))
    }

    /// The copy of an encrypted disk that is now in another location: its key is wrapped for that one, and so the drive and
    /// the recovery key are enough there too.
    pub(super) async fn tag_again(self: &Arc<Self>, number: usize, file: &Path, location: Option<&str>) -> Result<()> {
        let key = self.drive(number, file.into()).await?.key.context("the copy is not encrypted")?;
        let site = self.ready(location).await?;
        self.prepare(&site).await?;
        let (tag, file) = (self.keys.with(|r| r.tag_for(&site.key_name(), &key))?, file.to_path_buf());
        Ok(aside(PATIENCE, move || tag::replace(&open_disk(&file, true)?, &tag)).await.context("the storage location does not answer")??)
    }

    /// What opens the disks of a location is there, and with the last recovery key.
    async fn prepare(self: &Arc<Self>, site: &Arc<Site>) -> Result<()> {
        let name = site.key_name();
        let volume = self.key_volume(site).await?;
        let folder = if site.name().is_some() { site.disks().join(self.storage.server_id()) } else { self.keys.dir.clone() };
        self.keys.change(PATIENCE * 2, move |r| r.prepare(&name, if let Some(v) = &volume { Place::Volume(v) } else { Place::Folder(&folder) })).await
    }

    /// The locations that still have the recovery key of before.
    fn behind(&self) -> Vec<Arc<Site>> {
        let names: Vec<String> = self.keys.with(|r| Ok(r.behind().into_iter().map(String::from).collect())).unwrap_or_default();
        if names.is_empty() { vec![] } else { self.storage.sites().into_iter().filter(|s| names.contains(&s.key_name())).collect() }
    }

    async fn catch_up(self: &Arc<Self>) {
        for site in self.behind() {
            if let Ok(site) = self.ready(site.name()).await {
                let _ = self.prepare(&site).await;
            }
        }
    }

    // ---- What a person decides ----

    pub fn use_sealer(&self, socket: PathBuf) {
        *self.keys.sealer.write().unwrap() = socket;
    }

    pub async fn encryption(self: &Arc<Self>) -> Result<Value> {
        let sealer = self.keys.sealer.read().unwrap().clone();
        let tpm = aside(PATIENCE, move || ask_to::<()>(SEALER, &sealer, &SealAsk::Ready {}, PATIENCE)).await;
        let tpm = match tpm {
            Some(Ok(())) => Value::Null,
            Some(Err(e)) => json!(storage::capital(&e.to_string())),
            None => json!(format!("{} does not answer", storage::capital(SEALER))),
        };
        let mut v = json!({ "no_tpm": tpm, "machines": self.entries().iter().map(|e| e.vm()).filter(|v| v.encrypted() == Some(true)).map(|v| v.id).collect::<Vec<_>>() });
        // What is written there in the open undoes all this.
        let places = [("first", Some(self.first.clone())), ("second", self.second_place())];
        v["open_backups"] = places.iter().filter(|(_, p)| p.as_ref().is_some_and(|p| !p.encrypted())).map(|(n, _)| *n).collect();
        v["open_copies"] = self.open_copies().into_iter().map(|(id, location, file)| json!({ "machine": id, "location": location, "file": file })).collect();
        let behind: Vec<_> = self.behind().iter().map(|s| s.name().map(String::from)).collect();
        match &*self.keys.state.read().unwrap() {
            State::Never => v["state"] = json!("never"),
            State::Closed(c, why) => (v["state"], v["by"], v["why"]) = (json!("closed"), named(c.by()), json!(why)),
            State::Lost(why) => (v["state"], v["why"]) = (json!("lost"), json!(why)),
            State::Open(r) => {
                (v["state"], v["by"], v["tried"]) = (json!("open"), named(r.by()), json!(r.tried()));
                (v["file"], v["behind"]) = (json!(r.key_file()), json!(behind));
            }
        }
        Ok(v)
    }

    /// Shows a recovery key, only this time and only to `by`. Nothing changes yet.
    pub fn offer_recovery(&self, by: String) -> Result<String> {
        if !matches!(&*self.keys.state.read().unwrap(), State::Never) {
            self.keys.with(|_| Ok(()))?;
        }
        let key = RecoveryKey::generate()?;
        let text = key.reveal().to_string();
        *self.keys.offer.lock().unwrap() = Some(Offer { by, at: Instant::now(), key });
        Ok(text)
    }

    /// The first time.
    pub async fn begin_encryption(self: &Arc<Self>, by: &str, typed: &str, opens: Opens) -> Result<()> {
        if !cfg!(target_os = "linux") {
            return Err(Error::bad("Encrypted disks can only be used on Linux"));
        }
        let confirmed = self.keys.confirmed(by, typed)?;
        self.keys.alone(SEAL_LIMIT, move |this| {
            anyhow::ensure!(matches!(&*this.state.read().unwrap(), State::Never), "this node already has keys");
            match std::fs::create_dir(&this.dir) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
            #[cfg(unix)]
            std::fs::set_permissions(&this.dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
            let sealer = this.sealer.read().unwrap().clone();
            let ring = opens.how(&sealer, |how| Ring::create(&this.dir, how, &confirmed, crate::tasks::now()))?;
            *this.state.write().unwrap() = State::Open(ring);
            *this.offer.lock().unwrap() = None;
            Ok(())
        }).await
    }

    /// With the passphrase or with the recovery key.
    pub async fn open_encryption(self: &Arc<Self>, secret: String) -> Result<()> {
        self.keys.open(Some(secret)).await
    }

    pub async fn change_opening(self: &Arc<Self>, opens: Opens) -> Result<()> {
        let sealer = self.keys.sealer.read().unwrap().clone();
        let before = self.keys.change(SEAL_LIMIT, move |r| opens.how(&sealer, |how| r.change(how))).await?;
        // It opens nothing any more.
        if let Some(f) = before {
            aside(PATIENCE, move || drop(std::fs::remove_file(f))).await;
        }
        Ok(())
    }

    /// To know that the paper is the right one, before it is needed.
    pub async fn try_recovery(self: &Arc<Self>, typed: String) -> Result<()> {
        self.keys.change(PATIENCE, move |r| r.try_recovery(&Secret::parse(&typed)?, crate::tasks::now())).await
    }

    pub async fn renew_recovery(self: &Arc<Self>, by: &str, typed: &str) -> Result<()> {
        let confirmed = self.keys.confirmed(by, typed)?;
        self.keys.change(PATIENCE, move |r| r.renew_recovery(&confirmed, crate::tasks::now())).await?;
        *self.keys.offer.lock().unwrap() = None;
        self.catch_up().await;
        Ok(())
    }

    /// The keys of the disks that other servers left in a location, with the recovery key of theirs.
    /// From then on their images can be imported here. There, nothing changes.
    pub async fn learn_keys(self: &Arc<Self>, location: &str, typed: String) -> Result<usize> {
        let Secret::Recovery(recovery) = Secret::parse(&typed).map_err(plain)? else {
            return Err(Error::bad("Write the recovery key of the node that encrypted them: it starts with oxhive-recovery"));
        };
        self.keys.with(|_| Ok(()))?;
        let site = self.ready(Some(location)).await?;
        if site.is_replicated() {
            return Err(site.no_keys());
        }
        let volumes = self.volumes_with_keys(&site).await?;
        let (root, own) = (site.disks(), self.storage.server_id().to_string());
        self.keys.change(PATIENCE * 2, move |r| {
            let mut folders = vec![];
            if volumes.is_empty() {
                for f in std::fs::read_dir(&root)? {
                    let f = f?;
                    if f.file_name() != own.as_str() && f.path().join("keys.json").exists() {
                        folders.push(f.path());
                    }
                }
            }
            let places = volumes.iter().map(Place::Volume).chain(folders.iter().map(|f| Place::Folder(f)));
            let (mut known, mut wrong) = (0, None);
            for p in places {
                match r.learn(p, &recovery) {
                    Ok(n) => known += n,
                    Err(e) => wrong = Some(e),
                }
            }
            match wrong {
                Some(e) if known == 0 => Err(e),
                _ => {
                    anyhow::ensure!(known > 0, "no other node encrypted anything there");
                    Ok(known)
                }
            }
        }).await
    }

    // ---- By itself ----

    /// Opens them as soon as it can. The TPM or the drive with the file may come later than this.
    pub async fn keep_keys(self: Arc<Self>) {
        let mut waits = RETRIES.into_iter();
        let mut wait = 0;
        while self.keys.is_closed() {
            match self.keys.open(None).await {
                Err(e) if wait == 0 => eprintln!("Warning: the keys of the encrypted disks were not opened, and it is tried again: {}", e.message),
                _ => {}
            }
            if !self.keys.is_closed() {
                break;
            }
            wait = waits.next().unwrap_or(wait);
            let _ = tokio::time::timeout(Duration::from_secs(wait), self.keys.opened.notified()).await;
        }
        loop {
            self.catch_up().await;
            tokio::time::sleep(BEHIND).await;
        }
    }

    pub(super) fn keys_closed_for(&self, id: u32) -> bool {
        self.keys.is_closed() && self.entry(id).is_ok_and(|e| e.vm().encrypted() == Some(true))
    }

    /// Before starting a machine by itself: until its disks can be opened, or nobody wants it any more.
    pub(super) async fn wait_for_keys(&self, id: u32, wanted: impl Fn() -> bool) {
        while self.keys_closed_for(id) && wanted() {
            let _ = tokio::time::timeout(Duration::from_secs(1), self.keys.opened.notified()).await;
        }
    }

    /// Where a pool of volumes has them.
    async fn key_volume(&self, site: &Arc<Site>) -> Result<Option<File>> {
        let Some(path) = self.volume_for_keys(site).await? else { return Ok(None) };
        let open = aside(PATIENCE, move || open_disk(&path, true)).await.context("the storage location does not answer")?;
        Ok(Some(open?))
    }
}

fn named(by: By) -> Value {
    json!(match by { By::Sealed => "tpm", By::Passphrase => "passphrase", By::File => "file" })
}

#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests;
