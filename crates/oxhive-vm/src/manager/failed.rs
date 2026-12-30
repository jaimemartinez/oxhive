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
use crate::qemu::Drive;
use crate::reach;
use std::ffi::OsStr;
use std::sync::atomic::AtomicU64;

pub(super) const FILE: &str = "drive-failed.json";
/// For the tables of a disk, on a drive that has just had trouble.
const LOOK: Duration = Duration::from_secs(600);
/// When a person asks for it and waits: there is a disk for which that is not enough.
const LOOK_LONG: Duration = Duration::from_secs(12 * 3600);
/// The copies of damaged disks, as they were before they were repaired.
pub(super) const COPY: &str = "before-repair-";
/// Left free by the copy of a damaged disk.
const MARGIN: u64 = 1 << 30;
/// What a protected machine needs of its deadline once its disks have been looked at.
const REST: Duration = Duration::from_secs(5);

/// Of the time that a protected machine has to start, what is left for its QEMU when its disks are only looked at in case.
const START: Duration = Duration::from_secs(8);
/// The same check for somebody who waits for the machine.
const IN_CASE: Duration = Duration::from_secs(120);
/// What its drive did before that has nothing to do with how it ended now, in seconds.
const OLD: u64 = 24 * 3600;
/// For a drive to say how it is to a person who waits.
const ASK: Duration = Duration::from_secs(20);
/// For QEMU to be connected again to a disk that is there, and between two tries.
const JOINS: Duration = Duration::from_secs(20);
const TRIES: Duration = Duration::from_millis(500);
/// Between two looks at whether a machine runs, and more, in seconds.
const SEEN: u64 = 60;
/// Between two tries of one that is off.
const AGAIN: Duration = Duration::from_secs(3600);

/// Kept with the machine until its disks have been looked at. Numbers of disks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Failed {
    disks: BTreeSet<usize>,
    /// Those that were looked at and are damaged.
    pub(super) damaged: BTreeSet<usize>,
    /// Those that could not be looked at: it took too long, or it could not be done.
    pub(super) unchecked: BTreeSet<usize>,
    /// Nobody could say whether their drive gave them an error, because their node ended when that drive was failing, and there was
    /// no time to look at them. The machine starts, and they are looked at when it is off.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) doubtful: BTreeSet<usize>,
    /// Where what there was in each damaged disk is, written before it is touched: if the power goes in the middle of its repair, that
    /// copy is the only thing that has it, and this is the only thing that says so.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    copies: BTreeMap<usize, Vec<String>>,
}

/// What this node knows of a machine that may have ended without saying that its drive failed.
#[derive(Default)]
pub(super) struct Ends {
    /// It ran when the server before this one was here, and nobody has seen it since.
    pub(super) alone: AtomicBool,
    /// Until when what its drives did has been answered for, in seconds since 1970.
    answered: AtomicU64,
    /// When it was last seen running, the same.
    ran: AtomicU64,
    /// When to look again at those in doubt.
    again: Mutex<Option<Instant>>,
}

/// The folders of the managers whose drives do not keep the copy of a damaged disk.
#[cfg(test)]
pub(super) static FORGETS: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

impl Failed {
    pub(super) fn of_doubt(disks: BTreeSet<usize>) -> Self {
        Self { doubtful: disks, ..Default::default() }
    }

    fn only_doubt(&self) -> bool {
        !self.doubtful.is_empty() && self.disks.is_empty() && self.damaged.is_empty()
    }

    fn is_sound(&mut self, n: usize) {
        for l in [&mut self.disks, &mut self.damaged, &mut self.unchecked, &mut self.doubtful] {
            l.remove(&n);
        }
        self.copies.remove(&n);
    }

    /// Nothing when none of them has to be looked at.
    fn rest(&self) -> Option<Self> {
        Some(self.clone()).filter(|f| !f.disks.is_empty() || !f.damaged.is_empty() || !f.doubtful.is_empty())
    }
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
        Ok(self.stopped_by().await?.1)
    }

    /// Whether what failed is where its disk is being read from, where nothing was written, and the fault of its drive if it is that.
    pub(super) async fn stopped_by(&self) -> Result<(bool, Option<storage::Fault>)> {
        let Some(rt) = self.runtime() else { return Ok((false, None)) };
        let mut q = self.qmp.lock().await;
        let blocks = q.execute(&rt.qmp, "query-block", None).await?;
        if self.waits_for_its_reader(&blocks, q.errors()) {
            return Ok((true, None));
        }
        Ok((false, self.fault(&blocks, q.errors()).filter(|f| f.failed)))
    }

    pub(super) fn fault(&self, blocks: &Value, errors: &crate::qmp::Errors) -> Option<storage::Fault> {
        let moved = self.problem.lock().unwrap().as_ref().map(|p| p.moved.clone()).unwrap_or_default();
        let noted = self.failed.lock().unwrap().as_ref().map(|f| f.disks.clone()).unwrap_or_default();
        storage::fault(&self.vm(), blocks, errors, moved, self.ha.is_marked(), &noted)
    }

    pub(super) fn is_seen_running(&self) {
        self.ends.ran.store(now(), Ordering::Relaxed);
    }

    pub(super) async fn require_good_drives(&self) -> Result<()> {
        // Its QEMU does not answer.
        self.require_unheld()?;
        match self.failed_drive().await? {
            Some(f) => Err(Error::conflict(f.text)),
            None => Ok(()),
        }
    }

    /// Its disks that are damaged, those that could not be looked at, and those in doubt.
    pub(super) fn failed_disks(&self) -> [BTreeSet<usize>; 3] {
        self.failed.lock().unwrap().as_ref().map(|f| [&f.damaged, &f.unchecked, &f.doubtful].map(Clone::clone)).unwrap_or_default()
    }

    /// The copies of before a repair that did not end.
    pub(super) fn before_repair(&self) -> Vec<String> {
        self.failed.lock().unwrap().as_ref().map(|f| f.copies.values().flatten().cloned().collect()).unwrap_or_default()
    }

    /// It is known that a drive gave an error. A doubt does not stop anything.
    pub(super) fn must_look(&self) -> bool {
        self.failed.lock().unwrap().as_ref().is_some_and(|f| !f.only_doubt())
    }
}

impl Manager {
    pub(super) fn keep_failed(&self, e: &Entry, now: Option<Failed>) -> Result<()> {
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

    /// A person has it go on after its replicated disks did not answer for too long, or gave an error. Their nodes write down everything before they
    /// answer, so nothing that its system believes saved was only in what ended, and QEMU repeats what was not answered. The exception is a person
    /// who decided that the disk goes on without what only one node had: then it needs a new start. Whether that is how it is.
    pub(super) async fn resume_away(&self, e: &Entry) -> Result<bool> {
        // Its QEMU does not answer.
        e.require_unheld()?;
        let Some(f) = e.failed_drive().await?.filter(|f| f.away) else { return Ok(false) };
        let (vm, since) = (e.vm(), e.runtime().map_or(0, |r| r.started));
        for n in &f.disks {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == *n) else { continue };
            if self.is_given_up(&self.disk_file(&vm, i)?, *n, since).await? {
                self.note_failed(e, &f);
                self.refresh_within(e, Duration::from_secs(2)).await;
                return Err(Error::conflict(format!("The machine is not resumed: since it started, somebody decided that disk {n} goes on without the data that only one node had, and its system may believe that it is saved. Stop it by force and start it")));
            }
        }
        let until = Instant::now() + JOINS;
        let mut well = 0;
        // After that long QEMU only begins to look for it when something is asked, and says at once that it failed.
        e.first_cont().await.1?;
        while well < 3 {
            tokio::time::sleep(TRIES).await;
            if e.qmp("query-status", None).await?["status"] != "io-error" {
                well += 1;
                continue;
            }
            well = 0;
            if Instant::now() > until {
                return Err(Error::conflict("Its disk is there, but the machine cannot use it and has paused again. If another node has taken it since, stop the machine by force"));
            }
            e.first_cont().await.1?;
        }
        eprintln!("Machine {} is resumed by a person: its replicated disks answer again", vm.id);
        Ok(true)
    }

    /// A person has it go on although nobody heard why it paused. Whether that is how it is: if not, nothing is done here.
    /// If its drive shows any sign of having been the one, it was.
    pub(super) async fn resume_unheard(&self, e: &Entry) -> Result<bool> {
        // Its QEMU does not answer.
        e.require_unheld()?;
        let Some(f) = e.failed_drive().await?.filter(|f| f.unknown) else { return Ok(false) };
        let (vm, rt) = (e.vm(), e.runtime());
        let since = Some(e.ends.ran.load(Ordering::Relaxed)).filter(|t| *t > 0).unwrap_or_else(|| rt.map_or(0, |r| r.started).max(now().saturating_sub(OLD)));
        for n in &f.disks {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == *n) else { continue };
            let file = self.disk_file(&vm, i)?;
            let site = self.storage.site_of(&file);
            let look = async {
                storage::kept(storage::hear(&file, false).await?, &file).await?;
                // Without that service nobody can say it.
                Ok::<_, Error>(self.when_it_broke(&site).await.unwrap_or(None))
            };
            let sign = match tokio::time::timeout(ASK, look).await {
                Err(_) => Some("it does not answer now".into()),
                Ok(Err(why)) => Some(why.message),
                Ok(Ok(broke)) => broke.max(site.trouble()).filter(|at| at + SEEN >= since).map(|_| "it stopped answering for a while about then".into()),
            };
            if let Some(sign) = sign {
                self.note_failed(e, &f);
                self.spoil_those(e, |d| d == i);
                self.refresh_within(e, Duration::from_secs(2)).await;
                return Err(Error::conflict(format!("The machine is not resumed, because it seems that it was the drive of disk {n}: {sign}. When that drive works, stop the machine by force and start it")));
            }
        }
        // It may have been the drive all the same: its tables are looked at when it is off.
        let mut note = e.failed.lock().unwrap().clone().unwrap_or_default();
        note.doubtful.extend(&f.disks);
        self.keep_failed(e, Some(note))?;
        eprintln!("Machine {} is resumed by a person: nobody heard why QEMU paused it", vm.id);
        e.require_drivers().await?;
        e.first_cont().await.1?;
        Ok(true)
    }

    /// All our disks are qcow2, also those on a volume of LVM or ZFS (`storage/volumes.rs`).
    async fn check_disk(&self, file: &Path, key: Option<&qemu::Lock>, repair: bool) -> anyhow::Result<(Option<i32>, String)> {
        // Not what is still in memory: after an error the system goes on showing what the drive never got.
        storage::read_again(file).await.map_err(|e| anyhow::anyhow!(e.message))?;
        self.check_as(file, key, if repair { &["check", "-r", "all"] } else { &["check"] }).await
    }

    async fn check_as(&self, file: &Path, key: Option<&qemu::Lock>, how: &[&str]) -> anyhow::Result<(Option<i32>, String)> {
        let replicated = storage::is_replicated(file).then(|| qemu::image_alone(file));
        // Without what is behind it: only its own tables are looked at, and the one that is still arriving names something that is not there.
        let mut image = json!({ "driver": "qcow2", "backing": null, "file": storage::file_of(file, None) });
        if key.is_some() {
            image["encrypt"] = json!({ "key-secret": "key" });
        }
        let image = format!("json:{image}");
        // A confined qemu-img is only given a connection that is told as options.
        let image = replicated.as_ref().map_or(vec![&image[..]], |r| vec!["--image-opts", r]);
        let args = how.iter().copied().chain(image).map(OsStr::new).collect::<Vec<_>>();
        let mut cmd = Program::new(&self.tools.img, self.tools.confine, reach::image_tool(&self.tools.templates, &args).await?.0);
        qemu::img_args(&mut cmd, &key.map(|k| ("key", &**k)).into_iter().collect::<Vec<_>>(), args)?;
        cmd.kill_on_drop(true);
        let out = cmd.output().await.context("could not run qemu-img")?;
        Ok((out.status.code(), last_line(&out.stderr)))
    }

    /// Before a start: a disk whose drive failed may have lost some of its tables. One that says that a place is free
    /// when it is not would be written over.
    /// Returns those that were looked at.
    pub(super) async fn look_at_failed(&self, e: &Entry, vm: &Vm, drives: &[Drive], until: Option<u64>) -> Result<BTreeSet<usize>> {
        let Some(mut note) = e.failed.lock().unwrap().clone() else { return Ok(Default::default()) };
        let all = note.disks.clone();
        let limit = until.map_or(LOOK, |u| Duration::from_millis(u.saturating_sub(guard::now())).saturating_sub(REST));
        let end = Instant::now() + limit;
        for n in note.disks.clone() {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == n) else {
                // It was detached or deleted: whoever attaches it finds it as it is.
                note.is_sound(n);
                continue;
            };
            let look = tokio::time::timeout(end.saturating_duration_since(Instant::now()), self.check_disk(&drives[i].path, drives[i].key.as_ref(), false)).await;
            let why = match look {
                // 3 is space that nobody uses.
                Ok(Ok((Some(0 | 3), _))) => {
                    note.is_sound(n);
                    continue;
                }
                Ok(Ok((Some(2), _))) => {
                    note.unchecked.remove(&n);
                    note.damaged.insert(n);
                    continue;
                }
                Ok(Ok((_, said))) => said,
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => format!("it takes more than {} s", limit.as_secs()),
            };
            note.unchecked.insert(n);
            self.keep_failed(e, Some(note))?;
            return Err(Error::conflict(format!("Disk {n} could not be checked after the error of its drive, so the machine was not started: {why}. In its page you can check it without that limit of time, or have it start without checking")));
        }
        let which = note.damaged.iter().map(usize::to_string).collect::<Vec<_>>();
        self.keep_failed(e, note.rest())?;
        if which.is_empty() {
            return Ok(all);
        }
        Err(Error::conflict(format!("{} damaged since its drive gave an error, and using it like that would damage it more. Repair it first, or restore a backup", if let [one] = &which[..] { format!("Disk {one} is") } else { format!("Disks {} are", which.join(", ")) })))
    }

    /// Its node may have ended after a drive failed and before it could be written down. Only then, and for no longer than there is, its
    /// disks are looked at, but for those that were just `seen`. If that does not end, it starts all the same.
    pub(super) async fn look_in_case(&self, e: &Entry, vm: &Vm, drives: &[Drive], until: Option<u64>, seen: &BTreeSet<usize>) -> Result<()> {
        let alone = e.ends.alone.swap(false, Ordering::Relaxed);
        if until.is_none() && !alone {
            return Ok(());
        }
        let limit = until.map_or(IN_CASE, |u| Duration::from_millis(u.saturating_sub(guard::now())).saturating_sub(START));
        let end = Instant::now() + limit;
        let answered = e.ends.answered.swap(now(), Ordering::Relaxed);
        let mut suspects = vec![];
        let mut sites: Vec<(Arc<storage::Site>, Option<u64>)> = vec![];
        for (i, d) in drives.iter().enumerate().filter(|(i, _)| !seen.contains(&vm.number(*i))) {
            let site = self.storage.site_of(&d.path);
            let last = match sites.iter().find(|(s, _)| Arc::ptr_eq(s, &site)) {
                Some((_, last)) => *last,
                None => {
                    let broke = tokio::time::timeout(Duration::from_secs(1), self.when_it_broke(&site)).await;
                    let last = broke.ok().and_then(Result::ok).flatten().max(site.trouble());
                    sites.push((site, last));
                    last
                }
            };
            if last.is_some_and(|at| at >= answered && at + OLD > now()) {
                suspects.push((vm.number(i), d));
            }
        }
        if suspects.is_empty() {
            return Ok(());
        }
        // Written first: this node may end too.
        let mut note = e.failed.lock().unwrap().clone().unwrap_or_default();
        note.doubtful.extend(suspects.iter().map(|(n, _)| n));
        self.keep_failed(e, Some(note.clone()))?;
        let mut damaged = vec![];
        for (n, d) in suspects {
            match tokio::time::timeout(end.saturating_duration_since(Instant::now()), self.check_disk(&d.path, d.key.as_ref(), false)).await {
                Ok(Ok((Some(0 | 3), _))) => note.is_sound(n),
                Ok(Ok((Some(2), _))) => {
                    note.is_sound(n);
                    note.damaged.insert(n);
                    damaged.push(n.to_string());
                }
                Ok(_) => {}
                // It was told to end, and QEMU cannot open the disk until it has let go of it.
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        let left = note.doubtful.iter().map(usize::to_string).collect::<Vec<_>>();
        if !left.is_empty() {
            eprintln!("Warning: machine {}: its drive failed about when it ended, and there was no time to look at its disks ({}). It starts, and they are looked at when it is off", vm.id, left.join(", "));
        }
        self.keep_failed(e, note.rest())?;
        if damaged.is_empty() {
            return Ok(());
        }
        Err(Error::conflict(format!("Its drive failed about when it ended, and its tables are damaged in disk {}. Using it like that would damage it more. Repair it first, or restore a backup", damaged.join(", "))))
    }

    /// Those in doubt, while their machine is off: one at a time, without holding them from anybody.
    pub(super) fn look_at_doubtful(self: &Arc<Self>) {
        if self.doubting.swap(true, Ordering::SeqCst) {
            return;
        }
        let due = |e: &Arc<Entry>| {
            e.runtime().is_none() && !e.failed_disks()[2].is_empty() && !e.is_leaving() && (e.ha.is_marked() && e.require_idle_disks().is_ok() || e.require_unused().is_ok()) && e.ends.again.lock().unwrap().is_none_or(|t| Instant::now() >= t)
        };
        let Some(e) = self.entries().into_iter().find(due) else { return self.doubting.store(false, Ordering::SeqCst) };
        *e.ends.again.lock().unwrap() = Some(Instant::now() + AGAIN);
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(why) = this.look_when_off(&e).await {
                eprintln!("Warning: machine {}: its disks in doubt were not looked at: {}", e.vm().id, why.message);
            }
            this.doubting.store(false, Ordering::SeqCst);
        });
    }

    async fn look_when_off(&self, e: &Arc<Entry>) -> Result<()> {
        let vm = e.vm();
        for n in e.failed_disks()[2].clone() {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == n) else {
                let Ok(_op) = e.op.try_lock() else { return Ok(()) };
                self.no_doubt(e, n, false)?;
                continue;
            };
            let (mut file, mut key) = (self.disk_file(&vm, i)?, None);
            if storage::is_fixed(&file) || vm.disks[i].encrypted {
                let d = self.drive(n, file).await?;
                (file, key) = (d.path, d.key);
            }
            let before = written(&file).await?;
            // It locks nothing: whoever starts the machine, here or in another node, does not wait for this.
            let check = tokio::time::timeout(LOOK_LONG, self.check_as(&file, key.as_ref(), &["check", "-U"]));
            let mut check = std::pin::pin!(check);
            let (code, said) = loop {
                tokio::select! {
                    done = &mut check => break done.map_err(|_| Error::conflict(format!("disk {n} takes too long")))??,
                    _ = tokio::time::sleep(Duration::from_millis(500)) => if e.runtime().is_some() || e.op.try_lock().is_err() {
                        // As soon as it is off again.
                        *e.ends.again.lock().unwrap() = None;
                        return Ok(());
                    },
                }
            };
            let Ok(_op) = e.op.try_lock() else { return Ok(()) };
            if e.runtime().is_some() || !self.is_current(e) || written(&file).await? != before {
                return Ok(());
            }
            match code {
                Some(0 | 3) => self.no_doubt(e, n, false)?,
                // Somebody may be using it in another node. With the lock, it is known that nobody is.
                Some(2) if matches!(self.check_disk(&file, key.as_ref(), false).await?, (Some(2), _)) => self.no_doubt(e, n, true)?,
                _ => return Err(Error::conflict(format!("disk {n}: {said}"))),
            }
        }
        Ok(())
    }

    fn no_doubt(&self, e: &Entry, n: usize, damaged: bool) -> Result<()> {
        let mut note = e.failed.lock().unwrap().clone().unwrap_or_default();
        note.is_sound(n);
        if damaged {
            note.damaged.insert(n);
        }
        self.keep_failed(e, note.rest())
    }

    /// Looks at the disks that have to be looked at, without hurry, and repairs the damaged ones, never without a copy of what they are now:
    /// in the folder of the machine, or in a location. With `unchecked` it does nothing of that, and forgets that they had to be looked at.
    pub async fn repair_disks(self: &Arc<Self>, id: u32, location: Option<String>, unchecked: bool) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if e.ha.is_marked() && e.runtime().is_none() {
            // Another node may start it meanwhile, and one of the two finds the disk locked. Nobody else would repair it.
            e.require_idle_disks()?;
        } else {
            e.require_off()?;
        }
        e.require_settled()?;
        let (vm, Some(mut note)) = (e.vm(), e.failed.lock().unwrap().clone()) else { return Err(Error::conflict("No disk of this machine has to be checked or repaired")) };
        if unchecked {
            // Of those it is known that using them would damage them more.
            if !note.damaged.is_empty() {
                return Err(Error::conflict("A disk of this machine is damaged: repair it, or restore a backup"));
            }
            self.keep_failed(&e, None)?;
            return Ok(Some("The machine starts without checking its disks".into()));
        }
        let site = self.ready(location.as_deref()).await?;
        if site.is_pool() || site.is_replicated() {
            return Err(Error::bad("The copy is a file, and that location has no files: choose another one"));
        }
        let mut kept = vec![];
        for n in note.disks.iter().chain(&note.damaged).chain(&note.doubtful).copied().collect::<BTreeSet<_>>() {
            let Some(i) = (0..vm.disks.len()).find(|i| vm.number(*i) == n) else { continue };
            let qemu::Drive { path: file, key, .. } = self.drive(n, self.disk_file(&vm, i)?).await?;
            if !note.damaged.contains(&n) {
                match tokio::time::timeout(LOOK_LONG, self.check_disk(&file, key.as_ref(), false)).await.map_err(|_| Error::conflict(format!("Disk {n} takes too long to check")))?? {
                    (Some(0 | 3), _) => {
                        note.is_sound(n);
                        self.keep_failed(&e, note.rest())?;
                        continue;
                    }
                    (Some(2), _) => {
                        note.is_sound(n);
                        note.damaged.insert(n);
                        self.keep_failed(&e, Some(note.clone()))?;
                    }
                    (_, said) => return Err(Error::conflict(format!("Disk {n} could not be checked: {said}"))),
                }
            }
            // One name each: the first copy is the one that has everything, and other nodes may have a machine with this number.
            let name = format!("{COPY}{id}-{n}-{}.qcow2", crate::auth::random_hex(4)?);
            let to = if location.is_none() { self.vm_dir(id).join(name) } else { site.disks().join(name) };
            // It gets its name once it is good, so one that was cut halfway is not taken for it.
            let part = to.with_extension("part");
            let (need, free) = (self.stored(&file).await?, self.free_in(&site).await?);
            if free < need + MARGIN {
                return Err(Error::conflict(format!("The copy of disk {n} that is kept before repairing it does not fit in {}: it needs {} and there are {} free. Free some space there or choose another location. Nothing was changed in the disk", site.words(), storage::size(need), storage::size(free))));
            }
            if let Err(why) = self.keep_as_it_is(&file, &part, &to).await {
                let all = [part.clone(), to.clone()];
                let gone = storage::aside(storage::PATIENCE, move || all.into_iter().find(|f| std::fs::remove_file(f).is_err() && f.exists())).await;
                // Later nobody would know that it is not a good one.
                let left = gone.unwrap_or(Some(part)).map_or(String::new(), |f| format!(". What there is of that copy could not be deleted, and it is worth nothing: {}", f.display()));
                return Err(Error::conflict(format!("Disk {n} could not be copied to {}, so it was not repaired and nothing was changed in it: {}{left}", site.words(), why.message)));
            }
            // Written before the disk is touched. From here on, if this does not end, the machine says it with its copies.
            note.copies.entry(n).or_default().push(to.display().to_string());
            self.keep_failed(&e, Some(note.clone()))?;
            let copies = note.copies[&n].clone();
            let held = storage::hear(&file, false).await?;
            // Its code also says what it found before repairing it.
            let (_, said) = self.check_disk(&file, key.as_ref(), true).await?;
            storage::kept(held, &file).await.map_err(|why| Error::conflict(format!("The repair of disk {n} did not reach its drive, so it still has to be repaired: {}. What was there before is in {}", why.message, copies.join(", "))))?;
            kept.extend(copies);
            match self.check_disk(&file, key.as_ref(), false).await? {
                (Some(0 | 3), _) => {
                    note.is_sound(n);
                    self.keep_failed(&e, note.rest())?;
                }
                _ => return Err(Error::conflict(format!("Disk {n} could not be repaired: restore a backup. {said}. What was there before is in {}", kept.join(", ")))),
            }
        }
        Ok(Some(if kept.is_empty() { "Its disks have no faults".into() } else { format!("What was there before is in {}", kept.join(", ")) }))
    }

    async fn keep_as_it_is(&self, file: &Path, part: &Path, to: &Path) -> Result<()> {
        self.copy_as_it_is(file, part).await?;
        let (from, to) = (part.to_path_buf(), to.to_path_buf());
        let named = move || {
            std::fs::rename(from, &to)?;
            storage::sync_folder(&to)
        };
        Ok(storage::aside(storage::PATIENCE, named).await.context("the storage location does not answer")??)
    }

    /// Byte by byte, because what is damaged is how it is read. When it ends well the drive has all of it: a repair changes the disk, and
    /// this copy is then the only thing that says what there was.
    async fn copy_as_it_is(&self, file: &Path, to: &Path) -> Result<()> {
        let [from, into] = [file, to].map(|f| format!("driver=raw,{}", storage::file_options(f, None)));
        let held = storage::hear(to, true).await?;
        // `writeback` because by default qemu-img does not make sure that the data reaches the disk.
        let args = ["convert", "-t", "writeback", "-O", "raw", "--image-opts", &from].map(OsStr::new);
        qemu::img(&self.tools, args.into_iter().chain([to.as_os_str()])).await?;
        storage::kept(held, to).await?;
        #[cfg(test)]
        if FORGETS.lock().unwrap().contains(&self.data) {
            use std::io::{Seek, Write};
            let mut f = std::fs::File::options().write(true).open(to)?;
            f.seek(std::io::SeekFrom::Start(65536))?;
            f.write_all(b"not what was written")?;
        }
        // Not what is still in memory: that would be right also if the drive did not keep it.
        storage::read_again(to).await?;
        qemu::img(&self.tools, ["compare", "--image-opts", &from, &into]).await.map_err(|e| e.context("the copy, read again, is not equal to the disk"))?;
        Ok(())
    }

    /// A protected machine does by itself what a person would: it is ended, and high availability starts it again.
    /// Only once its drives answer: if they do not, it would not start anywhere, and nobody would know that they failed.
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
                if e.is_leaving() || e.require_idle().is_err() {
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
                // Whoever starts it may be another node, which only knows what is beside the disks.
                let r = this.record_of(&e);
                if r.shared.is_some() && let Err(why) = this.publish_again(&e).await {
                    eprintln!("Warning: machine {}: it waits, because it could not be written that its disks have to be looked at: {}", vm.id, why.message);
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

/// Changes when somebody writes to it. Neither a volume nor a replicated one can say it, and only one node has them.
async fn written(file: &Path) -> Result<Option<(u64, std::time::SystemTime)>> {
    if storage::is_fixed(file) {
        return Ok(None);
    }
    let f = file.to_path_buf();
    // Opened again: a network drive asks its server then.
    let look = move || std::fs::File::open(f)?.metadata().and_then(|m| Ok(Some((m.len(), m.modified()?))));
    Ok(storage::aside(storage::PATIENCE, look).await.ok_or_else(|| Error::conflict("the storage location does not answer"))??)
}
