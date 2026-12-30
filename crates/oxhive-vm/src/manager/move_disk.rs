//! Moves the disk of a machine to another location, running or stopped.
//!
//! What decides which of the two files is the disk is always the configuration of the machine,
//! which changes in a single step and only once both are equal. The other one is deleted later,
//! and until then it is on the list of leftovers, so a crash at any point leaves one valid disk.
//!
//! In a running machine QEMU makes both equal and waits, holding the writes of the guest, until
//! the configuration is saved. `moving.json` lets a new server finish what one that died began.

use super::backup::{Busy, Job, Occupied};
use super::brake::Brake;
use super::storage::{aside, capital};
use super::template::{Copy, RESERVE};
use super::*;
use crate::model::Place;
use anyhow::ensure;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::Ordering;

/// Longest a drive may take to answer before the move is given up.
const STALL: Duration = Duration::from_secs(120);
const PIECE: usize = 64 << 10;
/// Written out every so often, or at the end the drive would have to take it all at once.
const FLUSH_EVERY: u64 = 256 << 20;
const GIVEN_UP: &str = "The copy was cancelled";

/// Longest that others wait until it is settled.
pub(super) const ENDS: Duration = Duration::from_secs(30);

/// A move in a running machine that is not settled yet.
#[derive(Serialize, Deserialize)]
struct Moving {
    /// Its number: others may come and go before this is settled.
    disk: usize,
    from: Option<Place>,
    to: Option<Place>,
    /// Whether each one is encrypted.
    #[serde(default)]
    was_locked: bool,
    #[serde(default)]
    locked: bool,
    /// Names of both files inside QEMU.
    old_node: String,
    new_node: String,
}

impl Moving {
    fn is_done(&self, disk: &Disk) -> bool {
        (&disk.place, disk.encrypted) == (&self.to, self.locked)
    }

    fn job(&self) -> String {
        format!("move{}", self.disk)
    }
}

/// Copies a file exactly, whatever is in it, and reads the copy back. Empty pieces are left as holes.
/// `len` because a volume is larger than what is in it.
fn copy_file(from: &Path, to: &Path, len: u64, busy: &Busy) -> anyhow::Result<()> {
    let mut a = storage::read_image(from)?;
    let mut b = storage::write_image(to)?;
    busy.total.store(len * 2, Ordering::Relaxed);
    b.room(len)?;
    let (mut buf, mut other) = (vec![0; 16 * PIECE], vec![0; 16 * PIECE]);
    let mut pending = 0;
    let step = |done: u64| {
        busy.done.store(done, Ordering::Relaxed);
        ensure!(!busy.cancelled(), GIVEN_UP);
        Ok(())
    };
    let mut at = 0;
    while at < len {
        let n = buf.len().min((len - at) as usize);
        a.read_exact(&mut buf[..n])?;
        for (i, piece) in buf[..n].chunks(PIECE).enumerate() {
            if piece.iter().any(|x| *x != 0) {
                b.seek(SeekFrom::Start(at + (i * PIECE) as u64))?;
                b.write_all(piece)?;
                pending += piece.len() as u64;
            }
        }
        at += n as u64;
        if pending >= FLUSH_EVERY {
            b.sync()?;
            pending = 0;
        }
        step(at)?;
    }
    b.sync()?;
    storage::sync_folder(to)?;
    b.forget();
    a.rewind()?;
    b.rewind()?;
    let mut at = 0;
    while at < len {
        let n = buf.len().min((len - at) as usize);
        a.read_exact(&mut buf[..n])?;
        b.read_exact(&mut other[..n])?;
        ensure!(buf[..n] == other[..n], "the copy is not equal to the original: the new drive does not keep what is written to it");
        at += n as u64;
        step(len + at)?;
    }
    ensure!(storage::is_fixed(from) || std::fs::metadata(from)?.len() == len, "the original changed during the copy: something else is using it");
    Ok(())
}

impl Manager {
    fn journal(&self, id: u32) -> PathBuf {
        self.vm_dir(id).join("moving.json")
    }

    pub(super) fn has_disk_move(&self, id: u32) -> bool {
        self.journal(id).exists()
    }

    /// Whether the file is one of the two of a move that is not settled.
    pub(super) fn in_disk_move(&self, id: u32, spot: &storage::Spot) -> bool {
        let Ok(text) = std::fs::read(self.journal(id)) else { return self.has_disk_move(id) };
        let Ok(m) = serde_json::from_slice::<Moving>(&text) else { return true };
        [(&m.from, m.was_locked), (&m.to, m.locked)].into_iter().any(|(p, locked)| Self::spot(id, m.disk, p, locked) == *spot)
    }

    pub fn cancel_disk_move(&self, id: u32) -> Result<()> {
        match &*self.entry(id)?.busy.lock().unwrap() {
            Some(b) if b.job == Job::Move => b.cancel(),
            _ => return Err(Error::conflict("No disk of this machine is being moved")),
        }
        Ok(())
    }

    /// `location` is none for the data folder.
    pub async fn move_disk(self: &Arc<Self>, id: u32, number: usize, location: Option<String>) -> Result<()> {
        self.move_disk_knowing(id, number, location, false).await
    }

    /// `risk`: also if it is not known whether its QEMU can lose a write. See `flaws`.
    pub async fn move_disk_knowing(self: &Arc<Self>, id: u32, number: usize, location: Option<String>, risk: bool) -> Result<()> {
        self.move_to(id, number, Some(location), false, risk).await
    }

    /// Encrypts the disks of a machine, on or off, each one where it is. One by one: if this is cut short, each disk is
    /// whole, the machine works, and the rest is done by asking for it again.
    pub async fn encrypt_disks(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Err(Error::bad("The machine has no disks"));
        }
        if vm.every_disk().all(|(_, d)| d.encrypted) {
            return Err(Error::conflict("The disks of this machine are already encrypted"));
        }
        if e.runtime().is_some()
            && let Some(f) = self.flaw(&e).await?
        {
            return Err(Error::conflict(format!("{}. Shut it down, and encrypt it then", f.text)));
        }
        let mut open = vec![];
        for i in (0..vm.disks.len()).filter(|i| !vm.disks[*i].encrypted) {
            open.push(self.disk_file(&vm, i)?);
            self.move_to(id, vm.number(i), None, true, false).await?;
        }
        // They are deleted by themselves afterwards, but whoever asked for this has to know if they are still there.
        self.clean_leftovers().await;
        let left = aside(Duration::from_secs(30), move || open.into_iter().filter(|f| !matches!(f.try_exists(), Ok(false))).map(|f| f.display().to_string()).collect::<Vec<_>>()).await;
        match left {
            Some(l) if l.is_empty() => Ok(()),
            Some(l) => Err(Error::conflict(format!("The disks are encrypted, but the copy without encryption that was there could not be deleted yet: {}. Oxhive tries again by itself", l.join(", ")))),
            None => Err(Error::conflict("The disks are encrypted, but the drive does not answer whether the copy without encryption is still there")),
        }
    }

    /// Nobody else would find it encrypted. It is asked again at the end, because it takes a while.
    fn require_only_here(&self, e: &Entry) -> Result<()> {
        if e.ha.is_marked() {
            return Err(Error::conflict("Other nodes may start this machine, which is protected by high availability, and they would not have its keys: remove its protection first"));
        }
        if self.is_replicated(e.vm().id)? {
            return Err(Error::conflict("This machine is copied to another site all the time, which cannot be done yet with encrypted disks: stop that first"));
        }
        Ok(())
    }

    /// What prevents encrypting a disk, with the machine held. Nothing was touched.
    async fn require_encryptable(&self, e: &Entry) -> Result<()> {
        let vm = e.vm();
        self.keys.with(|_| Ok(()))?;
        if vm.template {
            return Err(Error::conflict("A template cannot be encrypted: the machines made from it would need its keys"));
        }
        self.require_only_here(e)?;
        if !vm.detached.is_empty() {
            return Err(Error::conflict("This machine has detached disks, which would stay without encryption: attach them or delete them first"));
        }
        // Before touching any: the rest would be encrypted and this one not.
        for l in vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| &p.location) {
            let site = self.storage.site(Some(l))?;
            if site.is_replicated() {
                return Err(site.no_keys());
            }
        }
        let first = self.drives(&vm).await?;
        let files = first.iter().filter(|d| d.key.is_none());
        for d in files {
            if !d.bases.is_empty() || d.behind.is_some() {
                return Err(Error::conflict("Its disks depend on those of another machine: make a full copy, and encrypt that one"));
            }
        }
        let snapshots = match e.runtime() {
            Some(_) => e.block_devices(vm.disks.len()).await?.into_iter().any(|d| !d.snapshots.is_empty()),
            None => {
                let mut any = false;
                for d in &first {
                    any |= !self.disk_snapshots(&d.path).await?.is_empty();
                }
                any
            }
        };
        if snapshots {
            return Err(Error::conflict("This machine has snapshots, which the encrypted disks would not have: delete them first"));
        }
        Ok(())
    }

    /// To another location or, without one, where it is; and encrypted, or as it was.
    async fn move_to(self: &Arc<Self>, id: u32, number: usize, location: Option<Option<String>>, lock: bool, risk: bool) -> Result<()> {
        // One full copy at a time, so as not to saturate the disks of the node.
        let _turn = crate::tasks::waited(self.copy_turn.lock(), super::ONE_COPY).await;
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        e.require_idle()?;
        e.require_awake()?;
        self.require_unlinked(id)?;
        self.require_no_copies(&e.vm())?;
        self.require_unshared(&e)?;
        if lock {
            self.require_encryptable(&e).await?;
        }
        self.release(&e).await?;
        let vm = e.vm();
        let index = vm.position(number)?;
        let source = self.disk_file(&vm, index)?;
        let was = vm.disks[index].encrypted;
        let (locked, same) = (was || lock, vm.disks[index].place.as_ref().map(|p| p.location.clone()));
        let location = location.unwrap_or(same);
        // An encrypted one is not written whole: see `Kept::Locked`.
        let whole = !locked && self.goes_whole(&source, &*self.storage.site(location.as_deref())?).await?;
        if was == locked && vm.disks[index].place.as_ref().map(|p| &p.location) == location.as_ref() && !whole {
            return Err(Error::bad("The disk is already there"));
        }
        if e.runtime().is_some() {
            self.require_sound(&e, risk).await?;
        }
        self.drive(number, source.clone()).await?;
        let base = match &vm.disks[index].place {
            Some(p) => p.base,
            None => match storage::made_from(&source).await? {
                Some(b) => Some(self.owner_of(&b).ok_or_else(|| Error::conflict("This disk depends on another that belongs to no machine"))?),
                None => None,
            },
        };
        let (_occupied, busy) = Occupied::new(&e, Job::Move);
        if vm.disks[index].place.as_ref().map(|p| &p.location) != location.as_ref() {
            crate::tasks::place(&location.as_ref().map_or("To the data folder".into(), |l| format!("To location {l}")));
        }
        let mut new = self.allot(&self.vm_dir(id), number, &vm.settings.name, vm.disks[index].size_gib, location.as_deref(), locked).await?;
        if let Some(p) = &mut new.place {
            p.base = base;
        }
        // Whichever of the two is not the disk at the end is deleted.
        let _old = self.hold(vec![Self::spot(id, number, &vm.disks[index].place, was)])?;
        if locked && !was {
            self.note_open_copy(id, Self::spot(id, number, &vm.disks[index].place, was))?;
        }
        let size = if whole { self.inside(&source).await? } else { self.stored(&source).await? };
        if self.free_beside(&new.path).await? < size.saturating_add(RESERVE) {
            return Err(Error::conflict(format!("Not enough free space there: {} MiB are needed", (size + RESERVE) >> 20)));
        }
        if e.runtime().is_some() {
            let mut op = op;
            if whole {
                // It may take long, and meanwhile the machine can be stopped as always.
                drop(op);
                busy.total.store(0, Ordering::Relaxed);
                self.create_whole(&new.path, size, None, &self.vm_dir(id), &busy).await?;
                op = e.op.lock().await;
                if e.runtime().is_none() {
                    return Err(Error::conflict("The machine was switched off during the move. The disk stays where it was"));
                }
            }
            return self.move_running(&e, op, index, &source, &new, (whole, locked), &busy).await;
        }
        drop(op);
        if whole {
            // It refuses if another QEMU is writing to it.
            self.create_whole(&new.path, size, Some(&source), &self.vm_dir(id), &busy).await?;
            let _op = e.op.lock().await;
            self.require_unshared(&e)?;
            let mut vm = e.vm();
            vm.disks[index].place = new.place.clone();
            return self.save(&e, vm);
        }
        if locked && !was {
            let key = self.new_key(location.as_deref()).await?;
            // What QEMU leaves while it copies goes there, and a new server cleans it.
            let dir = self.building()?;
            let source = qemu::image_options(&source);
            let copy = Copy { to: new.path.clone(), source: source.clone(), size: vm.disks[index].size_gib << 30, whole: false, opens: None, key: Some(key) };
            self.copy_images(&[copy], &dir.0, &busy).await?;
            self.compare(&source, number, &new.path, &busy).await?;
        } else {
            let len = self.length(number, &source).await?;
            if let Some(p) = &mut new.place {
                p.widest = self.make_room(&vm, index, &new.path, len).await?;
            }
            self.copy_stopped(&source, &new.path, len, &busy).await?;
            if locked {
                self.tag_again(number, &new.path, location.as_deref()).await?;
            }
        }
        let _op = e.op.lock().await;
        self.require_unshared(&e)?;
        if lock {
            self.require_only_here(&e)?;
        }
        let mut vm = e.vm();
        (vm.disks[index].place, vm.disks[index].encrypted) = (new.place.clone(), locked);
        self.save(&e, vm)
    }

    /// The one that is about to be deleted, with its encrypted copy.
    async fn compare(&self, source: &str, number: usize, copy: &Path, busy: &Busy) -> Result<()> {
        let key = self.drive(number, copy.into()).await?.key.context("the copy is not encrypted")?;
        let target = format!("{},encrypt.key-secret=key", qemu::image_options(copy));
        let keys = [("key", &*key)];
        let look = qemu::img_with(&self.tools, &keys, ["compare", "--image-opts", source, &target]);
        tokio::pin!(look);
        loop {
            tokio::select! {
                r = &mut look => return r.map(drop).map_err(|e| e.context("the copy is not equal to the original").into()),
                _ = tokio::time::sleep(Duration::from_millis(200)) => if busy.cancelled() {
                    return Err(Error::conflict(GIVEN_UP));
                }
            }
        }
    }

    async fn copy_stopped(&self, source: &Path, target: &Path, len: u64, busy: &Arc<Busy>) -> Result<()> {
        // It refuses if another QEMU, maybe in another computer, is writing to it.
        qemu::img(&self.tools, ["info".as_ref(), "-f".as_ref(), "qcow2".as_ref(), source.as_os_str()]).await?;
        let (from, to, b) = (source.to_path_buf(), target.to_path_buf(), busy.clone());
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || drop(tx.send(copy_file(&from, &to, len, &b))));
        let (mut seen, mut since) = (0, Instant::now());
        loop {
            tokio::select! {
                done = &mut rx => match done.context("internal failure")? {
                    Err(e) if busy.cancelled() => return Err(Error::conflict(format!("{e:#}"))),
                    done => break done?,
                },
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
            let done = busy.done.load(Ordering::Relaxed);
            if done != seen {
                (seen, since) = (done, Instant::now());
            }
            if since.elapsed() > if busy.cancelled() { Duration::from_secs(10) } else { STALL } {
                // The thread stops by itself if the drive ever answers.
                busy.cancel();
                return Err(Error::conflict("A drive stopped answering, so the disk stays as it was"));
            }
        }
        // The path to the disk it is made from may be another one from here.
        let Some(base) = storage::made_from(source).await? else { return Ok(()) };
        if storage::is_replicated(target) {
            return Err(Error::conflict("This disk depends on its template, and one kept in several nodes cannot. Move it while the machine runs, which makes it complete"));
        }
        let name = self.base_name(&base, target);
        let held = storage::hear(target, false).await?;
        let args = ["rebase", "-u", "-f", "qcow2", "-F", "qcow2", "-b", &name].map(AsRef::<std::ffi::OsStr>::as_ref);
        qemu::img(&self.tools, args.into_iter().chain([target.as_os_str()])).await?;
        if storage::made_from(target).await? != Some(base) {
            return Err(anyhow::anyhow!("the copy does not find the disk of its template").into());
        }
        storage::kept(held, target).await
    }

    // ---- Running machines ----

    #[allow(clippy::too_many_arguments)]
    async fn move_running(self: &Arc<Self>, e: &Arc<Entry>, op: tokio::sync::MutexGuard<'_, ()>, index: usize, source: &Path, new: &storage::NewFile, (whole, locked): (bool, bool), busy: &Arc<Busy>) -> Result<()> {
        let pid = e.runtime().map_or(0, |r| r.pid);
        let begun = self.begin_mirror(e, index, source, new, (whole, locked)).await;
        // From here on the machine can be shut down or stopped as usual.
        drop(op);
        let mut ending = None;
        let mirrored = match begun {
            Ok(m) => self.follow_mirror(e, &m, &new.path, busy, &mut ending).await.map(|_| m),
            Err(err) => Err(err),
        };
        // However it ended.
        let _ = e.unbrake().await;
        let _op = e.op.lock().await;
        let finished = match mirrored {
            Ok(m) => self.finish_mirror(e, m).await,
            Err(err) => Err(err),
        };
        let gone = self.probe(pid).is_none();
        let settled = self.settle_disk_move(e).await;
        drop(ending);
        let moved = (&e.vm().disks[index].place, e.vm().disks[index].encrypted) == (&new.place, locked);
        if moved {
            self.note_moved(e, index).await;
        }
        match (finished, settled) {
            (Err(_), Ok(())) if moved => Ok(()),
            (Err(_), _) if busy.cancelled() => Err(Error::conflict(GIVEN_UP)),
            (Err(_), _) if gone => Err(Error::conflict("The machine was switched off during the copy. The disk stays as it was")),
            (Err(err), _) => Err(Error { message: format!("The disk stays as it was, and the machine was not affected. {}", err.message), ..err }),
            (Ok(()), Err(err)) => Err(err),
            (Ok(()), Ok(())) if moved => Ok(()),
            (Ok(()), Ok(())) => Err(anyhow::anyhow!("QEMU did not switch to the new disk, so it stays as it was").into()),
        }
    }

    /// If it was paused because of its disk, what QEMU says of it until it is resumed is of the place it had.
    async fn note_moved(&self, e: &Entry, index: usize) {
        self.refresh(e).await;
        if let Some(p) = e.problem.lock().unwrap().as_mut() {
            p.moved.push(e.vm().number(index));
        }
        self.refresh(e).await;
    }

    async fn begin_mirror(self: &Arc<Self>, e: &Entry, index: usize, source: &Path, new: &storage::NewFile, (whole, locked): (bool, bool)) -> Result<Moving> {
        let (id, number) = (e.vm().id, e.vm().number(index));
        let disk = e.block_devices(e.vm().disks.len()).await?.remove(index);
        if !disk.snapshots.is_empty() {
            return Err(Error::conflict("This disk has snapshots, which can only be moved with the machine stopped: shut it down or delete them"));
        }
        // One in several nodes has everything in it.
        let base = storage::made_from(source).await?.filter(|_| !storage::is_replicated(&new.path));
        let name = base.as_ref().map(|b| self.base_name(b, &new.path));
        if !whole {
            let key = if locked { Some(self.new_key(new.place.as_ref().map(|p| p.location.as_str())).await?) } else { None };
            self.create_image(&new.path, Some(disk.size), name.as_deref(), key).await?;
        }
        self.open_one(&new.path).await?;
        let drive = self.drive(number, new.path.clone()).await?;
        let m = Moving {
            disk: number,
            from: e.vm().disks[index].place.clone(),
            to: new.place.clone(),
            was_locked: e.vm().disks[index].encrypted,
            locked,
            old_node: disk.node,
            new_node: format!("disk{number}-{}", crate::auth::random_hex(4)?),
        };
        write_atomic(&self.journal(id), &serde_json::to_vec(&m)?)?;
        // A confined QEMU cannot open what was not there when it started. That may be also what the
        // disk was made from, if it was attached later.
        let files: Vec<Value> = if storage::is_replicated(&new.path) {
            vec![storage::file_of(&new.path, self.session_of(&new.path).as_deref())]
        } else {
            e.give_disk(&m.new_node, &drive).await?.into_iter().map(|(driver, name)| json!({ "driver": driver, "filename": name })).collect()
        };
        let mut disk = json!({});
        for file in files.into_iter().rev() {
            // The name that it has inside starts from its folder, which QEMU is not told.
            let behind = std::mem::replace(&mut disk, json!({ "driver": "qcow2", "file": file }));
            if behind["driver"].is_string() {
                disk["backing"] = behind;
            }
        }
        disk["node-name"] = json!(m.new_node);
        disk["discard"] = json!(if drive.keeps { "ignore" } else { "unmap" });
        disk["cache"] = json!({ "direct": drive.direct, "no-flush": false });
        let key = qemu::key_name(&m.new_node);
        if let Some(k) = &drive.key {
            disk["encrypt"] = json!({ "format": "luks", "key-secret": key });
            e.qmp("object-add", Some(json!({ "qom-type": "secret", "id": key, "data": *k.reveal() }))).await?;
        }
        let added = e.qmp("blockdev-add", Some(disk)).await;
        if drive.key.is_some() {
            e.qmp("object-del", Some(json!({ "id": key }))).await?;
        }
        added?;
        e.qmp("blockdev-mirror", Some(json!({
            "job-id": m.job(), "device": format!("disk{number}"), "target": m.new_node, "sync": if base.is_some() { "top" } else { "full" },
            // If the new drive fails, what ends is the move.
            "on-source-error": "report", "on-target-error": "report", "auto-finalize": false, "auto-dismiss": false,
        }))).await?;
        Ok(m)
    }

    async fn job(&self, e: &Entry, job: &str) -> Result<Option<Value>> {
        let all = e.qmp("query-jobs", None).await?;
        Ok(all.as_array().and_then(|l| l.iter().find(|j| j["id"] == job)).cloned())
    }

    /// Waits until both files are equal and QEMU holds the writes of the guest. `ending`: from before that until it is let go,
    /// only what switches the machine off, pauses it or restarts it begins.
    async fn follow_mirror<'a>(&self, e: &'a Entry, m: &Moving, target: &Path, busy: &Busy, ending: &mut Option<tokio::sync::RwLockWriteGuard<'a, ()>>) -> Result<()> {
        let mut looked = Instant::now();
        let mut wait = Duration::from_millis(200);
        let at = e.vm().position(m.disk)?;
        let mut brake = Brake::new(at..at + 1);
        loop {
            let j = self.job(e, &m.job()).await?.ok_or_else(|| Error::conflict("QEMU gave up the copy"))?;
            let number = |k: &str| j[k].as_u64().unwrap_or(0);
            busy.done.store(number("current-progress"), Ordering::Relaxed);
            busy.total.store(number("total-progress"), Ordering::Relaxed);
            if busy.cancelled() {
                return Err(Error::conflict(GIVEN_UP));
            }
            match j["status"].as_str().unwrap_or_default() {
                "pending" => {
                    brake.release(e).await;
                    return Ok(());
                }
                "concluded" | "aborting" => return Err(Error::conflict(capital(j["error"].as_str().unwrap_or("QEMU gave up the copy")))),
                "ready" if ending.is_none() => {
                    // Whoever is doing something with the machine ends first, while the guest goes on writing.
                    *ending = Some(e.ending.write().await);
                    drop(e.op.lock().await);
                    // Never with "write-blocking", although a busy guest would let it end sooner: if
                    // that copy is interrupted, QEMU 8.2 can crash, and the guest with it. A guest
                    // that never lets it end is slowed down instead.
                    brake.wait(e.written(at..at + 1).await?);
                    e.qmp("job-complete", Some(json!({ "id": m.job() }))).await?;
                    // The guest will be waiting for us.
                    wait = Duration::from_millis(20);
                }
                "ready" => {
                    brake.press(e, e.written(at..at + 1).await?).await?;
                }
                _ => {}
            }
            if looked.elapsed() > Duration::from_secs(2) {
                looked = Instant::now();
                if self.free_beside(target).await? < RESERVE / 4 {
                    return Err(Error::conflict("Not enough free space there"));
                }
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// With both files equal and nobody writing: this is where the disk becomes the new one.
    async fn finish_mirror(&self, e: &Entry, m: Moving) -> Result<()> {
        // It may have been switched off while we waited for our turn.
        if self.job(e, &m.job()).await?.is_none_or(|j| j["status"] != "pending") {
            return Err(Error::conflict("QEMU gave up the copy"));
        }
        // Nor may others have been told meanwhile where its disks are.
        self.require_unshared(e)?;
        if m.locked && !m.was_locked {
            self.require_only_here(e)?;
        }
        let mut vm = e.vm();
        let at = vm.position(m.disk)?;
        (vm.disks[at].place, vm.disks[at].encrypted) = (m.to, m.locked);
        self.save(e, vm)
    }

    /// Leaves a move finished or undone, according to the configuration, with one file in use and
    /// nothing else open. It can be repeated and called at any point, with `op` locked.
    pub(super) async fn settle_disk_move(&self, e: &Entry) -> Result<()> {
        let id = e.vm().id;
        let file = self.journal(id);
        let text = match std::fs::read(&file) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            text => text?,
        };
        let m: Moving = serde_json::from_slice(&text).with_context(|| format!("damaged file: {}", file.display()))?;
        let runs = || e.runtime().is_some_and(|r| self.probe(r.pid).is_some());
        // Switched off, its configuration is right: when it changed, both files were equal.
        if runs()
            && let Err(err) = self.settle_in_qemu(e, &m).await
            && runs()
        {
            return Err(err);
        }
        Ok(std::fs::remove_file(file)?)
    }

    async fn settle_in_qemu(&self, e: &Entry, m: &Moving) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let id = json!({ "id": m.job() });
        let at = e.vm().position(m.disk)?;
        while let Some(j) = self.job(e, &m.job()).await? {
            let order = match j["status"].as_str().unwrap_or_default() {
                "concluded" => "job-dismiss",
                "pending" if m.is_done(&e.vm().disks[at]) => "job-finalize",
                "aborting" | "waiting" | "null" => "",
                _ => "job-cancel",
            };
            if !order.is_empty() {
                // It may have moved on by itself: the next look decides.
                let _ = e.qmp(order, Some(id.clone())).await;
            }
            if Instant::now() > deadline {
                return Err(Error::conflict("QEMU does not finish the move of a disk: one of the drives does not answer. It will be tried again"));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // What QEMU has open is what counts, whatever we meant to do.
        let mut vm = e.vm();
        let moved = e.block_devices(vm.disks.len()).await?.get(at).is_some_and(|d| d.node == m.new_node);
        let (place, locked, unused) = if moved { (&m.to, m.locked, &m.old_node) } else { (&m.from, m.was_locked, &m.new_node) };
        if (&vm.disks[at].place, vm.disks[at].encrypted) != (place, locked) {
            (vm.disks[at].place, vm.disks[at].encrypted) = (place.clone(), locked);
            self.save(e, vm)?;
        }
        // The one the machine started with goes away by itself, and then this fails.
        let _ = e.qmp("blockdev-del", Some(json!({ "node-name": unused }))).await;
        let open = e.qmp("query-named-block-nodes", Some(json!({ "flat": true }))).await?;
        if open.as_array().is_some_and(|l| l.iter().any(|n| n["node-name"] == *unused)) {
            return Err(anyhow::anyhow!("QEMU still has open the disk it no longer uses").into());
        }
        // The same with what it was handed to open it, or its drive could not be unmounted.
        let sets = if cfg!(target_os = "linux") { e.qmp("query-fdsets", None).await? } else { Value::Null };
        for set in sets.as_array().into_iter().flatten().filter(|s| s["fds"].as_array().is_some_and(|l| l.iter().any(|f| f["opaque"] == *unused))) {
            e.qmp("remove-fd", Some(json!({ "fdset-id": set["fdset-id"] }))).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::backup::tests::Lab;
    use super::super::storage::tests::{Drives, message};
    use super::*;
    use std::fs::File;

    const A: Option<&str> = Some("a");

    impl Drives {
        fn file(&self, m: &Manager, disk: usize) -> PathBuf {
            m.disk_file(&m.entry(100).unwrap().vm(), disk).unwrap()
        }

        /// Fails unless the disk of the machine, stopped, holds each value in the MiB that it says.
        pub async fn holds(&self, disk: usize, wanted: &[(usize, u8)]) {
            let raw = self.root.0.join("contents.raw");
            let drive = self.lab.0.drive(disk, self.file(&self.lab.0, disk)).await.unwrap();
            qemu::img_of(&self.lab.0.tools, &drive, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), drive.path.as_os_str(), raw.as_os_str()]).await.unwrap();
            let mut f = File::open(&raw).unwrap();
            let mut buf = vec![0; 1 << 20];
            for (at, value) in wanted {
                f.seek(SeekFrom::Start((*at as u64) << 20)).unwrap();
                f.read_exact(&mut buf).unwrap();
                assert!(buf.iter().all(|b| b == value), "MiB {at} should hold {value} and holds {}", buf[0]);
            }
            drop(f);
            std::fs::remove_file(raw).unwrap();
        }

        /// The disk is in a single file, which is the one the configuration says.
        async fn one_file(&self, disk: usize, elsewhere: bool) {
            assert_eq!(self.count("a").await, usize::from(elsewhere));
            assert_eq!(disk_path(&self.lab.0.vm_dir(100), disk).exists(), !elsewhere);
            assert_eq!(self.places(100)[disk].is_some(), elsewhere);
            assert!(self.file(&self.lab.0, disk).exists() && !self.lab.0.has_disk_move(100));
        }
    }

    fn to(place: Option<&str>) -> Option<String> {
        place.map(Into::into)
    }

    async fn until_busy(m: &Manager, id: u32, task: &tokio::task::JoinHandle<Result<()>>) {
        while m.entry(id).unwrap().busy.lock().unwrap().as_ref().is_none_or(|b| b.done.load(Ordering::Relaxed) == 0) {
            assert!(!task.is_finished(), "it ended too soon");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn moves_the_disk_of_a_stopped_machine() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.start(100).await.unwrap();
        d.lab.guest(0, "write -P 1 0 2M").await;
        m.snapshot_create(100, "old").await.unwrap();
        d.lab.guest(0, "write -P 2 1M 2M").await;
        m.stop(100).await.unwrap();
        assert!(message(m.move_disk(100, 0, None)).await.contains("already there"));
        assert!(message(m.move_disk(100, 7, to(A))).await.contains("does not exist"));
        m.move_disk(100, 0, to(A)).await.unwrap();
        d.one_file(0, true).await;
        d.holds(0, &[(0, 1), (1, 2), (2, 2), (3, 0)]).await;
        m.move_disk(100, 0, to(Some("b"))).await.unwrap();
        m.move_disk(100, 0, to(A)).await.unwrap();
        assert_eq!(d.count("b").await, 0);
        // With its snapshots.
        m.snapshot_rollback(100, "old").await.unwrap();
        d.holds(0, &[(0, 1), (1, 1), (2, 0)]).await;
        m.move_disk(100, 0, None).await.unwrap();
        d.one_file(0, false).await;
        d.holds(0, &[(0, 1), (1, 1), (2, 0)]).await;

        // A linked one goes on finding its template, from anywhere.
        m.set_template(100, true).await.unwrap();
        let linked = m.clone_vm(100, serde_json::from_value(json!({ "name": "linked", "linked": true })).unwrap()).await.unwrap();
        assert!(message(m.move_disk(100, 0, to(A))).await.contains("linked"));
        for place in [A, Some("b"), None] {
            m.move_disk(linked, 0, to(place)).await.unwrap();
            assert_eq!(m.links(linked).await.unwrap()["template"], 100);
            assert_eq!(m.links(100).await.unwrap()["machines"], json!([linked]));
            let file = m.disk_file(&m.entry(linked).unwrap().vm(), 0).unwrap();
            assert!(std::fs::metadata(&file).unwrap().len() < 1 << 20, "it only stores differences");
            qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), d.file(&m, 0).as_os_str(), file.as_os_str()]).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_or_interrupted_copy_changes_nothing() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.start(100).await.unwrap();
        d.lab.fill(0, 3, 512).await;
        m.stop(100).await.unwrap();
        let moving = { let m = m.clone(); tokio::spawn(async move { m.move_disk(100, 0, to(A)).await }) };
        until_busy(&m, 100, &moving).await;
        for text in [message(m.start(100)).await, message(m.delete(100)).await, message(m.backup(100, false)).await, message(m.move_disk_now(100)).await] {
            assert!(text.contains("being moved"), "{text}");
        }
        m.cancel_disk_move(100).unwrap();
        assert!(moving.await.unwrap().unwrap_err().message.contains("cancelled"));
        d.one_file(0, false).await;

        // The server dies in the middle, and also right after deciding.
        let new = m.allot(&m.vm_dir(100), 0, "x", 1, A, false).await.unwrap();
        let old = m.hold(vec![Manager::spot(100, 0, &None, false)]).unwrap();
        std::fs::copy(d.file(&m, 0), &new.path).unwrap();
        let place = new.place.clone();
        std::mem::forget((new, old));
        m.disconnect().await;
        let second = Lab::open(&d.lab.1);
        second.clean_leftovers().await;
        assert_eq!((d.files("a").len(), disk_path(&m.vm_dir(100), 0).exists()), (0, true), "before the change, the old one stays");
        second.disconnect().await;

        let new = m.allot(&m.vm_dir(100), 0, "x", 1, A, false).await.unwrap();
        let old = m.hold(vec![Manager::spot(100, 0, &None, false)]).unwrap();
        std::fs::copy(d.file(&m, 0), &new.path).unwrap();
        assert_ne!(place, new.place);
        let e = m.entry(100).unwrap();
        let mut vm = e.vm();
        vm.disks[0].place = new.place.clone();
        m.save(&e, vm).unwrap();
        std::mem::forget((new, old));
        m.disconnect().await;
        let second = Lab::open(&d.lab.1);
        second.clean_leftovers().await;
        second.disconnect().await;
        d.one_file(0, true).await;
        d.holds(0, &[(0, 3), (511, 3), (512, 0)]).await;
    }

    impl Manager {
        /// Without waiting for the turn of the copies.
        async fn move_disk_now(&self, id: u32) -> Result<()> {
            self.entry(id)?.require_idle()
        }
    }

    #[test]
    fn notices_a_copy_that_is_not_equal() {
        let dir = std::env::temp_dir().join(format!("oxhive-copy-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let mut data = vec![0u8; 3 * 16 * PIECE + 77];
        data[5 * PIECE + 3] = 1;
        *data.last_mut().unwrap() = 9;
        std::fs::write(dir.join("a"), &data).unwrap();
        let busy = Busy::new(Job::Move);
        copy_file(&dir.join("a"), &dir.join("b"), std::fs::metadata(dir.join("a")).unwrap().len(), &busy).unwrap();
        assert!(std::fs::read(dir.join("b")).unwrap() == data);
        assert_eq!(busy.done.load(Ordering::Relaxed), 2 * data.len() as u64);
        assert!(copy_file(&dir.join("a"), &dir.join("b"), std::fs::metadata(dir.join("a")).unwrap().len(), &busy).is_err(), "nothing is overwritten");
        busy.cancel();
        assert!(copy_file(&dir.join("a"), &dir.join("c"), std::fs::metadata(dir.join("a")).unwrap().len(), &busy).unwrap_err().to_string().contains("cancelled"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn moves_the_disk_of_a_running_machine() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.start(100).await.unwrap();
        d.lab.fill(0, 1, 256).await;
        d.lab.guest(1, "write -P 7 0 1M").await;
        m.move_disk(100, 0, to(A)).await.unwrap();
        d.one_file(0, true).await;
        d.lab.guest(0, "write -P 5 300M 1M").await;
        assert_eq!(serde_json::to_value(m.view(100).unwrap()).unwrap()["status"], "running");
        // What comes later finds the disk where it is now.
        m.backup(100, false).await.unwrap();
        m.snapshot_create(100, "x").await.unwrap();
        assert!(message(m.move_disk(100, 0, None)).await.contains("snapshots"));
        m.snapshot_delete(100, "x").await.unwrap();
        m.move_disk(100, 0, None).await.unwrap();
        d.one_file(0, false).await;
        m.move_disk(100, 1, to(A)).await.unwrap();
        // It only keeps open the files it uses: one for each disk.
        #[cfg(target_os = "linux")]
        assert_eq!(m.entry(100).unwrap().qmp("query-fdsets", None).await.unwrap().as_array().unwrap().len(), 2);
        d.lab.guest(0, "write -P 6 301M 1M").await;
        m.stop(100).await.unwrap();
        d.holds(0, &[(0, 1), (128, 1), (255, 1), (256, 0), (299, 0), (300, 5), (301, 6), (302, 0)]).await;
        d.holds(1, &[(0, 7), (1, 0)]).await;
        assert!(std::fs::metadata(d.file(&m, 0)).unwrap().len() < 400 << 20, "the empty parts take up nothing");
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_linked_disk_stays_linked_when_moved_while_running() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.start(100).await.unwrap();
        d.lab.guest(0, "write -P 1 0 64M").await;
        m.stop(100).await.unwrap();
        m.set_template(100, true).await.unwrap();
        let id = m.clone_vm(100, serde_json::from_value(json!({ "name": "linked", "linked": true })).unwrap()).await.unwrap();
        let full = m.clone_vm(id, serde_json::from_value(json!({ "name": "full" })).unwrap()).await.unwrap();
        m.start(id).await.unwrap();
        for place in [A, Some("b"), None, A] {
            m.move_disk(id, 0, to(place)).await.unwrap();
        }
        assert!(message(m.delete(100)).await.contains("linked"));
        m.stop(id).await.unwrap();
        let file = |id: u32| m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
        assert!(std::fs::metadata(file(id)).unwrap().len() < 1 << 20, "it only stores differences");
        qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), file(id).as_os_str(), file(full).as_os_str()]).await.unwrap();
        assert_eq!((d.count("a").await, d.count("b").await), (1, 0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelling_or_switching_off_leaves_the_disk_where_it_was() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.start(100).await.unwrap();
        d.lab.fill(0, 4, 512).await;
        for stop in [false, true] {
            let moving = { let m = m.clone(); tokio::spawn(async move { m.move_disk(100, 0, to(A)).await }) };
            until_busy(&m, 100, &moving).await;
            assert!(message(m.snapshot_create(100, "x")).await.contains("being moved"));
            let why = if stop {
                m.stop(100).await.unwrap();
                "switched off"
            } else {
                m.cancel_disk_move(100).unwrap();
                "cancelled"
            };
            let text = moving.await.unwrap().unwrap_err().message;
            assert!(text.contains(why), "{text}");
            d.one_file(0, false).await;
        }
        d.holds(0, &[(0, 4), (511, 4), (512, 0)]).await;
    }

    /// The server dies at each step, with the machine going on or falling too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_crash_at_any_step_leaves_one_good_disk() {
        crash_at_any_step(false).await;
    }

    /// With the disk where it is, that is, with both files in the same folder.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_crash_while_encrypting_leaves_one_good_disk() {
        crash_at_any_step(true).await;
    }

    async fn crash_at_any_step(lock: bool) {
        let place = if lock { None } else { A };
        for machine_dies in [false, true] {
            for step in 0..5 {
                let d = Drives::new().await;
                let m = d.lab.0.clone();
                if lock {
                    super::super::keys::tests::begin(&m).await;
                }
                m.start(100).await.unwrap();
                d.lab.fill(0, 1, 32).await;
                // What a guest does not flush may be lost if QEMU dies, with a move or without it.
                d.lab.guest(0, "flush").await;
                let e = m.entry(100).unwrap();
                let new = m.allot(&m.vm_dir(100), 0, "x", 1, place, lock).await.unwrap();
                let old = m.hold(vec![Manager::spot(100, 0, &None, false)]).unwrap();
                let journal = m.begin_mirror(&e, 0, &d.file(&m, 0), &new, (false, lock)).await.unwrap();
                let id = json!({ "id": journal.job() });
                if step >= 1 {
                    m.follow_mirror(&e, &journal, &new.path, &Busy::new(Job::Move), &mut None).await.unwrap();
                    // The user may pause it at the worst moment.
                    e.qmp("stop", None).await.unwrap();
                    e.qmp("cont", None).await.unwrap();
                }
                if step >= 2 {
                    m.finish_mirror(&e, journal).await.unwrap();
                }
                if step >= 3 {
                    e.qmp("job-finalize", Some(id)).await.unwrap();
                }
                if step >= 4 {
                    // Only the new one has this.
                    while m.job(&e, "move0").await.unwrap().unwrap()["status"] != "concluded" {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    d.lab.guest(0, "write -P 9 40M 1M").await;
                    d.lab.guest(0, "flush").await;
                }
                std::mem::forget((new, old));
                m.clean_leftovers().await;
                let both = [disk_path(&m.vm_dir(100), 0), if lock { m.vm_dir(100).join(qemu::disk_file(0, true)) } else { d.files("a").remove(0) }];
                assert!(both.iter().all(|f| f.exists()), "nothing is deleted before it is settled");
                if machine_dies {
                    let pid = Pid::from_u32(e.runtime().unwrap().pid);
                    m.probe(pid.as_u32()).unwrap();
                    assert!(crate::process::send(pid.as_u32(), sysinfo::Signal::Kill));
                    while m.probe(pid.as_u32()).is_some() {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
                m.disconnect().await;

                let second = Lab::open(&d.lab.1);
                second.adopt().await;
                second.clean_leftovers().await;
                let moved = step >= 2;
                assert!(!second.has_disk_move(100), "step {step}");
                assert_eq!(both.map(|f| f.exists()), [!moved, moved], "step {step}, {machine_dies}");
                assert_eq!(second.entry(100).unwrap().vm().disks[0].encrypted, lock && moved);
                if lock {
                    second.open_encryption("a long passphrase".into()).await.unwrap();
                }
                // It goes on writing, to the one that is left.
                if machine_dies {
                    second.start(100).await.unwrap();
                }
                second.disconnect().await;
                let mut vm = e.vm();
                vm.disks = second.entry(100).unwrap().vm().disks;
                *e.vm.write().unwrap() = vm;
                *e.runtime.write().unwrap() = second.entry(100).unwrap().runtime();
                d.lab.guest(0, "write -P 8 50M 1M").await;
                m.stop(100).await.unwrap();
                let late = if step == 4 { 9 } else { 0 };
                // Shown only if it fails.
                println!("step {step}, the machine dies: {machine_dies}");
                d.holds(0, &[(0, 1), (31, 1), (40, late), (50, 8)]).await;
            }
        }
    }

    pub const SECTORS: u32 = 6000;

    /// A real guest, in the boot sector of the first disk: it fills each one of the next
    /// `SECTORS` with its own number.
    pub async fn install_guest(d: &Drives) {
        install(d, false).await;
    }

    /// The same, always in the `ROUND` sectors from that one on, so that something old written again late would be seen.
    pub async fn install_rounds(d: &Drives) {
        install(d, true).await;
    }

    const ROUND: u32 = 512;

    async fn install(d: &Drives, rounds: bool) {
        #[rustfmt::skip]
        let mut boot = vec![
            0x31, 0xc0, 0x8e, 0xd8, 0x8e, 0xc0, 0x8e, 0xd0, 0xbc, 0x00, 0x7c, // segments and stack to zero
            0x66, 0xbb, 0x01, 0x00, 0x00, 0x00,                   // mov ebx, 1
            // next:
            0x66, 0x89, 0xd8,                                     // mov eax, ebx
            0xbf, 0x00, 0x80, 0xb9, 0x80, 0x00,                   // mov di, 0x8000; mov cx, 128
            0xf3, 0x66, 0xab,                                     // rep stosd
            0x66, 0x89, 0x1e, 0x08, 0x06,                         // mov [0x608], ebx
            0xbe, 0x00, 0x06, 0xb8, 0x00, 0x43, 0xb2, 0x80,       // mov si, 0x600; mov ax, 0x4300; mov dl, 0x80
            0xcd, 0x13,                                           // int 0x13
            0x72, 0x0b,                                           // jc end
            0x66, 0x43,                                           // inc ebx
            0x66, 0x81, 0xfb, 0x00, 0x00, 0x00, 0x00,             // cmp ebx, SECTORS
            0x76, 0xd4,                                           // jbe next
            // end:
            0xf4, 0xeb, 0xfd,                                     // hlt; jmp end
        ];
        if rounds {
            let to = boot.windows(5).position(|w| w == [0x66, 0x89, 0x1e, 0x08, 0x06]).unwrap();
            // and eax, ROUND - 1; or eax, ROUND; mov [0x608], eax
            let mut place = vec![0x66, 0x25];
            place.extend((ROUND - 1).to_le_bytes());
            place.extend([0x66, 0x0d]);
            place.extend(ROUND.to_le_bytes());
            place.extend([0x66, 0xa3, 0x08, 0x06]);
            drop(boot.splice(to..to + 5, place));
        }
        let limit = boot.windows(3).position(|w| w == [0x66, 0x81, 0xfb]).unwrap() + 3;
        boot[limit..limit + 4].copy_from_slice(&SECTORS.to_le_bytes());
        let next = 17i32;
        let jump = boot.iter().position(|b| *b == 0x76).unwrap();
        boot[jump + 1] = (next - (jump as i32 + 2)) as i8 as u8;
        let carry = boot.iter().position(|b| *b == 0x72).unwrap();
        boot[carry + 1] = (jump - carry) as u8;
        // The request for the BIOS, at 0x600.
        let mut setup = vec![
            0xc7, 0x06, 0x00, 0x06, 0x10, 0x00, 0xc7, 0x06, 0x02, 0x06, 0x01, 0x00, // 16 bytes, 1 sector
            0xc7, 0x06, 0x04, 0x06, 0x00, 0x80, 0xc7, 0x06, 0x06, 0x06, 0x00, 0x00, // from 0:0x8000
            0x66, 0xc7, 0x06, 0x0c, 0x06, 0x00, 0x00, 0x00, 0x00,                   // high half of the address
        ];
        let rest = boot.split_off(11);
        boot.append(&mut setup);
        boot.extend(rest);
        boot.resize(510, 0);
        boot.extend([0x55, 0xaa]);
        let raw = d.root.0.join("boot.raw");
        std::fs::write(&raw, &boot).unwrap();
        let mut f = File::options().write(true).open(&raw).unwrap();
        // Something else to copy, so that a move takes a while.
        f.seek(SeekFrom::Start(64 << 20)).unwrap();
        for _ in 0..192 {
            f.write_all(&[7; 1 << 20]).unwrap();
        }
        f.set_len(1 << 30).unwrap();
        drop(f);
        let disk = d.file(&d.lab.0, 0);
        qemu::img(&d.lab.0.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
        std::fs::remove_file(&raw).unwrap();
    }

    pub async fn writes(m: &Manager) -> u64 {
        let all = m.entry(100).unwrap().qmp("query-blockstats", None).await.unwrap();
        all.as_array().unwrap().iter().find(|b| b["device"] == "disk0").unwrap()["stats"]["wr_operations"].as_u64().unwrap()
    }

    /// Waits until the guest has written this much.
    pub async fn until_written(m: &Manager, sectors: u32) {
        // However slow it is, as long as it goes on.
        let (mut had, mut since) = (writes(m).await, Instant::now());
        while had < sectors.into() {
            let now = writes(m).await;
            if now != had {
                (had, since) = (now, Instant::now());
            }
            assert!(since.elapsed() < Duration::from_secs(60), "it does not go on: {had}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// With the machine stopped after it wrote them all: each sector has the last thing that was written there.
    pub async fn check_rounds(d: &Drives) {
        let raw = d.root.0.join("boot.raw");
        qemu::img(&d.lab.0.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), d.file(&d.lab.0, 0).as_os_str(), raw.as_os_str()]).await.unwrap();
        let mut all = vec![0; ROUND as usize * 512];
        let mut f = File::open(&raw).unwrap();
        f.seek(SeekFrom::Start(u64::from(ROUND) * 512)).unwrap();
        f.read_exact(&mut all).unwrap();
        std::fs::remove_file(raw).unwrap();
        for n in SECTORS - ROUND + 1..=SECTORS {
            let at = (n % ROUND) as usize * 512;
            assert!(all[at..at + 512].chunks(4).all(|c| c == n.to_le_bytes()), "{n} was the last one there, and it has {:?}", &all[at..at + 4]);
        }
    }

    /// With the machine stopped: nothing the guest wrote is missing.
    pub async fn check_guest(d: &Drives, sectors: u32) {
        let raw = d.root.0.join("boot.raw");
        qemu::img(&d.lab.0.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), d.file(&d.lab.0, 0).as_os_str(), raw.as_os_str()]).await.unwrap();
        let mut start = vec![0; (sectors as usize + 1) * 512];
        File::open(&raw).unwrap().read_exact(&mut start).unwrap();
        std::fs::remove_file(raw).unwrap();
        for n in 1..=sectors {
            let at = n as usize * 512;
            assert!(start[at..at + 512].chunks(4).all(|c| c == n.to_le_bytes()), "sector {n} is wrong");
        }
        d.holds(0, &[(63, 0), (64, 7), (255, 7), (256, 0)]).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_guest_goes_on_writing_during_the_move() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        m.start(100).await.unwrap();
        until_written(&m, 100).await;
        let before = writes(&m).await;
        m.move_disk(100, 0, to(A)).await.unwrap();
        let after = writes(&m).await;
        assert!(before < after && after < SECTORS.into(), "it must be writing all the time: {before}, {after}");
        m.move_disk(100, 0, to(Some("b"))).await.unwrap();
        m.move_disk(100, 0, None).await.unwrap();
        until_written(&m, SECTORS).await;
        d.one_file(0, false).await;
        m.stop(100).await.unwrap();
        check_guest(&d, SECTORS).await;
    }

    /// QEMU holds what the guest writes from when both files are equal until it is told to go on, and that needs the turn of the machine.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_does_not_wait_for_what_else_is_done_with_its_machine() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        m.start(100).await.unwrap();
        until_written(&m, 100).await;
        let e = m.entry(100).unwrap();
        // So that it writes all the time.
        e.qmp("block_set_io_throttle", Some(json!({ "device": "disk0", "bps": 0, "bps_rd": 0, "bps_wr": 0, "iops": 0, "iops_rd": 0, "iops_wr": 100 }))).await.unwrap();
        let moving = { let m = m.clone(); tokio::spawn(async move { m.move_disk(100, 0, to(A)).await }) };
        while m.job(&e, "move0").await.unwrap().is_none() {
            assert!(!moving.is_finished());
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // Enough time to get the turn before both files are equal.
        e.qmp("block-job-set-speed", Some(json!({ "device": "move0", "speed": 100 << 20 }))).await.unwrap();
        // As whoever changes its disc, and waits for its system to let go of it.
        let turn = m.turn_of(&e).await.unwrap();
        let (mut had, mut since, mut longest, mut equal) = (writes(&m).await, Instant::now(), Duration::ZERO, None);
        while equal.is_none_or(|t: Instant| t.elapsed() < Duration::from_secs(5)) {
            let status = m.job(&e, "move0").await.unwrap().expect("it cannot end meanwhile")["status"].clone();
            if equal.is_none() && ["ready", "pending"].iter().any(|s| status == *s) {
                equal = Some(Instant::now());
            }
            let now = writes(&m).await;
            if now != had {
                (had, since) = (now, Instant::now());
            }
            longest = longest.max(since.elapsed());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        println!("the guest waited for {} ms at most", longest.as_millis());
        assert!(longest < Duration::from_secs(3), "the guest waited for {longest:?}");
        drop(turn);
        moving.await.unwrap().unwrap();
        until_written(&m, SECTORS).await;
        m.stop(100).await.unwrap();
        check_guest(&d, SECTORS).await;
    }

    /// Grows its first disk, stopped or running, and moves it through `places` while its guest writes, also in the new part. Then all of it
    /// is looked at. The last place has to be its folder.
    pub async fn grows_and_moves(d: &Drives, places: &[Option<String>], running: bool) {
        let m = d.lab.0.clone();
        install_guest(d).await;
        if !running {
            m.resize_disk(100, 0, 3).await.unwrap();
        }
        m.start(100).await.unwrap();
        until_written(&m, 100).await;
        if running {
            m.resize_disk(100, 0, 3).await.unwrap();
        }
        // What each MiB has to have.
        let mut model = vec![0u8; 3 << 10];
        model[64..256].fill(7);
        d.lab.guest(0, "write -P 5 1023M 2M").await;
        d.lab.guest(0, "write -P 6 3071M 1M").await;
        model[1023..1025].fill(5);
        model[3071] = 6;
        for (turn, place) in places.iter().enumerate() {
            let writes = async {
                let mut done = vec![];
                for n in 0..40usize {
                    // Some again over those of the last turn, and some of before it grew.
                    let (at, value) = (if n % 4 == 0 { 300 + n } else { 1030 + n * 50 + turn / 2 }, (10 + turn * 40 + n) as u8);
                    d.lab.guest_meanwhile(0, value.into(), at).await;
                    done.push((at, value));
                }
                done
            };
            let (moved, done) = tokio::join!(m.move_disk(100, 0, place.clone()), writes);
            moved.unwrap();
            d.lab.written_meanwhile(0).await;
            done.into_iter().for_each(|(at, value)| model[at] = value);
            assert_eq!(m.entry(100).unwrap().block_devices(1).await.unwrap()[0].size, 3 << 30);
        }
        // Those of `guest_meanwhile` count as if they were of its guest.
        until_written(&m, SECTORS + 40 * places.len() as u32).await;
        m.stop(100).await.unwrap();
        check_guest(d, SECTORS).await;
        let raw = d.root.0.join("whole.raw");
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), d.file(&m, 0).as_os_str(), raw.as_os_str()]).await.unwrap();
        let (mut f, mut had) = (File::open(&raw).unwrap(), vec![0; 1 << 20]);
        assert_eq!(f.metadata().unwrap().len(), 3 << 30);
        for (at, value) in model.iter().enumerate() {
            f.read_exact(&mut had).unwrap();
            // Those of its guest are looked at above.
            assert!(at < 3 || had == vec![*value; 1 << 20], "MiB {at} should have {value}");
        }
        std::fs::remove_file(raw).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_grew_moves_whole_while_its_guest_writes() {
        for running in [true, false] {
            grows_and_moves(&Drives::new().await, &[to(A), to(Some("b")), None], running).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_without_space_waits_and_loses_nothing() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        e.qmp("stop", None).await.unwrap();
        // The drive fills up at the sector 1000 of the guest.
        let device = e.block_devices(1).await.unwrap().remove(0);
        e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "full", "image": device.node,
            "inject-error": [{ "event": "none", "iotype": "write", "errno": 28, "sector": 1000, "once": true, "immediately": false }] }))).await.unwrap();
        e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "full" }))).await.unwrap();
        e.qmp("cont", None).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        let view = || serde_json::to_value(m.view(100).unwrap()).unwrap();
        while view()["problem"].is_null() {
            assert!(Instant::now() < deadline, "it never fills up: {}", view());
            m.refresh(&e).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let v = view();
        assert_eq!(v["status"], "paused");
        assert!(v["problem"].as_str().unwrap().contains("no space left in the data folder for disk 0"), "{v}");
        // To where there is space, as the message says. The guest never knew, and nothing is missing.
        m.move_disk(100, 0, to(A)).await.unwrap();
        d.one_file(0, true).await;
        assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "io-error");
        for _ in 0..2 {
            let v = view();
            assert!(v["status"] == "paused" && v["problem"].as_str().unwrap().contains("disk 0 is already in its new place, location a"), "{v}");
            m.refresh(&e).await;
        }
        m.command(100, "cont").await.unwrap();
        assert_eq!((view()["status"].as_str(), &view()["problem"]), (Some("running"), &Value::Null));
        until_written(&m, SECTORS).await;
        m.stop(100).await.unwrap();
        check_guest(&d, SECTORS).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_whose_drive_failed_is_not_resumed_and_starts_again() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        e.qmp("stop", None).await.unwrap();
        // What QEMU has open gives errors for ever from the sector 1000 of the guest, and the file is well: a lost lock of NFS.
        let device = e.block_devices(1).await.unwrap().remove(0);
        e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "lost", "image": device.node,
            "inject-error": [{ "event": "none", "iotype": "write", "errno": 5, "sector": 1000, "once": false, "immediately": false }] }))).await.unwrap();
        e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "lost" }))).await.unwrap();
        e.qmp("cont", None).await.unwrap();
        let view = || serde_json::to_value(m.view(100).unwrap()).unwrap();
        let paused = async || {
            let deadline = Instant::now() + Duration::from_secs(120);
            while view()["problem"].is_null() {
                assert!(Instant::now() < deadline, "it never fails: {}", view());
                m.refresh(&e).await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // Looking at it again changes nothing.
            m.refresh(&e).await;
            (view()["problem"].as_str().unwrap().to_string(), view()["problem_stays"].as_bool().unwrap())
        };
        let (text, stays) = paused().await;
        assert!(stays && text.contains("disk 0, in the data folder, returned an error") && text.contains("stop the machine by force and start it"), "{text}");
        let note = m.vm_dir(100).join("drive-failed.json");
        assert!(note.exists(), "its next start has to look at its disks");
        // Restarting its system would only hide it: QEMU would go on with the same tables.
        for cmd in ["cont", "system_reset"] {
            let why = m.command(100, cmd).await.unwrap_err().message;
            assert!(why.contains("It is not resumed"), "{cmd}: {why}");
            assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "io-error");
        }
        // Nor by those who resume what they paused, nor by carrying its memory elsewhere.
        assert!(e.go_on().await.is_err());
        assert!(m.suspend(100).await.is_err() && m.snapshot_with_memory(100, "a").await.is_err());
        assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "io-error");
        // As the message says. What was written before is there, and the guest goes on to the end.
        m.stop(100).await.unwrap();
        m.start(100).await.unwrap();
        until_written(&m, SECTORS).await;
        m.refresh(&e).await;
        assert_eq!((view()["status"].as_str(), &view()["problem"], view()["problem_stays"].as_bool()), (Some("running"), &Value::Null, Some(false)));
        assert!(!note.exists());
        m.stop(100).await.unwrap();
        check_guest(&d, SECTORS).await;
    }

    /// Its disk gives this error from the sector 1000 of its guest, and what QEMU said of it is lost, as when nobody is connected to it.
    async fn paused_unheard(m: &Arc<Manager>, errno: u32, once: bool) {
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        e.qmp("stop", None).await.unwrap();
        let device = e.block_devices(1).await.unwrap().remove(0);
        e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "bad", "image": device.node,
            "inject-error": [{ "event": "none", "iotype": "write", "errno": errno, "sector": 1000, "once": once, "immediately": false }] }))).await.unwrap();
        e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "bad" }))).await.unwrap();
        e.qmp("cont", None).await.unwrap();
        let start = Instant::now();
        while e.qmp("query-status", None).await.unwrap()["status"] != "io-error" {
            assert!(start.elapsed() < Duration::from_secs(120), "it never fails");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        *e.qmp.lock().await = Default::default();
    }

    /// Its text, whether it stays, and whether it is not known why.
    async fn problem(m: &Manager) -> (String, bool, bool) {
        m.refresh(&m.entry(100).unwrap()).await;
        let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
        (v["problem"].as_str().unwrap_or_default().to_string(), v["problem_stays"].as_bool().unwrap(), v["problem_unknown"].as_bool().unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_nobody_knows_why_it_paused_goes_on_when_a_person_says_so() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        // A quota that ran out: `query-block` says the same of it as of a drive that fails.
        paused_unheard(&m, 122, true).await;
        let unknown = async |m: &Manager| {
            let (text, stays, unknown) = problem(m).await;
            assert!(unknown && !stays && text.contains("it is not known which one"), "{text}");
            assert!(!m.vm_dir(100).join("drive-failed.json").exists());
        };
        unknown(&m).await;
        // The next server knows no more, and neither resumes it by itself.
        m.disconnect().await;
        let second = Lab::open(&d.lab.1);
        second.adopt().await;
        for _ in 0..2 {
            unknown(&second).await;
        }
        let e = second.entry(100).unwrap();
        assert!(e.go_on().await.is_err() && second.command(100, "system_reset").await.is_err());
        assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "io-error");
        second.command(100, "cont").await.unwrap();
        assert_eq!(problem(&second).await, (String::new(), false, false));
        until_written(&second, SECTORS).await;
        assert_eq!(e.failed_disks()[2], [0].into(), "its disk is looked at when it is off");
        second.stop(100).await.unwrap();
        let start = Instant::now();
        while !e.failed_disks()[2].is_empty() {
            assert!(start.elapsed() < Duration::from_secs(60), "nobody looks at it");
            second.look_at_doubtful();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(super::super::failed::read(&second.vm_dir(100)), None);
        check_guest(&d, SECTORS).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_whose_drive_was_why_is_not_resumed_although_nobody_heard_it() {
        // Without its file the drive does not say well of it. With it, it fails again, and that time it is heard.
        for hidden in [true, false] {
            let d = Drives::new().await;
            let m = d.lab.0.clone();
            install_guest(&d).await;
            paused_unheard(&m, 5, false).await;
            let (text, stays, unknown) = problem(&m).await;
            assert!(unknown && !stays, "{text}");
            let (file, aside) = (d.file(&m, 0), d.root.0.join("aside.qcow2"));
            if hidden {
                std::fs::rename(&file, &aside).unwrap();
                let why = m.command(100, "cont").await.unwrap_err().message;
                assert!(why.contains("it seems that it was the drive of disk 0"), "{why}");
                std::fs::rename(&aside, &file).unwrap();
            } else {
                m.command(100, "cont").await.unwrap();
            }
            let start = Instant::now();
            loop {
                let (text, stays, unknown) = problem(&m).await;
                if stays {
                    assert!(!unknown && text.contains("It is not resumed"), "{text}");
                    break;
                }
                assert!(!hidden && start.elapsed() < Duration::from_secs(60), "{text}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(m.command(100, "cont").await.unwrap_err().message.contains("It is not resumed"));
            m.stop(100).await.unwrap();
            m.start(100).await.unwrap();
            until_written(&m, SECTORS).await;
            m.stop(100).await.unwrap();
            check_guest(&d, SECTORS).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_cannot_be_checked_leaves_a_way_out() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        let e = m.entry(100).unwrap();
        let failed = || m.note_failed(&e, &storage::Fault { text: String::new(), failed: true, unknown: false, away: false, disks: vec![0], moved: vec![] });
        let seen = || serde_json::to_value(m.view(100).unwrap()).unwrap()["unchecked"].clone();
        failed();
        // No time at all to look at it, as a very big one on a slow drive.
        let why = m.look_at_failed(&e, &e.vm(), &m.drives(&e.vm()).await.unwrap(), Some(0)).await.unwrap_err().message;
        assert!(why.contains("it takes more than 0 s") && why.contains("start without checking"), "{why}");
        assert_eq!(seen(), json!([0]));
        // Without that limit.
        assert!(m.repair_disks(100, None, false).await.unwrap().unwrap().contains("no faults"));
        assert_eq!((seen(), super::super::failed::read(&m.vm_dir(100))), (Value::Null, None));
        failed();
        m.look_at_failed(&e, &e.vm(), &m.drives(&e.vm()).await.unwrap(), Some(0)).await.unwrap_err();
        m.repair_disks(100, None, true).await.unwrap();
        assert_eq!(seen(), Value::Null);
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_damaged_by_its_drive_does_not_start_until_it_is_repaired() {
        use std::os::unix::fs::FileExt;
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        install_guest(&d).await;
        let (e, file) = (m.entry(100).unwrap(), m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap());
        assert!(m.repair_disks(100, None, false).await.is_err(), "nothing is known to be damaged");
        m.note_failed(&e, &storage::Fault { text: String::new(), failed: true, unknown: false, away: false, disks: vec![0], moved: vec![] });
        // The table that says which places are in use never reached the drive.
        let disk = std::fs::File::options().read(true).write(true).open(&file).unwrap();
        let word = |at: u64| { let mut b = [0; 8]; disk.read_exact_at(&mut b, at).unwrap(); u64::from_be_bytes(b) };
        let block = word(word(48));
        disk.write_all_at(&[0; 512], block).unwrap();
        disk.sync_all().unwrap();
        for _ in 0..2 {
            let why = m.start(100).await.unwrap_err().message;
            assert!(why.contains("Disk 0 is damaged since its drive gave an error"), "{why}");
            assert_eq!(serde_json::to_value(m.view(100).unwrap()).unwrap()["damaged"], json!([0]));
        }
        assert!(super::super::failed::read(&m.vm_dir(100)).is_some_and(|f| f.damaged.contains(&0)), "and another server knows it");
        assert!(m.repair_disks(100, None, true).await.is_err(), "a damaged one is never used like that");
        let before = std::fs::read(&file).unwrap();
        assert!(m.repair_disks(100, Some("nowhere".into()), false).await.is_err() && std::fs::read(&file).unwrap() == before, "never without its copy");
        // Its copy is not on the drive as it was written.
        super::super::failed::FORGETS.lock().unwrap().push(m.data.clone());
        let why = m.repair_disks(100, None, false).await.unwrap_err().message;
        super::super::failed::FORGETS.lock().unwrap().retain(|d| *d != m.data);
        assert!(why.contains("was not repaired") && why.contains("not equal to the disk"), "{why}");
        assert!(std::fs::read(&file).unwrap() == before, "nothing is touched without it");
        assert!(super::super::failed::read(&m.vm_dir(100)).is_some_and(|f| f.damaged.contains(&0)), "it still has to be repaired");
        let copies = || std::fs::read_dir(m.vm_dir(100)).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with(super::super::failed::COPY)).count();
        assert_eq!(copies(), 0, "a copy that is worth nothing is not left there");
        let said = m.repair_disks(100, None, false).await.unwrap().unwrap();
        let copy = Path::new(said.strip_prefix("What was there before is in ").unwrap());
        assert!(copy.starts_with(m.vm_dir(100)) && std::fs::read(copy).unwrap()[..before.len()] == before[..], "{said}");
        assert_eq!(serde_json::to_value(m.view(100).unwrap()).unwrap()["damaged"], Value::Null);
        m.start(100).await.unwrap();
        until_written(&m, SECTORS).await;
        m.stop(100).await.unwrap();
        check_guest(&d, SECTORS).await;
    }
}
