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
use crate::access::{Permission::VmPower, What};
use crate::manager::migrate::vars;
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
    /// Seconds that its memory took to write, to say what reading it may take.
    seconds: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Returning {
    name: String,
    memory: bool,
}

/// If it was returning to a snapshot.
pub(super) fn returning(vm_dir: &Path) -> Option<Memory> {
    match known::<Returning>(&vm_dir.join(DIR).join(RETURNING)) {
        Ok(r) => r.map(|r| Memory::Returning(r.name)),
        Err((why, _)) => Some(Memory::Astray(why)),
    }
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

/// How long it is waited for until its firmware does not write.
const CALM: Duration = Duration::from_secs(60);

/// Then it is taken again, a few times.
#[derive(Debug)]
struct Restless;

impl std::fmt::Display for Restless {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("its firmware wrote its UEFI variables while its memory was copied, and they would not be whole in it. Wait until its system has started, or has finished to update it")
    }
}

impl std::error::Error for Restless {}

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
        match known::<Moment>(&self.moment_dir(id, &s.name).join(STATE)) {
            Ok(m) => m.filter(|m| m.created == s.created).map(|m| json!({ "bytes": m.kept.bytes, "stopped_ms": m.stopped_ms })),
            Err((why, _)) => Some(json!({ "lost": why })),
        }
    }

    /// What it would have again. One that is off already has what waits for its next start.
    fn brought(&self, e: &Entry, m: &Moment) -> Vec<door::Brought> {
        let vm = e.vm();
        let now = vm.next.as_ref().filter(|_| e.runtime().is_none()).unwrap_or(&vm.settings);
        door::brought(vm.id, now, &m.vm.settings)
    }

    /// Why it cannot return to the memory of each one, for whoever is about to choose.
    pub(super) async fn moments_view(&self, e: &Entry) -> Value {
        let vm = e.vm();
        let mut all = serde_json::Map::new();
        for name in self.moment_names(vm.id) {
            if let Ok(m) = read_moment(&self.moment_dir(vm.id, &name)) {
                let brought = self.brought(e, &m);
                let mut no: Vec<String> = door::also(VmPower, What::Machine(vm.id)).err().map(|e| e.message).into_iter().collect();
                no.extend(door::not_theirs(&brought));
                no.extend(self.return_objections(e, &name, &m).await);
                let brings: Vec<_> = brought.into_iter().map(|b| b.what).collect();
                all.insert(name.clone(), json!({ "bytes": m.kept.bytes, "stopped_ms": m.stopped_ms, "seconds": m.seconds, "brings": brings, "reasons": no }));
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
        no.extend(vm.require_memory_not_kept().and_then(|_| vm.require_memory_without_devices()).and_then(|_| m.vm.require_memory_without_folders(&[])).err().map(|e| e.message));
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
        e.require_awake()?;
        let disks = self.snapshot_presence(&e, name).await?;
        if disks.iter().any(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} already exists")));
        }
        self.settle_moments(&e).await?;
        self.release(&e).await?;
        // What changes while it is written is written again.
        let (live, no) = self.copy_objections(&e, 2).await?;
        if !no.is_empty() {
            return Err(Error::conflict(no.join(". ")));
        }
        for i in 0..disks.len() {
            self.widen(&e, &e.vm(), i, 1).await?;
        }
        let (begun, ran) = (Instant::now(), live.running);
        let mut tries = 1;
        let caught = loop {
            // What its firmware writes there while its memory is copied may be missing from it.
            while live.running && self.is_writing_vars(&e) && begun.elapsed() < CALM {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            match self.catch(&e, name, live.clone(), &disks).await {
                Err(why) if tries < vars::TRIES && why.is::<Restless>() => {
                    tries += 1;
                    if let Err(left) = self.drop_moment(&e, name).await {
                        break Err(why.context(left.message));
                    }
                }
                done => break done,
            }
        };
        match caught {
            Ok((m, parts)) => Ok(Some(format!("The machine stopped for {} ms: {parts}. {} MiB of memory in {:.1} s", m.stopped_ms, m.kept.bytes >> 20, begun.elapsed().as_secs_f64()))),
            Err(why) => {
                let left = self.drop_moment(&e, name).await.err().map(|b| format!(". And what was left of it could not be undone: {}", b.message)).unwrap_or_default();
                Err(Error::conflict(format!("The snapshot could not be taken, and {}: {why:#}{left}", e.how_it_is(ran).await)))
            }
        }
    }

    async fn catch(&self, e: &Entry, name: &str, live: Live, disks: &[(qemu::Drive, bool)]) -> anyhow::Result<(Moment, String)> {
        let vm = e.vm();
        let dir = self.moment_dir(vm.id, name);
        remove_all(&dir)?;
        crate::tpm::private_folder(&dir)?;
        let file = private(&dir.join(RAM))?;
        write_atomic(&dir.join(GOING), &serde_json::to_vec(&Going { ran: live.running })?)?;
        cut(&self.data, "m-noted").await;
        let begun = Instant::now();
        let read_vars = || match vm.settings.firmware {
            Firmware::Uefi => qemu::read_vars(&self.vm_dir(vm.id)).context("the variables of its firmware cannot be read").map(Some),
            Firmware::Bios => Ok(None),
        };
        let before = read_vars()?;
        let copy = self.copy_out(e, file, 2, true).await?;
        cut(&self.data, "m-copying").await;
        let enough = e.all_memory() + MARGIN / 2;
        if let Err(why) = e.sent(&copy.flow, "pre-switchover", enough).await {
            return Err(copy.failed(why).await);
        }
        copy.flow.stopped.store(true, Ordering::Relaxed);
        let (at, stopped) = (now(), Instant::now());
        let ms = |t: Instant| t.elapsed().as_millis() as u64;
        // Nothing here waits for the drive, except the snapshot of the disks: until `STATE` is there none of it counts.
        let instant = async {
            cut(&self.data, "m-stopped").await;
            let security = self.security_now(&vm).map_err(plain)?;
            let vars = read_vars()?;
            anyhow::ensure!(vars == before, Restless);
            let t = Instant::now();
            self.snapshot_disks(e, name, disks).await.map_err(plain)?;
            let of_disks = ms(t);
            cut(&self.data, "m-disks").await;
            let t = Instant::now();
            e.qmp("migrate-continue", Some(json!({ "state": "pre-switchover" }))).await.map_err(plain)?;
            let done = e.sent(&copy.flow, "completed", u64::MAX).await?;
            // QEMU stops it, and has its disks on the drive, before saying so.
            let (of_memory, before) = (ms(t), done["downtime"].as_u64().unwrap_or(0).saturating_sub(ms(stopped)));
            cut(&self.data, "m-copied").await;
            let t = Instant::now();
            if live.running {
                e.go_on().await.map_err(plain)?;
            }
            anyhow::Ok((security, vars, before + ms(stopped), format!("{before} for what it was writing to its disks, {of_disks} for their snapshot, {of_memory} for the last of its memory and {} to go on", ms(t))))
        };
        let (security, vars, stopped_ms, parts) = match instant.await {
            Ok(i) => i,
            Err(why) => return Err(copy.failed(why).await),
        };
        cut(&self.data, "m-running").await;
        let (bytes, sum) = copy.written().await?;
        let seconds = begun.elapsed().as_secs();
        self.write_security(&vm, name, &security).map_err(plain)?;
        if let Some(v) = vars {
            write_atomic(&dir.join(VARS), &v)?;
        }
        let there = e.block_devices(1).await.map_err(plain)?.remove(0).snapshots;
        let created = there.iter().find(|s| s.name == name).context("the snapshot of its disks is not there")?.created;
        let m = Moment { kept: Kept { at, bytes, sum, live, had_mib: e.all_memory() >> 20, disks: vec![] }, created, vm: vm.clone(), stopped_ms, seconds };
        write_atomic(&dir.join(STATE), &serde_json::to_vec_pretty(&m)?)?;
        cut(&self.data, "m-kept").await;
        let _ = std::fs::remove_file(dir.join(GOING));
        Ok((m, parts))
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
                    self.snapshot_cmd("-d", name, &d).await?;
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
    pub async fn snapshot_return(self: &Arc<Self>, id: u32, name: &str) -> Result<Option<String>> {
        let e = self.entry(id)?;
        // It ends up running, so it is one more way of starting it.
        door::returning(id)?;
        self.cancel_autostart(id);
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        self.require_time(&e.vm())?;
        e.require_returnable()?;
        let disks = self.snapshot_presence(&e, name).await?;
        if !disks.iter().all(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} does not exist on all disks")));
        }
        let there = self.moments_now(&e).await?;
        let m = known::<Moment>(&self.moment_dir(id, name).join(STATE)).map_err(|(why, _)| Error::conflict(format!("The memory of that snapshot cannot be used: {why}. It can return to its disks, shutting it down first")))?;
        let m = m.filter(|m| there.iter().any(|t| t.name == name && t.created == m.created));
        let m = m.ok_or_else(|| Error::conflict(format!("Snapshot {name} has no memory: it can only bring back the disks")))?;
        let no = door::not_theirs(&self.brought(&e, &m));
        if !no.is_empty() {
            let message = format!("You cannot return to the memory of that snapshot. {}. You can return to its disks, shutting it down first", no.join(". "));
            return Err(Error { status: axum::http::StatusCode::FORBIDDEN, message });
        }
        let no = self.return_objections(&e, name, &m).await;
        if !no.is_empty() {
            return Err(Error::conflict(format!("It cannot return to the memory of that snapshot: {}. It can return to its disks, shutting it down first", no.join(". "))));
        }
        // Also the disk of its template, if it has one: without it, its own could neither go back nor start afterwards.
        self.drives(&e.vm()).await?;
        // Its place as it will be, with what it has now if it runs: once its disks are back it is late to refuse it.
        let after = Vm { settings: m.vm.settings.with_labels_of(&e.vm().settings), ..e.vm() };
        let (had, will) = (promises::load(&e.vm()), promises::load(&after));
        let same = e.runtime().is_some() && will.memory_mib <= had.memory_mib && will.promise.cpu <= had.promise.cpu && will.promise.memory_mib <= had.promise.memory_mib;
        let _place = self.take_place(&after, if same { Reader::Nobody } else { Reader::Anybody })?;
        // What it has now goes, so what it gets instead is read whole before. It goes on running meanwhile:
        // reading it only once would end it before knowing whether it can return.
        let (ran, begun) = (e.runtime().is_some(), Instant::now());
        let (ram, sum) = (self.moment_dir(id, name).join(RAM), m.kept.sum.clone());
        if !blocking(move || is_whole(&ram, &sum)).await? {
            return Err(Error::conflict("The file with the memory of that snapshot is damaged, and nothing was changed. It can return to its disks, shutting it down first"));
        }
        let (checked, off) = (begun.elapsed(), Instant::now());
        self.begin_return(&e, name, true)?;
        e.guest.returning.store(false, Ordering::SeqCst);
        self.finish_return(&e).await?;
        let back = off.elapsed();
        self.bring_up(&e, None, Reader::Nobody).await?;
        let off = e.went_on().unwrap_or_else(Instant::now).duration_since(off);
        let s = |d: Duration| format!("{:.1} s", d.as_secs_f64());
        let parts = format!("{} for its disks and {} to load its memory", s(back), s(off.saturating_sub(back)));
        Ok(Some(match ran {
            true => format!("The machine was off for {}: {parts}. Before that its memory was checked in {}, with the machine still running", s(off), s(checked)),
            false => format!("It runs after {}: {} to check its memory, {parts}", s(checked + off), s(checked)),
        }))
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
        if e.is_astray() {
            return e.require_awake();
        }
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
    use crate::auth::Identity;
    use crate::model::Card;
    use crate::users::{Access, Role};
    use crate::users_api::as_whoever;

    /// What the snapshot of the first disk has in the sector where the guest writes its numbers.
    async fn in_snapshot(m: &Manager, name: &str) -> u32 {
        let (disk, raw) = (disk_path(&m.vm_dir(100), 0), m.data.join("look.raw"));
        let which = format!("snapshot.name={name}");
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-U".as_ref(), "-l".as_ref(), which.as_ref(), "-O".as_ref(), "raw".as_ref(), disk.as_os_str(), raw.as_os_str()]).await.unwrap();
        super::super::tests::second_sector(&raw)
    }

    async fn names(m: &Manager) -> Vec<String> {
        m.snapshots(100).await.unwrap().into_iter().map(|s| s.name).collect()
    }

    /// It is taken while its firmware writes its variables, as it does in its first start. When it comes back, and before it runs, the machine
    /// has to see the same that was kept beside its memory. OXHIVE_TEST_TIMES says how many times.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "takes long"]
    async fn its_uefi_variables_come_back_whole() {
        let times = std::env::var("OXHIVE_TEST_TIMES").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
        for n in 0..times {
            let lab = Lab::new().await;
            let m = lab.0.clone();
            assert!(m.tools.uefi.is_some(), "install ovmf");
            let e = m.entry(100).unwrap();
            m.update(100, Settings { firmware: Firmware::Uefi, memory_mib: 256, ..e.vm().settings }, false).await.unwrap();
            let read = || std::fs::read(qemu::vars_path(&m.vm_dir(100))).unwrap();
            m.start(100).await.unwrap();
            let (first, begun) = (read(), Instant::now());
            while read() == first {
                assert!(begun.elapsed() < Duration::from_secs(120), "its firmware writes nothing");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let begun = Instant::now();
            let said = m.snapshot_with_memory(100, "one").await;
            println!("SNAPSHOT {n}: {:.1} s after it began to write. {said:?}", begun.elapsed().as_secs_f64());
            said.unwrap();
            m.stop(100).await.unwrap();
            let kept = std::fs::read(m.moment_dir(100, "one").join(VARS)).unwrap();
            CUTS.lock().unwrap().get_or_insert_default().insert(lab.1.clone(), ("poured".into(), false));
            let back = tokio::spawn({
                let m = m.clone();
                async move { m.snapshot_return(100, "one").await }
            });
            let begun = Instant::now();
            while !CUTS.lock().unwrap().as_ref().unwrap()[&lab.1].1 {
                assert!(begun.elapsed() < Duration::from_secs(120) && !back.is_finished(), "it does not come back");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let long = kept.len().min(0x84000);
            let seen = m.flash(&e, long).await.unwrap();
            let lost = seen.iter().zip(&kept).filter(|(a, b)| a != b).count();
            println!("RETURN {n}: {lost} bytes of {long} are not as they were kept");
            assert_eq!(lost, 0);
            back.abort();
            let _ = back.await;
            CUTS.lock().unwrap().as_mut().unwrap().remove(&lab.1);
            crate::process::send(e.runtime().unwrap().pid, sysinfo::Signal::Kill);
            while e.runtime().is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            lab.end().await;
        }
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
            let said = m.snapshot_return(100, "one").await.unwrap().unwrap();
            assert!(said.starts_with("The machine was off for ") && said.ends_with("with the machine still running"), "{said}");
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
        qemu::img(&second.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), disk_path(&second.vm_dir(100), 1).as_os_str(), raw.as_os_str()]).await.unwrap();
        assert_eq!(std::fs::read(&raw).unwrap()[..1 << 20], vec![3; 1 << 20]);
        std::fs::remove_file(raw).unwrap();
        second.snapshot_delete(100, "one").await.unwrap();
        assert!(!second.vm_dir(100).join(MOMENTS).exists() && second.snapshots(100).await.unwrap().is_empty());
    }

    /// A slow drive gets to its part later, and the memory is still of that snapshot.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_was_late_does_not_take_its_memory_from_it() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        counts(m, 5).await;
        m.snapshot_with_memory(100, "one").await.unwrap();
        m.stop(100).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let second = m.drives(&m.entry(100).unwrap().vm()).await.unwrap().remove(1);
        for flag in ["-d", "-c"] {
            m.snapshot_cmd(flag, "one", &second).await.unwrap();
        }
        assert!(m.snapshots(100).await.unwrap()[0].memory.is_some());
        m.snapshot_return(100, "one").await.unwrap();
        goes_on(m, count(m).await).await;
        lab.end().await;
    }

    /// Nothing that it has is spent or ended while the disk of its template is not there.
    #[tokio::test(flavor = "multi_thread")]
    async fn without_the_disk_of_its_template_nothing_is_touched() {
        let lab = counting().await;
        let mut m = lab.0.clone();
        let new = |v: Value| serde_json::from_value(v).unwrap();
        m.clone_vm(100, new(json!({ "id": 101, "name": "origin" }))).await.unwrap();
        m.delete(100).await.unwrap();
        m.set_template(101, true).await.unwrap();
        m.clone_vm(101, new(json!({ "id": 100, "name": "linked", "linked": true }))).await.unwrap();
        m.start(100).await.unwrap();
        counts(&m, 20).await;
        m.snapshot_with_memory(100, "one").await.unwrap();
        let then = in_snapshot(&m, "one").await;
        let last = counts(&m, then + 20).await;
        let lower = disk_path(&m.vm_dir(101), 0);
        let away = lower.with_extension("away");
        let lost = |e: Error| assert!(e.message.contains("template, which is missing"), "{}", e.message);
        // One that runs has it open and does not notice, but it could not start again. Windows does not let it be taken away.
        #[cfg(unix)]
        {
            let pid = m.entry(100).unwrap().runtime().unwrap().pid;
            std::fs::rename(&lower, &away).unwrap();
            lost(m.snapshot_return(100, "one").await.unwrap_err());
            assert_eq!(m.entry(100).unwrap().runtime().map(|r| r.pid), Some(pid));
            counts(&m, last + 5).await;
            std::fs::rename(&away, &lower).unwrap();
        }
        m.suspend(100).await.unwrap();
        let written = on_disk(&m).await;
        assert!(written >= last);
        std::fs::rename(&lower, &away).unwrap();
        for again in [false, true] {
            if again {
                // As if the node had been restarted.
                m.disconnect().await;
                m = Lab::open(&lab.1);
                m.adopt().await;
            }
            lost(m.start(100).await.unwrap_err());
            assert!(m.snapshot_return(100, "one").await.unwrap_err().message.contains("is suspended"));
            assert!(m.backup(100, false).await.is_err(), "a copy without what is in the template is not one");
            let e = m.entry(100).unwrap();
            assert!(e.is_suspended() && !e.is_returning() && e.runtime().is_none());
            let there = m.memory_check(100).await.unwrap();
            println!("{there}");
            assert!(there["suspended"].is_object() && there["snapshots"]["one"].is_object(), "{there}");
        }
        std::fs::rename(&away, &lower).unwrap();
        m.start(100).await.unwrap();
        goes_on(&m, written).await;
        m.snapshot_return(100, "one").await.unwrap();
        let c = count(&m).await;
        assert!(c >= then && c < last, "{then} {c} {last}");
        // Switched off, it does not stay halfway either.
        m.stop(100).await.unwrap();
        let written = on_disk(&m).await;
        std::fs::rename(&lower, &away).unwrap();
        lost(m.snapshot_return(100, "one").await.unwrap_err());
        lost(m.snapshot_rollback(100, "one").await.unwrap_err());
        lost(m.start(100).await.unwrap_err());
        assert!(!m.memory_dir(100).exists() && m.entry(100).unwrap().require_awake().is_ok());
        std::fs::rename(&away, &lower).unwrap();
        assert_eq!(on_disk(&m).await, written);
        m.snapshot_rollback(100, "one").await.unwrap();
        assert_eq!(on_disk(&m).await, then);
        // And if it never comes back, it can still be deleted.
        std::fs::remove_file(&lower).unwrap();
        lost(m.start(100).await.unwrap_err());
        m.delete(100).await.unwrap();
        m.delete(101).await.unwrap();
    }

    fn who(role: Role) -> Option<Arc<Identity>> {
        let vms = (role != Role::Administrator).then(|| [100].into());
        Some(Arc::new(Identity { user: "ana".into(), access: Access { role, vms }.into(), session: Some("s".into()), token: None }))
    }

    /// What somebody took away does not come back with whoever may only use snapshots.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_taken_away_only_comes_back_with_who_could_give_it() {
        let lab = counting().await;
        let m = &lab.0;
        std::fs::create_dir_all(m.iso_dir()).unwrap();
        std::fs::write(m.iso_dir().join("x.iso"), vec![0; 1 << 20]).unwrap();
        let plain = m.entry(100).unwrap().vm().settings;
        let with = |change: &dyn Fn(&mut Settings)| { let mut s = plain.clone(); change(&mut s); s };
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let card = |v: Value| vec![serde_json::from_value::<Card>(v).unwrap()];
        let kinds: [(&str, Settings); 4] = [
            ("the disc x.iso", with(&|s| s.iso = Some("x.iso".into()))),
            (&format!("with ports of the node: {port}"), with(&|s| s.networks = card(json!({ "mode": "user", "forwards": [{ "host": port, "guest": 22 }] })))),
            ("96 MiB of memory instead of 64", with(&|s| s.memory_mib = 96)),
            ("2 processors instead of 1", with(&|s| s.cores = 2)),
        ];
        for (n, (words, had)) in kinds.into_iter().enumerate() {
            let name = format!("s{n}");
            m.update(100, had.clone(), false).await.unwrap();
            m.start(100).await.unwrap();
            counts(m, 5).await;
            m.snapshot_with_memory(100, &name).await.unwrap();
            // While it still has it, it is nobody's gift.
            as_whoever(who(Role::Operator), m.snapshot_return(100, &name)).await.unwrap();
            goes_on(m, count(m).await).await;
            // Taken away for its next start, or while it is off: both count.
            if n % 2 == 0 {
                m.update(100, plain.clone(), true).await.unwrap();
            }
            m.stop(100).await.unwrap();
            if n % 2 == 1 {
                m.update(100, plain.clone(), false).await.unwrap();
            }
            let before = on_disk(m).await;
            let no = as_whoever(who(Role::Operator), m.snapshot_return(100, &name)).await.unwrap_err();
            assert!(no.status == 403 && no.message.contains(words) && no.message.contains("Change settings and disks"), "{words}: {}", no.message);
            let e = m.entry(100).unwrap();
            assert!(e.runtime().is_none() && !e.is_suspended() && on_disk(m).await == before, "{words}: nothing was changed");
            let look = as_whoever(who(Role::Operator), m.memory_check(100)).await.unwrap()["snapshots"][&name]["reasons"].to_string();
            assert!(look.contains(words), "{look}");
            // Whoever could give it is told before, and brings it back.
            let look = as_whoever(who(Role::Administrator), m.memory_check(100)).await.unwrap()["snapshots"][&name].clone();
            assert!(look["brings"].to_string().contains(words) && look["reasons"] == json!([]), "{look}");
            as_whoever(who(Role::Administrator), m.snapshot_return(100, &name)).await.unwrap();
            let s = m.entry(100).unwrap().vm().settings;
            assert_eq!((s.iso, s.memory_mib, s.cores), (had.iso, had.memory_mib, had.cores));
            // From off, what it would start with is what counts: it was only brought back this time.
            m.stop(100).await.unwrap();
            assert_eq!(as_whoever(who(Role::Operator), m.snapshot_return(100, &name)).await.unwrap_err().status, 403);
            m.update(100, plain.clone(), false).await.unwrap();
        }
        // Those that need more than this node has here: what the snapshot says is written by hand.
        m.start(100).await.unwrap();
        counts(m, 5).await;
        m.snapshot_with_memory(100, "s").await.unwrap();
        let file = m.moment_dir(100, "s").join(STATE);
        let good: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let named = |more: Value| { let mut c = json!({ "mode": "named", "network": "lan" }); c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); json!([c]) };
        for (words, key, value) in [
            ("a card in the network lan,", "networks", named(json!({}))),
            ("without protection against false addresses", "networks", named(json!({ "any_address": true }))),
            ("without protection against other DHCP servers", "networks", named(json!({ "dhcp_server": true }))),
            ("with fixed addresses", "networks", named(json!({ "addresses": ["192.0.2.9"] }))),
            ("a card in the bridge br0", "networks", json!([{ "mode": "bridge", "bridge": "br0" }])),
            ("the folder media of the node", "folders", json!([{ "name": "media", "write": true }])),
            ("the screen and sound", "screen", json!({ "sound": true })),
        ] {
            let mut v = good.clone();
            v["vm"]["settings"][key] = value;
            std::fs::write(&file, v.to_string()).unwrap();
            let at = count(m).await;
            let no = as_whoever(who(Role::Operator), m.snapshot_return(100, "s")).await.unwrap_err();
            assert!(no.status == 403 && no.message.contains(words), "{words}: {}", no.message);
            goes_on(m, at + 1).await;
            let look = as_whoever(who(Role::Administrator), m.memory_check(100)).await.unwrap()["snapshots"]["s"].clone();
            assert!(look["brings"].to_string().contains(words.trim_end_matches(',')) && !look["reasons"].to_string().contains("taken away"), "{look}");
        }
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_place_for_it_nothing_is_touched() {
        let lab = counting().await;
        let m = &lab.0;
        let mut s = m.entry(100).unwrap().vm().settings;
        s.resources = Some(crate::resources::Resources { cpu_guaranteed: Some(50), ..Default::default() });
        m.update(100, s, false).await.unwrap();
        m.start(100).await.unwrap();
        counts(m, 5).await;
        m.snapshot_with_memory(100, "one").await.unwrap();
        // What it already had goes on being its own, however full the node is.
        m.pretend_starting(900, m.room().cpu);
        m.snapshot_return(100, "one").await.unwrap();
        goes_on(m, count(m).await).await;
        m.stop(100).await.unwrap();
        let before = on_disk(m).await;
        let said = m.snapshot_return(100, "one").await.unwrap_err().message;
        assert!(said.contains("leaves no place"), "{said}");
        let e = m.entry(100).unwrap();
        assert!(e.runtime().is_none() && !e.is_suspended() && on_disk(m).await == before);
        m.pretend_starting(900, 0);
        m.snapshot_return(100, "one").await.unwrap();
        goes_on(m, count(m).await).await;
        lab.end().await;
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
                    if memory { first.snapshot_return(100, "s").await.map(drop) } else { first.snapshot_rollback(100, "s").await }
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
