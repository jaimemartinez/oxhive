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
use sha2::{Digest, Sha256};

const FOLDER: &str = "oxhive-machines";
/// For a whole look at a location, which may be on a network drive.
const LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Copy {
    epoch: u64,
    /// Server id of the only node that writes it.
    owner: String,
    owner_name: String,
    /// Nobody else may start it: it says why.
    withdrawn: Option<String>,
    vm: Option<Vm>,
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
    /// What it has of its own for backups and snapshots (`luggage.rs`). A node of an earlier version does not say it.
    rules: Option<Value>,
    /// As in the record of its owner (`ha.rs`).
    needs_locks: bool,
    /// Its disks have to be looked at before it starts (`failed.rs`). A node of an earlier version neither says it nor does it.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<Failed>,
}

/// How this node could start a machine.
pub(super) enum Found {
    Here(Arc<Entry>),
    Shared(Box<Reachable>),
}

pub(super) struct Reachable {
    /// With its disks where they are for this node.
    vm: Vm,
    vars: Option<Vec<u8>>,
    copy: Copy,
    site: Arc<Site>,
}

/// Whether the server of any of their drives takes both nodes for one. Of one that does not say it, it is not known.
fn is_same_client(ours: &BTreeMap<String, String>, theirs: &BTreeMap<String, String>) -> bool {
    theirs.iter().any(|(mark, who)| ours.get(mark) == Some(who))
}

fn folder(site: &Site, id: u32, identity: &str) -> PathBuf {
    site.root().join(FOLDER).join(format!("{id}-{identity}"))
}

fn name_of(vars: &[u8]) -> String {
    let sum: String = Sha256::digest(vars).iter().map(|b| format!("{b:02x}")).collect();
    format!("{sum}.vars")
}

/// The epochs there are, without trusting what this computer remembers of the folder: on a
/// network drive only a change of our own makes it be read again.
fn epochs(dir: &Path, server: &str) -> anyhow::Result<Vec<u64>> {
    let probe = dir.join(format!(".look-{server}"));
    match std::fs::write(&probe, b"") {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        r => r.context("nothing can be written in the shared location")?,
    }
    let _ = std::fs::remove_file(&probe);
    let mut all = vec![];
    for f in std::fs::read_dir(dir)? {
        let name = f?.file_name();
        all.extend(name.to_str().and_then(|n| n.strip_suffix(".json")).and_then(|n| n.parse::<u64>().ok()));
    }
    Ok(all)
}

fn read_newest(dir: &Path, server: &str) -> anyhow::Result<Option<Copy>> {
    let Some(epoch) = epochs(dir, server)?.into_iter().max() else { return Ok(None) };
    // Never the one before: it would be an old configuration.
    let file = dir.join(format!("{epoch}.json"));
    let copy: Copy = serde_json::from_slice(&std::fs::read(&file)?).with_context(|| format!("damaged file: {}", file.display()))?;
    anyhow::ensure!(copy.epoch == epoch, "damaged file: {}", file.display());
    Ok(Some(copy))
}

fn private_folder(dir: &Path) -> anyhow::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    // It may hold the initial configuration of the guest.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(dir)?;
    Ok(sync_folder(dir)?)
}

fn write_copy(dir: &Path, copy: &Copy, vars: Option<&[u8]>, server: &str) -> anyhow::Result<()> {
    private_folder(dir)?;
    if let (Some(name), Some(vars)) = (&copy.vars, vars)
        && !dir.join(name).exists()
    {
        write_atomic(&dir.join(name), vars)?;
    }
    write_atomic(&dir.join(format!("{}.json", copy.epoch)), &serde_json::to_vec_pretty(copy)?)?;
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
    Ok(())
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
            (Some((_, c)), _) => c.withdrawn.is_none() && c.locations.values().any(|l| l == mark) && (!c.needs_locks || mine && c.owner == self.storage.server()),
            // Not to know is not a reason to leave it without its protection.
            (None, trouble) => mine && trouble.is_some(),
        }
    }

    /// The locations of its disks without locks, as they were seen the last time.
    fn loose_places(&self, vm: &Vm) -> Vec<String> {
        let seen = self.storage_seen();
        let is_loose = |l: &str| seen.iter().any(|s| s["name"] == l && s["no_locks"] == true);
        vm.disks.iter().filter_map(|d| Some(d.place.as_ref()?.location.clone())).filter(|l| is_loose(l)).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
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
        if vm.settings.tpm {
            return Some("It has a TPM, and its keys are only on this node".into());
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
            if self.storage.site(Some(&p.location)).is_ok_and(|s| s.is_pool()) {
                return Some(format!("Disk {i} is a volume of an LVM or ZFS pool, which only this node has: move it to a folder that other nodes also have"));
            }
            if let Ok(s) = self.storage.site(Some(&p.location)) && storage::on_nfs3(s.root()).await {
                return Some(format!("Disk {i} is in location {}, which {}", p.location, storage::NFS3));
            }
            if let Ok(s) = self.storage.site(Some(&p.location))
                && storage::has_no_locks(&s).await
                && !self.was_there_without_locks(vm.id, vm.identity.as_deref().unwrap_or_default(), s.mark()).await
            {
                return Some(format!("Disk {i} is in location {}, which {}", p.location, storage::NO_LOCKS));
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
        None
    }

    async fn look_for(&self, id: u32, identity: &str) -> (Option<(Arc<Site>, Copy)>, Option<String>) {
        let (mut best, mut trouble): (Option<(Arc<Site>, Copy)>, _) = (None, None);
        // It becomes the name of a folder.
        if !is_safe_name(identity, 64) {
            return (None, None);
        }
        for site in self.storage.common() {
            let seen = async {
                self.free_in(&site).await.map_err(|e| e.message)?;
                let (dir, server) = (folder(&site, id, identity), self.storage.server().to_string());
                aside(LIMIT, move || read_newest(&dir, &server)).await.ok_or(format!("{} does not answer", site.words()))?.map_err(|e| format!("{}: {e:#}", site.words()))
            };
            match seen.await {
                Ok(Some(c)) if best.as_ref().is_none_or(|b| b.1.epoch < c.epoch) => best = Some((site, c)),
                Ok(_) => {}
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
        }
        let r = self.ha.of(id, Some(identity));
        let (copy, trouble) = self.look_for(id, identity).await;
        let theirs = copy.filter(|(_, c)| c.owner != self.storage.server() && (mine.is_none() || r.shared.is_some()));
        let Some((site, copy)) = theirs else {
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
        let vars = match copy.vars.clone() {
            None => None,
            Some(name) if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') => {
                let file = folder(&site, id, identity).join(&name);
                let read = aside(LIMIT, move || std::fs::read(file)).await.and_then(std::result::Result::ok);
                let Some(vars) = read.filter(|v| name_of(v) == name) else { return no("Its shared UEFI variables are missing or damaged".into()) };
                Some(vars)
            }
            Some(_) => return no("Its shared configuration is damaged".into()),
        };
        Ok(Found::Shared(Box::new(Reachable { vm, vars, copy, site })))
    }

    /// Finds the disks of a machine of another node, which has their locations by other names, and
    /// checks that they could be used here. `marks` are the identities of those locations.
    pub(super) async fn place_here(&self, vm: &mut Vm, marks: &BTreeMap<String, String>, owner: &str) -> Result<()> {
        let no = |m: String| Err(Error::conflict(m));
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
        // Its mark, now: a drive that is not mounted leaves an empty folder.
        for l in vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| p.location.clone()).collect::<std::collections::BTreeSet<_>>() {
            let site = self.storage.site(Some(&l))?;
            if storage::on_nfs3(site.root()).await {
                return no(format!("Location {l} of this node {}", storage::NFS3));
            }
            self.free_in(&site).await?;
            // After looking at it, which is when it is known.
            if storage::has_no_locks(&site).await && !self.was_there_without_locks(vm.id, vm.identity.as_deref().unwrap_or_default(), site.mark()).await {
                return no(format!("Location {l} of this node {}", storage::NO_LOCKS));
            }
        }
        for (i, f) in self.disk_files(vm)?.into_iter().enumerate() {
            // It changes nothing, and tells whether this user could write in it.
            let open = aside(LIMIT, move || std::fs::File::options().read(true).write(true).open(&f).and_then(|_| Ok(template::backing(&f)?.is_none()))).await;
            match open {
                Some(Ok(true)) => {}
                Some(Ok(false)) => return no(format!("Disk {i} depends on another one")),
                Some(Err(e)) => return no(format!("Disk {i} cannot be opened to write: {e}. Oxhive has to run as the same user on every node that shares a location")),
                None => return no(format!("Disk {i} does not answer")),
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
        let Reachable { mut vm, vars, copy, site } = *r;
        // It starts wherever it is told, not with this node.
        vm.settings.autostart = None;
        let (id, identity) = (vm.id, vm.identity.clone().unwrap_or_default());
        let record = Record { shared: Some(site.mark().into()), needs_locks: copy.needs_locks, ..self.ha.of(id, Some(&identity)) };
        self.ha.save(id, record.clone())?;
        // They never keep it off. If they are not known, what this node had of it stays.
        let lost = copy.rules.as_ref().and_then(Luggage::read).and_then(|l| self.unpack(&vm, &l.own).err()).map(|e| e.message);
        let brought = Brought { from: copy.owner_name, rules: copy.rules, lost };
        self.write_ours(&site, &vm, Copy { epoch, vars: copy.vars, uefi: copy.uefi, rules: self.packed(&vm), failed: copy.failed.clone(), needs_locks: copy.needs_locks, ..Default::default() }, vars.clone()).await?;
        let dir = self.vm_dir(id);
        let put = |e: &Arc<Entry>| -> Result<()> {
            if let Some(v) = &vars {
                write_atomic(&qemu::vars_path(&dir), v)?;
            }
            // Before it can start here. What this node knew of them is from before the other one had it.
            self.keep_failed(e, copy.failed.clone())?;
            self.save(e, vm.clone())
        };
        if let Ok(e) = self.entry(id) {
            put(&e)?;
            return Ok((e, brought));
        }
        std::fs::create_dir(&dir)?;
        let e = Entry::new(vm.clone(), None);
        // Before anybody can see it.
        e.ha.follow(&record);
        if let Err(err) = put(&e) {
            // We have just created this folder ourselves, and it would keep the number.
            let _ = std::fs::remove_dir_all(&dir);
            return Err(err);
        }
        self.vms.write().unwrap().insert(id, e.clone());
        Ok((e, brought))
    }

    fn packed(&self, vm: &Vm) -> Option<Value> {
        self.luggage(vm).ok().map(|l| json!(l))
    }

    async fn write_ours(&self, site: &Arc<Site>, vm: &Vm, mut copy: Copy, vars: Option<Vec<u8>>) -> Result<()> {
        self.free_in(site).await?;
        copy.owner = self.storage.server().into();
        copy.owner_name = System::host_name().unwrap_or_else(|| "another node".into());
        for d in vm.disks.iter().filter_map(|d| d.place.as_ref()) {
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
            copy.vm = Some(vm.clone());
        }
        let (dir, server) = (folder(site, vm.id, vm.identity.as_deref().unwrap_or_default()), self.storage.server().to_string());
        let done = aside(LIMIT, move || write_copy(&dir, &copy, vars.as_deref(), &server)).await;
        done.ok_or_else(|| Error::conflict(format!("{} does not answer", storage::capital(&site.words()))))?.map_err(|e| Error::conflict(format!("Its shared configuration could not be written: {e:#}")))
    }

    /// Leaves in the shared location what another node needs, or word that none may start it.
    pub(super) async fn publish(&self, e: &Entry, epoch: u64) -> Result<()> {
        e.require_read()?;
        let mut last = e.ha.copied.lock().await;
        let (vm, r) = (e.vm(), self.record_of(e));
        if self.unshareable(&vm).await.is_some() {
            return self.withdraw_as(e, epoch.max(r.epoch)).await;
        }
        let first = vm.disks[0].place.as_ref().map(|p| p.location.clone());
        let site = self.storage.site(first.as_deref())?;
        let uefi = vm.settings.firmware == Firmware::Uefi;
        let vars = if uefi { steady_vars(&qemu::vars_path(&self.vm_dir(vm.id)))? } else { None };
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let sizes = if uefi { self.firmware(&vm.settings).ok().map(|(c, v)| (size(c), qemu::template_len(v))) } else { None };
        // Where it came from, it may have been protected before locks were asked for.
        let needs_locks = match &r.shared {
            Some(_) => r.needs_locks,
            None => !matches!(self.look_for(vm.id, &r.identity).await.0, Some((_, c)) if c.withdrawn.is_none() && !c.needs_locks),
        };
        if r.shared.as_deref() != Some(site.mark()) {
            self.ha.save(vm.id, Record { shared: Some(site.mark().into()), needs_locks, ..r })?;
        }
        // If this node does not have them either, the others are not asked for more.
        let needs_locks = needs_locks && !self.any_without_locks(&vm).await;
        // From before writing: what changes meanwhile is told the next time.
        let (stamp, rules, failed) = (self.stamp(e, &vm, epoch), self.packed(&vm), e.failed.lock().unwrap().clone());
        self.write_ours(&site, &vm, Copy { epoch, vars: vars.as_deref().map(name_of), uefi: sizes, rules, failed, needs_locks, ..Default::default() }, vars).await?;
        *last = Some(stamp);
        Ok(())
    }

    async fn any_without_locks(&self, vm: &Vm) -> bool {
        for d in vm.disks.iter().filter_map(|d| d.place.as_ref()) {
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
        format!("{epoch} {vars:?} {} {} {} {:?}", serde_json::to_string(vm).unwrap_or_default(), json!(self.packed(vm)), json!(*e.failed.lock().unwrap()), self.loose_places(vm))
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
            if old && r.marked && e.require_read().is_ok() && e.runtime().is_some() && this.unshareable(&e.vm()).await.is_none()
                && let Err(err) = this.publish(&e, r.epoch).await
            {
                eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
            }
        });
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
            (Some((_, c)), _) if c.owner != self.storage.server() && c.epoch >= epoch => return Err(Error::conflict(format!("It belongs to {} now", c.owner_name))),
            (Some((_, c)), _) if c.withdrawn.is_some() && c.epoch == epoch => {}
            (_, Some(trouble)) => return Err(Error::conflict(storage::capital(&trouble))),
            _ => {
                let why = "it is not protected there now, or its disks are not shared".to_string();
                self.write_ours(&site, &vm, Copy { epoch, withdrawn: Some(why), rules: self.packed(&vm), ..Default::default() }, None).await?;
            }
        }
        let r = self.record_of(e);
        self.ha.save(vm.id, Record { shared: None, ..r })?;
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
            (Some((_, c)), _) if c.owner != self.storage.server() && c.epoch > r.epoch => {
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
        self.release_id(vm.id).await?;
        if c.rules.is_some() {
            self.leave_rules(&vm);
        }
        self.tell(crate::audit::actions::TAKEN, vm.id, Some(&c.owner_name));
        let trash = self.data.join("vms").join(format!("{}{}", template::HIDDEN, crate::auth::random_hex(6)?));
        std::fs::rename(self.vm_dir(vm.id), &trash)?;
        self.vms.write().unwrap().remove(&vm.id);
        let r = self.record_of(e);
        self.ha.save(vm.id, Record { marked: false, shared: None, ..r })?;
        println!("Machine {} ({}) runs on {} now: its old description here was removed", vm.id, vm.settings.name, c.owner_name);
        let _ = std::fs::remove_dir_all(&trash);
        self.check_ports();
        Ok(())
    }

    pub async fn follow_shared(self: Arc<Self>) {
        self.adopt().await;
        self.ha.ready.store(true, Ordering::SeqCst);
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
                None => tokio::time::timeout(Duration::from_secs(3), self.unshareable(&vm)).await.unwrap_or_else(|_| Some("Its storage location does not answer".into())),
            };
            let loose = if e.ha.is_marked() && why.is_none() { self.loose_places(&vm) } else { vec![] };
            let risk = (!loose.is_empty()).then(|| format!("Only its deadline keeps two copies apart: {} {}", loose.join(", "), storage::NO_LOCKS));
            out.insert(vm.id, json!({ "name": vm.settings.name, "running": e.runtime().is_some(), "marked": e.ha.is_marked(), "alone": why, "risk": risk, "identity": vm.identity }));
        }
        json!(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
