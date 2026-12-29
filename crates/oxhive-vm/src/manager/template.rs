//! Copies of machines: full, or linked to the disks of a template.
//!
//! What a linked disk depends on is written in the disk itself, and that is where it is read
//! from every time: a separate record could say something else.

use super::backup::{Busy, Job, Occupied, blocking, end_stray};
use super::*;
use crate::seed::{Address, NewGuest, hostname_from};
use anyhow::bail;
use oxhive_keys::{DiskKey, Tag};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::Ordering;
use tokio::io::AsyncReadExt;

/// Folders of machines being built; at start, whatever is left of them is removed.
pub(super) const HIDDEN: &str = ".restore-";
/// Never used by copies: running machines need room for what they write.
pub(super) const RESERVE: u64 = 1 << 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewClone {
    #[serde(default)]
    pub id: Option<u32>,
    pub name: String,
    /// Shares the disks of the template and stores only the differences.
    #[serde(default)]
    pub linked: bool,
    /// By default, the one of the original with another host name.
    #[serde(default)]
    pub guest: Option<NewGuest>,
    /// One for all the disks or one for each; if empty, where those of the original are.
    #[serde(default)]
    pub locations: Vec<Option<String>>,
}

/// A machine being built. Unless it is adopted, nothing is left of it.
pub(super) struct Building(pub(super) PathBuf);

impl Building {
    /// Somebody else takes care of it.
    pub(super) fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Building {
    fn drop(&mut self) {
        if gone(&self.0) {
            return;
        }
        // On Windows, whoever is looking at a file, such as an antivirus, holds it for a moment.
        let dir = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            if !(0..60).any(|_| { std::thread::sleep(Duration::from_millis(500)); gone(&dir) }) {
                eprintln!("Warning: {} could not be deleted; it will be when Oxhive starts again", dir.display());
            }
        });
    }
}

fn gone(dir: &Path) -> bool {
    std::fs::remove_dir_all(dir).is_ok() || !dir.exists()
}

/// Closes a qemu-img left behind by a server that died: it would go on reading the original.
/// False if it may still be there.
pub(super) fn kill_stray_copy(dir: &Path) -> bool {
    let text = std::fs::read_to_string(dir.join("copy.pid")).unwrap_or_default();
    let (pid, target) = text.split_once('\n').unwrap_or((&text, ""));
    let Some(pid) = pid.trim().parse().ok().map(Pid::from_u32) else { return true };
    let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // A replicated disk is named in the middle of its options.
    let its = |a: &str| a.ends_with(target) || (storage::is_replicated(Path::new(target)) && a.contains(target));
    end_stray(pid, "qemu-img", |a| a.contains(&name) || (!target.is_empty() && its(a)))
}

/// The disk that `disk` was made from, if its header names one.
pub(crate) fn backing(disk: &Path) -> std::io::Result<Option<PathBuf>> {
    if storage::is_replicated(disk) {
        return Ok(None);
    }
    let mut f = std::fs::File::open(disk)?;
    let mut head = vec![];
    f.by_ref().take(20).read_to_end(&mut head)?;
    // Something that is not a qcow2 disk cannot be opened by its machine either.
    if head.len() < 20 || !head.starts_with(b"QFI\xfb") {
        return Ok(None);
    }
    let at = u64::from_be_bytes(head[8..16].try_into().unwrap());
    let len = u32::from_be_bytes(head[16..20].try_into().unwrap());
    if at == 0 || len == 0 {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(at))?;
    let mut name = vec![];
    f.take(len.min(1023) as u64).read_to_end(&mut name)?;
    Ok(Some(disk.parent().unwrap_or(Path::new("")).join(String::from_utf8_lossy(&name).as_ref())))
}

/// The disks that those in `dir` were made from.
fn bases(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut tries = 0;
    loop {
        match bases_now(dir) {
            // One was deleted, or got its name, after listing them: what a move leaves goes on its own.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 10 && dir.exists() => tries += 1,
            // Windows denies access to a file for as long as its deletion lasts.
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && tries < 10 && dir.exists() => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            r => return r,
        }
    }
}

fn bases_now(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = vec![];
    for f in std::fs::read_dir(dir)? {
        let path = f?.path();
        if path.extension().is_none_or(|x| x != "qcow2") {
            continue;
        }
        out.extend(backing(&path)?);
    }
    Ok(out)
}

/// An image to copy to the file `to`, given as qemu-img options. They always name the
/// format: guessing it would let the contents choose.
pub(super) struct Copy {
    pub(super) to: PathBuf,
    pub(super) source: String,
    pub(super) size: u64,
    /// Also what is empty in it is written.
    pub(super) whole: bool,
    /// If it is encrypted.
    pub(super) opens: Option<qemu::Lock>,
    /// If it has to be.
    pub(super) key: Option<(DiskKey, Tag)>,
}

impl Copy {
    /// The options of qemu-img for the source and for the target.
    fn options(&self) -> (String, Vec<&'static str>) {
        let locked = if self.opens.is_some() { ",encrypt.key-secret=from" } else { "" };
        (format!("{}{locked}", self.source), if self.key.is_some() { vec!["-o", qemu::ENCRYPTED] } else { vec![] })
    }

    fn keys(&self) -> Vec<(&'static str, &DiskKey)> {
        self.opens.iter().map(|k| ("from", &**k)).chain(self.key.iter().map(|k| ("key", &k.0))).collect()
    }
}

/// The number in `(12.34/100%)`, the last one written by qemu-img.
fn percent(text: &str) -> Option<f64> {
    text.rsplit_once("/100%)")?.0.rsplit_once('(')?.1.trim().parse().ok()
}

/// Everything but what two machines cannot have at once.
pub(super) fn settings_for_copy(old: &Settings, name: String) -> Settings {
    let mut s = Settings { name, ..old.clone() };
    s.autostart = None;
    s.note.clear();
    for c in &mut s.networks {
        match &mut c.network {
            Network::User { forwards } => forwards.clear(),
            // They are of the original.
            Network::Named { addresses, .. } => addresses.clear(),
            Network::Bridge { .. } => {}
        }
    }
    s
}

impl Manager {
    // ---- Links ----

    /// Machines whose disks need those of `id`.
    fn dependents(&self, id: u32) -> anyhow::Result<Vec<u32>> {
        let own = std::fs::canonicalize(self.vm_dir(id))?;
        let vms: Vec<Vm> = self.entries().iter().map(|e| e.vm()).collect();
        let files = vms.iter().find(|v| v.id == id).and_then(|v| self.disk_files(v).ok()).unwrap_or_default();
        // Those in other locations are not looked at, because they may be absent.
        let recorded = |v: &&Vm| v.id != id && v.every_disk().any(|(_, d)| d.place.as_ref().is_some_and(|p| p.base == Some(id)));
        let mut out: Vec<u32> = vms.iter().filter(recorded).map(|v| v.id).collect();
        // Both forms are understood, relative and absolute. If it is gone, it is nobody's.
        let is_ours = |base: &PathBuf| {
            let base = storage::normal(base);
            files.contains(&base) || (!self.is_elsewhere(&base) && base.parent().and_then(|b| std::fs::canonicalize(b).ok()).is_some_and(|b| b == own))
        };
        for f in std::fs::read_dir(self.data.join("vms"))? {
            let dir = f?.path();
            // By folder rather than by machine: one with a damaged configuration still counts.
            let Some(other) = dir.file_name().and_then(|n| n.to_str()?.parse().ok()).filter(|o| *o != id) else { continue };
            match bases(&dir) {
                Ok(b) if b.iter().any(is_ours) => out.push(other),
                Ok(_) => {}
                // Deleted meanwhile.
                Err(_) if !dir.exists() => {}
                Err(e) => {
                    eprintln!("Warning: cannot tell what the disks of machine {other} depend on: {e}");
                    bail!("cannot tell whether another machine depends on this one; the server log says which");
                }
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    pub(super) fn require_unlinked(&self, id: u32) -> Result<()> {
        // Its disks may be in a location, and made from these.
        if self.entry(id).is_ok_and(|e| e.vm().template) && let Some(why) = self.unsure_of_disks() {
            return Err(Error::conflict(format!("{why}: they may need those of this template")));
        }
        if self.dependents(id)?.is_empty() {
            return Ok(());
        }
        // Without saying which: whoever asks may not be allowed to know about them.
        Err(Error::conflict("Other machines are linked to this one and use its disks"))
    }

    /// Neither a template nor the base of another machine: it can be started and changed.
    pub(super) fn require_free(&self, e: &Entry) -> Result<()> {
        let vm = e.vm();
        if vm.template {
            return Err(Error::conflict("This is a template: turn it back into a machine first"));
        }
        self.require_unlinked(vm.id)
    }

    /// The template this machine is linked to and the machines linked to it.
    pub async fn links(self: &Arc<Self>, id: u32) -> Result<Value> {
        let (this, vm) = (self.clone(), self.entry(id)?.vm());
        let links = blocking(move || {
            let recorded = vm.disks.iter().find_map(|d| d.place.as_ref()?.base);
            let base = recorded.or(bases(&this.vm_dir(id))?.first().and_then(|b| this.owner_of(b)).filter(|b| *b != id));
            let shared = this.entry(id).ok().and_then(|e| e.shared_with()).map(|s| s.original);
            let mut v = json!({ "template": base, "machines": this.dependents(id)? });
            if let Some(o) = shared {
                v["original"] = json!(o);
            }
            let copies = this.copies_of(&vm);
            if !copies.is_empty() {
                v["copies"] = json!(copies);
            }
            Ok(v)
        });
        Ok(links.await?)
    }

    pub async fn set_template(&self, id: u32, template: bool) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        // Before asking to switch it off: that would be for nothing.
        self.require_no_copies(&e.vm())?;
        e.require_stopped()?;
        e.require_arrived()?;
        let vm = e.vm();
        if template && vm.disks.is_empty() {
            return Err(Error::bad("A machine without disks cannot be a template"));
        }
        if template {
            vm.require_open("machines cannot be made from it yet")?;
        }
        self.require_unlinked(id)?;
        e.require_joined_or_new()?;
        if template {
            vm.require_no_devices("Templates do not start")?;
        }
        let mut vm = Vm { template, next: None, ..vm };
        if template {
            self.cancel_autostart(id);
            vm.settings.autostart = None;
        }
        self.save(&e, vm)?;
        if template {
            self.no_longer_apart(&e);
        }
        Ok(())
    }

    // ---- Initial guest configuration ----

    /// Applied by the guest the next time it starts; `None` removes it.
    pub async fn set_guest(&self, id: u32, new: Option<NewGuest>) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_stopped()?;
        self.require_free(&e)?;
        let vm = e.vm();
        let guest = match new {
            None => None,
            Some(new) => {
                let old = vm.guest.clone();
                Some(blocking(move || Ok(new.build(old.as_ref()))).await??)
            }
        };
        self.save(&e, Vm { guest, ..vm })?;
        let _ = std::fs::remove_file(qemu::seed_path(&self.vm_dir(id)));
        Ok(())
    }

    // ---- Copies ----

    pub(super) fn building(&self) -> Result<Building> {
        let dir = self.data.join("vms").join(format!("{HIDDEN}{}", crate::auth::random_hex(6)?));
        std::fs::create_dir(&dir)?;
        Ok(Building(dir))
    }

    /// An id whose network address no restored machine is using.
    pub(super) fn pick_new_id(&self, id: Option<u32>) -> Result<u32> {
        let taken: Vec<u32> = self.entries().iter().filter_map(|e| e.vm().address_of).collect();
        match id {
            Some(id) if taken.contains(&id) => Err(Error::conflict(format!("Another machine uses the network address of id {id}"))),
            Some(id) => self.pick_id(Some(id)),
            None if taken.is_empty() => self.pick_id(None),
            None => (MIN_ID..=MAX_ID).filter(|i| !taken.contains(i)).find_map(|i| self.pick_id(Some(i)).ok()).ok_or_else(|| Error::conflict("No free ids left")),
        }
    }

    pub(super) fn has_uuid(&self, uuid: Guid) -> bool {
        self.entries().iter().any(|e| e.vm().uuid == Some(uuid))
    }

    /// Turns what was built into a machine, in a single step.
    pub(super) async fn adopt_new(self: &Arc<Self>, dir: Building, mut vm: Vm, id: Option<u32>) -> Result<u32> {
        door::whole_machine(&mut vm)?;
        let had = self.had_by(&vm).unwrap_or_else(|e| {
            eprintln!("Warning: a copy of machine {} does not have its rules: {e:#}", vm.id);
            None
        });
        let _guard = self.create.lock().await;
        let id = self.pick_new_id(id)?;
        // One that comes from another platform brings its own, unless it is already here.
        let uuid = Some(match vm.uuid.filter(|u| !self.has_uuid(*u)) {
            Some(its) => its,
            None => Guid::new()?,
        });
        let mut vm = Vm { id, identity: None, address_of: None, template: false, next: None, devices: vec![], detached: vec![], generation: None, uuid, ..vm };
        self.new_macs(&mut vm);
        let _held = self.hold_disks(&vm)?;
        write_atomic(&dir.0.join("config.json"), &serde_json::to_vec_pretty(&vm)?)?;
        self.begin_number(id).await?;
        std::fs::rename(&dir.0, self.vm_dir(id))?;
        let e = Entry::new(vm, None);
        *e.arriving.write().unwrap() = arrive::read(&self.vm_dir(id));
        *e.apart.write().unwrap() = copy_live::read(&self.vm_dir(id));
        self.vms.write().unwrap().insert(id, e.clone());
        self.take_had(&e, had);
        // Its cards are known at once, also by the other nodes, and somebody can put them in a group.
        self.check_ports();
        Ok(id)
    }

    /// Creates a machine with the disks of a stopped one. Snapshots are not copied.
    pub async fn clone_vm(self: &Arc<Self>, id: u32, new: NewClone) -> Result<u32> {
        Ok(self.clone_as(id, new, false).await?.0)
    }

    /// If it is to be `modest`, without what puts the original before other machines, and says whether there was any.
    pub async fn clone_as(self: &Arc<Self>, id: u32, new: NewClone, modest: bool) -> Result<(u32, bool)> {
        self.clone_changed(id, new, |vm| Ok(modest && vm.settings.drop_favours())).await
    }

    /// `change` decides what it is, looking at the original with its turn taken, and says whether it left something out.
    pub(super) async fn clone_changed(self: &Arc<Self>, id: u32, new: NewClone, change: impl FnOnce(&mut Vm) -> Result<bool> + Send) -> Result<(u32, bool)> {
        // One full copy at a time, so as not to saturate the disks of the node.
        let _turn = if new.linked { None } else { Some(crate::tasks::waited(self.copy_turn.lock(), super::ONE_COPY).await) };
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        // The disks of a suspended one are still, and only read. Those of one that is returning to a snapshot are not.
        e.require_off()?;
        e.require_joined_or_new()?;
        if e.is_returning() {
            e.require_awake()?;
        }
        let old = e.vm();
        if new.linked {
            old.require_open("a linked machine would share them: make a full copy")?;
        }
        if new.linked && !old.template {
            return Err(Error::conflict("Only templates can have linked machines: turn it into one, or make a full copy"));
        }
        if new.id.is_some() {
            self.pick_new_id(new.id)?;
        }
        let mut changed = Vm { settings: settings_for_copy(&old.settings, new.name), ..old.clone() };
        let dropped = change(&mut changed)?;
        let (mut settings, first) = (changed.settings, changed.guest);
        if !self.without_returns().is_empty() {
            settings.give_back = None;
        }
        // Said before copying anything.
        door::whole_machine(&mut Vm { settings: settings.clone(), ..old.clone() })?;
        settings.validate()?;
        storage::check_choice(&new.locations, old.disks.len())?;
        let guest = match (new.guest, first) {
            (Some(g), before) => Some(blocking(move || Ok(g.build(before.as_ref()))).await??.for_a_copy()),
            (None, Some(g)) if g.network != Address::Dhcp => {
                return Err(Error::bad("The original has a fixed network address: give the copy its own initial configuration"));
            }
            (None, Some(g)) => Some(g.renewed(hostname_from(&settings.name))?),
            (None, None) => None,
        };
        // From here on it is `busy` that keeps the original still.
        let (_occupied, busy) = Occupied::new(&e, Job::Clone);
        drop(op);

        let (from, dir) = (self.vm_dir(id), self.building()?);
        if old.settings.firmware == Firmware::Uefi
            && let Ok(vars) = qemu::read_vars(&from)
        {
            write_atomic(&qemu::vars_path(&dir.0), &vars)?;
        }
        // The state of the TPM stays behind: it is the identity of the original. The copy gets a
        // new one on its first start.
        let originals = self.drives(&old).await?;
        let (mut files, mut disks) = (vec![], old.disks.clone());
        for (i, d) in disks.iter_mut().enumerate() {
            let same = d.place.as_ref().map(|p| p.location.clone());
            let location = storage::choice(&new.locations, i).cloned().unwrap_or(same);
            let mut file = self.allot(&dir.0, old.number(i), &settings.name, d.size_gib, location.as_deref(), d.encrypted).await?;
            if new.linked && let Some(p) = &mut file.place {
                p.base = Some(id);
            }
            d.place = file.place.clone();
            files.push(file);
        }
        if new.linked {
            // The disks of a template are in this node, and theirs could start in others.
            if originals.iter().map(|o| &o.path).chain(files.iter().map(|f| &f.path)).any(|p| storage::is_replicated(p)) {
                return Err(Error::conflict("Disks kept in several nodes cannot depend on others: make a full copy, or put the template and the machine in another location"));
            }
            for (original, file) in originals.iter().zip(&files) {
                self.create_image(&file.path, None, Some(&self.base_name(&original.path, &file.path)), None).await?;
            }
        } else {
            let mut sources = vec![];
            for ((o, f), d) in originals.iter().zip(&files).zip(&disks) {
                let key = if d.encrypted { Some(self.new_key(d.place.as_ref().map(|p| p.location.as_str())).await?) } else { None };
                sources.push(Copy { to: f.path.clone(), source: qemu::image_options(&o.path), size: d.size_gib << 30, whole: false, opens: o.key.clone(), key });
            }
            self.copy_images(&sources, &dir.0, &busy).await?;
        }
        // One of a template comes from disks that somebody prepared for it, and one with an initial configuration asks
        // for its address as itself. In NAT each one is alone.
        if !old.template && guest.is_none() && !copy_live::in_nat(&settings) {
            copy_live::set_apart(&dir.0, &settings)?;
        }
        Ok((self.adopt_new(dir, Vm { settings, guest, disks, uuid: None, ..old }, new.id).await?, dropped))
    }

    pub fn cancel_clone(&self, id: u32) -> Result<()> {
        match &*self.entry(id)?.busy.lock().unwrap() {
            Some(b) if b.job == Job::Clone => b.cancel(),
            _ => return Err(Error::conflict("This machine is not being copied")),
        }
        Ok(())
    }

    /// Copies images, only if they fit. `dir` is the folder of the machine being built.
    pub(super) async fn copy_images(&self, sources: &[Copy], dir: &Path, busy: &Busy) -> Result<()> {
        let mut needed: BTreeMap<&Path, u64> = BTreeMap::new();
        for c in sources {
            let ((source, options), keys) = (c.options(), c.keys());
            let args = ["measure", "--output=json", "-O", "qcow2"].into_iter().chain(options).chain(["--image-opts", &source]);
            let measure = qemu::img_with(&self.tools, &keys, args);
            let out = tokio::time::timeout(Duration::from_secs(300), measure).await.context("measuring the image takes too long")??;
            let sum = needed.entry(c.to.parent().context("no folder")?).or_insert(RESERVE);
            *sum = sum.saturating_add(serde_json::from_str::<Value>(&out)?["required"].as_u64().unwrap_or(0));
        }
        for (folder, needed) in needed {
            let free = self.free_beside(&folder.join("disk")).await?;
            if needed > free {
                return Err(Error::conflict(format!("Not enough free space: {} MiB are needed and there are {} MiB", needed >> 20, free >> 20)));
            }
        }
        busy.total.store(sources.iter().map(|c| c.size).sum(), Ordering::Relaxed);
        let mut before = 0;
        for c in sources {
            self.copy_image(c, dir, before, busy).await?;
            self.settle_image(&c.to, c.key.as_ref().map(|k| k.1.clone())).await?;
            before += c.size;
        }
        Ok(())
    }

    /// Reads again from the drive what `copy_images` made, and compares it with what it came from. For when that is going to be deleted.
    pub(super) async fn compare_images(&self, sources: &[Copy], dir: &Path, busy: &Busy) -> Result<()> {
        busy.done.store(0, Ordering::Relaxed);
        busy.comparing.store(true, Ordering::Relaxed);
        let mut before = 0;
        for c in sources {
            // Not what is still in memory: that would be right also if the drive did not keep it.
            #[cfg(target_os = "linux")]
            if !storage::is_replicated(&c.to) {
                let to = c.to.clone();
                let forget = move || Ok::<_, std::io::Error>(rustix::fs::fadvise(std::fs::File::open(to)?, 0, None, rustix::fs::Advice::DontNeed)?);
                storage::aside(Duration::from_secs(60), forget).await.context("the storage location does not answer")??;
            }
            let locked = if c.key.is_some() { ",encrypt.key-secret=key" } else { "" };
            let made = format!("{}{locked}", qemu::image_options(&c.to));
            let from = c.options().0;
            let args = ["compare", "-p", "--image-opts", &from, &made].map(std::ffi::OsStr::new).to_vec();
            match self.follow_img(c, args, dir, before, busy).await? {
                (Some(0), _) => before += c.size,
                (Some(1), _) => return Err(Error::conflict("The disk is not equal to the image that it was made from: the drive does not keep what is written to it. The image stays where it was")),
                (_, why) => return Err(anyhow::anyhow!("qemu-img: {why}").into()),
            }
        }
        Ok(())
    }

    async fn copy_image(&self, copy: &Copy, dir: &Path, before: u64, busy: &Busy) -> Result<()> {
        let Copy { to, whole, size, .. } = copy;
        let (source, options) = copy.options();
        let held = storage::hear(to, true).await?;
        // `writeback` because by default qemu-img does not make sure that the data reaches the disk.
        let into = qemu::image_options(to);
        let args: Vec<&std::ffi::OsStr> = if storage::is_replicated(to) {
            // It has to be there, and `create` is the only one that can make it. None of them is encrypted.
            self.create_image(to, Some(*size), None, None).await?;
            // Nobody has it open to hear of an error at the end, so each write says its own.
            ["convert", "-p", "-t", "writethrough", "-n", "--image-opts", &source, "--target-image-opts", &into].map(std::ffi::OsStr::new).to_vec()
        } else {
            let args = ["convert", "-p", "-t", "writeback", "-O", "qcow2"].into_iter().chain(options).chain(["--image-opts", &source]).map(std::ffi::OsStr::new);
            args.chain(whole.then_some(["-S", "0"].map(std::ffi::OsStr::new)).into_iter().flatten()).chain([to.as_os_str()]).collect()
        };
        let (code, message) = self.follow_img(copy, args, dir, before, busy).await?;
        if code != Some(0) {
            return Err(anyhow::anyhow!("qemu-img: {message}").into());
        }
        storage::kept(held, to).await
    }

    /// The same into a disk that is there already, and that nobody has written to. `opens` is the key of that disk.
    pub(super) async fn fill_image(&self, copy: &Copy, dir: &Path, busy: &Busy) -> Result<()> {
        let to = &copy.to;
        let into = format!("{}{}", qemu::image_options(to), if copy.opens.is_some() { ",encrypt.key-secret=from" } else { "" });
        // One kept in several nodes has nobody there to hear of an error at the end.
        let way = if storage::is_replicated(to) { "writethrough" } else { "writeback" };
        let held = storage::hear(to, false).await?;
        let args = ["convert", "-p", "-t", way, "-n", "--image-opts", &copy.source, "--target-image-opts", &into].map(std::ffi::OsStr::new).to_vec();
        let (code, message) = self.follow_img(copy, args, dir, 0, busy).await?;
        if code != Some(0) {
            return Err(anyhow::anyhow!("qemu-img: {message}").into());
        }
        storage::kept(held, to).await
    }

    /// Runs qemu-img with something that takes long, saying how far it is and until it is cancelled. How it ended, and what it said.
    async fn follow_img(&self, copy: &Copy, args: Vec<&std::ffi::OsStr>, dir: &Path, before: u64, busy: &Busy) -> Result<(Option<i32>, String)> {
        let Copy { to, size, .. } = copy;
        let (log, pid) = (dir.join("copy.log"), dir.join("copy.pid"));
        let mut cmd = Program::new(&self.tools.img, self.tools.confine, reach::image_tool(&self.tools.templates, &args).await?.0);
        qemu::img_args(&mut cmd, &copy.keys(), args)?;
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::fs::File::create(&log)?)
            .kill_on_drop(true);
        let (mut child, _) = cmd.spawn().await.context("could not run qemu-img")?;
        std::fs::write(&pid, format!("{}\n{}", child.id().unwrap_or(0), to.display()))?;
        let mut out = child.stdout.take().context("no output")?;
        let (mut text, mut buf, mut open, mut silent) = (String::new(), [0; 256], true, None);
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let status = loop {
            let stop = tokio::select! {
                n = out.read(&mut buf), if open => {
                    let n = n.unwrap_or(0);
                    open = n > 0;
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(p) = percent(&text) {
                        busy.done.store(before + (*size as f64 * p / 100.0) as u64, Ordering::Relaxed);
                        text.clear();
                    }
                    continue;
                }
                s = child.wait() => break s?,
                _ = tick.tick() => {
                    // A compressed image may turn out to be much larger than it said.
                    match self.free_beside(to).await {
                        _ if busy.cancelled() => "Copy cancelled".into(),
                        Ok(free) if free >= RESERVE => { silent = None; continue }
                        Ok(_) => "Not enough free space".into(),
                        // It may be only a moment.
                        Err(_) if silent.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(60) => continue,
                        Err(e) => e.message,
                    }
                }
            };
            // Waits for it to exit: its files can be deleted afterwards. Unless its drive does not
            // answer: then not even that is possible, and others are waiting for their turn.
            let _ = tokio::time::timeout(Duration::from_secs(20), child.kill()).await;
            return Err(Error::conflict(stop));
        };
        let message = String::from_utf8_lossy(&end_of(&log)).trim().to_string();
        for f in [log, pid] {
            let _ = std::fs::remove_file(f);
        }
        if busy.cancelled() {
            return Err(Error::conflict("Copy cancelled"));
        }
        Ok((status.code(), message))
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    fn new(v: Value) -> NewClone {
        serde_json::from_value(v).unwrap()
    }

    /// Writes to disk 0 of the stopped machine 100, as its guest would have done.
    async fn write(lab: &Lab, io: &[&str]) {
        lab.0.start(100).await.unwrap();
        for w in io {
            lab.guest(0, w).await;
        }
        lab.0.stop(100).await.unwrap();
    }

    fn folders(lab: &Lab) -> Vec<String> {
        let mut l: Vec<_> = std::fs::read_dir(lab.1.join("vms")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        l.sort();
        l
    }

    async fn message<T>(f: impl Future<Output = Result<T>>) -> String {
        f.await.err().expect("it must be refused").message
    }

    #[test]
    fn reads_the_progress_of_qemu_img() {
        assert_eq!(percent("    (0.00/100%)\r    (12.50/100%)\r"), Some(12.5));
        assert_eq!(percent("    (12.50/10"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_copy_is_another_machine() {
        let lab = Lab::new().await;
        write(&lab, &["write -P 3 5M 3M"]).await;
        std::fs::write(qemu::vars_path(&lab.0.vm_dir(100)), b"variables").unwrap();
        {
            let e = lab.0.entry(100).unwrap();
            let mut vm = e.vm();
            vm.settings.firmware = Firmware::Uefi;
            vm.settings.networks[0].network = Network::User { forwards: vec![crate::model::Forward { host: 2222, guest: 22 }] };
            vm.settings.autostart = Some(Default::default());
            lab.0.save(&e, vm).unwrap();
        }
        let id = lab.0.clone_vm(100, new(json!({ "name": "copy" }))).await.unwrap();
        lab.same_disks(100, id).await;
        let (old, copy) = (lab.0.entry(100).unwrap().vm(), lab.0.entry(id).unwrap().vm());
        assert_ne!(old.mac(&old.settings.networks[0]), copy.mac(&copy.settings.networks[0]));
        assert_eq!((copy.settings.name.as_str(), &copy.settings.networks[0].network, copy.settings.autostart), ("copy", &Network::default(), None), "ports are not published twice");
        assert_eq!(std::fs::read(qemu::vars_path(&lab.0.vm_dir(id))).unwrap(), b"variables");
        assert_eq!(folders(&lab), ["100", "101"]);
        let files: Vec<_> = std::fs::read_dir(lab.0.vm_dir(id)).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(files.len(), 4, "{files:?}");

        assert!(message(lab.0.clone_vm(100, new(json!({ "name": "x", "id": 101 })))).await.contains("in use"));
        assert!(message(lab.0.clone_vm(100, new(json!({ "name": "../x" })))).await.contains("Invalid name"));
        assert!(message(lab.0.clone_vm(100, new(json!({ "name": "x", "linked": true })))).await.contains("Only templates"));
        // Somebody restored elsewhere is still using the address of this id.
        let e = lab.0.entry(101).unwrap();
        let vm = Vm { address_of: Some(102), ..e.vm() };
        lab.0.save(&e, vm).unwrap();
        assert!(message(lab.0.clone_vm(100, new(json!({ "name": "x", "id": 102 })))).await.contains("network address"));
        assert_eq!(lab.0.clone_vm(100, new(json!({ "name": "x" }))).await.unwrap(), 103);
        assert_eq!(folders(&lab), ["100", "101", "103"]);

        // One made with that number has another card, from the beginning and when either is given one more.
        let settings = Settings { name: "own".into(), ..lab.0.entry(103).unwrap().vm().settings };
        assert_eq!(lab.0.create(Some(102), settings, vec![]).await.unwrap(), 102);
        let macs = |id: u32| { let v = lab.0.entry(id).unwrap().vm(); v.settings.networks.iter().map(|c| v.mac(c)).collect::<Vec<_>>() };
        // Of the number that it was told, one for each of its two cards.
        let old = ["52:54:00:00:00:66", "52:54:00:10:00:66"];
        assert_eq!(macs(101), old);
        let own = macs(102);
        assert!(own.len() == 2 && own.iter().all(|m| !old.contains(&m.as_str())), "{own:?}");
        for id in [101, 102] {
            let mut more = lab.0.entry(id).unwrap().vm().settings;
            more.networks.push(crate::model::Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::default() });
            lab.0.update(id, more, false).await.unwrap();
        }
        assert_eq!((macs(101).len(), macs(102).len()), (3, 3));
        assert!(macs(101)[..2] == old && macs(102)[..2] == own, "what they had stays: {:?} {:?}", macs(101), macs(102));
        assert!(macs(101).iter().all(|m| !macs(102).contains(m)), "{:?} {:?}", macs(101), macs(102));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_machine_cannot_be_copied_or_marked() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        assert!(message(lab.0.clone_vm(100, new(json!({ "name": "x" })))).await.contains("stopped"));
        assert!(message(lab.0.set_template(100, true)).await.contains("stopped"));
        lab.0.stop(100).await.unwrap();
        assert_eq!(folders(&lab), ["100"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_or_interrupted_copy_leaves_nothing() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.fill(0, 1, 1024).await;
        lab.0.stop(100).await.unwrap();
        let m = lab.0.clone();
        let task = tokio::spawn(async move { m.clone_vm(100, new(json!({ "name": "copy" }))).await });
        while lab.0.entry(100).unwrap().busy.lock().unwrap().is_none() {
            assert!(!task.is_finished());
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(lab.0.cancel_backup(100).is_err(), "there is no backup to cancel");
        assert!(message(lab.0.start(100)).await.contains("being copied"));
        assert!(message(lab.0.delete(100)).await.contains("being copied"));
        assert!(message(lab.0.resize_disk(100, 0, 9)).await.contains("being copied"));
        lab.0.cancel_clone(100).unwrap();
        assert!(message(async { task.await.unwrap() }).await.contains("cancelled"));
        assert_eq!(folders(&lab), ["100"]);

        // A server that died halfway, with qemu-img still at work.
        let dir = lab.1.join("vms").join(format!("{HIDDEN}dead"));
        std::fs::create_dir(&dir).unwrap();
        let from = format!("driver=qcow2,file.driver=file,file.filename={}", qemu::esc(&disk_path(&lab.0.vm_dir(100), 0)));
        let to = dir.join("disk-0.qcow2");
        let mut child = tokio::process::Command::new(&lab.0.tools.img).args(["convert", "-r", "1M", "-O", "raw", "--image-opts", &from]).arg(&to).spawn().unwrap();
        std::fs::write(dir.join("copy.pid"), child.id().unwrap().to_string()).unwrap();
        while !to.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(child.try_wait().unwrap().is_none());
        let second = Lab::open(&lab.1);
        assert_eq!((folders(&lab), second.list().len()), (vec!["100".into()], 1));
        // Here it is a child of ours, and on Linux whoever killed it has already collected its end.
        let ended = tokio::time::timeout(Duration::from_secs(5), child.wait()).await.expect("qemu-img is still at work");
        assert!(ended.map_or(true, |s| !s.success()));
        lab.0.clone_vm(100, new(json!({ "name": "copy" }))).await.unwrap();
        lab.same_disks(100, 101).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_template_cannot_change_while_others_depend_on_it() {
        let lab = Lab::new().await;
        let m = &lab.0;
        write(&lab, &["write -P 1 0 2M"]).await;
        m.snapshot_create(100, "old").await.unwrap();
        m.set_template(100, true).await.unwrap();
        let before: Vec<_> = (0..2).map(|i| std::fs::read(disk_path(&m.vm_dir(100), i)).unwrap()).collect();
        let settings = m.entry(100).unwrap().vm().settings;
        let refused = async |why: &str| {
            for (i, text) in [
                message(m.start(100)).await,
                message(m.update(100, settings.clone(), false)).await,
                message(m.add_disk(100, NewDisk { size_gib: 1, ..Default::default() })).await,
                message(m.resize_disk(100, 0, 5)).await,
                message(m.change_bus(100, 0, crate::model::Bus::Sata)).await,
                message(m.snapshot_create(100, "x")).await,
                message(m.snapshot_rollback(100, "old")).await,
                message(m.snapshot_delete(100, "old")).await,
                message(m.set_guest(100, None)).await,
            ]
            .into_iter()
            .enumerate()
            {
                assert!(text.contains(why), "{i}: {text}");
            }
        };
        refused("template").await;

        let id = m.clone_vm(100, new(json!({ "name": "linked", "linked": true }))).await.unwrap();
        let disk = disk_path(&m.vm_dir(id), 0);
        assert!(std::fs::metadata(&disk).unwrap().len() < 1 << 20, "it only stores differences");
        lab.same_disks(100, id).await;
        assert_eq!(m.links(id).await.unwrap(), json!({ "template": 100, "machines": [] }));
        assert_eq!(m.links(100).await.unwrap(), json!({ "template": null, "machines": [101] }));
        for text in [message(m.delete(100)).await, message(m.set_template(100, false)).await] {
            assert!(text.contains("are linked to this one"), "{text}");
        }
        // Even if the mark is lost, the disks say who needs them. Absolute paths count as well.
        let e = m.entry(100).unwrap();
        m.save(&e, Vm { template: false, ..e.vm() }).unwrap();
        refused("are linked to this one").await;
        let base = disk_path(&m.vm_dir(100), 0);
        let args = ["rebase", "-u", "-f", "qcow2", "-F", "qcow2", "-b"].map(AsRef::<std::ffi::OsStr>::as_ref);
        qemu::img(&m.tools, args.into_iter().chain([base.as_os_str(), disk.as_os_str()])).await.unwrap();
        std::fs::remove_file(disk_path(&m.vm_dir(id), 1)).unwrap();
        refused("are linked to this one").await;
        // Nor does it matter that its configuration cannot be read.
        std::fs::write(m.vm_dir(id).join("config.json"), "{").unwrap();
        assert!(message(m.delete(100)).await.contains("linked"));
        for (i, b) in before.iter().enumerate() {
            assert!(*b == std::fs::read(disk_path(&m.vm_dir(100), i)).unwrap(), "disk {i} has changed");
        }
        m.delete(id).await.unwrap();
        m.set_template(100, true).await.unwrap();
        m.set_template(100, false).await.unwrap();
        m.snapshot_rollback(100, "old").await.unwrap();
        m.delete(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_linked_machine_works_like_any_other() {
        let mut lab = Lab::new().await;
        write(&lab, &["write -P 1 0 4M"]).await;
        lab.0.set_template(100, true).await.unwrap();
        lab.0.clone_vm(100, new(json!({ "name": "linked", "linked": true }))).await.unwrap();

        // The links survive moving the data folder.
        let moved = lab.1.with_extension("moved");
        super::super::storage::tests::rename(&lab.1, &moved);
        lab.1 = moved;
        lab.0 = Lab::open(&lab.1);
        let m = lab.0.clone();
        let io = async |line: &str| {
            let e = m.entry(101).unwrap();
            e.qmp("human-monitor-command", Some(json!({ "command-line": format!("qemu-io disk0 \"{line}\"") }))).await.unwrap();
        };
        m.start(101).await.unwrap();
        io("write -P 2 1M 1M").await;
        m.snapshot_create(101, "live").await.unwrap();
        // Saved while running, with what comes from the template included.
        m.backup(101, false).await.unwrap();
        m.stop(101).await.unwrap();
        // And stopped.
        m.backup(101, false).await.unwrap();
        let stopped = lab.newest().await;
        assert_eq!((&stopped["read"], &stopped["added"]), (&json!(4 << 20), &json!(0)), "both copies hold the same");
        for id in m.backups().await.unwrap()["items"].as_array().unwrap() {
            let restored = m.restore_backup(id["id"].as_str().unwrap().into(), None, false, vec![]).await.unwrap();
            lab.same_disks(101, restored).await;
            assert_eq!(m.links(restored).await.unwrap(), json!({ "template": null, "machines": [] }), "it depends on nobody");
        }
        m.backup(100, false).await.unwrap();
        // A full copy does not depend on the template either.
        let full = m.clone_vm(101, new(json!({ "name": "full" }))).await.unwrap();
        lab.same_disks(101, full).await;
        assert_eq!(m.links(full).await.unwrap()["template"], Value::Null);

        // Its own disks change and go back without touching the template.
        m.start(101).await.unwrap();
        io("write -P 3 0 4M").await;
        m.stop(101).await.unwrap();
        m.resize_disk(101, 0, 2).await.unwrap();
        m.snapshot_rollback(101, "live").await.unwrap();
        assert_eq!(m.entry(101).unwrap().vm().disks[0].size_gib, 1);
        lab.same_disks(101, full).await;
        m.set_template(101, true).await.unwrap();
        let grandchild = m.clone_vm(101, new(json!({ "name": "chain", "linked": true }))).await.unwrap();
        lab.same_disks(101, grandchild).await;
        assert!(message(m.delete(101)).await.contains("linked"));
        for id in [grandchild, 101, 100] {
            m.delete(id).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn copies_configure_themselves_and_restored_machines_do_not() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let guest = |v: Value| serde_json::from_value::<NewGuest>(v).unwrap();
        let key = format!("ssh-ed25519 {}", "A".repeat(68));
        m.set_guest(100, Some(guest(json!({ "hostname": "lab", "user": "ana", "ssh_keys": [key], "password": "one two" })))).await.unwrap();
        let shown = |id: u32| serde_json::to_value(m.view(id).unwrap()).unwrap()["guest"].clone();
        let text = serde_json::to_string(&m.view(100).unwrap()).unwrap();
        assert!(!text.contains("$6$") && text.contains("\"password_set\":true"), "{text}");
        m.start(100).await.unwrap();
        let disc = std::fs::read(qemu::seed_path(&m.vm_dir(100))).unwrap();
        let has = |text: &str| disc.windows(text.len()).any(|w| w == text.as_bytes());
        assert!(has(shown(100)["instance_id"].as_str().unwrap()) && has("$6$rounds=") && !has("one two"));
        let blocks = m.entry(100).unwrap().qmp("query-block", None).await.unwrap();
        let seed = blocks.as_array().unwrap().iter().find(|b| b["device"] == "seed").unwrap();
        assert_eq!(seed["inserted"]["ro"], true);
        assert!(message(m.set_guest(100, None)).await.contains("stopped"));
        m.stop(100).await.unwrap();

        m.backup(100, false).await.unwrap();
        let backup = lab.newest().await["id"].as_str().unwrap().to_string();
        let restored = m.restore_backup(backup, None, false, vec![]).await.unwrap();
        assert_eq!(shown(restored), shown(100), "it is the same installation");
        let copy = m.clone_vm(100, new(json!({ "name": "web_2" }))).await.unwrap();
        assert_ne!(shown(copy)["instance_id"], shown(100)["instance_id"]);
        assert_eq!((&shown(copy)["hostname"], &shown(copy)["password_set"]), (&json!("web-2"), &json!(true)));

        let fixed = json!({ "hostname": "lab", "user": "ana", "network": { "mode": "static", "address": "192.0.2.5/24" } });
        m.set_guest(100, Some(guest(fixed))).await.unwrap();
        assert!(message(m.clone_vm(100, new(json!({ "name": "x" })))).await.contains("fixed network address"));
        let other = json!({ "name": "x", "guest": { "hostname": "x", "user": "eva", "network": { "mode": "static", "address": "192.0.2.6/24" } } });
        let copy = m.clone_vm(100, new(other)).await.unwrap();
        assert_eq!(shown(copy)["network"]["address"], "192.0.2.6/24");
        m.set_guest(100, None).await.unwrap();
        assert_eq!(shown(100), Value::Null);
    }
}
