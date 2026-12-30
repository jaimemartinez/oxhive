//! What the copies of a running machine share with it: a snapshot of its disks, given to read only.
//!
//! The snapshot is inside the disks of the original, which go on where they are. A small process for
//! each disk gives what it holds, and each copy only writes what is different. The process goes on
//! without us, like the machines that it serves; if it ends they wait, and another one is started.
//!
//! A snapshot is only opened with the turn of the original, because its table moves when others are
//! made and deleted. Once open, nothing that it reads is written again.

use super::arrive::Note;
use super::backup::{blocking, end_stray};
use super::storage::{PATIENCE, aside};
use super::*;
use anyhow::ensure;
use oxhive_backup::nbd;
use sha2::{Digest, Sha256};

/// Which bases a machine was given. Only a hint of what to clean: who uses them is asked to the copies.
pub(super) const LIST: &str = "bases.json";
const PREFIX: &str = "copies-";
const TURN: Duration = Duration::from_secs(20);
const READY: Duration = Duration::from_secs(10);
/// Something that is there but says nothing for this long is not there.
const SILENT: Duration = Duration::from_secs(10);
/// Copies, those that look whether it answers and the ones that a cut leaves behind.
const CLIENTS: &str = "200";
/// Between two looks at how much the bases of a machine hold.
const COUNT_AGAIN: Duration = Duration::from_secs(300);
const LONGEST: Duration = Duration::from_secs(10);

/// Of a copy: what is behind its disks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Shared {
    pub(super) original: u32,
    /// Its number may be of another one later.
    pub(super) identity: Option<String>,
    pub(super) snapshot: String,
    /// The number that each disk of the copy has in the original.
    pub(super) disks: Vec<usize>,
    /// Somebody asked for a copy that needs nobody.
    #[serde(default)]
    pub(super) separate: bool,
}

#[derive(Default)]
pub(super) struct Bases {
    /// What those of each machine cost, as of the last look.
    space: Mutex<BTreeMap<u32, (Instant, Option<Space>)>>,
    /// Copies whose guest is being spoken to.
    pub(super) asked: Mutex<std::collections::BTreeSet<u32>>,
}

#[derive(Clone, Debug, Serialize)]
struct Space {
    /// What is only there because of the copies. Null if it could not be read.
    held: Option<u64>,
    place: String,
    free: u64,
    /// That location is filling up.
    low: bool,
}

fn seal(uid: &str, at: u64) -> String {
    Sha256::digest(format!("oxhive base of copies {uid} {at}"))[..4].iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn base_name(uid: &str, at: u64) -> String {
    format!("{PREFIX}{at}-{}", seal(uid, at))
}

/// Whether this snapshot was made for copies. Nobody else can give such a name.
pub(super) fn is_base(vm: &Vm, name: &str) -> bool {
    let parts = name.strip_prefix(PREFIX).and_then(|n| n.split_once('-'));
    parts.zip(vm.identity.as_deref()).is_some_and(|((at, s), uid)| at.parse().is_ok_and(|at| s == seal(uid, at)))
}

/// Of the files of the process that gives a disk, and its name there.
fn stem(snapshot: &str, disk: usize) -> String {
    format!("base-{}-{disk}", snapshot.rsplit('-').next().unwrap_or_default())
}

impl Shared {
    /// `dir` is the folder of the copy; the original is beside it.
    fn socket(&self, dir: &Path, i: usize) -> PathBuf {
        dir.with_file_name(self.original.to_string()).join(format!("{}.sock", self.export(i)))
    }

    fn export(&self, i: usize) -> String {
        stem(&self.snapshot, self.disks.get(i).copied().unwrap_or(i))
    }

    pub(super) fn server(&self, dir: &Path, i: usize) -> (Value, String) {
        (json!({ "type": "unix", "path": self.socket(dir, i).to_string_lossy() }), self.export(i))
    }

    fn is_of(&self, vm: &Vm) -> bool {
        self.original == vm.id && self.identity == vm.identity
    }

    /// The system accepts connections for a process that hangs: only an answer counts.
    async fn answers(&self, dir: &Path, i: usize) -> bool {
        let (at, export) = (nbd::Address::Unix(self.socket(dir, i)), self.export(i));
        let ask = blocking(move || nbd::Client::connect(&at, &export).map(drop));
        tokio::time::timeout(SILENT, ask).await.is_ok_and(|r| r.is_ok())
    }

    pub(super) async fn all_answer(&self, dir: &Path, which: &[usize]) -> bool {
        for i in which {
            if !self.answers(dir, *i).await {
                return false;
            }
        }
        true
    }
}

/// A disk that a QEMU has open to write, only to read.
fn image_of(disk: &Path) -> String {
    if storage::is_replicated(disk) {
        // It has no locks: the store gives it to both.
        return format!("{},force-share=on", qemu::image_options(disk));
    }
    // By hand, and not with `image_options`: the QEMU that writes it has it locked, and only here it is read all the same.
    format!("driver=qcow2,force-share=on,file.driver={},file.locking=off,file.filename={}", storage::driver_of(disk), qemu::esc(disk))
}

/// Ends the process of a base that this file is of, and removes what it leaves.
fn end_reader(dir: &Path, stem: &str) {
    if let Some(pid) = std::fs::read_to_string(dir.join(format!("{stem}.pid"))).ok().and_then(|t| t.trim().parse().ok()) {
        end_stray(Pid::from_u32(pid), "qemu-nbd", |a| a == stem);
    }
    for end in ["sock", "log", "pid"] {
        let _ = std::fs::remove_file(dir.join(format!("{stem}.{end}")));
    }
}

fn end_readers(dir: &Path, snapshot: &str) -> anyhow::Result<()> {
    let start = format!("{}-", stem(snapshot, 0).trim_end_matches("-0"));
    let mut all = std::collections::BTreeSet::new();
    for f in std::fs::read_dir(dir)? {
        let name = f?.file_name().to_string_lossy().into_owned();
        if name.starts_with(&start) && let Some((stem, _)) = name.rsplit_once('.') {
            all.insert(stem.to_string());
        }
    }
    all.iter().for_each(|s| end_reader(dir, s));
    Ok(())
}

fn listed(dir: &Path) -> anyhow::Result<Vec<String>> {
    match std::fs::read(dir.join(LIST)) {
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

fn list(dir: &Path, all: &[String]) -> anyhow::Result<()> {
    if all.is_empty() {
        return Ok(std::fs::remove_file(dir.join(LIST))?);
    }
    write_atomic(&dir.join(LIST), &serde_json::to_vec(all)?)
}

impl Manager {
    /// How many copies use the disks of this machine, or only one of its bases. It is asked to the
    /// copies, and also to those being made: a record of its own could say something else.
    pub(super) fn copies_on(&self, vm: &Vm, snapshot: Option<&str>) -> Result<usize> {
        let mut n = 0;
        for f in std::fs::read_dir(self.data.join("vms"))? {
            let file = f?.path().join(arrive::JOURNAL);
            let bytes = match std::fs::read(&file) {
                Ok(b) => b,
                Err(e) if [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory].contains(&e.kind()) => continue,
                Err(e) => return Err(anyhow::Error::from(e).context("cannot tell whether another machine uses the disks of this one").into()),
            };
            let Ok(note) = serde_json::from_slice::<Note>(&bytes) else {
                eprintln!("Warning: {} is damaged, so it is not known whether that machine uses the disks of another", file.display());
                return Err(Error::conflict("Cannot tell whether another machine uses the disks of this one; the server log says which"));
            };
            n += usize::from(note.shared.is_some_and(|s| s.is_of(vm) && snapshot.is_none_or(|x| x == s.snapshot)));
        }
        Ok(n)
    }

    /// For what would take from its copies the disks that they read.
    pub(super) fn require_no_copies(&self, vm: &Vm) -> Result<()> {
        match self.copies_on(vm, None)? {
            0 => Ok(()),
            // Without saying which: whoever asks may not be allowed to know about them.
            1 => Err(Error::conflict("A copy made while this machine was running still uses its disks: separate the copy first")),
            n => Err(Error::conflict(format!("{n} copies made while this machine was running still use its disks: separate the copies first"))),
        }
    }

    /// The name for a new one, and its moment. Two made in the same second are not the same. With the turn of the original held.
    pub(super) fn new_base(&self, vm: &Vm) -> anyhow::Result<(String, u64)> {
        let all = listed(&self.vm_dir(vm.id))?;
        let name = |at: u64| base_name(vm.identity.as_deref().unwrap_or_default(), at);
        let mut at = crate::tasks::now();
        while all.contains(&name(at)) {
            at += 1;
        }
        Ok((name(at), at))
    }

    /// With the turn of the original held.
    pub(super) fn note_base(&self, id: u32, snapshot: &str) -> anyhow::Result<()> {
        let dir = self.vm_dir(id);
        let mut all = listed(&dir)?;
        all.push(snapshot.into());
        list(&dir, &all)
    }

    /// What is behind these disks of a copy answers, or a reason.
    pub(super) async fn give_base(self: &Arc<Self>, copy: &Path, s: &Shared, which: &[usize]) -> anyhow::Result<()> {
        if s.all_answer(copy, which).await {
            return Ok(());
        }
        let e = self.entry(s.original).ok().filter(|e| s.is_of(&e.vm())).context("the machine that it was copied from is not on this node")?;
        let _op = tokio::time::timeout(TURN, e.op.lock()).await.context("something else is being done with the machine that it was copied from")?;
        ensure!(self.is_current(&e), "the machine that it was copied from is not on this node");
        // Another copy may have asked for it meanwhile.
        for i in which {
            if !s.answers(copy, *i).await {
                self.read_base(&e, copy, s, *i).await?;
            }
        }
        Ok(())
    }

    /// For these disks of a copy, by their positions, to have all that they share.
    pub(super) async fn require_room_to_separate(&self, s: &Shared, which: &[(usize, PathBuf)]) -> Result<()> {
        let e = self.entry(s.original).ok().filter(|e| s.is_of(&e.vm())).ok_or_else(|| Error::conflict("The machine that it was copied from is not on this node"))?;
        let _op = tokio::time::timeout(TURN, e.op.lock()).await.map_err(|_| Error::conflict("Something else is being done with the machine that it was copied from: try again when it ends"))?;
        let vm = e.vm();
        // Those that began before have not taken yet all that they are going to.
        let going = self.entries().iter().filter_map(|e| e.shared_with()).filter(|o| o.separate && o.snapshot == s.snapshot && o.is_of(&vm)).count() as u64;
        let mut needed: BTreeMap<PathBuf, (PathBuf, u64)> = BTreeMap::new();
        for (i, file) in which {
            let number = s.disks.get(*i).copied().context("it is not known which disk this one shares")?;
            let base = self.disk_file(&vm, vm.position(number)?)?;
            let ask = ["measure", "--output=json", "-O", "qcow2", "-l", &format!("snapshot.name={}", s.snapshot), "--image-opts", &image_of(&base)].map(String::from);
            let said = tokio::time::timeout(Duration::from_secs(300), qemu::img(&self.tools, ask)).await.context("measuring the disk takes too long")??;
            let more = serde_json::from_str::<Value>(&said)?["required"].as_u64().context("qemu-img does not say how much the disk needs")?;
            let place = needed.entry(file.parent().context("no folder")?.into()).or_insert((file.clone(), template::RESERVE));
            place.1 = place.1.saturating_add(more.saturating_mul(going + 1));
        }
        for (file, more) in needed.into_values() {
            let (free, _) = self.room_beside(&file).await?;
            if more > free {
                return Err(Error::conflict(format!("Not enough free space in {}: {} MiB are needed and there are {} MiB", self.words_of(&file), more >> 20, free >> 20)));
            }
        }
        Ok(())
    }

    async fn read_base(&self, e: &Entry, copy: &Path, s: &Shared, i: usize) -> anyhow::Result<()> {
        ensure!(cfg!(target_os = "linux"), "copies of a running machine are only available on Linux");
        let (vm, dir, stem) = (e.vm(), self.vm_dir(s.original), s.export(i));
        let own = |e: Error| anyhow::anyhow!(e.message);
        let number = s.disks.get(i).copied().context("it is not known which disk this one shares")?;
        // Its guest may have let go of it, but the machine still keeps it.
        let disk = vm.every_disk().find(|(n, _)| *n == number).context("the machine that it was copied from does not have that disk any more")?.1.clone();
        let file = self.file_of(vm.id, number, &disk).map_err(own)?;
        let drive = self.drive(number, file).await.map_err(own)?;
        { let (dir, stem) = (dir.clone(), stem.clone()); blocking(move || { end_reader(&dir, &stem); Ok(()) }).await?; }

        // A replicated one is given already open.
        let file = Some(drive.path.clone()).filter(|p| !storage::is_replicated(p));
        let within = crate::confine::Reach { read: file.into_iter().chain(drive.bases).collect(), ..Default::default() };
        let mut cmd = Program::new(&self.tools.nbd(), self.tools.confine, within);
        let log = std::fs::File::create(dir.join(format!("{stem}.log")))?;
        cmd.args(["-r", "-t", "-e", CLIENTS, "-x", &stem, "-l", &format!("snapshot.name={}", s.snapshot), "--socket"])
            .arg(dir.join(format!("{stem}.sock")))
            .args(["--image-opts", &image_of(&drive.path)])
            .stdout(log.try_clone()?)
            .stderr(log)
            .note(dir.join(format!("{stem}.pid")));
        let (mut child, _) = cmd.spawn().await.context("could not run qemu-nbd")?;
        super::migrate::reached(&self.data, "reader spawned").await;
        let until = Instant::now() + READY;
        while !s.answers(copy, i).await {
            if child.try_wait()?.is_some() {
                let said = super::end_of(&dir.join(format!("{stem}.log")));
                anyhow::bail!("{}", crate::confine::explained(String::from_utf8_lossy(&said).trim().lines().last().unwrap_or("what reads it stopped")));
            }
            if Instant::now() > until {
                let _ = child.kill().await;
                anyhow::bail!("what reads it does not answer");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::spawn(async move { child.wait().await });
        Ok(())
    }

    /// Ends what nobody uses: the processes at once, and the snapshot if the original is off. While it
    /// runs, deleting it stops the machine for a moment, and somebody has to want that.
    pub(super) async fn let_go_base(self: &Arc<Self>, id: u32, snapshot: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if !is_base(&e.vm(), snapshot) || self.copies_on(&e.vm(), Some(snapshot))? > 0 {
            return Ok(());
        }
        let (dir, name) = (self.vm_dir(id), snapshot.to_string());
        blocking(move || end_readers(&dir, &name)).await?;
        self.bases.space.lock().unwrap().remove(&id);
        if e.require_off().is_err() {
            return Ok(());
        }
        match self.delete_snapshot(&e, snapshot).await {
            Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => {}
            r => r?,
        }
        self.forget_base(id, snapshot)
    }

    /// With the turn of the original held.
    pub(super) fn forget_base(&self, id: u32, snapshot: &str) -> Result<()> {
        let dir = self.vm_dir(id);
        let mut all = listed(&dir)?;
        let before = all.len();
        all.retain(|n| n != snapshot);
        if all.len() != before {
            list(&dir, &all)?;
        }
        Ok(())
    }

    /// What a cut, or an original that was running, left without cleaning.
    pub(super) async fn sweep_bases(self: &Arc<Self>) {
        for e in self.entries().into_iter().filter(|e| e.require_off().is_ok()) {
            let id = e.vm().id;
            for name in listed(&self.vm_dir(id)).unwrap_or_default() {
                if let Err(err) = self.let_go_base(id, &name).await && !e.said.swap(true, Ordering::Relaxed) {
                    eprintln!("Warning: what copies shared of machine {id} is not deleted yet: {}", err.message);
                }
            }
        }
    }

    // ---- What it costs ----

    /// Of the machines that have copies, how much more they take up because of them.
    pub(super) async fn weigh_bases(self: &Arc<Self>) {
        for e in self.entries() {
            let vm = e.vm();
            if self.copies_of(&vm).is_empty() || self.bases.space.lock().unwrap().get(&vm.id).is_some_and(|(at, _)| at.elapsed() < COUNT_AGAIN) {
                continue;
            }
            let space = self.weigh_base(&vm).await;
            if let Some(s) = space.as_ref().filter(|s| s.low)
                && !self.bases.space.lock().unwrap().get(&vm.id).is_some_and(|(_, old)| old.as_ref().is_some_and(|o| o.low))
            {
                eprintln!("Warning: {} is filling up, and machine {} takes up more there because its copies share its disks: separate them", s.place, vm.id);
            }
            self.bases.space.lock().unwrap().insert(vm.id, (Instant::now(), space));
        }
    }

    async fn weigh_base(&self, vm: &Vm) -> Option<Space> {
        let (mut held, mut worst) = (Some(0), None::<Space>);
        for file in self.disk_files(vm).ok()? {
            let (f, of) = (file.clone(), vm.clone());
            let look = move || qcow2::held_by(&f, 1, |n| usize::from(!is_base(&of, n)), Instant::now() + LONGEST);
            let more = aside(LONGEST + PATIENCE, look).await.and_then(|r| r.ok()).map(|h| h.iter().sum::<u64>());
            held = held.zip(more).map(|(a, b)| a + b);
            let (free, low) = self.room_beside(&file).await.ok()?;
            if worst.as_ref().is_none_or(|w| (!low, free) < (!w.low, w.free)) {
                worst = Some(Space { held: None, place: self.words_of(&file), free, low });
            }
        }
        worst.map(|w| Space { held, ..w })
    }

    pub(super) fn copies_of(&self, vm: &Vm) -> Vec<u32> {
        self.entries().iter().filter(|e| e.shared_with().is_some_and(|s| s.is_of(vm))).map(|e| e.vm().id).collect()
    }

    /// Those that have no room stay as they are, and it is said.
    pub async fn separate_copies(self: &Arc<Self>, id: u32) -> Result<()> {
        let all = self.copies_of(&self.entry(id)?.vm());
        if all.is_empty() {
            return Err(Error::conflict("No copy shares the disks of this machine"));
        }
        let mut wrong = vec![];
        for copy in all {
            wrong.extend(self.separate(copy).await.err().map(|e| e.message));
        }
        wrong.dedup();
        if wrong.is_empty() { Ok(()) } else { Err(Error::conflict(wrong.join(". "))) }
    }

    /// For the page of the original.
    pub(super) fn copies_view(&self, vm: &Vm) -> Option<Value> {
        let n = self.copies_of(vm).len();
        let space = self.bases.space.lock().unwrap().get(&vm.id).and_then(|(_, s)| s.clone());
        (n > 0).then(|| json!({ "count": n, "space": space }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ours_are_taken_for_a_base() {
        let vm = |uid: &str| serde_json::from_value::<Vm>(json!({ "id": 100, "identity": uid, "settings": { "name": "a", "cores": 1, "memory_mib": 64, "networks": [] }, "disks": [] })).unwrap();
        let (a, b) = (vm("a"), vm("b"));
        let name = base_name("a", 1_700_000_000);
        assert!(is_base(&a, &name) && !is_base(&b, &name), "{name}");
        assert!(crate::model::is_safe_name(&name, 40));
        for other in ["copies-1700000000-00000000", "copies-x", "copies-", "auto-1700000000-00000000", "before-update"] {
            assert!(!is_base(&a, other), "{other}");
        }
        assert_eq!(stem(&name, 3), format!("base-{}-3", name.rsplit('-').next().unwrap()));
    }
}
