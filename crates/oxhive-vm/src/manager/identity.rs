//! Whose a backup is. Numbers are used again after a machine is deleted, so what tells is the
//! identity of the machine (`Vm::identity`), which its backups carry with its configuration.
//!
//! This is the only place that decides it, for the rules, the schedule, the alerts and the users
//! who only see some machines. What is not known is said, never guessed.

use super::*;
use crate::tasks::now;
use oxhive_backup::{Backup, Listed};
use std::collections::{HashMap, HashSet};

const FILE: &str = "identities.json";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Of {
    /// Of a machine that is here.
    Own,
    /// Of another that is not here, whatever its number is used for now.
    Earlier,
    /// Made before machines had an identity.
    Unknown,
}

/// A machine that was deleted here.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Gone {
    id: u32,
    name: String,
    deleted: u64,
    /// The groups of the firewall where it was, as the network module said then. Only here, because a backup can be
    /// written by others. Not there if it was not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    groups: Option<net_groups::Names>,
    /// One that was restored has already gone into them: any other is another copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    used: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    gone: BTreeMap<String, Gone>,
    /// Backups without an identity, and the one that a person said that they have.
    #[serde(default)]
    claimed: BTreeMap<String, String>,
}

/// The machines and containers that there are, to ask about many backups.
pub(super) struct Owners {
    here: HashMap<String, Vec<u32>>,
    known: Known,
}

impl Owners {
    pub(super) fn uid<'a>(&'a self, b: &'a Backup) -> Option<&'a str> {
        b.meta.config["identity"].as_str().or_else(|| self.known.claimed.get(&b.id).map(String::as_str))
    }

    /// The number of the machine that has it now, or else the one that it had.
    pub(super) fn of(&self, b: &Backup) -> (Option<u32>, Of) {
        let number = b.meta.owner.parse().ok();
        let Some(uid) = self.uid(b) else { return (number, Of::Unknown) };
        match self.here.get(uid).map_or(&[][..], |v| v) {
            [id] => (Some(*id), Of::Own),
            // A copy restored on another node that later came to this one.
            many if number.is_some_and(|n| many.contains(&n)) => (number, Of::Own),
            _ => (number, Of::Earlier),
        }
    }

    pub(super) fn has(&self, uid: &str) -> bool {
        self.here.contains_key(uid)
    }

    pub(super) fn is_own(&self, b: &Backup, id: u32) -> bool {
        self.of(b) == (Some(id), Of::Own)
    }

    /// When the machine it is of was deleted here, if it was.
    pub(super) fn deleted(&self, b: &Backup) -> Option<u64> {
        let gone = self.uid(b).filter(|u| !self.here.contains_key(*u)).and_then(|u| self.known.gone.get(u));
        gone.map(|g| g.deleted)
    }
}

impl Manager {
    fn known(&self) -> anyhow::Result<Known> {
        match std::fs::read(self.data.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).context("identities.json is damaged"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Known::default()),
            Err(e) => Err(e).context("cannot read identities.json"),
        }
    }

    fn change_known(&self, change: impl FnOnce(&mut Known)) -> anyhow::Result<()> {
        let _one = self.rules_turn.lock().unwrap();
        let mut k = self.known()?;
        change(&mut k);
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&k)?)
    }

    /// So that a task is never taken for one of the next machine with the same number.
    pub fn tell_identities(self: &Arc<Self>, tasks: &crate::tasks::Tasks) {
        let this = Arc::downgrade(self);
        tasks.know_machines(move |id| {
            let m = this.upgrade()?;
            m.entry(id).ok().and_then(|e| e.vm().identity).or_else(|| m.box_identities().remove(&id))
        });
        let this = Arc::downgrade(self);
        tasks.know_names(move |id| {
            let m = this.upgrade()?;
            m.entry(id).ok().map(|e| e.vm().settings.name).or_else(|| Some(m.known_box(id)?.settings.name))
        });
    }

    /// Whether that machine was deleted here. Not knowing is an error.
    pub(super) fn was_deleted(&self, identity: &str) -> anyhow::Result<bool> {
        Ok(self.known()?.gone.contains_key(identity))
    }

    /// Another machine or container of this node with the identity of this one.
    pub(super) fn same_identity(&self, vm: &Vm) -> Option<u32> {
        let uid = vm.identity.as_ref()?;
        let machines = self.entries().into_iter().map(|e| e.vm()).filter_map(|v| Some((v.id, v.identity?)));
        machines.chain(self.box_identities()).find(|(id, u)| *id != vm.id && u == uid).map(|(id, _)| id)
    }

    /// The description of a machine that another node wrote. It only brings what is of the machine: what is of
    /// a node, only somebody on that node gives.
    pub(super) fn require_only_its_own(&self, vm: &Vm) -> Result<()> {
        // It is part of the names of files.
        if vm.identity.as_ref().is_some_and(|i| !is_safe_name(i, 64)) {
            return Err(Error::bad("The identity of the machine is not valid"));
        }
        vm.require_open("this node does not have their keys")?;
        vm.require_no_devices("They stay in the other node")?;
        if !vm.detached.is_empty() {
            return Err(Error::conflict("It has detached disks, which stay in the other node: attach them or delete them there first"));
        }
        // They are accepted for an identity.
        let folders = [Some(&vm.settings), vm.next.as_ref()].into_iter().flatten().any(|s| s.folders.as_ref().is_some_and(|f| !f.is_empty()));
        match self.same_identity(vm).filter(|_| folders) {
            Some(other) => Err(Error::conflict(format!("It has the same identity as {other} of this node, so it cannot have folders of this node: take them away from it first"))),
            None => Ok(()),
        }
    }

    /// If the file is damaged, what only it knew is unknown again, which deletes nothing.
    pub(super) fn owners(&self) -> Owners {
        let mut here: HashMap<String, Vec<u32>> = HashMap::new();
        for vm in self.entries().iter().map(|e| e.vm()) {
            if let Some(uid) = vm.identity {
                here.entry(uid).or_default().push(vm.id);
            }
        }
        for (id, uid) in self.box_identities() {
            here.entry(uid).or_default().push(id);
        }
        Owners { here, known: self.known().unwrap_or_default() }
    }

    /// The machine is going away and its number may be used again.
    pub(super) fn remember_gone(&self, vm: &Vm, groups: Option<net_groups::Names>) -> Result<()> {
        let Some(uid) = vm.identity.clone() else { return Ok(()) };
        self.remember_gone_as(uid, vm.id, &vm.settings.name, groups)
    }

    pub(super) fn remember_gone_as(&self, uid: String, id: u32, name: &str, groups: Option<net_groups::Names>) -> Result<()> {
        let gone = Gone { id, name: name.into(), deleted: now(), groups, used: false };
        Ok(self.change_known(|k| _ = k.gone.insert(uid, gone))?)
    }

    /// In which groups it was when it was deleted here, and whether one that is restored goes into them: with `take`, and only the
    /// first time. If it cannot be written that it was used, it does not count.
    pub(super) fn groups_when_gone(&self, uid: &str, take: bool) -> Option<(net_groups::Names, bool)> {
        let had = self.known().ok()?.gone.remove(uid)?;
        let mut first = false;
        if take && !had.used {
            let done = self.change_known(|k| if let Some(g) = k.gone.get_mut(uid) { first = !std::mem::replace(&mut g.used, true) });
            if let Err(e) = done {
                eprintln!("Warning: the groups of the networks where a deleted machine or container was cannot be used: {e:#}");
                first = false;
            }
        }
        Some((had.groups?, first))
    }

    /// What is written about backups that are not there any more. The second repository keeps what
    /// the first deletes, so with one nothing is forgotten.
    pub(super) fn forget_gone(&self, left: &[Listed], unreadable: &[String]) -> anyhow::Result<()> {
        if self.second_place().is_some() || !unreadable.is_empty() {
            return Ok(());
        }
        let known = self.known()?;
        let ids: HashSet<&str> = left.iter().map(|l| l.backup.id.as_str()).collect();
        let claimed: BTreeMap<_, _> = known.claimed.iter().filter(|(b, _)| ids.contains(b.as_str())).map(|(b, u)| (b.clone(), u.clone())).collect();
        let used: HashSet<&str> = left.iter().filter_map(|l| l.backup.meta.config["identity"].as_str()).chain(claimed.values().map(String::as_str)).collect();
        let stays = |u: &String| used.contains(u.as_str());
        if claimed.len() == known.claimed.len() && known.gone.keys().all(stays) {
            return Ok(());
        }
        self.change_known(|k| {
            k.claimed.retain(|b, _| ids.contains(b.as_str()));
            k.gone.retain(|u, _| stays(u));
        })
    }

    /// Somebody who knows says that the backups of this number from before machines had an identity
    /// are of the machine that has it now. Its rule counts them from then on.
    pub async fn claim_backups(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        { let _op = self.turn_of(&e).await?; self.give_identity(&e)?; }
        let mine = e.vm().identity.context("the machine could not be given an identity")?;
        let all = self.repo(|r| Ok(r.list()?.0)).await?;
        let owners = self.owners();
        let these: Vec<String> = all.into_iter().filter(|l| owners.of(&l.backup) == (Some(id), Of::Unknown)).map(|l| l.backup.id).collect();
        if these.is_empty() {
            return Err(Error::conflict("There is no backup of this number whose machine is not known"));
        }
        Ok(self.change_known(|k| k.claimed.extend(these.into_iter().map(|b| (b, mine.clone()))))?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use crate::manager::retain::{OwnRule, Policy};
    use oxhive_backup::retention::Keep;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_comes_brings_only_what_is_its_own() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.give_identity(&m.entry(100).unwrap()).unwrap();
        let here = m.entry(100).unwrap().vm();
        let plain = Vm { id: 300, identity: Some("0a".repeat(16)), settings: settings("comes"), disks: vec![], address_of: None, ..here.clone() };
        let asked = async |change: &dyn Fn(&mut Vm)| {
            let mut vm = plain.clone();
            change(&mut vm);
            let (by_move, by_copy) = (m.check_networks(&vm).await, m.place_here(&mut vm, &Default::default(), "b").await);
            assert_eq!(by_move.is_ok(), by_copy.is_ok());
            by_move.err().map(|e| e.message).unwrap_or_default()
        };
        assert_eq!(asked(&|_| ()).await, "");
        assert_eq!(asked(&|v| v.identity = None).await, "");
        let held: crate::devices::Held = serde_json::from_value(json!({ "slot": 12, "device": "usb:1234:0001:port:1-1", "name": "Key", "what": "Other" })).unwrap();
        assert!(asked(&|v| v.devices = vec![held.clone()]).await.contains("devices"));
        let detached = crate::model::Detached { disk: here.disks[0].clone(), since: 1 };
        assert!(asked(&|v| v.detached = vec![detached.clone()]).await.contains("detached"));
        for bad in ["", "../x", "a/b", "a".repeat(65).as_str()] {
            assert!(asked(&|v| v.identity = Some(bad.into())).await.contains("identity"), "{bad}");
        }
        // Folders are accepted for an identity, and that one is of the machine that is here.
        let folders: Settings = serde_json::from_value(json!({ "name": "comes", "cores": 1, "memory_mib": 64, "networks": [], "folders": [{ "name": "films" }] })).unwrap();
        assert_eq!(asked(&|v| v.settings = folders.clone()).await, "");
        let twin = |v: &mut Vm| v.identity = here.identity.clone();
        assert_eq!(asked(&twin).await, "");
        assert!(asked(&|v| { twin(v); v.settings = folders.clone() }).await.contains("folders"));
        assert!(asked(&|v| { twin(v); v.next = Some(folders.clone()) }).await.contains("folders"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_rules_of_a_machine_that_is_here_are_not_of_another_with_its_identity() {
        use super::super::luggage::Kit;
        let lab = Lab::new().await;
        let m = &lab.0;
        m.give_identity(&m.entry(100).unwrap()).unwrap();
        let here = m.entry(100).unwrap().vm();
        let rule = |last| Kit { backups: Some(OwnRule { keep: Keep::last(last), protect_days: None }), snapshots: None };
        m.unpack(&here, &rule(9)).unwrap();
        let twin = Vm { id: 300, ..here.clone() };
        let kept = || m.luggage(&here).unwrap().own;
        m.unpack(&twin, &rule(1)).unwrap();
        assert_eq!(kept(), rule(9));
        m.leave_rules(&twin);
        assert_eq!(kept(), rule(9));
        // Its own still change.
        m.leave_rules(&here);
        assert!(kept().is_empty());
    }

    fn settings(name: &str) -> Settings {
        serde_json::from_value(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] })).unwrap()
    }

    async fn of(m: &Arc<Manager>, id: &str) -> (Value, Value, bool) {
        let all = m.backups().await.unwrap();
        let b = all["items"].as_array().unwrap().iter().find(|b| b["id"] == id).unwrap_or_else(|| panic!("{id} is gone")).clone();
        (b["vm"].clone(), b["of"].clone(), b["deleted"].is_u64())
    }

    async fn newest(m: &Arc<Manager>) -> String {
        m.backups().await.unwrap()["items"][0]["id"].as_str().unwrap().into()
    }

    /// The same machines after the server starts again.
    fn again(lab: &Lab) -> Arc<Manager> {
        Lab::open(&lab.1)
    }

    fn identity(m: &Manager, id: u32) -> Option<String> {
        m.entry(id).unwrap().vm().identity
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_number_used_again_is_another_machine() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), protect_days: None }).unwrap();
        m.set_own_rule(100, Some(OwnRule { keep: Keep::last(9), protect_days: None })).unwrap();
        m.backup(100, true).await.unwrap();
        let first = identity(&m, 100).expect("a backup gives it one");
        let old = newest(&m).await;
        assert_eq!(of(&m, &old).await, (json!(100), json!("own"), false));
        assert!(m.due().await.unwrap().is_empty());
        m.delete(100).await.unwrap();
        assert_eq!(of(&m, &old).await, (json!(100), json!("earlier"), true));

        // Within the same second: no clock is asked.
        m.create(Some(100), settings("other"), vec![NewDisk { size_gib: 1, ..Default::default() }]).await.unwrap();
        assert!(m.own_rules().is_empty(), "nor is its rule");
        assert_eq!(of(&m, &old).await, (json!(100), json!("earlier"), true));
        assert_eq!(m.due().await.unwrap(), [100], "a backup of another does not count as its own");
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        assert_ne!(identity(&m, 100), Some(first.clone()));
        assert_eq!(m.backups().await.unwrap()["items"].as_array().unwrap().len(), 2, "one of each: the rule only deletes its own");
        assert!(m.put_back(old.clone(), vec![], false).await.unwrap_err().message.contains("another machine"));

        // A restored one is another too: the original could be alive on another node.
        let id = m.restore_backup(old.clone(), None, false, vec![]).await.unwrap();
        m.backup(id, true).await.unwrap();
        assert!(id != 100 && identity(&m, id).is_some_and(|i| i != first));
        assert_eq!(of(&m, &old).await, (json!(100), json!("earlier"), true));
        // All of it is still so after the server starts again.
        let m = again(&lab);
        assert_eq!(of(&m, &old).await, (json!(100), json!("earlier"), true));
        assert_eq!(m.due().await.unwrap(), Vec::<u32>::new());
        // Nothing is remembered of a machine once it has no backups.
        m.delete_backup(Place::First, old).await.unwrap();
        assert!(m.known().unwrap().gone.is_empty(), "{:?}", m.known().unwrap().gone);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn over_the_same_machine_it_stays_the_same() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.backup(100, false).await.unwrap();
        let (first, b) = (identity(&m, 100), newest(&m).await);
        m.put_back(b.clone(), vec![], false).await.unwrap();
        m.keep_restored(100).await.unwrap();
        assert_eq!(identity(&m, 100), first);
        assert_eq!(of(&m, &b).await, (json!(100), json!("own"), false));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_from_before_waits_for_a_person() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        // As earlier versions left them.
        let first = m.first.clone();
        super::super::backup::blocking(move || {
            let r = first.get()?;
            for l in r.list()?.0 {
                let mut meta = l.backup.meta.clone();
                meta.config.as_object_mut().unwrap().remove("identity");
                let d = &l.backup.disks[0];
                let data = oxhive_backup::Reader::open(&r, &l.backup, &d.name)?;
                let disk = oxhive_backup::Source { name: d.name.clone(), size: d.size, zeros: data.zeros(), base: None, read: Box::new(move |at, b| data.read(at, b)) };
                let new = r.create(meta, vec![disk], &mut |_| Ok(()))?;
                r.verify(&new.id, &mut |_| Ok(()))?;
                r.delete(&l.backup.id)?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let page = m.backups_page().await.unwrap();
        assert_eq!(page["unknown"], json!({ "100": 3 }));
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), protect_days: None }).unwrap();
        assert_eq!(m.due().await.unwrap(), [100], "none is known to be of it");
        m.backup(100, true).await.unwrap();
        m.backup(100, true).await.unwrap();
        let count = |v: &Value, what: &str| v["items"].as_array().unwrap().iter().filter(|b| b["of"] == what).count();
        let all = m.backups().await.unwrap();
        assert_eq!((count(&all, "own"), count(&all, "unknown")), (1, 3), "the rule does not touch them");
        let old = all["items"].as_array().unwrap().iter().find(|b| b["of"] == "unknown").unwrap()["id"].as_str().unwrap().to_string();
        assert!(m.put_back(old.clone(), vec![], false).await.unwrap_err().message.contains("before machines had an identity"));

        m.claim_backups(100).await.unwrap();
        assert!(m.claim_backups(100).await.is_err() && m.claim_backups(9).await.is_err());
        let page = m.backups_page().await.unwrap();
        assert_eq!((count(&page, "own"), &page["unknown"]), (4, &json!({})));
        assert_eq!(m.preview_rule(Some(100), Keep::last(1)).await.unwrap()["goes"], 3);
        // What only that file knows is unknown again without it, and nothing is deleted.
        let file = lab.1.join(FILE);
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();
        assert_eq!(m.preview_rule(Some(100), Keep::last(1)).await.unwrap()["goes"], 0);
        assert!(m.claim_backups(100).await.is_err(), "nor is it written over");
        std::fs::write(&file, good).unwrap();
        m.delete(100).await.unwrap();
        assert_eq!(of(&m, &old).await, (json!(100), json!("earlier"), true));
        m.delete_backup(Place::First, old.clone()).await.unwrap();
        assert!(!m.known().unwrap().claimed.contains_key(&old));
    }

    /// Of a machine that went to another node, or of another server with the same repository.
    #[test]
    fn a_copy_that_comes_back_does_not_take_the_backups_of_the_other() {
        let b = |owner: &str| -> Backup { serde_json::from_value(json!({ "format": 1, "id": "b", "created": 1, "owner": owner, "label": "x", "automatic": true, "config": { "identity": "i" }, "disks": [], "read": 0, "added": 0 })).unwrap() };
        let of = |ids: &[u32], owner: &str| Owners { here: ids.iter().map(|_| ("i".to_string(), ids.to_vec())).collect(), known: Known::default() }.of(&b(owner));
        assert_eq!(of(&[], "100"), (Some(100), Of::Earlier));
        assert_eq!(of(&[105], "100"), (Some(105), Of::Own));
        assert_eq!(of(&[100, 105], "105"), (Some(105), Of::Own));
        assert_eq!(of(&[101, 105], "100"), (Some(100), Of::Earlier), "nobody knows which");
    }
}
