//! What `oxhive-ha` asks of this node: which machines there are, and orders about the protected
//! ones. The contract is in docs/HA.md, and the safety of the whole depends on keeping it.
//!
//! A protected machine is *marked*: only `ha_start` starts it, and it never runs without a guard
//! (`guard.rs`). The highest *epoch* it was given is kept with the mark, before acting on it, so
//! an order that arrives late is refused even by another server on the same data folder.

use super::luggage::Brought;
use super::patience::Patience;
use super::shared_copy::Found;
use super::*;
use oxhive_placement::promise::Given;
use crate::audit::{Actor, Audit, Draft, Outcome, actions};
use crate::guard::{self, Held};
use crate::tasks::Tasks;
use axum::http::StatusCode;
use tokio::sync::oneshot;

/// For who has to wait for something else about the same machine.
use super::ended::By;

const TURN: Duration = Duration::from_secs(4);
/// To let go of a machine. Its deadline cannot be moved meanwhile.
const RELEASE: Duration = Duration::from_secs(2);
/// It is read after "it was not moved", and after "its protection was not removed".
pub(crate) const NOT_LET_GO: &str = "What watches over it did not answer in time, so it goes on where it was, protected as before. Ask again in a moment. If it happens again, see what keeps that node busy";
/// Less than `oxhive-ha` waits for an answer.
const LOOK: Duration = Duration::from_secs(4);
/// The same for a node that did not answer in time the last time: it may have much to do, and each question left halfway begins again
/// from nothing. Also less than `oxhive-ha` waits.
const LONG_LOOK: Duration = Duration::from_secs(12);
/// For the other nodes to hear of a machine that is going to be protected.
const TELL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Off {
    /// It has not run since anybody can remember.
    #[default]
    Idle,
    /// Its guest or a person switched it off.
    Asked,
    Crashed,
    /// By its deadline, or because `oxhive-ha` asked.
    Ended,
}

/// Where it went, for `oxhive-ha`: the machine is no longer here.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Trace {
    to: u64,
    name: String,
    cpu: u32,
    memory_mib: u64,
}

/// Kept apart from the machine, in `protected/ID.json`: it has to outlive it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Record {
    pub(super) identity: String,
    pub(super) marked: bool,
    pub(super) epoch: u64,
    /// The cluster that gave it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) log: String,
    pub(super) note: String,
    pub(super) why: Off,
    /// There is proof that it crashed because this node had no memory for it.
    pub(super) starved: bool,
    /// Being moved to this node of the cluster, known here by that fingerprint.
    pub(super) leaving: Option<(u64, String)>,
    pub(super) moved: Option<Trace>,
    /// Location with its shared copy, if it ever had one (`shared_copy.rs`).
    pub(super) shared: Option<String>,
    /// It was protected where nodes see the locks of each other, so it does not start on one that does not. One that was protected
    /// before that was asked for goes on as it was.
    pub(super) needs_locks: bool,
    /// It was to be protected while it ran with its TPM only here, which goes beside its disks when it starts next.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) tpm_waits: bool,
    /// When it stopped by itself here in the last hour, while it was protected (Unix seconds).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) crashes: Vec<u64>,
    /// What gives access to it is still to be read from the cluster (`known.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) due: Option<known::Due>,
    /// The last revision of its accepted tags that the cluster knows.
    #[serde(skip_serializing_if = "is_zero")]
    pub(super) known: u64,
    /// The groups of its networks that it is in, with their revisions, and the last of them that the cluster knows.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) groups: tags::Marks,
    #[serde(skip_serializing_if = "is_zero")]
    pub(super) known_groups: u64,
    /// It was started from a configuration that is not the one that the cluster knew.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) odd: bool,
    /// Why it was started without the access that it had.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) lost: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Those of the last hour. The clock of the node may have been set back since.
fn lately(mut crashes: Vec<u64>) -> Vec<u64> {
    crashes.retain(|t| crate::tasks::now().abs_diff(*t) < 3600);
    crashes
}

pub(super) struct Ha {
    folder: PathBuf,
    records: Mutex<BTreeMap<u32, Record>>,
    /// The records that cannot be read. They are left as they are, and so are their machines.
    lost: Mutex<BTreeMap<u32, unread::Unread>>,
    /// The machines that a previous server left have been looked at.
    pub(super) ready: AtomicBool,
    /// Orders about each machine, one at a time.
    turns: Mutex<BTreeMap<u32, Arc<tokio::sync::Mutex<()>>>>,
    /// Epochs of machines that are about to be protected: the other nodes hear of them before.
    announced: Mutex<BTreeMap<u32, u64>>,
    pub(super) others: super::signs::Others,
    pub(super) audit: std::sync::OnceLock<Arc<Audit>>,
    /// The memory with which this node is in the cluster, as its module says.
    given: Mutex<Option<Given>>,
}

/// A start under way: its QEMU has no guard yet, and its guest has not run a single instruction.
struct Coming {
    /// Its deadline, which `oxhive-ha` moves as if it ran. If it passes, it does not get to run.
    until: u64,
    /// Until it is told that it goes on, it is the only thing that is done about this machine.
    turn: Option<tokio::sync::OwnedMutexGuard<()>>,
    heard: Option<oneshot::Sender<()>>,
}

/// However the start ends.
struct UnderWay<'a>(&'a Mine);

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        *self.0.coming.lock().unwrap() = None;
    }
}

/// The part of a machine that concerns this.
#[derive(Default)]
pub(super) struct Mine {
    pub(super) marked: AtomicBool,
    /// Deadline that its guard has.
    until: Mutex<Option<u64>>,
    /// Its process, as its guard tells it, while `runtime.json` cannot be read.
    hidden: Mutex<Option<Held>>,
    coming: Mutex<Option<Coming>>,
    /// What came with it from another node, until a start goes well and says it. The first one may fail, as with a disk that is still locked.
    pub(super) brought: Mutex<Option<Brought>>,
    /// Why nobody may touch it here while it is off.
    held: Mutex<Option<String>>,
    /// Why it is going to be off, if somebody knows.
    hint: Mutex<Option<Off>>,
    /// From the order to move it until the migration ends.
    departing: AtomicBool,
    /// It was protected when it was freed, and that same QEMU still runs: how it ends matters to high availability, which may be moving it.
    freed: AtomicBool,
    /// Its sign for the other clusters is being written.
    pub(super) signing: AtomicBool,
    /// First and last time in a row that its disks could not be had, and whether it is because another one has them.
    locked: Mutex<Option<(Instant, Instant, bool)>>,
    /// A QEMU of a start that hung on its drive: it is on its way out, but it is still there. Or 0.
    pub(super) stuck: AtomicU32,
    /// What its shared copy was made from the last time.
    pub(super) copied: tokio::sync::Mutex<Option<String>>,
    /// Since when (Unix seconds) and why the others have an older one: they would start it as it was then.
    pub(super) behind: Mutex<Option<(u64, String)>>,
    /// The last thing that was logged of it.
    warned: Mutex<String>,
    pub(super) told: known::Told,
    /// The nodes that did not say in time, the last time, whether it can go there.
    slow: Mutex<BTreeSet<String>>,
}

const LOCK_LONG: Duration = Duration::from_secs(300);
/// Two refusals further apart than this are not the same wait.
const LOCK_GAP: Duration = Duration::from_secs(120);

const PROTECTED: &str = "This machine is protected by high availability, and another node may start it at any moment while it is off here. Remove its protection first";
const UNKNOWN: &str = "This machine was protected, and it is not known yet whether it still belongs to this node";

impl Ha {
    pub(super) fn load(data: &Path) -> anyhow::Result<Self> {
        let folder = data.join("protected");
        std::fs::create_dir_all(&folder)?;
        let (mut records, mut lost, others) = (BTreeMap::new(), BTreeMap::new(), super::signs::Others::default());
        for f in std::fs::read_dir(&folder)? {
            let path = f?.path();
            let id = path.file_stem().and_then(|n| n.to_str()).and_then(|n| n.parse::<u32>().ok());
            let Some(id) = id.filter(|_| path.extension().is_some_and(|x| x == "json")) else { continue };
            // Without it, a machine that may run elsewhere would start here: that one waits.
            match serde_json::from_slice(&std::fs::read(&path)?) {
                Ok(r) => {
                    let r: Record = r;
                    others.note(&r.log, r.epoch);
                    records.insert(id, r);
                }
                Err(e) => _ = lost.insert(id, unread::of_json(&path, &e, false)),
            }
        }
        Ok(Self { folder, records: Mutex::new(records), lost: Mutex::new(lost), turns: Default::default(), announced: Default::default(), ready: Default::default(), others, audit: Default::default(), given: Default::default() })
    }

    pub(super) fn given(&self) -> Option<Given> {
        *self.given.lock().unwrap()
    }

    pub(super) fn lost(&self, id: u32) -> Option<unread::Unread> {
        self.lost.lock().unwrap().get(&id).cloned()
    }

    /// Somebody may have repaired it.
    pub(super) fn read_again(&self, id: u32) {
        if self.lost(id).is_none() {
            return;
        }
        let r = match std::fs::read(self.folder.join(format!("{id}.json"))) {
            Ok(b) => serde_json::from_slice(&b).ok(),
            Err(e) => (e.kind() == std::io::ErrorKind::NotFound).then(Record::default),
        };
        if let Some(r) = r {
            self.records.lock().unwrap().insert(id, r);
            self.lost.lock().unwrap().remove(&id);
        }
    }

    /// Of the machine that had this number when something was last written about it.
    pub(super) fn identity(&self, id: u32) -> Option<String> {
        self.records.lock().unwrap().get(&id).map(|r| r.identity.clone()).filter(|i| !i.is_empty())
    }

    pub(super) fn attach(&self, vms: &BTreeMap<u32, Arc<Entry>>) {
        for (id, e) in vms {
            e.ha.follow(&self.of(*id, e.vm().identity.as_deref()));
        }
    }

    /// What is known of a machine. Another one with the same number only inherits the epoch.
    pub(super) fn of(&self, id: u32, identity: Option<&str>) -> Record {
        Self::among(&self.records.lock().unwrap(), id, identity)
    }

    fn among(all: &BTreeMap<u32, Record>, id: u32, identity: Option<&str>) -> Record {
        let r = all.get(&id).cloned().unwrap_or_default();
        if identity.is_some_and(|i| i == r.identity) { r } else { Record { epoch: r.epoch, identity: identity.unwrap_or_default().into(), ..Default::default() } }
    }

    /// Of the last start of a protected machine.
    pub(super) fn epoch_of(&self, vm: &Vm) -> Option<u64> {
        let last = Some(self.of(vm.id, vm.identity.as_deref())).filter(|r| r.marked).map(|r| r.epoch);
        last.max(self.announced.lock().unwrap().get(&vm.id).copied())
    }

    /// On disk before anything is done about it.
    pub(super) fn save(&self, id: u32, r: Record) -> Result<()> {
        self.require_read(id)?;
        self.put(&mut self.records.lock().unwrap(), id, r)
    }

    /// Changes what there is now. One that was read before waiting for something would take back what was written meanwhile: why
    /// it ended, or that it is not protected any more.
    pub(super) fn change(&self, id: u32, identity: Option<&str>, f: impl FnOnce(&mut Record)) -> Result<Record> {
        self.require_read(id)?;
        let mut all = self.records.lock().unwrap();
        let mut r = Self::among(&all, id, identity);
        f(&mut r);
        self.put(&mut all, id, r.clone())?;
        Ok(r)
    }

    fn put(&self, all: &mut BTreeMap<u32, Record>, id: u32, mut r: Record) -> Result<()> {
        if all.get(&id).is_none_or(|had| had.epoch != r.epoch) {
            r.log = self.others.log();
        }
        write_atomic(&self.folder.join(format!("{id}.json")), &serde_json::to_vec_pretty(&r)?)?;
        all.insert(id, r);
        Ok(())
    }

    fn require_read(&self, id: u32) -> Result<()> {
        self.lost(id).map_or(Ok(()), |u| Err(Error::conflict(format!("What is known of machine {id} for high availability cannot be read. {u}"))))
    }

    async fn turn(&self, id: u32) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.require_read(id)?;
        let turn = self.turns.lock().unwrap().entry(id).or_default().clone();
        // Nothing has been done yet, and nothing will.
        tokio::time::timeout(TURN, turn.lock_owned()).await.map_err(|_| Error::conflict("Something else asked about this machine is still being done"))
    }
}

/// While it exists, the card of the machine says the epoch that it is going to have.
struct Announced<'a>(&'a Manager, u32);

impl Drop for Announced<'_> {
    fn drop(&mut self) {
        self.0.ha.announced.lock().unwrap().remove(&self.1);
        self.0.check_ports();
    }
}

impl Mine {
    pub(super) fn follow(&self, r: &Record) {
        self.marked.store(r.marked, Ordering::SeqCst);
        *self.held.lock().unwrap() = if r.marked { Some(PROTECTED.into()) } else { r.shared.as_ref().map(|_| UNKNOWN.into()) };
    }

    /// How its shared copy could be brought up to date. It is tried again each time that its deadline is extended.
    pub(super) fn is_shared(&self, done: &Result<()>) {
        let mut behind = self.behind.lock().unwrap();
        *behind = done.as_ref().err().map(|e| (behind.as_ref().map_or_else(crate::tasks::now, |b| b.0), e.message.clone()));
        if behind.is_none() {
            self.warned.lock().unwrap().clear();
        }
    }

    /// Once for each reason: it is tried every few seconds.
    pub(super) fn warn(&self, id: u32, why: &str) {
        let mut warned = self.warned.lock().unwrap();
        if *warned != why {
            eprintln!("Warning: the other nodes have an old configuration of machine {id}: {why}");
            *warned = why.into();
        }
    }

    pub(super) fn is_marked(&self) -> bool {
        self.marked.load(Ordering::SeqCst)
    }

    /// High availability has to know how it ends.
    pub(super) fn is_followed(&self) -> bool {
        self.is_marked() || self.freed.load(Ordering::SeqCst)
    }

    /// `None` once it is certain that it belongs here and nobody else can start it.
    pub(super) fn hold(&self, why: Option<String>) {
        if !self.is_marked() {
            *self.held.lock().unwrap() = why.map(|w| format!("{UNKNOWN}: {w}"));
        }
    }

    pub(super) fn expect(&self, why: Option<Off>) {
        let mut hint = self.hint.lock().unwrap();
        // A guest that is asked to leave with its node, or by `oxhive-ha`, also says that it switched itself off.
        if why.is_none() || *hint != Some(Off::Ended) {
            *hint = why;
        }
    }

    /// The deadline of one that runs has passed: its guard ends it.
    pub(super) fn has_passed(&self) -> bool {
        self.until.lock().unwrap().is_some_and(|u| guard::now() + 200 >= u)
    }

    /// Another one would hang as well, and they would pile up.
    pub(super) fn require_unstuck(&self) -> Result<()> {
        match self.stuck.load(Ordering::SeqCst) {
            0 => Ok(()),
            pid => Err(Error { status: StatusCode::LOCKED, message: format!("The drive of its disks does not answer, and QEMU (process {pid}) hangs waiting for it") }),
        }
    }

    pub(super) fn is_unsure(&self) -> bool {
        !self.is_marked() && self.held.lock().unwrap().is_some()
    }

    pub(super) fn has_deadline(&self) -> bool {
        self.until.lock().unwrap().is_some()
    }

    /// Deadline of a start that has not ended.
    fn coming(&self) -> Option<u64> {
        let coming = self.coming.lock().unwrap().as_ref().map(|c| c.until);
        coming.filter(|_| !self.has_deadline())
    }

    pub(super) fn is_late(&self) -> bool {
        self.coming().is_some_and(|until| guard::now() + 500 >= until)
    }

    /// Whether there was one to move.
    fn wait_until(&self, until: u64) -> bool {
        if self.has_deadline() {
            return false;
        }
        match self.coming.lock().unwrap().as_mut() {
            Some(c) => c.until = c.until.max(until),
            None => return false,
        }
        true
    }

    /// From here on it may be asked other things.
    fn tell_it_goes_on(&self) {
        if let Some(c) = self.coming.lock().unwrap().as_mut() {
            c.turn = None;
            if let Some(heard) = c.heard.take() {
                let _ = heard.send(());
            }
        }
    }

    fn was_told(&self) -> bool {
        self.coming.lock().unwrap().as_ref().is_some_and(|c| c.turn.is_none())
    }
}

const STARTING: &str = "It is still starting";
pub(super) const HELD: &str = "Another node started this machine while it ran here, so two copies wrote on its disk. This one is paused and writes nothing more. Look at the disk of the other one before you stop this one by force";
/// What was already on its way to the drive has to end too.
const FREEZE: Duration = Duration::from_secs(3);
pub(super) const LATE: &str = "Its deadline has already passed";
const OTHER: &str = "Another machine of this node has the same number";

impl Entry {
    fn require_identity(&self, asked: Option<&str>) -> Result<()> {
        if asked.is_some_and(|i| self.vm().identity.as_deref() != Some(i)) { Err(Error::conflict(OTHER)) } else { Ok(()) }
    }

    /// Nobody else could be using its disks. Of one that runs here, its deadline sees to that.
    pub(super) fn require_ours(&self) -> Result<()> {
        match &*self.ha.held.lock().unwrap() {
            Some(why) if self.runtime().is_none() => Err(Error::conflict(why.clone())),
            _ => Ok(()),
        }
    }

    pub(super) fn is_held(&self) -> bool {
        self.runtime.read().unwrap().as_ref().is_some_and(|r| r.held)
    }

    pub(super) fn require_unheld(&self) -> Result<()> {
        if self.is_held() { Err(Error::conflict(HELD)) } else { Ok(()) }
    }

    pub(super) fn is_leaving(&self) -> bool {
        self.ha.departing.load(Ordering::SeqCst) || self.require_here().is_err()
    }
}

/// QEMU does not open a disk that another one has open. It is the only place that reads its words, and a test
/// asks a real one for them: if a new version said it otherwise, it would count as a failure.
fn is_lock_refused(text: &str) -> bool {
    text.lines().any(|l| l.contains("Failed to get ") && l.contains("\" lock"))
}

/// The one that it names, if it does.
fn locked_file(text: &str) -> Option<&str> {
    text.split_once("Is another process using the image [")?.1.split_once("]?").map(|(file, _)| file)
}

pub(super) fn last_line(text: &[u8]) -> String {
    crate::qemu::said(text).lines().last().unwrap_or_default().chars().take(200).collect()
}

/// None of its threads runs, nor waits for a drive.
#[cfg(target_os = "linux")]
fn is_frozen(pid: u32) -> bool {
    let Ok(threads) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return false };
    // Its name is before, in brackets, and may have anything in it.
    let state = |t: std::fs::DirEntry| Some(std::fs::read_to_string(t.path().join("stat")).ok()?.rsplit_once(") ")?.1.starts_with(['T', 't', 'Z', 'X']));
    // One that has just ended has no file.
    threads.flatten().all(|t| state(t).unwrap_or(true))
}

#[cfg(not(target_os = "linux"))]
fn is_frozen(_: u32) -> bool {
    false
}

/// It goes in the middle of a sentence.
/// The end of what QEMU wrote, in one line.
fn last_lines(text: &[u8]) -> String {
    let all = crate::qemu::said(text);
    let mut lines: Vec<&str> = all.lines().rev().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
    lines.reverse();
    lines.join(" / ").chars().take(400).collect()
}

fn in_note(by: By) -> String {
    by.told().trim_end_matches('.').into()
}

impl Manager {
    pub fn ha_ready(&self) -> bool {
        self.ha.ready.load(Ordering::SeqCst)
    }

    /// Only once, before anything happens.
    pub fn use_audit(&self, audit: Arc<Audit>) {
        let _ = self.ha.audit.set(audit);
    }

    /// What nobody ordered now, because the order was given with the deadline.
    pub(super) fn tell(&self, action: &str, id: u32, by: Option<&str>) {
        let Some(audit) = self.ha.audit.get().cloned() else { return };
        let mut d = Draft { vm: Some(audit.machine(id)), ..Draft::new(action, Actor::Ha) };
        if let Some(by) = by {
            d = d.field("by", by);
        }
        tokio::spawn(async move { audit.event(d, Outcome::Ok).await });
    }

    pub fn is_protected(&self, id: u32) -> bool {
        self.entry(id).is_ok_and(|e| e.ha.is_marked())
    }

    pub(super) fn record_of(&self, e: &Entry) -> Record {
        let vm = e.vm();
        self.ha.of(vm.id, vm.identity.as_deref())
    }

    pub(super) fn change_record(&self, e: &Entry, f: impl FnOnce(&mut Record)) -> Result<Record> {
        let vm = e.vm();
        let before = self.ha.epoch_of(&vm);
        let r = self.ha.change(vm.id, vm.identity.as_deref(), f)?;
        e.ha.follow(&r);
        if self.ha.epoch_of(&vm) != before {
            // The other nodes have to know which start is the last one.
            self.check_ports();
        }
        Ok(r)
    }

    /// Two nodes may each have a machine 100. Those from before this existed get theirs here.
    pub(super) fn identify(&self, e: &Entry) -> Option<String> {
        if e.vm().identity.is_none() {
            let _op = e.op.try_lock().ok()?;
            self.give_identity(e).ok()?;
        }
        e.vm().identity
    }

    // ---- What is asked ----

    /// `given`: see `Room::of`.
    pub fn ha_look(&self, given: Option<Given>) -> Value {
        *self.ha.given.lock().unwrap() = given;
        self.ha_list()
    }

    pub fn ha_list(&self) -> Value {
        let mut out = vec![];
        let drives = self.drives_of_nfs();
        for e in self.entries() {
            let Some(identity) = self.identify(&e) else { continue };
            let (vm, r) = (e.vm(), self.record_of(&e));
            let mut v = if let Some(t) = r.moved.as_ref().filter(|_| e.is_leaving()) {
                json!({ "state": "moved", "to": t.to })
            } else if e.is_leaving() {
                json!({ "state": "moving" })
            } else if e.runtime().is_some() || self.is_hidden(&e) {
                let coming = e.ha.coming();
                json!({ "state": "running", "until": coming.or(*e.ha.until.lock().unwrap()), "starting": coming.is_some() })
            } else if e.require_read().is_err() {
                // Not off, or it would be started, here or on another node: a person has to look at it.
                json!({ "state": "moving" })
            } else {
                let mut v = json!({ "state": "off", "why": r.why });
                // Apart, because an earlier `oxhive-ha` does not read a list with a reason that it does not know.
                if r.why == Off::Crashed && r.starved {
                    v["starved"] = json!(true);
                }
                v
            };
            (v["id"], v["identity"], v["name"]) = (json!(vm.id), json!(identity), json!(vm.settings.name));
            (v["cpu"], v["memory_mib"]) = (json!(vm.settings.cores), json!(vm.settings.memory_mib));
            let sure = promises::load(&vm).promise;
            (v["cpu_guaranteed"], v["memory_guaranteed"]) = (json!(sure.cpu), json!(sure.memory_mib));
            v["disks_memory"] = json!(promises::maps(&vm));
            if e.is_held() {
                v["held"] = json!(true);
            }
            (v["marked"], v["epoch"], v["note"]) = (json!(r.marked), json!(r.epoch), json!(e.unread().map_or(r.note, |u| u.to_string())));
            let marks = vm.disks.iter().filter_map(|d| Some(self.storage.site(Some(&d.place.as_ref()?.location)).ok()?.mark().to_string()));
            v["drives"] = json!(marks.filter(|m| drives.contains_key(m)).collect::<std::collections::BTreeSet<_>>());
            out.push(v);
        }
        for (id, r) in self.ha.records.lock().unwrap().iter() {
            if let Some(t) = r.moved.as_ref().filter(|_| self.entry(*id).is_err()) {
                out.push(json!({ "id": id, "identity": r.identity, "name": t.name, "cpu": t.cpu, "memory_mib": t.memory_mib,
                    "marked": false, "epoch": r.epoch, "note": "", "state": "moved", "to": t.to }));
            }
        }
        // Read last: a deadline that has passed by now is not told as if it had not.
        json!({ "now": guard::now(), "machines": out, "drives": drives, "for_machines": self.room().memory(), "highest": self.ha.others.highest() })
    }

    pub async fn ha_can_start(self: &Arc<Self>, id: u32, identity: &str) -> Value {
        let look = async {
            if self.entry(id).is_ok_and(|e| e.is_held()) {
                return Err(("A copy of it is paused here, and a person has to look at it".to_string(), false));
            }
            let found = self.startable(id, identity).await.map_err(|e| (e.message, false))?;
            let other = self.require_no_other(id, identity, self.shared_mark(id, identity, &found).as_deref()).await;
            // A location that does not answer says nothing of another cluster.
            other.map_err(|e| { let other = e.status == StatusCode::LOCKED; (e.message, other) })?;
            Ok(found.is_slow())
        };
        let (r, free) = tokio::join!(tokio::time::timeout(LOOK, look), self.are_free(id));
        let r = r.ok();
        let late = r.is_none();
        let r = r.unwrap_or_else(|| Err(("Its storage location does not answer in time".into(), false)));
        let (yes, slow) = (r.is_ok(), r == Ok(true));
        let (why, other) = r.err().unwrap_or_default();
        let mut v = json!({ "yes": yes, "why": why, "late": late, "other": other });
        if slow {
            v["slow"] = json!(true);
        }
        if let Some(free) = free {
            v["free"] = json!(free);
        }
        v
    }

    /// Whether nobody holds the disks that were locked at the last start here. It takes no lock: it only says when to try again.
    async fn are_free(&self, id: u32) -> Option<bool> {
        let e = self.entry(id).ok().filter(|e| e.runtime().is_none())?;
        let (.., another) = (*e.ha.locked.lock().unwrap())?;
        let files = self.disk_files(&e.vm()).ok().filter(|_| another)?;
        storage::aside(LOOK, move || files.iter().map(|f| storage::is_unlocked(f)).collect::<std::io::Result<Vec<bool>>>()).await?.ok().map(|l| !l.contains(&false))
    }

    /// The location where other nodes find it, if there is one.
    fn shared_mark(&self, id: u32, identity: &str, found: &Found) -> Option<String> {
        match found {
            Found::Here(_) => self.ha.of(id, Some(identity)).shared,
            Found::Shared(r) => Some(r.mark().into()),
        }
    }

    /// Which cluster gives the orders from now on.
    pub fn ha_is_of(&self, log: &str, applied: u64) {
        self.ha.others.is_of(log, applied);
    }

    /// The nodes of the cluster and those paired for migrations are two lists: they are matched by name.
    pub(super) fn paired(&self, name: &str) -> Result<crate::nodes::Peer> {
        let found = self.nodes.peers().into_iter().find(|p| p.name.eq_ignore_ascii_case(name));
        found.ok_or_else(|| Error::conflict(format!("This node is not paired with one called {name}: pair them, with the same name as in the cluster")))
    }

    /// `late`: nobody said no. What could not be asked, or ends by itself, is not one.
    pub async fn ha_can_move(self: &Arc<Self>, id: u32, to: &str) -> Value {
        let no = |why: String, late: bool| json!({ "yes": false, "why": why, "late": late });
        let node = match self.paired(to) {
            Ok(p) => p.fingerprint,
            Err(e) => return no(e.message, false),
        };
        if self.entry(id).is_ok_and(|e| e.ha.coming().is_some()) {
            return no(STARTING.into(), true);
        }
        if self.entry(id).is_ok_and(|e| e.is_held()) {
            return no(HELD.into(), false);
        }
        let look = async {
            // While it waits, it goes on protected.
            if let Some(words) = match self.entry(id) { Ok(e) => self.silent_place(&e, super::migrate::wait::SOON).await, Err(_) => None } {
                return Err(Error::conflict(super::migrate::wait::waiting_for(&words)));
            }
            crate::tasks::apart(|| self.check_trip(id, &node, None, Some(super::migrate::Disks::Stay), true)).await
        };
        let slow = |change: &dyn Fn(&mut BTreeSet<String>) -> bool| self.entry(id).is_ok_and(|e| change(&mut e.ha.slow.lock().unwrap()));
        let limit = if slow(&|s| s.contains(&node)) { LONG_LOOK } else { LOOK };
        let r = tokio::time::timeout(limit, look).await;
        slow(&|s| if r.is_err() { s.insert(node.clone()) } else { s.remove(&node) });
        match r {
            Err(_) => no("The other node does not answer in time".into(), true),
            Ok(Err(e)) => no(e.message, true),
            Ok(Ok(v)) => {
                let reasons: Vec<&str> = v["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if !reasons.is_empty() {
                    no(reasons.join(". "), v["unsure"] == true)
                } else if v["live"] == true {
                    json!({ "yes": true, "why": "", "late": false })
                } else {
                    no("It is not running".into(), false)
                }
            }
        }
    }

    // ---- Orders ----

    fn open_epoch(r: &Record, epoch: u64) -> Result<()> {
        if epoch < r.epoch || epoch == r.epoch && !r.marked { Err(Error::conflict("That epoch is closed")) } else { Ok(()) }
    }

    /// Time has passed since it was looked at: that number still has the same machine or, if it had
    /// none, nobody has taken it.
    fn require_number(&self, id: u32, identity: &str, was: Option<&Arc<Entry>>) -> Result<()> {
        match (self.entry(id).ok(), was) {
            (None, None) => self.pick_id(Some(id)).map(drop),
            (None, Some(_)) => Err(Error::conflict("It is not here any more")),
            (Some(e), Some(w)) if Arc::ptr_eq(&e, w) && e.vm().identity.as_deref() == Some(identity) => Ok(()),
            _ => Err(Error::conflict(OTHER)),
        }
    }

    /// A refusal means that it does not run and will not. Anything else, that it is not known.
    /// Returns what came with it, if another node had it.
    pub async fn ha_start(self: &Arc<Self>, id: u32, identity: &str, epoch: u64, until: u64) -> Result<Option<Brought>> {
        self.ha_begin(id, identity, epoch, until, None).await
    }

    /// The same. If it takes long, `heard` is told as soon as it is seen to advance, and the list says the rest.
    pub async fn ha_begin(self: &Arc<Self>, id: u32, identity: &str, epoch: u64, until: u64, heard: Option<oneshot::Sender<()>>) -> Result<Option<Brought>> {
        if !guard::available() {
            return Err(Error::conflict(guard::MISSING));
        }
        let turn = self.ha.turn(id).await?;
        if epoch <= self.ha.of(id, None).epoch {
            return Err(Error::conflict("That epoch is closed"));
        }
        let found = self.startable(id, identity).await.map_err(|e| Error::conflict(e.message))?;
        if let Found::Shared(r) = &found
            && r.epoch() >= epoch
        {
            return Err(Error::conflict(format!("It was started with number {}, and this order has {epoch}: another cluster had it", r.epoch())));
        }
        let mark = self.shared_mark(id, identity, &found);
        let others = self.require_no_other(id, identity, mark.as_deref()).await?;
        #[cfg(all(test, target_os = "linux"))]
        tests::meanwhile(&self.data).await;
        let e = match &found {
            Found::Here(e) => Some(e.clone()),
            Found::Shared(_) => self.entry(id).ok(),
        };
        let _op = match &e {
            Some(e) => Some(tokio::time::timeout(TURN, e.op.lock()).await.map_err(|_| Error::conflict("Something is being done with this machine"))?),
            None => None,
        };
        if e.as_ref().is_some_and(|e| e.runtime().is_some() || e.is_leaving()) {
            return Err(Error::conflict("It is already running or being moved"));
        }
        // Until it is in its place, nobody else gets its number.
        let one = match &found {
            Found::Here(_) => None,
            Found::Shared(_) => Some(tokio::time::timeout(TURN, self.create.lock()).await.map_err(|_| Error::conflict("Another machine is being made on this node"))?),
        };
        self.take_from_others(id, identity, mark.as_deref(), epoch, &others).await?;
        self.require_number(id, identity, e.as_ref())?;
        // First that it is protected, and only then anything that could make it run.
        let old = self.ha.of(id, Some(identity));
        // If it was marked, no copy could be set, and a doubt must not keep it off.
        if !old.marked && let Some(why) = self.objection_of(identity) {
            return Err(Error::conflict(why));
        }
        self.ha.save(id, Record { marked: true, epoch, note: String::new(), why: Off::Idle, starved: false, leaving: None, moved: None, ..old })?;
        // That of its last QEMU says nothing of this one.
        guard::forget_release(&self.vm_dir(id));
        let e = match found {
            Found::Here(e) => e,
            Found::Shared(copy) => {
                let (e, brought) = self.claim(copy, epoch).await.map_err(|e| Error::conflict(e.message))?;
                *e.ha.brought.lock().unwrap() = Some(brought);
                e
            }
        };
        drop(one);
        let _late = if _op.is_none() { Some(e.op.lock().await) } else { None };
        e.ha.follow(&self.record_of(&e));
        if guard::now() >= until {
            return Err(Error::conflict(LATE));
        }
        *e.ha.coming.lock().unwrap() = Some(Coming { until, turn: Some(turn), heard });
        let (_under_way, _begun) = (UnderWay(&e.ha), e.start.begin());
        if let Err(err) = self.bring_up(&e, Some(until), Reader::Nobody).await {
            if let Some(rt) = e.runtime() {
                e.ha.expect(Some(Off::Crashed));
                self.end_now(&e, rt.pid).await?;
            }
            if e.start.is_called_off() {
                // Not a failure, or it would be started again: the list says who ended it.
                self.change_record(&e, |r| {
                    if r.why != Off::Ended {
                        r.why = Off::Asked;
                    }
                    r.note.clear();
                })?;
                return Ok(e.ha.brought.lock().unwrap().take());
            }
            let err = self.told_apart(&e, err);
            let locked = err.status == StatusCode::LOCKED;
            self.change_record(&e, |r| {
                r.starved = false;
                // Nobody waits for the answer: why it is off has to say whether it is a failure of its own.
                (r.note, r.why) = match e.ha.was_told() && (locked || r.why == Off::Ended) {
                    true if locked => (err.message.clone(), Off::Ended),
                    true => (String::new(), Off::Ended),
                    false => (err.message.clone(), Off::Crashed),
                };
            })?;
            return Err(err);
        }
        *e.ha.locked.lock().unwrap() = None;
        // Before it is shared again: from now on it is as it is here.
        let brought = e.ha.brought.lock().unwrap().take();
        self.sign_soon(&e, epoch);
        self.share_soon(&e);
        self.tell_cards();
        Ok(brought)
    }

    /// Why it did not start. With `LOCKED`, nothing is wrong with it here, and it may start later.
    fn told_apart(&self, e: &Entry, err: Error) -> Error {
        let mut locked = e.ha.locked.lock().unwrap();
        let now = Instant::now();
        let first = locked.filter(|(_, last, _)| now - *last < LOCK_GAP).map_or(now, |(first, ..)| first);
        if err.status == StatusCode::LOCKED {
            *locked = Some((first, now, false));
            return err;
        }
        if !is_lock_refused(&err.message) {
            *locked = None;
            return Error::conflict(err.message);
        }
        let files = self.disk_files(&e.vm()).unwrap_or_default();
        let name = locked_file(&err.message).and_then(|f| Path::new(f).file_name());
        // QEMU may see them by another path.
        let its = files.iter().filter(|f| f.file_name() == name).collect::<Vec<_>>();
        let its = if its.is_empty() { files.iter().collect() } else { its };
        let which = name.map_or("Its disk".into(), |n| format!("Its disk {}", n.to_string_lossy()));
        let far = its.iter().any(|f| storage::locked_by_others_too(f));
        #[cfg(all(test, target_os = "linux"))]
        let far = far || tests::is_far(&self.data);
        if !far {
            *locked = None;
            return Error::conflict(format!("{which} is open in another program of this node"));
        }
        *locked = Some((first, now, true));
        let message = format!("{which} is locked in its network drive: another program has it open, or a node that failed had it");
        Error { status: StatusCode::LOCKED, message }
    }

    /// What to say of it to `oxhive-watch` instead of its status: that it is a second copy, or that its disks have been locked for
    /// longer than a server usually keeps the locks of a node that failed.
    pub fn locked_out(&self, id: u32) -> Option<&'static str> {
        if self.is_held(id) {
            return Some("second-copy");
        }
        let since = self.entry(id).ok().filter(|e| e.runtime().is_none()).and_then(|e| *e.ha.locked.lock().unwrap());
        let (.., another) = since.filter(|(first, last, _)| *last - *first >= LOCK_LONG && last.elapsed() < LOCK_GAP)?;
        Some(if another { "disk-locked" } else { "disk-silent" })
    }

    /// How many times it has stopped by itself here in the last hour: what to say of it to `oxhive-watch`.
    pub fn crashes(&self, id: u32) -> usize {
        self.ha.records.lock().unwrap().get(&id).map_or(0, |r| lately(r.crashes.clone()).len())
    }

    /// Whether a QEMU that does not answer has been waited for long enough.
    pub(super) fn gives_up(&self, e: &Entry, patience: &mut Patience) -> bool {
        #[cfg(all(test, target_os = "linux"))]
        match tests::pretended(&self.data) {
            None => patience.look(),
            Some(true) => patience.pretend(),
            Some(false) => {}
        }
        #[cfg(not(all(test, target_os = "linux")))]
        patience.look();
        if patience.goes_on() {
            e.ha.tell_it_goes_on();
        }
        e.start.is_called_off() || e.ha.is_late() || patience.is_over(e.ha.was_told())
    }

    /// The last step of a start: QEMU is there, but its guest has not run a single instruction.
    pub(super) async fn let_go(&self, e: &Entry, dir: &Path, pid: u32) -> Result<()> {
        // The last one that was given. If another comes meanwhile, the list says that it is not in place.
        let until = e.ha.coming().ok_or_else(|| Error::conflict(LATE))?;
        self.guard(e, dir, pid, until).await?;
        e.qmp("cont", None).await?;
        Ok(())
    }

    async fn guard(&self, e: &Entry, dir: &Path, pid: u32, until: u64) -> Result<()> {
        // QEMU serves one at a time.
        let mut qmp = tokio::time::timeout(TURN, e.qmp.lock()).await.map_err(|_| Error::conflict("QEMU is busy"))?;
        qmp.close();
        if guard::now() + 500 >= until {
            return Err(Error::conflict(LATE));
        }
        guard::attach(dir, &process_name(e.vm().id), pid, until).await.map_err(|e| Error::conflict(format!("{e:#}")))?;
        *e.ha.until.lock().unwrap() = Some(until);
        Ok(())
    }

    // Orders say whose number it is, because somebody may have made another machine with it meanwhile.
    // Without an identity, it is whichever has the number.

    pub async fn ha_extend(self: &Arc<Self>, id: u32, identity: Option<&str>, epoch: u64, until: u64) -> Result<()> {
        self.protect(id, identity, epoch, Some(until)).await
    }

    /// Only the mark, if it is off: whatever runs goes on as it was.
    pub async fn ha_mark(self: &Arc<Self>, id: u32, identity: Option<&str>, epoch: u64) -> Result<()> {
        self.protect(id, identity, epoch, None).await
    }

    async fn protect(self: &Arc<Self>, id: u32, identity: Option<&str>, epoch: u64, until: Option<u64>) -> Result<()> {
        if !guard::available() {
            return Err(Error::conflict(guard::MISSING));
        }
        if self.ha.lost(id).is_some() || self.entry(id).is_ok_and(|e| self.not_known(&e)) {
            return self.keep_alive(id, identity, epoch, until).await;
        }
        let _turn = self.ha.turn(id).await?;
        let e = self.entry(id).map_err(|_| Error::conflict("It is not here"))?;
        e.require_identity(identity)?;
        let r = self.record_of(&e);
        Self::open_epoch(&r, epoch)?;
        if e.is_leaving() {
            return Err(Error::conflict("It is being moved"));
        }
        e.require_unheld()?;
        if until.is_some_and(|u| guard::now() >= u) {
            return Err(Error::conflict("That deadline has already passed"));
        }
        if let Some((rt, until)) = e.runtime().filter(|_| r.marked).zip(until) {
            // Without waiting for whatever is being done with the machine: that may take longer.
            if e.ha.wait_until(until) {
                if r.epoch != epoch {
                    self.change_record(&e, |r| r.epoch = epoch)?;
                }
                return Ok(());
            }
            let dir = self.vm_dir(id);
            // RULE: its new number is written, and told, only after its guard has answered this. A guard attends in order, so one that
            // was asked to let go before, by this server or by the one before it, does not answer: it has let go, or it will first.
            if let Some(told) = guard::ask(&dir, guard::Ask::Extend { until }).await?.filter(|t| t.pid == rt.pid) {
                *e.ha.until.lock().unwrap() = Some(told.until);
                if r.epoch != epoch {
                    self.change_record(&e, |r| r.epoch = epoch)?;
                }
                self.sign_soon(&e, epoch);
                self.share_soon(&e);
                return Ok(());
            }
            if !guard::has_let_go(&dir, rt.pid) {
                return Err(Error::conflict("It has no guard, so it is ending"));
            }
            // It let go after nobody waited for it any more: it is given another one, as if it had not been protected.
            *e.ha.until.lock().unwrap() = None;
        }
        // From here on it may not be started by anybody else, so nobody may be doing it now.
        let _op = tokio::time::timeout(TURN, e.op.lock()).await.map_err(|_| Error::conflict("Something is being done with this machine: it is protected as soon as it ends"))?;
        self.entry(id).map_err(|_| Error::conflict("It is not here"))?;
        if e.is_leaving() {
            return Err(Error::conflict("It is being moved"));
        }
        if until.is_none() && e.runtime().is_some() {
            return Err(Error::conflict("It is running"));
        }
        e.require_awake()?;
        // The other nodes would be told of the place that it is about to leave.
        if e.busy.lock().unwrap().as_ref().is_some_and(|b| b.job == backup::Job::Move) {
            return Err(Error::conflict("A disk of this machine is being moved: it is protected as soon as it ends"));
        }
        // It ends with other disks, which may be encrypted, and the other nodes would have been told of those of before.
        if e.busy.lock().unwrap().as_ref().is_some_and(|b| b.job == backup::Job::Restore) {
            return Err(Error::conflict("A backup is being restored over this machine: it is protected as soon as it ends"));
        }
        if let Some(why) = self.site_objection(id) {
            return Err(Error::conflict(why));
        }
        let vm = e.vm();
        if let Some(f) = vm.settings.folders.iter().chain(vm.next.iter().filter_map(|n| n.folders.as_ref())).flatten().next() {
            return Err(Error::conflict(format!("It sees the folder {} of this node, which other nodes do not have: take its folders away first", f.name)));
        }
        vm.require_no_devices("Another node could not start it")?;
        self.require_no_copies(&vm)?;
        e.require_arrived()?;
        e.require_joined()?;
        e.vm().require_open("no other node has their keys: it cannot be protected yet")?;
        if e.runtime().is_none() {
            // If the rest is not shared, it is not going to be protected.
            if vm.tpm_place.is_none() && self.has_tpm(&vm) && self.unshareable(&vm).await.is_none() {
                self.settle_tpm(&e, true).await?;
            }
        } else if !Self::tpm_is_shared(&vm) {
            if !r.tpm_waits {
                self.change_record(&e, |r| r.tpm_waits = true)?;
            }
            return Err(Error::conflict(tpm_place::WAITS));
        }
        let _told = self.announce(&e, epoch).await;
        // What other nodes read has to be right before any of them may use it.
        self.publish(&e, epoch).await.map_err(|e| Error::conflict(e.message))?;
        if let Some((rt, until)) = e.runtime().zip(until) {
            self.guard(&e, &self.vm_dir(id), rt.pid, until).await?;
        }
        self.change_record(&e, |r| (r.marked, r.epoch, r.leaving, r.moved, r.tpm_waits) = (true, epoch, None, None, false))?;
        self.cancel_autostart(id);
        self.tell_cluster_soon(&e);
        Ok(())
    }

    /// Its record cannot be read, or which process it is, but whoever asks knows that it is protected here and
    /// its guard says so too: what runs goes on running.
    async fn keep_alive(&self, id: u32, identity: Option<&str>, epoch: u64, until: Option<u64>) -> Result<()> {
        let e = self.entry(id).map_err(|_| Error::conflict("It is not here"))?;
        e.require_identity(identity)?;
        let lost = self.ha.require_read(id);
        if lost.is_ok() {
            Self::open_epoch(&self.record_of(&e), epoch)?;
        }
        let Some(until) = until else { return lost.and(e.require_read()) };
        if guard::now() >= until {
            return Err(Error::conflict("That deadline has already passed"));
        }
        let dir = self.vm_dir(id);
        match (e.runtime().map(|r| r.pid), guard::ask(&dir, guard::Ask::Extend { until }).await?) {
            (pid, Some(told)) if pid.is_none_or(|p| p == told.pid) => *e.ha.until.lock().unwrap() = Some(told.until),
            // It had not been given one yet when its record was damaged.
            (Some(pid), None) => self.guard(&e, &dir, pid, until).await?,
            _ => return lost.and(e.require_read()).and(Err(Error::conflict("It has no guard, so it is ending"))),
        }
        Ok(())
    }

    /// Something may run that `runtime.json` cannot name.
    fn not_known(&self, e: &Entry) -> bool {
        e.runtime().is_none() && (e.ha.hidden.lock().unwrap().is_some() || super::unread::ran(&self.vm_dir(e.vm().id)).is_some())
    }

    /// It runs, and only its guard could say which process it is.
    pub(super) fn is_hidden(&self, e: &Entry) -> bool {
        e.runtime().is_none() && e.ha.hidden.lock().unwrap().as_ref().is_some_and(Held::runs)
    }

    /// Its guard also knows which process it is, and once that one is gone it is known that it does not run.
    pub(super) async fn look_for_hidden(&self, e: &Entry) {
        if !self.not_known(e) || self.is_hidden(e) {
            return;
        }
        let dir = self.vm_dir(e.vm().id);
        if e.ha.hidden.lock().unwrap().is_none() {
            if let Ok(Some((held, until))) = guard::hold(&dir).await {
                *e.ha.until.lock().unwrap() = Some(until);
                *e.ha.hidden.lock().unwrap() = Some(held);
            }
            return;
        }
        // That file may be gone already: what counts is the process.
        if let Err(err) = std::fs::remove_file(dir.join("runtime.json"))
            && err.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Warning: machine {}: {err}", e.vm().id);
            return;
        }
        *e.ha.hidden.lock().unwrap() = None;
        self.has_ended(e, None, self.groups().and_then(|g| super::ended::proof(g, e.vm().id)));
    }

    /// Whether there was something to end.
    async fn end_whatever_runs(&self, e: &Entry) -> Result<bool> {
        if let Some(rt) = e.runtime() {
            e.ha.expect(Some(Off::Ended));
            return self.end_now(e, rt.pid).await.map(|()| true);
        }
        if !self.is_hidden(e) {
            return Ok(false);
        }
        e.ha.expect(Some(Off::Ended));
        if let Some(h) = &*e.ha.hidden.lock().unwrap() {
            h.kill();
        }
        for _ in 0..100 {
            if !self.is_hidden(e) {
                self.look_for_hidden(e).await;
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(anyhow::anyhow!("QEMU does not exit").into())
    }

    /// The order comes from who has the last word. It is not done until its epoch can be written, but what
    /// runs is not left running for that.
    async fn end_unread(&self, id: u32, identity: Option<&str>) -> Result<bool> {
        if let Some(e) = self.entry(id).ok().filter(|e| e.require_identity(identity).is_ok() && !e.is_leaving()) {
            self.end_whatever_runs(&e).await?;
        }
        self.ha.require_read(id).map(|()| false)
    }

    /// Tells the other nodes whose cards those of this machine are before it counts as protected.
    /// If this node failed in between, they would keep its cards for it until its silence is long
    /// enough. Whoever does not answer in time is told later, like any other change.
    async fn announce(self: &Arc<Self>, e: &Entry, epoch: u64) -> Option<Announced<'_>> {
        let vm = e.vm();
        let shared = vm.settings.networks.iter().any(|c| matches!(&c.network, Network::Named { network, .. } if self.shared_id(network).is_some()));
        if !shared || self.ha.epoch_of(&vm) == Some(epoch) {
            return None;
        }
        self.ha.announced.lock().unwrap().insert(vm.id, epoch);
        let told = Announced(self, vm.id);
        let this = self.clone();
        // Apart, because an order to the network module is not left half done.
        let all = tokio::spawn(async move {
            if let Err(e) = this.sync_ports().await {
                eprintln!("Warning: cannot check the ports of the machines. {}", e.message);
            }
            this.tell_all().await;
        });
        let _ = tokio::time::timeout(TELL, all).await;
        Some(told)
    }

    pub async fn ha_shutdown(&self, id: u32, identity: Option<&str>) -> Result<()> {
        let e = self.entry(id)?;
        e.require_identity(identity)?;
        if e.runtime().is_none() {
            return Err(Error::conflict("It is not running"));
        }
        if e.ha.coming().is_some()
            && let Some(rt) = e.runtime()
        {
            // There is no guest to ask.
            e.ha.expect(Some(Off::Ended));
            return self.end_now(&e, rt.pid).await;
        }
        self.ask_to_leave(&e).await.map(|_| ())
    }

    /// Once it answers, it is off, and no order of that epoch or a lower one will start it. If its
    /// number is another machine's, that one goes on, but the epoch is closed all the same.
    pub async fn ha_stop(&self, id: u32, identity: Option<&str>, epoch: u64) -> Result<bool> {
        if self.ha.lost(id).is_some() {
            return self.end_unread(id, identity).await;
        }
        let _turn = self.ha.turn(id).await?;
        let Some(e) = self.entry(id).ok().filter(|e| e.require_identity(identity).is_ok()) else {
            // It may run here in a moment, without any order.
            if self.arriving().iter().any(|v| v.id == id) {
                return Err(Error::conflict("It is being moved here"));
            }
            let r = self.ha.of(id, None);
            if r.epoch > epoch {
                return Err(Error::conflict("It has a higher epoch"));
            }
            if r.epoch < epoch {
                let old = self.ha.records.lock().unwrap().get(&id).cloned().unwrap_or_default();
                self.ha.save(id, Record { epoch, ..old })?;
            }
            return Ok(false);
        };
        let r = self.record_of(&e);
        if r.epoch > epoch {
            return Err(Error::conflict("It has a higher epoch"));
        }
        if e.is_leaving() {
            return Err(Error::conflict("It is being moved"));
        }
        // It was ordered before it was let go, and it is not protected any more: it may be about to move.
        if r.epoch == epoch && !r.marked && e.runtime().is_some() && !e.ha.has_deadline() {
            return Err(Error::conflict("That epoch is closed"));
        }
        if r.epoch < epoch {
            self.change_record(&e, |r| r.epoch = epoch)?;
        }
        let mut ended = false;
        // A person may be starting it, if it was not marked. That ends sooner or later.
        for _ in 0..3 {
            if let Some(rt) = e.runtime() {
                println!("High availability ends machine {id} (process {}): it was ordered with epoch {epoch}", rt.pid);
            }
            ended |= self.end_whatever_runs(&e).await?;
            self.look_for_hidden(&e).await;
            if self.not_known(&e) {
                e.require_read()?;
            }
            if let Ok(_op) = tokio::time::timeout(TURN, e.op.lock()).await
                && e.runtime().is_none()
            {
                return Ok(ended);
            }
        }
        Err(anyhow::anyhow!("It is not known yet whether it is off").into())
    }

    /// Without asking the guest or QEMU.
    pub(super) async fn end_now(&self, e: &Entry, pid: u32) -> Result<()> {
        for i in 0..100 {
            if self.probe(pid).is_none() {
                self.clear_runtime(e, pid);
                return Ok(());
            }
            if i % 20 == 0 {
                e.we_end(pid);
                crate::process::send(pid, sysinfo::Signal::Kill);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(anyhow::anyhow!("QEMU process {pid} does not exit").into())
    }

    /// Another node runs it too. Stopped by QEMU itself, it would first write what it has in its memory on a disk that is no longer
    /// as it knows it, so it is its process that is stopped. It is not ended: a person may need what is in its memory.
    pub async fn ha_hold(&self, id: u32, identity: Option<&str>) -> Result<()> {
        let _turn = self.ha.turn(id).await?;
        let e = self.entry(id).map_err(|_| Error::conflict("It is not here"))?;
        e.require_identity(identity)?;
        let rt = e.runtime().ok_or_else(|| Error::conflict("It is not running"))?;
        if e.ha.has_deadline() || e.ha.coming().is_some() || e.is_leaving() {
            return Err(Error::conflict("It has a deadline, or it is being moved"));
        }
        // Without waiting for whatever is being done with it.
        self.freeze(rt.pid).await?;
        self.write_held(&e, rt.pid, true)?;
        eprintln!("Machine {id} is paused: another node started it while it ran here");
        self.refresh(&e).await;
        Ok(())
    }

    fn write_held(&self, e: &Entry, pid: u32, held: bool) -> Result<()> {
        let mut now = e.runtime.write().unwrap();
        let rt = now.as_mut().filter(|r| r.pid == pid).ok_or_else(|| Error::conflict("It is not running"))?;
        let changed = Runtime { held, ..rt.clone() };
        write_atomic(&self.vm_dir(e.vm().id).join("runtime.json"), &serde_json::to_vec(&changed)?)?;
        *rt = changed;
        Ok(())
    }

    /// Returns once it does nothing more.
    pub(super) async fn freeze(&self, pid: u32) -> Result<()> {
        let since = Instant::now();
        while self.probe(pid).is_some() {
            self.signal(pid, sysinfo::Signal::Stop)?;
            if is_frozen(pid) {
                return Ok(());
            }
            if since.elapsed() > FREEZE {
                return Err(anyhow::anyhow!("QEMU process {pid} does not stop: it waits for its drive").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err(Error::conflict("It is not running"))
    }

    fn signal(&self, pid: u32, what: sysinfo::Signal) -> Result<()> {
        if crate::process::send(pid, what) { Ok(()) } else { Err(anyhow::anyhow!("The signal could not be sent to QEMU process {pid}").into()) }
    }

    pub fn is_held(&self, id: u32) -> bool {
        self.entry(id).is_ok_and(|e| e.is_held())
    }

    /// A person wants the paused one to go on. If another node has had it since, what QEMU knows of its disk is no longer so.
    /// Whoever calls has made sure that nobody is about to start it.
    pub async fn let_held_go_on(&self, id: u32) -> Result<()> {
        let _turn = self.ha.turn(id).await?;
        let e = self.entry(id)?;
        let _op = self.power_turn_of(&e).await?;
        let Some(rt) = e.runtime().filter(|r| r.held) else { return Err(Error::conflict("It is not paused")) };
        let (r, identity) = (self.record_of(&e), e.vm().identity.unwrap_or_default());
        self.require_untouched(id, &identity, r.epoch).await?;
        self.require_no_other(id, &identity, r.shared.as_deref()).await?;
        // In this order, a server that ends halfway leaves it paused.
        self.signal(rt.pid, sysinfo::Signal::Continue)?;
        if let Err(err) = self.write_held(&e, rt.pid, false) {
            self.freeze(rt.pid).await?;
            return Err(err);
        }
        self.refresh(&e).await;
        Ok(())
    }

    pub async fn ha_free(self: &Arc<Self>, id: u32, identity: Option<&str>, epoch: u64) -> Result<bool> {
        let _turn = self.ha.turn(id).await?;
        let e = self.entry(id).ok().filter(|e| e.require_identity(identity).is_ok());
        let r = match &e {
            Some(e) => self.record_of(e),
            None => self.ha.records.lock().unwrap().get(&id).cloned().unwrap_or_default(),
        };
        if r.epoch > epoch {
            return Err(Error::conflict("It has a higher epoch"));
        }
        let Some(e) = e else {
            // An order from before the move must not erase its trace.
            if r.moved.is_none() || epoch > r.epoch {
                self.ha.save(id, Record { epoch, moved: None, marked: false, ..r })?;
            }
            return Ok(false);
        };
        if self.not_known(&e) {
            // Its guard would go on, and nobody would tell it anything.
            e.require_read()?;
        }
        // It would get its deadline afterwards.
        if e.ha.coming().is_some() {
            return Err(Error::conflict(STARTING));
        }
        if r.marked && e.runtime().is_none() && !self.is_hidden(&e) {
            // From then on a person could start it.
            self.require_no_other(id, &r.identity, r.shared.as_deref()).await?;
        }
        let dir = self.vm_dir(id);
        // RULE: first its guard lets go. Once it is written that it is not protected nobody can move its deadline, and one that was
        // well would end. This is only asked when no other node may start it, so it can go on without one meanwhile.
        if let Some(rt) = e.runtime() {
            let ask = async {
                #[cfg(test)]
                tests::before_letting_go(&self.data).await;
                guard::ask(&dir, guard::Ask::Release).await
            };
            let since = std::time::Instant::now();
            let told = tokio::time::timeout(RELEASE, ask).await.unwrap_or_else(|_| Err(anyhow::anyhow!("the guard of the machine does not answer")));
            let took = since.elapsed().as_millis();
            let told = told.map_err(|err| {
                eprintln!("Machine {id} stays protected (epoch {}): its guard was asked to let go of process {}, and after {took} ms it had not: {err:#}", r.epoch, rt.pid);
                Error::conflict(NOT_LET_GO)
            })?;
            println!("Machine {id} is not protected any more (epoch {epoch}): its guard let go of process {} in {took} ms", rt.pid);
            if told.is_none_or(|t| t.pid == rt.pid) {
                *e.ha.until.lock().unwrap() = None;
            }
        }
        if r.marked && e.runtime().is_some() {
            e.ha.freed.store(true, Ordering::SeqCst);
        }
        self.change_record(&e, |r| (r.marked, r.epoch, r.due, r.known, r.known_groups, r.odd, r.lost, r.tpm_waits) = (false, epoch, None, 0, 0, false, None, false))?;
        guard::forget_release(&dir);
        let (this, was) = (self.clone(), r.marked);
        tokio::spawn(async move {
            *e.ha.told.trouble.lock().unwrap() = None;
            this.untell_after(&e, &r.identity).await;
            // One that is being written says afterwards that it is shared, and nobody would look at it again.
            drop(e.ha.copied.lock().await);
            this.check_owner(&e).await;
        });
        Ok(was)
    }

    /// Returns once it has begun: the list says how it goes. If it does not begin there is no task, and whoever
    /// asked keeps only the last reason.
    pub async fn ha_migrate(self: &Arc<Self>, tasks: &Arc<Tasks>, id: u32, identity: Option<&str>, to: u64, name: &str) -> Result<()> {
        let begun = self.begin_leaving(tasks, id, identity, to, name).await;
        if let Err(err) = &begun {
            eprintln!("Machine {id} does not begin to move to {name}: {}", err.message);
        }
        begun
    }

    async fn begin_leaving(self: &Arc<Self>, tasks: &Arc<Tasks>, id: u32, identity: Option<&str>, to: u64, name: &str) -> Result<()> {
        let _turn = self.ha.turn(id).await?;
        let e = self.entry(id).map_err(|_| Error::conflict("It is not here"))?;
        e.require_identity(identity)?;
        let r = self.record_of(&e);
        if r.marked || e.ha.has_deadline() {
            return Err(Error::conflict("It has a deadline: remove it first"));
        }
        if e.runtime().is_none() || e.is_leaving() {
            return Err(Error::conflict("It is not running, or it is already being moved"));
        }
        e.require_unheld()?;
        let node = self.paired(name)?.fingerprint;
        self.change_record(&e, |r| {
            (r.leaving, r.note, r.moved) = (Some((to, node.clone())), String::new(), None);
            // Those of its last end.
            (r.why, r.starved) = (Off::Idle, false);
        })?;
        e.ha.freed.store(true, Ordering::SeqCst);
        e.ha.departing.store(true, Ordering::SeqCst);
        let this = self.clone();
        tasks.spawn("move by high availability", Some(id), "oxhive", async move {
            let done = this.migrate(id, Trip { node, limit_mib: None, patience_secs: None, pause_ms: None, never_slow: false, location: None, disks: Some(super::migrate::Disks::Stay), anyway: true, lose: true, risk: false }).await;
            // It may have left and be off there: then its record is not of this node.
            if let Err(err) = &done && this.entry(id).is_ok() {
                let settled = e.require_here().is_ok();
                let _ = this.change_record(&e, |r| {
                    // How it ended says more than what the move saw of it.
                    if r.why == Off::Idle {
                        r.note = err.message.clone();
                    }
                    if settled {
                        r.leaving = None;
                    }
                });
            }
            e.ha.departing.store(false, Ordering::SeqCst);
            done
        });
        Ok(())
    }

    /// Its node died while high availability moved it. Starting it here would leave it without protection
    /// until it could leave again: `oxhive-ha` marks it while it is off, and another node starts it. Told
    /// once, as it may have lost its protection since.
    pub(super) fn died_leaving(&self, e: &Entry) -> bool {
        let left = e.runtime().is_none() && self.record_of(e).leaving.is_some();
        // Until it is known where it is, whoever finds out needs it.
        if left && !e.is_leaving() {
            let _ = self.change_record(e, |r| r.leaving = None);
        }
        left
    }

    #[cfg(test)]
    pub(super) fn was_leaving(&self, id: u32) {
        self.change_record(&self.entry(id).unwrap(), |r| r.leaving = Some((2, "n2".into()))).unwrap();
    }

    // ---- What others tell ----

    /// While other nodes may start it, they have to find its disks where they were told.
    pub(super) fn require_unshared(&self, e: &Entry) -> Result<()> {
        if e.ha.is_marked() && self.record_of(e).shared.is_some() {
            return Err(Error::conflict("Other nodes may start this machine from where its disks are: remove its protection before moving them"));
        }
        Ok(())
    }

    /// Before a machine goes to another node, whoever asked for it.
    pub(super) async fn may_leave(&self, e: &Entry) -> Result<()> {
        if e.ha.is_marked() {
            return Err(Error::conflict("This machine is protected by high availability: move it by putting this node in maintenance, or remove its protection first"));
        }
        if let Some(why) = self.site_objection(e.vm().id) {
            return Err(Error::conflict(why));
        }
        self.withdraw(e).await
    }

    /// It is already another node's, and everything about it here is about to go.
    pub(super) fn has_left(&self, id: u32, node: &str) {
        let Ok(e) = self.entry(id) else { return };
        let (vm, r) = (e.vm(), self.record_of(&e));
        let trace = |(to, _): (u64, String)| Trace { to, name: vm.settings.name.clone(), cpu: vm.settings.cores, memory_mib: vm.settings.memory_mib };
        let moved = r.leaving.clone().filter(|(_, n)| n == node).map(trace);
        if (moved.is_some() || r.shared.is_some())
            && let Err(e) = self.ha.save(id, Record { moved, leaving: None, shared: None, marked: false, ..r })
        {
            eprintln!("Warning: machine {id}: {}", e.message);
        }
    }

    /// Its QEMU is gone: why, as far as it can be known.
    pub(super) fn has_ended(&self, e: &Entry, pid: Option<u32>, proof: Option<By>) {
        let late = e.ha.has_passed();
        e.ha.until.lock().unwrap().take();
        let hint = e.ha.hint.lock().unwrap().take();
        let back = e.guest.returning.load(Ordering::SeqCst);
        let why = match (back || late, e.ha.is_marked()) {
            (true, true) => Off::Ended,
            // Nobody was renewing it any more: it was being let go.
            (true, false) if late => Off::Idle,
            (true, false) => Off::Ended,
            (false, _) => hint.unwrap_or(Off::Crashed),
        };
        // From a server before this one, only its record says that it was being moved.
        let leaving = self.record_of(e).leaving.is_some();
        let freed = e.ha.freed.swap(false, Ordering::SeqCst) || leaving;
        // After a move that went well it is Oxhive that ends it here.
        if !e.ha.is_marked() && (!freed || pid.is_some_and(|p| e.is_ended_by_us(p))) {
            return;
        }
        if late {
            self.tell(actions::DEADLINE, e.vm().id, None);
        }
        let log = || {
            let said = last_lines(&super::end_of(&self.vm_dir(e.vm().id).join("qemu.log")));
            match pid.and_then(|p| e.how_it_ended(p)) {
                Some(how) if said.is_empty() => format!("QEMU ended ({how}) and wrote nothing"),
                Some(how) => format!("QEMU ended ({how}). The last that it wrote: {said}"),
                None => said,
            }
        };
        let proof = proof.filter(|_| why == Off::Crashed);
        let note = match proof {
            Some(by) => in_note(by),
            None if why == Off::Crashed => log(),
            None if why == Off::Idle => "its deadline passed before its guard had let it go, so the guard ended it".into(),
            None => String::new(),
        };
        if let Err(err) = self.change_record(e, |r| {
            (r.why, r.starved, r.note) = (why, proof.is_some_and(By::starved), note);
            r.crashes = lately(std::mem::take(&mut r.crashes));
            // The other has an alert of its own.
            if why == Off::Crashed && !r.starved && (r.marked || leaving) {
                r.crashes.push(crate::tasks::now());
            }
        }) {
            eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
        }
    }

    /// The proof may come after it was told as a crash. If it runs again, it is too late.
    pub(super) fn starved_late(&self, e: &Entry, by: By) {
        let r = self.record_of(e);
        if e.runtime().is_some() || r.why != Off::Crashed || r.starved {
            return;
        }
        if let Err(err) = self.change_record(e, |r| {
            (r.starved, r.note) = (true, in_note(by));
            r.crashes.pop();
        }) {
            eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
        }
    }

    /// Of a machine that a previous server left running.
    pub(super) async fn adopt_guard(&self, e: &Entry) {
        let (Some(rt), dir) = (e.runtime(), self.vm_dir(e.vm().id)) else { return self.look_for_hidden(e).await };
        for _ in 0..3 {
            match guard::ask(&dir, guard::Ask::Status).await {
                Ok(Some(t)) if t.pid == rt.pid => {
                    *e.ha.until.lock().unwrap() = Some(t.until);
                    return;
                }
                // The previous server ended between hearing that its guard let go and writing it. Nobody else may start it.
                Ok(None) if e.ha.is_marked() && guard::has_let_go(&dir, rt.pid) => {
                    match self.change_record(e, |r| r.marked = false) {
                        Ok(_) => guard::forget_release(&dir),
                        Err(err) => eprintln!("Warning: machine {}: {}", e.vm().id, err.message),
                    }
                    return;
                }
                // The previous server ended between starting it and giving it a guard: its guest
                // has not run yet, and must not.
                Ok(_) if e.ha.is_marked() => {
                    eprintln!("Machine {} is protected but has no guard: ending it", e.vm().id);
                    e.ha.expect(Some(Off::Ended));
                    if let Err(err) = self.end_now(e, rt.pid).await {
                        eprintln!("Warning: {}", err.message);
                    }
                    return;
                }
                Ok(_) => return,
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests;
