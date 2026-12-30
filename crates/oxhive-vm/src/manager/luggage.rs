//! The rules that a machine has of its own, for its backups and its snapshots, go with it to the node
//! that has it now. With a move they go in the offer. For a node that dies they are in the shared
//! copy of its configuration, because nobody could ask it then.
//!
//! What another node wrote is read whole or not at all: half a rule would delete what the whole one keeps.

use super::storage::aside;
use super::*;
use oxhive_backup::retention::Keep;

/// For the place of the backups to say whether it is there.
const LOOK: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Kit {
    pub(super) backups: Option<OwnRule>,
    pub(super) snapshots: Option<SnapshotRule>,
}

/// What is done for a machine on a node, whichever rule says it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cover {
    backup_hours: Option<u32>,
    backups: Keep,
    protect_days: Option<u32>,
    snapshot_hours: Option<u32>,
    snapshots: Keep,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Luggage {
    pub(super) own: Kit,
    #[serde(default)]
    was: Cover,
    /// Its accepted tags (`tags.rs`). Apart, because without understanding them the rules are still taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tags: Option<Value>,
    /// Its groups in the networks of the node (`net_groups.rs`), if they are known. Apart for the same reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) groups: Option<Value>,
    /// Who had it, only in the shared copy: to say who is without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) people: Option<Value>,
    /// Only in the shared copy: the last node where it ran, if whoever wrote this took it and could not start it. `was` is of that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ran_on: Option<String>,
}

/// A machine that came without a move, from the shared copy of its configuration.
#[derive(Debug)]
pub struct Brought {
    pub(super) from: String,
    pub(super) rules: Option<Value>,
    /// Why they could not be written here.
    pub(super) lost: Option<String>,
}

fn every(hours: u32) -> String {
    if hours == 1 { "every hour".into() } else { format!("every {hours} hours") }
}

pub(super) fn words(k: &Keep) -> String {
    let all = [(k.last, "newest"), (k.daily, "daily"), (k.weekly, "weekly"), (k.monthly, "monthly"), (k.yearly, "yearly")];
    all.into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}")).collect::<Vec<_>>().join(", ")
}

/// Less of any kind: that others are more does not bring those back.
fn is_less(now: &Keep, was: &Keep) -> bool {
    let of = |k: &Keep| [k.last, k.daily, k.weekly, k.monthly, k.yearly];
    of(now).into_iter().zip(of(was)).any(|(n, w)| n < w)
}

fn compare(what: &str, (now, keep): (Option<u32>, &Keep), (was, kept): (Option<u32>, &Keep), out: &mut Vec<String>) {
    let Some(was) = was else { return };
    match now {
        None => return out.push(format!("no automatic {what} are made, and it had one {}", every(was))),
        Some(now) if now > was => out.push(format!("automatic {what} are made {}, and it had one {}", every(now), every(was))),
        _ => {}
    }
    if is_less(keep, kept) {
        out.push(format!("the automatic {what} that stay are {}, and they were {}", words(keep), words(kept)));
    }
}

impl Cover {
    /// What it lacks of what there was.
    fn less_than(&self, was: &Self) -> Vec<String> {
        let mut out = vec![];
        compare("backups", (self.backup_hours, &self.backups), (was.backup_hours, &was.backups), &mut out);
        if let Some(days) = was.protect_days.filter(|d| was.backup_hours.is_some() && self.backup_hours.is_some() && self.protect_days.is_none_or(|n| n < *d)) {
            let now = self.protect_days.map_or("are not protected from being deleted".into(), |n| format!("are protected for {n} days"));
            out.push(format!("new backups {now}, and they were protected for {days} days"));
        }
        compare("snapshots", (self.snapshot_hours, &self.snapshots), (was.snapshot_hours, &was.snapshots), &mut out);
        out
    }
}

impl Kit {
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn name(&self) -> &'static str {
        match (&self.backups, &self.snapshots) {
            (Some(_), Some(_)) => "own rules for backups and snapshots",
            (Some(_), None) => "own rule for backups",
            _ => "own rule for snapshots",
        }
    }

    fn is_good(&self) -> bool {
        self.backups.iter().all(|r| retain::check(&r.keep, r.protect_days).is_ok()) && self.snapshots.iter().all(|r| r.check().is_ok())
    }

    fn many(&self) -> bool {
        self.backups.is_some() && self.snapshots.is_some()
    }
}

impl Luggage {
    /// `None` if it is of a version that says something that this one does not know.
    pub(super) fn read(v: &Value) -> Option<Self> {
        let l: Self = serde_json::from_value(v.clone()).ok()?;
        l.own.is_good().then_some(l)
    }

    /// It has not run on this node yet, so how it was protected is still what `b` says.
    pub(super) fn is_still_of(&mut self, b: &Brought) {
        if let Some(l) = b.rules.as_ref().and_then(Self::read) {
            (self.was, self.ran_on) = (l.was, Some(b.from.clone()));
        }
    }

    /// For whoever moves it. `there` is what the other node lacks, if it said it.
    pub(super) fn tell(&self, name: &str, there: Option<&[String]>) -> Vec<String> {
        let (mut out, own, many) = (vec![], self.own.name(), self.own.many());
        match there {
            Some(_) if self.own.is_empty() => {}
            Some(_) => out.push(format!("Its {own} {} with it", if many { "go" } else { "goes" })),
            None if !self.own.is_empty() => out.push(format!("Its {own} {} not go: the Oxhive of {name} is older. The general ones of {name} count there until somebody sets others", if many { "do" } else { "does" })),
            None if self.was.backup_hours.or(self.was.snapshot_hours).is_some() => out.push(format!("The Oxhive of {name} is older and does not say whether its rules for backups and snapshots protect the machine less")),
            None => {}
        }
        if let Some(less) = there.filter(|l| !l.is_empty()) {
            out.push(format!("On {name} it is less protected: {}", less.join("; ")));
        }
        out
    }

    /// Only what somebody has to know before it goes.
    pub(super) fn warn(&self, name: &str, there: Option<&[String]>) -> Vec<String> {
        let mut all = self.tell(name, there);
        if there.is_some() && !self.own.is_empty() {
            all.remove(0);
        }
        all
    }
}

/// The rules alone, with the same care.
pub(super) fn whole(v: &Value) -> Option<Kit> {
    serde_json::from_value(v.clone()).ok().filter(Kit::is_good)
}

/// Sentences after another one, or nothing.
pub(super) fn after(all: &[String]) -> String {
    all.iter().map(|s| format!(". {s}")).collect()
}

impl Manager {
    fn cover(&self, own: &Kit) -> anyhow::Result<Cover> {
        let (general, snaps) = (self.backup_policy(), self.general_snapshot_rule()?);
        let (backups, protect_days) = own.backups.as_ref().map_or((general.keep, general.protect_days), |r| (r.keep, r.protect_days));
        let snaps = own.snapshots.unwrap_or(snaps);
        Ok(Cover { backup_hours: general.every_hours, backups, protect_days, snapshot_hours: snaps.every_hours, snapshots: snaps.keep })
    }

    /// Fails if a file with rules is damaged: nobody knows then what the machine has.
    pub(super) fn luggage(&self, vm: &Vm) -> anyhow::Result<Luggage> {
        let uid = vm.identity.as_deref().unwrap_or_default();
        let own = Kit { backups: self.backup_rule_of(uid)?, snapshots: self.snapshot_rule_of(uid)? };
        Ok(Luggage { was: self.cover(&own)?, own, tags: self.tags_to_send(vm), groups: self.groups_to_send(vm), people: None, ran_on: None })
    }

    /// What the machine has of its own here is this from now on, and nothing else.
    pub(super) fn unpack(&self, vm: &Vm, own: &Kit) -> Result<()> {
        let Some(uid) = vm.identity.as_deref() else { return Ok(()) };
        // They are written by identity, and what this node decided for another one that is here stays.
        if let Some(other) = self.same_identity(vm) {
            if !own.is_empty() {
                eprintln!("Warning: the rules that machine {} brings do not count: it has the same identity as {other}", vm.id);
            }
            return Ok(());
        }
        self.replace_backup_rule(uid, own.backups.clone())?;
        self.replace_snapshot_rule(uid, own.snapshots)
    }

    /// It is on another node, which has them.
    pub(super) fn leave_rules(&self, vm: &Vm) {
        // One that stays does nothing without its machine, and if it comes back, what it brings counts.
        if let Err(e) = self.unpack(vm, &Kit::default()) {
            eprintln!("Warning: the rules of machine {}, which left, could not be removed: {}", vm.id, e.message);
        }
        self.drop_tags(vm);
    }

    /// What this node does less for a machine than the one that had it.
    pub(super) async fn less_here(&self, l: &Luggage) -> anyhow::Result<Vec<String>> {
        let now = self.cover(&l.own)?;
        let mut out = now.less_than(&l.was);
        if l.was.backup_hours.is_some() && now.backup_hours.is_some() {
            let first = self.first.clone();
            match aside(LOOK, move || first.state()).await {
                Some(("plain" | "ready", _)) => {}
                Some(("new", _)) => out.push("its repository of backups has not been created".into()),
                Some((_, why)) => out.push(format!("its repository of backups cannot be used now{}", why.map(|w| format!(" ({w})")).unwrap_or_default())),
                None => out.push("its repository of backups does not answer".into()),
            }
        }
        Ok(out)
    }

    /// The same before it comes, if its rules could be written here.
    pub(super) async fn takes(&self, l: &Luggage) -> anyhow::Result<Vec<String>> {
        self.backup_rule_of("")?;
        self.less_here(l).await
    }

    /// For the Activity of the node that has the machine now.
    pub(super) async fn arrived_with(&self, from: &str, rules: Option<&Value>) -> Vec<String> {
        let Some(l) = rules.and_then(Luggage::read) else {
            return vec![format!("{from} did not say whether it had rules of its own for backups and snapshots, so those of this node count")];
        };
        let mut out = vec![];
        if !l.own.is_empty() {
            out.push(format!("Its {} came with it", l.own.name()));
        }
        match self.less_here(&l).await {
            Ok(less) if less.is_empty() => {}
            Ok(less) => out.push(format!("It is less protected here: {}", less.join("; "))),
            Err(e) => out.push(format!("It is not known how it is protected here: {e:#}")),
        }
        out
    }

    /// What to write of a machine that high availability has started here.
    pub async fn tell_brought(self: &Arc<Self>, id: u32, b: Option<Brought>) -> Option<String> {
        let b = b?;
        let mut all = vec![format!("From {}", b.from)];
        match b.lost {
            Some(why) => all.push(format!("Its own rules for backups and snapshots could not be written here, so the general ones count: {why}")),
            None => all.extend(self.arrived_with(&b.from, b.rules.as_ref()).await),
        }
        all.extend(self.holders_said(id));
        all.extend(self.tags_said(id));
        all.extend(self.groups_said(id).await);
        Some(all.join(". "))
    }

    /// The other nodes learn at once what was decided about a protected machine, also if it is off.
    pub(super) fn share_rules(self: &Arc<Self>, e: &Arc<Entry>) {
        if !e.ha.is_marked() {
            return;
        }
        let (this, e) = (self.clone(), e.clone());
        tokio::spawn(async move {
            if e.require_read().is_ok()
                && this.unshareable(&e.vm()).await.is_none()
                && let Err(err) = this.publish_again(&e).await
            {
                eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
            }
            this.tell_cluster(&e).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(hours: Option<u32>, keep: Keep, days: Option<u32>) -> Cover {
        Cover { backup_hours: hours, backups: keep, protect_days: days, ..Default::default() }
    }

    #[test]
    fn only_what_is_less_is_told() {
        let week = Keep { weekly: 4, ..Keep::last(7) };
        let was = cover(Some(24), week, Some(30));
        assert!(was.less_than(&was).is_empty());
        assert!(cover(Some(12), Keep { monthly: 2, ..week }, Some(60)).less_than(&was).is_empty());
        assert_eq!(cover(None, Keep::last(1), None).less_than(&was), ["no automatic backups are made, and it had one every 24 hours"]);
        // More of one kind does not make up for less of another.
        let less = cover(Some(48), Keep::last(30), None).less_than(&was);
        assert_eq!(less, [
            "automatic backups are made every 48 hours, and it had one every 24 hours",
            "the automatic backups that stay are 30 newest, and they were 7 newest, 4 weekly",
            "new backups are not protected from being deleted, and they were protected for 30 days",
        ]);
        // Where none was made, nothing is missed.
        assert!(cover(None, Keep::last(1), None).less_than(&cover(None, week, Some(30))).is_empty());
        let snaps = Cover { snapshot_hours: Some(1), snapshots: Keep::last(3), ..Default::default() };
        assert_eq!(Cover::default().less_than(&snaps), ["no automatic snapshots are made, and it had one every hour"]);
    }

    #[test]
    fn a_rule_is_read_whole_or_not_at_all() {
        let l = Luggage { own: Kit { backups: Some(OwnRule { keep: Keep::last(3), protect_days: None }), snapshots: None }, was: Cover::default(), tags: None, groups: None, people: None, ran_on: None };
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!(Luggage::read(&v).unwrap().own, l.own);
        let with = |f: &dyn Fn(&mut Value)| { let mut v = v.clone(); f(&mut v); Luggage::read(&v) };
        // Of a later version.
        assert!(with(&|v| v["own"]["backups"]["repository"] = json!("far")).is_none());
        assert!(with(&|v| v["own"]["containers"] = json!({})).is_none());
        assert!(with(&|v| v["was"]["more"] = json!(1)).is_some(), "this is only for telling");
        // Nor one that nobody could have saved.
        assert!(with(&|v| v["own"]["backups"]["keep"] = json!(0)).is_none());
    }

    #[test]
    fn whoever_moves_it_knows_what_goes() {
        let none = Luggage::default();
        assert!(none.tell("b", Some(&[])).is_empty() && none.tell("b", None).is_empty());
        let own = Luggage { own: Kit { snapshots: Some(SnapshotRule::default()), ..Default::default() }, was: Cover::default(), tags: None, groups: None, people: None, ran_on: None };
        assert_eq!(own.tell("b", Some(&[])), ["Its own rule for snapshots goes with it"]);
        assert!(own.warn("b", Some(&[])).is_empty());
        assert!(own.warn("b", None)[0].contains("does not go: the Oxhive of b is older"));
        let less = ["no automatic backups are made".to_string()];
        assert_eq!(own.warn("b", Some(&less)), ["On b it is less protected: no automatic backups are made"]);
    }
}
