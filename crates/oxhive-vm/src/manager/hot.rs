//! Changes a machine while it runs: its disc, its network cards and its disks.
//!
//! What a guest has to agree to is only done once it has. Until then the configuration says what
//! is there, and what was asked for waits in `next`, where it is never lost.
//!
//! A disk file that QEMU may have open is always written down, in `disks` or in `detached`: it goes
//! through `detached` on its way in and on its way out. So if we die halfway, comparing with QEMU
//! is enough to know what happened, and `settle_held` does it.

use super::storage::Spot;
use super::*;
use crate::model::{Boot, Bus, Card, Seat, check_iso_name};

/// For a guest to let go of a device. Linux needs a moment; Windows, one or two seconds.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 10 });
const OLD: &str = "It was started by an earlier version of Oxhive. Shut it down and start it once, and then this can change while it runs";
const ARM: &str = "Machines for ARM only change this when they start";
const FULL: &str = "It has no place left for another device: shut it down first. When it starts again it has more";
const ASLEEP: &str = "It is suspended: its hardware changes when it starts from zero";
const FIXED: &str = "It is where it was before Oxhive could change machines while they run, and it stays there so that its system does not see another machine";

/// What does not agree, for the moment, with the configuration of a running machine.
#[derive(Default)]
pub(super) struct Hot {
    look: AtomicBool,
    /// Devices whose guest was asked to let go of them and has not answered.
    leaving: Mutex<BTreeMap<String, Instant>>,
    /// Devices that it should have and are not there.
    absent: Mutex<Vec<String>>,
    /// The last time, the guest did not let the disc out.
    held: AtomicBool,
    /// The processors and the memory that the guest uses, if they are not those it should.
    cores: Mutex<Option<u32>>,
    memory_mib: Mutex<Option<u64>>,
}

impl Hot {
    pub(super) fn look(&self) {
        self.look.store(true, Ordering::SeqCst);
    }

    pub(super) fn forget(&self) {
        self.look.store(false, Ordering::SeqCst);
        self.held.store(false, Ordering::SeqCst);
        self.leaving.lock().unwrap().clear();
        self.absent.lock().unwrap().clear();
        *self.cores.lock().unwrap() = None;
        *self.memory_mib.lock().unwrap() = None;
    }

    pub(super) fn memory_in_use(&self) -> Option<u64> {
        *self.memory_mib.lock().unwrap()
    }

    pub(super) fn view(&self) -> Value {
        let leaving: Vec<_> = self.leaving.lock().unwrap().keys().cloned().collect();
        let (absent, held) = (self.absent.lock().unwrap().clone(), self.held.load(Ordering::SeqCst));
        let (cores, memory) = (*self.cores.lock().unwrap(), *self.memory_mib.lock().unwrap());
        if leaving.is_empty() && absent.is_empty() && !held && cores.is_none() && memory.is_none() {
            return Value::Null;
        }
        json!({ "leaving": leaving, "absent": absent, "disc_held": held, "cores": cores, "memory_mib": memory })
    }
}

/// Memory comes and goes in whole blocks. Linux cannot empty one if something in it cannot be moved,
/// and often a few are left like that for good: there is nothing to wait for, nor to tell anybody.
const LEFT_OVER_MIB: u64 = 16;

fn given_enough(asked: u64, given: u64) -> bool {
    given == asked || given > asked && given - asked <= LEFT_OVER_MIB
}

enum Step {
    Wait,
    Cores,
    Memory,
    Disc,
    /// Published ports of the card in this slot.
    Ports(u8),
    /// What it may do in its network, which QEMU knows nothing about.
    Rules(u8),
    Add(u8),
    Remove(u8),
    Replace(u8),
}

struct Change {
    text: String,
    step: Step,
    /// Why it waits, if it does.
    why: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Handing {
    from: u32,
    to: u32,
    disk: Detached,
    number: u8,
}

/// Why its devices cannot change while it runs, if they cannot.
fn old(vm: &Vm) -> &'static str {
    if vm.settings.arch() == Arch::Aarch64 { ARM } else { OLD }
}

/// A confined QEMU only has the doors to the network that it started with. The other kinds of
/// network do not need one: their interface is handed to it open.
fn shut(rt: Option<&Runtime>, n: &Network) -> Option<String> {
    let (Network::User { forwards }, Some(rt)) = (n, rt) else { return None };
    let c = rt.confinement.as_ref().filter(|c| c.level != Level::None)?;
    // Landlock looks at ports since this version.
    let ports = c.landlock.is_some_and(|v| v >= 4);
    match &rt.nat {
        None => Some("It is confined, and it started without permission to use the network of this node by itself".into()),
        Some(had) if ports && forwards.iter().any(|f| !had.contains(&f.host)) => Some("It is confined, and while it runs it can only publish the ports it started with".into()),
        _ => None,
    }
}

fn card_in(s: &Settings, slot: u8) -> Option<&Card> {
    s.networks.iter().find(|c| c.slot == Some(slot))
}

fn memory(mib: u64) -> String {
    // As the page asks for it, if it is short.
    if mib > 1024 && mib.is_multiple_of(256) || mib == 1024 { format!("{} GiB", mib as f64 / 1024.0) } else { format!("{mib} MiB") }
}

/// Everything that is not the same, in words. The page that asks before changing and the one that
/// says what is waiting have it from here. `drive`: whether its disc can be changed. `agent`: whether
/// the one inside answers.
fn differences(vm: &Vm, new: &Settings, drive: bool, rt: Option<&Runtime>, absent: &[String], agent: bool) -> Vec<Change> {
    let paused = rt.is_some_and(|r| r.status == "paused");
    let (old, mut out, shape) = (&vm.settings, vec![], vm.shape.unwrap_or_default());
    let old_why = self::old(vm);
    let agree = || paused.then(|| "It is paused, and its system has to take part".to_string());
    if old.cores != new.cores {
        let mut text = format!("{} core{} instead of {}", new.cores, if new.cores == 1 { "" } else { "s" }, old.cores);
        let why = match shape.cores {
            0 => Some("The processors are given when it starts".into()),
            _ if new.cores < old.cores => Some("Processors can be added while it runs, but not taken away".into()),
            most if new.cores > most => Some(format!("Until it starts again it can have {most} at most")),
            _ => agree(),
        };
        if why.is_none() && rt.is_some() && !agent {
            text += " (without the guest agent, they may have to be turned on inside)";
        }
        out.push(Change { text, step: Step::Cores, why });
    }
    if old.memory_mib != new.memory_mib {
        let text = format!("{} of memory instead of {}", memory(new.memory_mib), memory(old.memory_mib));
        let why = match shape.more_mib {
            0 => Some("The memory is given when it starts".into()),
            _ if new.memory_mib < shape.memory_mib => Some(format!("It started with {}, and while it runs it cannot have less", memory(shape.memory_mib))),
            more if new.memory_mib > shape.memory_mib + more => Some(format!("Until it starts again it can have {} at most", memory(shape.memory_mib + more))),
            _ if !(new.memory_mib - shape.memory_mib).is_multiple_of(qemu::MEMORY_BLOCK) => Some("While it runs, memory is given in pieces of 2 MiB".into()),
            _ => agree(),
        };
        out.push(Change { text, step: Step::Memory, why });
    }
    let mut wait = |text: String, why: &str| out.push(Change { text, step: Step::Wait, why: Some(why.into()) });
    if old.firmware != new.firmware {
        let name = |f| if f == Firmware::Uefi { "UEFI" } else { "Legacy BIOS" };
        wait(format!("{} instead of {}", name(new.firmware), name(old.firmware)), "The firmware only runs when it starts");
    }
    if old.secure_boot != new.secure_boot || old.tpm != new.tpm {
        wait("other startup protection".into(), "It is only used when it starts");
    }
    if old.boot != new.boot {
        wait(format!("boots first from {}", match new.boot { Boot::Disk => "the disk", Boot::Cdrom => "the disc", Boot::Device => "the devices of the node that it has" }), "It is only read when it starts");
    }
    if old.gives_back() != new.gives_back() {
        wait((if new.gives_back() { "gives its free memory back to the node" } else { "keeps its free memory" }).into(), "It takes a device that is there from when it starts");
    }
    if old.system != new.system {
        let windows = new.system == crate::model::System::Windows;
        wait((if windows { "prepared for Windows" } else { "no longer prepared for Windows" }).into(), "It is told when it starts");
    }
    if old.folders != new.folders {
        let names = |s: &Settings| s.folders.iter().flatten().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
        let text = if new.folders.is_none() { "without folders of the node".into() } else { format!("with {} of the node", names(new)) };
        wait(text, "They are there from when it starts");
    }
    if old.screen != new.screen {
        wait("another screen or pointer".into(), "They are there from when it starts");
    }
    if old.iso != new.iso {
        let name = |s: &Settings| s.iso.as_ref().map_or("no disc".into(), |i| format!("the disc {i}"));
        out.push(Change { text: format!("{} instead of {}", name(new), name(old)), step: Step::Disc, why: (!drive).then(|| old_why.into()) });
    }
    let ports = vm.shape.is_some_and(|s| s.ports > 0);
    let to_add = |c: &Card| if !ports { Some(old_why.to_string()) } else if vm.has_port(c.seat) { None } else if Seat::is_port(c.seat) { Some(FULL.into()) } else { Some(FIXED.into()) };
    let to_remove = |c: &Card| to_add(c).or_else(|| paused.then(|| "It is paused, and its system has to agree".into()));
    for (i, c) in old.networks.iter().enumerate() {
        let (name, slot) = (format!("network card {}", i + 1), c.slot.unwrap_or(0));
        let Some(n) = card_in(new, slot) else {
            out.push(Change { text: format!("{name} taken out"), step: Step::Remove(slot), why: to_remove(c) });
            continue;
        };
        let missing = absent.contains(&qemu::card_name(c));
        let (text, step, why) = match (&c.network, &n.network) {
            (a, b) if a == b && !missing => continue,
            (a, b) if a == b => (format!("{name} connected again"), Step::Replace(slot), to_add(c).or_else(|| shut(rt, a))),
            (Network::User { .. }, b @ Network::User { .. }) if !missing => (format!("other published ports in {name}"), Step::Ports(slot), shut(rt, b)),
            (Network::Named { network: a, .. }, Network::Named { network: b, .. }) if a == b && !missing => (format!("other rules for {name}"), Step::Rules(slot), None),
            (_, b) => (format!("{name} in {}, which cuts off what is using it", b.describe()), Step::Replace(slot), to_remove(c).or_else(|| shut(rt, b))),
        };
        out.push(Change { text, step, why });
    }
    for n in new.networks.iter().filter(|n| card_in(old, n.slot.unwrap_or(0)).is_none()) {
        out.push(Change { text: format!("a new network card in {}", n.network.describe()), step: Step::Add(n.slot.unwrap_or(0)), why: to_add(n).or_else(|| shut(rt, &n.network)) });
    }
    out
}

/// What waits for the next start, in words.
pub(super) fn changes(vm: &Vm) -> Vec<String> {
    vm.next.as_ref().map(|n| differences(vm, n, true, None, &[], false).into_iter().map(|c| c.text).collect()).unwrap_or_default()
}

fn conflict<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::conflict(why.into()))
}

impl Entry {
    pub(super) fn is_on(&self) -> bool {
        self.runtime().is_some()
    }

    /// The text console of QEMU, for what has no other way. Only with text of ours.
    async fn console(&self, line: String) -> Result<String> {
        let said = self.qmp("human-monitor-command", Some(json!({ "command-line": line }))).await?;
        Ok(said.as_str().unwrap_or_default().trim().to_string())
    }

    /// What QEMU calls a file that it is going to open. A confined one cannot open what was not
    /// there when it started, so it is handed open, until `take_files`.
    async fn give_file(&self, node: &str, file: &Path, direct: bool, read_only: bool) -> Result<String> {
        if !cfg!(target_os = "linux") {
            return Ok(file.to_string_lossy().into_owned());
        }
        let given = self.qmp("add-fd", Some(json!({ "opaque": node, "file": file, "direct": direct, "read-only": read_only }))).await?;
        Ok(given["filename"].as_str().context("QEMU did not take the file")?.into())
    }

    /// The same with a disk and those it was made from, in order, each with its driver. Those are of
    /// others too, and only to be read.
    pub(super) async fn give_disk(&self, node: &str, drive: &qemu::Drive) -> Result<Vec<(&'static str, String)>> {
        let mut files = vec![];
        for path in std::iter::once(&drive.path).chain(&drive.bases) {
            files.push((storage::driver_of(path), self.give_file(node, path, drive.direct, path != &drive.path).await?));
        }
        Ok(files)
    }

    /// Those that were handed for the nodes whose name starts like this, which are closed already.
    pub(super) async fn take_files(&self, node: &str) -> Result<()> {
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let sets = self.qmp("query-fdsets", None).await?;
        let ours = |s: &&Value| s["fds"].as_array().is_some_and(|l| l.iter().any(|f| f["opaque"].as_str().is_some_and(|o| o.starts_with(node))));
        for set in sets.as_array().into_iter().flatten().filter(ours) {
            self.qmp("remove-fd", Some(json!({ "fdset-id": set["fdset-id"] }))).await?;
        }
        Ok(())
    }

    /// Names of the devices that have one.
    pub(super) async fn devices(&self) -> Result<Vec<String>> {
        let all = self.qmp("qom-list", Some(json!({ "path": "/machine/peripheral" }))).await?;
        Ok(all.as_array().into_iter().flatten().filter_map(|d| d["name"].as_str().map(Into::into)).collect())
    }

    /// Asks the guest to let go of a device and waits for it. `of` is `disk2` or `net1`.
    async fn unplug(&self, of: &str) -> Result<()> {
        let id = qemu::device_name(of);
        if !self.devices().await?.contains(&id) {
            return Ok(());
        }
        if self.qmp("query-status", None).await?["status"] != "running" {
            return conflict("The machine is paused, and its system has to agree: resume it first");
        }
        self.hot.leaving.lock().unwrap().insert(of.into(), Instant::now());
        match self.qmp("device_del", Some(json!({ "id": id }))).await {
            Err(e) if !e.message.contains("process of unplug") && !e.message.contains("not found") => {
                self.hot.leaving.lock().unwrap().remove(of);
                return Err(e);
            }
            _ => {}
        }
        let asked = Instant::now();
        while asked.elapsed() < PATIENCE {
            if !self.devices().await?.contains(&id) {
                self.hot.leaving.lock().unwrap().remove(of);
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        conflict("Its system has not let go of it yet, so it is still connected. That can be because a program inside is using it, because it is starting, or because it does not know how to do it. If it lets go later, or restarts, it is taken out then")
    }

    /// In MiB, besides what it started with: what it was offered and what its guest has taken.
    pub(super) async fn more_memory(&self) -> Result<(u64, u64)> {
        let all = self.qmp("query-memory-devices", None).await?;
        let ours = all.as_array().into_iter().flatten().map(|d| &d["data"]).find(|d| d["id"] == qemu::MEMORY);
        let mib = |k: &str| ours.and_then(|d| d[k].as_u64()).map(|b| b >> 20);
        mib("requested-size").zip(mib("size")).ok_or_else(|| anyhow::anyhow!("QEMU does not say how much memory it has").into())
    }

    async fn plan(&self, new: &Settings) -> Result<Vec<Change>> {
        let vm = self.vm();
        let drive = vm.settings.iso == new.iso || !self.is_on() || self.disc_drive().await?.is_some();
        let absent = self.hot.absent.lock().unwrap().clone();
        let agent = self.guest_view().is_some_and(|g| g["state"] == "up");
        Ok(differences(&vm, new, drive, self.runtime().as_ref(), &absent, agent))
    }

    /// The CD drive, as QEMU calls it, and what it says of it.
    async fn disc_drive(&self) -> Result<Option<(String, Value)>> {
        let all = self.qmp("query-block", None).await?;
        let ours = |b: &&Value| b["qdev"] == qemu::DISC || b["device"] == "cd";
        Ok(all.as_array().into_iter().flatten().find(ours).and_then(|b| Some((b["qdev"].as_str()?.to_string(), b.clone()))))
    }

    /// Why another node could not build the same machine now.
    pub(super) fn why_not_leave(&self) -> Vec<String> {
        let mut no = vec![];
        let n = self.vm().detached.len();
        if n > 0 {
            no.push(format!("It has {n} detached disks, which would stay behind: attach them or delete them first"));
        }
        if let Some(g) = self.runtime().and_then(|r| r.folders.first().cloned()) {
            no.push(format!("It sees the folder {} of this node, which stays here: shut it down first. In the other node it does not start until its folders are accepted there or taken away", g.name));
        }
        no.extend(self.unsettled());
        no
    }

    /// Why its settings do not say what its QEMU has now.
    pub(super) fn unsettled(&self) -> Vec<String> {
        let mut no = vec![];
        if self.is_on() {
            for of in self.hot.leaving.lock().unwrap().keys() {
                no.push(format!("Its system was asked to let go of {of} and has not done it yet: wait for it, or restart it"));
            }
            for of in self.hot.absent.lock().unwrap().iter() {
                no.push(format!("Its system took out {of}, which its settings still have: restart the machine from here first"));
            }
        }
        no
    }
}

impl Manager {
    // ---- What QEMU has and what is written down ----

    /// The machines where something may have changed by itself.
    pub(super) fn settle_devices_soon(self: &Arc<Self>) {
        for e in self.entries().into_iter().filter(|e| e.hot.look.swap(false, Ordering::SeqCst)) {
            let this = self.clone();
            tokio::spawn(async move {
                let Ok(_op) = e.op.try_lock() else { return e.hot.look() };
                if e.is_on() && (e.require_idle().is_err() || this.settle_held(&e).await.is_err()) {
                    e.hot.look();
                }
            });
        }
    }

    /// Leaves written down what QEMU really has, whoever changed it: the guest can also take a
    /// device out by itself. With `op` held, and running.
    async fn settle_held(&self, e: &Entry) -> Result<()> {
        let mut vm = e.vm();
        let blocks = e.qmp("query-block", None).await?;
        let block = |name: &str| blocks.as_array().into_iter().flatten().find(|b| b["device"] == name && !b["inserted"].is_null());
        let mut changed = false;
        for i in 0..vm.disks.len() {
            let size = block(&qemu::disk_name(&vm, i)).and_then(|b| b["inserted"]["image"]["virtual-size"].as_u64()).map(|b| b.div_ceil(1 << 30));
            if let Some(size) = size.filter(|s| *s != vm.disks[i].size_gib) {
                vm.disks[i].size_gib = size;
                changed = true;
            }
        }
        if vm.shape.is_none() {
            return if changed { self.save(e, vm) } else { Ok(()) };
        }
        changed |= self.settle_size(e, &mut vm).await?;
        let devices = e.devices().await?;
        let there = |of: &str| devices.contains(&qemu::device_name(of));
        let mut absent: Vec<_> = vm.settings.networks.iter().map(qemu::card_name).filter(|c| !there(c)).collect();
        for d in vm.detached.clone() {
            let number = d.disk.number.unwrap_or(0);
            let name = format!("disk{number}");
            if there(&name) && d.disk.seat.is_some() {
                // We died between connecting it and saying so.
                vm.detached.retain(|x| x.disk.number != d.disk.number);
                vm.insert_disk(d.disk);
                changed = true;
            } else if block(&name).is_some() || d.disk.seat.is_some() {
                self.close_disk(e, vm.id, number.into(), &d.disk).await?;
                vm.detached.iter_mut().filter(|x| x.disk.number == d.disk.number).for_each(|x| x.disk.seat = None);
                changed |= d.disk.seat.is_some();
            }
        }
        let gone: Vec<usize> = (0..vm.disks.len()).filter(|i| Seat::is_port(vm.disks[*i].seat) && !there(&qemu::disk_name(&vm, *i))).map(|i| vm.number(i)).collect();
        for number in gone {
            if e.ha.is_marked() {
                // Other nodes may start it, and with all its disks.
                absent.push(format!("disk{number}"));
                continue;
            }
            let i = vm.position(number)?;
            self.close_disk(e, vm.id, number, &vm.disks[i]).await?;
            take_out(&mut vm, i);
            changed = true;
        }
        e.hot.leaving.lock().unwrap().retain(|of, _| there(of));
        *e.hot.absent.lock().unwrap() = absent;
        if changed { self.save(e, vm) } else { Ok(()) }
    }

    /// Makes sure that QEMU no longer has the file of a disk without a device.
    async fn close_disk(&self, e: &Entry, id: u32, number: usize, disk: &Disk) -> Result<()> {
        let (name, file) = (format!("disk{number}"), self.file_of(id, number, disk)?);
        let moved = format!("{name}-");
        for i in 0..50 {
            let nodes = e.qmp("query-named-block-nodes", Some(json!({ "flat": true }))).await?;
            let nodes = nodes.as_array().cloned().unwrap_or_default();
            let ours = |n: &&Value| n["node-name"].as_str().is_some_and(|n| n.starts_with(&moved)) || n["file"].as_str().is_some_and(|f| Path::new(f) == file);
            let open: Vec<&Value> = nodes.iter().filter(ours).collect();
            if open.is_empty() {
                return e.take_files(&moved).await;
            }
            if i == 0 {
                // It goes with its device, unless the device never came.
                e.console(format!("drive_del {name}")).await?;
            }
            for n in open.iter().filter_map(|n| n["node-name"].as_str()).filter(|n| n.starts_with(&moved)) {
                let _ = e.qmp("blockdev-del", Some(json!({ "node-name": n }))).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(anyhow::anyhow!("QEMU still has the file of disk {number} open").into())
    }

    // ---- Disks ----

    /// With `op` held. Afterwards what is written down is what there is.
    pub(super) async fn require_changeable_disks(&self, e: &Entry) -> Result<()> {
        e.require_idle()?;
        e.require_awake()?;
        self.require_free(e)?;
        e.require_arrived()?;
        self.require_decided(e)?;
        self.require_none_given(e.vm().id)?;
        if e.ha.is_marked() {
            return conflict("Other nodes may start this machine, which is protected by high availability, with the disks it has: remove its protection first");
        }
        if e.is_on() { self.settle_held(e).await } else { Ok(()) }
    }

    /// Whether one more disk can be connected to it now.
    pub(super) fn check_room_for(&self, e: &Entry, disk: &Disk) -> Result<()> {
        let vm = e.vm();
        if vm.encrypted().is_some_and(|c| c != disk.encrypted) {
            return conflict(format!("{ALL_OR_NONE}: the ones of this machine {}, and this one {}", if disk.encrypted { "are not" } else { "are" }, if disk.encrypted { "is" } else { "is not" }));
        }
        if vm.disks.len() >= MAX_DISKS {
            return Err(Error::bad(format!("At most {MAX_DISKS} disks")));
        }
        if !e.is_on() {
            return Ok(());
        }
        if vm.shape.is_none_or(|s| s.ports == 0) {
            return conflict(old(&vm));
        }
        if disk.bus == Bus::Sata {
            return conflict("A SATA disk can only be connected with the machine off: shut it down, or connect it as VirtIO");
        }
        if vm.has_port(vm.free_port()) { Ok(()) } else { conflict(FULL) }
    }

    /// Connects one of its detached disks. With `op` held and `require_changeable_disks`.
    pub(super) async fn attach_held(&self, e: &Entry, number: usize) -> Result<()> {
        let mut vm = e.vm();
        let at = vm.detached.iter().position(|d| d.disk.number.map(usize::from) == Some(number)).ok_or_else(|| Error::not_found("That detached disk does not exist"))?;
        self.check_room_for(e, &vm.detached[at].disk)?;
        // Those that never started since places are recorded.
        vm.settle_seats();
        vm.detached[at].disk.seat = if vm.detached[at].disk.bus == Bus::Virtio { vm.free_port() } else { None };
        if e.is_on() {
            // Its place is written down first: if we die now, this is how it is recognised.
            self.save(e, vm.clone())?;
        }
        let mut done = vm.clone();
        let disk = done.detached.remove(at).disk;
        let i = done.insert_disk(disk);
        if e.is_on() && let Err(err) = self.plug_disk(e, &done, i).await {
            e.hot.look();
            vm.detached[at].disk.seat = None;
            self.close_disk(e, vm.id, number, &vm.detached[at].disk).await?;
            self.save(e, vm)?;
            return Err(err);
        }
        #[cfg(test)]
        if tests::dies("plugged") {
            return conflict("dead");
        }
        // QEMU has it already. If this fails, its place says so until it is settled.
        self.save(e, done).inspect_err(|_| e.hot.look())
    }

    async fn plug_disk(&self, e: &Entry, vm: &Vm, i: usize) -> Result<()> {
        let drive = self.drive(vm.number(i), self.disk_file(vm, i)?).await?;
        self.check_encrypted(vm.number(i), &vm.disks[i], &drive)?;
        let node = format!("{}-{}", qemu::disk_name(vm, i), crate::auth::random_hex(4)?);
        let files = e.give_disk(&node, &drive).await?;
        let key = qemu::key_name(&node);
        if let Some(k) = &drive.key {
            e.qmp("object-add", Some(json!({ "qom-type": "secret", "id": key, "data": *k.reveal() }))).await?;
        }
        let said = e.console(format!("drive_add 0 {}", qemu::quoted(&qemu::disk_drive_live(vm, i, &drive, &node, &files)))).await;
        if drive.key.is_some() {
            // Open or not, it is not asked for again.
            e.qmp("object-del", Some(json!({ "id": key }))).await?;
        }
        let said = said?;
        if said != "OK" {
            return conflict(format!("QEMU could not open the disk: {said}"));
        }
        // Before its system can use it.
        e.pace_disks().await?;
        e.qmp("device_add", Some(qemu::as_command(&qemu::disk_device(vm, i)))).await.map(drop)
    }

    /// Where the guest says that it uses a disk, if it has an agent.
    async fn mounted(&self, e: &Entry, number: usize) -> Vec<String> {
        let name = format!("disk{number}");
        let all = self.ask_guest(e, "guest-get-fsinfo", None).await.unwrap_or_default();
        let on = |f: &&Value| f["disk"].as_array().is_some_and(|l| l.iter().any(|d| d["serial"] == name));
        all.as_array().into_iter().flatten().filter(on).filter_map(|f| crate::agent::text(&f["mountpoint"])).take(5).collect()
    }

    /// The disk stays as it is, kept by its machine. `sure`: even if its system says that it is using it.
    pub async fn detach_disk(&self, id: u32, number: usize, sure: bool) -> Result<()> {
        let e = self.entry(id)?;
        self.settle_handing().await?;
        let _op = self.turn_of(&e).await?;
        self.require_changeable_disks(&e).await?;
        let vm = e.vm();
        self.require_no_copies(&vm)?;
        let i = vm.position(number)?;
        if e.is_on() {
            if vm.shape.is_none() {
                return conflict(old(&vm));
            }
            if !Seat::is_port(vm.disks[i].seat) {
                return conflict(match vm.disks[i].bus {
                    Bus::Sata => "A SATA disk can only be taken out with the machine off: shut it down first",
                    Bus::Virtio if number == 0 => "The first disk, which usually has the system, can only be taken out with the machine off: shut it down first",
                    Bus::Virtio => FIXED,
                });
            }
            let used = if sure { vec![] } else { self.mounted(&e, number).await };
            if !used.is_empty() {
                return conflict(format!("Its system is using it in {}. What it has not written yet would be lost: unmount it there first", used.join(", ")));
            }
            e.unplug(&format!("disk{number}")).await?;
            #[cfg(test)]
            if tests::dies("unplugged") {
                return conflict("dead");
            }
            // The same as if the guest had done it by itself.
            return self.settle_held(&e).await;
        }
        let mut vm = vm;
        vm.settle_seats();
        take_out(&mut vm, i);
        self.save(&e, vm)
    }

    /// To its own machine or to another one of this node.
    pub async fn attach_disk(self: &Arc<Self>, id: u32, number: usize, to: Option<u32>) -> Result<()> {
        let from = self.entry(id)?;
        self.settle_handing().await?;
        let Some(to) = to.filter(|t| *t != id) else {
            let _op = self.turn_of(&from).await?;
            self.require_changeable_disks(&from).await?;
            return self.attach_held(&from, number).await;
        };
        let other = self.entry(to)?;
        // There is one journal. And always in the same order, or two of these could wait for each other.
        let _one = self.giving.lock().await;
        let (first, second) = if id < to { (&from, &other) } else { (&other, &from) };
        let (_a, _b) = (self.turn_of(first).await?, self.turn_of(second).await?);
        self.require_changeable_disks(&from).await?;
        self.require_changeable_disks(&other).await?;
        let vm = from.vm();
        let disk = vm.detached.iter().find(|d| d.disk.number.map(usize::from) == Some(number)).ok_or_else(|| Error::not_found("That detached disk does not exist"))?.clone();
        self.check_room_for(&other, &disk.disk)?;
        // Also proves that it is there.
        let drive = self.drive(number, self.file_of(id, number, &disk.disk)?).await?;
        if !self.disk_snapshots(&drive.path).await?.is_empty() {
            return conflict("This disk has snapshots of its machine, which mean nothing in another one: attach it back, delete them, and then try again");
        }
        let new = other.vm().free_number(disk.disk.bus)?;
        // A file with that name may be waiting to be deleted.
        self.clean_leftovers().await;
        let target = self.file_of(to, new.into(), &disk.disk)?;
        if disk.disk.place.is_none() && target.exists() {
            return conflict(format!("{} already exists", target.display()));
        }
        if let Some(h) = self.handing()? {
            return conflict(format!("Another disk, of machine {}, is still being given to machine {}: {}", h.from, h.to, self.until_given(&h)));
        }
        // Never on the list of what is cleaned: if this is left halfway, it is the only copy.
        write_atomic(&self.data.join("handing.json"), &serde_json::to_vec(&Handing { from: id, to, disk, number: new })?)?;
        self.finish_handing()?;
        self.attach_held(&other, new.into()).await
    }

    fn handing(&self) -> Result<Option<Handing>> {
        let journal = self.data.join("handing.json");
        match std::fs::read(&journal) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            text => Ok(Some(serde_json::from_slice(&text?).with_context(|| format!("damaged file: {}", journal.display()))?)),
        }
    }

    /// Of the two machines of a disk that was left halfway between them.
    pub(super) fn require_none_given(&self, id: u32) -> Result<()> {
        match self.handing()? {
            Some(h) if h.from == id || h.to == id => conflict(format!("Disk {} of machine {} is being given to machine {}, and that is not finished: {}", h.disk.disk.number.unwrap_or(0), h.from, h.to, self.until_given(&h))),
            _ => Ok(()),
        }
    }

    fn until_given(&self, h: &Handing) -> String {
        self.gift_waits(h).unwrap_or("try again in a moment".into())
    }

    /// What it waits for, if a person has to do something first.
    fn gift_waits(&self, h: &Handing) -> Option<String> {
        if let Some(id) = [h.from, h.to].into_iter().find(|id| self.entry(*id).is_ok_and(|e| e.require_read().is_err())) {
            return Some(format!("it waits until the files of machine {id} can be read"));
        }
        // With an old copy of its configuration it would keep the disk, and both would have it.
        let old = usize::from(h.disk.disk.number.unwrap_or(0));
        self.entry(h.from).is_ok_and(|e| e.vm().position(old).is_ok())
            .then(|| format!("the configuration of machine {} still has disk {old}, so it is an old copy. Bring a newer one back, or take that disk out of it", h.from))
    }

    /// For the log: a gift that nobody finishes until a person does something.
    pub(super) fn waiting_gift(&self) -> Option<String> {
        self.handing().ok()?.and_then(|h| self.gift_waits(&h))
    }

    /// What was left halfway without dying, before doing anything else with disks. Without any lock held.
    pub(super) async fn settle_handing(&self) -> Result<()> {
        let _one = self.giving.lock().await;
        let Some(h) = self.handing()? else { return Ok(()) };
        let (a, b) = (self.entry(h.from.min(h.to))?, self.entry(h.from.max(h.to))?);
        // It waits for a person, and the rest that is done with disks does not wait for it,
        // except giving another one. Nobody cleans that disk meanwhile.
        if self.gift_waits(&h).is_some() {
            return Ok(());
        }
        let (_a, _b) = (self.turn_of(&a).await?, self.turn_of(&b).await?);
        self.finish_handing()
    }

    /// The names that a disk being given may have now. Until that is finished, nobody may clean them.
    pub(super) fn being_given(&self) -> Vec<Spot> {
        let Ok(Some(h)) = self.handing() else { return vec![] };
        let d = &h.disk.disk;
        vec![Self::spot(h.from, d.number.unwrap_or(0).into(), &d.place, d.encrypted), Self::spot(h.to, h.number.into(), &d.place, d.encrypted)]
    }

    /// Finishes giving a disk to another machine, with both held. Each step can be repeated, so it does not matter
    /// where the previous server died.
    pub(super) fn finish_handing(&self) -> Result<()> {
        let Some(h) = self.handing()? else { return Ok(()) };
        #[cfg(test)]
        if tests::dies("written") {
            return conflict("dead");
        }
        let (from, to) = (self.entry(h.from)?, self.entry(h.to)?);
        if let Some(why) = self.gift_waits(&h) {
            return conflict(storage::capital(&why));
        }
        let old = usize::from(h.disk.disk.number.unwrap_or(0));
        if h.disk.disk.place.is_none() {
            let (a, b) = (self.file_of(h.from, old, &h.disk.disk)?, self.file_of(h.to, h.number.into(), &h.disk.disk)?);
            if a.exists() && !b.exists() {
                std::fs::rename(&a, &b)?;
                storage::sync_folder(&b)?;
                storage::sync_folder(&a)?;
            }
        }
        #[cfg(test)]
        if tests::dies("renamed") {
            return conflict("dead");
        }
        let mut vm = to.vm();
        if vm.every_disk().all(|(n, _)| n != usize::from(h.number)) {
            let disk = Disk { number: Some(h.number), seat: None, ..h.disk.disk.clone() };
            vm.detached.push(Detached { disk, since: h.disk.since });
            self.save(&to, vm)?;
        }
        #[cfg(test)]
        if tests::dies("given") {
            return conflict("dead");
        }
        let mut vm = from.vm();
        vm.detached.retain(|d| d.disk.number != h.disk.disk.number);
        self.save(&from, vm)?;
        #[cfg(test)]
        if tests::dies("taken") {
            return conflict("dead");
        }
        Ok(std::fs::remove_file(self.data.join("handing.json"))?)
    }

    pub async fn delete_detached(self: &Arc<Self>, id: u32, number: usize) -> Result<()> {
        let e = self.entry(id)?;
        self.settle_handing().await?;
        let _op = self.turn_of(&e).await?;
        self.require_changeable_disks(&e).await?;
        let mut vm = e.vm();
        let at = vm.detached.iter().position(|d| d.disk.number.map(usize::from) == Some(number)).ok_or_else(|| Error::not_found("That detached disk does not exist"))?;
        self.require_no_copies(&vm)?;
        let disk = vm.detached.remove(at).disk;
        // Deleted when this ends, and not before nobody has it.
        let spot: Spot = Self::spot(id, number, &disk.place, disk.encrypted);
        let _held = self.hold(vec![spot])?;
        self.save(&e, vm)
    }

    /// The number of a detached disk that has a snapshot with that name.
    pub(super) async fn detached_with_snapshot(&self, vm: &Vm, name: Option<&str>) -> Result<Option<u8>> {
        for d in &vm.detached {
            let number = d.disk.number.unwrap_or(0);
            let file = self.drive(number.into(), self.file_of(vm.id, number.into(), &d.disk)?).await?.path;
            if self.disk_snapshots(&file).await?.iter().any(|s| name.is_none_or(|n| s.name == n)) {
                return Ok(Some(number));
            }
        }
        Ok(None)
    }

    // ---- Disc ----

    /// `None` leaves the drive empty. `force`: even if the guest is using the disc.
    pub async fn set_disc(self: &Arc<Self>, id: u32, iso: Option<String>, force: bool) -> Result<()> {
        iso.iter().try_for_each(|i| check_iso_name(i))?;
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_ours()?;
        e.require_here()?;
        e.require_awake()?;
        self.require_free(&e)?;
        if e.ha.is_marked() && iso.is_some() {
            return conflict("Other nodes may start this machine, which is protected by high availability, and they would need that disc: remove its protection first");
        }
        self.check_iso(&Settings { iso: iso.clone(), ..e.vm().settings })?;
        self.put_disc(&e, iso, force).await?;
        self.share_soon(&e);
        Ok(())
    }

    async fn put_disc(&self, e: &Entry, iso: Option<String>, force: bool) -> Result<()> {
        if e.is_on() {
            let Some((drive, was)) = e.disc_drive().await? else { return conflict(old(&e.vm())) };
            let node = match &iso {
                None => None,
                Some(iso) => {
                    let node = format!("disc-{}", crate::auth::random_hex(4)?);
                    let file = e.give_file(&node, &self.iso_dir().join(iso), false, true).await?;
                    if let Err(err) = e.qmp("blockdev-add", Some(json!({ "driver": "raw", "node-name": node, "read-only": true, "file": { "driver": "file", "filename": file } }))).await {
                        let _ = e.take_files(&node).await;
                        return Err(err);
                    }
                    Some(node)
                }
            };
            let swapped = self.swap_disc(e, &drive, &was, node.as_deref(), force).await;
            if swapped.is_err() && let Some(n) = node && e.qmp("blockdev-del", Some(json!({ "node-name": n }))).await.is_ok() {
                let _ = e.take_files(&n).await;
            }
            // What is in the drive now is what counts, however it went.
            if swapped.is_err() && e.disc_drive().await?.is_some_and(|(_, d)| !d["inserted"].is_null()) {
                return swapped;
            }
            let mut vm = e.vm();
            note_disc(&mut vm, if swapped.is_ok() { iso } else { None });
            self.save(e, vm)?;
            return swapped;
        }
        let mut vm = e.vm();
        note_disc(&mut vm, iso);
        self.save(e, vm)
    }

    async fn swap_disc(&self, e: &Entry, drive: &str, was: &Value, node: Option<&str>, force: bool) -> Result<()> {
        let id = json!({ "id": drive });
        e.qmp("blockdev-open-tray", Some(json!({ "id": drive, "force": force }))).await?;
        let asked = Instant::now();
        // A guest that has it locked is asked for it, and may take a moment.
        while !e.disc_drive().await?.is_some_and(|(_, d)| d["tray_open"] == true) {
            if asked.elapsed() > PATIENCE / 2 {
                e.hot.held.store(true, Ordering::SeqCst);
                return conflict("Its system is using the disc and does not let it out: eject it there first, or take it out by force");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        e.hot.held.store(false, Ordering::SeqCst);
        if !was["inserted"].is_null() {
            e.qmp("blockdev-remove-medium", Some(id.clone())).await?;
            if let Some(old) = was["inserted"]["node-name"].as_str().filter(|n| n.starts_with("disc-")) {
                e.qmp("blockdev-del", Some(json!({ "node-name": old }))).await?;
                e.take_files(old).await?;
            }
        }
        if let Some(n) = node {
            e.qmp("blockdev-insert-medium", Some(json!({ "id": drive, "node-name": n }))).await?;
        }
        e.qmp("blockdev-close-tray", Some(id)).await.map(drop)
    }

    // ---- Settings ----

    /// What would happen with each change, for a person to see before accepting.
    pub async fn preview(&self, id: u32, mut settings: Settings) -> Result<Value> {
        settings.validate()?;
        let e = self.entry(id)?;
        let vm = e.vm();
        settings.number_cards(&vm.settings.networks);
        vm.seat_cards(&mut settings);
        let on = e.is_on() || e.is_suspended();
        let mut list = e.plan(&settings).await?;
        if e.is_suspended() {
            list.iter_mut().for_each(|c| c.why = Some(ASLEEP.into()));
        }
        let list: Vec<_> = list.iter().map(|c| json!({ "text": c.text, "now": !on || c.why.is_none(), "why": c.why.as_ref().filter(|_| on) })).collect();
        Ok(json!({ "running": on, "changes": list }))
    }

    /// Changes what it can while the machine runs, and leaves the rest for its next start. What
    /// fails also stays there. Says what it did.
    pub async fn change(self: &Arc<Self>, id: u32, settings: Settings) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if e.is_suspended() {
            return self.update_held(&e, settings, true).await.map(|_| e.vm().next.map(|_| ASLEEP.into()));
        }
        if !e.is_on() {
            return self.update_held(&e, settings, false).await.map(|_| None);
        }
        e.require_here()?;
        // Written down before anything is touched: whatever happens, it is not forgotten.
        self.update_held(&e, settings, true).await?;
        let Some(next) = e.vm().next else { return Ok(None) };
        let (mut now, mut later, mut failed) = (vec![], vec![], vec![]);
        for c in e.plan(&next).await? {
            let of_card = matches!(c.step, Step::Ports(_) | Step::Rules(_) | Step::Add(_) | Step::Remove(_) | Step::Replace(_));
            // Whatever is plugged in now would be connected.
            if c.why.is_some() || of_card && e.cards_are_out() {
                later.push(c.text);
                continue;
            }
            let done = match c.step {
                Step::Wait => continue,
                Step::Cores => self.add_cores(&e, next.cores).await,
                Step::Memory => self.set_memory(&e, next.memory_mib).await,
                Step::Disc => self.put_disc(&e, next.iso.clone(), false).await,
                Step::Ports(slot) => self.publish_ports(&e, slot, &next).await,
                Step::Rules(slot) => self.apply_rules(&e, slot, &next).await,
                Step::Add(slot) => self.add_card(&e, slot, &next).await,
                Step::Remove(slot) => self.remove_card(&e, slot).await,
                Step::Replace(slot) => self.replace_card(&e, slot, &next).await,
            };
            match done {
                Ok(()) => now.push(c.text),
                Err(err) => failed.push(format!("{}: {}", c.text, err.message)),
            }
        }
        let mut vm = e.vm();
        if vm.settings.networks.len() == next.networks.len() && next.networks.iter().all(|c| vm.settings.networks.contains(c)) {
            // The same ones, in the order that was asked for.
            vm.settings.networks = next.networks.clone();
        }
        if vm.settings == next {
            vm.next = None;
        }
        self.save(&e, vm)?;
        self.share_soon(&e);
        if !failed.is_empty() {
            let did = if now.is_empty() { String::new() } else { format!(". Changed: {}", now.join("; ")) };
            return conflict(format!("Not changed: {}{did}. What is left waits for its next start", failed.join("; ")));
        }
        let say = |when: &str, l: Vec<String>| (!l.is_empty()).then(|| format!("{when}: {}", l.join("; ")));
        let said: Vec<_> = [say("Now", now), say("From its next start", later)].into_iter().flatten().collect();
        Ok(Some(said.join(". ")).filter(|s| !s.is_empty()))
    }

    // ---- Processors and memory ----

    /// What this machine can grow to while it runs. Not proved on Windows: it stays as it was.
    pub(super) fn shape_for(&self, vm: &Vm) -> Option<Shape> {
        let (s, ports) = (&vm.settings, vm.ports());
        if s.arch() == Arch::Aarch64 {
            return None;
        }
        if !cfg!(target_os = "linux") {
            return Some(Shape::new(ports));
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        let mut sys = self.sys.lock().unwrap();
        sys.refresh_memory();
        // Where Linux only promises what it has (2), the room to grow would be taken from the others.
        let strict = crate::qemu::strict_memory();
        // Whoever serves the folders has the memory open, and would have to be told of the new one.
        let fixed = strict || s.folders.is_some();
        Some(Shape::with_room(s, ports, cores, if fixed { 0 } else { sys.total_memory() >> 20 }))
    }

    /// QEMU knows how many it has and how much it was asked for, even if we died before writing it.
    async fn settle_size(&self, e: &Entry, vm: &mut Vm) -> Result<bool> {
        let (shape, old) = (vm.shape.unwrap_or_default(), (vm.settings.cores, vm.settings.memory_mib));
        if shape.cores > 0 {
            vm.settings.cores = e.qmp("query-cpus-fast", None).await?.as_array().map_or(old.0, |l| l.len() as u32);
        }
        if shape.more_mib > 0 {
            let (asked, given) = e.more_memory().await?;
            vm.settings.memory_mib = shape.memory_mib + asked;
            *e.hot.memory_mib.lock().unwrap() = (!given_enough(asked, given)).then_some(shape.memory_mib + given);
        }
        let changed = old != (vm.settings.cores, vm.settings.memory_mib);
        if changed && vm.next.as_ref() == Some(&vm.settings) {
            vm.next = None;
        }
        Ok(changed)
    }

    async fn add_cores(&self, e: &Entry, to: u32) -> Result<()> {
        let list = e.qmp("query-hotpluggable-cpus", None).await?;
        let place = |c: &Value| ["socket-id", "core-id", "thread-id"].map(|k| c["props"][k].as_u64().unwrap_or(0));
        let (used, mut free): (Vec<_>, Vec<_>) = list.as_array().into_iter().flatten().partition(|c| !c["qom-path"].is_null());
        // Always the first ones: another node starts it with all of them from the beginning.
        free.sort_by_key(|c| place(c));
        for c in free.into_iter().take((to as usize).saturating_sub(used.len())) {
            let [socket, core, thread] = place(c);
            let mut args = c["props"].clone();
            (args["driver"], args["id"]) = (c["type"].clone(), json!(format!("cpu-{socket}-{core}-{thread}")));
            let added = e.qmp("device_add", Some(args)).await;
            if added.is_err() {
                e.hot.look();
            }
            added?;
        }
        let mut vm = e.vm();
        vm.settings.cores = to;
        self.save(e, vm)?;
        *e.hot.cores.lock().unwrap() = self.use_cores(e, to).await.filter(|n| *n < to);
        Ok(())
    }

    /// Some systems see a new processor and leave it off. How many it uses, if its agent says so.
    async fn use_cores(&self, e: &Entry, to: u32) -> Option<u32> {
        let mut used = None;
        for _ in 0..5 {
            let list = self.ask_guest(e, "guest-get-vcpus", None).await?;
            let list = list.as_array()?;
            let off: Vec<_> = list.iter().filter(|c| c["online"] == false && c["logical-id"].is_u64()).map(|c| json!({ "logical-id": c["logical-id"], "online": true })).collect();
            used = Some(list.iter().filter(|c| c["online"] == true).count() as u32);
            if used >= Some(to) {
                break;
            }
            if !off.is_empty() {
                let _ = self.ask_guest(e, "guest-set-vcpus", Some(json!({ "vcpus": off }))).await;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        used
    }

    async fn set_memory(&self, e: &Entry, to: u64) -> Result<()> {
        let mut vm = e.vm();
        let (base, now) = (vm.shape.unwrap_or_default().memory_mib, vm.settings.memory_mib);
        if to > now {
            let mut sys = self.sys.lock().unwrap();
            sys.refresh_memory();
            if crate::process::memory(&sys).1 >> 20 < to - now {
                return conflict("There is not enough free memory on this node");
            }
            drop(sys);
            self.has_room(&vm, to)?;
            drop(self.may_grow(&vm, &Vm { settings: Settings { memory_mib: to, ..vm.settings.clone() }, ..vm.clone() })?);
        }
        let ask = async |mib: u64| e.qmp("qom-set", Some(json!({ "path": format!("/machine/peripheral/{}", qemu::MEMORY), "property": "requested-size", "value": mib << 20 }))).await;
        let (wanted, (before, had)) = (to - base, e.more_memory().await?);
        ask(wanted).await?;
        let (asked, mut given) = (Instant::now(), had);
        while !given_enough(wanted, given) && asked.elapsed() < PATIENCE {
            tokio::time::sleep(Duration::from_millis(100)).await;
            given = e.more_memory().await?.1;
        }
        if given == had && !given_enough(wanted, given) {
            // Not even a part: it is as if nobody had asked.
            ask(before).await?;
            return conflict(if to > now {
                "Its system does not take more memory while it runs. Linux can since 5.8, if it has the virtio_mem driver"
            } else {
                "Its system is using that memory and does not give it back"
            });
        }
        vm.settings.memory_mib = to;
        *e.hot.memory_mib.lock().unwrap() = (!given_enough(wanted, given)).then_some(base + given);
        self.save(e, vm)
    }

    // ---- Network cards ----

    async fn remove_card(&self, e: &Entry, slot: u8) -> Result<()> {
        let name = format!("net{slot}");
        e.unplug(&name).await?;
        // It may have been left without its card before.
        match e.qmp("netdev_del", Some(json!({ "id": name }))).await {
            Err(err) if !err.message.contains("not found") => return Err(err),
            _ => {}
        }
        let mut vm = e.vm();
        vm.settings.networks.retain(|c| c.slot != Some(slot));
        self.save(e, vm)?;
        e.hot.absent.lock().unwrap().retain(|a| *a != name);
        Ok(())
    }

    async fn add_card(&self, e: &Entry, slot: u8, new: &Settings) -> Result<()> {
        let before = e.vm();
        let card = card_in(new, slot).ok_or_else(|| Error::not_found("That card does not exist"))?;
        let mut vm = before.clone();
        vm.settings.networks.push(card.clone());
        if let Network::User { forwards } = &card.network {
            forwards.iter().try_for_each(|f| free_port(f.host))?;
        }
        if let Some((_, mac)) = self.address_clash(&vm) {
            return conflict(format!("Another running machine has the same network address, {mac}"));
        }
        // Its network only gives it an interface once it is in the configuration.
        self.save(e, vm.clone())?;
        let done = async {
            let _ports = self.plug(&mut vm).await?;
            let card = card_in(&vm.settings, slot).ok_or_else(|| Error::not_found("That card does not exist"))?;
            e.qmp("netdev_add", Some(qemu::card_net_live(&vm, card))).await?;
            let plugged = e.qmp("device_add", Some(qemu::as_command(&qemu::card_device(&vm, card)))).await;
            if plugged.is_err() {
                let _ = e.qmp("netdev_del", Some(json!({ "id": qemu::card_name(card) }))).await;
            }
            plugged.map(drop)
        };
        let done = done.await;
        if done.is_err() {
            self.save(e, before)?;
        }
        done
    }

    /// If the new one cannot be, the one that it had comes back: nobody asked for a machine without it.
    async fn replace_card(&self, e: &Entry, slot: u8, new: &Settings) -> Result<()> {
        let before = e.vm().settings;
        self.remove_card(e, slot).await?;
        let Err(err) = self.add_card(e, slot, new).await else { return Ok(()) };
        match self.add_card(e, slot, &before).await {
            Ok(()) => conflict(format!("{}. It goes on as it was", err.message)),
            Err(back) => conflict(format!("{}. The one that it had could not be put back either: {}", err.message, back.message)),
        }
    }

    async fn apply_rules(&self, e: &Entry, slot: u8, new: &Settings) -> Result<()> {
        let (before, mut vm) = (e.vm(), e.vm());
        let Some((old, card)) = vm.settings.networks.iter_mut().find(|c| c.slot == Some(slot)).zip(card_in(new, slot)) else { return Ok(()) };
        *old = card.clone();
        self.save(e, vm.clone())?;
        let done = self.plug(&mut vm).await.map(drop);
        if done.is_err() {
            self.save(e, before)?;
        }
        done
    }

    async fn publish_ports(&self, e: &Entry, slot: u8, new: &Settings) -> Result<()> {
        let mut vm = e.vm();
        let wanted: Vec<_> = card_in(new, slot).into_iter().flat_map(|c| if let Network::User { forwards } = &c.network { forwards.clone() } else { vec![] }).collect();
        let as_it_is = vm.clone();
        let Some(card) = card_in(&as_it_is.settings, slot) else { return Ok(()) };
        let Some(Network::User { forwards }) = vm.settings.networks.iter_mut().find(|c| c.slot == Some(slot)).map(|c| &mut c.network) else { return Ok(()) };
        let mut done = Ok(());
        for f in forwards.clone().into_iter().filter(|f| !wanted.contains(f)) {
            let said = e.console(format!("hostfwd_remove net{slot} tcp:127.0.0.1:{}", f.host)).await?;
            if !said.contains("removed") && !said.contains("not found") {
                return conflict(format!("QEMU did not close port {}: {said}", f.host));
            }
            forwards.retain(|x| *x != f);
        }
        for f in wanted {
            if forwards.contains(&f) {
                continue;
            }
            done = async {
                free_port(f.host)?;
                match e.console(format!("hostfwd_add net{slot} {}", qemu::forward(&as_it_is, card, &f))).await? {
                    said if said.is_empty() => Ok(()),
                    said => conflict(format!("QEMU did not open port {}: {said}", f.host)),
                }
            }
            .await;
            if done.is_err() {
                break;
            }
            forwards.push(f);
        }
        if done.is_ok() && let Some(c) = card_in(new, slot) {
            // The same ones, in the order that was asked for.
            vm.settings.networks.iter_mut().filter(|x| x.slot == Some(slot)).for_each(|x| x.network = c.network.clone());
        }
        self.save(e, vm)?;
        done
    }
}

fn free_port(port: u16) -> Result<()> {
    match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(_) => Ok(()),
        Err(_) => conflict(format!("Host port {port} is in use")),
    }
}

/// The disk in that position goes to the detached ones, with its number.
fn take_out(vm: &mut Vm, position: usize) {
    vm.fix_numbers();
    let disk = Disk { seat: None, ..vm.disks.remove(position) };
    vm.detached.push(Detached { disk, since: now() });
}

/// Also in what waits for the next start, unless it asked for another disc.
fn note_disc(vm: &mut Vm, iso: Option<String>) {
    if let Some(n) = &mut vm.next
        && n.iso == vm.settings.iso
    {
        n.iso = iso.clone();
    }
    vm.settings.iso = iso;
    if vm.next.as_ref() == Some(&vm.settings) {
        vm.next = None;
    }
}

#[cfg(test)]
mod tests;
