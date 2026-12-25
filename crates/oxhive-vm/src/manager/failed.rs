//! A machine whose drive gave an error does not go on where it was: its QEMU opens the disk again, with a new start.
//!
//! When a write or a flush fails, what was written before it may be gone: a server that restarted without what it had
//! only in memory, or a kernel that gives the error once and forgets. If the machine were resumed, QEMU would only
//! repeat what failed. That goes well, and from then on its system believes that everything before it is on the drive.
//! QEMU itself is one of those that believe it: the tables of a qcow2 disk that it wrote before a failed flush are
//! not written again. See docs/STORAGE.md.

use super::ha::last_line;
use super::*;
use crate::confine::Program;
use crate::guard;
use crate::reach;
use std::ffi::OsStr;

pub(super) const FILE: &str = "drive-failed.json";
/// For the tables of a disk, on a drive that has just had trouble.
const LOOK: Duration = Duration::from_secs(600);
/// The copies of damaged disks, as they were before they were repaired.
pub(super) const COPY: &str = "before-repair-";
/// Left free by the copy of a damaged disk.
const MARGIN: u64 = 1 << 30;
/// What a protected machine needs of its deadline once its disks have been looked at.
const REST: Duration = Duration::from_secs(5);

/// Kept with the machine until its disks have been looked at. Numbers of disks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Failed {
    disks: BTreeSet<usize>,
    /// Those that were looked at and are damaged.
    pub(super) damaged: BTreeSet<usize>,
}

pub(super) fn read(dir: &Path) -> Option<Failed> {
    match std::fs::read(dir.join(FILE)) {
        Ok(text) => Some(serde_json::from_slice(&text).unwrap_or_else(|e| {
            eprintln!("Warning: {}: {e}", dir.join(FILE).display());
            Failed::default()
        })),
        Err(_) => None,
    }
}

impl Entry {
    /// Why its QEMU may not go on, as it says itself: that does not depend on who was here when it failed.
    pub(super) async fn failed_drive(&self) -> Result<Option<storage::Fault>> {
        if self.waits_for_its_reader() {
            // What failed is where its disk is being read from. Nothing was written there.
            return Ok(None);
        }
        let Some(rt) = self.runtime() else { return Ok(None) };
        let mut q = self.qmp.lock().await;
        let blocks = q.execute(&rt.qmp, "query-block", None).await?;
        let moved = self.problem.lock().unwrap().as_ref().map(|p| p.moved.clone()).unwrap_or_default();
        Ok(storage::fault(&self.vm(), &blocks, q.errors(), moved, self.ha.is_marked()).filter(|f| f.failed))
    }

    pub(super) async fn require_good_drives(&self) -> Result<()> {
        match self.failed_drive().await? {
            Some(f) => Err(Error::conflict(f.text)),
            None => Ok(()),
        }
    }

    pub(super) fn damaged(&self) -> BTreeSet<usize> {
        self.failed.lock().unwrap().as_ref().map(|f| f.damaged.clone()).unwrap_or_default()
    }
}

impl Manager {
    fn keep_failed(&self, e: &Entry, now: Option<Failed>) -> Result<()> {
        let file = self.vm_dir(e.vm().id).join(FILE);
        match &now {
            Some(f) => write_atomic(&file, &serde_json::to_vec(f)?)?,
            None => match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        *e.failed.lock().unwrap() = now;
        Ok(())
    }

    /// So that its next start looks at them, whoever makes it and whenever.
    pub(super) fn note_failed(&self, e: &Entry, f: &storage::Fault) {
        let mut now = e.failed.lock().unwrap().clone().unwrap_or_default();
        let before = now.disks.len();
        now.disks.extend(&f.disks);
        // Its backup would be of something that the drive may not have.
        if let Some(b) = e.busy.lock().unwrap().as_ref().filter(|b| b.job == backup::Job::Backup) {
            b.cancel();
        }
        if now.disks.len() > before && let Err(why) = self.keep_failed(e, Some(now)) {
            eprintln!("Warning: machine {}: it could not be noted that its drive failed: {}", e.vm().id, why.message);
        }
    }

    async fn check_disk(&self, file: &Path, repair: bool) -> anyhow::Result<(Option<i32>, String)> {
        let how: &[&str] = if repair { &["check", "-r", "all", "-f", "qcow2"] } else { &["check", "-f", "qcow2"] };
        let args = how.iter().map(OsStr::new).chain([file.as_os_str()]).collect::<Vec<_>>();
        let mut cmd = Program::new(&self.tools.img, self.tools.confine, reach::image_tool(&self.tools.templates, &args).await?.0);
        cmd.args(args).kill_on_drop(true);
        let out = cmd.output().await.context("could not run qemu-img")?;
        Ok((out.status.code(), last_line(&out.stderr)))
    }

    /// Before a start: a disk whose drive failed may have lost some of its tables. One that says that a place is free
    /// when it is not would be written over.
    pub(super) async fn look_at_failed(&self, e: &Entry, vm: &Vm, drives: &[Drive], until: Option<u64>) -> Result<()> {
        let Some(mut note) = e.failed.lock().unwrap().clone() else { return Ok(()) };
        let limit = until.map_or(LOOK, |u| Duration::from_millis(u.saturating_sub(guard::now())).saturating_sub(REST));
        let end = Instant::now() + limit;
        for n in note.disks.clone() {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == n) else {
                // It was detached or deleted: whoever attaches it finds it as it is.
                note.disks.remove(&n);
                note.damaged.remove(&n);
                continue;
            };
            // It is not whole yet, so it cannot be looked at. It stays noted.
            if drives[i].behind.is_some() {
                continue;
            }
            let look = tokio::time::timeout(end.saturating_duration_since(Instant::now()), self.check_disk(&drives[i].path, false)).await;
            let (code, said) = look.map_err(|_| Error::conflict(format!("Disk {n} takes too long to check after the error of its drive, so the machine was not started")))??;
            match code {
                // 3 is space that nobody uses.
                Some(0 | 3) => {
                    note.disks.remove(&n);
                    note.damaged.remove(&n);
                }
                Some(2) => _ = note.damaged.insert(n),
                _ => return Err(Error::conflict(format!("Disk {n} could not be checked after the error of its drive, so the machine was not started: {said}"))),
            }
        }
        let which = note.damaged.iter().map(usize::to_string).collect::<Vec<_>>();
        self.keep_failed(e, Some(note).filter(|n| !n.disks.is_empty()))?;
        if which.is_empty() {
            return Ok(());
        }
        Err(Error::conflict(format!("{} damaged since its drive gave an error, and using it like that would damage it more. Repair it first, or restore a backup", if let [one] = &which[..] { format!("Disk {one} is") } else { format!("Disks {} are", which.join(", ")) })))
    }

    /// Repairs the disks that were found damaged, never without a copy of what they are now: in the folder of the machine, or in a location.
    pub async fn repair_disks(self: &Arc<Self>, id: u32, location: Option<String>) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_off()?;
        e.require_settled()?;
        let (vm, Some(mut note)) = (e.vm(), e.failed.lock().unwrap().clone()) else { return Err(Error::conflict("No disk of this machine is known to be damaged")) };
        if note.damaged.is_empty() {
            return Err(Error::conflict("No disk of this machine is known to be damaged"));
        }
        let site = self.ready(location.as_deref()).await?;
        if site.is_pool() {
            return Err(Error::bad("The copy is a file, and that location has no files: choose another one"));
        }
        let mut kept = vec![];
        for n in note.damaged.clone() {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == n) else { continue };
            let file = self.drive(n, self.disk_file(&vm, i)?).await?.path;
            // One name each: the first copy is the one that has everything, and other nodes may have a machine with this number.
            let name = format!("{COPY}{id}-{n}-{}.qcow2", crate::auth::random_hex(4)?);
            let to = if location.is_none() { self.vm_dir(id).join(name) } else { site.disks().join(name) };
            let (need, free) = (self.stored(&file).await?, self.free_in(&site).await?);
            if free < need + MARGIN {
                return Err(Error::conflict(format!("The copy of disk {n} that is kept before repairing it does not fit in {}: it needs {} and there are {} free. Free some space there or choose another location. Nothing was changed in the disk", site.words(), storage::size(need), storage::size(free))));
            }
            // As it is, byte by byte: what is damaged is how it is read.
            let mut copied = qemu::img(&self.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "raw".as_ref(), file.as_os_str(), to.as_os_str()]).await.map(|_| ());
            if copied.is_ok() {
                let done = to.clone();
                copied = backup::blocking(move || Ok(std::fs::File::open(done)?.sync_all()?)).await;
            }
            if let Err(why) = copied {
                let part = to.clone();
                storage::aside(storage::PATIENCE, move || drop(std::fs::remove_file(part))).await;
                return Err(Error::conflict(format!("Disk {n} could not be copied, so it was not repaired: {why:#}")));
            }
            kept.push(to.display().to_string());
            // Its code also says what it found before repairing it.
            let (_, said) = self.check_disk(&file, true).await?;
            match self.check_disk(&file, false).await? {
                (Some(0 | 3), _) => {
                    note.damaged.remove(&n);
                    note.disks.remove(&n);
                    self.keep_failed(&e, Some(note.clone()).filter(|n| !n.disks.is_empty()))?;
                }
                _ => return Err(Error::conflict(format!("Disk {n} could not be repaired: restore a backup. {said}"))),
            }
        }
        Ok(Some(format!("What was there before is in {}", kept.join(", "))))
    }

    /// A protected machine does by itself what a person would: it is ended, and high availability starts it again.
    /// Only once its drives answer: if they do not, it would not start anywhere.
    pub(super) fn renew_failed(self: &Arc<Self>) {
        for e in self.entries() {
            if !e.ha.is_marked() || !e.problem.lock().unwrap().as_ref().is_some_and(|p| p.failed) {
                continue;
            }
            let this = self.clone();
            tokio::spawn(async move {
                // One at a time, and not while anything else is done with it.
                let Ok(_op) = e.op.try_lock() else { return };
                let (Some(rt), vm) = (e.runtime(), e.vm()) else { return };
                // A move that is under way finds it out by itself, and leaves it here.
                if e.ha.is_leaving() || e.require_idle().is_err() {
                    return;
                }
                let Ok(files) = this.disk_files(&vm) else { return };
                for (i, f) in files.into_iter().enumerate() {
                    if this.drive(i, f).await.is_err() {
                        return;
                    }
                }
                if !matches!(e.failed_drive().await, Ok(Some(_))) || !this.is_current(&e) || !e.ha.is_marked() {
                    return;
                }
                println!("Machine {}: a drive gave an error, and it answers again: it is stopped by force and started", vm.id);
                e.ha.expect(None);
                e.ha.expect(Some(ha::Off::Crashed));
                if let Err(why) = this.end_now(&e, rt.pid).await {
                    eprintln!("Warning: machine {}: {}", vm.id, why.message);
                }
            });
        }
    }
}
