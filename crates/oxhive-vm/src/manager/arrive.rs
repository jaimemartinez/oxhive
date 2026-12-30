//! Starts a machine directly from a backup: it runs at once, and its disks arrive meanwhile.
//!
//! Each disk is a new one that has nothing yet. What it lacks, QEMU asks of a process of ours
//! (`feed.rs`), which reads the backup and checks every piece. In the background QEMU copies all
//! of it to the disk, and in the end the machine is like any other.
//!
//! A disk that lacks something must never be taken for a whole one: the missing parts would read
//! as zeros. So until it is whole its header names a disk that does not exist, `MARK`, and nobody
//! can open it unless told what is behind. It is whole when the file itself, read from outside
//! QEMU and synced, has everything; only then is it written down and the mark taken away.
//!
//! The copies of a running machine are the same thing with something else behind: what they share of
//! its disks (`copy_base.rs`). They stay so until somebody asks for them to be separated.
//!
//! The disks of a machine that comes from ESXi or vCenter are the same too, with those of there behind (`origin/far.rs`). They are only
//! good while that machine has not run, so before one is called whole it is asked again, after its last piece arrived. Its password is
//! not kept: if its session ends, the machine waits until somebody signs in.
//!
//! After an error of the drive the system forgets what it could not write out, goes on showing it, and
//! says yes the next time it is asked. So one error is enough for a disk never to be called whole:
//! what it comes from stays held until it is made again. The system tells it once to each one who had
//! the file open: QEMU, which remembers it while it runs, and us, who have it open all along.

use super::backup::{Helper, blocking, is_disk, own_state};
use super::copy_base::Shared;
use super::feed::{ASKED, CHECK, Feed, FarExport, Source, State, Told};
use super::origin::There;
use super::*;
use crate::tasks::now;
use anyhow::ensure;
use oxhive_backup::{Backup, Reader, Repo, nbd};
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use tokio::process::Command;

pub(super) const MARK: &str = "arriving-from-backup";
pub(super) const JOURNAL: &str = "arriving.json";
const STATE: &str = "arrive-state.json";
const SOCKET: &str = "arrive.sock";
const PID: &str = "arrive.pid";
/// While nobody attends, QEMU waits this long before it gives the machine an error and pauses it.
const AWAY: u32 = 30;
/// So long without anybody attending, an error that says nothing can be of that. With some margin over `AWAY`: when it left is not known exactly.
const LONG: Duration = Duration::from_secs(AWAY as u64 - 5);
/// Once somebody attends again, QEMU may take up to 16 s to look for it, and gives errors until then.
const BACK: Duration = Duration::from_secs(20);
/// Whoever starts a machine is not kept waiting longer than this.
const READY: Duration = Duration::from_secs(10);
/// Something that is there but says nothing for this long is not there. Shorter than `AWAY`, so that
/// the machine does not notice.
const SILENT: Duration = Duration::from_secs(10);
/// From so many times in a row that it has to be started again, somebody has to know.
const TOO_MANY: u64 = 3;
const EACH: Duration = Duration::from_secs(2);
const PIECE: u64 = 1 << 30;
/// For a reader of an earlier version, which cannot be asked whether it answered with an error: how long it may take to say it.
const LATE: Duration = Duration::from_secs(30);

/// What still has to arrive. It is on disk, so any server can go on with it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Note {
    pub(super) backup: String,
    /// When that backup was made.
    created: u64,
    since: u64,
    /// Disks that lack something, or may.
    left: Vec<usize>,
    /// Of those, the ones that were checked to have everything.
    whole: Vec<usize>,
    /// The ones whose drive gave an error meanwhile. They may lack something, and nobody can know what.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spoiled: Vec<usize>,
    /// The machine is paused because what it is read from could not be read. The next server did not hear why.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waiting: bool,
    /// How many times what reads them had answered with an error when the machine was last seen running. If it pauses while nobody hears why, more
    /// of them say that it may be that.
    #[serde(default)]
    answered: u64,
    /// The name of the disks to share has it, so that nobody else on this node reads them.
    tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    /// The site whose backup it is, if it is not one of this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) site: Option<String>,
    /// It is a copy of a machine that was running, and not of a backup, which is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) shared: Option<Shared>,
    /// They come from another platform, and not from a backup, which is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    there: Option<There>,
}

/// When nobody attended. QEMU gives then the same error as a drive that fails.
#[derive(Default)]
struct Gone {
    since: Option<Instant>,
    /// Until when that error may still come.
    until: Option<Instant>,
    /// It was already so for the server before this one.
    before: bool,
}

impl Gone {
    fn left(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    fn is_back(&mut self) {
        if self.since.take().is_some_and(|s| s.elapsed() >= LONG) {
            self.until = Some(Instant::now() + BACK);
        }
    }

    fn resumed(&mut self) {
        if std::mem::take(&mut self.before) {
            self.until = Some(Instant::now() + BACK);
        }
    }

    fn explains(&self) -> bool {
        self.since.is_some_and(|s| s.elapsed() >= LONG) || self.until.is_some_and(|u| Instant::now() < u)
    }
}

/// How a copy behind goes. It asks for one piece after another, and does not count one until it is here. So once it has gone further than it was at some
/// look, no error that the reader had counted by then can stop it any more: QEMU may take however long it needs to hear of one.
#[derive(Default)]
struct Went {
    /// Errors of the reader that can stop it no more.
    known: u64,
    /// The same of those that the machine can be paused by, which QEMU reads one after another with the ones of the copy.
    heard: u64,
    seen: Option<Seen>,
    /// The reader stopped it, or will if it stops before it goes further.
    explained: bool,
}

/// What was so at a look, the counts read before asking QEMU.
struct Seen {
    done: u64,
    failures: u64,
    settled: u64,
    /// Nobody attended it then, or not long before.
    gone: bool,
}

impl Seen {
    fn now(said: &State, done: u64, gone: bool) -> Self {
        Self { done, failures: said.failures, settled: said.settled.unwrap_or(said.failures), gone }
    }
}

/// QEMU says that a copy behind failed, but not of what: only the reader knows whether it was its fault.
#[derive(Default)]
struct Copying {
    went: BTreeMap<usize, Went>,
    /// Since when each one is stopped without the reader explaining it, and the number of the question about it.
    unexplained: BTreeMap<usize, (Instant, u64)>,
    /// The last question, and the last one that was written for the reader.
    last: u64,
    written: u64,
}

impl Copying {
    /// Whether the drive failed, if it can be said already. If the reader began to count again, so does this. The copy
    /// stays stopped meanwhile and loses nothing, so one that can be asked is waited for, however long it takes.
    fn is_drive(&mut self, i: usize, said: &State, gone: bool) -> Option<bool> {
        let w = self.went.entry(i).or_default();
        w.known = w.known.min(said.failures);
        if gone || said.failures > w.known || w.explained {
            w.explained = true;
            self.unexplained.remove(&i);
            return Some(false);
        }
        let (since, question) = *self.unexplained.entry(i).or_insert_with(|| {
            // Also after the ones of a server before this one.
            self.last = now().max(self.last + 1).max(said.asked.unwrap_or(0).saturating_add(1));
            (Instant::now(), self.last)
        });
        let sure = said.asked.map_or_else(|| since.elapsed() >= LATE, |a| a >= question);
        if sure {
            self.unexplained.remove(&i);
        }
        sure.then_some(true)
    }

    /// It was seen going on.
    fn goes_on(&mut self, i: usize, said: &State, done: u64, gone: bool) {
        self.unexplained.remove(&i);
        let w = self.went.entry(i).or_default();
        match &mut w.seen {
            Some(s) if s.done == done => s.gone |= gone,
            seen => {
                if let Some(s) = seen.take().filter(|s| s.done < done) {
                    (w.known, w.heard, w.explained) = (s.failures, s.settled, s.gone);
                }
                w.seen = Some(Seen::now(said, done, gone));
            }
        }
        w.explained |= gone;
    }

    /// It is stopped, so it waits for nothing of the reader, and is told to go on.
    fn resumed(&mut self, i: usize, said: &State, done: u64) {
        self.unexplained.remove(&i);
        let s = Seen::now(said, done, false);
        self.went.insert(i, Went { known: s.failures, heard: s.settled, seen: Some(s), explained: false });
    }

    /// The new reader counts from nothing, and what the one before answered last may not have been seen.
    fn another_reader(&mut self, left: &[usize]) {
        self.went = left.iter().map(|i| (*i, Went { explained: true, ..Default::default() })).collect();
    }

    /// The errors that cannot pause the machine any more, if it is seen running after this.
    fn heard(&self, left: &[usize]) -> u64 {
        left.iter().map(|i| self.went.get(i).map_or(0, |w| w.heard)).min().unwrap_or(0)
    }

    /// What is still to be asked.
    fn question(&self) -> Option<u64> {
        self.unexplained.values().map(|(_, q)| *q).max().filter(|q| *q > self.written)
    }
}

#[derive(Default)]
struct Live {
    done: AtomicU64,
    trouble: Mutex<Option<String>>,
    gone: Mutex<Gone>,
    /// The error that paused it was explained by that. What is known later does not change it.
    explained: AtomicBool,
    /// Nobody heard why it paused, and the reader had answered with an error. If its drive did too, that is asked before it goes on.
    unheard: AtomicBool,
    dir: PathBuf,
    /// Looks in a row in which it had to be started again.
    ends: AtomicU64,
    copying: Mutex<Copying>,
    /// Copies the disks while the machine is off.
    helper: tokio::sync::Mutex<Option<Helper>>,
    /// The disks, open since the first look. The errors of the drive are told here too.
    watched: Mutex<BTreeMap<usize, Arc<std::fs::File>>>,
    /// Of another platform: the session, which is only here and in the process that reads, and whether that one has it no more.
    session: Mutex<Option<String>>,
    needs_session: AtomicBool,
    /// Its drive has no room for more. The machine is only paused if it writes too.
    full: AtomicBool,
    /// The question of each disk that has all its data, about whether what it came from was still as it was.
    checks: Mutex<BTreeMap<usize, u64>>,
    /// That one is spoiled could not be written down yet.
    unsaid: AtomicBool,
}

#[derive(Clone)]
pub(super) struct Arriving {
    pub(super) note: Note,
    live: Arc<Live>,
}

pub(super) fn read(dir: &Path) -> Option<Arriving> {
    let bytes = std::fs::read(dir.join(JOURNAL)).ok()?;
    match serde_json::from_slice::<Note>(&bytes) {
        Ok(note) => {
            let a = Arriving { note, live: Arc::new(Live { dir: dir.into(), ..Default::default() }) };
            a.live.gone.lock().unwrap().before = a.note.waiting;
            Some(a)
        }
        Err(e) => {
            // Its disks still have the mark, so nobody can take them for whole ones.
            eprintln!("Warning: {} is damaged: {e}", dir.join(JOURNAL).display());
            None
        }
    }
}

pub(super) fn marked(disk: &Path) -> std::io::Result<bool> {
    Ok(template::backing(disk)?.is_some_and(|b| b.ends_with(MARK)))
}

fn spoiled(disk: usize, shared: bool) -> String {
    let which = if shared { "the drive, or the one of the machine that it was copied from," } else { "the drive" };
    format!("{which} gave an error while disk {disk} was arriving, so it may lack something and is never taken for whole. What it comes from stays held, and what the machine has written is still in it: copy that elsewhere from inside. Then check the drive, and make the machine again on a good one")
}

fn node(i: usize) -> String {
    format!("from{i}")
}

fn job(i: usize) -> String {
    format!("arrive{i}")
}

impl Note {
    /// Of a copy with these disks, all empty.
    pub(super) fn of_copy(shared: Shared, created: u64) -> Self {
        let left = (0..shared.disks.len()).collect();
        Self { backup: String::new(), created, since: now(), left, whole: vec![], spoiled: vec![], waiting: false, answered: 0, tag: String::new(), port: None, site: None, shared: Some(shared), there: None }
    }

    fn from(&self) -> String {
        self.there.as_ref().map_or_else(|| "its backup".into(), |t| t.host.clone())
    }

    fn export(&self, i: usize) -> String {
        format!("disk{i}-{}", self.tag)
    }

    /// Options of QEMU for what is behind a disk.
    fn behind(&self, dir: &Path, i: usize) -> Value {
        if let Some(s) = &self.shared {
            let (server, export) = s.server(dir, i);
            return json!({ "driver": "nbd", "node-name": node(i), "read-only": true, "server": server, "export": export, "reconnect-delay": AWAY });
        }
        let server = match self.port {
            Some(p) => json!({ "type": "inet", "host": "127.0.0.1", "port": p.to_string() }),
            None => json!({ "type": "unix", "path": dir.join(SOCKET).to_string_lossy() }),
        };
        json!({ "driver": "nbd", "node-name": node(i), "read-only": true, "server": server, "export": self.export(i), "reconnect-delay": AWAY })
    }

    fn address(&self, dir: &Path) -> nbd::Address {
        self.port.map_or_else(|| nbd::Address::Unix(dir.join(SOCKET)), nbd::Address::Tcp)
    }
}

/// Blocks of one job of a disk, as QEMU tells them.
struct Progress {
    done: u64,
    pending: bool,
    paused: bool,
    failed: bool,
    /// It failed because there was no room: nothing is lost by that.
    full: bool,
}

fn progress(jobs: &Value, i: usize) -> Option<Progress> {
    let j = jobs.as_array()?.iter().find(|j| j["device"] == job(i))?;
    Some(Progress { done: j["offset"].as_u64().unwrap_or(0), pending: j["status"] == "pending", paused: j["status"] == "paused", failed: j["io-status"] != "ok", full: j["io-status"] == "nospace" })
}

impl Entry {
    pub(super) fn arriving(&self) -> Option<Arriving> {
        self.arriving.read().unwrap().clone()
    }

    /// What it shares with the machine that it was copied from, if it does.
    pub(super) fn shared_with(&self) -> Option<Shared> {
        self.arriving.read().unwrap().as_ref()?.note.shared.clone()
    }

    /// Its disks are its own already.
    pub(super) fn require_arrived(&self) -> Result<()> {
        match &*self.arriving.read().unwrap() {
            Some(a) if a.note.shared.is_some() => Err(Error::conflict("This copy still shares its disks with the machine that it was made from: separate it first")),
            Some(a) => Err(Error::conflict(format!("The disks of this machine are still arriving from {}: wait until they are here", a.note.from()))),
            None => Ok(()),
        }
    }

    pub(super) fn arriving_view(&self) -> Option<Value> {
        self.progress_view(self.arriving().filter(|a| a.note.shared.is_none())?)
    }

    /// If its disks are arriving from another platform.
    pub(super) fn far_from(&self) -> Option<There> {
        self.arriving.read().unwrap().as_ref()?.note.there.clone()
    }

    /// The same of a copy: `separate` says whether it is being made one that needs nobody.
    pub(super) fn sharing_view(&self) -> Option<Value> {
        let a = self.arriving()?;
        let separate = a.note.shared.as_ref()?.separate;
        let mut v = self.progress_view(a)?;
        v["separate"] = json!(separate);
        Some(v)
    }

    fn progress_view(&self, a: Arriving) -> Option<Value> {
        let vm = self.vm();
        let size = |i: usize| vm.disks.get(i).map_or(0, |d| d.size_gib << 30);
        let total: u64 = (0..vm.disks.len()).map(size).sum();
        let here: u64 = (0..vm.disks.len()).filter(|i| !a.note.left.contains(i)).map(size).sum();
        let done = (here + a.live.done.load(Ordering::Relaxed)).min(total);
        let from = a.note.there.as_ref().map(|t| json!({ "host": t.host, "platform": t.platform, "machine": t.title, "broken": t.broken.is_some(), "needs_session": t.broken.is_none() && a.live.needs_session.load(Ordering::Relaxed) }));
        Some(json!({ "from": from, "backup": a.note.backup, "created": a.note.created, "since": a.note.since, "done": done, "total": total, "trouble": *a.live.trouble.lock().unwrap(), "full": a.live.full.load(Ordering::Relaxed), "spoiled": !a.note.spoiled.is_empty() }))
    }

    /// Whether what paused it is what its disks are read from, and not their drive. It is resumed from here then. Our process answers with a
    /// number of its own. When nobody attends, QEMU gives the same error as a drive, so that is only believed of a time when nobody
    /// did. What QEMU says while nobody listens is lost, as when our server restarts: then the reader says whether it answered with an error since
    /// the machine was last seen running. In doubt it is not, and a person decides (`failed.rs`).
    pub(super) fn waits_for_its_reader(&self, blocks: &Value, errors: &crate::qmp::Errors) -> bool {
        let Some(a) = self.arriving() else { return false };
        let vm = self.vm();
        let gone = a.live.explained.load(Ordering::Relaxed) || a.live.gone.lock().unwrap().explains();
        let mut ours = false;
        for i in 0..vm.disks.len() {
            let name = qemu::disk_name(&vm, i);
            let seen = errors.get(&name).copied().unwrap_or_default();
            let failed = blocks.as_array().is_some_and(|l| l.iter().any(|b| b["device"] == name && b["io-status"] == "failed"));
            if !failed && !seen.reader && !seen.other {
                continue;
            }
            let good = !a.note.spoiled.contains(&i);
            let known = match seen {
                s if s.other => gone && good,
                s if s.reader => true,
                s if s.full => false,
                // Nobody heard why.
                _ => good && (gone || a.note.waiting || {
                    let reader = Manager::feed_state(&a.live.dir).is_some_and(|s| s.failures > a.note.answered);
                    a.live.unheard.fetch_or(reader, Ordering::Relaxed);
                    reader
                }),
            };
            if !known || !a.note.left.contains(&i) {
                return false;
            }
            if seen.other {
                a.live.explained.store(true, Ordering::Relaxed);
            }
            ours = true;
        }
        ours
    }

    /// What is said while it waits for what its disks are read from.
    pub(super) fn arriving_problem(&self) -> Option<String> {
        let a = self.arriving()?;
        let why = a.live.trouble.lock().unwrap().clone();
        if !a.note.spoiled.is_empty() {
            return why.map(|w| format!("Paused: {w}"));
        }
        if a.note.shared.is_some() {
            let why = match why {
                Some(w) => format!(" ({w})"),
                None => String::new(),
            };
            return Some(format!("Waiting for the disk that it was copied from, which cannot be read now{why}. Nothing was lost, and it goes on by itself as soon as it can be read"));
        }
        if let Some(t) = &a.note.there {
            if let Some(why) = &t.broken {
                return Some(format!("Paused: it needs data that will not arrive, because {why}. Delete it and bring it again"));
            }
            if a.live.needs_session.load(Ordering::Relaxed) {
                return Some(format!("Paused: its disks are still in {}, and somebody has to sign in there again. Nothing was lost, and it goes on by itself afterwards", t.host));
            }
        }
        let why = why.map(|w| format!(" ({w})")).unwrap_or_default();
        if let Some(t) = &a.note.there {
            return Some(format!("Paused: its disks are still in {}, which does not give them now{why}. Nothing was lost, and it goes on by itself as soon as it does", t.host));
        }
        Some(format!("Paused: it is still running from its backup, which cannot be read now{why}. Nothing was lost, and it goes on by itself as soon as the backup can be read"))
    }
}

impl Manager {
    fn user_of(&self, id: u32) -> String {
        format!("machine {id} ({})", self.storage.server_id())
    }

    /// One kept in several nodes can only be opened by one, so nobody could see from outside
    /// whether it has everything. By their positions, not their numbers.
    pub(super) fn require_arrival(&self, vm: &Vm, locations: &[Option<String>], which: &[usize]) -> Result<()> {
        for i in which {
            let Some(name) = self.location_as(*i, vm, locations) else { continue };
            let site = self.storage.site(Some(&name))?;
            if site.is_replicated() {
                let name = site.name().unwrap_or_default();
                return Err(Error::conflict(format!("Disk {} goes to {name}, which keeps it in several nodes, and there it cannot arrive while the machine runs. Restore the backup first and start the machine afterwards, or choose another location: it can move to {name} later without stopping", vm.number(*i))));
            }
        }
        Ok(())
    }

    fn is_replicated_location(&self, name: &str) -> bool {
        self.storage.site(Some(name)).is_ok_and(|s| s.is_replicated())
    }

    /// Creates the disks of a machine that will run from a backup, with nothing but where they
    /// are empty. In `dir` it leaves the note that says so.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn promise_disks(self: &Arc<Self>, dir: &Path, readers: Vec<Reader>, repo: Arc<Repo>, b: &Backup, vm: &mut Vm, locations: &[Option<String>], only: &[usize], files: &mut Vec<storage::NewFile>) -> anyhow::Result<()> {
        let count = readers.len();
        ensure!(vm.encrypted() != Some(true), "its disks are encrypted, and it cannot run from a backup yet: restore it without starting it, and start it once it is whole");
        ensure!(!only.is_empty() || count == vm.disks.len(), "the backup does not contain all the disks");
        let which: Vec<usize> = if only.is_empty() { (0..count).collect() } else { only.to_vec() };
        let mut zeros = vec![];
        let mut images = vec![];
        for (i, r) in readers.iter().enumerate().filter(|(i, _)| which.contains(i)) {
            ensure!(r.size == vm.disks[i].size_gib << 30, "disk {i} of the backup has an unexpected size");
            let new = self.create_as(dir, i, vm, locations).await?;
            images.push(self.drive(vm.number(i), new.path.clone()).await.map_err(|e| anyhow::anyhow!(e.message))?);
            files.push(new);
            zeros.push(r.zeros());
        }
        let (helper, address) = self.helper(dir, &images, true).await?;
        let (backup, created) = (b.id.clone(), b.created);
        let (b, own, whole) = (b.clone(), dir.to_path_buf(), only.is_empty());
        let written = blocking(move || {
            for (n, zeros) in zeros.into_iter().enumerate() {
                let mut c = nbd::Client::connect(&address, &format!("disk{n}"))?;
                for (mut at, end) in zeros {
                    while at < end {
                        let len = (end - at).min(PIECE);
                        c.zero(at, len as u32)?;
                        at += len;
                    }
                }
                c.flush()?;
            }
            if whole { own_state(&repo, &b, &own) } else { Ok(()) }
        })
        .await;
        let closed = helper.close().await;
        written?;
        closed?;
        for i in &images {
            self.set_mark(&i.path, true).await?;
        }
        let note = Note { backup, created, since: now(), left: which, whole: vec![], spoiled: vec![], waiting: false, answered: 0, tag: crate::auth::random_hex(16)?, port: None, site: None, shared: None, there: None };
        write_atomic(&dir.join(JOURNAL), &serde_json::to_vec(&note)?)?;
        // Until here they kept what they read from being cleaned.
        drop(readers);
        Ok(())
    }

    /// The same for disks that are in another platform. They are empty already.
    pub(super) async fn promise_far(&self, dir: &Path, there: There, disks: Vec<PathBuf>) -> anyhow::Result<()> {
        let mut left = vec![];
        for (i, d) in disks.iter().enumerate() {
            self.set_mark(d, true).await?;
            left.push(i);
        }
        ensure!(left.len() == there.disks.len(), "it does not have all the disks");
        let note = Note { backup: String::new(), created: now(), since: now(), left, whole: vec![], spoiled: vec![], waiting: false, answered: 0, tag: crate::auth::random_hex(16)?, port: None, site: None, shared: None, there: Some(there) };
        write_atomic(&dir.join(JOURNAL), &serde_json::to_vec(&note)?)
    }

    /// With a session for what reads its disks in another platform, which is not written anywhere.
    pub(super) async fn go_on_from(self: &Arc<Self>, e: &Arc<Entry>, there: There, session: &str) -> Result<()> {
        let _op = self.turn_of(e).await?;
        let Some(a) = e.arriving().filter(|a| a.note.there.as_ref().is_some_and(|t| t.broken.is_none())) else { return Err(Error::conflict("Its disks are not arriving any more")) };
        let note = Note { there: Some(there), ..a.note };
        let left = note.left.clone();
        self.save_note(e, note.clone())?;
        *a.live.session.lock().unwrap() = Some(session.into());
        // The next one takes it. The machine does not notice so short a change.
        let dir = self.vm_dir(e.vm().id);
        blocking(move || { Self::end_feed(&dir, &note); Ok(()) }).await?;
        a.live.needs_session.store(false, Ordering::Relaxed);
        a.live.copying.lock().unwrap().another_reader(&left);
        Ok(self.attend_arrival(e).await?)
    }

    pub(super) fn uses_session(&self, session: &str) -> bool {
        self.entries().iter().filter_map(|e| e.arriving()).any(|a| a.live.session.lock().unwrap().as_deref() == Some(session))
    }

    /// Asks whether what a disk came from is still as it was, now that all of it is here. True once it is known that it is.
    async fn is_still_the_same(&self, dir: &Path, live: &Live, i: usize, said: &State) -> bool {
        let question = {
            let mut all = live.checks.lock().unwrap();
            let next = now().max(all.values().max().map_or(0, |n| n + 1)).max(said.checked + 1);
            *all.entry(i).or_insert(next)
        };
        if said.checked >= question {
            return true;
        }
        let file = dir.join(CHECK);
        let last = live.checks.lock().unwrap().values().max().copied().unwrap_or(question);
        if let Err(err) = blocking(move || write_atomic(&file, last.to_string().as_bytes())).await {
            eprintln!("Warning: it could not be asked whether a disk is still as it was: {err:#}");
        }
        false
    }

    pub(super) async fn set_mark(&self, disk: &Path, on: bool) -> anyhow::Result<()> {
        let mut args: Vec<std::ffi::OsString> = ["rebase", "-u", "-f", "qcow2", "-b", if on { MARK } else { "" }].map(Into::into).into();
        if on {
            args.extend(["-F", "raw"].map(Into::into));
        }
        args.push(disk.into());
        let changed = async {
            let held = storage::hear(disk, false).await?;
            qemu::img(&self.tools, args).await?;
            storage::kept(held, disk).await
        };
        changed.await.map_err(|e: Error| anyhow::anyhow!(e.message))
    }

    /// Creates a machine that runs from a backup, and starts it unless told otherwise. If it is to be
    /// isolated, without network until somebody connects it.
    pub async fn run_backup(self: &Arc<Self>, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>, start: bool, isolated: bool) -> Result<u32> {
        Ok(self.run_as(backup, id, new_address, locations, start, isolated, false).await?.0)
    }

    /// `modest`: see `clone_as`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_as(self: &Arc<Self>, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>, start: bool, isolated: bool, modest: bool) -> Result<(u32, bool)> {
        if start {
            door::running_new()?;
        }
        if let Some(id) = id {
            self.pick_id(Some(id))?;
        }
        let mut dropped = false;
        let id = self.arrive_from(None, backup, id, new_address, locations, |vm, _| {
            dropped = modest && vm.settings.drop_favours();
            if isolated {
                Self::isolate(vm);
            }
            // It is another machine, and it has to start now: nobody has accepted them for it.
            vm.settings.folders = None;
            Ok(())
        }).await?;
        if start {
            self.start(id).await.map_err(|e| Error { message: format!("The machine was created with number {id}, but it did not start: {}", e.message), ..e })?;
        }
        Ok((id, dropped))
    }

    /// Without starting it. `change` prepares the machine and may leave something in its folder
    /// before it exists.
    pub(super) async fn arrive_from(self: &Arc<Self>, site: Option<&str>, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>, change: impl FnOnce(&mut Vm, &Path) -> Result<()>) -> Result<u32> {
        let (repo, b, readers) = self.open_backup_of(site, backup).await?;
        crate::tasks::about(&b.meta.label);
        let mut vm = self.machine_in(&b, new_address)?;
        let dir = self.building()?;
        change(&mut vm, &dir.0)?;
        let locations = match site {
            // In a disaster it is not refused: it can be moved there later, without stopping.
            Some(_) => (0..vm.disks.len()).map(|i| self.location_as(i, &vm, &locations).filter(|l| !self.is_replicated_location(l))).collect(),
            None => locations,
        };
        storage::check_choice(&locations, vm.disks.len())?;
        self.require_arrival(&vm, &locations, &(0..vm.disks.len()).collect::<Vec<_>>())?;
        let mut files = vec![];
        self.promise_disks(&dir.0, readers, repo, &b, &mut vm, &locations, &[], &mut files).await?;
        if let Some(s) = site {
            let mut note = read(&dir.0).context("nothing is arriving")?.note;
            note.site = Some(s.into());
            write_atomic(&dir.0.join(JOURNAL), &serde_json::to_vec(&note)?)?;
        }
        // One that is isolated is only to be looked at.
        let had = had::in_backup(&b.meta.config).filter(|_| vm.isolated.is_none());
        self.adopt_restored(&dir.0, vm, id, &b.meta.config, had).await
    }

    pub(super) async fn open_backup(self: &Arc<Self>, backup: String) -> anyhow::Result<(Arc<Repo>, Backup, Vec<Reader>)> {
        self.open_backup_of(None, backup).await
    }

    /// The disks, open: while they are, nothing of the repository is cleaned.
    async fn open_backup_of(self: &Arc<Self>, site: Option<&str>, backup: String) -> anyhow::Result<(Arc<Repo>, Backup, Vec<Reader>)> {
        let v = self.vault_of(site).map_err(|e| anyhow::anyhow!(e.message))?;
        blocking(move || {
            let repo = v.get()?;
            let b = repo.get(&backup)?;
            let readers = b.disks.iter().filter(|d| is_disk(&d.name)).map(|d| Reader::open(&repo, &b, &d.name)).collect::<anyhow::Result<_>>()?;
            Ok((repo, b, readers))
        })
        .await
    }

    /// Before the machine has its disks in place: from then on nobody deletes the backup.
    pub(super) async fn enter_backup(self: &Arc<Self>, id: u32, dir: &Path) -> anyhow::Result<()> {
        let Some(a) = read(dir).filter(|a| a.note.shared.is_none() && a.note.there.is_none()) else { return Ok(()) };
        let user = self.user_of(id);
        let v = self.vault_of(a.note.site.as_deref()).map_err(|e| anyhow::anyhow!(e.message))?;
        blocking(move || v.get()?.enter(&a.note.backup, &user)).await
    }

    fn save_note(&self, e: &Entry, note: Note) -> anyhow::Result<()> {
        write_atomic(&self.vm_dir(e.vm().id).join(JOURNAL), &serde_json::to_vec(&note)?)?;
        if let Some(a) = e.arriving.write().unwrap().as_mut() {
            a.note = note;
        }
        Ok(())
    }

    // ---- What the drive says ----

    /// From now on for ever, also if it cannot be written down yet.
    fn spoil(&self, e: &Entry, note: &mut Note, i: usize, why: &anyhow::Error) {
        eprintln!("The drive of disk {i} of machine {} gave an error while the disk was arriving: {why:#}", e.vm().id);
        if !note.spoiled.contains(&i) {
            note.spoiled.push(i);
        }
        let Some(a) = e.arriving.write().unwrap().as_mut().map(|a| { a.note = note.clone(); a.clone() }) else { return };
        a.live.unsaid.store(self.save_note(e, note.clone()).is_err(), Ordering::Relaxed);
    }

    /// The drive of a disk that is being filled gave an error: what had already arrived may be missing, although its tables say that it is there.
    pub(super) fn spoil_failed(&self, e: &Entry, errors: &crate::qmp::Errors) {
        let vm = e.vm();
        self.spoil_those(e, |i| errors.get(&qemu::disk_name(&vm, i)).is_some_and(|r| r.other));
    }

    pub(super) fn spoil_those(&self, e: &Entry, which: impl Fn(usize) -> bool) {
        // One that shares and is not being separated has only what its machine wrote.
        let Some(mut note) = e.arriving().map(|a| a.note).filter(|n| n.shared.as_ref().is_none_or(|s| s.separate)) else { return };
        for i in note.left.clone() {
            if !note.spoiled.contains(&i) && which(i) {
                self.spoil(e, &mut note, i, &anyhow::anyhow!("the machine was paused by it"));
            }
        }
    }

    /// Whether it is paused, and if so whether what it is read from is why. That is written down for the next server.
    async fn still_waits(&self, e: &Entry) -> anyhow::Result<Option<bool>> {
        let plain = |e: Error| anyhow::anyhow!(e.message);
        if e.qmp("query-status", None).await.map_err(plain)?["status"] != "io-error" {
            return Ok(None);
        }
        let ours = e.stopped_by().await.map_err(plain)?.0;
        self.save_waiting(e, ours)?;
        Ok(Some(ours))
    }

    /// From then on, more errors than those are of the next time that it pauses.
    fn save_answered(&self, e: &Entry, answered: u64) -> anyhow::Result<()> {
        match e.arriving() {
            Some(a) if a.note.answered < answered => self.save_note(e, Note { answered, ..a.note }),
            _ => Ok(()),
        }
    }

    fn save_waiting(&self, e: &Entry, waiting: bool) -> anyhow::Result<()> {
        match e.arriving() {
            Some(a) if a.note.waiting != waiting => self.save_note(e, Note { waiting, ..a.note }),
            _ => Ok(()),
        }
    }

    /// Opens the ones that are not open yet. A replicated one is not a file: what its store says reaches QEMU, and `flush` asks for it.
    async fn watch(&self, e: &Entry, a: &Arriving) -> anyhow::Result<()> {
        for i in &a.note.left {
            if !a.live.watched.lock().unwrap().contains_key(i) {
                let path = self.disk_file(&e.vm(), *i).map_err(|e| anyhow::anyhow!(e.message))?;
                if storage::is_replicated(&path) {
                    continue;
                }
                let file = blocking(move || Ok(std::fs::File::open(path)?)).await?;
                a.live.watched.lock().unwrap().insert(*i, Arc::new(file));
            }
        }
        Ok(())
    }

    /// Waits for the drive with what we have open, and notes the ones that had an error since then.
    async fn ask_drives(&self, e: &Entry, a: &Arriving, note: &mut Note, only: Option<usize>) {
        let files: Vec<_> = a.live.watched.lock().unwrap().iter().filter(|(i, _)| only.is_none_or(|o| o == **i) && !note.whole.contains(i)).map(|(i, f)| (*i, f.clone())).collect();
        for (i, file) in files {
            if let Err(err) = blocking(move || Ok(file.sync_all()?)).await {
                self.spoil(e, note, i, &err);
            }
        }
    }

    /// Makes QEMU write out what it has of a disk. Asked through NBD because its own order for that says nothing when it fails.
    async fn flush(&self, q: &mut Asked<'_>, dir: &Path, node: &str) -> anyhow::Result<std::result::Result<(), anyhow::Error>> {
        #[cfg(test)]
        if tests::fails(dir) {
            return Ok(Err(anyhow::anyhow!("error of the test")));
        }
        // One that was left halfway.
        q.unshare().await?;
        let address = backup::share_address(dir)?;
        let done = async {
            for (cmd, args) in backup::share_commands(&address, &[node.to_string()], false) {
                q.ask(cmd, Some(args)).await?;
            }
            blocking(move || {
                let mut c = nbd::Client::connect(&address, "disk0")?;
                Ok(match c.flush() {
                    // The answer did not arrive: it is asked again.
                    Err(e) if e.is::<std::io::Error>() => return Err(e),
                    said => said,
                })
            })
            .await
        }
        .await;
        q.unshare().await?;
        done
    }

    // ---- The process that reads the backup ----

    /// Whether it is there and answers. Its trouble is another matter.
    async fn attended(&self, dir: &Path, note: &Note) -> bool {
        if let Some(s) = &note.shared {
            return s.all_answer(dir, &note.left).await;
        }
        let (at, export) = (note.address(dir), note.left.first().map(|i| note.export(*i)));
        // The system accepts connections for a process that hangs: only an answer counts.
        let ask = blocking(move || export.map_or_else(|| at.reach(), |e| nbd::Client::connect(&at, &e).map(drop)));
        tokio::time::timeout(SILENT, ask).await.is_ok_and(|r| r.is_ok())
    }

    fn feed_state(dir: &Path) -> Option<State> {
        serde_json::from_slice(&std::fs::read(dir.join(STATE)).ok()?).ok()
    }

    fn end_feed(dir: &Path, note: &Note) {
        if let Some(pid) = std::fs::read_to_string(dir.join(PID)).ok().and_then(|t| t.trim().parse().ok()) {
            let tag = note.tag.clone();
            backup::end_stray(Pid::from_u32(pid), "oxhive-vm", move |a| a.contains(&tag));
        }
        for f in [PID, SOCKET, STATE, ASKED, CHECK, "arrive.log"] {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }

    /// Runs it, or leaves the one there is. It goes on without us, like the machine it serves.
    async fn attend_arrival(self: &Arc<Self>, e: &Entry) -> anyhow::Result<()> {
        let id = e.vm().id;
        let dir = self.vm_dir(id);
        let mut note = e.arriving().context("nothing is arriving")?.note;
        if let Some(s) = &note.shared {
            return self.give_base(&dir, s, &note.left).await;
        }
        if self.attended(&dir, &note).await {
            return Ok(());
        }
        if dir.join(PID).exists() {
            eprintln!("What reads the disks of machine {id} ended, or did not answer, and is started again");
            if let Some(a) = e.arriving() {
                a.live.copying.lock().unwrap().another_reader(&a.note.left);
            }
        }
        { let (dir, note) = (dir.clone(), note.clone()); blocking(move || { Self::end_feed(&dir, &note); Ok(()) }).await?; }
        // The new one counts from nothing.
        if note.answered != 0 {
            note.answered = 0;
            self.save_note(e, note.clone())?;
        }
        let mut feed = Feed { state: dir.join(STATE), note: dir.join(JOURNAL), socket: cfg!(unix).then(|| dir.join(SOCKET)), port: note.port, repos: vec![], from: vec![], exports: vec![], far: None };
        let mut told = None;
        if let Some(there) = &note.there {
            let vm = e.vm();
            feed.far = Some(note.left.iter().filter_map(|i| Some(FarExport { name: note.export(*i), disk: *i, size: vm.disks.get(*i)?.size_gib << 30 })).collect());
            let session = e.arriving().and_then(|a| a.live.session.lock().unwrap().clone()).unwrap_or_default();
            told = Some(serde_json::to_string(&Told { there: there.clone(), session })? + "\n");
        } else {
            let v = self.vault_of(note.site.as_deref()).map_err(|e| anyhow::anyhow!(e.message))?;
            feed.repos = v.repos().to_vec();
            feed.from = vec![Source { dir: v.dir.clone(), key: v.key_file().cloned(), backup: note.backup.clone() }];
            if note.site.is_none() {
                feed.from.extend(self.copy_of(note.backup.clone()).await);
            }
            feed.exports = note.left.iter().map(|i| (note.export(*i), format!("disk-{i}"))).collect();
        }
        let mut cmd = Command::new(files::own_program()?);
        let log = std::fs::File::create(dir.join("arrive.log"))?;
        cmd.arg("feed").arg(serde_json::to_string(&feed)?).stdin(if told.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::null()).stderr(log);
        qemu::detach(&mut cmd);
        let mut child = cmd.spawn().context("could not run what reads the disks")?;
        if let (Some(told), Some(mut to)) = (told, child.stdin.take()) {
            tokio::io::AsyncWriteExt::write_all(&mut to, told.as_bytes()).await?;
        }
        std::fs::write(dir.join(PID), child.id().unwrap_or(0).to_string())?;
        let until = Instant::now() + READY;
        loop {
            if child.try_wait()?.is_some() {
                let text = std::fs::read_to_string(dir.join("arrive.log")).unwrap_or_default();
                anyhow::bail!("{}", text.trim().lines().last().unwrap_or("it stopped").trim_start_matches("Error: "));
            }
            if let Some(s) = Self::feed_state(&dir) {
                if s.port != note.port {
                    note.port = s.port;
                    self.save_note(e, note.clone())?;
                }
                if self.attended(&dir, &note).await {
                    break;
                }
            }
            if Instant::now() > until {
                let _ = child.kill().await;
                anyhow::bail!("{} does not answer", note.there.as_ref().map_or("the backup", |t| &t.host));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::spawn(async move { child.wait().await });
        Ok(())
    }

    /// The same backup in the second copy, for what is damaged or missing in the first.
    async fn copy_of(self: &Arc<Self>, backup: String) -> Option<Source> {
        let (first, second) = (self.first.clone(), self.second_place()?);
        let found = blocking(move || {
            let origin = first.get()?.list()?.0.into_iter().find(|l| l.backup.id == backup).context("not there")?.origin;
            let copy = second.get()?.list()?.0.into_iter().find(|l| l.origin == origin).context("not copied")?;
            Ok(Source { dir: second.dir.clone(), key: second.key_file().cloned(), backup: copy.backup.id })
        });
        tokio::time::timeout(Duration::from_secs(3), found).await.ok()?.ok()
    }

    // ---- Starting and following it ----

    /// With `op` held, before the machine starts: what is behind its disks is ready, or a reason.
    pub(super) async fn ready_arrival(self: &Arc<Self>, e: &Arc<Entry>) -> Result<Vec<Option<Value>>> {
        let vm = e.vm();
        let mut behind = vec![None; vm.disks.len()];
        let Some(a) = e.arriving() else { return Ok(behind) };
        self.close_helper(&a).await;
        let mut note = a.note.clone();
        // The QEMU before this one took what it was told with it.
        self.ask_drives(e, &a, &mut note, None).await;
        for i in note.left.clone() {
            let path = self.disk_file(&vm, i)?;
            // Nobody looks inside a replicated one here. Taking away a mark that is not there changes nothing.
            let has = if storage::is_replicated(&path) { note.whole.contains(&i) } else { marked(&path)? };
            if note.whole.contains(&i) {
                if has {
                    self.set_mark(&path, false).await?;
                }
                note.left.retain(|l| *l != i);
            } else if !has {
                // Nobody has checked that it has everything, so it does not count as whole.
                self.set_mark(&path, true).await?;
            }
        }
        self.save_note(e, note)?;
        if !self.settle_arrival(e).await? {
            let far = e.far_from().map(|t| format!("The disks of this machine are still in {}, and they", t.host));
            let from = if let Some(far) = &far { far } else if e.shared_with().is_some() { "This copy shares its disks with the machine that it was made from, and they" } else { "The machine is still running from its backup, which" };
            self.attend_arrival(e).await.map_err(|err| Error::conflict(format!("{from} cannot be read now: {err:#}")))?;
        }
        if let Some(a) = e.arriving() {
            for i in &a.note.left {
                behind[*i] = Some(a.note.behind(&self.vm_dir(vm.id), *i));
            }
        }
        Ok(behind)
    }

    async fn close_helper(&self, a: &Arriving) {
        if let Some(h) = a.live.helper.lock().await.take()
            && let Err(e) = h.close().await
        {
            eprintln!("Warning: {e:#}");
        }
    }

    /// If nothing is left, forgets that it came from a backup. True if so.
    async fn settle_arrival(self: &Arc<Self>, e: &Entry) -> Result<bool> {
        let Some(a) = e.arriving() else { return Ok(true) };
        if !a.note.left.is_empty() {
            return Ok(false);
        }
        self.end_arrival(e).await
    }

    /// Stops everything about it, without touching the disks. Only when they are whole or are
    /// going to be deleted or set aside.
    pub(super) async fn end_arrival(self: &Arc<Self>, e: &Entry) -> Result<bool> {
        let Some(a) = e.arriving() else { return Ok(true) };
        let id = e.vm().id;
        let dir = self.vm_dir(id);
        self.close_helper(&a).await;
        if a.note.there.is_some() {
            // Without the note it ends by itself, once it has given back there what it was lent.
            std::fs::remove_file(dir.join(JOURNAL)).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
            let until = Instant::now() + Duration::from_secs(6);
            while Instant::now() < until && self.attended(&dir, &a.note).await {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        if a.note.shared.is_none() {
            let (dir, note) = (dir.clone(), a.note.clone());
            blocking(move || { Self::end_feed(&dir, &note); Ok(()) }).await?;
        }
        if let Err(err) = std::fs::remove_file(dir.join(JOURNAL))
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err.into());
        }
        storage::sync_folder(&dir.join(JOURNAL))?;
        *e.arriving.write().unwrap() = None;
        if let Some(s) = a.note.shared {
            let this = self.clone();
            // It waits for the turn of the original, and whoever is here has the one of the copy.
            tokio::spawn(async move {
                if let Err(err) = this.let_go_base(s.original, &s.snapshot).await {
                    eprintln!("Warning: what the copies shared of machine {} is not deleted yet: {}", s.original, err.message);
                }
            });
            return Ok(true);
        }
        if let Some(there) = a.note.there {
            let session = a.live.session.lock().unwrap().take();
            if let Some(s) = session.filter(|s| !self.uses_session(s) && !self.origins.have(s)) {
                tokio::spawn(async move { origin::sign_out(&there, &s).await });
            }
            return Ok(true);
        }
        let user = self.user_of(id);
        // Without the repository, `sweep_arrivals` does it later.
        let left = match self.vault_of(a.note.site.as_deref()) {
            Ok(v) => blocking(move || v.get()?.leave(&a.note.backup, &user)).await,
            Err(e) => Err(anyhow::anyhow!(e.message)),
        };
        if let Err(err) = left {
            eprintln!("Backup of machine {id} could not be released yet: {err:#}");
        }
        Ok(true)
    }

    /// Whether the file itself has everything, seen from outside QEMU and with nothing left to write.
    async fn has_everything(&self, disk: &Path) -> anyhow::Result<bool> {
        #[derive(Deserialize)]
        struct Area {
            present: bool,
        }
        let file = storage::file_of(disk, None);
        let image = format!("json:{}", json!({ "driver": "qcow2", "backing": null, "file": file }));
        // A confined qemu-img is only given a connection that is told as options.
        let alone = qemu::image_alone(disk);
        let image = if storage::is_replicated(disk) { vec!["--image-opts", &alone] } else { vec![&image[..]] };
        let (mut some, mut missing) = (false, false);
        let args = ["map", "-U", "--output=json"].into_iter().chain(image);
        qemu::map(&self.tools, args, |a: Area| (some, missing) = (true, missing || !a.present)).await?;
        if !some || missing {
            return Ok(false);
        }
        // Its store keeps what QEMU flushed, which was before this.
        if storage::is_replicated(disk) {
            return Ok(true);
        }
        let disk = disk.to_path_buf();
        // The data was written before what was just read, so this reaches it too.
        blocking(move || Ok(std::fs::OpenOptions::new().write(true).open(disk)?.sync_all()?)).await?;
        Ok(true)
    }

    /// One look at a machine that is arriving: starts what is missing, takes note of what ended.
    pub(super) async fn tend(self: &Arc<Self>, e: &Arc<Entry>) -> anyhow::Result<()> {
        // Whoever holds it is starting or changing the machine: the next time.
        let Ok(_op) = e.op.try_lock() else { return Ok(()) };
        if e.require_unused().is_err() {
            return Ok(());
        }
        // A cut just before the end: there is nothing to read any more, so it does not need the backup.
        if self.settle_arrival(e).await.map_err(|e| anyhow::anyhow!(e.message))? {
            return Ok(());
        }
        let Some(a) = e.arriving() else { return Ok(()) };
        let (vm, live) = (e.vm(), a.live.clone());
        let dir = self.vm_dir(vm.id);
        if live.unsaid.load(Ordering::Relaxed) {
            self.save_note(e, a.note.clone())?;
            live.unsaid.store(false, Ordering::Relaxed);
        }
        self.watch(e, &a).await?;
        let running = e.runtime().is_some();
        let sharing = a.note.shared.as_ref().is_some_and(|s| !s.separate);
        if sharing && !running {
            return Ok(());
        }
        // Nobody writes to it until it has been looked at.
        if !running && e.failed.lock().unwrap().is_some() {
            return Ok(());
        }
        if !running && live.helper.lock().await.is_none() {
            // It is also what finishes what a cut left halfway.
            let behind = self.ready_arrival(e).await.map_err(|e| anyhow::anyhow!(e.message))?;
            let Some(a) = e.arriving() else { return Ok(()) };
            let helper = self.open_arriving(&dir, &vm, &a.note, &behind).await?;
            *live.helper.lock().await = Some(helper);
        } else if !self.attended(&dir, &a.note).await {
            live.gone.lock().unwrap().left();
            live.ends.fetch_add(1, Ordering::Relaxed);
            if let Err(err) = self.attend_arrival(e).await {
                if running {
                    self.still_waits(e).await?;
                }
                return Err(err);
            }
            live.gone.lock().unwrap().is_back();
        } else {
            live.gone.lock().unwrap().is_back();
            live.ends.store(0, Ordering::Relaxed);
        }
        let Some(a) = e.arriving() else { return Ok(()) };
        let state = match &a.note.shared {
            // Nobody counts for those that share: there is nothing to ask.
            Some(_) => State { asked: Some(u64::MAX), ..Default::default() },
            None => Self::feed_state(&dir).context("what reads its disks does not say how it is")?,
        };
        live.needs_session.store(state.needs_session, Ordering::Relaxed);
        if let (Some(why), Some(there)) = (&state.broken, a.note.there.clone().filter(|t| t.broken.is_none())) {
            eprintln!("The disks of machine {} will not arrive: {why}", vm.id);
            let now = e.arriving().map_or_else(|| a.note.clone(), |a| a.note);
            self.save_note(e, Note { there: Some(There { broken: Some(why.clone()), ..there }), ..now })?;
        }
        let (well, said) = (state.trouble.is_none(), state.clone());
        let ends = live.ends.load(Ordering::Relaxed);
        *live.trouble.lock().unwrap() = state.trouble.or_else(|| (ends >= TOO_MANY).then(|| format!("what reads it has stopped or hung {ends} times in a row, and is started again each time")));
        if running {
            match self.still_waits(e).await? {
                None => {
                    live.explained.store(false, Ordering::Relaxed);
                    live.unheard.store(false, Ordering::Relaxed);
                    self.save_waiting(e, false)?;
                    // Of the looks before this one: only then is it sure that it was not paused by them.
                    let heard = live.copying.lock().unwrap().heard(&a.note.left);
                    self.save_answered(e, heard)?;
                }
                Some(true) if well => {
                    // The drive may have failed too, while nobody could tell.
                    if live.explained.load(Ordering::Relaxed) || live.unheard.load(Ordering::Relaxed) {
                        let mut note = e.arriving().map_or_else(|| a.note.clone(), |a| a.note);
                        self.ask_drives(e, &a, &mut note, None).await;
                        if e.stopped_by().await.map_err(|e| anyhow::anyhow!(e.message))?.1.is_some() {
                            return Ok(());
                        }
                    }
                    // Before it goes on: from then on it would be of another error.
                    self.save_waiting(e, false)?;
                    live.explained.store(false, Ordering::Relaxed);
                    live.unheard.store(false, Ordering::Relaxed);
                    live.gone.lock().unwrap().resumed();
                    // It may ask again before the new one is within its reach, and pause again.
                    e.qmp("cont", None).await.map_err(|e| anyhow::anyhow!(e.message))?;
                }
                Some(true) => {}
                // It does not go on, and nothing more is written to that drive. One that is full does not lose anything.
                Some(false) if e.failed_drive().await.map_err(|e| anyhow::anyhow!(e.message))?.is_some() => return Ok(()),
                Some(false) => {}
            }
        }
        let Some(a) = e.arriving() else { return Ok(()) };
        let mut helper = live.helper.lock().await;
        let mut q = Asked { e, helper: if running { None } else { helper.as_mut() } };
        if sharing {
            if let Some(i) = a.note.spoiled.first() {
                *live.trouble.lock().unwrap() = Some(spoiled(vm.number(*i), a.note.shared.is_some()));
            }
            return Ok(());
        }
        let jobs = q.ask("query-block-jobs", None).await?;
        let full = a.note.left.iter().any(|i| progress(&jobs, *i).is_some_and(|p| p.full));
        live.full.store(full, Ordering::Relaxed);
        if full {
            live.trouble.lock().unwrap().get_or_insert_with(|| "there is no space left for them where the disks of this machine are".into());
        }
        let mut note = a.note.clone();
        let (mut done, mut again) = (0, vec![]);
        for i in a.note.left.clone() {
            if note.spoiled.contains(&i) {
                continue;
            }
            let device = if running { qemu::disk_name(&vm, i) } else { format!("image{i}") };
            match progress(&jobs, i) {
                Some(p) => {
                    done += p.done;
                    if !p.failed && !p.paused {
                        let gone = live.gone.lock().unwrap().explains();
                        live.copying.lock().unwrap().goes_on(i, &said, p.done, gone);
                    }
                    if p.pending {
                        if a.note.there.is_some() && !note.whole.contains(&i) && !(well && self.is_still_the_same(&dir, &live, i, &said).await) {
                            continue;
                        }
                        let from = if running { e.block_devices(vm.disks.len()).await.map_err(|e| anyhow::anyhow!(e.message))?.swap_remove(i).node } else { device.clone() };
                        if let Err(err) = self.flush(&mut q, &dir, &from).await? {
                            self.spoil(e, &mut note, i, &err);
                        }
                        self.ask_drives(e, &a, &mut note, Some(i)).await;
                        if note.spoiled.contains(&i) {
                            continue;
                        }
                        if !note.whole.contains(&i) && self.has_everything(&self.disk_file(&vm, i).map_err(|e| anyhow::anyhow!(e.message))?).await? {
                            note.whole.push(i);
                            self.save_note(e, note.clone())?;
                        }
                        if note.whole.contains(&i) {
                            q.ask("job-finalize", Some(json!({ "id": job(i) }))).await?;
                        }
                    } else if (p.failed || p.paused && live.copying.lock().unwrap().unexplained.contains_key(&i)) && !p.full {
                        // If it went on, what the drive lost of what had arrived before would be taken for good.
                        let gone = live.gone.lock().unwrap().explains();
                        let drive = live.copying.lock().unwrap().is_drive(i, &said, gone);
                        // Whatever the reader says, the drive may have failed too.
                        self.ask_drives(e, &a, &mut note, Some(i)).await;
                        if note.spoiled.contains(&i) {
                            continue;
                        }
                        match drive {
                            Some(true) => self.spoil(e, &mut note, i, &anyhow::anyhow!("the copy of what it lacks was stopped by it, after {} errors of what it is read from, {} of them from before", said.failures, live.copying.lock().unwrap().went.get(&i).map_or(0, |w| w.known))),
                            Some(false) if well => again.push((i, p.done)),
                            _ => {}
                        }
                    } else if p.failed && well {
                        live.copying.lock().unwrap().resumed(i, &said, p.done);
                        q.ask("block-job-resume", Some(json!({ "device": job(i) }))).await?;
                    } else if p.paused && well {
                        live.copying.lock().unwrap().resumed(i, &said, p.done);
                        // Going on with the machine forgets the error, but leaves the job stopped. If it
                        // only stopped for a moment by itself, this is refused.
                        let _ = q.ask("block-job-resume", Some(json!({ "device": job(i) }))).await;
                    }
                }
                // The node behind can only be removed once nobody uses it.
                None if note.whole.contains(&i) => {
                    q.ask("blockdev-del", Some(json!({ "node-name": node(i) }))).await?;
                    // QEMU does not say whether the drive refused it when the mark was taken away. Once this note goes nobody would try again.
                    let file = live.watched.lock().unwrap().get(&i).cloned();
                    let kept = match file {
                        Some(file) => blocking(move || Ok(file.sync_all()?)).await,
                        None => {
                            let of = if running { e.block_devices(vm.disks.len()).await.map_err(|e| anyhow::anyhow!(e.message))?.swap_remove(i).node } else { device.clone() };
                            self.flush(&mut q, &dir, &of).await?
                        }
                    };
                    if let Err(err) = kept {
                        note.whole.retain(|w| *w != i);
                        self.spoil(e, &mut note, i, &err);
                        continue;
                    }
                    note.left.retain(|l| *l != i);
                    live.watched.lock().unwrap().remove(&i);
                    self.save_note(e, note.clone())?;
                }
                None => {
                    q.ask("block-stream", Some(json!({ "device": device, "job-id": job(i), "on-error": "stop", "auto-finalize": false }))).await?;
                }
            }
        }
        let question = live.copying.lock().unwrap().question();
        if let Some(n) = question {
            // If there is no room for it, it is written the next time.
            let file = dir.join(ASKED);
            match blocking(move || write_atomic(&file, n.to_string().as_bytes())).await {
                Ok(()) => live.copying.lock().unwrap().written = n,
                Err(err) => eprintln!("Warning: what reads the disks of machine {} could not be asked about an error: {err:#}", vm.id),
            }
        }
        for (i, done) in again {
            live.copying.lock().unwrap().resumed(i, &said, done);
            q.ask("block-job-resume", Some(json!({ "device": job(i) }))).await?;
        }
        live.done.store(done, Ordering::Relaxed);
        drop(helper);
        if let Some(i) = note.spoiled.first() {
            *live.trouble.lock().unwrap() = Some(spoiled(vm.number(*i), a.note.shared.is_some()));
        }
        self.settle_arrival(e).await.map_err(|e| anyhow::anyhow!(e.message))?;
        Ok(())
    }

    /// Without a machine: a QEMU that only copies.
    async fn open_arriving(&self, dir: &Path, vm: &Vm, note: &Note, behind: &[Option<Value>]) -> anyhow::Result<Helper> {
        let disks = note.left.iter().map(|i| self.disk_file(vm, *i)).collect::<Result<Vec<_>>>().map_err(|e| anyhow::anyhow!(e.message))?;
        let within = reach::images(&self.tools.templates, disks, true).await?;
        let mut h = self.launch_helper(dir, &within, |qmp| ["-machine", "none", "-accel", qemu::TRANSLATES, "-nodefaults", "-display", "none", "-qmp", &qemu::qmp_option(qmp)].map(String::from).to_vec()).await?;
        for i in &note.left {
            let path = self.disk_file(vm, *i).map_err(|e| anyhow::anyhow!(e.message))?;
            h.exec("blockdev-add", behind[*i].clone()).await?;
            let file = storage::file_of(&path, None);
            h.exec("blockdev-add", Some(json!({ "driver": "qcow2", "node-name": format!("image{i}"), "file": file, "backing": node(*i) }))).await?;
        }
        Ok(h)
    }

    /// The machines that run go on without us; the copies of those that are off wait for the next server.
    pub(super) async fn leave_arrivals(&self) {
        for e in self.entries() {
            if let Some(a) = e.arriving() {
                self.close_helper(&a).await;
                // The next server does not have them open yet.
                self.ask_drives(&e, &a, &mut a.note.clone(), None).await;
            }
        }
    }

    /// The disks of a copy are filled with what they share, and then it needs nobody.
    pub async fn separate(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_unused()?;
        let a = e.arriving().filter(|a| a.note.shared.is_some()).ok_or_else(|| Error::conflict("This machine does not share its disks with another"))?;
        let (mut note, dir) = (a.note, self.vm_dir(id));
        let s = note.shared.as_mut().context("nothing is shared")?;
        if s.separate {
            return Ok(());
        }
        let vm = e.vm();
        if let Some(i) = note.spoiled.first() {
            return Err(Error::conflict(format!("It cannot have disks of its own: {}", spoiled(vm.number(*i), true))));
        }
        let files = note.left.iter().map(|i| Ok((*i, self.disk_file(&vm, *i)?))).collect::<Result<Vec<_>>>()?;
        self.require_room_to_separate(s, &files).await?;
        s.separate = true;
        self.save_note(&e, note)?;
        storage::sync_folder(&dir.join(JOURNAL))?;
        Ok(())
    }

    pub async fn follow_arrivals(self: Arc<Self>) {
        let mut swept = false;
        let mut n = 0u32;
        loop {
            // They wait for turns that others may keep for long, and nobody waits for them.
            if n.is_multiple_of(30) && self.weighing.clone().try_lock_owned().is_ok() {
                let this = self.clone();
                tokio::spawn(async move {
                    let Ok(_one) = this.weighing.clone().try_lock_owned() else { return };
                    this.sweep_bases().await;
                    this.weigh_bases().await;
                });
            }
            self.follow_apart();
            if !swept {
                swept = self.sweep_arrivals().await.is_ok();
            }
            futures_util::future::join_all(self.entries().into_iter().filter(|e| e.arriving().is_some()).map(async |e| {
                if let Err(err) = self.tend(&e).await
                    && let Some(a) = e.arriving()
                {
                    let mut t = a.live.trouble.lock().unwrap();
                    let why = format!("{err:#}");
                    if t.as_ref() != Some(&why) {
                        eprintln!("The disks of machine {} do not arrive: {why}", e.vm().id);
                        *t = Some(why);
                    }
                }
            }))
            .await;
            n = n.wrapping_add(1);
            tokio::time::sleep(EACH).await;
        }
    }

    /// Releases the backups that were held for machines that no longer need them.
    pub(super) async fn sweep_arrivals(self: &Arc<Self>) -> anyhow::Result<()> {
        self.sweep_in(self.first.clone()).await?;
        for k in self.received()?.list()? {
            // One that nobody opened has nothing of ours.
            if let Ok(v) = self.vault_of(Some(&k.bucket)) {
                self.sweep_in(v).await?;
            }
        }
        Ok(())
    }

    async fn sweep_in(self: &Arc<Self>, v: Arc<Vault>) -> anyhow::Result<()> {
        let mine = format!("({})", self.storage.server_id());
        let this = self.clone();
        blocking(move || {
            let r = v.get()?;
            for l in r.list()?.0 {
                for user in l.guard.users.keys().filter(|u| u.ends_with(&mine)) {
                    let id = user.split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
                    let needed = || this.is_halfway(id) || this.entry(id).ok().is_some_and(|e| e.arriving().is_some_and(|a| a.note.backup == l.backup.id));
                    // One that is being created now is not in the list of machines yet.
                    let _creating = this.create.blocking_lock();
                    if !needed() {
                        r.leave(&l.backup.id, user)?;
                    }
                }
            }
            Ok(())
        })
        .await
    }
}

/// The QEMU of the machine, or the one that copies while it is off.
struct Asked<'a> {
    e: &'a Entry,
    helper: Option<&'a mut Helper>,
}

impl Asked<'_> {
    async fn ask(&mut self, cmd: &str, args: Option<Value>) -> anyhow::Result<Value> {
        match &mut self.helper {
            Some(h) => h.exec(cmd, args).await,
            None => self.e.qmp(cmd, args).await.map_err(|e| anyhow::anyhow!(e.message)),
        }
    }

    /// Until nothing is shared: the next one uses the same names.
    async fn unshare(&mut self) -> anyhow::Result<()> {
        let _ = self.ask("nbd-server-stop", None).await;
        for _ in 0..500 {
            if self.ask("query-block-exports", None).await?.as_array().is_none_or(Vec::is_empty) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        anyhow::bail!("QEMU does not stop sharing a disk")
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    /// Different in each MiB, so that a piece out of place is noticed.
    async fn pattern(lab: &Lab, disk: usize, mib: usize, seed: usize) {
        for at in 0..mib {
            lab.guest(disk, &format!("write -P {} {at}M 1M", (at * 7 + seed) % 250 + 1)).await;
        }
    }

    /// Machine 100, off, with its contents and its backup.
    async fn made(mib: usize) -> (Lab, String) {
        made_with(mib, None).await
    }

    /// With `system`, its first disk starts with that code.
    async fn made_with(mib: usize, system: Option<&[u8]>) -> (Lab, String) {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        pattern(&lab, 0, mib, 1).await;
        if let Some(code) = system {
            let mut sector = code.to_vec();
            sector.resize(510, 0);
            sector.extend([0x55, 0xaa]);
            // Byte by byte: QEMU is confined, and could not read it from a file.
            lab.guest(0, "write -P 0 0 512").await;
            for (at, byte) in sector.iter().enumerate().filter(|(_, b)| **b != 0) {
                lab.guest(0, &format!("write -P {byte} {at} 1")).await;
            }
        }
        pattern(&lab, 1, 3, 90).await;
        lab.guest(1, "write -P 5 900M 1M").await;
        lab.0.stop(100).await.unwrap();
        lab.0.backup(100, false).await.unwrap();
        let id = lab.newest().await["id"].as_str().unwrap().to_string();
        (lab, id)
    }

    async fn tend(m: &Arc<Manager>, id: u32) {
        tended(m, &m.entry(id).unwrap()).await;
    }

    /// With many at once on the same computer QEMU may not answer in time. The server looks again later, and so does this.
    async fn tended(m: &Arc<Manager>, e: &Arc<Entry>) {
        if let Err(err) = m.tend(e).await {
            assert!(format!("{err:#}").contains("did not answer"), "{err:#}");
        }
    }

    async fn arrived(m: &Arc<Manager>, id: u32) {
        let until = Instant::now() + Duration::from_secs(120);
        let e = m.entry(id).unwrap();
        while e.arriving().is_some() {
            assert!(Instant::now() < until, "{:?}", e.arriving_view());
            tended(m, &e).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn status(m: &Arc<Manager>, id: u32) -> String {
        // With many at once on the same computer it may take longer than somebody who looks at a page would wait.
        let e = m.entry(id).unwrap();
        let mut said = e.qmp("query-status", None).await;
        for _ in 0..6 {
            if !said.as_ref().is_err_and(|e| e.message.contains("did not answer")) {
                break;
            }
            said = e.qmp("query-status", None).await;
        }
        let said = said.unwrap();
        said["status"].as_str().unwrap().into()
    }

    /// Of the disk of a running machine, without waiting for the answer: with an error QEMU holds it.
    async fn reads(m: &Arc<Manager>, id: u32, disk: usize, value: usize, at: usize) -> bool {
        let line = format!("qemu-io disk{disk} \"read -P {value} {at}M 1M\"");
        let log = m.vm_dir(id).join("qemu.log");
        let before = std::fs::read_to_string(&log).unwrap().len();
        let e = m.entry(id).unwrap();
        let said = e.qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap();
        let text = std::fs::read_to_string(&log).unwrap()[before..].to_string();
        assert!(!text.contains("verification failed"), "wrong data: {text}");
        let good = text.contains("read 1048576");
        if !good {
            let feed = Manager::feed_state(&m.vm_dir(id)).map(|s| (s.trouble, s.failures));
            let runs = feed_pid(m, id).map(is_running);
            let (now, disks) = (status(m, id).await, e.arriving().map(|a| (a.note.left, a.note.whole)));
            println!("{line} did not read: it said {said} and wrote {text:?}; the machine is {now}, disks left and whole {disks:?}; who reads the backup runs {runs:?}, trouble and failures {feed:?}");
        }
        good
    }

    /// Somebody asks for something long and leaves. What QEMU answers to that is for nobody.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_answer_to_somebody_who_left_is_not_for_the_next_one() {
        let (lab, _) = made(1).await;
        let m = lab.0.clone();
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        // This order never ends if it finds the firmware reading the disk (QEMU 8.2.2).
        e.qmp("stop", None).await.unwrap();
        for _ in 0..3 {
            let long = e.qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk0 \"sleep 700\"" })));
            assert!(tokio::time::timeout(Duration::from_millis(200), long).await.is_err(), "it was still at it");
            assert_eq!(status(&m, 100).await, "paused");
            assert!(e.qmp("query-name", None).await.unwrap().get("status").is_none());
            assert!(reads(&m, 100, 0, 2, 0).await);
        }
        lab.end().await;
    }

    static FAILS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    /// Whether the drive of this machine gives an error now, once.
    pub(super) fn fails(dir: &Path) -> bool {
        FAILS.lock().unwrap().remove(dir)
    }

    /// The next flush of one of its disks fails, and the ones after it do not.
    pub fn fail_once(dir: &Path) {
        assert!(FAILS.lock().unwrap().insert(dir.into()));
    }

    /// QEMU says the same of a drive that fails and of a reader that is not there.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_error_of_its_drive_is_told_from_one_of_its_reader() {
        use crate::qmp::{Errors, Reasons};
        let (lab, b) = made(8).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], false, false).await.unwrap();
        let e = m.entry(id).unwrap();
        let (vm, live) = (e.vm(), e.arriving().unwrap().live);
        let blocks = json!([{ "device": qemu::disk_name(&vm, 0), "io-status": "failed" }, { "device": qemu::disk_name(&vm, 1), "io-status": "ok" }]);
        let (none, reader, other) = (Reasons::default(), Reasons { reader: true, ..Default::default() }, Reasons { other: true, ..Default::default() });
        let ours = |r: Reasons| e.waits_for_its_reader(&blocks, &Errors::from([(qemu::disk_name(&vm, 0), r)]));
        let fresh = || {
            *live.gone.lock().unwrap() = Gone::default();
            live.explained.store(false, Ordering::Relaxed);
        };
        assert!(ours(reader) && !ours(other) && !ours(none), "in doubt it is not");
        assert!(!ours(Reasons { reader: true, other: true, full: false }) && !ours(Reasons { full: true, ..none }));
        // Not there for a moment is not enough for QEMU to give up, so it is the drive.
        live.gone.lock().unwrap().left();
        assert!(!ours(other));
        let long_ago = Instant::now().checked_sub(LONG).expect("the computer has just started");
        live.gone.lock().unwrap().since = Some(long_ago);
        assert!(ours(none) && ours(other));
        // It is back, and a while later the machine is still paused by the same.
        *live.gone.lock().unwrap() = Gone::default();
        assert!(ours(other));
        fresh();
        assert!(!ours(other));
        live.gone.lock().unwrap().since = Some(long_ago);
        live.gone.lock().unwrap().is_back();
        assert!(ours(other), "QEMU has not found it again yet");
        fresh();
        // The next server did not hear why, but it was written down.
        m.save_waiting(&e, true).unwrap();
        let a = read(&m.vm_dir(id)).unwrap();
        assert!(a.note.waiting && a.live.gone.lock().unwrap().before);
        assert!(ours(none) && !ours(other));
        m.save_waiting(&e, false).unwrap();

        // The drive: what had arrived may be missing, so it is never whole. Before it is used again it is looked at.
        m.note_failed(&e, &storage::Fault { text: String::new(), failed: true, unknown: false, away: false, disks: vec![vm.number(0)], moved: vec![] });
        m.spoil_failed(&e, &Errors::from([(qemu::disk_name(&vm, 0), other)]));
        assert_eq!(read(&m.vm_dir(id)).unwrap().note.spoiled, [0]);
        live.gone.lock().unwrap().since = Some(long_ago);
        assert!(!ours(none) && !ours(other), "a drive that already failed has no excuse");
        tend(&m, id).await;
        assert!(live.helper.lock().await.is_none(), "nobody writes to it before");
        m.start(id).await.unwrap();
        assert_eq!(super::super::failed::read(&m.vm_dir(id)), None, "its tables are well, although it is not whole");
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        lab.end().await;
    }

    /// The machine reads what is still in the backup while its own drive fails: it is not resumed, although it is arriving.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_fails_while_it_arrives_is_not_taken_for_the_backup() {
        let (mut lab, b) = made_with(200, Some(&READS_ALWAYS)).await;
        lab.0.disconnect().await;
        lab.0 = Lab::open_as(&lab.1, "tcg".into(), |_| {});
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let e = m.entry(id).unwrap();
        guest_goes_on_reading(&m, id, 3).await;
        e.qmp("stop", None).await.unwrap();
        let device = e.block_devices(1).await.unwrap().remove(0);
        e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "bad", "image": device.node, "inject-error": [{ "event": "none", "iotype": "read", "errno": 5 }] }))).await.unwrap();
        e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "bad" }))).await.unwrap();
        e.qmp("cont", None).await.unwrap();
        let until = Instant::now() + Duration::from_secs(60);
        while status(&m, id).await != "io-error" {
            assert!(Instant::now() < until, "it does not fail");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        for _ in 0..5 {
            m.refresh(&e).await;
            tend(&m, id).await;
        }
        assert_eq!(status(&m, id).await, "io-error", "it is not resumed");
        let said = e.problem.lock().unwrap().as_ref().unwrap().text.clone();
        assert!(said.contains("returned an error") && said.contains("by force"), "{said}");
        assert!(read(&m.vm_dir(id)).unwrap().note.spoiled == [0] && super::super::failed::read(&m.vm_dir(id)).is_some());
        // As it says. It goes on from its backup.
        m.stop(id).await.unwrap();
        m.start(id).await.unwrap();
        guest_goes_on_reading(&m, id, 3).await;
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        lab.end().await;
    }

    /// The drive says yes from the second time on, although it did not keep what it was given.
    #[tokio::test(flavor = "multi_thread")]
    async fn after_one_error_of_the_drive_it_is_never_whole() {
        for start in [true, false] {
            let (mut lab, b) = made(8).await;
            let mut m = lab.0.clone();
            let id = m.run_backup(b.clone(), None, false, vec![], start, false).await.unwrap();
            let dir = m.vm_dir(id);
            fail_once(&dir);
            let until = Instant::now() + Duration::from_secs(60);
            while read(&dir).unwrap().note.spoiled.is_empty() {
                assert!(Instant::now() < until);
                tend(&m, id).await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let which = read(&dir).unwrap().note.spoiled[0];
            while read(&dir).unwrap().note.left != [which] {
                assert!(Instant::now() < until, "the other one does not arrive");
                tend(&m, id).await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // Whatever is started again, and however many times it is looked at.
            for again in 0..3 {
                for _ in 0..5 {
                    tend(&m, id).await;
                }
                let e = m.entry(id).unwrap();
                let (note, view) = (e.arriving().expect("it stays").note, e.arriving_view().unwrap());
                assert!(note.left == [which] && !note.whole.contains(&which) && note.spoiled == [which], "{again}: {view} {}", serde_json::to_string(&note).unwrap());
                assert!(view["spoiled"] == true && view["trouble"].as_str().unwrap().contains("make the machine again"), "{view}");
                assert!(marked(&m.disk_file(&e.vm(), which).unwrap()).unwrap());
                assert!(m.delete_backup(Place::First, b.clone()).await.map(|_| ()).unwrap_err().message.contains("in use by"));
                if again == 0 {
                    m.disconnect().await;
                    m = Lab::open(&lab.1);
                    m.adopt().await;
                } else if e.runtime().is_some() {
                    m.stop(id).await.unwrap();
                } else {
                    m.start(id).await.unwrap();
                }
            }
            if m.entry(id).unwrap().runtime().is_some() {
                m.stop(id).await.unwrap();
            }
            m.delete(id).await.unwrap();
            m.delete_backup(Place::First, b).await.unwrap();
            lab.0 = m;
            lab.end().await;
        }
    }

    fn feed_pid(m: &Manager, id: u32) -> Option<u32> {
        std::fs::read_to_string(m.vm_dir(id).join(PID)).ok()?.trim().parse().ok()
    }

    pub fn kill(pid: u32) {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        let p = sys.process(Pid::from_u32(pid)).expect("it is running");
        p.kill();
        p.wait();
    }

    fn is_running(pid: u32) -> bool {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        sys.process(Pid::from_u32(pid)).is_some_and(crate::process::runs)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_runs_at_once_and_ends_up_like_any_other() {
        let (lab, b) = made(64).await;
        let m = lab.0.clone();
        let start = Instant::now();
        let id = m.run_backup(b.clone(), None, false, vec![], true, false).await.unwrap();
        println!("running after {:?}", start.elapsed());
        assert_eq!((id, status(&m, id).await.as_str()), (101, "running"));
        let v = m.entry(id).unwrap().arriving_view().unwrap();
        assert_eq!((&v["trouble"], &v["done"]), (&Value::Null, &json!(0)));
        assert!(reads(&m, id, 0, 211 + 1, 30).await && reads(&m, id, 1, 5, 900).await);
        assert!(reads(&m, id, 0, 0, 700).await, "what was empty is empty");

        // Nobody takes its disks for whole ones, nor deletes what it runs from.
        let refused = |r: Result<()>| r.unwrap_err().message;
        assert!(refused(m.backup(id, false).await.map(|_| ())).contains("arriving"));
        assert!(refused(m.snapshot_create(id, "x").await.map(|_| ())).contains("arriving"));
        assert!(refused(m.delete_backup(Place::First, b.clone()).await.map(|_| ())).contains("in use by machine 101"));
        assert!(m.drives(&m.entry(id).unwrap().vm()).await.is_err());

        // What the guest writes meanwhile is newer than what arrives.
        m.entry(id).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk0 \"write -P 222 10M 2M\"" }))).await.unwrap();
        tend(&m, id).await;
        arrived(&m, id).await;
        assert!(reads(&m, id, 0, 222, 11).await && reads(&m, id, 0, 85 + 1, 12).await);
        assert_eq!(status(&m, id).await, "running");
        m.stop(id).await.unwrap();
        m.start(100).await.unwrap();
        lab.guest(0, "write -P 222 10M 2M").await;
        m.stop(100).await.unwrap();
        lab.same_disks(100, id).await;
        let dir = m.vm_dir(id);
        assert!([JOURNAL, STATE, SOCKET, PID].iter().all(|f| !dir.join(f).exists()));
        m.delete_backup(Place::First, b).await.unwrap();
        m.start(id).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cut_at_the_very_end_does_not_need_the_backup_again() {
        let (lab, b) = made(8).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let (e, dir) = (m.entry(id).unwrap(), m.vm_dir(id));
        let mut note = e.arriving().unwrap().note;
        arrived(&m, id).await;
        // As it is between the last disk and forgetting it: the process has ended, its files are there.
        note.left.clear();
        std::fs::write(dir.join(JOURNAL), serde_json::to_vec(&note).unwrap()).unwrap();
        std::fs::write(dir.join(PID), "4194304").unwrap();
        *e.arriving.write().unwrap() = read(&dir);
        assert!(e.arriving().is_some());
        std::fs::rename(lab.1.join("backups"), lab.1.join("away")).unwrap();
        tend(&m, id).await;
        assert!(e.arriving().is_none() && [JOURNAL, STATE, SOCKET, PID].iter().all(|f| !dir.join(f).exists()));
        assert_eq!(status(&m, id).await, "running");
        std::fs::rename(lab.1.join("away"), lab.1.join("backups")).unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_machine_waits_for_a_repository_that_leaves() {
        let (lab, b) = made(40).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
        std::fs::rename(&chunks, &away).unwrap();
        // Through the device of the guest it would pause; from here, at least there are no zeros.
        assert!(!reads(&m, id, 0, 0, 35).await, "an error, not zeros");
        let e = m.entry(id).unwrap();
        let until = Instant::now() + Duration::from_secs(60);
        while e.arriving_view().unwrap()["trouble"].is_null() {
            assert!(Instant::now() < until);
            tend(&m, id).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(e.arriving_problem().unwrap().contains("goes on by itself"));
        let marked = |i: usize| marked(&m.disk_file(&e.vm(), i).unwrap()).unwrap();
        assert!(marked(0), "it is not whole");
        std::fs::rename(&away, &chunks).unwrap();
        arrived(&m, id).await;
        assert!(!marked(0) && !marked(1));
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    /// With each tick of the clock it reads the next sector of its disk. If it is ever told that it
    /// could not, it stops for good.
    #[cfg(target_os = "linux")]
    #[rustfmt::skip]
    pub const READS_ALWAYS: [u8; 41] = [
        0x31, 0xc0,             //       xor ax, ax
        0x8e, 0xd8,             //       mov ds, ax
        0xfb,                   //       sti
        0xbe, 0x19, 0x7c,       //       mov si, request
        0xb4, 0x42,             // next: mov ah, 0x42
        0xcd, 0x13,             //       int 0x13
        0x72, 0x07,             //       jc end
        0xff, 0x06, 0x21, 0x7c, //       inc word [request + 8]
        0xf4,                   //       hlt
        0xeb, 0xf3,             //       jmp next
        0xfa,                   // end:  cli
        0xf4,                   //       hlt
        0xeb, 0xfc,             //       jmp end
        // request: 1 sector to 0x7e00, and which one
        16, 0, 1, 0, 0x00, 0x7e, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    /// How many times the guest has read its first disk, and how many it was told that it could not.
    #[cfg(target_os = "linux")]
    pub async fn guest_reads(m: &Arc<Manager>, id: u32) -> (u64, u64) {
        let all = m.entry(id).unwrap().qmp("query-blockstats", None).await.unwrap();
        let s = &all.as_array().unwrap().iter().find(|d| d["device"] == "disk0").unwrap()["stats"];
        (s["rd_operations"].as_u64().unwrap(), s["failed_rd_operations"].as_u64().unwrap())
    }

    /// Until the guest itself has read `more` times from now on.
    #[cfg(target_os = "linux")]
    pub async fn guest_goes_on_reading(m: &Arc<Manager>, id: u32, more: u64) {
        let (from, start) = (guest_reads(m, id).await.0, Instant::now());
        loop {
            let now = guest_reads(m, id).await;
            if now.0 >= from + more {
                return;
            }
            if start.elapsed() > Duration::from_secs(60) {
                let log = std::fs::read_to_string(m.vm_dir(id).join("qemu.log")).unwrap_or_default();
                panic!("the guest does not read its disk: {}, from {from} to {now:?} reads and failures\n{log}", status(m, id).await);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confined_machine_outlives_what_reads_its_backup() {
        async fn again(lab: &mut Lab) -> Arc<Manager> {
            lab.0.disconnect().await;
            // Translated: with KVM inside another machine, some processors leave this guest stuck at its start.
            lab.0 = Lab::open_as(&lab.1, "tcg".into(), |t| t.confine = crate::confine::Mode::Required);
            lab.0.adopt().await;
            lab.0.clone()
        }
        let (mut lab, b) = made_with(200, Some(&READS_ALWAYS)).await;
        let mut m = again(&mut lab).await;
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let rt = m.entry(id).unwrap().runtime().unwrap();
        assert_eq!(rt.confinement.unwrap().level, crate::confine::Level::Full);
        assert!(reads(&m, id, 0, 212, 30).await);

        // Not a reset to make it read: in the first instants of the firmware that can leave it stuck.
        guest_goes_on_reading(&m, id, 3).await;

        // It ends, and there cannot be another.
        let (repo, away) = (lab.1.join("backups"), lab.1.join("away"));
        std::fs::rename(&repo, &away).unwrap();
        kill(feed_pid(&m, id).unwrap());
        let following = tokio::spawn(m.clone().follow_arrivals());
        let start = Instant::now();
        while status(&m, id).await != "io-error" {
            assert!(start.elapsed() < Duration::from_secs(90), "it does not pause: {}, {:?} reads and failures", status(&m, id).await, guest_reads(&m, id).await);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("paused after {:?}", start.elapsed());
        assert!(start.elapsed() > Duration::from_secs(15), "it waits before it gives up");
        let e = m.entry(id).unwrap();
        m.refresh(&e).await;
        let said = e.problem.lock().unwrap().as_ref().unwrap().text.clone();
        println!("{said}");
        assert!(said.contains("still running from its backup, which cannot be read now") && said.contains("goes on by itself"), "{said}");

        // By now QEMU has just looked for it in vain, and does not look again for up to 16 s. The guest
        // goes on before that, asks and pauses again, so it is there for good only when it stays.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        std::fs::rename(&away, &repo).unwrap();
        let mut since = Instant::now();
        while since.elapsed() < EACH * 2 {
            assert!(start.elapsed() < Duration::from_secs(150), "it does not go on");
            if status(&m, id).await != "running" {
                since = Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // All it had was a wait.
        guest_goes_on_reading(&m, id, 3).await;
        assert_eq!(guest_reads(&m, id).await.1, 0, "the guest was told that it could not read");
        following.abort();
        let _ = following.await;
        assert!(reads(&m, id, 0, (190 * 7 + 1) % 250 + 1, 190).await);

        // The next server, and once more.
        m = again(&mut lab).await;
        if let Some(pid) = feed_pid(&m, id) {
            if is_running(pid) {
                kill(pid);
            } else {
                // Only the server ends it, when nothing is left: the one before was stopped just then.
                let left = m.entry(id).unwrap().arriving().map(|a| a.note.left).unwrap_or_default();
                let log = std::fs::read_to_string(m.vm_dir(id).join("arrive.log")).unwrap_or_default();
                assert!(left.is_empty(), "it ended alone with {left:?} left: {log}");
                println!("it had just been ended");
            }
        }
        arrived(&m, id).await;
        assert_eq!((m.entry(id).unwrap().runtime().unwrap().pid, status(&m, id).await.as_str()), (rt.pid, "running"));
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    /// The machine reads its backup, which leaves, and QEMU pauses it while nobody hears why. Once it is back the machine goes on.
    #[cfg(target_os = "linux")]
    async fn paused_unheard(server_ends: bool, late: bool) {
        // With each tick 128 KiB further, so that it soon needs something that nobody has read yet.
        let mut far = READS_ALWAYS;
        assert_eq!(far[14..18], [0xff, 0x06, 0x21, 0x7c]);
        far[14..18].copy_from_slice(&[0xfe, 0x06, 0x22, 0x7c]); // inc byte [request + 9]
        let (mut lab, b) = made_with(200, Some(&far)).await;
        lab.0.disconnect().await;
        lab.0 = Lab::open_as(&lab.1, "tcg".into(), |_| {});
        let mut m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        guest_goes_on_reading(&m, id, 3).await;
        let (dir, qemu) = (m.vm_dir(id), m.entry(id).unwrap().runtime().unwrap().pid);
        assert_eq!(Manager::feed_state(&dir).unwrap().failures, 0);
        if late {
            copies_asleep(&m, id, true).await;
        }
        let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
        std::fs::rename(&chunks, &away).unwrap();
        // SAFETY: only signals, to a process that this test began.
        let signal = |s| assert_eq!(unsafe { libc::kill(qemu as i32, s) }, 0);
        if late {
            // Its guest is waiting for it by now. It is counted, and looked at for a while, before QEMU knows of it.
            tokio::time::sleep(Duration::from_secs(5)).await;
            relay(&dir, libc::SIGSTOP);
            while Manager::feed_state(&dir).unwrap().failures == 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            for _ in 0..8 {
                tend(&m, id).await;
                assert_eq!(status(&m, id).await, "running");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            m.disconnect().await;
            relay(&dir, libc::SIGCONT);
        } else if server_ends {
            m.disconnect().await;
        } else {
            // Its guest is waiting for the backup by now. QEMU does not answer us either, as when it waits for its disks to pause.
            tokio::time::sleep(Duration::from_secs(5)).await;
            signal(libc::SIGSTOP);
            assert!(m.entry(id).unwrap().qmp("query-status", None).await.unwrap_err().message.contains("did not answer"));
        }
        let until = Instant::now() + Duration::from_secs(60);
        while Manager::feed_state(&dir).unwrap().failures == 0 {
            assert!(Instant::now() < until, "nobody asked for anything");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if server_ends {
            tokio::time::sleep(Duration::from_secs(3)).await;
            lab.0 = Lab::open_as(&lab.1, "tcg".into(), |_| {});
            m = lab.0.clone();
            m.adopt().await;
        } else {
            signal(libc::SIGCONT);
        }
        let e = m.entry(id).unwrap();
        while status(&m, id).await != "io-error" {
            assert!(Instant::now() < until, "it is not paused");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for _ in 0..3 {
            m.refresh(&e).await;
            let said = e.problem.lock().unwrap().as_ref().unwrap().text.clone();
            assert!(said.contains("cannot be read now") && said.contains("goes on by itself"), "{said}");
            tend(&m, id).await;
        }
        assert!(e.failed.lock().unwrap().is_none(), "no drive failed");
        std::fs::rename(&away, &chunks).unwrap();
        while status(&m, id).await != "running" {
            assert!(Instant::now() < until + Duration::from_secs(60), "it does not go on");
            tend(&m, id).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        guest_goes_on_reading(&m, id, 3).await;
        if late {
            copies_asleep(&m, id, false).await;
        }
        // What it had answered before says nothing of the next time, once more has arrived.
        let (mut note, mut failures) = (e.arriving().unwrap().note, 0);
        while note.answered == 0 || note.answered != failures {
            assert!(Instant::now() < until + Duration::from_secs(90), "{} of {failures} are known", note.answered);
            tend(&m, id).await;
            let (Some(a), Some(s)) = (e.arriving(), Manager::feed_state(&dir)) else { break };
            (note, failures) = (a.note, s.failures);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(note.spoiled.is_empty() && note.answered > 0, "{note:?} of {failures}");
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        lab.end().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_heard_why_it_paused_although_qemu_was_slow_to_answer() {
        paused_unheard(false, false).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_pauses_while_there_is_no_server_goes_on_with_the_next_one() {
        paused_unheard(true, false).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_hears_late_of_an_error_already_counted_goes_on_too() {
        paused_unheard(true, true).await;
    }

    /// Off, what copies the disks is confined too.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_copy_of_one_that_is_off_goes_on_too() {
        let (mut lab, b) = made(200).await;
        lab.0.disconnect().await;
        lab.0 = Lab::open_with(&lab.1, |t| t.confine = crate::confine::Mode::Required);
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], false, false).await.unwrap();
        tend(&m, id).await;
        kill(feed_pid(&m, id).unwrap());
        arrived(&m, id).await;
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_says_that_what_reads_the_backup_does_not_last() {
        let (lab, b) = made(200).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], false, false).await.unwrap();
        let e = m.entry(id).unwrap();
        tend(&m, id).await;
        for n in 1..=TOO_MANY {
            assert_eq!(e.arriving_view().unwrap()["trouble"], Value::Null);
            kill(feed_pid(&m, id).unwrap());
            tend(&m, id).await;
            assert_eq!(e.arriving().unwrap().live.ends.load(Ordering::Relaxed), n);
        }
        let said = e.arriving_view().unwrap()["trouble"].clone();
        assert!(said.as_str().unwrap().contains("3 times in a row"), "{said}");
        arrived(&m, id).await;
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_hangs_is_replaced() {
        let (lab, b) = made(40).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let hung = feed_pid(&m, id).unwrap();
        assert!(std::process::Command::new("kill").args(["-STOP", &hung.to_string()]).status().unwrap().success());
        let start = Instant::now();
        tend(&m, id).await;
        println!("replaced after {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(AWAY.into()) && feed_pid(&m, id) != Some(hung));
        arrived(&m, id).await;
        assert_eq!(status(&m, id).await, "running");
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    /// Kills whoever reads the backup, QEMU, and the server, at many moments.
    #[tokio::test(flavor = "multi_thread")]
    async fn dying_at_any_moment_leaves_no_disk_with_holes() {
        let (lab, b) = made(200).await;
        let mut m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let mut deaths = 0;
        for turn in 0.. {
            let e = m.entry(id).unwrap();
            for _ in 0..turn % 5 + 1 {
                if e.arriving().is_some() {
                    m.tend(&e).await.unwrap();
                }
            }
            if e.arriving().is_none() {
                break;
            }
            deaths += 1;
            match turn % 4 {
                0 => {
                    if let Some(rt) = e.runtime() {
                        kill(rt.pid);
                        m.clear_runtime(&e, rt.pid);
                    }
                }
                1 => feed_pid(&m, id).into_iter().for_each(kill),
                2 => {
                    // Off, the disks go on arriving.
                    m.disconnect().await;
                    m = Lab::open(&lab.1);
                    m.adopt().await;
                }
                _ => {
                    if e.runtime().is_none() {
                        m.start(id).await.unwrap();
                    }
                }
            }
        }
        println!("{deaths} deaths");
        assert!(deaths > 3);
        if m.entry(id).unwrap().runtime().is_some() {
            m.stop(id).await.unwrap();
        }
        lab.same_disks(100, id).await;
        assert!(m.repo(|r| Ok(r.list()?.0[0].guard.users.is_empty())).await.unwrap());
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_disks_of_one_that_is_off_arrive_too() {
        let (lab, b) = made(40).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], false, false).await.unwrap();
        arrived(&m, id).await;
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_copy_goes_on_after_the_machine_was_paused() {
        let (lab, b) = made(40).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
        std::fs::rename(&chunks, &away).unwrap();
        tend(&m, id).await;
        let e = m.entry(id).unwrap();
        // QEMU may not answer while a read is being tried.
        let until = Instant::now() + Duration::from_secs(120);
        while !e.qmp("query-block-jobs", None).await.is_ok_and(|j| (0..2).all(|i| progress(&j, i).is_some_and(|p| p.failed))) {
            assert!(Instant::now() < until, "the copy does not fail");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        e.qmp("stop", None).await.unwrap();
        e.qmp("cont", None).await.unwrap();
        let jobs = e.qmp("query-block-jobs", None).await.unwrap();
        assert!(jobs[0]["status"] == "paused" && jobs[0]["io-status"] == "ok", "{jobs}");
        std::fs::rename(&away, &chunks).unwrap();
        arrived(&m, id).await;
        assert_eq!(status(&m, id).await, "running");
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[test]
    fn a_copy_that_stops_without_a_word_of_the_reader_was_stopped_by_the_drive() {
        let said = |failures, asked| State { failures, asked, ..Default::default() };
        let old = |c: &mut Copying, i, by| c.unexplained.get_mut(&i).unwrap().0 = Instant::now().checked_sub(by).expect("the computer has just started");
        let mut c = Copying::default();
        assert!(c.is_drive(0, &said(2, Some(0)), false) == Some(false) && c.is_drive(0, &said(0, Some(0)), true) == Some(false));
        assert_eq!(c.question(), None);
        c.resumed(0, &said(0, Some(0)), 5);
        // It is asked, and waited for however long it takes. This one was late, and it was the reader.
        assert_eq!(c.is_drive(0, &said(0, Some(0)), false), None);
        let first = c.question().unwrap();
        old(&mut c, 0, LATE * 100);
        assert_eq!(c.is_drive(0, &said(0, Some(0)), false), None, "a loaded node is not a bad drive");
        assert_eq!(c.is_drive(0, &said(1, Some(first)), false), Some(false));
        c.written = first;
        c.resumed(0, &said(1, Some(first)), 5);
        c.resumed(1, &said(1, Some(first)), 5);
        // Each one has its own question, although the reader has just answered another.
        assert_eq!(c.is_drive(0, &said(1, Some(first)), false), None);
        let second = c.question().unwrap();
        assert!(second > first);
        c.written = second;
        assert_eq!(c.is_drive(1, &said(1, Some(second)), false), None);
        assert!(c.question().unwrap() > second);
        assert_eq!(c.is_drive(0, &said(1, Some(second)), false), Some(true));
        assert_eq!(c.is_drive(1, &said(1, Some(second)), false), None);
        assert_eq!(c.is_drive(1, &said(1, Some(second + 1)), false), Some(true));
        assert!(c.unexplained.is_empty());
        // One of an earlier version cannot be asked.
        let mut c = Copying::default();
        assert_eq!(c.is_drive(0, &said(0, None), false), None);
        old(&mut c, 0, LATE);
        assert_eq!(c.is_drive(0, &said(0, None), false), Some(true));
        // With disks that are shared there is nobody to ask.
        assert_eq!(Copying::default().is_drive(0, &said(0, Some(u64::MAX)), false), Some(true));
    }

    #[test]
    fn an_error_of_the_reader_counts_until_the_copy_has_gone_further() {
        let said = |failures, settled| State { failures, settled: Some(settled), asked: Some(u64::MAX), ..Default::default() };
        let mut c = Copying::default();
        c.goes_on(0, &said(0, 0), 5, false);
        // Counted already, and QEMU has not read it yet: it still seems to go on, for however many looks.
        for _ in 0..100 {
            c.goes_on(0, &said(1, 0), 5, false);
        }
        assert_eq!((c.is_drive(0, &said(1, 1), false), c.heard(&[0])), (Some(false), 0));
        c.resumed(0, &said(1, 1), 5);
        // The one of this look may be of the piece that it asks for now.
        c.goes_on(0, &said(2, 1), 6, false);
        assert_eq!((c.went[&0].known, c.heard(&[0])), (1, 1));
        c.goes_on(0, &said(2, 2), 7, false);
        assert_eq!((c.went[&0].known, c.heard(&[0])), (2, 1), "something was still to be answered together with it");
        assert_eq!(c.heard(&[0, 1]), 0, "each disk has a way of its own");
        assert_eq!(c.is_drive(0, &State { asked: Some(0), ..said(2, 2) }, false), None);
        assert_eq!(c.is_drive(0, &State { asked: Some(0), ..said(3, 2) }, false), Some(false));
        // A copy that begins again asks for what it had asked for before.
        c.resumed(0, &said(3, 3), 7);
        c.goes_on(0, &said(4, 4), 1, false);
        assert_eq!(c.went[&0].known, 3);

        // What the one before had stopped is not of the drive, whether that was seen before it left or not. Once it goes further, it counts again.
        c.another_reader(&[0, 1]);
        c.goes_on(0, &said(0, 0), 5, false);
        assert!(c.is_drive(0, &said(0, 0), false) == Some(false) && c.is_drive(1, &said(0, 0), false) == Some(false));
        c.goes_on(0, &said(0, 0), 6, false);
        assert_eq!(c.is_drive(0, &State { asked: Some(0), ..said(0, 0) }, false), None);
        // The same when nobody attended for a while.
        c.resumed(0, &said(0, 0), 6);
        c.goes_on(0, &said(0, 0), 6, true);
        c.goes_on(0, &said(0, 0), 6, false);
        assert_eq!(c.is_drive(0, &said(0, 0), false), Some(false));
        c.resumed(0, &said(0, 0), 6);
        assert_ne!(c.is_drive(0, &said(0, 0), false), Some(false), "a drive that fails is not resumed for ever");
    }

    /// Stops or lets go on what hands to QEMU what the disks of a machine are read from.
    #[cfg(target_os = "linux")]
    fn relay(dir: &Path, signal: i32) {
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always));
        let socket = dir.join(SOCKET);
        let ours: Vec<_> = sys.processes().values().filter(|p| p.thread_kind().is_none() && p.cmd().iter().any(|a| a == crate::confine::RELAY) && p.cmd().iter().any(|a| Path::new(a) == socket)).map(|p| p.pid().as_u32()).collect();
        assert!(!ours.is_empty(), "there is no relay of {}", socket.display());
        // SAFETY: only signals, to processes that this test began.
        ours.iter().for_each(|p| assert_eq!(unsafe { libc::kill(*p as i32, signal) }, 0));
    }

    /// Begins the copies as `tend` does, but asleep after their first piece, or wakes them. If one began while something is asked, QEMU
    /// would answer nobody until it had that.
    #[cfg(target_os = "linux")]
    async fn copies_asleep(m: &Arc<Manager>, id: u32, begin: bool) {
        let e = m.entry(id).unwrap();
        for i in e.arriving().unwrap().note.left {
            let (what, args) = if begin {
                ("block-stream", json!({ "device": qemu::disk_name(&e.vm(), i), "job-id": job(i), "on-error": "stop", "auto-finalize": false, "speed": 1 }))
            } else {
                ("block-job-set-speed", json!({ "device": job(i), "speed": 0 }))
            };
            e.qmp(what, Some(args)).await.unwrap();
        }
    }

    /// The reader has counted its error, and QEMU does not know of it until some looks later.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn an_error_of_the_reader_that_qemu_hears_late_is_not_of_the_drive() {
        // Its system reads what has arrived already. The firmware, that looks for one, makes QEMU wait for what it asked for.
        let (mut lab, b) = made_with(40, Some(&READS_ALWAYS)).await;
        lab.0.disconnect().await;
        lab.0 = Lab::open_as(&lab.1, "tcg".into(), |_| {});
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        guest_goes_on_reading(&m, id, 3).await;
        let (dir, e) = (m.vm_dir(id), m.entry(id).unwrap());
        copies_asleep(&m, id, true).await;
        tend(&m, id).await;
        let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
        std::fs::rename(&chunks, &away).unwrap();
        copies_asleep(&m, id, false).await;
        let failed = async || progress(&e.qmp("query-block-jobs", None).await.unwrap(), 0).unwrap().failed;
        let until = Instant::now() + Duration::from_secs(60);
        // It has been asked by now, and answers after 12 s.
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(Manager::feed_state(&dir).unwrap().failures, 0);
        relay(&dir, libc::SIGSTOP);
        while Manager::feed_state(&dir).unwrap().failures == 0 {
            assert!(Instant::now() < until, "nobody asked for anything");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for _ in 0..8 {
            tend(&m, id).await;
            assert!(!failed().await, "it was told already");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        relay(&dir, libc::SIGCONT);
        while !failed().await {
            assert!(Instant::now() < until, "the copy does not stop");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for _ in 0..5 {
            tend(&m, id).await;
            assert!(read(&dir).unwrap().note.spoiled.is_empty(), "its drive did not fail");
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        std::fs::rename(&away, &chunks).unwrap();
        arrived(&m, id).await;
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_stopped_by_the_drive_does_not_go_on() {
        let (lab, b) = made(40).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
        std::fs::rename(&chunks, &away).unwrap();
        tend(&m, id).await;
        let e = m.entry(id).unwrap();
        let failed = async || { let j = e.qmp("query-block-jobs", None).await; j.is_ok_and(|j| progress(&j, 0).is_some_and(|p| p.failed)) };
        let until = Instant::now() + Duration::from_secs(120);
        while !failed().await {
            assert!(Instant::now() < until, "the copy does not fail");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        std::fs::rename(&away, &chunks).unwrap();
        // As if the reader had said nothing: then it was the drive.
        let live = e.arriving().unwrap().live;
        while read(&m.vm_dir(id)).unwrap().note.spoiled.is_empty() {
            assert!(Instant::now() < until, "it is not noted");
            live.copying.lock().unwrap().went.insert(0, Went { known: u64::MAX, ..Default::default() });
            tend(&m, id).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        tend(&m, id).await;
        assert!(read(&m.vm_dir(id)).unwrap().note.spoiled.contains(&0) && failed().await, "it is not resumed");
        assert!(e.arriving_view().unwrap()["trouble"].as_str().unwrap().contains("gave an error"));
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        lab.end().await;
    }

    /// Its system asks for nothing, so the machine is not paused, and the one who reads next counts its errors from nothing. `seen`: whether
    /// anybody looked before the first one ended. `bad`: its drive failed too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_that_its_reader_stopped_goes_on_with_the_next_one() {
        for (seen, bad) in [(true, false), (false, false), (true, true), (false, true)] {
            let (lab, b) = made(40).await;
            let m = lab.0.clone();
            let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
            let (chunks, away) = (lab.1.join("backups/chunks"), lab.1.join("away"));
            std::fs::rename(&chunks, &away).unwrap();
            tend(&m, id).await;
            let e = m.entry(id).unwrap();
            let until = Instant::now() + Duration::from_secs(120);
            while !e.qmp("query-block-jobs", None).await.is_ok_and(|j| progress(&j, 0).is_some_and(|p| p.failed)) {
                assert!(Instant::now() < until, "the copy does not stop");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            for _ in 0..if seen { 5 } else { 0 } {
                tend(&m, id).await;
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            assert!(status(&m, id).await == "running" && e.arriving().unwrap().note.spoiled.is_empty());
            kill(feed_pid(&m, id).unwrap());
            std::fs::rename(&away, &chunks).unwrap();
            if bad {
                fail_once(&m.vm_dir(id));
                while e.arriving().unwrap().note.spoiled.is_empty() {
                    assert!(Instant::now() < until, "{seen}: what the drive said was not heard");
                    tend(&m, id).await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                assert!(e.arriving_view().unwrap()["trouble"].as_str().unwrap().contains("gave an error"));
            } else {
                while e.arriving().is_some() {
                    assert!(Instant::now() < until && e.arriving().is_none_or(|a| a.note.spoiled.is_empty()), "{seen}: {:?}", e.arriving_view());
                    tend(&m, id).await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            m.stop(id).await.unwrap();
            if !bad {
                lab.same_disks(100, id).await;
            }
            m.delete(id).await.unwrap();
            lab.end().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_was_not_checked_is_never_whole() {
        let (lab, b) = made(8).await;
        let m = lab.0.clone();
        let id = m.run_backup(b, None, false, vec![], false, false).await.unwrap();
        let disk = m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
        assert!(!m.has_everything(&disk).await.unwrap());
        // As if QEMU had taken the mark away and died before writing the rest.
        m.set_mark(&disk, false).await.unwrap();
        m.start(id).await.unwrap();
        assert!(marked(&disk).unwrap());
        arrived(&m, id).await;
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn over_the_same_machine_and_back() {
        let (lab, b) = made(8).await;
        let m = lab.0.clone();
        m.start(100).await.unwrap();
        lab.guest(0, "write -P 200 0 8M").await;
        m.stop(100).await.unwrap();
        m.put_back(b.clone(), vec![], true).await.unwrap();
        assert_eq!(status(&m, 100).await, "running");
        assert!(reads(&m, 100, 0, 2, 0).await);
        m.stop(100).await.unwrap();
        m.go_back(100).await.unwrap();
        assert!(m.entry(100).unwrap().arriving().is_none());
        m.start(100).await.unwrap();
        assert!(reads(&m, 100, 0, 200, 0).await);
        m.stop(100).await.unwrap();
        // Only one disk, and kept.
        m.put_back(b, vec![0], true).await.unwrap();
        arrived(&m, 100).await;
        m.keep_restored(100).await.unwrap();
        assert!(reads(&m, 100, 0, 2, 0).await && reads(&m, 100, 1, 5, 900).await);
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deleting_the_machine_releases_the_backup() {
        let (lab, b) = made(8).await;
        let m = lab.0.clone();
        let id = m.run_backup(b.clone(), None, false, vec![], true, false).await.unwrap();
        let pid = feed_pid(&m, id).unwrap();
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        assert!(sys.process(Pid::from_u32(pid)).is_none_or(|p| p.status() == sysinfo::ProcessStatus::Zombie));
        m.delete_backup(Place::First, b).await.unwrap();
    }

    /// `OXHIVE_TEST_SMALL` is an empty folder in a file system of about 60 MiB.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a small file system"]
    async fn a_full_drive_makes_it_wait() {
        let small = PathBuf::from(std::env::var_os("OXHIVE_TEST_SMALL").expect("OXHIVE_TEST_SMALL"));
        let (lab, b) = made(48).await;
        let m = lab.0.clone();
        let folder = small.join("machines");
        std::fs::create_dir(&folder).unwrap();
        m.add_location("small", folder.to_str().unwrap()).await.unwrap();
        // Less than what is going to arrive.
        std::fs::write(small.join("full"), vec![1; 40 << 20]).unwrap();
        let place = Some("small".to_string());
        let id = m.run_backup(b, None, false, vec![place.clone(), place], true, false).await.unwrap();
        let e = m.entry(id).unwrap();
        for _ in 0..40 {
            let _ = m.tend(&e).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        println!("{} {}", status(&m, id).await, e.arriving_view().unwrap());
        // Its system writes nothing, so it runs, and this is the only one who says it.
        let until = Instant::now() + Duration::from_secs(60);
        while e.arriving_view().unwrap()["full"] != true {
            assert!(Instant::now() < until, "{}", e.arriving_view().unwrap());
            tend(&m, id).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(status(&m, id).await == "running" && e.arriving_view().unwrap()["trouble"].as_str().unwrap().contains("no space left"));
        assert!(marked(&m.disk_file(&e.vm(), 0).unwrap()).unwrap(), "it is not taken for whole");
        std::fs::remove_file(small.join("full")).unwrap();
        arrived(&m, id).await;
        m.stop(id).await.unwrap();
        lab.same_disks(100, id).await;
        m.delete(id).await.unwrap();
        lab.end().await;
    }

    /// `OXHIVE_TEST_GIB` of data that does not compress, for the numbers of the documentation.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "only measures"]
    async fn cost() {
        let gib: usize = std::env::var("OXHIVE_TEST_GIB").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
        let (lab, _) = made(1).await;
        let m = lab.0.clone();
        let raw = lab.1.join("raw");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&raw).unwrap();
            let mut x = 1u64;
            for _ in 0..gib << 10 {
                let v: Vec<u8> = (0..1 << 17).flat_map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x.to_le_bytes() }).collect();
                f.write_all(&v).unwrap();
            }
        }
        let vm = m.entry(100).unwrap().vm();
        let disk = m.disk_file(&vm, 0).unwrap();
        m.resize_disk(100, 0, gib as u64 + 1).await.unwrap();
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
        qemu::img(&m.tools, ["resize".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.as_os_str(), format!("{}G", gib + 1).as_ref()]).await.unwrap();
        std::fs::remove_file(&raw).unwrap();
        // It may have to be built, and that is not what is measured.
        files::own_program().unwrap();
        let t = Instant::now();
        m.backup(100, false).await.unwrap();
        println!("backup of {gib} GiB, read back: {:?}", t.elapsed());
        let b = lab.newest().await["id"].as_str().unwrap().to_string();
        let t = Instant::now();
        let id = m.restore_backup(b.clone(), None, false, vec![]).await.unwrap();
        println!("restored whole: {:?}", t.elapsed());
        m.delete(id).await.unwrap();
        let t = Instant::now();
        let id = m.run_backup(b, None, false, vec![], true, false).await.unwrap();
        println!("running from the backup: {:?}", t.elapsed());
        let t = Instant::now();
        let e = m.entry(id).unwrap();
        while e.arriving().is_some() {
            m.tend(&e).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("its disks arrived: {:?}", t.elapsed());
        m.stop(id).await.unwrap();
        let t = Instant::now();
        m.put_back(lab.newest().await["id"].as_str().unwrap().into(), vec![], true).await.unwrap();
        println!("over the same machine, running: {:?}", t.elapsed());
        m.stop(100).await.unwrap();
        lab.end().await;
    }
}
