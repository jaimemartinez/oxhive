//! Restores a backup over the machine it was made from: all of it, or some disks.
//!
//! The machine goes on being the same one: its number, its name, its network and what it is given.
//! What it had is not deleted. It is set aside in `before`, inside its folder, until somebody
//! says that the restored one is good or goes back.
//!
//! The new disks are built apart. Only once they are whole are they exchanged, with what has to
//! be done written first in `swap.json`: each step can be repeated, so if the server dies in the
//! middle the next one finishes it before the machine can be used.

use super::backup::{Full, Job, Occupied, is_disk};
use super::identity::Of;
use super::*;
use crate::tasks::now;

const JOURNAL: &str = "swap.json";
const BEFORE: &str = "before";
/// Where the restored state goes when somebody goes back.
const UNDONE: &str = "undone";
const ABOUT: &str = "restored.json";
const CONFIG: &str = "config.json";
/// What belongs to the machine besides its disks and goes with them.
const REST: [&str; 4] = ["efi-vars.fd", "tpm", "tpm-volume", "tpm-snapshots"];

#[derive(Serialize, Deserialize)]
struct Swap {
    /// Folder of the new files, inside that of all the machines.
    from: String,
    /// Where the present ones go, inside the folder of the machine.
    aside: String,
    /// Names of the files that change place.
    files: Vec<String>,
    /// Those that there were in `from`: without one of them, the machine is not whole.
    #[serde(default)]
    new: Vec<String>,
    /// The present ones are all set aside already.
    out: bool,
    before: Vm,
    after: Vm,
    about: Option<Restored>,
}

/// What is known of a machine that was restored and has not been given for good yet.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Restored {
    /// When that backup was made.
    created: u64,
    /// When it was restored.
    at: u64,
    /// Their numbers.
    disks: Vec<usize>,
    /// All of it, and not only some disks.
    whole: bool,
}

/// Moves it if it is there; if not, it was already moved, or there was none.
fn shift(from: &Path, to: &Path) -> anyhow::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done.with_context(|| format!("cannot move {}", from.display())),
    }
}

#[cfg(test)]
thread_local!(static CUT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) });

/// In the tests, dies at each of the steps.
fn step() -> anyhow::Result<()> {
    #[cfg(test)]
    CUT.with(|c| {
        anyhow::ensure!(c.get() > 0, "cut");
        c.set(c.get() - 1);
        Ok(())
    })?;
    Ok(())
}

/// Finishes the exchange, from whatever point it was cut at.
pub(super) fn finish(dir: &Path) -> anyhow::Result<Option<Vm>> {
    let journal = dir.join(JOURNAL);
    let text = match std::fs::read(&journal) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let mut s: Swap = serde_json::from_slice(&text).context("swap.json is damaged")?;
    let (from, aside) = (dir.parent().context("no folder")?.join(&s.from), dir.join(&s.aside));
    if !s.out {
        std::fs::create_dir_all(&aside)?;
        // Until this phase ends, whatever is in the folder of the machine is what it had.
        for f in &s.files {
            step()?;
            shift(&dir.join(f), &aside.join(f))?;
        }
        write_atomic(&aside.join(CONFIG), &serde_json::to_vec_pretty(&s.before)?)?;
        if let Some(a) = &s.about {
            write_atomic(&aside.join(ABOUT), &serde_json::to_vec(a)?)?;
        }
        storage::sync_folder(&journal)?;
        step()?;
        s.out = true;
        write_atomic(&journal, &serde_json::to_vec(&s)?)?;
    }
    for f in &s.files {
        step()?;
        shift(&from.join(f), &dir.join(f))?;
    }
    if let Some(f) = s.new.iter().find(|f| !dir.join(f).exists()) {
        anyhow::bail!("{f} of the restored machine is missing. What it had is still whole in {}", aside.display());
    }
    storage::sync_folder(&journal)?;
    step()?;
    write_atomic(&dir.join(CONFIG), &serde_json::to_vec_pretty(&s.after)?)?;
    step()?;
    // Nothing else is needed from there: what is left are copies of what is already in place.
    if from.exists() {
        std::fs::remove_dir_all(&from)?;
    }
    // It may be gone already, if it was cut just after this.
    if s.aside == UNDONE && aside.exists() {
        std::fs::remove_dir_all(&aside)?;
    }
    step()?;
    std::fs::remove_file(&journal)?;
    storage::sync_folder(&journal)?;
    Ok(Some(s.after))
}

/// Before the machines are read. Returns the folders that are still needed.
pub(super) fn finish_all(vms: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut needed = vec![];
    for e in std::fs::read_dir(vms)? {
        let dir = e?.path();
        // Also of one that this version does not understand: what it has to put in place is there.
        let from = std::fs::read(dir.join(JOURNAL)).ok().map(|b| serde_json::from_slice::<Value>(&b).ok().and_then(|s| Some(vms.join(s["from"].as_str()?))));
        if let Err(e) = finish(&dir) {
            eprintln!("Warning: the restore of {} could not be finished, and until then the machine is not used: {e:#}", dir.display());
            match from {
                Some(None) => needed.extend(std::fs::read_dir(vms)?.flatten().map(|f| f.path())),
                from => needed.extend(from.flatten()),
            }
        }
    }
    Ok(needed)
}

/// What is written of a restore and cannot be read. Without it nobody knows what disks it has.
pub(super) fn unreadable(dir: &Path) -> Option<(PathBuf, serde_json::Error)> {
    fn look<T: serde::de::DeserializeOwned>(file: PathBuf) -> Option<(PathBuf, serde_json::Error)> {
        let e = serde_json::from_slice::<T>(&std::fs::read(&file).ok()?).err()?;
        Some((file, e))
    }
    look::<Swap>(dir.join(JOURNAL)).or_else(|| look::<Vm>(dir.join(BEFORE).join(CONFIG))).or_else(|| look::<Restored>(dir.join(BEFORE).join(ABOUT)))
}

/// What a machine is like while it can still go back, and what it was.
pub(super) fn read(dir: &Path) -> Option<(Restored, Vm)> {
    let get = |name: &str| std::fs::read(dir.join(BEFORE).join(name)).ok();
    Some((serde_json::from_slice(&get(ABOUT)?).ok()?, serde_json::from_slice(&get(CONFIG)?).ok()?))
}

/// Where the tests stop it: its backup is marked and the machine does not say yet that it needs it.
#[cfg(not(test))]
async fn marked(_: &Path) {}
#[cfg(test)]
use tests::marked;

/// Whether it is encrypted or not: the one that it had and the one that it gets may differ in that.
fn disk_names(number: usize) -> [String; 2] {
    [false, true].map(|encrypted| qemu::disk_file(number, encrypted))
}

fn numbers(vm: &Vm) -> impl Iterator<Item = usize> {
    (0..vm.disks.len()).map(|i| vm.number(i))
}

impl Manager {
    /// With `op` held, before anything uses the disks.
    pub(super) fn settle_restore(&self, e: &Entry) -> Result<()> {
        let dir = self.vm_dir(e.vm().id);
        let mut finished = false;
        if let Some(vm) = finish(&dir).map_err(|err| Error::conflict(format!("A restore of this machine is not finished: {err:#}")))? {
            *e.vm.write().unwrap() = vm;
            finished = true;
        }
        *e.restored.write().unwrap() = read(&dir);
        if finished {
            *e.arriving.write().unwrap() = arrive::read(&dir);
        }
        Ok(())
    }

    /// Disks in other locations of the states that were set aside: they are still needed.
    pub(super) fn set_aside(&self) -> Vec<Vm> {
        let only_there = |mut vm: Vm| {
            // The ones of the data folder were moved with their folder.
            vm.disks.retain(|d| d.place.is_some());
            vm
        };
        self.entries().iter().flat_map(|e| {
            let halfway = std::fs::read(self.vm_dir(e.vm().id).join(JOURNAL)).ok().and_then(|b| serde_json::from_slice::<Swap>(&b).ok());
            let kept = e.restored.read().unwrap().as_ref().map(|r| r.1.clone());
            kept.into_iter().chain(halfway.into_iter().flat_map(|s| [s.before, s.after])).map(only_there).collect::<Vec<_>>()
        }).collect()
    }

    /// New disks of a restore that was cut halfway and is finished later: nobody else has them.
    pub(super) fn is_awaited(&self, spot: &storage::Spot) -> bool {
        spot.location.is_none() && self.entries().iter().any(|e| match std::fs::read(self.vm_dir(e.vm().id).join(JOURNAL)) {
            Ok(b) => serde_json::from_slice::<Swap>(&b).map_or(true, |s| s.files.iter().any(|f| spot.file == format!("vms/{}/{f}", s.from))),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        })
    }

    /// Whether what is in the folder of the machine is still being exchanged.
    pub(super) fn is_halfway(&self, id: u32) -> bool {
        self.vm_dir(id).join(JOURNAL).exists()
    }

    pub(super) fn require_decided(&self, e: &Entry) -> Result<()> {
        match *e.restored.read().unwrap() {
            Some(_) => Err(Error::conflict("This machine was restored and what it had before is still kept: say first whether you keep the restored one or go back")),
            None => Ok(()),
        }
    }

    /// The machine that is in a backup, as it was.
    pub async fn machine_of(self: &Arc<Self>, backup: String) -> Result<Vm> {
        let b = self.repo(move |r| r.get(&backup)).await?;
        let vm: Vm = serde_json::from_value(b.meta.config).context("the backup is from an incompatible version")?;
        // They were not in it.
        Ok(Vm { detached: vec![], ..vm })
    }

    /// `disks`, by their numbers, empty restores everything. The machine has to be stopped. With `start` it runs from
    /// the backup at once, and its disks arrive meanwhile; if not, it stays off.
    pub async fn put_back(self: &Arc<Self>, backup: String, disks: Vec<usize>, start: bool) -> Result<()> {
        let (repo, b, readers) = self.open_backup(backup).await?;
        crate::tasks::about(&b.meta.label);
        let (id, of) = self.owners().of(&b);
        let id = id.context("the backup does not belong to a machine")?;
        if start {
            door::starting_restored(id)?;
        }
        match of {
            Of::Own => {}
            Of::Earlier => return Err(Error::conflict(format!("That backup is of another machine that had the number {id}. Restore it as a new machine"))),
            Of::Unknown => return Err(Error::conflict(format!("That backup was made before machines had an identity: it may be of an earlier machine {id}. Say first that it is of this one, or restore it as a new machine"))),
        }
        let old: Vm = serde_json::from_value(b.meta.config.clone()).context("the backup is from an incompatible version")?;
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        if !self.owners().is_own(&b, id) {
            return Err(Error::conflict(format!("The machine {id} is another one now")));
        }
        self.settle_restore(&e)?;
        self.require_no_copies(&e.vm())?;
        e.require_stopped()?;
        e.require_settled()?;
        e.require_arrived()?;
        self.require_free(&e)?;
        self.require_decided(&e)?;
        self.release(&e).await?;
        self.require_none_given(id)?;
        let mut vm = e.vm();
        if !vm.detached.is_empty() {
            return Err(Error::conflict("This machine has detached disks, which are not in the backup and could be mixed up with the ones that are: attach them back or to another machine, or delete them first"));
        }
        // The ones of each keep their numbers, which are not always their positions.
        vm.fix_numbers();
        let whole = disks.is_empty();
        let count = b.disks.iter().filter(|d| is_disk(&d.name)).count();
        let mut which: Vec<usize> = if whole { numbers(&old).collect() } else { disks };
        which.sort();
        which.dedup();
        if let Some(n) = which.iter().find(|n| !old.position(**n).is_ok_and(|i| i < count) || !whole && vm.position(**n).is_err()) {
            return Err(Error::bad(format!("There is no disk {n} in both the machine and the backup. Restore the whole machine, or make another one")));
        }
        // Where each one is in the backup, and in the machine.
        let places = which.iter().map(|n| Ok((old.position(*n)?, if whole { old.position(*n)? } else { vm.position(*n)? }))).collect::<Result<Vec<_>>>()?;
        if start && places.iter().any(|(a, b)| a != b) {
            return Err(Error::conflict("The machine has fewer or more disks than in the backup, so it cannot run from it with only some of them: restore them without starting it, or the whole machine"));
        }
        if !whole && !vm.disks.is_empty() && !self.disk_snapshots(&self.drive(0, self.disk_file(&vm, 0)?).await?.path).await?.is_empty() {
            return Err(Error::conflict("The machine has snapshots, which are of all its disks at once. Delete them first, or restore the whole machine: they are then set aside with it"));
        }
        let mut after = vm.clone();
        if whole {
            after.clock = old.clock;
            // What the system in the disks was installed with.
            (after.settings.arch, after.settings.firmware, after.settings.secure_boot, after.settings.tpm) = (old.settings.arch, old.settings.firmware, old.settings.secure_boot, old.settings.tpm);
            if let Some(n) = &mut after.next {
                (n.arch, n.firmware, n.secure_boot, n.tpm) = (old.settings.arch, old.settings.firmware, old.settings.secure_boot, old.settings.tpm);
            }
            after.settings.validate()?;
            self.check_security(&after.settings)?;
            after.disks = old.disks.clone();
            after.fix_numbers();
            // The state that comes with the backup is in the folder. That of now is set aside where it is, as its disks are.
            after.tpm_place = None;
        }
        // The disks to build, in the order of the backup.
        let mut built = Vm { disks: old.disks.clone(), ..after.clone() };
        built.fix_numbers();
        let (now_locked, was_locked) = (vm.encrypted() == Some(true), built.encrypted() == Some(true));
        if !whole && was_locked && !now_locked {
            return Err(Error::conflict("The disks were encrypted when that backup was made, and those of the machine are not now: encrypt them first, or restore the whole machine"));
        }
        for d in &mut built.disks {
            // Never open again, even if the backup is from before.
            d.encrypted = now_locked || was_locked;
            // Those that the machine still has go where it has them.
            if let Some(now) = vm.disks.iter().find(|x| x.number == d.number) {
                d.place = now.place.clone();
            }
        }
        if start {
            self.require_arrival(&built, &[], &places.iter().map(|(from, _)| *from).collect::<Vec<_>>())?;
        }
        let (_occupied, busy) = Occupied::new(&e, Job::Restore);
        busy.total.store(b.disks.iter().enumerate().filter(|(i, d)| is_disk(&d.name) && places.iter().any(|(from, _)| from == i)).map(|(_, d)| d.size).sum(), Ordering::Relaxed);
        drop(op);

        let dir = self.building()?;
        let mut files = vec![];
        let from: Vec<usize> = places.iter().map(|(from, _)| *from).collect();
        let some: &[usize] = if whole { &[] } else { &from };
        let filled = if start {
            self.promise_disks(&dir.0, readers, repo, &b, &mut built, &[], some, &mut files).await
        } else {
            drop(readers);
            self.fill(&dir.0, repo, &b, &mut built, &[], some, &mut files, busy.clone()).await
        };
        if busy.cancelled() {
            return Err(Error::conflict("Restore cancelled. The machine is as it was"));
        }
        filled.map_err(|e| if e.is::<Full>() { NotNow(format!("{e}. The machine is as it was")).into() } else { e })?;
        for (from, to) in places {
            let (new, d) = (&built.disks[from], &mut after.disks[to]);
            (d.size_gib, d.place, d.encrypted) = (new.size_gib, new.place.clone(), new.encrypted);
        }
        // The cards it has now stay where they are, and may be where one of those disks was.
        after.part_seats();
        let op = self.turn_of(&e).await?;
        // Those of other locations stay where they are, and must not be cleaned meanwhile.
        let _both = (self.hold_disks(&vm)?, self.hold_disks(&after)?);
        let mut names: Vec<String> = if whole { numbers(&vm).chain(numbers(&after)).collect() } else { which.iter().copied().collect::<BTreeSet<_>>() }.into_iter().flat_map(disk_names).collect();
        if whole {
            tpm::settle(&self.vm_dir(id)).await;
            names.extend(REST.map(String::from));
        }
        // Until the machine says that it needs the backup, whoever sweeps would take the mark for a leftover.
        let creating = if start { Some(self.create.lock().await) } else { None };
        if start {
            self.enter_backup(id, &dir.0).await?;
            marked(&self.data).await;
            names.push(arrive::JOURNAL.into());
        }
        let about = Restored { created: b.created, at: now(), disks: which, whole };
        let done = self.exchange(&e, &dir.0, BEFORE, names, vm, after, Some(about));
        if self.vm_dir(id).join(JOURNAL).exists() {
            // It stopped halfway, and is finished later: it still needs what is in that folder.
            dir.keep();
        }
        done?;
        self.settle_restored_tpm(&e).await?;
        drop((creating, op, _occupied));
        if start {
            self.start(id).await.map_err(|e| Error { message: format!("The machine was restored, but it did not start: {}", e.message), ..e })?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exchange(&self, e: &Entry, from: &Path, aside: &str, files: Vec<String>, before: Vm, after: Vm, about: Option<Restored>) -> Result<()> {
        let (dir, vms) = (self.vm_dir(before.id), self.data.join("vms"));
        let from = from.strip_prefix(&vms)?.to_string_lossy().replace('\\', "/");
        // What is left of one that was cut before it was written down.
        let _ = std::fs::remove_dir_all(dir.join(aside));
        let new = files.iter().filter(|f| vms.join(&from).join(f).exists()).cloned().collect();
        let s = Swap { from, aside: aside.into(), files, new, out: false, before, after, about };
        write_atomic(&dir.join(JOURNAL), &serde_json::to_vec(&s)?)?;
        // From here on it is finished, now or by the next server.
        self.settle_restore(e)?;
        self.check_ports();
        Ok(())
    }

    /// The restored machine is the good one: what it had before is deleted.
    pub async fn keep_restored(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        self.settle_restore(&e)?;
        e.require_unused()?;
        let Some((_, before)) = e.restored.read().unwrap().clone() else { return Err(nothing()) };
        let _held = self.hold_disks(&before)?;
        let (dir, gone) = (self.vm_dir(id).join(BEFORE), self.vm_dir(id).join(UNDONE));
        // Under another name first: half of it would not be something to go back to.
        let _ = std::fs::remove_dir_all(&gone);
        std::fs::rename(&dir, &gone)?;
        *e.restored.write().unwrap() = None;
        Ok(storage::remove_folder(&gone)?)
    }

    /// The machine is again as it was before it was restored, and what it did since is lost.
    pub async fn go_back(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        self.settle_restore(&e)?;
        self.require_no_copies(&e.vm())?;
        e.require_stopped()?;
        e.require_settled()?;
        self.require_free(&e)?;
        let Some((about, before)) = e.restored.read().unwrap().clone() else { return Err(nothing()) };
        self.release(&e).await?;
        let vm = e.vm();
        if !about.whole && vm.disks.len() != before.disks.len() {
            return Err(Error::conflict("The disks of the machine changed after it was restored. Remove the new ones, or keep the restored one"));
        }
        let mut after = vm.clone();
        if about.whole {
            (after.settings.arch, after.settings.firmware, after.settings.secure_boot, after.settings.tpm) = (before.settings.arch, before.settings.firmware, before.settings.secure_boot, before.settings.tpm);
            // The restore took nothing else from what waited: it is there still, was applied, or was changed by somebody.
            let was = before.next.as_ref().unwrap_or(&before.settings);
            let mut next = after.next.take().unwrap_or_else(|| after.settings.clone());
            (next.arch, next.firmware, next.secure_boot, next.tpm) = (was.arch, was.firmware, was.secure_boot, was.tpm);
            after.next = (next != after.settings).then_some(next);
            after.disks = before.disks.clone();
            after.tpm_place = before.tpm_place.clone();
        } else {
            for n in &about.disks {
                let (to, from) = (vm.position(*n)?, before.position(*n)?);
                after.disks[to] = before.disks[from].clone();
            }
        }
        after.part_seats();
        // It is not needed any more, wherever it had got to.
        self.end_arrival(&e).await?;
        let _both = (self.hold_disks(&vm)?, self.hold_disks(&before)?);
        let mut names: Vec<String> = if about.whole { numbers(&vm).chain(numbers(&before)).collect() } else { about.disks.into_iter().collect::<BTreeSet<_>>() }.into_iter().flat_map(disk_names).collect();
        if about.whole {
            tpm::settle(&self.vm_dir(id)).await;
            names.extend(REST.map(String::from));
        }
        let from = self.vm_dir(id).join(BEFORE);
        self.exchange(&e, &from, UNDONE, names, vm, after, None)?;
        self.settle_restored_tpm(&e).await
    }

    /// The other nodes may start one that is protected, so they have to find it.
    async fn settle_restored_tpm(self: &Arc<Self>, e: &Entry) -> Result<()> {
        if e.ha.is_marked() { self.settle_tpm(e, true).await } else { Ok(()) }
    }
}

fn nothing() -> Error {
    Error::conflict("There is nothing to decide: this machine was not restored, or it was already decided")
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::storage::tests::message;
    use super::*;

    type Gate = Arc<(tokio::sync::Notify, tokio::sync::Notify)>;
    static GATES: Mutex<BTreeMap<PathBuf, Gate>> = Mutex::new(BTreeMap::new());

    pub(super) async fn marked(data: &Path) {
        let gate = GATES.lock().unwrap().get(data).cloned();
        if let Some(g) = gate {
            g.0.notify_one();
            g.1.notified().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_backup_is_not_released_before_the_machine_says_that_it_needs_it() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        let b = saved(&lab).await;
        let gate = Gate::default();
        GATES.lock().unwrap().insert(lab.1.clone(), gate.clone());
        let restore = { let (m, b) = (m.clone(), b.clone()); tokio::spawn(async move { m.put_back(b, vec![], true).await }) };
        gate.0.notified().await;
        let mut sweep = { let m = m.clone(); tokio::spawn(async move { m.sweep_arrivals().await }) };
        let early = tokio::time::timeout(Duration::from_secs(2), &mut sweep).await;
        GATES.lock().unwrap().remove(&lab.1);
        gate.1.notify_one();
        restore.await.unwrap().unwrap();
        if early.is_err() {
            sweep.await.unwrap().unwrap();
        }
        assert!(m.entry(100).unwrap().arriving().is_some(), "its disks still come from there");
        assert!(m.delete_backup(Place::First, b).await.is_err(), "somebody needs it");
        m.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_got_the_number_meanwhile_is_not_touched() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        let b = saved(&lab).await;
        m.put_back(b.clone(), vec![], false).await.unwrap();
        for what in 0..3 {
            let e = m.entry(100).unwrap();
            let op = e.op.lock().await;
            let work = { let (m, b) = (m.clone(), b.clone()); tokio::spawn(async move {
                match what {
                    0 => m.keep_restored(100).await,
                    1 => m.go_back(100).await,
                    _ => m.put_back(b, vec![], false).await,
                }
            }) };
            tokio::time::sleep(Duration::from_secs(1)).await;
            let other = Entry::new(Vm { identity: Some("another".into()), ..e.vm() }, None);
            m.vms.write().unwrap().insert(100, other);
            let before = std::fs::read(m.vm_dir(100).join(CONFIG)).unwrap();
            drop(op);
            let why = work.await.unwrap().unwrap_err().message;
            assert!(why.contains("another") || why == "Machine 100 does not exist", "{what}: {why}");
            assert!(m.vm_dir(100).join(BEFORE).exists() && !m.is_halfway(100), "{what}");
            assert_eq!(std::fs::read(m.vm_dir(100).join(CONFIG)).unwrap(), before, "{what}");
            m.vms.write().unwrap().insert(100, e.clone());
        }
        m.go_back(100).await.unwrap();
    }

    async fn write(lab: &Lab, disk: usize, value: u8) {
        lab.0.start(100).await.unwrap();
        lab.guest(disk, &format!("write -P {value} 0 1M")).await;
        lab.0.stop(100).await.unwrap();
    }

    /// The first MiB of each disk, with the machine stopped.
    async fn holds(m: &Manager, wanted: [u8; 2]) {
        let vm = m.entry(100).unwrap().vm();
        for (i, value) in wanted.into_iter().enumerate() {
            let file = m.disk_file(&vm, i).unwrap();
            let pattern = format!("read -P {value} 0 1M");
            let io = m.tools.img.with_file_name(format!("qemu-io{}", std::env::consts::EXE_SUFFIX));
            let out = std::process::Command::new(io).args(["-f", "qcow2", "-c", &pattern]).arg(&file).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success() && !text.contains("verification failed"), "disk {i} should have {value}: {text}{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    async fn saved(lab: &Lab) -> String {
        lab.0.backup(100, false).await.unwrap();
        lab.newest().await["id"].as_str().unwrap().into()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_goes_back_to_a_backup_and_can_regret_it() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        write(&lab, 1, 2).await;
        let b = saved(&lab).await;
        write(&lab, 0, 3).await;
        write(&lab, 1, 4).await;
        // What is of the machine and not of its disks stays.
        let mut s = m.view(100).unwrap().settings().clone();
        (s.name, s.cores) = ("renamed".into(), 2);
        m.update(100, s, false).await.unwrap();

        m.start(100).await.unwrap();
        assert!(m.put_back(b.clone(), vec![], false).await.unwrap_err().message.contains("stopped"));
        m.stop(100).await.unwrap();
        m.put_back(b.clone(), vec![], false).await.unwrap();
        holds(&m, [1, 2]).await;
        let vm = m.entry(100).unwrap().vm();
        assert_eq!((vm.settings.name.as_str(), vm.settings.cores), ("renamed", 2));
        let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
        assert_eq!((&v["restored"]["whole"], v["restored"]["disks"].as_array().unwrap().len()), (&json!(true), 2));
        assert!(m.put_back(b.clone(), vec![], false).await.unwrap_err().message.contains("still kept"), "what it had would be lost");
        write(&lab, 0, 9).await;
        m.go_back(100).await.unwrap();
        holds(&m, [3, 4]).await;
        assert!(m.go_back(100).await.is_err() && m.keep_restored(100).await.is_err());

        m.put_back(b.clone(), vec![1], false).await.unwrap();
        holds(&m, [3, 2]).await;
        m.keep_restored(100).await.unwrap();
        holds(&m, [3, 2]).await;
        let dir = m.vm_dir(100);
        assert!(![BEFORE, UNDONE, JOURNAL].iter().any(|f| dir.join(f).exists()));
        assert!(m.put_back(b.clone(), vec![2], false).await.is_err());

        m.snapshot_create(100, "one").await.unwrap();
        assert!(m.put_back(b.clone(), vec![0], false).await.unwrap_err().message.contains("snapshots"));
        m.put_back(b.clone(), vec![], false).await.unwrap();
        assert!(m.snapshots(100).await.unwrap().is_empty());
        m.go_back(100).await.unwrap();
        assert_eq!(m.snapshots(100).await.unwrap().len(), 1, "they come back too");
        holds(&m, [3, 2]).await;
        assert!(std::fs::read_dir(lab.1.join("vms")).unwrap().count() == 1, "nothing is left behind");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_lost_its_first_disk_is_restored_with_the_right_ones() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        write(&lab, 1, 2).await;
        let both = saved(&lab).await;
        m.detach_disk(100, 0, false).await.unwrap();
        assert!(m.put_back(both.clone(), vec![], false).await.unwrap_err().message.contains("detached disks"));
        m.delete_detached(100, 0).await.unwrap();
        let vm = || m.entry(100).unwrap().vm();
        assert_eq!((vm().disks.len(), vm().number(0)), (1, 1));
        let one = saved(&lab).await;
        // The first MiB of the only disk.
        let only = async |value: u8, when: &str| {
            assert_eq!((vm().disks.len(), vm().number(0)), (1, 1), "{when}");
            let io = m.tools.img.with_file_name(format!("qemu-io{}", std::env::consts::EXE_SUFFIX));
            let out = std::process::Command::new(io).args(["-f", "qcow2", "-c", &format!("read -P {value} 0 1M")]).arg(m.disk_file(&vm(), 0).unwrap()).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success() && !text.contains("verification failed"), "{when} it should have {value}: {text}{}", String::from_utf8_lossy(&out.stderr));
        };
        // By its number, which is not its position.
        write(&lab, 1, 7).await;
        only(7, "written").await;
        // From the backup with one disk, all of it and by its number.
        for which in [vec![], vec![1]] {
            m.put_back(one.clone(), which, false).await.unwrap();
            only(2, "after restoring it").await;
            assert!(message(m.add_disk(100, NewDisk { size_gib: 1, ..Default::default() })).await.contains("still kept"));
            m.go_back(100).await.unwrap();
            only(7, "after going back").await;
        }
        assert!(m.put_back(one.clone(), vec![0], false).await.is_err(), "there is none with that number");
        // Only one of the backup with two, which is another one by its position.
        assert!(m.put_back(both.clone(), vec![1], true).await.unwrap_err().message.contains("without starting"));
        m.put_back(both.clone(), vec![1], false).await.unwrap();
        only(2, "after restoring one of two").await;
        m.go_back(100).await.unwrap();
        only(7, "after going back from one of two").await;
        // The other one comes back, and goes away again.
        m.put_back(both, vec![], false).await.unwrap();
        assert_eq!((vm().disks.len(), vm().number(0), vm().number(1)), (2, 0, 1));
        holds(&m, [1, 2]).await;
        m.go_back(100).await.unwrap();
        only(7, "after going back from two").await;
        assert!(!disk_path(&m.vm_dir(100), 0).exists());
        // Running from the backup, until its disk has arrived.
        m.put_back(one, vec![], true).await.unwrap();
        for _ in 0..600 {
            if m.entry(100).unwrap().arriving().is_none() {
                break;
            }
            m.tend(&m.entry(100).unwrap()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(m.entry(100).unwrap().arriving().is_none(), "its disk did not arrive");
        m.stop(100).await.unwrap();
        only(2, "arrived").await;
        m.keep_restored(100).await.unwrap();
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
        only(2, "kept and started").await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn going_back_loses_no_setting_of_anybody() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        let b = saved(&lab).await;
        write(&lab, 0, 3).await;
        let now = || m.entry(100).unwrap().vm();
        let old = now().settings;
        let other = if old.firmware == Firmware::Uefi { Firmware::Bios } else { Firmware::Uefi };
        let wait = async |s: Settings| {
            m.start(100).await.unwrap();
            m.update(100, s, true).await.unwrap();
            m.stop(100).await.unwrap();
        };

        // What waited still waits, if nobody touched it.
        let waited = Settings { firmware: other, cores: 2, ..old.clone() };
        wait(waited.clone()).await;
        m.put_back(b.clone(), vec![], false).await.unwrap();
        assert_eq!(now().next, Some(Settings { firmware: old.firmware, ..waited.clone() }));
        m.go_back(100).await.unwrap();
        assert_eq!((now().settings, now().next), (old.clone(), Some(waited.clone())));

        // The restored one starts and takes the processors; the firmware goes on waiting for the disks of before.
        m.put_back(b.clone(), vec![], false).await.unwrap();
        write(&lab, 0, 9).await;
        assert_eq!((now().settings.cores, now().next), (2, None));
        let mut changed = now().settings;
        (changed.name, changed.memory_mib) = ("after".into(), 128);
        m.update(100, changed.clone(), false).await.unwrap();
        m.go_back(100).await.unwrap();
        assert_eq!((now().settings, now().next), (changed.clone(), Some(Settings { firmware: other, ..changed.clone() })), "nor is what was changed later undone");
        holds(&m, [3, 0]).await;

        // It starts, with all that was asked for.
        m.start(100).await.unwrap();
        assert_eq!((now().settings, now().next), (Settings { firmware: other, ..changed }, None));
        m.stop(100).await.unwrap();

        // What waits in the restored one goes on waiting, and with the firmware of before.
        let own = now().settings;
        m.put_back(b, vec![], false).await.unwrap();
        assert_eq!(now().settings.firmware, old.firmware);
        wait(Settings { cores: 1, ..now().settings }).await;
        m.go_back(100).await.unwrap();
        assert_eq!((now().settings, now().next), (own.clone(), Some(Settings { cores: 1, ..own })));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_it_was_prepared_for_is_of_the_machine_and_not_of_its_disks() {
        use crate::model::System;
        let lab = Lab::new().await;
        let m = lab.0.clone();
        write(&lab, 0, 1).await;
        let old = saved(&lab).await;
        m.snapshot_create(100, "before").await.unwrap();
        let system = |id: u32| m.entry(id).unwrap().vm().settings.system;
        m.update(100, Settings { system: System::Windows, ..m.entry(100).unwrap().vm().settings }, false).await.unwrap();
        m.snapshot_rollback(100, "before").await.unwrap();
        assert_eq!(system(100), System::Windows);
        m.snapshot_delete(100, "before").await.unwrap();
        m.put_back(old.clone(), vec![], false).await.unwrap();
        assert_eq!(system(100), System::Windows, "somebody chose it after that backup");
        m.go_back(100).await.unwrap();
        assert_eq!(system(100), System::Windows);
        let new = saved(&lab).await;
        // Another machine made from each one is as that one was, and starts.
        for (backup, wanted) in [(old, System::Other), (new, System::Windows)] {
            let id = m.restore_backup(backup, None, true, vec![]).await.unwrap();
            assert_eq!(system(id), wanted);
            m.start(id).await.unwrap();
            m.stop(id).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dying_at_any_step_loses_nothing() {
        for back in [false, true] {
            let (mut cut, mut slow) = (0, 0);
            loop {
                let lab = Lab::new().await;
                write(&lab, 0, 1).await;
                write(&lab, 1, 2).await;
                let b = saved(&lab).await;
                write(&lab, 0, 3).await;
                write(&lab, 1, 4).await;
                if back {
                    lab.0.put_back(b.clone(), vec![], false).await.unwrap();
                }
                // In this same thread, which is the one that dies.
                CUT.with(|c| c.set(cut));
                let m = lab.0.clone();
                let done = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(async {
                        if back { m.go_back(100).await } else { m.put_back(b.clone(), vec![], false).await }
                    })
                });
                CUT.with(|c| c.set(usize::MAX));
                if let Err(e) = &done
                    && e.message.contains("did not answer") && e.message.contains("in time") && slow < 3
                {
                    // Too much work for this computer. It was not cut there, but nothing is lost either: once more.
                    println!("step {cut} again: {}", e.message);
                    slow += 1;
                    holds(&m, if back { [1, 2] } else { [3, 4] }).await;
                    continue;
                }
                slow = 0;
                if let Err(e) = &done {
                    assert!(e.message.contains("cut"), "{}", e.message);
                }
                // Nobody else has the new disks yet, and even so they are not leftovers.
                m.clean_leftovers().await;
                if cut % 2 == 1 && m.settle_restore(&m.entry(100).unwrap()).is_ok() {
                    // It was only an error, and the same server goes on.
                    holds(&m, if back { [3, 4] } else { [1, 2] }).await;
                }
                // Whoever dies does nothing more. This one is not dead: its cleaning, in the background, writes
                // the same list as the second. It holds the manager until it ends, and that is what is waited for.
                let limit = Instant::now() + Duration::from_secs(20);
                while Arc::strong_count(&m) > 2 {
                    assert!(Instant::now() < limit, "its cleaning does not end");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let second = Lab::open(&lab.1);
                holds(&second, if back { [3, 4] } else { [1, 2] }).await;
                assert_eq!(second.entry(100).unwrap().restored.read().unwrap().is_some(), !back, "step {cut}");
                if !back {
                    second.go_back(100).await.unwrap();
                    holds(&second, [3, 4]).await;
                }
                assert!(!second.vm_dir(100).join(JOURNAL).exists());
                if done.is_ok() {
                    assert!(cut > 8, "{cut}");
                    break;
                }
                cut += 1;
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_set_aside_in_another_location_is_not_cleaned() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let other = lab.1.with_extension("other");
        std::fs::create_dir(&other).unwrap();
        m.add_location("other", other.to_str().unwrap()).await.unwrap();
        write(&lab, 0, 1).await;
        write(&lab, 1, 2).await;
        m.move_disk(100, 0, Some("other".into())).await.unwrap();
        let b = saved(&lab).await;
        write(&lab, 0, 3).await;
        let count = || {
            let server = std::fs::read_dir(other.join("oxhive-disks")).unwrap().next().unwrap().unwrap().path();
            std::fs::read_dir(server).unwrap().filter(|f| f.as_ref().unwrap().path().extension().is_some_and(|e| e == "qcow2")).count()
        };
        m.put_back(b.clone(), vec![], false).await.unwrap();
        m.clean_leftovers().await;
        assert_eq!(count(), 2);
        holds(&m, [1, 2]).await;
        let second = Lab::open(&lab.1);
        second.clean_leftovers().await;
        assert_eq!(count(), 2, "nor by another server");
        drop(second);
        m.go_back(100).await.unwrap();
        m.clean_leftovers().await;
        assert_eq!(count(), 1);
        holds(&m, [3, 2]).await;
        m.put_back(b, vec![0], false).await.unwrap();
        // Deleting the machine takes also what it had.
        m.delete(100).await.unwrap();
        m.clean_leftovers().await;
        assert_eq!(count(), 0);
        std::fs::remove_dir_all(&other).unwrap();
    }
}
