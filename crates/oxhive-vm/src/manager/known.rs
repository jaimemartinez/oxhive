//! What the cluster knows of each protected machine: who has access to it because of what was accepted, in which groups
//! of the networks it is, and which is the configuration that its node left beside the disks. It is in a record of the cluster, `copy-NUMBER`, and not beside the
//! disks, because only a node of the cluster can write there, and any of them reads it with the others dead.
//!
//! The node that has the machine writes it. The one that starts it afterwards writes it again with its own epoch before
//! believing it: from then on, whatever the one before still has on its way is refused by the version of the record.
//! Nothing here is waited for by a start, and nothing here prevents one.
//!
//! What was taken off on a node that nobody could hear is told when it is back, in `copy-off-NUMBER-SERVER`.

use super::net_groups::{Names, Trust};
use super::tags::{Marks, newest};
use super::*;
use crate::audit::actions;
use std::pin::Pin;

const PREFIX: &str = "copy-";
const OFF: &str = "copy-off-";
/// With the id of a node of the cluster: it has a version that writes these records.
const KNOWS: &str = "copy-knows-";
/// Of `oxhive-ha`: one for each protected machine.
const PROTECTED: &str = "ha-vm-";
/// Of the 2 MiB that all the records of the cluster may take, high availability always has the other half.
const ROOM: usize = 1 << 20;
const PLACES: usize = 4096;
/// Past this only what is short goes in it, so that a changed configuration is still noticed.
const ROOM_FOR_ACCESS: usize = ROOM / 8 * 7;
const EACH: usize = 4096;
/// For whoever decides something and wants to know whether the cluster knows it.
const HEARD: Duration = Duration::from_secs(3);
const FILE: &str = "taken-off.json";

type Later<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Some of the records, all from the same moment.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Look {
    /// Of this node in the cluster.
    pub id: u64,
    pub applied: u64,
    /// The entry since which the cluster goes on alone, or 0: what is from before may be old.
    #[serde(default)]
    pub alone: u64,
    /// Whether some node of the cluster has a version that does not write these records.
    #[serde(default)]
    pub older: bool,
    /// How many of these there are of all the machines, and what they take.
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub bytes: usize,
    pub records: BTreeMap<String, Kept>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Kept {
    #[serde(default)]
    pub value: String,
    pub version: u64,
}

/// Where the cluster keeps them.
pub trait Shelf: Send + Sync {
    /// Those whose name begins so.
    fn look<'a>(&'a self, prefix: &'a str, names: bool) -> Later<'a, anyhow::Result<Look>>;
    /// The version it has now, or `None` if it was no longer at `expect`. Without a value, it is deleted.
    fn put<'a>(&'a self, key: &'a str, value: Option<String>, expect: u64) -> Later<'a, anyhow::Result<Option<u64>>>;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Rights {
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Marks>,
    /// `None` if whoever wrote it did not know them.
    #[serde(skip_serializing_if = "Option::is_none")]
    groups: Option<Marks>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Slip {
    identity: String,
    /// The one of the configuration beside its disks.
    epoch: u64,
    /// Server id of who writes it.
    node: String,
    name: String,
    /// `None` if there was no room for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    access: Option<Rights>,
    /// Digest of that configuration, or empty if it is not known.
    file: String,
    /// While what the one before had is being taken: the epoch of the configuration that it left.
    #[serde(skip_serializing_if = "Option::is_none")]
    taking: Option<u64>,
    /// Since when (Unix seconds) that configuration is older than the machine, because the last changes could not be written there.
    #[serde(skip_serializing_if = "Option::is_none")]
    behind: Option<u64>,
    /// `Look::alone` when it was written.
    #[serde(skip_serializing_if = "is_zero")]
    alone: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What is still to be read about a machine that was started from the configuration that another node left.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Due {
    pub(super) epoch: u64,
    pub(super) file: String,
    /// Whoever wrote it also tells the cluster. Older versions do not.
    pub(super) tells: bool,
    pub(super) from: String,
    /// Those that the configuration names. It only serves to say which ones they were.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) groups: Option<Value>,
}

/// Of a machine that is here.
#[derive(Default)]
pub(super) struct Told {
    /// Epoch and digest of the last configuration that was left beside its disks.
    pub(super) file: Mutex<Option<(u64, String)>>,
    /// What the cluster has of it, and its version.
    last: tokio::sync::Mutex<Option<(Slip, u64)>>,
    /// Why the cluster does not know the last of it.
    pub(super) trouble: Mutex<Option<String>>,
}

#[derive(Default)]
pub(super) struct Known {
    shelf: std::sync::OnceLock<Box<dyn Shelf>>,
    turn: Mutex<()>,
    /// How full it was the last time, from 0 to 1.
    full: Mutex<f64>,
    /// Records of machines that nobody protects, and since when.
    strays: Mutex<BTreeMap<String, (u64, Instant)>>,
}

/// What was taken off here of a machine that another node has by now, and the cluster does not know yet.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Off {
    identity: String,
    name: String,
    tags: Marks,
    groups: Marks,
    /// Why it could not be said the last time.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Given(Rights),
    /// Why nothing that it says counts.
    Nothing(&'static str),
}

/// What counts of what the cluster has for a machine started from the configuration `due`, and whether that configuration
/// is not the one that the cluster knows, or not the last one that the machine had.
fn judge(slip: Option<&(Slip, u64)>, due: &Due, look: &Look) -> (Verdict, bool) {
    let Some((s, version)) = slip else { return (Verdict::Nothing("the cluster has nothing written about it"), false) };
    // The epoch first: an older version leaves the configuration and does not tell the cluster. Only while there is one:
    // with none, a file that says so was not written by any node.
    let ahead = due.epoch > s.epoch;
    let odd = if ahead { !look.older && !due.tells } else { !s.file.is_empty() && (due.epoch < s.epoch || due.file != s.file) };
    let verdict = if *version <= look.alone {
        Verdict::Nothing("the cluster went on alone after that, and what it has may be old")
    } else if ahead && look.older {
        // Whatever the file says of itself: anybody who writes there could say it.
        Verdict::Nothing("some node of the cluster has an older version, and what that one may have taken off is not known")
    } else if odd && ahead {
        Verdict::Nothing("the configuration that was found says that an older version wrote it, and no node has one")
    } else {
        s.access.clone().map_or(Verdict::Nothing("there was no room for it in the cluster"), Verdict::Given)
    };
    // What it says of who has access is as good as ever.
    (verdict, odd || s.behind.is_some() && due.epoch == s.epoch)
}

fn read(k: &Kept, identity: &str) -> Option<(Slip, u64)> {
    // The number may have been of another machine.
    serde_json::from_str::<Slip>(&k.value).ok().filter(|s| s.identity == identity && !identity.is_empty()).map(|s| (s, k.version))
}

/// As much of it as there is room for, besides what the others take.
fn trim(mut s: Slip, others: (usize, usize)) -> Option<String> {
    let fits = |v: &String, room: usize| v.len() <= EACH && others.1 + v.len() <= room && others.0 < PLACES;
    let mut whole = serde_json::to_string(&s).ok()?;
    // What was taken off long ago is the least that has to be remembered.
    while whole.len() > EACH && let Some(a) = &mut s.access {
        let old = [&mut a.tags, &mut a.groups].into_iter().flatten().filter_map(|m| Some((m.iter().filter(|(_, x)| !x.on).map(|(n, x)| (x.rev, n.clone())).min()?, m))).min_by_key(|(x, _)| x.0);
        let Some(((_, name), marks)) = old else { break };
        marks.remove(&name);
        whole = serde_json::to_string(&s).ok()?;
    }
    if fits(&whole, ROOM_FOR_ACCESS) {
        return Some(whole);
    }
    s.access = None;
    serde_json::to_string(&s).ok().filter(|v| fits(v, ROOM))
}

fn on(marks: &Marks) -> Names {
    marks.iter().filter(|(_, m)| m.on).map(|(n, _)| n.clone()).collect()
}

fn what<'a>(tags: impl Iterator<Item = &'a String>, groups: impl Iterator<Item = &'a String>) -> String {
    let list = |name, l: Vec<&str>| (!l.is_empty()).then(|| format!("{name} {}", l.join(", ")));
    let all = [list("tags", tags.map(String::as_str).collect()), list("groups of networks", groups.map(String::as_str).collect())];
    all.into_iter().flatten().collect::<Vec<_>>().join("; ")
}

fn number(key: &str) -> Option<u32> {
    let rest = key.strip_prefix(OFF).and_then(|r| r.split('-').next()).or_else(|| key.strip_prefix(PREFIX))?;
    rest.parse().ok()
}

impl Manager {
    pub fn follow_shelf(&self, shelf: Box<dyn Shelf>) {
        let _ = self.known.shelf.set(shelf);
    }

    /// While it is so, what was accepted of the machine is only in the cluster.
    pub(super) fn is_due(&self, vm: &Vm) -> bool {
        self.ha.of(vm.id, vm.identity.as_deref()).due.is_some()
    }

    /// Whether the cluster knows all of it. It can be called at any time.
    pub(super) async fn tell_cluster(self: &Arc<Self>, e: &Arc<Entry>) -> bool {
        let Some(shelf) = self.known.shelf.get() else { return true };
        let r = self.record_of(e);
        if !r.marked || e.require_read().is_err() {
            return true;
        }
        let mut last = e.ha.told.last.lock().await;
        // Its protection may have been taken away while this waited, and then what the cluster knew of it is deleted already.
        if !self.record_of(e).marked {
            return true;
        }
        let done = async {
            if let Some(due) = self.record_of(e).due {
                *last = self.take_access(shelf.as_ref(), e, due).await?;
            }
            self.write_slip(shelf.as_ref(), e, &mut last).await
        };
        let trouble = done.await.err().map(|e| format!("{e:#}"));
        let known = trouble.is_none();
        *e.ha.told.trouble.lock().unwrap() = trouble;
        known
    }

    /// The groups that it is in, over what the cluster has of it, which another node may have written.
    /// `None` if that was never known.
    fn groups_now(&self, vm: &Vm, r: &super::ha::Record, there: Option<&Marks>) -> Option<Marks> {
        let mut marks = r.groups.clone();
        for (g, m) in there.into_iter().flatten() {
            if marks.get(g).is_none_or(|x| x.rev < m.rev) {
                marks.insert(g.clone(), m.clone());
            }
        }
        let mut names = match self.groups_of(vm) {
            Some(n) => n,
            None if !net_groups::has_card(vm) => Names::new(),
            // The module does not say it now.
            None => return (there.is_some() || !marks.is_empty()).then_some(marks),
        };
        // Those that this node does not have go on with it to one that does, if it was the cluster who said them.
        let left = self.left_groups().remove(&vm.id).into_iter().flat_map(|l| l.groups);
        names.extend(left.filter(|g| marks.get(g).is_some_and(|m| m.on)));
        let used = names.iter().map(|n| (n.clone(), true)).collect();
        tags::match_with(&mut marks, &used, &names.into_iter().collect::<Vec<_>>(), "", &tags::this_node(), now());
        Some(marks)
    }

    fn slip_of(&self, e: &Entry, alone: u64, there: Option<&Rights>) -> (Slip, u64) {
        let (vm, r) = (e.vm(), self.record_of(e));
        let marks = self.marks_of(&vm, "").map(|(m, _)| m);
        let rev = marks.iter().map(newest).max().unwrap_or(0);
        let (epoch, file) = e.ha.told.file.lock().unwrap().clone().unwrap_or((r.epoch, String::new()));
        // With names of tags, of groups and of who accepted them, and nothing else.
        let access = Rights { tags: marks, groups: self.groups_now(&vm, &r, there.and_then(|a| a.groups.as_ref())) };
        (Slip { identity: r.identity, epoch, node: self.storage.server().into(), name: tags::this_node(), access: Some(access), file, taking: None, behind: e.ha.behind.lock().unwrap().as_ref().map(|b| b.0), alone }, rev)
    }

    async fn write_slip(self: &Arc<Self>, shelf: &dyn Shelf, e: &Arc<Entry>, last: &mut Option<(Slip, u64)>) -> anyhow::Result<()> {
        let (id, key) = (e.vm().id, format!("{PREFIX}{}", e.vm().id));
        if let Some((had, _)) = last.as_ref() && self.slip_of(e, had.alone, had.access.as_ref()).0 == *had {
            return Ok(());
        }
        for _ in 0..5 {
            let look = shelf.look(&key, false).await?;
            let there = look.records.get(&key);
            let mine = there.and_then(|k| read(k, &self.record_of(e).identity));
            let (mut slip, rev) = self.slip_of(e, look.alone, mine.as_ref().and_then(|(s, _)| s.access.as_ref()));
            if let Some((s, _)) = &mine {
                anyhow::ensure!(s.epoch <= slip.epoch, "{} has the machine now", s.name);
                if slip.file.is_empty() && s.epoch == slip.epoch && s.node == slip.node {
                    slip.file.clone_from(&s.file);
                }
            }
            let own = there.map_or(0, |k| k.value.len());
            let others = (look.count - usize::from(there.is_some()), look.bytes.saturating_sub(own));
            *self.known.full.lock().unwrap() = (look.bytes as f64 / ROOM_FOR_ACCESS as f64).max(look.count as f64 / PLACES as f64);
            let value = trim(slip.clone(), others).context("there is no room for it in the cluster")?;
            let version = match there {
                Some(k) if k.value == value => k.version,
                _ => match shelf.put(&key, Some(value.clone()), there.map_or(look.applied, |k| k.version)).await? {
                    Some(v) => v,
                    None => continue,
                },
            };
            let groups = slip.access.as_ref().and_then(|a| a.groups.clone()).unwrap_or_default();
            let (r, top) = (self.record_of(e), newest(&groups));
            if r.known < rev || r.known_groups != top || r.groups != groups {
                self.change_record(e, |r| (r.known, r.known_groups, r.groups) = (r.known.max(rev), top, groups)).map_err(|e| anyhow::anyhow!(e.message))?;
            }
            anyhow::ensure!(serde_json::from_str::<Slip>(&value)?.access.is_some(), "there is no room in the cluster for who has access to machine {id}, so it does not go with it if this node fails");
            // What it is now, although it may have changed meanwhile: then it is told again.
            *last = Some((slip, version));
            return Ok(());
        }
        anyhow::bail!("somebody else keeps changing it in the cluster")
    }

    /// Of a machine that was started here from the configuration that another node left.
    async fn take_access(self: &Arc<Self>, shelf: &dyn Shelf, e: &Arc<Entry>, due: Due) -> anyhow::Result<Option<(Slip, u64)>> {
        let (vm, r) = (e.vm(), self.record_of(e));
        let key = format!("{PREFIX}{}", vm.id);
        let plain = |e: Error| anyhow::anyhow!(e.message);
        for _ in 0..20 {
            let look = shelf.look(&key, false).await?;
            // The epoch is the entry of the lease: what is from before it is what the one before had.
            if look.applied < r.epoch {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            let there = look.records.get(&key);
            let slip = there.and_then(|k| read(k, &r.identity));
            let me = self.storage.server();
            // Halfway the last time: it was already judged, and only what it replaced counts.
            let again = slip.as_ref().filter(|(s, _)| s.node == me && s.taking == Some(due.epoch)).map(|(s, _)| s.access.clone());
            let (verdict, odd) = match again {
                Some(access) => (access.map_or(Verdict::Nothing("what the cluster had of it did not count"), Verdict::Given), false),
                None => {
                    anyhow::ensure!(slip.as_ref().is_none_or(|(s, _)| s.epoch <= r.epoch), "another node has the machine now");
                    let (verdict, odd) = judge(slip.as_ref(), &due, &look);
                    if odd {
                        // Before anything that would make it look right.
                        self.change_record(e, |r| r.odd = true).map_err(plain)?;
                    }
                    let access = if let Verdict::Given(a) = &verdict { Some(a.clone()) } else { None };
                    let mine = Slip { identity: r.identity.clone(), epoch: r.epoch, node: me.into(), name: tags::this_node(), access, file: String::new(), taking: Some(due.epoch), behind: None, alone: look.alone };
                    if shelf.put(&key, Some(serde_json::to_string(&mine)?), there.map_or(look.applied, |k| k.version)).await?.is_none() {
                        continue;
                    }
                    (verdict, odd)
                }
            };
            let (had, why) = match verdict {
                Verdict::Given(a) => (a, None),
                Verdict::Nothing(why) => (Rights::default(), Some(why)),
            };
            self.take_tags_of(&vm, &due.from, Some(&json!(had.tags.unwrap_or_default())), true, true).await;
            let groups = tags::join(&r.groups, had.groups.as_ref().unwrap_or(&Marks::new()));
            // It was in none since it was taken: whatever it is in now, somebody decided it here.
            let here = self.groups_of(&vm).unwrap_or_default();
            match had.groups {
                Some(_) => self.take_groups(&vm, &due.from, Some(&json!(on(&groups))), Trust::Kin),
                None => self.take_groups(&vm, &due.from, due.groups.as_ref(), Trust::Copy),
            }
            self.keep_groups(vm.id, here);
            let waiting = self.waiting_tags(&vm);
            let lost = why.filter(|_| !waiting.is_empty());
            self.change_record(e, |r| (r.due, r.lost, r.groups) = (None, lost.map(Into::into), groups)).map_err(plain)?;
            let said = self.groups_said(vm.id).await;
            if !said.is_empty() {
                self.write_down(actions::GROUPS_CAME, vm.id, &[("by", &due.from), ("said", &said.join(". "))]);
            }
            if odd {
                self.write_down(actions::COPY_CHANGED, vm.id, &[("by", &due.from)]);
            }
            if let Some(why) = lost {
                self.write_down(actions::ACCESS_LOST, vm.id, &[("by", &due.from), ("tags", &waiting.join(", ")), ("why", why)]);
            }
            return Ok(None);
        }
        anyhow::bail!("this node does not have yet all that the cluster wrote")
    }

    fn write_down(&self, action: &str, id: u32, fields: &[(&'static str, &str)]) {
        let Some(audit) = self.ha.audit.get().cloned() else { return };
        let mut d = crate::audit::Draft { vm: Some(audit.machine(id)), ..crate::audit::Draft::new(action, crate::audit::Actor::Ha) };
        for (k, v) in fields {
            d = d.field(k, *v);
        }
        tokio::spawn(async move { audit.event(d, crate::audit::Outcome::Ok).await });
    }

    pub(super) fn tell_cluster_soon(self: &Arc<Self>, e: &Arc<Entry>) {
        let (this, e) = (self.clone(), e.clone());
        tokio::spawn(async move { this.tell_cluster(&e).await });
    }

    /// After somebody decided about access: it is waited for a little, so that who asked knows whether it holds.
    pub async fn settle_access(self: &Arc<Self>) {
        let all: Vec<_> = self.entries().into_iter().filter(|e| e.ha.is_marked()).collect();
        let work = async {
            for e in &all {
                self.tell_cluster(e).await;
            }
        };
        if tokio::time::timeout(HEARD, work).await.is_err() {
            for e in &all {
                if let Ok(None) = e.ha.told.last.try_lock().map(|l| l.as_ref().map(|_| ())) {
                    e.ha.told.trouble.lock().unwrap().get_or_insert("the cluster does not answer in time".into());
                }
            }
        }
    }

    /// What the cluster does not know of who has access here: if this node failed now, what counts would be older.
    pub fn access_untold(&self) -> Vec<Value> {
        let here = self.entries().into_iter().filter(|e| e.ha.is_marked()).filter_map(|e| {
            let why = e.ha.told.trouble.lock().unwrap().clone()?;
            Some(json!({ "machine": e.vm().id, "name": e.vm().settings.name, "why": why }))
        });
        let gone = self.taken_off().unwrap_or_default();
        here.chain(gone.into_iter().map(|(id, o)| json!({ "machine": id, "name": o.name, "tags": o.tags.keys().collect::<Vec<_>>(), "groups": o.groups.keys().collect::<Vec<_>>(), "why": o.why, "gone": true }))).collect()
    }

    /// Whether what is decided now would reach the other nodes, for whoever is about to do it.
    pub async fn cut_off(&self) -> Option<String> {
        let shelf = self.known.shelf.get().filter(|_| self.entries().iter().any(|e| e.ha.is_marked()))?;
        // Writing is what needs the majority, not reading.
        let ask = async {
            // What is not there is deleted: no machine has that number.
            shelf.put("copy-0", None, 0).await.map(drop)
        };
        match tokio::time::timeout(HEARD, ask).await {
            Ok(r) => r.err().map(|e| format!("{e:#}")),
            Err(_) => Some("the cluster does not answer in time".into()),
        }
    }

    /// For the alerts: how full it is, from 0 to 1.
    pub fn shelf_full(&self) -> f64 {
        *self.known.full.lock().unwrap()
    }

    /// Why the other nodes would start it as it was before its last changes, if it is not a matter of a moment.
    pub fn behind_of(&self, id: u32) -> Option<String> {
        let e = self.entry(id).ok().filter(|e| e.ha.is_marked())?;
        e.ha.behind.lock().unwrap().clone().filter(|(since, _)| crate::tasks::now().saturating_sub(*since) >= 60).map(|(_, why)| why)
    }

    /// For the alerts of a machine: whether its configuration was not the one the cluster knew, and why it is without access.
    pub fn known_of(&self, id: u32) -> (bool, Option<String>) {
        let Ok(e) = self.entry(id) else { return (false, None) };
        let r = self.record_of(&e);
        (r.odd, r.lost.filter(|_| !self.waiting_tags(&e.vm()).is_empty()))
    }

    /// Whether it is without its access and its groups because the cluster has not been read yet.
    pub fn access_unread(&self, id: u32) -> bool {
        self.entry(id).is_ok_and(|e| self.record_of(&e).due.is_some() && (net_groups::has_card(&e.vm()) || !self.waiting_tags(&e.vm()).is_empty()))
    }

    /// As `untell`, once what was being told of it already is written, which would stay there.
    pub(super) async fn untell_after(&self, e: &Entry, identity: &str) {
        let _last = e.ha.told.last.lock().await;
        self.untell(e.vm().id, identity).await;
    }

    /// Nobody protects it any more: whatever had its number later must not find anything.
    pub(super) async fn untell(&self, id: u32, identity: &str) {
        let Some(shelf) = self.known.shelf.get() else { return };
        let key = format!("{PREFIX}{id}");
        let done = async {
            for _ in 0..5 {
                let look = shelf.look(&key, false).await?;
                let Some(k) = look.records.get(&key) else { return Ok(()) };
                if read(k, identity).is_none_or(|(s, _)| s.node != self.storage.server()) || shelf.put(&key, None, k.version).await?.is_some() {
                    return Ok(());
                }
            }
            anyhow::Ok(())
        };
        if let Err(e) = done.await {
            // `sweep` does it later.
            eprintln!("Warning: what the cluster knows of machine {id} was not deleted: {e:#}");
        }
    }

    // ---- What was taken off while nobody heard ----

    fn taken_off(&self) -> anyhow::Result<BTreeMap<u32, Off>> {
        let file = self.data.join(FILE);
        match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("damaged file: {}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.into()),
        }
    }

    fn change_taken_off(&self, change: impl FnOnce(&mut BTreeMap<u32, Off>)) -> anyhow::Result<()> {
        let _one = self.known.turn.lock().unwrap();
        let mut all = self.taken_off()?;
        change(&mut all);
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&all)?)?;
        Ok(())
    }

    /// The machine is another node's by now. What was taken off here, and the cluster never knew, is still to be said.
    pub(super) fn keep_taken_off(&self, vm: &Vm) {
        let r = self.ha.of(vm.id, vm.identity.as_deref());
        // Without having read what it brought, nothing was decided here.
        if self.known.shelf.get().is_none() || r.due.is_some() {
            return;
        }
        let off = |marks: Option<Marks>, known| marks.unwrap_or_default().into_iter().filter(|(_, m)| !m.on && m.rev > known).collect::<Marks>();
        let tags = off(self.marks_of(vm, "").map(|(m, _)| m), r.known);
        let groups = off(self.groups_now(vm, &r, None), r.known_groups);
        if tags.is_empty() && groups.is_empty() {
            return;
        }
        let off = Off { identity: r.identity, name: vm.settings.name.clone(), tags, groups, why: None };
        if let Err(e) = self.change_taken_off(|all| drop(all.insert(vm.id, off))) {
            eprintln!("Warning: what was taken off of machine {} here has to be taken off again on the node that has it: {e:#}", vm.id);
        }
    }

    async fn say_taken_off(&self, shelf: &dyn Shelf) -> anyhow::Result<()> {
        for (id, off) in self.taken_off()? {
            // Each node its own: one does not write over another's.
            let server: String = self.storage.server().chars().filter(char::is_ascii_alphanumeric).take(32).collect();
            let key = format!("{OFF}{id}-{server}");
            let value = serde_json::to_string(&json!({ "identity": off.identity, "name": tags::this_node(), "tags": off.tags, "groups": off.groups }))?;
            let said = async {
                let look = shelf.look(&key, false).await?;
                let there = look.records.get(&key);
                anyhow::ensure!(there.is_some() || look.bytes + value.len() <= ROOM && look.count < PLACES, "there is no room for it in the cluster");
                anyhow::ensure!(shelf.put(&key, Some(value.clone()), there.map_or(look.applied, |k| k.version)).await?.is_some(), "somebody else keeps changing it in the cluster");
                Ok(())
            };
            match said.await {
                Ok(()) => {
                    self.change_taken_off(|all| drop(all.remove(&id)))?;
                    self.write_down(actions::OFF_SAID, id, &[("what", &what(off.tags.keys(), off.groups.keys()))]);
                }
                Err(e) => {
                    let why = Some(format!("{e:#}"));
                    if off.why != why {
                        self.change_taken_off(|all| all.entry(id).and_modify(|o| o.why = why).or_default().identity.clone_from(&off.identity))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// What another node took off of a machine that is here now.
    async fn hear_taken_off(self: &Arc<Self>, shelf: &dyn Shelf) -> anyhow::Result<()> {
        for (key, k) in shelf.look(OFF, false).await?.records {
            let Some(e) = number(&key).and_then(|id| self.entry(id).ok()) else { continue };
            let (vm, r) = (e.vm(), self.record_of(&e));
            if !r.marked || r.due.is_some() {
                continue;
            }
            let v: Value = serde_json::from_str(&k.value).unwrap_or_default();
            if v["identity"].as_str() == Some(r.identity.as_str()) {
                // Only of the one that has it: one that was cut off may have it too, and its turn is over.
                let copy = format!("{PREFIX}{}", vm.id);
                if shelf.look(&copy, false).await?.records.get(&copy).and_then(|k| read(k, &r.identity)).is_none_or(|(s, _)| s.node != self.storage.server()) {
                    continue;
                }
                let gone = self.take_off(&vm, &v["tags"])?;
                let groups = self.take_out_groups(&e, &v)?;
                if !gone.is_empty() || !groups.is_empty() {
                    let by: String = v["name"].as_str().unwrap_or("another node").chars().filter(|c| !c.is_control()).take(64).collect();
                    self.write_down(actions::OFF_HEARD, vm.id, &[("what", &what(gone.iter(), groups.iter())), ("by", &by)]);
                    // It is taken out of them now, and not when the module is next asked.
                    self.groups_said(vm.id).await;
                }
                // First what counts, and only then what asked for it.
                if !self.tell_cluster(&e).await {
                    continue;
                }
            }
            shelf.put(&key, None, k.version).await?;
        }
        Ok(())
    }

    /// Those that another node took it out of. Returns the ones that it was in here.
    fn take_out_groups(&self, e: &Entry, v: &Value) -> anyhow::Result<Vec<String>> {
        let Ok(off) = serde_json::from_value::<Marks>(v["groups"].clone()) else { return Ok(vec![]) };
        let (vm, r) = (e.vm(), self.record_of(e));
        let mut marks = self.groups_now(&vm, &r, None).unwrap_or_default();
        let gone = tags::without(&mut marks, &off);
        if marks != r.groups {
            self.change_record(e, |r| r.groups.clone_from(&marks)).map_err(|e| anyhow::anyhow!(e.message))?;
        }
        if !gone.is_empty() {
            // Those that this node does not have are still told as from where they came.
            let from = self.left_groups().remove(&vm.id).map_or_else(|| v["name"].as_str().unwrap_or("another node").into(), |l| l.from);
            self.take_groups(&vm, &from, Some(&json!(on(&marks))), Trust::Kin);
        }
        Ok(gone)
    }

    /// Records of machines that nobody protects, whoever wrote them: that node may be gone for ever.
    async fn sweep(&self, shelf: &dyn Shelf, after: Duration) -> anyhow::Result<()> {
        let protected = shelf.look(PROTECTED, true).await?.records;
        let all = shelf.look(PREFIX, true).await?;
        let strays: BTreeMap<_, _> = {
            let mut was = self.known.strays.lock().unwrap();
            let is_stray = |k: &str| number(k).is_some_and(|id| !protected.contains_key(&format!("{PROTECTED}{id}")));
            let now = all.records.into_iter().filter(|(k, _)| is_stray(k));
            // Its protection may be about to be written.
            *was = now.map(|(k, r)| (k.clone(), was.get(&k).copied().filter(|(v, _)| *v == r.version).unwrap_or((r.version, Instant::now())))).collect();
            was.clone()
        };
        for (key, (version, since)) in strays {
            if since.elapsed() >= after {
                shelf.put(&key, None, version).await?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn sweep_now(&self) {
        self.sweep(self.known.shelf.get().unwrap().as_ref(), Duration::ZERO).await.unwrap();
    }

    /// Whether what was told of the machines here is still there: the cluster may have been made again.
    async fn check_told(&self, shelf: &dyn Shelf) -> anyhow::Result<()> {
        let look = shelf.look(PREFIX, true).await?;
        let knows = format!("{KNOWS}{}", look.id);
        if !look.records.contains_key(&knows) {
            shelf.put(&knows, Some("1".into()), look.applied).await?;
        }
        *self.known.full.lock().unwrap() = (look.bytes as f64 / ROOM_FOR_ACCESS as f64).max(look.count as f64 / PLACES as f64);
        for e in self.entries() {
            let mut last = e.ha.told.last.lock().await;
            let there = look.records.get(&format!("{PREFIX}{}", e.vm().id)).map(|k| k.version);
            if last.as_ref().is_some_and(|(s, v)| there != Some(*v) || s.alone != look.alone) {
                *last = None;
            }
        }
        Ok(())
    }

    pub(super) async fn mind_cluster(self: &Arc<Self>, whole: bool) {
        let Some(shelf) = self.known.shelf.get() else { return };
        let work = async {
            if whole {
                self.check_told(shelf.as_ref()).await?;
                self.sweep(shelf.as_ref(), Duration::from_secs(90)).await?;
            }
            for e in self.entries() {
                self.tell_cluster(&e).await;
            }
            self.say_taken_off(shelf.as_ref()).await?;
            self.hear_taken_off(shelf.as_ref()).await
        };
        // Each machine says it for itself.
        let _: anyhow::Result<()> = work.await;
    }

    pub(super) async fn follow_cluster(self: Arc<Self>) {
        loop {
            for turn in 0..12 {
                self.mind_cluster(turn == 0).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

/// A cluster in memory, with the rules of the real one for its records.
#[cfg(test)]
pub(super) mod lab {
    use super::*;

    #[derive(Default)]
    pub struct Cluster {
        pub look: Mutex<Look>,
        /// Nodes that do not reach it.
        pub cut: Mutex<BTreeSet<&'static str>>,
        /// Readings that are still behind.
        pub behind: AtomicU32,
    }

    pub struct Seat(pub Arc<Cluster>, pub &'static str);

    impl Cluster {
        pub fn new() -> Arc<Self> {
            let c = Self::default();
            c.look.lock().unwrap().applied = 1000;
            Arc::new(c)
        }

        pub fn write(&self, key: &str, value: Option<String>, expect: u64) -> Option<u64> {
            let mut l = self.look.lock().unwrap();
            if l.records.get(key).map(|k| &k.value) == value.as_ref() {
                return Some(l.records.get(key).map_or(0, |k| k.version));
            }
            if l.records.get(key).is_some_and(|k| k.version != expect) {
                return None;
            }
            l.applied += 1;
            let version = l.applied;
            match value {
                Some(value) => drop(l.records.insert(key.into(), Kept { value, version })),
                None => drop(l.records.remove(key)),
            }
            Some(version)
        }

        pub fn slip(&self, id: u32) -> Value {
            let l = self.look.lock().unwrap();
            l.records.get(&format!("{PREFIX}{id}")).map_or(Value::Null, |k| serde_json::from_str(&k.value).unwrap())
        }

        pub fn names(&self) -> Vec<String> {
            self.look.lock().unwrap().records.keys().cloned().collect()
        }
    }

    impl Shelf for Seat {
        fn look<'a>(&'a self, prefix: &'a str, names: bool) -> Later<'a, anyhow::Result<Look>> {
            Box::pin(async move {
                anyhow::ensure!(!self.0.cut.lock().unwrap().contains(self.1), "there is no majority");
                let mut l = self.0.look.lock().unwrap().clone();
                if self.0.behind.load(Ordering::SeqCst) > 0 {
                    self.0.behind.fetch_sub(1, Ordering::SeqCst);
                    return Ok(Look::default());
                }
                let ours = l.records.iter().filter(|(k, _)| k.starts_with(PREFIX));
                (l.count, l.bytes) = ours.fold((0, 0), |(n, b), (_, k)| (n + 1, b + k.value.len()));
                l.records.retain(|k, _| k.starts_with(prefix));
                if names {
                    l.records.values_mut().for_each(|k| k.value.clear());
                }
                Ok(l)
            })
        }

        fn put<'a>(&'a self, key: &'a str, value: Option<String>, expect: u64) -> Later<'a, anyhow::Result<Option<u64>>> {
            Box::pin(async move {
                anyhow::ensure!(!self.0.cut.lock().unwrap().contains(self.1), "there is no majority");
                Ok(self.0.write(key, value, expect))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tags::Mark;
    use super::*;

    fn slip(epoch: u64, file: &str) -> (Slip, u64) {
        (Slip { identity: "me".into(), epoch, file: file.into(), access: Some(Rights::default()), ..Default::default() }, 50)
    }

    fn due(epoch: u64, file: &str, tells: bool) -> Due {
        Due { epoch, file: file.into(), tells, from: "a".into(), groups: None }
    }

    #[test]
    fn what_the_cluster_has_is_judged_by_the_epoch_and_then_by_the_file() {
        let judged = |s: Option<(Slip, u64)>, d: Due, alone, older| {
            let (v, odd) = judge(s.as_ref(), &d, &Look { alone, older, ..Default::default() });
            (matches!(v, Verdict::Given(_)), odd)
        };
        let of = |s, d, alone| judged(s, d, alone, false);
        assert_eq!(of(Some(slip(7, "x")), due(7, "x", true), 0), (true, false));
        assert_eq!(of(Some(slip(7, "x")), due(7, "y", true), 0), (true, true), "changed");
        assert_eq!(of(Some(slip(7, "x")), due(6, "z", true), 0), (true, true), "an old one put back");
        assert_eq!(of(Some(slip(7, "x")), due(9, "z", true), 0), (true, false), "it died before telling it");
        for tells in [true, false] {
            assert_eq!(judged(Some(slip(7, "x")), due(9, "z", tells), 0, true), (false, false), "an older version may have had it");
        }
        assert_eq!(of(Some(slip(7, "x")), due(9, "z", false), 0), (false, true), "no node could write that");
        assert_eq!(judged(Some(slip(7, "x")), due(7, "x", true), 0, true), (true, false), "the cluster was told");
        assert_eq!(of(Some(slip(7, "")), due(7, "z", true), 0), (true, false), "not known");
        assert_eq!(of(None, due(7, "x", true), 0), (false, false));
        assert_eq!(of(Some(slip(7, "x")), due(7, "x", true), 49), (true, false));
        assert_eq!(of(Some(slip(7, "x")), due(7, "x", true), 50), (false, false), "from before going on alone");
        let mut old = slip(7, "x");
        old.0.behind = Some(1);
        assert_eq!(of(Some(old), due(7, "x", true), 0), (true, true), "its last changes were not there, and its access counts");
        let mut bare = slip(7, "x");
        bare.0.access = None;
        assert_eq!(of(Some(bare), due(7, "y", true), 0), (false, true), "without room, a change is still seen");
    }

    #[test]
    fn another_machine_with_the_same_number_finds_nothing() {
        let k = Kept { value: serde_json::to_string(&slip(7, "x").0).unwrap(), version: 3 };
        assert!(read(&k, "me").is_some());
        assert!(read(&k, "other").is_none() && read(&k, "").is_none());
        assert_eq!((number("copy-100"), number("copy-off-100-ab12"), number("copy-x"), number("ha-vm-100")), (Some(100), Some(100), None, None));
    }

    /// With as many machines as there are, and all that each one can say, high availability keeps its half.
    #[test]
    fn half_of_the_room_is_never_taken() {
        let big = |n: usize| {
            let mut s = slip(7, &"f".repeat(64)).0;
            s.access = Some(Rights { tags: Some([("t".repeat(n), Mark { on: true, ..Default::default() })].into()), groups: None });
            s
        };
        let (mut count, mut bytes, mut bare) = (0, 0, 0);
        for _ in 0..20_000 {
            let Some(v) = trim(big(3000), (count, bytes)) else { break };
            bare += usize::from(serde_json::from_str::<Slip>(&v).unwrap().access.is_none());
            (count, bytes) = (count + 1, bytes + v.len());
        }
        assert!(bytes <= ROOM && ROOM * 2 <= 2 * 1024 * 1024 && count <= PLACES && PLACES * 2 <= 8192, "{count} {bytes}");
        assert!(bare > 100 && count - bare > 250, "{count} {bare}");
        assert!(trim(big(3000), (count, bytes)).is_none());
        // One alone does not take the place of the others.
        let one = trim(big(EACH), (0, 0)).unwrap();
        assert!(serde_json::from_str::<Slip>(&one).unwrap().access.is_none());
    }

    #[test]
    fn what_was_taken_off_long_ago_leaves_its_place() {
        let mark = |rev, on| Mark { rev, on, ..Default::default() };
        let tags: Marks = (0..200).map(|i| (format!("t{i}"), mark(i, false))).chain([("web".into(), mark(3, true))]).collect();
        let mut s = slip(7, "x").0;
        s.access = Some(Rights { tags: Some(tags), groups: Some([("db".into(), mark(1, true))].into()) });
        let v = trim(s, (0, 0)).unwrap();
        let a = serde_json::from_str::<Slip>(&v).unwrap().access.unwrap();
        let tags = a.tags.unwrap();
        assert!(v.len() <= EACH && tags["web"].on && a.groups.unwrap()["db"].on && tags.contains_key("t199") && !tags.contains_key("t0"), "{v}");
    }
}
