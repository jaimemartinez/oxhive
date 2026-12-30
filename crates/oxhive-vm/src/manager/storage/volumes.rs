//! Locations made of volumes: LVM thin pools and ZFS datasets, through `oxhive-volumes`.
//!
//! A volume holds the same qcow2 image as a file, so snapshots, copies and moves do not change,
//! and the node never finds partitions or groups that a guest wrote at the start of a device.
//! What changes is that somebody else creates and deletes it, and that it does not grow by
//! itself: it is made with room for everything that the image could need, which takes up nothing.

use super::*;
use oxhive_volumes::client;
use oxhive_volumes::proto::{Ask, Fault, MIB, Pool, State, Volume, Why, server_of};
use std::io;

/// How the name of the volume for the keys ends. Those of disks have a number in the middle.
const KEYS: &str = "-keys";
const CHANGE: Duration = Duration::from_secs(120);
/// How old the free space may be for those who ask all the time.
const RECENT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(super) struct Socket(Arc<RwLock<PathBuf>>);

impl Default for Socket {
    fn default() -> Self {
        Self(Arc::new(RwLock::new(oxhive_volumes::proto::SOCKET.into())))
    }
}

/// What a location needs to use volumes.
pub(super) struct Access {
    socket: Socket,
    recent: Mutex<Option<(Instant, u64)>>,
}

impl Access {
    pub(super) fn new(socket: &Socket) -> Self {
        Self { socket: socket.clone(), recent: Default::default() }
    }
}

/// By its name: the files of disks end in `.qcow2`.
pub fn is_volume(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| server_of(n).is_some())
}

/// QEMU does not guess it when the options are given one by one.
pub(crate) fn driver_of(path: &Path) -> &'static str {
    if is_volume(path) { "host_device" } else { "file" }
}

/// What an image of this size can take up without snapshots. QEMU allocates from the start, so
/// the end stays empty: there the node could look for marks of its own.
pub(super) fn room(bytes: u64) -> u64 {
    (bytes + bytes / 2048 + 64 * MIB).next_multiple_of(4 * MIB)
}

/// Before the size of a disk changes to `size_gib`.
pub(in crate::manager) fn note_widest(d: &mut Disk, size_gib: u64) {
    if let Some(p) = &mut d.place {
        p.widest = Some(d.size_gib.max(p.widest.unwrap_or(0))).filter(|w| *w > size_gib);
    }
}

async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(socket: &Socket, question: Ask, limit: Duration) -> std::result::Result<T, Fault> {
    let socket = socket.0.read().unwrap().clone();
    let answer = aside(limit + Duration::from_secs(1), move || client::ask(&socket, &question, limit)).await;
    answer.unwrap_or_else(|| Err(Fault::new(Why::Absent, "the volumes module (oxhive-volumes) does not answer")))
}

fn refused(e: Fault) -> Error {
    Error::conflict(capital(&e.message))
}

fn as_io(e: Fault) -> io::Error {
    io::Error::new(if e.why == Why::Missing { io::ErrorKind::NotFound } else { io::ErrorKind::Other }, e.message)
}

impl Site {
    /// Where a disk of this location is, from what its machine says.
    pub(in crate::manager) fn file(&self, file: &str) -> PathBuf {
        let folder = if self.spec.pool.is_some() || self.spec.replicated.is_some() { self.spec.path.clone() } else { self.spec.path.join(FOLDER) };
        folder.join(file.split('/').collect::<PathBuf>())
    }

    /// The pool and the volume, unless it is a file.
    fn volume(&self, file: &Path) -> Option<(String, String)> {
        Some((self.spec.pool.as_ref()?.name.clone(), file.file_name()?.to_str()?.into()))
    }

    /// Blocks, but not for ever.
    pub(super) fn look_at_pool(&self, pool: &Pool, server: &str, files: &[PathBuf]) -> anyhow::Result<Space> {
        let socket = self.volumes.socket.0.read().unwrap().clone();
        let s: State = client::ask(&socket, &Ask::Look { pool: pool.name.clone(), server: server.into() }, PATIENCE - Duration::from_secs(1))
            .map_err(|e| anyhow::anyhow!("{} is not available: {e}", self.words()))?;
        if s.id != self.spec.id || s.folder != self.spec.path {
            *self.lock.lock().unwrap() = None;
            anyhow::bail!("{} is not available: {} is now another pool", self.words(), pool.of);
        }
        let mut lock = self.lock.lock().unwrap();
        if lock.is_none() {
            let file = File::open(&s.lock).with_context(|| format!("cannot open {}", s.lock.display()))?;
            if file.try_lock().is_err() {
                anyhow::bail!("{} is in use by another Oxhive with a copy of this data folder: both would write to the same disks", self.words());
            }
            *lock = Some(file);
        }
        drop(lock);
        *self.volumes.recent.lock().unwrap() = Some((Instant::now(), s.free));
        let used = |f: &PathBuf| s.volumes.iter().find(|v| f.file_name().is_some_and(|n| n == v.name.as_str())).map(|v| v.used);
        Ok(Space { free: s.free, total: s.total, files: files.iter().map(used).collect(), notes: s.warnings, volumes: s.volumes, several: None, left: None })
    }

    /// Asking a pool starts a program: too much for every step of a copy.
    pub(super) fn recent_free(&self) -> Option<u64> {
        self.volumes.recent.lock().unwrap().filter(|(at, _)| at.elapsed() < RECENT).map(|(_, free)| free)
    }

    /// Makes sure that the file can be opened. Volumes are closed to us since the node started.
    pub(super) async fn open(&self, file: &Path) -> io::Result<()> {
        let Some((pool, volume)) = self.volume(file) else { return Ok(()) };
        ask::<PathBuf>(&self.volumes.socket, Ask::Open { pool, volume }, CHANGE).await.map(drop).map_err(as_io)
    }

    /// Nothing if there is no answer.
    pub(super) async fn remove(&self, file: PathBuf, empty: When) -> Option<io::Result<()>> {
        if let Some(id) = file.file_name().and_then(|n| n.to_str()).and_then(oxhive_store::api::Disk::parse) {
            return self.remove_replicated(id).await;
        }
        let Some((pool, volume)) = self.volume(&file) else {
            return aside(PATIENCE * 6, move || discard(&file, empty)).await;
        };
        match ask::<()>(&self.volumes.socket, Ask::Delete { pool, volume }, CHANGE).await {
            Err(e) if e.why == Why::Absent => None,
            done => Some(done.map_err(as_io)),
        }
    }

    async fn grow(&self, file: &Path, size: u64) -> Result<()> {
        let Some((pool, volume)) = self.volume(file) else { return Ok(()) };
        ask(&self.volumes.socket, Ask::Grow { pool, volume, size: size.next_multiple_of(MIB) }, CHANGE).await.map_err(refused)
    }
}

impl Manager {
    /// Before anything starts.
    pub fn use_volumes(&self, socket: PathBuf) {
        *self.storage.socket.0.write().unwrap() = socket;
    }

    /// The pools that the administrator of the node allows, and the location that uses each one.
    pub async fn pools(&self) -> Result<Vec<Value>> {
        let all = match ask::<Vec<Pool>>(&self.storage.socket, Ask::Pools {}, PATIENCE).await {
            Err(e) if e.why == Why::Absent => vec![],
            all => all.map_err(refused)?,
        };
        let sites = self.storage.sites();
        let used = |p: &Pool| sites.iter().find(|s| s.spec.pool.as_ref().is_some_and(|x| x.name == p.name)).and_then(|s| s.name().map(String::from));
        Ok(all.iter().map(|p| json!({ "name": p.name, "kind": p.kind, "of": p.of, "location": used(p) })).collect())
    }

    pub async fn add_pool(&self, name: &str, pool: &str) -> Result<()> {
        check_name(name)?;
        let _one = self.create.lock().await;
        let sites = self.storage.sites();
        if sites.iter().any(|s| s.spec.name.eq_ignore_ascii_case(name)) {
            return Err(Error::conflict(format!("There is already a location called {name}")));
        }
        let all: Vec<Pool> = ask(&self.storage.socket, Ask::Pools {}, PATIENCE).await.map_err(refused)?;
        let found = all.into_iter().find(|p| p.name == pool).ok_or_else(|| Error::bad("That pool is not among those that the administrator of the node allows"))?;
        let look = Ask::Look { pool: found.name.clone(), server: self.storage.server.clone() };
        let s: State = ask(&self.storage.socket, look, PATIENCE).await.map_err(refused)?;
        if let Some(s) = sites.iter().find(|x| x.spec.id == s.id || x.spec.path == s.folder) {
            return Err(Error::conflict(format!("That pool is already location {}", s.spec.name)));
        }
        self.keep_location(Spec { name: name.into(), path: s.folder, id: s.id, pool: Some(found), safe_writes: Default::default(), safely: None, replicated: None }).await
    }

    pub(super) async fn allot_volume(self: &Arc<Self>, site: &Arc<Site>, index: usize, name: &str, size_gib: u64) -> Result<NewFile> {
        let name: String = name.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).take(20).collect();
        let volume = format!("{}{}-{}{index}-{}", oxhive_volumes::proto::PREFIX, self.storage.server, if name.is_empty() { "disk" } else { &name }, crate::auth::random_hex(6)?);
        let (path, place) = (site.file(&volume), Place { location: site.spec.name.clone(), file: volume, ..Default::default() });
        // Written down first: if we die before it is created, there is nothing to delete.
        let held = self.hold(vec![Self::spot(0, index, &Some(place.clone()), false)])?;
        let Some((pool, volume)) = site.volume(&path) else { return Err(Error::bad("That location has no volumes")) };
        ask::<PathBuf>(&site.volumes.socket, Ask::Create { pool, volume, size: room(size_gib << 30) }, CHANGE).await.map_err(refused)?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// Where a pool keeps the keys of its disks, wrapped: files it has none. Made if it is not there.
    pub(in crate::manager) async fn volume_for_keys(&self, site: &Arc<Site>) -> Result<Option<PathBuf>> {
        let path = site.file(&format!("{}{}{KEYS}", oxhive_volumes::proto::PREFIX, self.storage.server));
        let Some((pool, volume)) = site.volume(&path) else { return Ok(None) };
        let there = site.probe(&self.storage.server, vec![]).await?.volumes.iter().any(|v| v.name == volume);
        if there {
            site.open(&path).await?;
        } else {
            ask::<PathBuf>(&site.volumes.socket, Ask::Create { pool, volume, size: oxhive_keys::place::VOLUME }, CHANGE).await.map_err(refused)?;
        }
        Ok(Some(path))
    }

    /// Those that others left in a pool.
    pub(in crate::manager) async fn volumes_with_keys(&self, site: &Arc<Site>) -> Result<Vec<File>> {
        if !site.is_pool() {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for v in site.probe(&self.storage.server, vec![]).await?.volumes {
            if v.name.ends_with(KEYS) && server_of(&v.name).is_some_and(|s| s != self.storage.server) {
                let path = site.file(&v.name);
                site.open(&path).await?;
                out.push(aside(PATIENCE, move || super::open_disk(&path, false)).await.context("the storage location does not answer")??);
            }
        }
        Ok(out)
    }

    /// Makes the volume of a disk large enough for its snapshots and `more` of them. Each one may
    /// end up keeping a whole copy. Files grow by themselves.
    pub(in crate::manager) async fn widen(&self, e: &Entry, vm: &Vm, index: usize, more: u64) -> Result<()> {
        let path = self.disk_file(vm, index)?;
        if !is_volume(&path) {
            return Ok(());
        }
        let snapshots = match e.runtime() {
            Some(_) => e.block_devices(vm.disks.len()).await?.remove(index).snapshots,
            None => self.disk_snapshots(&path).await?,
        };
        let d = &vm.disks[index];
        let largest = d.size_gib.max(d.place.as_ref().and_then(|p| p.widest).unwrap_or(0));
        self.storage.site_of(&path).grow(&path, room(largest << 30) * (snapshots.len() as u64 + 1 + more)).await
    }

    /// The same for a volume that will get the first `len` bytes of another disk, which may be
    /// more than one copy. Returns what has to be noted down of it.
    pub(in crate::manager) async fn make_room(&self, vm: &Vm, index: usize, target: &Path, len: u64) -> Result<Option<u64>> {
        if !is_volume(target) {
            return Ok(None);
        }
        let one = room(vm.disks[index].size_gib << 30);
        self.storage.site_of(target).grow(target, len + one).await?;
        Ok((len > one).then(|| len.div_ceil(1 << 30)))
    }

    /// What a disk would take up elsewhere.
    pub(in crate::manager) async fn stored(&self, file: &Path) -> Result<u64> {
        if is_replicated(file) {
            let start = Instant::now();
            loop {
                let seen = self.storage.site_of(file).probe(&self.storage.server, vec![file.into()]).await?;
                let stored = seen.files[0].context("the disk is missing")?;
                if stored > 0 {
                    return Ok(stored);
                }
                // Not known, which is common just after opening it. Whoever asks is going to need the room.
                if start.elapsed() > PATIENCE {
                    return Err(Error::conflict("It is not known how much this disk takes up, because no node with all of it has said so lately: try again in a moment"));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        if !is_volume(file) {
            let file = file.to_path_buf();
            return Ok(aside(PATIENCE, move || allocated(&file)).await.context("the storage location does not answer")??);
        }
        let seen = self.storage.site_of(file).probe(&self.storage.server, vec![]).await?;
        let found = seen.volumes.iter().find(|v| file.file_name().is_some_and(|n| n == v.name.as_str()));
        Ok(found.map(|v| v.data).context("the volume is missing")?)
    }

    /// Up to where there is something in the file of a disk that nobody is using.
    pub(in crate::manager) async fn length(&self, number: usize, file: &Path) -> Result<u64> {
        if !is_fixed(file) {
            let file = file.to_path_buf();
            return Ok(aside(PATIENCE, move || std::fs::metadata(file)).await.context("the storage location does not answer")??.len());
        }
        let drive = self.drive(number, file.into()).await?;
        let (keys, args) = qemu::args_of(&drive, ["check".as_ref(), "--output=json".as_ref(), "-f".as_ref(), "qcow2".as_ref(), file.as_os_str()])?;
        let args = qemu::image_args(args);
        let mut cmd = Program::new(&self.tools.img, self.tools.confine, reach::image_tool(&self.tools.templates, &args).await?.0);
        qemu::img_args(&mut cmd, &keys, args)?;
        cmd.kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(600), cmd.output()).await.context("the disk takes too long to check")??;
        // 3 is space that nobody uses, as a machine that was cut short leaves.
        let end = serde_json::from_slice::<Value>(&out.stdout).ok().filter(|_| matches!(out.status.code(), Some(0 | 3))).and_then(|v| v["image-end-offset"].as_u64());
        Ok(end.with_context(|| format!("the disk is damaged: {}", String::from_utf8_lossy(&out.stderr).trim()))?)
    }

    // ---- Volumes of nobody ----

    pub(super) fn is_wanted(&self, spot: &Spot) -> bool {
        self.storage.leftovers.lock().unwrap().iter().any(|(s, _)| s == spot)
            || self.entries().iter().map(|e| e.vm()).chain(self.arriving()).any(|v| Self::spots_of(&v).any(|s| s == *spot))
    }

    /// Volumes that no machine here has. They may be all that is left of one, so a person decides.
    pub(super) fn unused(&self, site: &Site, volumes: &[Volume]) -> Vec<Value> {
        let spot = |v: &Volume| Spot { location: Some(site.spec.name.clone()), file: v.name.clone() };
        volumes.iter().filter(|v| !self.is_wanted(&spot(v)) && !(server_of(&v.name).is_some() && v.name.ends_with(KEYS)))
            .map(|v| json!({ "name": v.name, "stored": v.used, "created": Some(v.created).filter(|c| *c > 0), "ours": server_of(&v.name) == Some(&self.storage.server) }))
            .collect()
    }

    /// Deletes one of those, unless a disk is made from it.
    pub async fn delete_unused(self: &Arc<Self>, location: &str, volume: &str) -> Result<()> {
        let site = self.storage.site(Some(location)).map_err(|e| Error::not_found(e.message))?;
        let spot = Spot { location: Some(location.into()), file: volume.into() };
        let seen = site.probe(&self.storage.server, vec![]).await.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))?;
        if site.spec.pool.is_none() || !seen.volumes.iter().any(|v| v.name == volume) {
            return Err(Error::not_found("There is no such volume"));
        }
        if volume.ends_with(KEYS) {
            return Err(Error::conflict("That volume has the keys of the encrypted disks of this location: without it, only this node could open them"));
        }
        if server_of(volume) != Some(&self.storage.server) {
            return Err(Error::conflict("That volume belongs to another Oxhive server. If it is no longer in use, delete it with the tools of the system"));
        }
        let _one = self.create.lock().await;
        if let Some(why) = self.unsure_of_disks() {
            return Err(Error::conflict(format!("{why}: it may be this volume")));
        }
        if self.is_wanted(&spot) {
            return Err(Error::conflict("That volume is in use"));
        }
        let target = site.file(volume);
        for e in self.entries() {
            for file in self.disk_files(&e.vm())? {
                let mut file = file;
                for _ in 0..MAX_CHAIN {
                    let unsure = |why: String| Error::conflict(format!("It is not certain that no disk is made from that volume: {why}"));
                    self.storage.site_of(&file).open(&file).await.map_err(|e| unsure(e.to_string()))?;
                    match made_from(&file).await.map_err(|e| unsure(e.message))? {
                        Some(b) if b == target => return Err(Error::conflict("A disk of another machine is made from that volume")),
                        Some(b) => file = b,
                        None => break,
                    }
                }
            }
        }
        drop(self.hold(vec![spot.clone()])?);
        self.clean_leftovers().await;
        if self.is_wanted(&spot) {
            return Err(Error::conflict("The volume could not be deleted yet; the server log says why. It is tried again every minute"));
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests;
