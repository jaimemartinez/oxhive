//! How long the backups stay: in general, for one machine, and those that nobody may delete yet.
//!
//! What goes is decided in one place (`oxhive_backup::retention`), so that the preview and what
//! is done later cannot say different things.

use super::backup::{blocking, is_good};
use super::identity::Owners;
use super::*;
use crate::tasks::now;
use anyhow::ensure;
use oxhive_backup::retention::{Candidate, Fate, Keep, decide, spare};
use oxhive_backup::{LONGEST_DAYS, Listed, Repo, Unclear, Verified};
use std::collections::HashSet;

const DAY: u64 = 86400;

/// Earlier versions, and whoever wants it simple, give only a number.
pub(crate) fn keep_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Keep, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Number(u32),
        Rule(Keep),
    }
    Ok(match Either::deserialize(d)? {
        Either::Number(n) => Keep::last(n),
        Either::Rule(k) => k,
    })
}

/// And they understand a number, while that is all there is.
fn number_or_keep<S: serde::Serializer>(k: &Keep, s: S) -> std::result::Result<S::Ok, S::Error> {
    if *k == Keep::last(k.last) { s.serialize_u32(k.last) } else { k.serialize(s) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Hours between automatic backups; null turns them off.
    pub every_hours: Option<u32>,
    /// Good automatic backups kept for each machine. A number means that many of the newest.
    #[serde(deserialize_with = "keep_or_number", serialize_with = "number_or_keep")]
    pub keep: Keep,
    /// Days during which nobody can delete a new backup; null for none.
    #[serde(default)]
    pub protect_days: Option<u32>,
}

impl Default for Policy {
    fn default() -> Self {
        Self { every_hours: None, keep: Keep::last(7), protect_days: None }
    }
}

/// What one machine does differently.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnRule {
    #[serde(deserialize_with = "keep_or_number", serialize_with = "number_or_keep")]
    pub keep: Keep,
    #[serde(default)]
    pub protect_days: Option<u32>,
}

/// Beside the general policy, so that changing one never erases the other. By the identity of each
/// machine: a number may be of another tomorrow.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Rules {
    #[serde(default)]
    machines: BTreeMap<String, OwnRule>,
}

pub(super) fn check(keep: &Keep, protect_days: Option<u32>) -> Result<()> {
    if !keep.is_valid() {
        return Err(Error::bad("Keep at least one backup, and at most 1000 of each kind"));
    }
    if protect_days.is_some_and(|d| !(1..=LONGEST_DAYS).contains(&d)) {
        return Err(Error::bad(format!("Backups can be protected from 1 to {LONGEST_DAYS} days")));
    }
    Ok(())
}

pub(super) fn candidate(l: &Listed) -> Candidate {
    Candidate {
        id: l.backup.id.clone(),
        created: l.backup.created,
        good: is_good(&l.verified),
        automatic: l.backup.meta.automatic,
        guarded: l.guard.reason().is_some(),
    }
}

/// Deletes what `fates` says of the list. Somebody may find damage while it deletes, so before each
/// one it looks at those that it counts on: if one is no longer `good`, or not there, it decides again.
pub(super) fn carry_out(
    r: &Repo,
    all: &mut (Vec<Listed>, Vec<String>),
    fates: impl Fn(&[Listed]) -> Vec<(Candidate, Fate)>,
    good: impl Fn(&Option<Verified>) -> bool,
    stopped: impl Fn() -> anyhow::Result<bool>,
) -> anyhow::Result<Vec<String>> {
    let mut deleted = vec![];
    // If they never stop changing, the next time.
    'again: for _ in 0..5 {
        let (go, stay): (Vec<_>, Vec<_>) = fates(&all.0).into_iter().partition(|(_, f)| *f == Fate::Goes);
        let counted: Vec<String> = stay.into_iter().filter(|(c, _)| c.good).map(|(c, _)| c.id).collect();
        for (c, _) in go {
            if stopped()? {
                break 'again;
            }
            if !r.are_all(&counted, &good)? {
                *all = r.list()?;
                continue 'again;
            }
            match r.delete(&c.id) {
                Ok(()) => deleted.push(c.id),
                // Somebody protected it, or began to use it, a moment ago.
                Err(_) if r.guard(&c.id).is_ok_and(|g| g.reason().is_some()) => {}
                // Or deleted it.
                Err(_) if !r.are_all(std::slice::from_ref(&c.id), |_| true)? => deleted.push(c.id),
                Err(e) => return Err(e),
            }
        }
        break;
    }
    all.0.retain(|l| !deleted.contains(&l.backup.id));
    Ok(deleted)
}

/// Whoever sees the task may not see the other machines: which one it is, is in the page.
pub(super) const NOT_FREED: &str = "the space of the deleted ones is not freed, because one of the backups of this server cannot be read. The page Backups says which one";

impl Manager {
    /// Frees what only the deleted backups had, in the first repository. False if something does not
    /// let it, which is no failure of whoever deleted them: the page and the alerts say it.
    pub(super) fn free(&self, r: &Repo) -> bool {
        let e = match r.clean() {
            Ok(done) => {
                if done.is_some() {
                    *self.not_freed.lock().unwrap() = None;
                }
                return true;
            }
            Err(e) => e,
        };
        eprintln!("Warning: the space of the deleted backups is not freed: {e:#}");
        let mut v = json!({ "why": storage::capital(&format!("{e:#}")) });
        if let Some(Unclear(id)) = e.downcast_ref() {
            v["backup"] = json!(id);
            if let Ok(b) = r.get(id) {
                (v["name"], v["created"]) = (json!(b.meta.label), json!(b.created));
            }
        }
        *self.not_freed.lock().unwrap() = Some(v);
        false
    }

    pub(super) fn not_freed(&self) -> Option<Value> {
        self.not_freed.lock().unwrap().clone()
    }

    pub fn backup_policy(&self) -> Policy {
        std::fs::read(self.data.join("backup.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// What somebody chooses in one dialog: how often, how long, and from which hour.
    pub(super) fn automatic(&self) -> impl serde::Serialize + use<> {
        (self.backup_policy(), self.asked_hours())
    }

    pub fn set_backup_policy(&self, p: Policy) -> Result<()> {
        self.set_backup_policy_and_hours(p, None)
    }

    /// With its hours, or the ones that there were. Nothing changes if any of it is wrong.
    pub fn set_backup_policy_and_hours(&self, p: Policy, hours: Option<BackupHours>) -> Result<()> {
        if let Some(h) = hours {
            self.check_hours(h)?;
        }
        if p.every_hours.is_some_and(|h| !(1..=8760).contains(&h)) {
            return Err(Error::bad("Backups run every 1 to 8760 hours"));
        }
        check(&p.keep, p.protect_days)?;
        let _one = self.rules_turn.lock().unwrap();
        careful::still(&self.automatic())?;
        write_atomic(&self.data.join("backup.json"), &serde_json::to_vec_pretty(&p)?)?;
        hours.map_or(Ok(()), |h| self.set_backup_hours(h))
    }

    /// Fails if the file is damaged: without knowing the rules, nothing may be deleted.
    fn rules(&self) -> anyhow::Result<Rules> {
        match std::fs::read(self.data.join("backup-rules.json")) {
            Ok(b) => serde_json::from_slice(&b).context("backup-rules.json is damaged"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Rules::default()),
            Err(e) => Err(e).context("cannot read backup-rules.json"),
        }
    }

    fn change_rules(&self, change: impl FnOnce(&mut Rules) -> Result<()>) -> Result<()> {
        let _one = self.rules_turn.lock().unwrap();
        let mut r = self.rules()?;
        change(&mut r)?;
        Ok(write_atomic(&self.data.join("backup-rules.json"), &serde_json::to_vec_pretty(&r)?)?)
    }

    /// What is written by identity, of the machines and containers that are here and by their number.
    pub(super) fn numbered<T: Clone>(&self, all: &BTreeMap<String, T>) -> BTreeMap<u32, T> {
        let here = self.entries().into_iter().map(|e| e.vm()).filter_map(|v| Some((v.id, v.identity?))).chain(self.box_identities());
        here.filter_map(|(id, uid)| Some((id, all.get(&uid)?.clone()))).collect()
    }

    pub(super) fn uid_of(&self, id: u32) -> anyhow::Result<String> {
        let of = self.entry(id).ok().and_then(|e| e.vm().identity).or_else(|| self.box_identities().remove(&id));
        of.with_context(|| format!("{id} is not here or has no identity"))
    }

    fn rules_here(&self) -> anyhow::Result<BTreeMap<u32, OwnRule>> {
        Ok(self.numbered(&self.rules()?.machines))
    }

    pub fn own_rules(&self) -> BTreeMap<u32, OwnRule> {
        self.rules_here().unwrap_or_default()
    }

    /// `None` goes back to the general rule.
    pub fn set_own_rule(self: &Arc<Self>, id: u32, rule: Option<OwnRule>) -> Result<()> {
        let e = self.entry(id)?;
        if let Some(r) = &rule {
            check(&r.keep, r.protect_days)?;
        }
        let uid = self.identify(&e).ok_or_else(|| Error::conflict("Something else is being done with this machine: try again when it ends"))?;
        self.change_rules(|all| {
            // With the turn: once it is being moved, what it has is already on its way.
            e.require_here()?;
            careful::still(&all.machines.get(&uid))?;
            match rule {
                Some(r) => all.machines.insert(uid, r),
                None => all.machines.remove(&uid),
            };
            Ok(())
        })?;
        self.share_rules(&e);
        Ok(())
    }

    pub(super) fn backup_rule_of(&self, uid: &str) -> anyhow::Result<Option<OwnRule>> {
        let _one = self.rules_turn.lock().unwrap();
        Ok(self.rules()?.machines.remove(uid))
    }

    /// Of a machine that arrives or leaves.
    pub(super) fn replace_backup_rule(&self, uid: &str, rule: Option<OwnRule>) -> Result<()> {
        if self.backup_rule_of(uid)? == rule {
            return Ok(());
        }
        self.change_rules(|all| {
            match rule {
                Some(r) => all.machines.insert(uid.into(), r),
                None => all.machines.remove(uid),
            };
            Ok(())
        })
    }

    /// The machine is going away: whoever gets its number next is another.
    pub(super) fn release_backups(&self, vm: &Vm, groups: Option<net_groups::Names>) -> Result<()> {
        self.remember_gone(vm, groups)?;
        let Some(uid) = &vm.identity else { return Ok(()) };
        self.forget_replica(vm.id, uid)?;
        self.forget_away(uid)?;
        self.forget_snapshot_rule(uid)?;
        self.forget_actions(uid);
        self.change_rules(|all| {
            all.machines.remove(uid);
            Ok(())
        })
    }

    /// Seconds that a new backup of the machine is protected.
    pub(super) fn protection_of(&self, id: u32) -> anyhow::Result<Option<u64>> {
        let own = self.rules_here()?.remove(&id);
        let days = own.map_or_else(|| self.backup_policy().protect_days, |o| o.protect_days);
        Ok(days.map(|d| u64::from(d) * DAY))
    }

    /// What happens to the backups of one machine with this rule.
    fn fates(id: u32, all: &[Listed], keep: &Keep, owners: &Owners) -> Vec<(Candidate, Fate)> {
        let mine = all.iter().filter(|l| owners.is_own(&l.backup, id) && !replicas::is_point(&l.backup));
        decide(mine.map(candidate).collect(), keep, now())
    }

    /// Of each one, the backup that would be too old for its rule if the newer ones were whole.
    pub(super) fn last_whole(&self, all: &[Listed], owners: &Owners) -> Value {
        let (Ok(rules), general, now) = (self.rules_here(), self.backup_policy().keep, now()) else { return json!({}) };
        let mut out = serde_json::Map::new();
        for id in self.entries().iter().map(|e| e.vm().id).chain(self.box_identities().into_keys()) {
            // One of today that nobody has read is being read now.
            let mine: Vec<&Listed> = all.iter().filter(|l| owners.is_own(&l.backup, id) && !replicas::is_point(&l.backup) && (l.verified.is_some() || l.backup.created + DAY < now)).collect();
            let mut whole = mine.iter().filter(|l| is_good(&l.verified) && l.backup.created <= now);
            let Some(last) = whole.next() else { continue };
            let as_whole = mine.iter().map(|l| Candidate { good: true, guarded: false, ..candidate(l) }).collect();
            let keep = rules.get(&id).map_or(&general, |o| &o.keep);
            if last.backup.meta.automatic && decide(as_whole, keep, now).iter().any(|(c, f)| *f == Fate::Goes && c.id == last.backup.id) {
                out.insert(id.to_string(), json!({ "id": last.backup.id, "created": last.backup.created }));
            }
        }
        out.into()
    }

    /// After an automatic backup, which is made and is whole whatever happens to the old ones.
    pub(super) async fn prune_after(self: &Arc<Self>, id: u32) -> Option<String> {
        let what = match self.prune(id).await {
            Ok(true) => return None,
            Ok(false) => NOT_FREED.into(),
            Err(e) => format!("its rule could not delete the old ones. {}", storage::capital(&e.message)),
        };
        Some(format!("The backup is made and is whole, but {what}"))
    }

    /// Deletes the automatic backups of a machine that its rule does not want. False if their space
    /// is not freed.
    pub(super) async fn prune(self: &Arc<Self>, id: u32) -> Result<bool> {
        let this = self.clone();
        let (deleted, freed) = self.repo(move |r| {
            let rules = this.rules_here()?;
            let keep = rules.get(&id).map_or_else(|| this.backup_policy().keep, |o| o.keep);
            let mut all = r.list()?;
            let (owners, uid) = (this.owners(), this.uid_of(id)?);
            // Whichever server said that it is held, and even if it was a moment ago.
            let deleted = carry_out(r, &mut all, |all| Self::fates(id, all, &keep, &owners), is_good, || r.is_held(&uid))?;
            let freed = deleted.is_empty() || this.free(r);
            this.forget_gone(&all.0, &all.1)?;
            Ok((deleted, freed))
        })
        .await?;
        self.forget_trials(|t| deleted.iter().any(|d| d == t));
        self.forget_looks(|t| deleted.iter().any(|d| d == t));
        Ok(freed)
    }

    /// What would go with a rule, before anybody saves it: for one machine, or for all that do
    /// not have a rule of their own.
    pub async fn preview_rule(self: &Arc<Self>, id: Option<u32>, keep: Keep) -> Result<Value> {
        check(&keep, None)?;
        if let Some(id) = id {
            self.entry(id)?;
        }
        let this = self.clone();
        Ok(self.repo(move |r| {
            let rules = this.rules_here()?;
            let (all, unreadable) = r.list()?;
            let ids: Vec<u32> = match id {
                Some(id) => vec![id],
                None => this.entries().iter().map(|e| e.vm().id).chain(this.box_identities().into_keys()).filter(|id| !rules.contains_key(id)).collect(),
            };
            let (mut items, mut go, owners) = (vec![], HashSet::new(), this.owners());
            for id in ids {
                for (c, fate) in Self::fates(id, &all, &keep, &owners) {
                    items.push(json!({ "id": c.id, "vm": id, "created": c.created, "fate": fate }));
                    if fate == Fate::Goes {
                        go.insert(c.id);
                    }
                }
            }
            // With an unreadable record or list, nothing is freed until it is dealt with.
            let freed = if unreadable.is_empty() { r.would_free(&go)? } else { None };
            Ok(json!({ "items": items, "goes": go.len(), "freed": freed }))
        })
        .await?)
    }

    /// All the backups of the machine that this one is of, which was deleted here, and what becomes of
    /// each if somebody deletes them. The last whole one stays until the machine that has its number
    /// now has another; that one goes in the list too, and stays.
    fn left_behind(all: &[Listed], owners: &Owners, backup: &str) -> anyhow::Result<Vec<(Candidate, Fate)>> {
        let b = &all.iter().find(|l| l.backup.id == backup).ok_or_else(|| NotNow("That backup is not here any more".into()))?.backup;
        let (Some(uid), Some(id), Some(_)) = (owners.uid(b), owners.of(b).0, owners.deleted(b)) else {
            return Err(NotNow("That backup is not of a machine that was deleted on this node: it may still be alive in another. Delete its backups one by one".into()).into());
        };
        let mut out: Vec<_> = all.iter().filter(|l| owners.uid(&l.backup) == Some(uid)).map(candidate).map(|c| { let f = if c.guarded { Fate::Guarded } else { Fate::Goes }; (c, f) }).collect();
        out.sort_by_key(|(c, _)| std::cmp::Reverse(c.created));
        out.extend(all.iter().filter(|l| owners.is_own(&l.backup, id) && is_good(&l.verified)).max_by_key(|l| l.backup.created).map(|l| (candidate(l), Fate::Whole)));
        spare(&mut out, |c| c.good);
        // Better one that nobody read than none.
        let read: HashSet<&str> = all.iter().filter(|l| l.verified.is_some()).map(|l| l.backup.id.as_str()).collect();
        spare(&mut out, |c| c.good || !read.contains(c.id.as_str()));
        out.iter_mut().filter(|(c, f)| *f == Fate::Whole && !c.good).for_each(|(_, f)| *f = Fate::Unsure);
        Ok(out)
    }

    fn require_calm(r: &Repo, all: &(Vec<Listed>, Vec<String>), owners: &Owners, backup: &str) -> anyhow::Result<()> {
        ensure!(all.1.is_empty(), NotNow("Nothing is deleted while the record of a backup cannot be read: delete that one first".into()));
        let uid = all.0.iter().find(|l| l.backup.id == backup).and_then(|l| owners.uid(&l.backup));
        ensure!(!uid.is_some_and(|u| r.is_held(u).unwrap_or(true)), NotNow("The last backup of that machine looked like an attack, so a person has to say which one is good: delete the others one by one".into()));
        Ok(())
    }

    /// What deleting the backups of an earlier machine would do, without doing it.
    pub async fn preview_earlier(self: &Arc<Self>, backup: String) -> Result<Value> {
        let this = self.clone();
        Ok(self.repo(move |r| {
            let (all, owners) = (r.list()?, this.owners());
            Self::require_calm(r, &all, &owners, &backup)?;
            let fates = Self::left_behind(&all.0, &owners, &backup)?;
            let go: HashSet<String> = fates.iter().filter(|(_, f)| *f == Fate::Goes).map(|(c, _)| c.id.clone()).collect();
            let theirs = |id: &str| all.0.iter().any(|l| l.backup.id == id && owners.deleted(&l.backup).is_some());
            let items: Vec<Value> = fates.iter().filter(|(c, _)| theirs(&c.id)).map(|(c, f)| json!({ "id": c.id, "created": c.created, "fate": f })).collect();
            Ok(json!({ "goes": go.len(), "freed": r.would_free(&go)?, "takes": r.would_free(&items.iter().filter_map(|i| i["id"].as_str().map(str::to_owned)).collect())?, "items": items }))
        })
        .await?)
    }

    /// No rule deletes them: only somebody who asks for it.
    pub async fn delete_earlier(self: &Arc<Self>, backup: String) -> Result<String> {
        let this = self.clone();
        super::backup::tell_whose(&self.first, &backup).await;
        let (deleted, stay, freed) = self.repo(move |r| {
            let (mut all, owners) = (r.list()?, this.owners());
            Self::require_calm(r, &all, &owners, &backup)?;
            // Before the first one goes, because the one that was named may be it.
            let these: HashSet<String> = Self::left_behind(&all.0, &owners, &backup)?.into_iter().map(|(c, _)| c.id).collect();
            // If it decides again, what it was named by may be gone: any other of them is the same.
            let fates = |all: &[Listed]| {
                let one = all.iter().find(|l| these.contains(&l.backup.id) && owners.deleted(&l.backup).is_some());
                one.and_then(|l| Self::left_behind(all, &owners, &l.backup.id).ok()).unwrap_or_default()
            };
            let deleted = carry_out(r, &mut all, fates, is_good, || Ok(false))?;
            let stay = all.0.iter().filter(|l| these.contains(&l.backup.id) && owners.deleted(&l.backup).is_some()).count();
            let freed = deleted.is_empty() || this.free(r);
            this.forget_gone(&all.0, &all.1)?;
            Ok((deleted, stay, freed))
        })
        .await?;
        self.forget_trials(|t| deleted.iter().any(|d| d == t));
        self.forget_looks(|t| deleted.iter().any(|d| d == t));
        let but = if freed { String::new() } else { format!(", but {NOT_FREED}") };
        Ok(format!("{} deleted, {stay} left{but}", deleted.len()))
    }

    /// Nobody can delete the backup for `days` from now.
    pub async fn protect_backup(self: &Arc<Self>, place: Place, id: String, days: u32) -> Result<()> {
        check(&Keep::last(1), Some(days))?;
        let v = self.vault(place)?;
        super::backup::tell_whose(&v, &id).await;
        let until = now() + u64::from(days) * DAY;
        blocking(move || Repo::protect(&*v.get()?, &id, until)).await.map_err(|e| Error::conflict(storage::capital(&format!("{e:#}"))))?;
        // The second copy follows.
        self.copies.wake.notify_one();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    async fn ids(lab: &Lab) -> Vec<String> {
        lab.0.backups().await.unwrap()["items"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().to_string()).collect()
    }

    fn policy(keep: u32, protect_days: Option<u32>) -> Policy {
        Policy { every_hours: Some(24), keep: Keep::last(keep), protect_days }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_preview_says_what_is_done_later() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        // What earlier versions wrote.
        std::fs::write(lab.1.join("backup.json"), br#"{"every_hours":24,"keep":4}"#).unwrap();
        assert_eq!(m.backup_policy().keep, Keep::last(4));
        // And what they read: a number, until somebody asks for days.
        assert_eq!(serde_json::to_value(m.backup_policy()).unwrap()["keep"], 4);
        let days = Policy { keep: Keep { daily: 3, ..Keep::last(4) }, ..m.backup_policy() };
        assert_eq!(serde_json::to_value(&days).unwrap()["keep"]["daily"], 3);
        for _ in 0..4 {
            m.backup(100, true).await.unwrap();
        }
        m.backup(100, false).await.unwrap();
        let p = m.preview_rule(None, Keep::last(2)).await.unwrap();
        assert_eq!((p["goes"].as_u64(), p["items"].as_array().unwrap().len()), (Some(2), 5), "{p}");
        assert!(m.preview_rule(None, Keep::default()).await.is_err() && m.preview_rule(Some(9), Keep::last(1)).await.is_err());
        assert_eq!(ids(&lab).await.len(), 5, "it only looks");
        let gone: Vec<&str> = p["items"].as_array().unwrap().iter().filter(|i| i["fate"] == "goes").map(|i| i["id"].as_str().unwrap()).collect();

        m.set_own_rule(100, Some(OwnRule { keep: Keep::last(2), protect_days: None })).unwrap();
        m.set_backup_policy(policy(1, None)).unwrap();
        assert_eq!(m.preview_rule(None, Keep::last(1)).await.unwrap()["goes"], 0, "it has a rule of its own");
        m.prune(100).await.unwrap();
        let left = ids(&lab).await;
        assert!(left.len() == 3 && gone.iter().all(|g| !left.contains(&g.to_string())), "{left:?}");
        m.set_own_rule(100, None).unwrap();
        m.prune(100).await.unwrap();
        assert_eq!(ids(&lab).await.len(), 2, "one, and the one made by hand");
        // Without knowing the rules, nothing is deleted.
        m.backup(100, true).await.unwrap();
        std::fs::write(lab.1.join("backup-rules.json"), b"{").unwrap();
        m.backup(100, true).await.unwrap_err();
        assert_eq!(ids(&lab).await.len(), 2, "it was refused before starting, because its protection is not known");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn neither_a_rule_nor_a_person_deletes_what_is_protected() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(policy(1, Some(30))).unwrap();
        assert!(m.set_backup_policy(policy(1, Some(0))).is_err() && m.set_backup_policy(policy(1, Some(9999))).is_err());
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        let all = ids(&lab).await;
        assert_eq!(all.len(), 3);
        let p = m.preview_rule(Some(100), Keep::last(1)).await.unwrap();
        assert_eq!(p["items"].as_array().unwrap().iter().map(|i| i["fate"].as_str().unwrap()).collect::<Vec<_>>(), ["last", "guarded", "guarded"]);
        // Lowering the rule afterwards only counts for the new ones.
        m.set_backup_policy(policy(1, None)).unwrap();
        for id in &all {
            assert!(m.delete_backup(Place::First, id.clone()).await.unwrap_err().message.contains("nobody can shorten"));
        }
        m.backup(100, true).await.unwrap();
        assert_eq!(ids(&lab).await.len(), 4);
        assert!(m.protect_backup(Place::First, all[0].clone(), 1).await.is_err(), "not shorter");
        m.protect_backup(Place::First, all[0].clone(), 60).await.unwrap();
        // The whole of what the page says that it takes, which is also what the command takes.
        assert_eq!(m.backups_page().await.unwrap()["longest_protection"], LONGEST_DAYS);
        assert!(m.set_backup_policy(policy(1, Some(LONGEST_DAYS + 1))).unwrap_err().message.contains(&LONGEST_DAYS.to_string()));
        assert!(m.protect_backup(Place::First, all[0].clone(), LONGEST_DAYS + 1).await.is_err());
        m.protect_backup(Place::First, all[0].clone(), LONGEST_DAYS).await.unwrap();
        m.set_backup_policy(policy(1, Some(LONGEST_DAYS))).unwrap();
        let free = ids(&lab).await.into_iter().find(|id| !all.contains(id)).unwrap();
        m.backup(100, true).await.unwrap();
        // The one that was made while nothing was protected goes by its rule, and only that one.
        let left = ids(&lab).await;
        assert!(left.len() == 4 && all.iter().all(|id| left.contains(id)) && !left.contains(&free), "{left:?}");
        // Nor by deleting the machine.
        m.delete(100).await.unwrap();
        assert_eq!(ids(&lab).await, left);
    }

    /// Two share a damaged piece and only one was read: the other does not count, or the only whole one would go.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rule_does_not_keep_one_with_a_damaged_piece_instead_of_a_whole_one() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(policy(9, None)).unwrap();
        let pieces = || -> Vec<std::path::PathBuf> {
            let shards = std::fs::read_dir(lab.1.join("backups/chunks")).unwrap();
            shards.flat_map(|s| std::fs::read_dir(s.unwrap().path()).unwrap()).map(|f| f.unwrap().path()).collect()
        };
        let write = async |io: &str| {
            m.start(100).await.unwrap();
            lab.guest(0, io).await;
            m.stop(100).await.unwrap();
        };
        write("write -P 1 0 1M").await;
        m.backup(100, true).await.unwrap();
        let (whole, before) = (ids(&lab).await.remove(0), pieces());
        // The newest has something of its own too, or it would be the same backup twice.
        write("write -P 2 0 1M").await;
        m.backup(100, true).await.unwrap();
        let shared: Vec<_> = pieces().into_iter().filter(|p| !before.contains(p)).collect();
        write("write -P 3 8M 1M").await;
        m.backup(100, true).await.unwrap();
        let newest = ids(&lab).await.remove(0);
        // The piece that both have, and the list of pieces of the second.
        for p in shared {
            std::fs::write(p, b"broken").unwrap();
        }
        // Only read: the machine has it still, and it would be repaired.
        assert_eq!(m.repo(move |r| r.verify(&newest, &mut |_| Ok(()))).await.unwrap().damage.len(), 1);
        let goes = m.preview_rule(None, Keep::last(1)).await.unwrap();
        assert_eq!(goes["goes"], 0, "the only whole one would go: {goes}");
        assert_eq!(goes["freed"], Value::Null, "nothing is freed while a list is missing: {goes}");
        m.set_backup_policy(policy(1, None)).unwrap();
        m.prune(100).await.unwrap();
        let left = lab.0.backups().await.unwrap();
        assert_eq!(m.backups_page().await.unwrap()["last_whole"]["100"]["id"], whole.as_str(), "it is old for the rule, and the page says why it stays");
        assert!(ids(&lab).await.contains(&whole) && left["items"].as_array().unwrap().iter().filter(|b| b["verified"]["damaged"] == 0).count() == 1, "{left}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn those_of_a_deleted_machine_go_when_somebody_asks_and_the_last_whole_one_waits() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        for _ in 0..3 {
            m.backup(100, false).await.unwrap();
        }
        let old = ids(&lab).await;
        assert!(m.preview_earlier(old[0].clone()).await.unwrap_err().message.contains("not of a machine that was deleted"));
        assert!(m.delete_earlier(old[0].clone()).await.is_err() && ids(&lab).await == old, "the machine is here");
        m.delete(100).await.unwrap();
        // With its number, but it is another.
        m.restore_backup(old[0].clone(), Some(100), false, vec![]).await.unwrap();
        m.protect_backup(Place::First, old[2].clone(), 1).await.unwrap();
        let p = m.preview_earlier(old[1].clone()).await.unwrap();
        // The protected one is whole and stays, so none has to be kept for that.
        assert_eq!((&p["goes"], p["items"].as_array().unwrap().len()), (&json!(2), 3), "{p}");
        // The new one gets its identity with its first backup, and its rule only looks at its own.
        m.set_backup_policy(policy(1, None)).unwrap();
        for _ in 0..2 {
            m.backup(100, true).await.unwrap();
        }
        let left = ids(&lab).await;
        assert!(left.len() == 4 && old.iter().all(|o| left.contains(o)), "no rule touches them: {left:?}");

        let lab = Lab::new().await;
        let m = lab.0.clone();
        for _ in 0..3 {
            m.backup(100, false).await.unwrap();
        }
        let old = ids(&lab).await;
        m.delete(100).await.unwrap();
        m.restore_backup(old[0].clone(), Some(100), false, vec![]).await.unwrap();
        let p = m.preview_earlier(old[1].clone()).await.unwrap();
        assert_eq!((&p["goes"], &p["items"][0]["id"], &p["items"][0]["fate"]), (&json!(2), &json!(old[0]), &json!("whole")), "{p}");
        assert_eq!(m.delete_earlier(old[1].clone()).await.unwrap(), "2 deleted, 1 left");
        assert_eq!(ids(&lab).await, old[..1]);
        assert_eq!(m.delete_earlier(old[0].clone()).await.unwrap(), "0 deleted, 1 left", "the new one has none");
        m.backup(100, false).await.unwrap();
        assert_eq!(m.preview_earlier(old[0].clone()).await.unwrap()["goes"], 1);
        assert_eq!(m.delete_earlier(old[0].clone()).await.unwrap(), "1 deleted, 0 left");
        let left = ids(&lab).await;
        assert!(left.len() == 1 && left[0] != old[0], "only its own");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_that_is_made_is_no_failure_because_of_the_old_ones() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(policy(1, None)).unwrap();
        let write = async |value: u8| {
            m.start(100).await.unwrap();
            lab.guest(0, &format!("write -P {value} 0 1M")).await;
            m.stop(100).await.unwrap();
        };
        write(1).await;
        m.backup(100, false).await.unwrap();
        let by_hand = ids(&lab).await.remove(0);
        for s in std::fs::read_dir(lab.1.join("backups/chunks")).unwrap() {
            std::fs::read_dir(s.unwrap().path()).unwrap().for_each(|f| std::fs::remove_file(f.unwrap().path()).unwrap());
        }
        m.verify_backup(Place::First, by_hand.clone()).await.unwrap_err();
        write(2).await;
        assert_eq!(m.backup(100, true).await.unwrap(), None, "nothing had to go");
        write(3).await;
        let said = m.backup(100, true).await.unwrap().unwrap();
        assert!(said.starts_with("The backup is made and is whole, but the space of the deleted ones is not freed"), "{said}");
        let page = m.backups_page().await.unwrap();
        assert!(page["not_freed"]["backup"] == by_hand.as_str() && page["not_freed"]["name"] == "lab" && page["items"].as_array().unwrap().len() == 2, "{page}");
        assert!(m.backup_notices().await.iter().any(|n| n["subject"] == "not-freed" && n["detail"].as_str().unwrap().contains(&by_hand)));
        assert_eq!(m.delete_backup(Place::First, by_hand).await.unwrap(), None);
        assert!(m.not_freed().is_none() && m.backup_notices().await.is_empty(), "{:?}, {:?}", m.not_freed(), m.backup_notices().await);
        lab.end().await;
    }

    /// Damage found while it deletes: what it counted on is looked at before each one.
    #[test]
    fn a_rule_that_is_deleting_decides_again() {
        use oxhive_backup::{Meta, Source};
        let dir = std::env::temp_dir().join(format!("oxhive-again-{}", crate::auth::random_hex(6).unwrap()));
        let r = Repo::open(&dir).unwrap();
        let save = |value: u8| {
            let source = Source { name: "disk-0".into(), size: 4096, zeros: vec![], base: None, read: Box::new(move |_, b| { b.fill(value); Ok(()) }) };
            let b = r.create(Meta { owner: "100".into(), label: "x".into(), automatic: true, config: Value::Null }, vec![source], &mut |_| Ok(())).unwrap();
            r.verify(&b.id, &mut |_| Ok(())).unwrap();
            b.id
        };
        let chunks = || -> Vec<std::path::PathBuf> {
            std::fs::read_dir(dir.join("chunks")).unwrap().flat_map(|s| std::fs::read_dir(s.unwrap().path()).unwrap()).map(|f| f.unwrap().path()).collect()
        };
        let old: Vec<String> = (1..5).map(&save).collect();
        let before = chunks();
        let newest = save(9);
        let fates = |all: &[Listed]| decide(all.iter().map(candidate).collect(), &Keep::last(1), now());
        let (asked, mut all) = (std::cell::Cell::new(0), r.list().unwrap());
        let deleted = carry_out(&r, &mut all, fates, is_good, || {
            asked.set(asked.get() + 1);
            // Two are gone when somebody reads the only one that it was going to leave.
            if asked.get() == 3 {
                chunks().iter().filter(|p| !before.contains(p)).for_each(|p| std::fs::write(p, b"broken").unwrap());
                assert!(!r.verify(&newest, &mut |_| Ok(())).unwrap().damage.is_empty());
            }
            Ok(false)
        }).unwrap();
        let left: Vec<String> = all.0.into_iter().map(|l| l.backup.id).collect();
        assert_eq!(deleted.len(), 3, "{deleted:?}");
        assert!(left.len() == 2 && left.contains(&newest) && old.iter().any(|o| left.contains(o)), "{left:?}");
        assert!(r.list().unwrap().0.iter().any(|l| is_good(&l.verified)), "a whole one is left");

        // Those that somebody else deletes before it gets to them are gone, and that is all.
        left.iter().for_each(|id| r.delete(id).unwrap());
        (20..24).for_each(|v| _ = save(v));
        let mut all = r.list().unwrap();
        let newest = all.0[0].backup.id.clone();
        let other = || r.list().unwrap().0.iter().skip(1).for_each(|l| r.delete(&l.backup.id).unwrap());
        let deleted = carry_out(&r, &mut all, |all| decide(all.iter().map(candidate).collect(), &Keep::last(1), now()), is_good, || { other(); Ok(false) }).unwrap();
        assert!(deleted.len() == 3 && !deleted.contains(&newest), "{deleted:?}");
        assert_eq!(r.list().unwrap().0.into_iter().map(|l| l.backup.id).collect::<Vec<_>>(), [newest]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
