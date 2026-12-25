//! Snapshots with memory: the memory and all the disks of the same instant, and the way back to it.
//!
//! The machine goes on while its memory is written. Once little is left, QEMU stops it and waits: there
//! the snapshot of its disks is taken, so that both are of the same instant, and then the rest is
//! written. What is not in the disks is in `moments/NAME` of its folder, and counts once it has
//! `state.json`; one without it was cut, and goes with the snapshot of its disks.
//!
//! To return is to turn the machine into a suspended one, with the disks and the memory of the
//! snapshot, and to wake it. `returning.json` says from which one, and with it all can be done again.

use super::*;
use crate::model::Bus;

const MOMENTS: &str = "moments";
const RETURNING: &str = "returning.json";
const VARS: &str = "efi-vars.fd";

/// Some of what it was.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Moment {
    #[serde(flatten)]
    kept: Kept,
    /// When its disks say that it was made: another one may have the same name later.
    created: u64,
    /// As it was, with the places of its cards and disks.
    vm: Vm,
    stopped_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Returning {
    name: String,
    memory: bool,
}

/// The snapshot to which it was returning.
pub(super) fn returning(vm_dir: &Path) -> Option<String> {
    let b = std::fs::read(vm_dir.join(DIR).join(RETURNING)).ok()?;
    Some(serde_json::from_slice::<Returning>(&b).map_or_else(|_| "(unknown)".into(), |r| r.name))
}

fn read_moment(dir: &Path) -> anyhow::Result<Moment> {
    Ok(serde_json::from_slice(&std::fs::read(dir.join(STATE))?)?)
}

/// What QEMU knows of them, in their order.
fn disks_of(vm: &Vm) -> Vec<(usize, Bus)> {
    vm.disks.iter().enumerate().map(|(i, d)| (vm.number(i), d.bus)).collect()
}

fn is_whole(ram: &Path, sum: &str) -> anyhow::Result<bool> {
    Ok(read_back(File::open(ram)?, std::io::sink(), &Flow::default())?.1 == sum)
}

impl Manager {
    fn moment_dir(&self, id: u32, name: &str) -> PathBuf {
        self.vm_dir(id).join(MOMENTS).join(name)
    }

    fn moment_names(&self, id: u32) -> Vec<String> {
        let all = std::fs::read_dir(self.vm_dir(id).join(MOMENTS)).into_iter().flatten().flatten();
        all.filter_map(|f| f.file_name().into_string().ok()).filter(|n| is_safe_name(n, 40)).collect()
    }

    pub(in crate::manager) fn has_moments(&self, id: u32) -> bool {
        !self.moment_names(id).is_empty()
    }

    pub(in crate::manager) fn memory_of(&self, id: u32, s: &Snapshot) -> Option<Value> {
        let m = read_moment(&self.moment_dir(id, &s.name)).ok().filter(|m| m.created == s.created)?;
        Some(json!({ "bytes": m.kept.bytes, "stopped_ms": m.stopped_ms }))
    }

    /// Why it cannot return to the memory of each one, for whoever is about to choose.
    pub(super) async fn moments_view(&self, e: &Entry) -> Value {
        let vm = e.vm();
        let mut all = serde_json::Map::new();
        for name in self.moment_names(vm.id) {
            if let Ok(m) = read_moment(&self.moment_dir(vm.id, &name)) {
                all.insert(name.clone(), json!({ "bytes": m.kept.bytes, "stopped_ms": m.stopped_ms, "reasons": self.return_objections(e, &name, &m).await }));
            }
        }
        all.into()
    }

    async fn return_objections(&self, e: &Entry, name: &str, m: &Moment) -> Vec<String> {
        let vm = e.vm();
        let mut no = self.misfits(&vm, &m.kept, &self.moment_dir(vm.id, name)).await;
        let (then, now) = (&m.vm.settings, &vm.settings);
        if disks_of(&m.vm) != disks_of(&vm) {
            no.push("It has other disks than then".into());
        }
        if (then.arch(), then.firmware, then.secure_boot, then.tpm) != (now.arch(), now.firmware, now.secure_boot, now.tpm) {
            no.push("Its firmware, Secure Boot or TPM have changed since".into());
        }
        if vm.isolated.is_some() {
            no.push("It is isolated, and with that memory it would be connected again".into());
        }
        if e.ha.is_marked() {
            no.push("It is protected by high availability: take the protection from it first".into());
        }
        no.extend(vm.require_memory_without_devices().err().map(|e| e.message));
        if let Err(e) = self.check_iso(then).and_then(|_| self.check_security(then)) {
            no.push(e.message);
        }
        no
    }

    // ---- Taking one ----

    pub async fn snapshot_with_memory(self: &Arc<Self>, id: u32, name: &str) -> Result<Option<String>> {
        self.require_own_name(id, name)?;
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if e.runtime().is_none() {
            return Err(Error::conflict("The machine is not running, so it has no memory to keep: take a snapshot of its disks"));
        }
        let disks = self.snapshot_presence(&e, name).await?;
        if disks.iter().any(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} already exists")));
        }
        self.settle_moments(&e).await?;
        // What changes while it is written is written again.
        let (live, no) = self.copy_objections(&e, 2).await?;
        if !no.is_empty() {
            return Err(Error::conflict(no.join(". ")));
        }
        for i in 0..disks.len() {
            self.widen(&e, &e.vm(), i, 1).await?;
        }
        let begun = Instant::now();
        match self.catch(&e, name, live, &disks).await {
            Ok(m) => Ok(Some(format!("The machine stopped for {} ms. {} MiB of memory in {:.1} s", m.stopped_ms, m.kept.bytes >> 20, begun.elapsed().as_secs_f64()))),
            Err(why) => {
                self.drop_moment(&e, name).await.map_err(|b| Error::conflict(format!("The snapshot could not be taken: {why:#}. And what was left of it could not be undone: {}", b.message)))?;
                Err(Error::conflict(format!("The snapshot could not be taken, and the machine goes on as it was: {why:#}")))
            }
        }
    }

    async fn catch(&self, e: &Entry, name: &str, live: Live, disks: &[(PathBuf, bool)]) -> anyhow::Result<Moment> {
        let vm = e.vm();
        let dir = self.moment_dir(vm.id, name);
        remove_all(&dir)?;
        crate::tpm::private_folder(&dir)?;
        let file = private(&dir.join(RAM))?;
        write_atomic(&dir.join(GOING), &serde_json::to_vec(&Going { ran: live.running })?)?;
        cut(&self.data, "m-noted").await;
        let copy = self.copy_out(e, file, 2, true).await?;
        cut(&self.data, "m-copying").await;
        let enough = e.all_memory() + MARGIN / 2;
        if let Err(why) = e.sent(&copy.flow, "pre-switchover", enough).await {
            return Err(copy.failed(why).await);
        }
        let stopped = Instant::now();
        let instant = async {
            cut(&self.data, "m-stopped").await;
            self.keep_security(&vm, name).await.map_err(plain)?;
            if vm.settings.firmware == Firmware::Uefi {
                std::fs::copy(qemu::vars_path(&self.vm_dir(vm.id)), dir.join(VARS)).context("the variables of its firmware cannot be copied")?;
            }
            self.snapshot_disks(e, name, disks).await.map_err(plain)?;
            cut(&self.data, "m-disks").await;
            e.qmp("migrate-continue", Some(json!({ "state": "pre-switchover" }))).await.map_err(plain)?;
            e.sent(&copy.flow, "completed", u64::MAX).await?;
            cut(&self.data, "m-copied").await;
            if live.running {
                e.qmp("cont", None).await.map_err(plain)?;
            }
            anyhow::Ok(())
        };
        if let Err(why) = instant.await {
            return Err(copy.failed(why).await);
        }
        let stopped_ms = stopped.elapsed().as_millis() as u64;
        cut(&self.data, "m-running").await;
        let (bytes, sum) = copy.written().await?;
        if let Ok(f) = File::open(dir.join(VARS)) {
            f.sync_all()?;
        }
        let there = e.block_devices(1).await.map_err(plain)?.remove(0).snapshots;
        let created = there.iter().find(|s| s.name == name).context("the snapshot of its disks is not there")?.created;
        let m = Moment { kept: Kept { at: now(), bytes, sum, live, had_mib: e.all_memory() >> 20, disks: vec![] }, created, vm: vm.clone(), stopped_ms };
        write_atomic(&dir.join(STATE), &serde_json::to_vec_pretty(&m)?)?;
        cut(&self.data, "m-kept").await;
        let _ = std::fs::remove_file(dir.join(GOING));
        Ok(m)
    }

    /// One that was not finished, or that is being deleted, goes with the snapshot of its disks.
    async fn drop_moment(&self, e: &Entry, name: &str) -> Result<()> {
        let vm = e.vm();
        let dir = self.moment_dir(vm.id, name);
        let going: Option<Going> = std::fs::read(dir.join(GOING)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        if going.is_some_and(|g| g.ran) {
            self.let_run(e).await?;
        }
        let has = |l: &[Snapshot]| l.iter().any(|s| s.name == name);
        if e.runtime().is_some() {
            for (i, d) in e.block_devices(vm.disks.len()).await?.iter().enumerate().filter(|(_, d)| has(&d.snapshots)) {
                let _ = d;
                e.qmp("blockdev-snapshot-delete-internal-sync", Some(json!({ "device": qemu::disk_name(&vm, i), "name": name }))).await?;
            }
        } else {
            for d in self.drives(&vm).await? {
                if has(&self.disk_snapshots(&d.path).await?) {
                    self.snapshot_cmd("-d", name, &d.path).await?;
                }
            }
        }
        self.forget_security(vm.id, name);
        self.drop_folder(vm.id, name)
    }

    pub(in crate::manager) fn drop_folder(&self, id: u32, name: &str) -> Result<()> {
        remove_all(&self.moment_dir(id, name))?;
        // Only if it was the last one.
        let _ = std::fs::remove_dir(self.vm_dir(id).join(MOMENTS));
        Ok(())
    }

    /// Its snapshot is about to be deleted: from here on, all of it or nothing.
    pub(in crate::manager) fn spoil_moment(&self, id: u32, name: &str) -> Result<()> {
        match std::fs::remove_file(self.moment_dir(id, name).join(STATE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// With `op` held. Those that were left halfway, and those whose disks no longer have them.
    pub(in crate::manager) async fn settle_moments(&self, e: &Entry) -> Result<()> {
        let id = e.vm().id;
        let names = self.moment_names(id);
        if names.is_empty() {
            return Ok(());
        }
        for name in &names {
            let dir = self.moment_dir(id, name);
            if dir.join(STATE).exists() {
                let _ = std::fs::remove_file(dir.join(GOING));
            } else {
                self.drop_moment(e, name).await?;
            }
        }
        // What was set aside by a restore may have them.
        if e.restored.read().unwrap().is_none() {
            let there = self.moments_now(e).await?;
            for name in names.iter().filter(|n| !there.iter().any(|m| m.name == **n)) {
                self.drop_folder(id, name)?;
            }
        }
        Ok(())
    }

    // ---- Returning to one ----

    /// The machine is again as it was at that instant, running. What it did since is lost.
    pub async fn snapshot_return(self: &Arc<Self>, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        self.cancel_autostart(id);
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        let disks = self.snapshot_presence(&e, name).await?;
        if !disks.iter().all(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} does not exist on all disks")));
        }
        let there = self.moments_now(&e).await?;
        let m = read_moment(&self.moment_dir(id, name)).ok().filter(|m| there.iter().any(|t| t.name == name && t.created >= m.created && t.created - m.created <= 1));
        let m = m.ok_or_else(|| Error::conflict(format!("Snapshot {name} has no memory: it can only bring back the disks")))?;
        let no = self.return_objections(&e, name, &m).await;
        if !no.is_empty() {
            return Err(Error::conflict(format!("It cannot return to the memory of that snapshot: {}. It can return to its disks, shutting it down first", no.join(". "))));
        }
        // What it has now goes, so what it gets instead is read whole before.
        let (ram, sum) = (self.moment_dir(id, name).join(RAM), m.kept.sum.clone());
        if !blocking(move || is_whole(&ram, &sum)).await? {
            return Err(Error::conflict("The file with the memory of that snapshot is damaged, and nothing was changed. It can return to its disks, shutting it down first"));
        }
        self.begin_return(&e, name, true)?;
        e.guest.returning.store(false, Ordering::SeqCst);
        self.finish_return(&e).await?;
        self.bring_up(&e, None).await
    }

    /// With everything checked. From here on it goes to the end, also after a cut.
    pub(in crate::manager) fn begin_return(&self, e: &Entry, name: &str, memory: bool) -> Result<()> {
        let dir = self.memory_dir(e.vm().id);
        remove_all(&dir)?;
        crate::tpm::private_folder(&dir)?;
        write_atomic(&dir.join(RETURNING), &serde_json::to_vec(&Returning { name: name.into(), memory }).map_err(anyhow::Error::from)?)?;
        *e.memory.write().unwrap() = Memory::Returning(name.into());
        Ok(())
    }

    /// With `op` held.
    pub(in crate::manager) async fn finish_return(&self, e: &Entry) -> Result<()> {
        let id = e.vm().id;
        let dir = self.memory_dir(id);
        cut(&self.data, "r-begun").await;
        let r: Returning = serde_json::from_slice(&std::fs::read(dir.join(RETURNING))?).context("what was written about the snapshot is damaged")?;
        if let Some(rt) = e.runtime() {
            e.ha.expect(Some(ha::Off::Asked));
            self.power_off(e, &rt).await?;
        }
        cut(&self.data, "r-off").await;
        let mut vm = self.roll_back(e, &r.name).await?;
        cut(&self.data, "r-disks").await;
        if r.memory {
            let from = self.moment_dir(id, &r.name);
            let mut m = read_moment(&from)?;
            // The same file: nothing writes in it any more.
            let ram = dir.join(RAM);
            match std::fs::remove_file(&ram) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            if std::fs::hard_link(from.join(RAM), &ram).is_err() {
                let (a, mut b) = (from.join(RAM), private(&ram)?);
                blocking(move || { std::io::copy(&mut File::open(a)?, &mut b)?; Ok(b.sync_all()?) }).await?;
            }
            if m.vm.settings.firmware == Firmware::Uefi {
                write_atomic(&qemu::vars_path(&self.vm_dir(id)), &std::fs::read(from.join(VARS))?)?;
            }
            // What it has now is for when it starts from zero.
            let now = vm.next.take().unwrap_or_else(|| vm.settings.clone());
            let then = m.vm.settings.with_labels_of(&vm.settings);
            vm.next = (now != then).then_some(now);
            vm.settings = then;
            vm.shape = m.vm.shape;
            for (d, was) in vm.disks.iter_mut().zip(&m.vm.disks) {
                (d.number, d.seat) = (was.number, was.seat);
            }
            self.save(e, vm.clone())?;
            self.sync_shared(&vm).await?;
            let files = self.disk_files(&vm)?;
            m.kept.disks = blocking(move || files.iter().map(|f| mark_of(f)).collect()).await?;
            write_atomic(&dir.join(STATE), &serde_json::to_vec_pretty(&m.kept)?)?;
        } else {
            self.save(e, vm)?;
        }
        cut(&self.data, "r-ready").await;
        std::fs::remove_file(dir.join(RETURNING))?;
        storage::sync_folder(&dir.join(RETURNING))?;
        if !r.memory {
            remove_all(&dir)?;
        }
        e.know_memory(&self.vm_dir(id));
        cut(&self.data, "r-suspended").await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{CUTS, count, counting, counts, cut_at, goes_on, on_disk};
    use super::super::super::backup::tests::Lab;
    use super::*;

    /// What the snapshot of the first disk has in the sector where the guest writes its numbers.
    async fn in_snapshot(m: &Manager, name: &str) -> u32 {
        let (disk, raw) = (disk_path(&m.vm_dir(100), 0), m.data.join("look.raw"));
        let which = format!("snapshot.name={name}");
        qemu::img(&m.tools, ["convert".as_ref(), "-U".as_ref(), "-l".as_ref(), which.as_ref(), "-O".as_ref(), "raw".as_ref(), disk.as_os_str(), raw.as_os_str()]).await.unwrap();
        super::super::tests::second_sector(&raw)
    }

    async fn names(m: &Manager) -> Vec<String> {
        m.snapshots(100).await.unwrap().into_iter().map(|s| s.name).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn returns_running_to_the_memory_and_the_disks_of_the_same_instant() {
        let lab = counting().await;
        let m = &lab.0;
        assert!(m.snapshot_with_memory(100, "x").await.unwrap_err().message.contains("not running"));
        m.start(100).await.unwrap();
        lab.fill(1, 3, 1).await;
        let before = counts(m, 20).await;
        let said = m.snapshot_with_memory(100, "one").await.unwrap().unwrap();
        println!("{said}");
        assert!(said.contains("stopped for"));
        let after = count(m).await;
        assert!(m.snapshot_with_memory(100, "one").await.is_err());
        counts(m, after + 5).await;
        assert_eq!(m.entry(100).unwrap().qmp("query-status", None).await.unwrap()["status"], "running");
        let there = m.snapshots(100).await.unwrap();
        assert!(there[0].memory.as_ref().unwrap()["bytes"].as_u64().unwrap() > 1 << 16);
        let then = in_snapshot(m, "one").await;
        assert!((before..=after).contains(&then), "{before} {then} {after}");
        // It goes on, changes a disk and its hardware, and returns while it runs.
        lab.fill(1, 9, 1).await;
        let mut s = m.entry(100).unwrap().vm().settings;
        s.memory_mib = 96;
        m.update(100, s, true).await.unwrap();
        let late = counts(m, after + 60).await;
        for _ in 0..2 {
            m.snapshot_return(100, "one").await.unwrap();
            let c = count(m).await;
            assert!(c >= then && c < late, "{then} {c} {late}");
            goes_on(m, c).await;
        }
        let vm = m.entry(100).unwrap().vm();
        assert_eq!((vm.settings.memory_mib, vm.next.unwrap().memory_mib), (64, 96));
        // And after a restart of the server, from off.
        m.stop(100).await.unwrap();
        m.disconnect().await;
        let second = Lab::open(&lab.1);
        second.adopt().await;
        assert_eq!(second.memory_check(100).await.unwrap()["snapshots"]["one"]["reasons"], json!([]));
        second.snapshot_return(100, "one").await.unwrap();
        let c = count(&second).await;
        assert!(c >= then && c < late);
        second.stop(100).await.unwrap();
        assert!(on_disk(&second).await >= then);
        // Only the disks, and from zero.
        second.snapshot_rollback(100, "one").await.unwrap();
        assert!(!second.entry(100).unwrap().is_suspended() && !second.memory_dir(100).exists());
        assert_eq!(on_disk(&second).await, then);
        let raw = second.data.join("one.raw");
        qemu::img(&second.tools, ["convert".as_ref(), "-O".as_ref(), "raw".as_ref(), disk_path(&second.vm_dir(100), 1).as_os_str(), raw.as_os_str()]).await.unwrap();
        assert_eq!(std::fs::read(&raw).unwrap()[..1 << 20], vec![3; 1 << 20]);
        std::fs::remove_file(raw).unwrap();
        second.snapshot_delete(100, "one").await.unwrap();
        assert!(!second.vm_dir(100).join(MOMENTS).exists() && second.snapshots(100).await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_does_not_fit_any_more_only_gives_its_disks() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        counts(m, 10).await;
        m.snapshot_with_memory(100, "one").await.unwrap();
        m.snapshot_create(100, "plain").await.unwrap();
        assert!(m.snapshot_return(100, "plain").await.unwrap_err().message.contains("has no memory"));
        let file = m.moment_dir(100, "one").join(STATE);
        let good = std::fs::read(&file).unwrap();
        let mut v: Value = serde_json::from_slice(&good).unwrap();
        v["live"]["version"] = json!([99, 0]);
        std::fs::write(&file, v.to_string()).unwrap();
        let at = count(m).await;
        let said = m.snapshot_return(100, "one").await.unwrap_err().message;
        assert!(said.contains("99.0") && said.contains("return to its disks"), "{said}");
        goes_on(m, at + 1).await;
        // Another one with the same name.
        std::fs::write(&file, &good).unwrap();
        let mut v: Value = serde_json::from_slice(&good).unwrap();
        v["created"] = json!(5);
        std::fs::write(&file, v.to_string()).unwrap();
        assert!(m.snapshot_return(100, "one").await.is_err());
        std::fs::write(&file, &good).unwrap();
        // What the file has is not what was written.
        let ram = m.moment_dir(100, "one").join(RAM);
        let mut bytes = std::fs::read(&ram).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&ram, bytes).unwrap();
        let at = count(m).await;
        assert!(m.snapshot_return(100, "one").await.unwrap_err().message.contains("nothing was changed"));
        goes_on(m, at + 1).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_snapshot_that_is_cut_is_whole_or_is_not_there() {
        let lab = counting().await;
        let mut m = lab.0.clone();
        let mut last = 10;
        for point in ["m-noted", "m-copying", "m-stopped", "m-disks", "m-copied", "m-running", "m-kept"] {
            for its_qemu_dies_too in [false, true] {
                println!("cut at {point}, with its QEMU: {its_qemu_dies_too}");
                if m.entry(100).unwrap().runtime().is_none() {
                    m.start(100).await.unwrap();
                    last = 10;
                }
                last = counts(&m, last).await;
                let first = m.clone();
                m = cut_at(&m, &lab.1, point, its_qemu_dies_too, async move { first.snapshot_with_memory(100, "s").await.map(drop) }).await;
                let whole = point == "m-kept";
                assert_eq!(names(&m).await, if whole { vec!["s"] } else { vec![] });
                assert_eq!(m.moment_dir(100, "s").exists(), whole);
                assert_eq!(m.entry(100).unwrap().runtime().is_some(), !its_qemu_dies_too);
                if !its_qemu_dies_too {
                    last = goes_on(&m, last).await;
                }
                if whole {
                    m.snapshot_return(100, "s").await.unwrap();
                    last = goes_on(&m, 10).await;
                    m.snapshot_delete(100, "s").await.unwrap();
                }
            }
        }
        if m.entry(100).unwrap().runtime().is_some() {
            m.stop(100).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_return_that_is_cut_gets_to_the_end() {
        let lab = counting().await;
        let mut m = lab.0.clone();
        m.start(100).await.unwrap();
        counts(&m, 20).await;
        m.snapshot_with_memory(100, "s").await.unwrap();
        let then = in_snapshot(&m, "s").await;
        for memory in [true, false] {
            for point in ["r-begun", "r-off", "r-disks", "r-ready", "r-suspended"] {
                println!("cut at {point}, with memory: {memory}");
                if m.entry(100).unwrap().runtime().is_none() {
                    m.start(100).await.unwrap();
                }
                counts(&m, 40).await;
                if !memory {
                    m.stop(100).await.unwrap();
                }
                let first = m.clone();
                m = cut_at(&m, &lab.1, point, false, async move {
                    if memory { first.snapshot_return(100, "s").await } else { first.snapshot_rollback(100, "s").await }
                }).await;
                let e = m.entry(100).unwrap();
                assert!(e.runtime().is_none());
                assert_eq!((e.is_suspended(), m.memory_dir(100).exists()), (memory, memory));
                assert_eq!(on_disk(&m).await, then);
                if memory {
                    m.start(100).await.unwrap();
                    let c = count(&m).await;
                    assert!((then..then + 40).contains(&c), "{then} {c}");
                }
            }
        }
        assert!(CUTS.lock().unwrap().as_ref().is_none_or(|c| !c.contains_key(&lab.1)));
        if m.entry(100).unwrap().runtime().is_some() {
            m.stop(100).await.unwrap();
        }
    }
}
