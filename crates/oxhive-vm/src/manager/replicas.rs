//! Machines that are copied to the other site all the time, with a limit on how far behind they
//! may be.
//!
//! Each point is a backup like any other, of all the disks at one instant, that reads only what
//! changed and goes there at once. Whoever asks for it says how much may be lost at most, and
//! this decides when to begin from how long the last one took. How far behind the copy is counts
//! from the instant of the last point that is whole there, not from when it was sent, and never
//! from one that is on its way.
//!
//! Points are kept apart from the backups: with one every few minutes, "the last seven" would
//! soon be those of half an hour.

use super::backup::{Kind, is_good};
use super::retain::{candidate, carry_out};
use super::*;
use crate::tasks::now;
use oxhive_backup::retention::{Candidate, Fate, spare};
use oxhive_backup::{Backup, Listed, Selection};
use std::collections::BTreeSet;

pub(super) const FILE: &str = "replicas.json";
/// In the configuration kept with the backup.
const POINT: &str = "replica_point";
/// How many of each machine stay, here and there.
pub(super) const KEPT: usize = 12;
const TICK: Duration = Duration::from_secs(5);
const RETRY: u64 = 60;
/// A machine that is off, with disks that do not say when they were written, is read whole.
const BLIND: u64 = 3600;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicaRule {
    /// How far behind the copy may be, at most.
    pub max_lag_minutes: u32,
    /// The other site can ask for the machine: then it shuts down here, sends its last changes and
    /// does not start here again.
    #[serde(default)]
    pub hands_over: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Point {
    backup: String,
    /// What it has is of this instant or later.
    instant: u64,
    arrived: u64,
    /// Seconds from one to the other.
    took: u64,
    sent: u64,
    /// The machine was off, and its files were like this.
    #[serde(default)]
    still: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Replica {
    /// The one it had here.
    number: u32,
    max_lag_minutes: u32,
    #[serde(default)]
    hands_over: bool,
    /// The other site has the key of these copies, so it could start the machine.
    #[serde(default)]
    takeable: bool,
    since: u64,
    #[serde(default)]
    last: Option<Point>,
    #[serde(default)]
    error: Option<String>,
}

impl Replica {
    /// What a person decides of it. The rest is how it goes.
    fn asked(&self) -> (u32, bool) {
        (self.max_lag_minutes, self.hands_over)
    }
}

/// By the identity of each machine: a number may be of another tomorrow.
type All = BTreeMap<String, Replica>;

pub(super) fn is_point(b: &Backup) -> bool {
    b.meta.config[POINT] == true
}

/// The newest points of a machine stay, and if none of them is whole, the newest one that is.
pub(super) fn point_fates(all: &[Listed], mine: impl Fn(&Backup) -> bool, needed: impl Fn(&Listed) -> bool) -> Vec<(Candidate, Fate)> {
    let points = all.iter().filter(|l| is_point(&l.backup) && mine(&l.backup)).enumerate();
    let mut out: Vec<_> = points.map(|(n, l)| (candidate(l), if n < KEPT { Fate::Last } else if needed(l) { Fate::Guarded } else { Fate::Goes })).collect();
    spare(&mut out, |c| c.good);
    out
}

pub(super) fn mark_point(config: &mut Value) {
    config[POINT] = json!(true);
}

/// Seconds behind at which the next one has to begin to be there in time.
fn begin_at(max: u64, took: u64) -> u64 {
    (max / 2).min(max.saturating_sub(took * 2 + 30))
}

/// What the clock says that passed, or what really did if somebody put it back.
fn behind(instant: u64, now: u64, seen: Option<Duration>) -> u64 {
    now.saturating_sub(instant).max(seen.map_or(0, |d| d.as_secs()))
}

/// What is only true while this server lives.
#[derive(Default)]
pub(super) struct Replicating {
    /// When each last point was taken, by a clock that nobody can change.
    instants: Mutex<BTreeMap<u32, Instant>>,
    now: Mutex<Option<u32>>,
    pub(super) wake: tokio::sync::Notify,
    file: Mutex<()>,
}

impl Manager {
    /// Of the machines that are here, by their number.
    fn replicas(&self) -> anyhow::Result<BTreeMap<u32, Replica>> {
        Ok(self.numbered(&self.all_replicas()?))
    }

    pub(super) fn replica_revisions(&self) -> BTreeMap<u32, String> {
        self.replicas().unwrap_or_default().iter().map(|(id, r)| (*id, careful::mark(&r.asked()))).collect()
    }

    fn all_replicas(&self) -> anyhow::Result<All> {
        match std::fs::read(self.data.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).context("replicas.json is damaged"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e).context("cannot read replicas.json"),
        }
    }

    fn change_replicas(&self, change: impl FnOnce(&mut All)) -> anyhow::Result<()> {
        let _one = self.replicating.file.lock().unwrap();
        let mut all = self.all_replicas()?;
        change(&mut all);
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&all)?)
    }

    /// `None` stops it. What is there stays there.
    pub async fn set_replica(&self, id: u32, rule: Option<ReplicaRule>) -> Result<()> {
        let Some(r) = rule else {
            // Also one that is no longer here, which had that number.
            let (uid, here) = (self.uid_of(id).ok(), self.identities());
            return Ok(self.change_replicas(|all| all.retain(|u, r| uid.as_ref() != Some(u) && (r.number != id || here.contains(u))))?);
        };
        let e = self.entry(id)?;
        // With `op`, so that nobody moves it to another node or protects it at the same time.
        let _op = self.turn_of(&e).await?;
        e.require_here()?;
        // It may be of another node already, and not be deleted here yet.
        e.require_ours()?;
        if e.is_leaving() {
            return Err(Error::conflict("This machine is being moved to another node: set its copy there"));
        }
        if !(2..=10080).contains(&r.max_lag_minutes) {
            return Err(Error::bad("The copy can be from 2 minutes to 7 days behind"));
        }
        if self.second_place().is_none() {
            return Err(Error::conflict("Choose first where the backups are copied, in \"Backups\": the machine goes to the same place"));
        }
        if e.vm().disks.is_empty() {
            return Err(Error::bad("The machine has no disks to copy"));
        }
        e.vm().require_open("they cannot be copied to another site yet")?;
        // Another node of the cluster would start it without asking the other site.
        if self.is_protected(id) {
            return Err(Error::conflict("High availability protects this machine, and its other nodes do not know about the other site: take that protection away first"));
        }
        self.give_identity(&e)?;
        let uid = e.vm().identity.context("the machine could not be given an identity")?;
        careful::still(&self.all_replicas()?.get(&uid).map(Replica::asked))?;
        self.change_replicas(|all| {
            let one = all.entry(uid).or_insert(Replica { number: id, max_lag_minutes: 0, hands_over: false, takeable: false, since: now(), last: None, error: None });
            (one.number, one.max_lag_minutes, one.hands_over) = (id, r.max_lag_minutes, r.hands_over);
        })?;
        self.replicating.wake.notify_one();
        Ok(())
    }

    /// Why no other node of the cluster can have this machine: it would not know about the other
    /// site, and both could run it. With `op` held, like everything that changes the answer.
    pub(super) fn site_objection(&self, id: u32) -> Option<String> {
        self.objection_of(&self.uid_of(id).ok()?)
    }

    /// Also of one that is not in this node now.
    pub(super) fn objection_of(&self, identity: &str) -> Option<String> {
        let unknown = |e: anyhow::Error| Some(format!("It is not known whether the other site has this machine ({e:#})"));
        match self.knows_away(identity) {
            Err(e) => return unknown(e),
            Ok(true) => return Some("The other site has this machine, or is taking it. Give it back from there first".into()),
            Ok(false) => {}
        }
        match self.all_replicas() {
            Err(e) => unknown(e),
            Ok(all) => all.contains_key(identity).then(|| "This machine is copied to the other site, and the other nodes do not know it: stop that copy first".into()),
        }
    }

    pub(super) fn replicated(&self) -> Vec<u32> {
        self.replicas().unwrap_or_default().into_keys().collect()
    }

    /// Without knowing, it fails.
    pub(super) fn is_replicated(&self, id: u32) -> Result<bool> {
        Ok(self.replicas()?.contains_key(&id))
    }

    /// Without knowing, it can.
    pub(super) fn can_be_taken(&self, id: u32) -> bool {
        self.replicas().map_or(true, |all| all.get(&id).is_some_and(|r| r.takeable))
    }

    pub(super) fn may_hand_over(&self, id: u32) -> bool {
        self.replicas().is_ok_and(|all| all.get(&id).is_some_and(|r| r.hands_over))
    }

    pub(super) fn last_replica(&self, id: u32) -> Option<String> {
        Some(self.replicas().ok()?.remove(&id)?.last?.backup)
    }

    /// Once it could, only leaving the place changes that.
    pub(super) fn note_takeable(&self, now: bool) -> anyhow::Result<()> {
        if now && self.replicas()?.values().any(|r| !r.takeable) {
            self.change_replicas(|all| all.values_mut().for_each(|r| r.takeable = true))?;
        }
        Ok(())
    }

    /// The machine is going away: whoever gets its number next is another.
    pub(super) fn forget_replica(&self, id: u32, uid: &str) -> anyhow::Result<()> {
        self.replicating.instants.lock().unwrap().remove(&id);
        if self.all_replicas()?.contains_key(uid) { self.change_replicas(|all| _ = all.remove(uid)) } else { Ok(()) }
    }

    fn identities(&self) -> BTreeSet<String> {
        self.entries().iter().filter_map(|e| e.vm().identity).collect()
    }

    /// Of a machine that is off: when its files were last written. None if they do not say.
    async fn stillness(&self, e: &Entry) -> Option<String> {
        if e.runtime().is_some() {
            return None;
        }
        let vm = e.vm();
        let mut files = vec![self.vm_dir(vm.id).join("config.json")];
        files.extend(self.drives(&vm).await.ok()?.into_iter().map(|d| d.path));
        let mut all = String::new();
        for f in files {
            let m = std::fs::metadata(f).ok().filter(|m| m.is_file())?;
            let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            all += &format!("{}.{} ", at.as_nanos(), m.len());
        }
        Some(all)
    }

    fn lag(&self, id: u32, p: &Point) -> u64 {
        behind(p.instant, now(), self.replicating.instants.lock().unwrap().get(&id).map(Instant::elapsed))
    }

    /// Of each machine that is copied to the other site, how it goes.
    pub async fn replicas_view(&self) -> Result<Value> {
        let running = *self.replicating.now.lock().unwrap();
        let mut out = serde_json::Map::new();
        let here = self.identities();
        for (_, r) in self.all_replicas()?.into_iter().filter(|(u, _)| !here.contains(u)) {
            // Its number may be of another by now.
            let name = if self.entry(r.number).is_ok() { format!("{} (the one before)", r.number) } else { r.number.to_string() };
            out.insert(name, json!({ "max_lag_minutes": r.max_lag_minutes, "lag": null, "late": true, "error": "The machine is no longer in this node: set its copy again in the one that has it, and stop it here" }));
        }
        for (id, r) in self.replicas()? {
            let Ok(e) = self.entry(id) else { continue };
            let max = u64::from(r.max_lag_minutes) * 60;
            // Off and as it was then: nothing is missing there, whatever time has passed.
            let same = match r.last.as_ref().and_then(|p| p.still.as_ref()) {
                Some(s) => self.stillness(&e).await.as_ref() == Some(s),
                None => false,
            };
            let there = self.is_there(id);
            let lag = r.last.as_ref().filter(|_| !there).map(|p| if same { 0 } else { self.lag(id, p) });
            let late = !there && lag.unwrap_or_else(|| now().saturating_sub(r.since)) > max;
            out.insert(id.to_string(), json!({
                "max_lag_minutes": r.max_lag_minutes, "hands_over": r.hands_over, "takeable": r.takeable, "lag": lag, "unchanged": same, "there": there, "late": late, "copying": running == Some(id), "error": r.error,
                "last": r.last.map(|p| json!({ "backup": p.backup, "instant": p.instant, "arrived": p.arrived, "took": p.took, "sent": p.sent })),
            }));
        }
        Ok(Value::Object(out))
    }

    /// One point, whole in the other place when it returns.
    pub async fn replicate(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let second = self.vault(Place::Copy)?;
        // Without it every attempt would leave a point here that serves for nothing.
        if !self.look_at_second().await {
            return Err(Error::conflict("The other place cannot be used now"));
        }
        // Before the instant itself: what is said is never better than the truth.
        let (instant, clock) = (now(), Instant::now());
        let still = self.stillness(&e).await;
        let (b, _) = self.make_backup(&e, Kind::Point).await?;
        let still = still.filter(|_| e.runtime().is_none());
        let (first, owner, backup) = (self.first.clone(), id.to_string(), b.id.clone());
        let sent = backup::blocking(move || {
            let (from, to) = (first.get()?, second.get()?);
            let what = Selection { owners: vec![owner], newest: Some(1), decrypt: false, loose: Some(is_point) };
            let s = from.sync(&to, &what, &mut |_| Ok(()))?;
            if let Some((_, e)) = s.failed.into_iter().next() {
                return Err(e);
            }
            let (_, origin) = from.record(&backup)?;
            anyhow::ensure!(to.has_origin(&origin)?, "the point did not arrive");
            Ok(s.added)
        })
        .await?;
        let arrived = b.id.clone();
        let point = Point { backup: b.id, instant, arrived: now(), took: clock.elapsed().as_secs(), sent, still };
        self.replicating.instants.lock().unwrap().insert(id, clock);
        let uid = self.uid_of(id)?;
        self.change_replicas(|all| {
            if let Some(r) = all.get_mut(&uid) {
                (r.last, r.error) = (Some(point), None);
            }
        })?;
        let gone = self.prune_points(id).await?;
        Ok(self.note_copied(&arrived, &gone)?)
    }

    /// The old points of a machine, unless somebody has to look at its backups first.
    async fn prune_points(self: &Arc<Self>, id: u32) -> anyhow::Result<Vec<String>> {
        let (owners, uid, this) = (self.owners(), self.uid_of(id)?, self.clone());
        self.repo(move |r| {
            let fates = |all: &[Listed]| point_fates(all, |b| owners.is_own(b, id), |l| l.guard.reason().is_some());
            let old = carry_out(r, &mut r.list()?, fates, is_good, || r.is_held(&uid))?;
            if !old.is_empty() {
                this.free(r);
            }
            Ok(old)
        })
        .await
    }

    async fn replica_is_due(&self, id: u32, r: &Replica) -> bool {
        let Ok(e) = self.entry(id) else { return false };
        // What it writes here, if the other site has it, is of nobody.
        if e.require_idle().is_err() || self.is_away(id) {
            return false;
        }
        let Some(p) = &r.last else { return true };
        let lag = self.lag(id, p);
        if e.runtime().is_none() {
            return match self.stillness(&e).await {
                Some(s) => p.still.as_ref() != Some(&s),
                None => lag >= BLIND.max(u64::from(r.max_lag_minutes) * 30),
            };
        }
        lag >= begin_at(u64::from(r.max_lag_minutes) * 60, p.took)
    }

    pub async fn keep_replicas(self: Arc<Self>) {
        let mut tried: BTreeMap<u32, Instant> = BTreeMap::new();
        loop {
            // A damaged file says so in the page.
            for (id, r) in self.replicas().unwrap_or_default() {
                if tried.get(&id).is_some_and(|t| t.elapsed().as_secs() < RETRY) || !self.replica_is_due(id, &r).await {
                    continue;
                }
                *self.replicating.now.lock().unwrap() = Some(id);
                let done = self.replicate(id).await;
                *self.replicating.now.lock().unwrap() = None;
                match done {
                    Ok(()) => _ = tried.remove(&id),
                    Err(e) => {
                        tried.insert(id, Instant::now());
                        if r.error.as_ref() != Some(&e.message) {
                            eprintln!("Machine {id} could not be copied to the other site: {}", e.message);
                            let uid = self.uid_of(id).unwrap_or_default();
                            let _ = self.change_replicas(|all| if let Some(r) = all.get_mut(&uid) { r.error = Some(e.message) });
                        }
                    }
                }
            }
            let _ = tokio::time::timeout(TICK, self.replicating.wake.notified()).await;
        }
    }

    /// What the alerts say about the backups that is not an attack.
    pub async fn backup_notices(&self) -> Vec<Value> {
        let name = |id: &str| id.parse().ok().and_then(|id| self.entry(id).ok()).map_or_else(|| id.to_string(), |e| e.vm().settings.name.clone());
        let mut out = vec![];
        let seen = self.replicas_view().await;
        if let Err(e) = &seen {
            out.push(json!({ "subject": "replicas", "title": "No machine is being copied to the other site", "detail": format!("{}.", e.message) }));
        }
        if let Ok(Value::Object(all)) = seen {
            for (id, r) in all.iter().filter(|(_, r)| r["late"] == true) {
                let lag = r["lag"].as_u64().map_or_else(|| "None has arrived yet".into(), |s| format!("It is {} minutes behind", s / 60));
                let why = r["error"].as_str().map(|e| format!(" The last attempt failed: {e}.")).unwrap_or_default();
                let detail = format!("{lag}, and the limit is {}.{why}", r["max_lag_minutes"]);
                out.push(json!({ "subject": format!("late-{id}"), "title": format!("The copy of machine {} in the other site is late", name(id)), "detail": detail }));
            }
        }
        if self.backup_policy().every_hours.is_some()
            && let Some((before, seen)) = self.first.waits()
        {
            let there = if seen { "those of before are" } else { "nobody could look at those of before," };
            let detail = format!("They are kept in {} now, and {there} in {}. In Backups, bring them, or leave them and begin here from nothing.", self.first.dir.display(), before.display());
            out.push(json!({ "subject": "waits", "title": "No automatic backup is being made", "detail": detail, "critical": true }));
        }
        out.extend(self.hours_notices());
        out.extend(self.checks.notice());
        out.extend(self.locked_copies_notices());
        let copy = self.copy_seen();
        if self.second_place().is_some() && ["absent", "error"].iter().any(|s| copy["state"] == *s) {
            out.push(json!({ "subject": "second-copy", "title": "The second copy of the backups is not available", "detail": copy["message"].as_str().unwrap_or("The reason is not known") }));
        }
        for (id, h) in self.held().unwrap_or_default().into_iter().filter(|(_, h)| h.backup.is_empty()) {
            let id = id.to_string();
            out.push(json!({ "subject": format!("lacks-{id}"), "title": format!("Some backups of machine {} may lack something", name(&id)), "detail": format!("{}.", h.reasons.join(". ")) }));
        }
        if let Some(v) = self.not_freed() {
            let cure = if v["backup"].is_string() { " Delete that backup, and check the drive." } else { "" };
            out.push(json!({ "subject": "not-freed", "title": "The space of the deleted backups is not freed", "detail": format!("{}.{cure}", v["why"].as_str().unwrap_or_default()) }));
        }
        out
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::backup::tests::Lab;
    use super::super::second_copy::tests::{create, plug, serve, unplug};
    use super::*;
    use oxhive_backup::Repo;
    use sha2::{Digest, Sha256};

    /// What the newest backup of a repository has in its disks.
    async fn contents(m: &Arc<Manager>, place: Place) -> Vec<Vec<u8>> {
        newest(m.vault(place).unwrap()).await
    }

    pub(in crate::manager) async fn newest(v: Arc<vault::Vault>) -> Vec<Vec<u8>> {
        backup::blocking(move || {
            let r = v.get()?;
            let b = r.list()?.0.remove(0).backup;
            let hash = |d: &oxhive_backup::Disk| {
                let mut h = Sha256::new();
                r.restore(d, &mut |at, data| {
                    // The zeros are not handed over: where each piece is tells them too.
                    h.update(at.to_le_bytes());
                    h.update(data);
                    Ok(())
                })?;
                Ok(h.finalize().to_vec())
            };
            b.disks.iter().filter(|d| backup::is_disk(&d.name)).map(hash).collect()
        })
        .await
        .unwrap()
    }

    async fn count(m: &Arc<Manager>, place: Place) -> usize {
        let v = m.vault(place).unwrap();
        backup::blocking(move || Ok(v.get()?.list()?.0.len())).await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_copy_is_the_machine_and_its_lag_is_the_truth() {
        let mut lab = Lab::new().await;
        let rule = |n| Some(ReplicaRule { max_lag_minutes: n, hands_over: false });
        assert!(lab.0.set_replica(100, rule(10)).await.unwrap_err().message.contains("where the backups are copied"));
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        assert!(m.set_replica(100, rule(1)).await.is_err());
        assert!(m.site_objection(100).is_none());
        careful::with(&careful::mark(&()), m.set_replica(100, rule(10))).await.unwrap();
        assert!(careful::with(&careful::mark(&()), m.set_replica(100, rule(20))).await.unwrap_err().message.contains("Somebody changed this"));
        careful::with(&m.replica_revisions()[&100], m.set_replica(100, rule(10))).await.unwrap();
        assert!(m.site_objection(100).unwrap().contains("copied to the other site"));
        let kept = std::fs::read(lab.1.join(FILE)).unwrap();
        std::fs::write(lab.1.join(FILE), b"{").unwrap();
        assert!(m.site_objection(100).unwrap().contains("not known"));
        std::fs::write(lab.1.join(FILE), kept).unwrap();
        let view = async |m: &Arc<Manager>| m.replicas_view().await.unwrap()["100"].clone();
        assert!(view(&m).await["lag"].is_null(), "nothing arrived, so there is no lag to say");

        m.start(100).await.unwrap();
        lab.fill(0, 1, 16).await;
        m.replicate(100).await.unwrap();
        lab.guest(0, "write -P 5 3M 1M").await;
        lab.guest(1, "write -P 6 900M 1M").await;
        let began = now();
        m.replicate(100).await.unwrap();
        let v = view(&m).await;
        assert!(v["last"]["instant"].as_u64().unwrap() <= began + 1 && v["late"] == false && v["error"].is_null(), "{v}");
        assert!(v["last"]["sent"].as_u64().unwrap() < 1 << 20, "only what changed is sent: {v}");
        let states: Vec<Value> = m.backups().await.unwrap()["items"].as_array().unwrap().iter().map(|b| b["copy"]["state"].clone()).collect();
        assert_eq!(states, ["copied", "copied"]);
        // Points are not the backups of every day.
        std::fs::write(lab.1.join("backup.json"), br#"{"every_hours":24,"keep":1}"#).unwrap();
        assert_eq!(m.due().await.unwrap(), [100]);
        m.backup(100, true).await.unwrap();
        assert_eq!((count(&m, Place::First).await, m.due().await.unwrap().len()), (3, 0));

        // The other place goes away: it is said, and nothing is left here for nothing.
        unplug(&lab, "second");
        assert!(m.replicate(100).await.is_err());
        assert_eq!(count(&m, Place::First).await, 3);
        m.change_replicas(|a| a.values_mut().next().unwrap().last.as_mut().unwrap().instant -= 900).unwrap();
        assert!(view(&m).await["late"] == true && view(&m).await["lag"].as_u64().unwrap() >= 900);
        assert!(m.backup_notices().await[0]["detail"].as_str().unwrap().contains("15 minutes behind, and the limit is 10"));
        plug(&lab, "second");
        lab.guest(0, "write -P 7 0 1M").await;
        m.replicate(100).await.unwrap();
        assert!(m.backup_notices().await.is_empty());

        // Off: once more, and then there is nothing else to say.
        m.stop(100).await.unwrap();
        let r = || m.replicas().unwrap()[&100].clone();
        assert!(m.replica_is_due(100, &r()).await);
        m.replicate(100).await.unwrap();
        assert!(!m.replica_is_due(100, &r()).await && view(&m).await["unchanged"] == true);
        let there = contents(&m, Place::Copy).await;
        m.backup(100, false).await.unwrap();
        assert_eq!(there, contents(&m, Place::First).await);

        for _ in 0..KEPT {
            m.replicate(100).await.unwrap();
        }
        let points = m.repo(Repo::list).await.unwrap().0.iter().filter(|l| is_point(&l.backup)).count();
        assert_eq!(points, KEPT);
        assert_eq!(there, contents(&m, Place::Copy).await);
    }

    #[test]
    fn it_begins_in_time_for_what_the_last_one_took() {
        assert_eq!((begin_at(600, 10), begin_at(600, 200), begin_at(600, 900)), (300, 170, 0));
    }

    #[test]
    fn a_clock_put_back_does_not_hide_the_lag() {
        assert_eq!(behind(1000, 1300, Some(Duration::from_secs(300))), 300);
        assert_eq!(behind(1000, 400, Some(Duration::from_secs(300))), 300);
        assert_eq!(behind(1000, 9000, None), 8000, "one put forward makes it look worse, never better");
    }
}
