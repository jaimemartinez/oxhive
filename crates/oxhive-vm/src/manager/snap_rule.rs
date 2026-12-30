//! Snapshots on a schedule: when each machine gets one, which ones its rule deletes, and what
//! happens when the drive runs out of space. The design is in docs/SNAPSHOTS.md.
//!
//! What stays is decided where it is for the backups (`oxhive_backup::retention`). An automatic
//! snapshot says so in its name, which nobody else can give: that way it is still known for what it
//! is wherever its disks go, and one made by hand is never taken for one.

use super::storage::{PATIENCE, aside, size};
use super::*;
use crate::tasks::{Tasks, now};
use oxhive_backup::retention::{Candidate, Fate, Keep, decide};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const FILE: &str = "snapshot-rules.json";
const EVERY: Duration = Duration::from_secs(60);
/// After one that failed.
const RETRY: Duration = Duration::from_secs(600);
/// Between two looks at what deleting would free, while there is no room.
const COUNT_AGAIN: Duration = Duration::from_secs(900);
/// For reading the tables of a disk.
const LONGEST: Duration = Duration::from_secs(10);
/// Two clocks may differ by this much.
const SLACK: u64 = 3600;
const MOST: u64 = 50_000;
/// A rule stops its machine for one thousandth of the time at most.
const SHARE: u64 = 1000;
/// Whatever the last one took, which may have been the bad luck of one moment.
const APART: u64 = 86400;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRule {
    /// Hours between automatic snapshots; null for none.
    pub every_hours: Option<u32>,
    /// How many stay: the newest, and one for each of the last days, weeks, months and years.
    pub keep: Keep,
}

impl Default for SnapshotRule {
    fn default() -> Self {
        Self { every_hours: None, keep: Keep { daily: 7, ..Keep::last(1) } }
    }
}

impl SnapshotRule {
    pub(super) fn check(&self) -> Result<()> {
        if self.every_hours.is_some_and(|h| !(1..=8760).contains(&h)) {
            return Err(Error::bad("Snapshots are made every 1 to 8760 hours"));
        }
        if !self.keep.is_valid() {
            return Err(Error::bad("Keep at least one snapshot, and at most 1000 of each kind"));
        }
        Ok(())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Rules {
    general: SnapshotRule,
    /// By the identity of each machine: a number may be of another tomorrow.
    machines: BTreeMap<String, SnapshotRule>,
}

/// No more are made until there is room: nothing is deleted that the rule does not want.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Waiting {
    since: u64,
    place: String,
    free: u64,
    /// The oldest automatic ones, whose deletion would be enough or, if not, all but the newest.
    go: Vec<String>,
    /// What that would free, if it could be read, and whether it is enough.
    freed: Option<u64>,
    enough: bool,
    /// Those made by hand, which are only deleted by hand.
    by_hand: usize,
}

#[derive(Default)]
pub(super) struct Snaps {
    turn: Mutex<()>,
    /// Of each machine, by its identity, when its last automatic one was made. None has none.
    last: Mutex<HashMap<String, Option<u64>>>,
    waiting: Mutex<BTreeMap<String, (Waiting, Instant)>>,
    /// Why old ones are not deleted.
    kept: Mutex<BTreeMap<String, String>>,
    reading: tokio::sync::Mutex<()>,
    /// For how many ms each machine did not answer the last time that one was taken, and deleted.
    held: Mutex<HashMap<String, [Option<u64>; 2]>>,
    #[cfg(test)]
    pretend: Mutex<Option<(String, u64, u64)>>,
}

/// QEMU stops the machine meanwhile.
#[derive(Clone, Copy)]
pub(super) enum Work {
    Take,
    Delete,
}

/// One of all the disks of a machine or, if it is not whole, of some.
#[derive(Clone, Debug)]
pub(super) struct Moment {
    pub(super) name: String,
    /// That of the first disk, as in `Manager::snapshots`: the machine is stopped, but each disk writes its own date.
    pub(super) created: u64,
    pub(super) whole: bool,
}

fn seal(uid: &str, at: &str) -> String {
    let d = Sha256::digest(format!("oxhive automatic snapshot {uid} {at}"));
    d[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn automatic_name(uid: &str, at: u64) -> String {
    format!("auto-{at}-{}", seal(uid, &at.to_string()))
}

pub(super) fn is_automatic(vm: &Vm, name: &str) -> bool {
    let parts = name.strip_prefix("auto-").and_then(|n| n.split_once('-'));
    parts.zip(vm.identity.as_deref()).is_some_and(|((at, s), uid)| s == seal(uid, at))
}

fn fates(vm: &Vm, all: &[Moment], keep: &Keep) -> Vec<(Candidate, Fate)> {
    let candidate = |m: &Moment| Candidate { id: m.name.clone(), created: m.created, good: m.whole, automatic: is_automatic(vm, &m.name), guarded: false };
    decide(all.iter().map(candidate).collect(), keep, now())
}

/// What there will be once the rule has worked for long enough, by how long ago each one was made.
fn in_time(rule: &SnapshotRule) -> Value {
    let Some(every) = rule.every_hours.map(|h| u64::from(h) * 3600) else { return Value::Null };
    let (k, day) = (&rule.keep, 86400);
    let span = [u64::from(k.last) * every, u64::from(k.daily) * day, u64::from(k.weekly) * 7 * day, u64::from(k.monthly) * 31 * day, u64::from(k.yearly) * 366 * day].into_iter().max().unwrap_or(0) + every;
    let (now, many) = (now(), (span / every).min(MOST));
    let made = (0..many).filter_map(|i| now.checked_sub(i * every)).map(|created| Candidate { id: String::new(), created, good: true, automatic: true, guarded: false });
    let stay: Vec<Value> = decide(made.collect(), k, now).into_iter().filter(|(_, f)| *f != Fate::Goes).map(|(c, f)| json!({ "ago": now - c.created, "fate": f })).collect();
    json!({ "items": stay, "more": span / every > MOST })
}

impl Manager {
    // ---- Rules ----

    /// Fails if the file is damaged: without knowing the rules nothing is made or deleted.
    fn snapshot_rules(&self) -> anyhow::Result<Rules> {
        match std::fs::read(self.data.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{FILE} is damaged")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Rules::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {FILE}")),
        }
    }

    fn change_snapshot_rules(&self, change: impl FnOnce(&mut Rules) -> Result<()>) -> Result<()> {
        let _one = self.snaps.turn.lock().unwrap();
        let mut r = self.snapshot_rules()?;
        change(&mut r)?;
        Ok(write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&r)?)?)
    }

    pub fn set_snapshot_rule(&self, rule: SnapshotRule) -> Result<()> {
        rule.check()?;
        self.change_snapshot_rules(|r| {
            careful::still(&r.general)?;
            r.general = rule;
            Ok(())
        })
    }

    /// `None` goes back to the general one.
    pub fn set_own_snapshot_rule(self: &Arc<Self>, id: u32, rule: Option<SnapshotRule>) -> Result<()> {
        let e = self.entry(id)?;
        rule.iter().try_for_each(SnapshotRule::check)?;
        let uid = self.identify(&e).ok_or_else(|| Error::conflict("Something else is being done with this machine: try again when it ends"))?;
        self.change_snapshot_rules(|r| {
            // As for its backups.
            e.require_here()?;
            careful::still(&r.machines.get(&uid))?;
            match rule {
                Some(rule) => r.machines.insert(uid, rule),
                None => r.machines.remove(&uid),
            };
            Ok(())
        })?;
        self.share_rules(&e);
        Ok(())
    }

    pub(super) fn general_snapshot_rule(&self) -> anyhow::Result<SnapshotRule> {
        Ok(self.snapshot_rules()?.general)
    }

    pub(super) fn snapshot_rule_of(&self, uid: &str) -> anyhow::Result<Option<SnapshotRule>> {
        let _one = self.snaps.turn.lock().unwrap();
        Ok(self.snapshot_rules()?.machines.remove(uid))
    }

    /// Of a machine that arrives or leaves: what was known of its snapshots is no longer so.
    pub(super) fn replace_snapshot_rule(&self, uid: &str, rule: Option<SnapshotRule>) -> Result<()> {
        self.forget_snaps(uid);
        if self.snapshot_rule_of(uid)? == rule {
            return Ok(());
        }
        self.change_snapshot_rules(|r| {
            match rule {
                Some(rule) => r.machines.insert(uid.into(), rule),
                None => r.machines.remove(uid),
            };
            Ok(())
        })
    }

    fn forget_snaps(&self, uid: &str) {
        self.snaps.last.lock().unwrap().remove(uid);
        self.snaps.held.lock().unwrap().remove(uid);
        self.snaps.waiting.lock().unwrap().remove(uid);
        self.snaps.kept.lock().unwrap().remove(uid);
    }

    /// The machine is going away.
    pub(super) fn forget_snapshot_rule(&self, uid: &str) -> Result<()> {
        self.forget_snaps(uid);
        if self.snapshot_rules().is_ok_and(|r| !r.machines.contains_key(uid)) {
            return Ok(());
        }
        self.change_snapshot_rules(|r| {
            r.machines.remove(uid);
            Ok(())
        })
    }

    /// The general rule, the machines with one of their own and those that wait for room.
    pub fn snapshot_rules_view(&self) -> Result<Value> {
        let r = self.snapshot_rules()?;
        let waiting = self.snaps.waiting.lock().unwrap().iter().map(|(uid, (w, _))| (uid.clone(), w.clone())).collect();
        Ok(json!({ "rule": r.general, "revision": careful::mark(&r.general), "own": self.numbered(&r.machines), "waiting": self.numbered(&waiting), "kept": self.numbered(&self.snaps.kept.lock().unwrap().clone()) }))
    }

    pub async fn snapshot_rule_view(&self, id: u32) -> Result<Value> {
        let (e, r) = (self.entry(id)?, self.snapshot_rules()?);
        let vm = e.vm();
        let uid = vm.identity.clone().unwrap_or_default();
        let own = r.machines.get(&uid);
        let rule = own.unwrap_or(&r.general);
        // If its disks cannot be asked now, it is not known.
        let last = match rule.every_hours.is_some() && !vm.disks.is_empty() {
            true => self.last_automatic(&e).await.ok(),
            false => None,
        };
        let next = last.zip(rule.every_hours).map(|(l, h)| l.map_or(now(), |l| (l + self.between(&uid, h)).max(now())));
        let spaced = rule.every_hours.is_some_and(|h| self.between(&uid, h) > u64::from(h) * 3600);
        let waiting = self.snaps.waiting.lock().unwrap().get(&uid).map(|w| w.0.clone());
        Ok(json!({ "rule": own, "revision": careful::mark(&own), "general": r.general, "last": last.flatten(), "next": next, "waiting": waiting, "kept": self.snaps.kept.lock().unwrap().get(&uid), "spaced": spaced, "held_ms": self.snaps.held.lock().unwrap().get(&uid) }))
    }

    /// Seconds between two automatic ones: those of the rule, or more if the last one stopped the machine for long.
    fn between(&self, uid: &str, hours: u32) -> u64 {
        let stopped: u64 = self.snaps.held.lock().unwrap().get(uid).map_or(0, |h| h.iter().flatten().sum());
        (stopped * SHARE / 1000).min(APART).max(u64::from(hours) * 3600)
    }

    pub(super) fn note_held(&self, vm: &Vm, work: Work, held: Duration) {
        if let Some(uid) = vm.identity.clone().filter(|_| !held.is_zero()) {
            self.snaps.held.lock().unwrap().entry(uid).or_default()[work as usize] = Some(held.as_millis() as u64);
        }
    }

    // ---- What there is ----

    pub(super) async fn moments(&self, e: &Entry) -> Result<Vec<Moment>> {
        let _op = self.turn_of(e).await?;
        self.moments_now(e).await
    }

    /// With `op` held.
    pub(super) async fn moments_now(&self, e: &Entry) -> Result<Vec<Moment>> {
        let vm = e.vm();
        let mut lists = vec![];
        if e.runtime().is_some() {
            lists.extend(e.block_devices(vm.disks.len()).await?.into_iter().map(|d| d.snapshots));
        } else {
            for d in self.drives(&vm).await? {
                lists.push(self.disk_snapshots(&d.path).await?);
            }
        }
        let mut all: BTreeMap<String, (u64, usize)> = BTreeMap::new();
        for s in lists.into_iter().flatten() {
            all.entry(s.name).or_insert((s.created, 0)).1 += 1;
        }
        Ok(all.into_iter().map(|(name, (created, on))| Moment { name, created, whole: on == vm.disks.len() }).collect())
    }

    async fn last_automatic(&self, e: &Entry) -> Result<Option<u64>> {
        let vm = e.vm();
        let uid = vm.identity.clone().unwrap_or_default();
        if let Some(l) = self.snaps.last.lock().unwrap().get(&uid) {
            return Ok(*l);
        }
        // One dated after now was made with a wrong clock, and would stop the rest until then.
        let past = |m: &&Moment| m.whole && is_automatic(&vm, &m.name) && m.created <= now() + SLACK;
        let last = self.moments(e).await?.iter().filter(past).map(|m| m.created).max();
        self.snaps.last.lock().unwrap().insert(uid, last);
        Ok(last)
    }

    /// Bytes that would be free in `place`, or anywhere, once each of `names` and those before it are deleted.
    async fn freed_by(&self, vm: &Vm, place: Option<&str>, names: Vec<String>) -> Option<Vec<u64>> {
        let _one = self.snaps.reading.lock().await;
        let mut sum = vec![0; names.len()];
        for file in self.disk_files(vm).ok()? {
            if place.is_some_and(|p| self.words_of(&file) != p) {
                continue;
            }
            let names = names.clone();
            let look = move || qcow2::held_by(&file, names.len(), |n| names.iter().position(|x| x == n).unwrap_or(names.len()), Instant::now() + LONGEST);
            let held = aside(LONGEST + PATIENCE, look).await?.ok()?;
            sum.iter_mut().zip(held).for_each(|(s, h)| *s += h);
        }
        let mut so_far = 0;
        sum.iter_mut().for_each(|s| (so_far, *s) = (so_far + *s, so_far + *s));
        Some(sum)
    }

    /// What a rule would do now to the snapshots of one machine, or of all those that follow the
    /// general one, and what there would be in time.
    pub async fn preview_snapshot_rule(self: &Arc<Self>, id: Option<u32>, rule: SnapshotRule) -> Result<Value> {
        rule.check()?;
        let own = self.snapshot_rules()?.machines;
        let all = match id {
            Some(id) => vec![self.entry(id)?],
            None => self.entries().into_iter().filter(|e| e.vm().identity.is_none_or(|u| !own.contains_key(&u))).collect(),
        };
        let (mut items, mut goes, mut freed, mut unread) = (vec![], 0, Some(0), vec![]);
        for e in all {
            let vm = e.vm();
            if vm.disks.is_empty() {
                continue;
            }
            let Ok(there) = self.moments(&e).await else {
                unread.push(vm.id);
                continue;
            };
            let mut go = vec![];
            for (c, fate) in fates(&vm, &there, &rule.keep) {
                // A rule that makes none deletes none either.
                let fate = if rule.every_hours.is_none() && fate == Fate::Goes { json!("off") } else { json!(fate) };
                items.push(json!({ "vm": vm.id, "name": c.id, "created": c.created, "fate": fate }));
                if fate == "goes" {
                    go.push(c.id);
                }
            }
            goes += go.len();
            if !go.is_empty() {
                freed = match (freed, self.freed_by(&vm, None, go).await) {
                    (Some(f), Some(more)) => Some(f + more.last().unwrap_or(&0)),
                    _ => None,
                };
            }
        }
        Ok(json!({ "items": items, "goes": goes, "freed": freed, "unread": unread, "in_time": in_time(&rule) }))
    }

    // ---- Making and deleting them ----

    /// Deletes the automatic ones that the rule does not want, and says which.
    async fn prune_snapshots(&self, e: &Entry, uid: &str, keep: &Keep) -> Result<Vec<String>> {
        let id = e.vm().id;
        // The good ones may be all that is left.
        let why = match self.held() {
            Ok(h) if h.contains_key(&id) => Some("Its last backups look like an attack, so no old snapshot is deleted by its rule until somebody says that it was not one".to_string()),
            Ok(_) => None,
            Err(e) => Some(format!("No old snapshot is deleted by its rule, because it is not known whether its backups look like an attack: {e:#}")),
        };
        let stopped = why.is_some();
        match why {
            Some(why) => self.snaps.kept.lock().unwrap().insert(uid.into(), why),
            None => self.snaps.kept.lock().unwrap().remove(uid),
        };
        let mut gone = vec![];
        if stopped {
            return Ok(gone);
        }
        let all = self.moments(e).await?;
        for (c, _) in fates(&e.vm(), &all, keep).into_iter().filter(|(_, f)| *f == Fate::Goes) {
            self.snapshot_delete(id, &c.id).await?;
            gone.push(c.id);
        }
        Ok(gone)
    }

    /// Notes that there is no room, and what would make it.
    async fn note_no_room(&self, e: &Entry, uid: &str, (place, free, short): (String, u64, u64)) -> Result<()> {
        let old = self.snaps.waiting.lock().unwrap().get(uid).cloned();
        if old.as_ref().is_some_and(|(w, at)| at.elapsed() < COUNT_AGAIN && w.place == place) {
            return Ok(());
        }
        let vm = e.vm();
        let mut all = self.moments(e).await?;
        all.sort_by_key(|m| m.created);
        let by_hand = all.iter().filter(|m| !is_automatic(&vm, &m.name)).count();
        let mut go: Vec<String> = all.into_iter().filter(|m| is_automatic(&vm, &m.name)).map(|m| m.name).collect();
        go.pop();
        let freed = self.freed_by(&vm, Some(&place), go.clone()).await;
        let enough = freed.as_ref().and_then(|f| f.iter().position(|f| *f >= short));
        go.truncate(enough.map_or(go.len(), |n| n + 1));
        let freed = freed.map(|f| go.len().checked_sub(1).map_or(0, |n| f[n]));
        if old.is_none() {
            eprintln!("Warning: no automatic snapshot of machine {} is made until there is room: only {} are free in {place}", vm.id, size(free));
        }
        let w = Waiting { since: old.map_or_else(now, |o| o.0.since), place, free, go, freed, enough: enough.is_some(), by_hand };
        self.snaps.waiting.lock().unwrap().insert(uid.into(), (w, Instant::now()));
        Ok(())
    }

    /// The location of its disks that is filling up, if there is one.
    async fn no_room(&self, vm: &Vm) -> Result<Option<(String, u64, u64)>> {
        #[cfg(test)]
        if let Some(t) = self.snaps.pretend.lock().unwrap().clone() {
            return Ok(Some(t));
        }
        self.tight(vm).await
    }

    /// Whether one can be made now. If it does not fit, what the rule does not want goes first, which
    /// is nothing that was not going to go; and if that is not enough, it is said and nothing is made.
    async fn room_for_one(&self, e: &Entry, uid: &str, keep: &Keep) -> Result<bool> {
        if self.no_room(&e.vm()).await?.is_none() {
            self.snaps.waiting.lock().unwrap().remove(uid);
            return Ok(true);
        }
        self.prune_snapshots(e, uid, keep).await?;
        match self.no_room(&e.vm()).await? {
            None => self.snaps.waiting.lock().unwrap().remove(uid),
            Some(t) => {
                self.note_no_room(e, uid, t).await?;
                return Ok(false);
            }
        };
        Ok(true)
    }

    /// One more, and the ones that its rule does not want any longer go.
    pub(super) async fn automatic_snapshot(&self, id: u32, keep: Keep, at: u64) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let uid = self.identify(&e).ok_or_else(|| Error::conflict("Something else is being done with this machine"))?;
        let rest = self.take_snapshot(id, &automatic_name(&uid, at)).await?;
        self.snaps.last.lock().unwrap().insert(uid.clone(), Some(at));
        let gone = self.prune_snapshots(&e, &uid, &keep).await.map_err(|e| Error { message: format!("The snapshot was made, but the old ones could not be deleted: {}", e.message), ..e })?;
        let gone = if gone.is_empty() { None } else { Some(format!("Its rule deleted {}: {}", gone.len(), gone.join(", "))) };
        let said: Vec<String> = [rest, gone].into_iter().flatten().collect();
        Ok(Some(said.join(". ")).filter(|s| !s.is_empty()))
    }

    /// Running machines whose time has come. One that is off does not change, and what it has now is
    /// what it will start with: it gets one as soon as it runs.
    async fn snapshots_due(&self) -> anyhow::Result<Vec<(Arc<Entry>, String, Keep)>> {
        let rules = self.snapshot_rules()?;
        let mut due = vec![];
        for e in self.entries() {
            let vm = e.vm();
            if e.runtime().is_none_or(|r| r.status != "running") || vm.disks.is_empty() || e.require_idle().is_err() || self.require_free(&e).is_err() {
                continue;
            }
            let Some(uid) = self.identify(&e) else { continue };
            let rule = rules.machines.get(&uid).unwrap_or(&rules.general);
            let Some(hours) = rule.every_hours else {
                self.snaps.waiting.lock().unwrap().remove(&uid);
                continue;
            };
            // If its disks do not answer, the next time.
            let Ok(last) = self.last_automatic(&e).await else { continue };
            if last.is_none_or(|l| now().saturating_sub(l) >= self.between(&uid, hours)) {
                due.push((e, uid, rule.keep));
            }
        }
        Ok(due)
    }

    pub async fn schedule_snapshots(self: Arc<Self>, tasks: Arc<Tasks>) {
        let mut failed: HashMap<String, Instant> = HashMap::new();
        let mut known = String::new();
        loop {
            tokio::time::sleep(EVERY).await;
            let due = self.snapshots_due().await;
            let wrong = due.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
            if wrong != known {
                eprintln!("Automatic snapshots: {}", if wrong.is_empty() { "everything is fine again" } else { &wrong });
                known = wrong;
            }
            for (e, uid, keep) in due.unwrap_or_default() {
                if failed.get(&uid).is_some_and(|t| t.elapsed() < RETRY) {
                    continue;
                }
                let id = e.vm().id;
                match self.room_for_one(&e, &uid, &keep).await {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(err) => {
                        eprintln!("Warning: no automatic snapshot of machine {id} was made: {}", err.message);
                        failed.insert(uid, Instant::now());
                        continue;
                    }
                }
                let this = self.clone();
                let task = tasks.spawn(crate::tasks::SNAPSHOT, Some(id), "oxhive", async move { this.automatic_snapshot(id, keep, now()).await });
                tasks.finished(task).await;
                match tasks.get(task).is_some_and(|t| t.state == crate::tasks::State::Error) {
                    true => failed.insert(uid, Instant::now()),
                    false => failed.remove(&uid),
                };
            }
        }
    }

    /// For whoever looks at a location that is filling up.
    pub(super) fn no_room_in(&self, place: &str) -> Option<String> {
        let waiting = self.snaps.waiting.lock().unwrap();
        let here: Vec<&Waiting> = waiting.values().map(|w| &w.0).filter(|w| w.place == place).collect();
        let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let go: usize = here.iter().map(|w| w.go.len()).sum();
        let freed: Option<u64> = here.iter().map(|w| w.freed).sum();
        let what = match (go, freed) {
            (0, _) => "They have no old automatic ones to delete".into(),
            (n, Some(f)) => format!("Deleting {} would free about {:.1} GiB", many(n, "old automatic one"), f as f64 / (1u64 << 30) as f64),
            (n, None) => format!("{} could be deleted", many(n, "old automatic one")),
        };
        (!here.is_empty()).then(|| format!("No automatic snapshots of {} are made until there is free space. {what}: open each machine to see which", many(here.len(), "machine")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    const LAST: fn(u32) -> SnapshotRule = |n| SnapshotRule { every_hours: Some(1), keep: Keep::last(n) };

    async fn names(m: &Manager) -> Vec<String> {
        m.snapshots(100).await.unwrap().into_iter().map(|s| s.name).collect()
    }

    async fn entry(m: &Manager) -> (Arc<Entry>, String) {
        let e = m.entry(100).unwrap();
        let uid = m.identify(&e).unwrap();
        (e, uid)
    }

    /// Its disks may get to it in different seconds, and everybody has to give it the same date.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_snapshot_has_one_date_whatever_its_disks_say() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (e, uid) = entry(m).await;
        let name = automatic_name(&uid, now());
        for d in m.drives(&e.vm()).await.unwrap() {
            m.snapshot_cmd("-c", &name, &d).await.unwrap();
            tokio::time::sleep(Duration::from_millis(2100)).await;
        }
        let shown = m.snapshots(100).await.unwrap()[0].created;
        assert_eq!(m.moments(&e).await.unwrap().iter().map(|x| (x.created, x.whole)).collect::<Vec<_>>(), [(shown, true)]);
        assert_eq!(m.last_automatic(&e).await.unwrap(), Some(shown));
        m.start(100).await.unwrap();
        assert_eq!((m.snapshots(100).await.unwrap()[0].created, m.moments(&e).await.unwrap()[0].created), (shown, shown));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_rule_deletes_its_own_and_nothing_else() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (e, uid) = entry(m).await;
        assert!(m.snapshots_due().await.unwrap().is_empty(), "off until somebody wants them");
        m.set_snapshot_rule(LAST(2)).unwrap();
        assert!(m.snapshots_due().await.unwrap().is_empty(), "the machine is off");
        m.start(100).await.unwrap();
        m.refresh(&e).await;
        assert_eq!(m.snapshots_due().await.unwrap().len(), 1);

        // Like one of a rule, but of another machine, or of this one made by hand.
        let start = now() - 10;
        m.snapshot_create(100, &automatic_name("other", start)).await.unwrap();
        assert!(m.snapshot_create(100, &automatic_name(&uid, start)).await.unwrap_err().message.contains("choose another"));
        for i in 1..=2 {
            assert!(!m.automatic_snapshot(100, Keep::last(2), start + i).await.unwrap().unwrap().contains("deleted"));
        }
        assert!(m.snapshots_due().await.unwrap().is_empty(), "it has just been made");
        let v = m.snapshot_rule_view(100).await.unwrap();
        assert!(v["held_ms"][0].is_u64() && v["held_ms"][1].is_null(), "{v}");
        assert_eq!((v["next"].as_u64().unwrap() - v["last"].as_u64().unwrap(), &v["rule"]), (3600, &Value::Null));

        // What the preview says is what is done.
        let p = m.preview_snapshot_rule(None, LAST(1)).await.unwrap();
        let goes = |p: &Value| p["items"].as_array().unwrap().iter().filter(|i| i["fate"] == "goes").map(|i| i["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!((goes(&p), p["goes"].as_u64(), p["items"].as_array().unwrap().len()), (vec![automatic_name(&uid, start + 1)], Some(1), 3), "{p}");
        assert!(p["freed"].is_u64() && p["in_time"]["items"].as_array().unwrap().len() == 1, "{p}");
        let off = m.preview_snapshot_rule(Some(100), SnapshotRule { every_hours: None, keep: Keep::last(1) }).await.unwrap();
        assert!(off["goes"] == 0 && off["in_time"].is_null() && off.to_string().contains("\"off\""), "{off}");
        assert_eq!(names(m).await.len(), 3, "it only looks");
        let said = m.automatic_snapshot(100, Keep::last(2), start + 3).await.unwrap().unwrap();
        assert!(said.contains("Its rule deleted 1") && said.contains(&automatic_name(&uid, start + 1)), "{said}");
        assert_eq!(names(m).await, [automatic_name("other", start), automatic_name(&uid, start + 2), automatic_name(&uid, start + 3)]);
        assert_eq!(m.snapshots(100).await.unwrap().iter().map(|s| s.automatic).collect::<Vec<_>>(), [false, true, true]);

        // A new server knows them, off too.
        m.stop(100).await.unwrap();
        let again = Lab::open(&lab.1);
        assert_eq!(again.last_automatic(&again.entry(100).unwrap()).await.unwrap(), Some(again.snapshots(100).await.unwrap()[2].created));

        // One that some disk does not have is no way back: it does not count, and goes when there are enough.
        m.snapshot_cmd("-d", &automatic_name(&uid, start + 3), &m.drive(1, qemu::disk_path(&m.vm_dir(100), 1)).await.unwrap()).await.unwrap();
        let p = m.preview_snapshot_rule(Some(100), LAST(1)).await.unwrap();
        assert!(goes(&p).is_empty() && p.to_string().contains("unsure"), "{p}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_stops_the_machine_for_long_is_made_less_often() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (e, uid) = entry(m).await;
        let hours = |stopped: [Option<u64>; 2], every: u32| {
            m.snaps.held.lock().unwrap().insert(uid.clone(), stopped);
            m.between(&uid, every) as f64 / 3600.0
        };
        assert_eq!((m.between("another", 2), hours([Some(3_000), None], 1), hours([Some(1_000), Some(2_600)], 1)), (7200, 1.0, 1.0));
        assert_eq!((hours([Some(11_000), Some(25_000)], 1), hours([Some(11_000), Some(25_000)], 24), hours([Some(167_000), None], 1), hours([Some(167_000), None], 48)), (10.0, 24.0, 24.0, 48.0));

        m.set_snapshot_rule(LAST(2)).unwrap();
        m.start(100).await.unwrap();
        m.refresh(&e).await;
        // Two hours ago, which is more than its rule asks for.
        m.automatic_snapshot(100, Keep::last(2), now()).await.unwrap();
        m.snaps.last.lock().unwrap().insert(uid.clone(), Some(now() - 7200));
        let seen = async |stopped: u64| {
            m.snaps.held.lock().unwrap().insert(uid.clone(), [Some(stopped), None]);
            (m.snapshots_due().await.unwrap().len(), m.snapshot_rule_view(100).await.unwrap()["spaced"].clone())
        };
        assert_eq!(seen(200).await, (1, json!(false)));
        assert_eq!(seen(9_000).await, (0, json!(true)), "nine seconds are for two hours and a half");
        assert_eq!(seen(7_000).await, (1, json!(true)));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_machine_may_have_its_own() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (_, uid) = entry(m).await;
        for bad in [SnapshotRule { every_hours: Some(0), ..LAST(1) }, SnapshotRule { keep: Keep::default(), ..LAST(1) }, LAST(1001)] {
            assert!(m.set_snapshot_rule(bad).is_err() && m.set_own_snapshot_rule(100, Some(bad)).is_err());
        }
        m.set_snapshot_rule(LAST(3)).unwrap();
        m.set_own_snapshot_rule(100, Some(SnapshotRule { every_hours: None, ..LAST(1) })).unwrap();
        assert!(m.set_own_snapshot_rule(101, None).is_err());
        m.start(100).await.unwrap();
        m.refresh(&m.entry(100).unwrap()).await;
        assert!(m.snapshots_due().await.unwrap().is_empty(), "it says that it wants none");
        assert!(m.preview_snapshot_rule(None, LAST(1)).await.unwrap()["items"].as_array().unwrap().is_empty());
        assert_eq!(m.snapshot_rules_view().unwrap()["own"]["100"]["every_hours"], Value::Null);
        m.set_own_snapshot_rule(100, None).unwrap();
        assert_eq!(m.snapshots_due().await.unwrap()[0].2, Keep::last(3));
        // Without knowing the rules nothing is done, and it is not written over.
        m.set_own_snapshot_rule(100, Some(LAST(1))).unwrap();
        m.stop(100).await.unwrap();
        let good = std::fs::read(lab.1.join(FILE)).unwrap();
        std::fs::write(lab.1.join(FILE), b"{").unwrap();
        assert!(m.snapshots_due().await.is_err() && m.set_snapshot_rule(LAST(1)).is_err());
        assert_eq!(std::fs::read(lab.1.join(FILE)).unwrap(), b"{");
        std::fs::write(lab.1.join(FILE), good).unwrap();
        // The next one with its number is another.
        m.delete(100).await.unwrap();
        assert!(!std::fs::read_to_string(lab.1.join(FILE)).unwrap().contains(&uid));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_room_it_says_what_it_would_delete_and_deletes_only_what_was_going_to_go() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (e, uid) = entry(m).await;
        m.start(100).await.unwrap();
        let start = now() - 10;
        m.snapshot_create(100, "mine").await.unwrap();
        for i in 1..=4u8 {
            lab.fill(0, i, 8).await;
            m.automatic_snapshot(100, Keep::last(9), start + u64::from(i)).await.unwrap();
        }
        let name = |i: u64| automatic_name(&uid, start + i);
        let full = |short: u64| *m.snaps.pretend.lock().unwrap() = Some(("the data folder".into(), 1 << 30, short));
        // The oldest one keeps 8 MiB that the ones after it do not have.
        full(12 << 20);
        assert!(!m.room_for_one(&e, &uid, &Keep::last(3)).await.unwrap());
        assert_eq!(names(m).await, ["mine".to_string(), name(2), name(3), name(4)], "its rule did not want the first one");
        let w = m.snapshot_rule_view(100).await.unwrap()["waiting"].clone();
        assert_eq!((&w["go"], &w["enough"], &w["by_hand"]), (&json!([name(2), name(3)]), &json!(true), &json!(1)), "{w}");
        assert!((16 << 20..18 << 20).contains(&w["freed"].as_u64().unwrap()), "{w}");
        let said = m.no_room_in("the data folder").unwrap();
        assert!(said.contains("of 1 machine are") && said.contains("Deleting 2 old automatic ones"), "{said}");
        assert_eq!(m.no_room_in("location other"), None);
        // Not everything can be solved by deleting them, and the newest one is never offered.
        m.snaps.waiting.lock().unwrap().clear();
        full(1 << 40);
        assert!(!m.room_for_one(&e, &uid, &Keep::last(3)).await.unwrap());
        let w = m.snapshot_rules_view().unwrap()["waiting"]["100"].clone();
        assert_eq!((&w["go"], &w["enough"]), (&json!([name(2), name(3)]), &json!(false)));
        // With room again, nobody has to say anything.
        *m.snaps.pretend.lock().unwrap() = None;
        m.room_for_one(&e, &uid, &Keep::last(3)).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn after_an_attack_the_old_ones_stay() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (_, uid) = entry(m).await;
        let start = now() - 10;
        m.automatic_snapshot(100, Keep::last(1), start).await.unwrap();
        for (held, why) in [(json!({ &uid: { "backup": "b", "created": 1, "at": 1, "reasons": ["x"] } }).to_string(), "look like an attack"), ("{".into(), "not known")] {
            std::fs::write(lab.1.join("held.json"), held).unwrap();
            let before = names(m).await.len();
            m.automatic_snapshot(100, Keep::last(1), start + before as u64).await.unwrap();
            assert_eq!(names(m).await.len(), before + 1);
            assert!(m.snapshot_rule_view(100).await.unwrap()["kept"].as_str().unwrap().contains(why));
        }
        std::fs::remove_file(lab.1.join("held.json")).unwrap();
        m.automatic_snapshot(100, Keep::last(1), start + 5).await.unwrap();
        assert_eq!(names(m).await, [automatic_name(&uid, start + 5)]);
        assert!(m.snapshot_rule_view(100).await.unwrap()["kept"].is_null());
    }

    #[test]
    fn says_what_there_will_be_in_time() {
        let of = |every: u32, keep: Keep| in_time(&SnapshotRule { every_hours: Some(every), keep });
        let v = of(24, Keep { daily: 7, weekly: 4, ..Keep::default() });
        let n = v["items"].as_array().unwrap().len();
        assert!((9..=11).contains(&n) && v["items"][0]["ago"] == 0, "{v}");
        assert_eq!(of(1, Keep::last(1000))["items"].as_array().unwrap().len(), 1000);
        assert_eq!(of(1, Keep { yearly: 1000, ..Keep::default() })["more"], true);
        assert!(in_time(&SnapshotRule::default()).is_null());
    }
}
