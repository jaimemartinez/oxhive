//! The copy of the configuration of a protected machine that lives next to its disks, so that
//! another node can start it when this one is gone.
//!
//! `LOCATION/oxhive-machines/ID-IDENTITY/EPOCH.json`, one file for each epoch. An epoch belongs to
//! a single node, so nobody ever overwrites what another wrote: the highest one counts, and a node
//! that wakes up late writes in a file that nobody reads any more. It says who has the machine,
//! also once it is no longer protected: a node that lost it finds out here that its own copy of the
//! configuration is old, and gives it up without touching the disks.

use super::failed::Failed;
use super::ha::Record;
use super::luggage::{Brought, Luggage};
use super::storage::{Site, aside, made_from, sync_folder};
use super::*;
use base64::Engine;
use oxhive_store::notes::MAX_NOTE;
use sha2::{Digest, Sha256};

const FOLDER: &str = "oxhive-machines";
/// For a whole look at a location, which may be on a network drive.
pub(super) const LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Copy {
    epoch: u64,
    /// The cluster that gave the epoch. Empty in those of before.
    log: String,
    /// Server id of the only node that writes it.
    owner: String,
    owner_name: String,
    /// Nobody else may start it: it says why.
    withdrawn: Option<String>,
    vm: Option<Vm>,
    /// In the place of `vm` if it has a TPM: a node of an earlier version, which does not look for its state, would start it with an
    /// empty one. For it there is no machine here.
    #[serde(skip_serializing_if = "Option::is_none")]
    with_tpm: Option<Vm>,
    /// Version of the `swtpm` that wrote its state last.
    #[serde(skip_serializing_if = "Option::is_none")]
    swtpm: Option<String>,
    /// Identity of each location by the name that it has at the owner.
    locations: BTreeMap<String, String>,
    /// Number of each network between nodes that it is on, by its name.
    between: BTreeMap<String, String>,
    /// File with its UEFI variables, named after what is in it.
    vars: Option<String>,
    /// Sizes of the UEFI code and variables of the owner.
    uefi: Option<(u64, u64)>,
    /// Who the owner is for the server of each drive of NFS, by the identity of its location.
    drives: BTreeMap<String, String>,
    /// Whoever wrote it also tells the cluster what gives access to it, which is never read from here (`known.rs`).
    tells: bool,
    /// What it has of its own for backups and snapshots (`luggage.rs`). A node of an earlier version does not say it.
    rules: Option<Value>,
    /// As in the record of its owner (`ha.rs`).
    needs_locks: bool,
    /// It runs, and its disks may have lost their locks (`storage/lapse.rs`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unlocked: bool,
    /// Its disks have to be looked at before it starts (`failed.rs`). A node of an earlier version neither says it nor does it.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<Failed>,
}

impl Copy {
    fn read(mut self) -> Self {
        self.vm = self.vm.or(self.with_tpm.take());
        self
    }
}

/// How this node could start a machine.
pub(super) enum Found {
    Here(Arc<Entry>),
    Shared(Box<Reachable>),
}

impl Found {
    /// This node has another processor, and would translate it.
    pub(super) fn is_slow(&self) -> bool {
        let arch = match self {
            Self::Here(e) => e.vm().settings.arch(),
            Self::Shared(r) => r.vm.settings.arch(),
        };
        arch != crate::arm::OWN
    }
}

pub(super) struct Reachable {
    /// With its disks where they are for this node.
    vm: Vm,
    vars: Option<Vec<u8>>,
    copy: Copy,
    /// Digest of the file it was read from.
    file: String,
    site: Arc<Site>,
}

impl Reachable {
    pub(super) fn mark(&self) -> &str {
        self.site.mark()
    }

    pub(super) fn epoch(&self) -> u64 {
        self.copy.epoch
    }
}

/// Whether the server of any of their drives takes both nodes for one. Of one that does not say it, it is not known.
fn is_same_client(ours: &BTreeMap<String, String>, theirs: &BTreeMap<String, String>) -> bool {
    theirs.iter().any(|(mark, who)| ours.get(mark) == Some(who))
}

/// What the nodes of a replicated location keep of a machine, instead of a folder: they have none.
#[derive(Serialize, Deserialize)]
struct Shelved {
    copy: Copy,
    /// As an earlier version wrote them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vars: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    packed: Option<String>,
}

/// The variables are nearly empty, also where their file is as large as the flash memory of the machine.
fn pack(vars: &[u8]) -> anyhow::Result<String> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    z.write_all(vars)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(z.finish()?))
}

fn unpack(text: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let packed = base64::engine::general_purpose::STANDARD.decode(text).ok()?;
    let mut out = vec![];
    // Another node wrote it: it is not believed to be small.
    flate2::read::ZlibDecoder::new(packed.as_slice()).take(qemu::MAX_VARS + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= qemu::MAX_VARS).then_some(out)
}

fn note_of(id: u32, identity: &str) -> String {
    format!("machine-{id}-{identity}")
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
    if text.len().is_multiple_of(2) { digits.collect() } else { None }
}

pub(super) fn folder(site: &Site, id: u32, identity: &str) -> PathBuf {
    site.root().join(FOLDER).join(format!("{id}-{identity}"))
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn name_of(vars: &[u8]) -> String {
    format!("{}.vars", digest(vars))
}

/// Not to trust what this computer remembers of the folder: on a network drive only a change of our own makes
/// it be read again. False if it is not there.
pub(super) fn refresh(dir: &Path, server: &str) -> anyhow::Result<bool> {
    let probe = dir.join(format!(".look-{server}"));
    match std::fs::write(&probe, b"") {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r.context("nothing can be written in the shared location")?,
    }
    let _ = std::fs::remove_file(&probe);
    Ok(true)
}

fn epochs(dir: &Path, server: &str) -> anyhow::Result<Vec<u64>> {
    if !refresh(dir, server)? {
        return Ok(vec![]);
    }
    let mut all = vec![];
    for f in std::fs::read_dir(dir)? {
        let name = f?.file_name();
        all.extend(name.to_str().and_then(|n| n.strip_suffix(".json")).and_then(|n| n.parse::<u64>().ok()));
    }
    Ok(all)
}

/// Writes nothing that anybody reads. It ends once the server does what a new copy needs: a change in the folder, and to write
/// on the file that is there, which it has to take back first from the nodes that read it.
pub(super) fn try_folder(dir: &Path, server: &str) -> anyhow::Result<()> {
    if let Some(epoch) = epochs(dir, server)?.into_iter().max() {
        std::fs::File::options().write(true).open(dir.join(format!("{epoch}.json")))?;
    }
    Ok(())
}

/// With the digest of the file.
fn read_newest(dir: &Path, server: &str) -> anyhow::Result<Option<(Copy, String)>> {
    let Some(epoch) = epochs(dir, server)?.into_iter().max() else { return Ok(None) };
    // Never the one before: it would be an old configuration.
    let file = dir.join(format!("{epoch}.json"));
    let bytes = std::fs::read(&file)?;
    let copy: Copy = serde_json::from_slice(&bytes).with_context(|| format!("damaged file: {}", file.display()))?;
    anyhow::ensure!(copy.epoch == epoch, "damaged file: {}", file.display());
    Ok(Some((copy.read(), digest(&bytes))))
}

pub(super) fn private_folder(dir: &Path) -> anyhow::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    // It may hold the initial configuration of the guest.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(dir)?;
    Ok(sync_folder(dir)?)
}

fn write_copy(dir: &Path, copy: &Copy, vars: Option<&[u8]>, server: &str) -> anyhow::Result<String> {
    private_folder(dir)?;
    if let (Some(name), Some(vars)) = (&copy.vars, vars)
        && !dir.join(name).exists()
    {
        write_atomic(&dir.join(name), vars)?;
    }
    let bytes = serde_json::to_vec_pretty(copy)?;
    write_atomic(&dir.join(format!("{}.json", copy.epoch)), &bytes)?;
    // What nobody will read any more.
    let all = epochs(dir, server)?;
    if all.iter().max() == Some(&copy.epoch) {
        for e in all.iter().filter(|e| **e < copy.epoch) {
            let _ = std::fs::remove_file(dir.join(format!("{e}.json")));
        }
        for f in std::fs::read_dir(dir)?.flatten() {
            let n = f.file_name().to_string_lossy().into_owned();
            if n.ends_with(".vars") && copy.vars.as_ref() != Some(&n) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    Ok(digest(&bytes))
}

/// QEMU may be writing them.
fn steady_vars(file: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    for _ in 0..5 {
        match (std::fs::read(file), std::fs::read(file)) {
            (Ok(a), Ok(b)) if a == b => return Ok(Some(a)),
            (Err(e), _) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            (Err(e), _) | (_, Err(e)) => return Err(e.into()),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    anyhow::bail!("the UEFI variables do not stop changing")
}

impl Manager {
    /// Who this node is for the server of each location that is on NFS.
    pub(super) fn drives_of_nfs(&self) -> BTreeMap<String, String> {
        let Some(who) = crate::nfs::identity() else { return BTreeMap::new() };
        let who = who.own.map_or(who.host.clone(), |own| format!("{}/{own}", who.host));
        self.storage.common().iter().filter(|s| crate::nfs::is_on_nfs(s.root())).map(|s| (s.mark().to_string(), who.clone())).collect()
    }

    /// Whether it was protected with a disk in that location before locks were asked for there: then it goes on. `mark` is the identity of
    /// the location.
    async fn was_there_without_locks(&self, id: u32, identity: &str, mark: &str) -> bool {
        let r = self.ha.of(id, Some(identity));
        let mine = r.marked && r.shared.is_some();
        match self.look_for(id, identity).await {
            (Some((_, c, _)), _) => c.withdrawn.is_none() && c.locations.values().any(|l| l == mark) && (!c.needs_locks || mine && c.owner == self.storage.server()),
            // Not to know is not a reason to leave it without its protection.
            (None, trouble) => mine && trouble.is_some(),
        }
    }

    /// The locations of its disks without locks, as they were seen the last time.
    fn loose_places(&self, vm: &Vm) -> Vec<String> {
        let seen = self.storage_seen();
        let is_loose = |l: &str| seen.iter().any(|s| s["name"] == l && s["no_locks"] == true);
        vm.places().map(|p| p.location.clone()).filter(|l| is_loose(l)).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
    }

    /// For the alerts: the protected machines that only their deadline keeps from running twice.
    pub(crate) fn lock_notices(&self) -> Vec<Value> {
        let mut of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for e in self.entries().iter().filter(|e| e.ha.is_marked()) {
            let vm = e.vm();
            for l in self.loose_places(&vm) {
                of.entry(l).or_default().push(vm.settings.name.clone());
            }
        }
        let one = |(l, names): (String, Vec<String>)| json!({
            "subject": l, "title": format!("Protected machines are in storage location {l}, which has no locks"),
            "detail": format!("The location {}. Protected with disks there: {}. {}.", storage::NO_LOCKS, names.join(", "), storage::ONLY_DEADLINE),
        });
        of.into_iter().map(one).collect()
    }

    /// Why no other node could ever start it, whatever they see.
    pub(super) async fn unshareable(&self, vm: &Vm) -> Option<String> {
        if let Ok(e) = self.entry(vm.id) {
            if e.arriving().is_some() {
                return Some("Its disks are still arriving from a backup that only this node reads".into());
            }
            if e.restored.read().unwrap().is_some() {
                return Some("It was restored, and somebody has to say first whether to keep it or go back".into());
            }
        }
        if let Err(e) = vm.require_open("only this node has their keys") {
            return Some(e.message);
        }
        if self.tools.swtpm.is_none() && vm.settings.tpm {
            return Some(tpm::MISSING.into());
        }
        if vm.template {
            return Some("It is a template".into());
        }
        if !vm.detached.is_empty() {
            return Some("It has detached disks, which would stay on this node: attach them or delete them".into());
        }
        if vm.disks.is_empty() {
            return Some("It has no disks in a shared storage location".into());
        }
        for (i, d) in vm.disks.iter().enumerate() {
            let Some(p) = &d.place else { return Some(format!("Disk {i} is in the data folder of this node, which no other node sees: move it to a storage location that other nodes also have, such as a network folder")) };
            if let Some(why) = self.unshareable_place(vm, &format!("Disk {i}"), &p.location).await {
                return Some(why);
            }
            if p.base.is_some() {
                return Some(format!("Disk {i} depends on the one of a template: make a full copy of the machine"));
            }
            let base = match self.disk_file(vm, i) {
                Ok(f) => made_from(&f).await,
                Err(e) => Err(e),
            };
            match base {
                Ok(None) => {}
                Ok(Some(_)) => return Some(format!("Disk {i} depends on another one: make a full copy of the machine")),
                Err(e) => return Some(e.message),
            }
        }
        // It was put beside the first disk, which may be elsewhere now.
        match vm.tpm_place.as_ref().filter(|p| vm.disks.iter().all(|d| d.place.as_ref().is_none_or(|d| d.location != p.location))) {
            Some(p) => self.unshareable_place(vm, "The state of its TPM", &p.location).await,
            None => None,
        }
    }

    async fn unshareable_place(&self, vm: &Vm, what: &str, location: &str) -> Option<String> {
        let s = self.storage.site(Some(location)).ok()?;
        if s.is_pool() {
            return Some(format!("{what} is a volume of an LVM or ZFS pool, which only this node has: move it to a folder that other nodes also have"));
        }
        if storage::on_nfs3(s.root()).await {
            return Some(format!("{what} is in location {location}, which {}", storage::NFS3));
        }
        self.settle_locks(&s, Duration::from_secs(15)).await;
        if storage::has_no_locks(&s).await && !self.was_there_without_locks(vm.id, vm.identity.as_deref().unwrap_or_default(), s.mark()).await {
            return Some(format!("{what} is in location {location}, which {}", storage::NO_LOCKS));
        }
        None
    }

    /// The same as it is now: its TPM goes beside its disks when it is protected, and it has to be off.
    pub(super) async fn unshared(&self, vm: &Vm) -> Option<String> {
        let why = self.unshareable(vm).await;
        why.or_else(|| (!Self::tpm_is_shared(vm)).then(|| tpm_place::WAITS.into()))
    }

    /// With the digest of the note.
    async fn shelved(&self, site: &Site, id: u32, identity: &str) -> anyhow::Result<Option<(Shelved, String)>> {
        let Some(note) = self.read_note(site, note_of(id, identity)).await? else { return Ok(None) };
        let mut s: Shelved = serde_json::from_str(&note.text).context("the shared configuration is damaged")?;
        s.copy = s.copy.read();
        anyhow::ensure!(s.copy.epoch == note.epoch, "the shared configuration is damaged");
        Ok(Some((s, digest(note.text.as_bytes()))))
    }

    /// With its disks where they are for this node, the cluster that started it last, and its node and number. Nothing if nobody may start it.
    pub(super) async fn shelved_by(&self, site: &Site, id: u32, identity: &str) -> anyhow::Result<Option<(Vm, String, String, u64)>> {
        let Some((Shelved { copy: c, .. }, _)) = self.shelved(site, id, identity).await? else { return Ok(None) };
        let Some(mut vm) = c.vm.filter(|_| c.withdrawn.is_none()) else { return Ok(None) };
        // The name of the location may be another one here. Of the disks in others this says nothing.
        vm.disks.retain(|d| d.place.as_ref().is_some_and(|p| c.locations.get(&p.location).is_some_and(|m| m == site.mark()) && is_safe_name(&p.file, 128)));
        vm.tpm_place = vm.tpm_place.filter(|p| c.locations.get(&p.location).is_some_and(|m| m == site.mark()) && is_safe_name(&p.file, 128));
        for p in vm.disks.iter_mut().filter_map(|d| d.place.as_mut()).chain(&mut vm.tpm_place) {
            p.location = site.name().unwrap_or_default().into();
        }
        Ok(Some((vm, c.log, c.owner_name, c.epoch)))
    }

    /// Fails unless it is known that no other node has had it since that start.
    pub(super) async fn require_untouched(&self, id: u32, identity: &str, epoch: u64) -> Result<()> {
        let (copy, trouble) = self.look_for(id, identity).await;
        if let Some(why) = trouble {
            return Err(Error::conflict(format!("It is not known whether another node has written on its disk. {}", storage::capital(&why))));
        }
        match copy {
            Some((_, c, _)) if c.owner == self.storage.server() && c.epoch <= epoch => Ok(()),
            Some((_, c, _)) if c.owner != self.storage.server() => Err(Error::conflict(format!("{} has written on its disk since, so if this one went on it would damage it: it can only be stopped", c.owner_name))),
            _ => Err(Error::conflict("It is not known whether another node has written on its disk")),
        }
    }

    async fn look_for(&self, id: u32, identity: &str) -> (Option<(Arc<Site>, Copy, String)>, Option<String>) {
        let (mut best, mut trouble): (Option<(Arc<Site>, Copy, String)>, _) = (None, None);
        // It becomes the name of a folder.
        if !is_safe_name(identity, 64) {
            return (None, None);
        }
        for site in self.storage.common() {
            let seen = async {
                self.free_in(&site).await.map_err(|e| e.message)?;
                if site.is_replicated() {
                    return Ok(self.shelved(&site, id, identity).await.map_err(|e| format!("{}: {e:#}", site.words()))?.map(|(s, note)| (s.copy, note)));
                }
                let (dir, server) = (folder(&site, id, identity), self.storage.server().to_string());
                aside(LIMIT, move || read_newest(&dir, &server)).await.ok_or(format!("{} does not answer", site.words()))?.map_err(|e| format!("{}: {e:#}", site.words()))
            };
            match seen.await {
                Ok(Some((c, file))) => {
                    self.ha.others.note(&c.log, c.epoch);
                    if best.as_ref().is_none_or(|b| b.1.epoch < c.epoch) {
                        best = Some((site, c, file));
                    }
                }
                Ok(None) => {}
                Err(e) => trouble = Some(e),
            }
        }
        (best, trouble)
    }

    /// Everything that has to be there to start a machine now, on this node.
    pub(super) async fn startable(self: &Arc<Self>, id: u32, identity: &str) -> Result<Found> {
        let no = |m: String| Err(Error::conflict(m));
        if !crate::guard::available() {
            return no(crate::guard::MISSING.into());
        }
        let mine = self.entry(id).ok();
        if let Some(e) = &mine {
            if e.vm().identity.as_deref() != Some(identity) {
                return no("Another machine of this node has the same number".into());
            }
            e.require_idle_disks()?;
            // Only this node reads what they come from: it cannot be protected until they are here.
            e.require_arrived()?;
        }
        let r = self.ha.of(id, Some(identity));
        let (copy, trouble) = self.look_for(id, identity).await;
        let above = |log: &str, epoch| self.ha.others.is_above(log, epoch);
        if let Some(why) = above(&r.log, r.epoch).or_else(|| copy.as_ref().and_then(|(_, c, _)| above(&c.log, c.epoch))) {
            return no(why);
        }
        let theirs = copy.filter(|(_, c, _)| c.owner != self.storage.server() && (mine.is_none() || r.shared.is_some()));
        let Some((site, copy, file)) = theirs else {
            return match mine {
                Some(_) if r.shared.is_some() && trouble.is_some() => no(storage::capital(&trouble.unwrap_or_default())),
                Some(e) => {
                    self.fits(&e.vm(), None, None).await?;
                    Ok(Found::Here(e))
                }
                None => no(trouble.map_or("This node does not see its configuration in any storage location: they have to share the one with its disks".into(), |t| storage::capital(&t))),
            };
        };
        if let Some(why) = &copy.withdrawn {
            return no(format!("{} does not share it: {why}", copy.owner_name));
        }
        if copy.unlocked && copy.needs_locks {
            return no(format!("The server of its disks forgot the locks of {}, and they may have none now. {}", copy.owner_name, storage::UNLOCKED));
        }
        // Before opening its disks.
        if is_same_client(&self.drives_of_nfs(), &copy.drives) {
            return no(format!("This node and {} have the same host name for the NFS server with its disks, so it takes them for one computer and its locks do not keep them apart. Give each node a host name of its own and restart them", copy.owner_name));
        }
        if mine.is_none() {
            self.pick_id(Some(id))?;
        }
        let Some(mut vm) = copy.vm.clone().filter(|v| v.id == id && v.identity.as_deref() == Some(identity)) else {
            return no("Its shared configuration is damaged".into());
        };
        if let Err(e) = vm.settings.validate() {
            return no(e.message);
        }
        self.place_here(&mut vm, &copy.locations, &copy.owner_name).await?;
        self.fits(&vm, copy.uefi, Some(&copy.between)).await?;
        if let (Some(theirs), Some(swtpm)) = (&copy.swtpm, &self.tools.swtpm)
            && let Some(ours) = tpm::version(swtpm).await
            && tpm::is_older(&ours, theirs)
        {
            return no(format!("The state of its TPM was written by version {theirs} of swtpm, and this node has {ours}: update the package swtpm here"));
        }
        let vars = match copy.vars.clone() {
            None => None,
            Some(name) if site.is_replicated() => {
                let kept = self.shelved(&site, id, identity).await?.and_then(|(s, _)| s.packed.map_or_else(|| unhex(&s.vars?), |p| unpack(&p)));
                let Some(vars) = kept.filter(|v| name_of(v) == name) else { return no("Its shared UEFI variables are missing or damaged".into()) };
                Some(vars)
            }
            Some(name) if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') => {
                let file = folder(&site, id, identity).join(&name);
                let read = aside(LIMIT, move || std::fs::read(file)).await.and_then(std::result::Result::ok);
                let Some(vars) = read.filter(|v| name_of(v) == name) else { return no("Its shared UEFI variables are missing or damaged".into()) };
                Some(vars)
            }
            Some(_) => return no("Its shared configuration is damaged".into()),
        };
        Ok(Found::Shared(Box::new(Reachable { vm, vars, copy, file, site })))
    }

    /// Finds the disks of a machine of another node, which has their locations by other names, and
    /// checks that they could be used here. `marks` are the identities of those locations.
    pub(super) async fn place_here(&self, vm: &mut Vm, marks: &BTreeMap<String, String>, owner: &str) -> Result<()> {
        let no = |m: String| Err(Error::conflict(m));
        self.require_only_its_own(vm)?;
        for (i, d) in vm.disks.iter_mut().enumerate() {
            let Some(p) = &mut d.place else { return no(format!("Disk {i} is not in a shared location")) };
            let known = marks.get(&p.location).and_then(|mark| self.storage.common().into_iter().find(|s| s.mark() == mark));
            let Some(here) = known else { return no(format!("This node does not have the storage location of disk {i}, called {} on {owner}", p.location)) };
            // It comes from another node, and it is about to be a path.
            if p.file.split('/').any(|x| !is_safe_name(x, 128)) || p.base.is_some() {
                return no("The places of its disks are not valid".into());
            }
            p.location = here.name().unwrap_or_default().into();
        }
        if vm.settings.tpm && vm.tpm_place.is_none() {
            return no(format!("The state of its TPM is only on {owner}"));
        }
        if let Some(p) = &mut vm.tpm_place {
            let known = marks.get(&p.location).and_then(|mark| self.storage.common().into_iter().find(|s| s.mark() == mark));
            let Some(here) = known else { return no(format!("This node does not have the storage location with the state of its TPM, called {} on {owner}", p.location)) };
            if p.file.split('/').any(|x| !is_safe_name(x, 128)) || p.base.is_some() {
                return no("The place of the state of its TPM is not valid".into());
            }
            p.location = here.name().unwrap_or_default().into();
        }
        // Of those that several nodes keep, whatever fails is for now: the location is there.
        let not_now = |e: Error| Error::conflict(format!("{} {}", e.message, super::migrate::stay::NOT_NOW));
        // Its mark, now: a drive that is not mounted leaves an empty folder.
        for l in vm.places().map(|p| p.location.clone()).collect::<std::collections::BTreeSet<_>>() {
            let site = self.storage.site(Some(&l))?;
            if storage::on_nfs3(site.root()).await {
                return no(format!("Location {l} of this node {}", storage::NFS3));
            }
            self.free_in(&site).await.map_err(|e| if site.is_replicated() { not_now(e) } else { e })?;
            self.settle_locks(&site, Duration::from_secs(3)).await;
            // After looking at it, which is when it is known.
            if storage::has_no_locks(&site).await && !self.was_there_without_locks(vm.id, vm.identity.as_deref().unwrap_or_default(), site.mark()).await {
                return no(format!("Location {l} of this node {}", storage::NO_LOCKS));
            }
        }
        self.can_open_replicated(vm).await.map_err(not_now)?;
        for (i, f) in self.disk_files(vm)?.into_iter().enumerate().filter(|(_, f)| !storage::is_replicated(f)) {
            // It changes nothing, and tells whether this user could write in it.
            let open = aside(LIMIT, move || std::fs::File::options().read(true).write(true).open(&f).and_then(|_| Ok(template::backing(&f)?.is_none()))).await;
            match open {
                Some(Ok(true)) => {}
                Some(Ok(false)) => return no(format!("Disk {i} depends on another one")),
                Some(Err(e)) => return no(format!("Disk {i} cannot be opened to write: {e}. Oxhive has to run as the same user on every node that shares a location")),
                None => return no(format!("Disk {i} does not answer")),
            }
        }
        if let Some(f) = self.tpm_file(vm)?.filter(|f| !storage::is_replicated(f)) {
            let open = aside(LIMIT, move || std::fs::File::options().read(true).write(true).open(&f).map(drop)).await;
            match open {
                Some(Ok(())) => {}
                Some(Err(e)) => return no(format!("The state of its TPM cannot be opened to write: {e}. Oxhive has to run as the same user on every node that shares a location")),
                None => return no("The state of its TPM does not answer".into()),
            }
        }
        Ok(())
    }

    /// What this node has to have besides the disks.
    async fn fits(self: &Arc<Self>, vm: &Vm, uefi: Option<(u64, u64)>, between: Option<&BTreeMap<String, String>>) -> Result<()> {
        let s = &vm.settings;
        self.check_iso(s)?;
        self.check_security(s)?;
        if s.firmware == Firmware::Uefi {
            let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
            let (code, vars) = self.firmware(s)?;
            if uefi.is_some_and(|u| u != (size(code), qemu::template_len(vars))) {
                return Err(Error::conflict("The UEFI firmware of this node is of a different kind"));
            }
        }
        for c in &s.networks {
            if let Network::Bridge { bridge, .. } = &c.network
                && !Path::new("/sys/class/net").join(bridge).join("bridge").exists()
            {
                return Err(Error::conflict(format!("Bridge {bridge} does not exist on this node")));
            }
        }
        self.check_networks_again(vm, between).await?;
        for f in s.forwards() {
            if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() {
                return Err(Error::conflict(format!("Host port {} is in use", f.host)));
            }
        }
        if let Some((_, mac)) = self.address_clash(vm) {
            return Err(Error::conflict(format!("Another running machine has the same network address, {mac}")));
        }
        self.drives(vm).await.map(|_| ())
    }

    /// Makes the machine of another node this one's. The order that it is to start here is already
    /// on disk, and its epoch is above any other. With `create` held, `op` too if the machine was here,
    /// and its number looked at since then.
    pub(super) async fn claim(self: &Arc<Self>, r: Box<Reachable>, epoch: u64) -> Result<(Arc<Entry>, Brought)> {
        let Reachable { mut vm, vars, copy, file, site } = *r;
        // Before it is taken from the other node: if it fails, nothing has been touched.
        if self.entry(vm.id).is_err() {
            self.begin_number(vm.id).await?;
        }
        // It starts wherever it is told, not with this node.
        vm.settings.autostart = None;
        let (id, identity) = (vm.id, vm.identity.clone().unwrap_or_default());
        // What gives access is never read from there: whoever writes in that location could give it.
        let due = Some(known::Due { epoch: copy.epoch, file, tells: copy.tells, from: copy.owner_name.clone(), groups: copy.rules.as_ref().and_then(Luggage::read).and_then(|l| l.groups) });
        let record = Record { shared: Some(site.mark().into()), needs_locks: copy.needs_locks, due, odd: false, lost: None, ..self.ha.of(id, Some(&identity)) };
        self.ha.save(id, record.clone())?;
        // They never keep it off. If they are not known, what this node had of it stays.
        let lost = copy.rules.as_ref().and_then(Luggage::read).and_then(|l| self.unpack(&vm, &l.own).err()).map(|e| e.message);
        self.close_tags(id);
        // In none until then, whatever it or another one with its number was in.
        self.take_groups(&vm, &copy.owner_name, Some(&json!([])), net_groups::Trust::Kin);
        self.note_who_had(&vm, &copy.owner_name, copy.rules.as_ref().and_then(Luggage::read).and_then(|l| l.people).as_ref());
        let ran_on = copy.rules.as_ref().and_then(Luggage::read).and_then(|l| l.ran_on);
        let brought = Brought { from: ran_on.unwrap_or(copy.owner_name), rules: copy.rules, lost };
        let file = self.write_ours(&site, &vm, Copy { epoch, vars: copy.vars, uefi: copy.uefi, rules: self.packed(&vm, Some(&brought)), failed: copy.failed.clone(), needs_locks: copy.needs_locks, ..Default::default() }, vars.clone()).await?;
        let dir = self.vm_dir(id);
        let put = |e: &Arc<Entry>| -> Result<()> {
            if let Some(v) = &vars {
                write_atomic(&qemu::vars_path(&dir), v)?;
            }
            // That of when it was last here, if it was.
            if vm.tpm_place.is_some() {
                tpm::forget(&dir)?;
            }
            // Before it can start here. What this node knew of them is from before the other one had it.
            self.keep_failed(e, copy.failed.clone())?;
            self.save(e, vm.clone())
        };
        if let Ok(e) = self.entry(id) {
            *e.ha.told.file.lock().unwrap() = Some((epoch, file));
            put(&e)?;
            return Ok((e, brought));
        }
        std::fs::create_dir(&dir)?;
        let e = Entry::new(vm.clone(), None);
        // Before anybody can see it.
        *e.ha.told.file.lock().unwrap() = Some((epoch, file));
        e.ha.follow(&record);
        if let Err(err) = put(&e) {
            // We have just created this folder ourselves, and it would keep the number.
            let _ = std::fs::remove_dir_all(&dir);
            return Err(err);
        }
        self.vms.write().unwrap().insert(id, e.clone());
        Ok((e, brought))
    }

    /// `brought`: what came with it, while it has not run here.
    fn packed(&self, vm: &Vm, brought: Option<&Brought>) -> Option<Value> {
        let mut l = self.luggage(vm).ok()?;
        if let Some(b) = brought {
            l.is_still_of(b);
        }
        l.tags = None;
        l.people = self.holders_to_send(vm);
        Some(json!(l))
    }

    fn packed_now(&self, e: &Entry, vm: &Vm) -> Option<Value> {
        let brought = e.ha.brought.lock().unwrap();
        self.packed(vm, brought.as_ref())
    }

    async fn write_ours(&self, site: &Arc<Site>, vm: &Vm, mut copy: Copy, vars: Option<Vec<u8>>) -> Result<String> {
        self.free_in(site).await?;
        copy.tells = true;
        copy.owner = self.storage.server().into();
        copy.log = self.ha.others.log();
        copy.owner_name = System::host_name().unwrap_or_else(|| "another node".into());
        for d in vm.places() {
            copy.locations.insert(d.location.clone(), self.storage.site(Some(&d.location))?.mark().into());
        }
        copy.drives = self.drives_of_nfs().into_iter().filter(|(mark, _)| copy.locations.values().any(|l| l == mark)).collect();
        for c in &vm.settings.networks {
            if let Network::Named { network, .. } = &c.network
                && let Some(id) = self.shared_id(network)
            {
                copy.between.insert(network.clone(), id);
            }
        }
        if copy.withdrawn.is_none() {
            let of = if vm.settings.tpm || vm.tpm_place.is_some() { &mut copy.with_tpm } else { &mut copy.vm };
            *of = Some(vm.clone());
        }
        if let Some(swtpm) = self.tools.swtpm.as_ref().filter(|_| vm.settings.tpm) {
            copy.swtpm = tpm::version(swtpm).await;
        }
        if site.is_replicated() {
            let (name, epoch) = (note_of(vm.id, vm.identity.as_deref().unwrap_or_default()), copy.epoch);
            let text = serde_json::to_string(&Shelved { copy, vars: None, packed: vars.map(|v| pack(&v)).transpose()? })?;
            if text.len() > MAX_NOTE {
                return Err(Error::conflict(format!("Its configuration with its UEFI variables takes {} KiB, and a replicated location keeps up to {} for each machine", text.len().div_ceil(1 << 10), MAX_NOTE >> 10)));
            }
            let note = digest(text.as_bytes());
            return self.write_note(site, name, epoch, text).await.map(|()| note).map_err(|e| Error::conflict(format!("Its shared configuration could not be written: {e:#}")));
        }
        let (dir, server) = (folder(site, vm.id, vm.identity.as_deref().unwrap_or_default()), self.storage.server().to_string());
        // One that nobody waits for any more may still be at it: this goes after it, and never before. Nor is one written that was
        // given up while it waited for its turn, or it would take the place of what was asked for later.
        let (_wanted, still) = { let w = Arc::new(()); let s = Arc::downgrade(&w); (w, s) };
        let done = aside(LIMIT, move || {
            let _one = Writing::new(dir.join("copy"), Duration::from_secs(300))?;
            anyhow::ensure!(still.strong_count() > 0, "nobody waits for it any more");
            write_copy(&dir, &copy, vars.as_deref(), &server)
        }).await;
        done.ok_or_else(|| Error::conflict(format!("{} does not answer", storage::capital(&site.words()))))?.map_err(|e| Error::conflict(format!("Its shared configuration could not be written: {e:#}")))
    }

    /// Leaves in the shared location what another node needs, or word that none may start it.
    pub(super) async fn publish(&self, e: &Entry, epoch: u64) -> Result<()> {
        e.require_read()?;
        let last = e.ha.copied.lock().await;
        self.publish_as(e, epoch, last).await?;
        e.ha.is_shared(&Ok(()));
        Ok(())
    }

    /// The same of one that is shared already. Its protection may have been taken away while this waited for its turn: then whoever
    /// did it withdraws the copy, and one written afterwards would offer it again to the others.
    pub(super) async fn publish_again(&self, e: &Entry) -> Result<()> {
        e.require_read()?;
        let last = e.ha.copied.lock().await;
        let r = self.record_of(e);
        if !r.marked {
            return Ok(());
        }
        let done = self.publish_as(e, r.epoch, last).await;
        e.ha.is_shared(&done);
        done
    }

    async fn publish_as(&self, e: &Entry, epoch: u64, mut last: tokio::sync::MutexGuard<'_, Option<String>>) -> Result<()> {
        let (vm, r) = (e.vm(), self.record_of(e));
        if self.unshared(&vm).await.is_some() {
            return self.withdraw_as(e, epoch.max(r.epoch)).await;
        }
        let first = vm.disks[0].place.as_ref().map(|p| p.location.clone());
        let site = self.storage.site(first.as_deref())?;
        let uefi = vm.settings.firmware == Firmware::Uefi;
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let sizes = if uefi { self.firmware(&vm.settings).ok().map(|(c, v)| (size(c), qemu::template_len(v))) } else { None };
        // The firmware that may follow them is of each node, and with it a replicated location would not keep them: it takes small texts only.
        let vars = if uefi { steady_vars(&qemu::vars_path(&self.vm_dir(vm.id)))? } else { None };
        let vars = vars.map(|v| if let Some(s) = sizes { qemu::only_vars(v, s) } else { v });
        // Where it came from, it may have been protected before locks were asked for.
        let needs_locks = match &r.shared {
            Some(_) => r.needs_locks,
            None => !matches!(self.look_for(vm.id, &r.identity).await.0, Some((_, c, _)) if c.withdrawn.is_none() && !c.needs_locks),
        };
        if r.shared.as_deref() != Some(site.mark()) {
            self.ha.change(vm.id, vm.identity.as_deref(), |r| (r.shared, r.needs_locks) = (Some(site.mark().into()), needs_locks))?;
        }
        // If this node does not have them either, the others are not asked for more.
        let needs_locks = needs_locks && !self.any_without_locks(&vm).await;
        // Before another cluster can see what to start.
        if let Some(identity) = vm.identity.as_deref().filter(|_| e.runtime().is_some() && !self.ha.others.log().is_empty()) {
            self.write_sign(vm.id, identity, site.mark(), epoch).await?;
        }
        // From before writing: what changes meanwhile is told the next time.
        let (stamp, rules, failed) = (self.stamp(e, &vm, epoch), self.packed_now(e, &vm), e.failed.lock().unwrap().clone());
        let unlocked = self.unlocked_in(e).is_some();
        let file = self.write_ours(&site, &vm, Copy { epoch, vars: vars.as_deref().map(name_of), uefi: sizes, rules, failed, needs_locks, unlocked, ..Default::default() }, vars).await?;
        *e.ha.told.file.lock().unwrap() = Some((epoch, file));
        *last = Some(stamp);
        Ok(())
    }

    async fn any_without_locks(&self, vm: &Vm) -> bool {
        for d in vm.places() {
            if let Ok(s) = self.storage.site(Some(&d.location))
                && storage::has_no_locks(&s).await
            {
                return true;
            }
        }
        false
    }

    /// Changes when the shared copy is old.
    fn stamp(&self, e: &Entry, vm: &Vm, epoch: u64) -> String {
        let vars = std::fs::metadata(qemu::vars_path(&self.vm_dir(vm.id))).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        format!("{epoch} {} {vars:?} {} {} {} {:?} {:?}", self.ha.others.log(), serde_json::to_string(vm).unwrap_or_default(), json!(self.packed_now(e, vm)), json!(*e.failed.lock().unwrap()), self.loose_places(vm), self.unlocked_in(e))
    }

    /// Whether its disks may be without locks, for the nodes that could start it. It waits until it is written.
    pub(super) async fn share_doubt(&self, e: &Entry) -> Result<()> {
        let r = self.record_of(e);
        if !r.marked || r.shared.is_none() || e.require_read().is_err() || e.ha.copied.lock().await.as_ref() == Some(&self.stamp(e, &e.vm(), r.epoch)) {
            return Ok(());
        }
        if self.unshared(&e.vm()).await.is_some() { Ok(()) } else { self.publish_again(e).await }
    }

    /// Brings the shared copy up to date without anybody waiting. Only while its deadline holds.
    pub(super) fn share_soon(self: &Arc<Self>, e: &Arc<Entry>) {
        let (this, e) = (self.clone(), e.clone());
        tokio::spawn(async move {
            let r = this.record_of(&e);
            let old = match e.ha.copied.try_lock() {
                Ok(last) => last.as_ref() != Some(&this.stamp(&e, &e.vm(), r.epoch)),
                Err(_) => false,
            };
            if old && r.marked && e.require_read().is_ok() && e.runtime().is_some() {
                this.share_or_say(&e).await;
            }
            this.tell_cluster(&e).await;
        });
    }

    /// Of a protected machine that changed. What the others have stays there if it cannot be shared now, as when its disks cannot be read
    /// for a moment, and then they would start it as it was: that is said.
    pub(super) async fn share_or_say(&self, e: &Entry) {
        let done = match self.unshared(&e.vm()).await {
            None => self.publish_again(e).await,
            Some(why) if self.record_of(e).shared.is_some() => {
                let no = Err(Error::conflict(why));
                e.ha.is_shared(&no);
                no
            }
            Some(_) => Ok(()),
        };
        if let Err(err) = done {
            e.ha.warn(e.vm().id, &err.message);
        }
    }

    /// From here on no other node may start it with what is in the shared location.
    pub(super) async fn withdraw(&self, e: &Entry) -> Result<()> {
        let _one = e.ha.copied.lock().await;
        self.withdraw_as(e, self.record_of(e).epoch).await
    }

    async fn withdraw_as(&self, e: &Entry, epoch: u64) -> Result<()> {
        let (vm, r) = (e.vm(), self.record_of(e));
        let Some(mark) = &r.shared else { return Ok(()) };
        let Some(site) = self.storage.common().into_iter().find(|s| s.mark() == mark) else {
            return Err(Error::conflict("The storage location with its shared configuration is no longer among those of this node"));
        };
        let newest = self.look_for(vm.id, &r.identity).await;
        match newest {
            (Some((_, c, _)), _) if c.owner != self.storage.server() && c.epoch >= epoch => return Err(Error::conflict(format!("It belongs to {} now", c.owner_name))),
            (Some((_, c, _)), _) if c.withdrawn.is_some() && c.epoch == epoch => {}
            (_, Some(trouble)) => return Err(Error::conflict(storage::capital(&trouble))),
            _ => {
                let why = "it is not protected there now, or its disks are not shared".to_string();
                self.write_ours(&site, &vm, Copy { epoch, withdrawn: Some(why), rules: self.packed_now(e, &vm), ..Default::default() }, None).await?;
            }
        }
        self.ha.change(vm.id, vm.identity.as_deref(), |r| r.shared = None)?;
        e.ha.hold(None);
        Ok(())
    }

    // ---- What was lost to another node ----

    /// Of a machine that other nodes could have started: whether it is still this one's.
    pub(super) async fn check_owner(self: &Arc<Self>, e: &Arc<Entry>) {
        let r = self.record_of(e);
        if r.shared.is_none() || e.require_here().is_err() || e.require_read().is_err() {
            return;
        }
        let vm = e.vm();
        match self.look_for(vm.id, &r.identity).await {
            (Some((_, c, _)), _) if c.owner != self.storage.server() && c.epoch > r.epoch => {
                if e.runtime().is_none()
                    && let Err(err) = self.give_up(e, &c).await
                {
                    e.ha.hold(Some(err.message));
                }
            }
            _ if r.marked => {}
            (Some(_), _) => {
                if let Err(err) = self.withdraw(e).await {
                    e.ha.hold(Some(err.message));
                }
            }
            (None, trouble) => e.ha.hold(Some(trouble.unwrap_or("the shared location does not have its configuration".into()))),
        }
    }

    /// The machine is another node's: what is here is an old description of it.
    async fn give_up(self: &Arc<Self>, e: &Arc<Entry>, c: &Copy) -> Result<()> {
        let _op = e.op.lock().await;
        let vm = e.vm();
        // It may have come back while this waited.
        let mine = self.is_current(e) && self.record_of(e).epoch < c.epoch;
        if e.runtime().is_some() || !mine || vm.disks.iter().any(|d| d.place.is_none()) {
            return Ok(());
        }
        // Its disks are not ours to delete any more, not even if creating them was left halfway.
        self.disown(&vm)?;
        self.cancel_autostart(vm.id);
        self.keep_taken_off(&vm);
        self.release_id(vm.id).await?;
        if c.rules.is_some() {
            self.leave_rules(&vm);
        }
        self.tell(crate::audit::actions::TAKEN, vm.id, Some(&c.owner_name));
        let trash = self.data.join("vms").join(format!("{}{}", template::HIDDEN, crate::auth::random_hex(6)?));
        std::fs::rename(self.vm_dir(vm.id), &trash)?;
        self.vms.write().unwrap().remove(&vm.id);
        let r = self.record_of(e);
        self.ha.save(vm.id, Record { marked: false, shared: None, due: None, known: 0, known_groups: 0, odd: false, lost: None, ..r })?;
        println!("Machine {} ({}) runs on {} now: its old description here was removed", vm.id, vm.settings.name, c.owner_name);
        let _ = std::fs::remove_dir_all(&trash);
        self.check_ports();
        Ok(())
    }

    pub async fn follow_shared(self: Arc<Self>) {
        self.adopt().await;
        self.ha.ready.store(true, Ordering::SeqCst);
        // The drives it waits for are not those of the cluster.
        tokio::spawn(self.clone().follow_cluster());
        loop {
            for e in self.entries() {
                // One of ours that nobody else can start needs no more looks.
                if self.record_of(&e).shared.is_some() && (e.ha.is_marked() && e.runtime().is_none() || e.ha.is_unsure()) {
                    self.check_owner(&e).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    /// What people have to know about each machine: whether it is marked here and, if no other
    /// node could ever start it, why.
    pub async fn sharing(&self) -> Value {
        let mut out = BTreeMap::new();
        for e in self.entries() {
            let vm = e.vm();
            let why = match e.unread() {
                Some(u) => Some(u.to_string()),
                None => {
                    // One that is off is made ready as it is protected.
                    let as_it_is = e.runtime().is_some() || e.ha.is_marked();
                    let look = async { if as_it_is { self.unshared(&vm).await } else { self.unshareable(&vm).await } };
                    tokio::time::timeout(Duration::from_secs(3), look).await.unwrap_or_else(|_| Some("Its storage location does not answer".into()))
                }
            };
            let loose = if e.ha.is_marked() && why.is_none() { self.loose_places(&vm) } else { vec![] };
            let risk = (!loose.is_empty()).then(|| format!("Only its deadline keeps two copies apart: {} {}", loose.join(", "), storage::NO_LOCKS));
            let behind = e.ha.behind.lock().unwrap().clone().filter(|_| e.ha.is_marked());
            let risk = behind.map(|(_, why)| format!("If this node failed now, another one would start it as it was before its last changes, because they could not be given to the others: {why}")).or(risk);
            let risk = risk.or_else(|| self.unlocked_in(&e).filter(|_| e.ha.is_marked()).map(|l| format!("The server of location {l} forgot the locks of its disks. {}", storage::UNLOCKED)));
            out.insert(vm.id, json!({ "name": vm.settings.name, "running": e.runtime().is_some(), "marked": e.ha.is_marked(), "alone": why, "risk": risk, "tpm": self.has_tpm(&vm), "identity": vm.identity }));
        }
        json!(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind of firmware, and what no node may be made to believe.
    #[test]
    fn the_variables_of_a_machine_are_packed_whole() {
        let filled = |n: usize| (0..n as u32).flat_map(|i| Sha256::digest(i.to_le_bytes())).take(n).collect::<Vec<u8>>();
        // Of 2 and 4 MiB with all that fits in them, and of ARM, with little.
        for (vars, most) in [(filled(128 << 10), 180 << 10), (filled(528 << 10), 710 << 10), ([filled(64 << 10), vec![0; (64 << 20) - (64 << 10)]].concat(), 200 << 10)] {
            let text = pack(&vars).unwrap();
            assert!(text.len() < most && most < MAX_NOTE, "{} bytes take {}", vars.len(), text.len());
            assert!(unpack(&text).unwrap() == vars);
            assert!(unpack(&text[..text.len() / 2 / 4 * 4]).is_none(), "never in part");
        }
        assert!(unpack(&pack(&vec![0; (64 << 20) + 1]).unwrap()).is_none(), "it would take all the memory");
        // As an earlier version wrote them.
        let old: Shelved = serde_json::from_str(r#"{"copy":{"epoch":3},"vars":"0aff"}"#).unwrap();
        assert!(old.packed.is_none() && unhex(&old.vars.unwrap()).unwrap() == [10, 255]);
    }

    #[test]
    fn two_nodes_are_one_only_if_both_say_the_same_of_the_same_drive() {
        let on = |mark: &str, who: &str| BTreeMap::from([(mark.to_string(), who.to_string())]);
        assert!(is_same_client(&on("a", "debian"), &on("a", "debian")));
        assert!(!is_same_client(&on("a", "debian"), &on("a", "debian/one")));
        assert!(!is_same_client(&on("a", "debian"), &on("b", "debian")));
        assert!(!is_same_client(&BTreeMap::new(), &on("a", "debian")) && !is_same_client(&on("a", "debian"), &BTreeMap::new()));
        // One written by an earlier version.
        assert!(serde_json::from_str::<Copy>("{\"epoch\": 3}").unwrap().drives.is_empty());
    }
}
