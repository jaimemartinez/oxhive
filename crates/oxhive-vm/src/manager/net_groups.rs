//! The groups of the firewall that a machine is in, in the networks that each node has of its own, go
//! with it to the other nodes of the cluster. A network between nodes needs nothing of this: its groups
//! are the same in all of them.
//!
//! Such a group is a name that each node writes for itself. In the same cluster whoever writes them is the
//! same, so the machine goes into the one with that name, if there is one. No group is made here, because
//! without its rules it would say that something is allowed that is not. From a node that is only paired
//! nothing is taken: its names are of somebody else. In both cases the machine comes all the same, with
//! less than it had and never with more, and it is said.
//!
//! The copy of a protected machine in the shared storage only serves to say which ones they were: being in a
//! group opens other machines, so whoever can write there must not be able to choose one. Of a machine whose
//! node has died they come from the cluster (`known.rs`).
//!
//! A machine or a container that is restored is another one, with another identity. It goes into the groups of the one that it is a
//! backup of only if three things are true: whoever restores it may change the firewall, the original is no longer here, and this node wrote
//! down itself in which ones it was when it was deleted (`identities.json`). That list counts, and not the one of the backup, which
//! whoever can write in the repository could choose. It counts once: a second one from the same backup is another copy. Without
//! one of the three, the groups are only offered in Networks, with the reason. If nobody knows which ones they were, that is what is
//! said: somebody may have protected it with them, and it must not come back open without a word.

use super::*;
use crate::access::{Permission::NetworksManage, What};
use crate::model::{Card, Network};
use crate::networks::Plugged;
use crate::users_api::asking;

pub type Names = BTreeSet<String>;

const FILE: &str = "left-groups.json";
/// In the settings that a backup has. `null` if they were not known.
pub(super) const GROUPS: &str = "groups";

/// Those of a machine.
const MOST: usize = 256;
/// How it begins what is said of a group that it will not be in.
pub(super) const LEAVES: &str = "It leaves the";

#[derive(Default)]
pub(super) struct Groups {
    /// Those of each machine with a card on a network of the node, as the module said the last time.
    now: Mutex<BTreeMap<u32, Names>>,
    /// What came with a machine, until the module takes it.
    came: Mutex<BTreeMap<u32, Came>>,
    /// Those that a machine left when it came, until it is in them or somebody decides that it does not go there.
    left: Mutex<Option<BTreeMap<u32, Left>>>,
    /// What has to be said of it, once.
    said: Mutex<BTreeMap<u32, Said>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Left {
    /// The number may be of another machine later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uid: Option<String>,
    pub from: String,
    pub groups: Names,
    /// It came from no node: it was restored here, and this is why it is not in them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// It was restored, and nobody knows in which ones it was.
    #[serde(default)]
    pub unknown: bool,
}

impl Left {
    /// Whether there is an alert until somebody decides. Not of a copy: its original has them, or it is not in service.
    pub fn is_missed(&self) -> bool {
        self.why.as_deref().is_none_or(|w| ![BESIDE, ALREADY, ISOLATED, NOT_JOINED].contains(&w))
    }
}

/// Of a machine or of a container, what counts here.
pub(super) struct Who {
    pub id: u32,
    pub uid: Option<String>,
    pub card: bool,
}

impl From<&Vm> for Who {
    fn from(vm: &Vm) -> Self {
        Self { id: vm.id, uid: vm.identity.clone(), card: has_card(vm) }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Came {
    /// The number may be of another machine later.
    uid: Option<String>,
    from: String,
    trust: Trust,
    names: Names,
    /// Those of them where somebody put it here meanwhile.
    here: Names,
}

/// What is known of whoever says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Trust {
    /// The node itself, which is in the same cluster.
    Kin,
    /// A node that is only linked.
    Apart,
    /// What the shared storage has of a node that does not answer.
    Copy,
    /// This node, that wrote it down when the original was deleted.
    Again,
    /// A backup, and why that is not enough.
    Backup(&'static str),
}

impl Trust {
    /// Whether it goes into them.
    fn counts(self) -> bool {
        matches!(self, Self::Kin | Self::Again)
    }

    fn restored(self) -> bool {
        matches!(self, Self::Again | Self::Backup(_))
    }

    /// Why it is not in those that it left.
    fn why(self) -> &'static str {
        match self {
            Self::Kin | Self::Again => "this node has none with that name",
            Self::Apart => "it is not in the same cluster",
            Self::Copy => "it did not come from that node itself, but from the shared copy of its settings, which does not decide who gets through the firewall",
            Self::Backup(why) => why,
        }
    }

    fn there(self, from: &str) -> String {
        if self.restored() { "before".into() } else { format!("on {from}") }
    }
}

const NOT_THEIRS: &str = "putting it in them is up to whoever manages the networks";
const ONLY_THE_BACKUP: &str = "only its backup says so, and this node did not write it down when the original was deleted";
const ALREADY: &str = "another one from the same backup has already been put in them, and this one is a copy";
const BESIDE: &str = "the original is still on this node, and this one is a copy of it";
pub(super) const ISOLATED: &str = "it was started without its networks, to be looked at";
pub(super) const NOT_JOINED: &str = "its original may still exist on another node, and it is not connected to its networks yet";
const NOT_KNOWN: &str = "its backup does not say in which ones it was";
/// What the task says then.
const UNKNOWN: &str = "Its backup does not say in which groups of the firewall it was, so it is in none. If it was in some, add it to them in Networks: until then nothing that their rules say counts for it";
const NOT_YET: &str = "the network module of this node has not put it there yet";

#[derive(Clone, Debug)]
struct Said {
    uid: Option<String>,
    from: String,
    trust: Trust,
    /// Those that it is in here, and those that it is not.
    is_in: Names,
    lacks: Names,
}

pub(super) fn has_card(vm: &Vm) -> bool {
    vm.settings.networks.iter().any(named)
}

pub(super) fn named(c: &Card) -> bool {
    matches!(c.network, Network::Named { .. })
}

/// Those that have it, as the network module tells them.
fn groups_with(state: &Value, id: u32) -> Names {
    let me = format!("vm-{id}");
    let has = |g: &&Value| g["vms"].as_array().is_some_and(|l| l.iter().any(|v| *v == me));
    state["intent"]["groups"].as_array().into_iter().flatten().filter(has).filter_map(|g| g["name"].as_str().map(str::to_owned)).collect()
}

/// Those that a backup says. `None` if it does not say it: it is of an earlier version, or the network module did not answer then.
fn groups_in(config: &Value) -> Option<Names> {
    let all: Vec<String> = serde_json::from_value(config[GROUPS].clone()).ok()?;
    Some(all.into_iter().filter(|g| is_safe_name(g, 63)).take(MOST).collect())
}

/// For its page. `rules`: whether whoever asks may change those of the firewall. The others only know that there were groups.
pub fn tell_left(out: &mut Value, left: Option<&Left>, rules: bool) {
    out["was_in"] = left.filter(|l| !l.unknown).map_or(Value::Null, |l| if rules { json!(l.groups) } else { json!([]) });
    out["groups_unknown"] = json!(left.is_some_and(|l| l.unknown));
}

fn list(names: &Names) -> String {
    format!("{} {}", if names.len() == 1 { "group" } else { "groups" }, names.iter().cloned().collect::<Vec<_>>().join(", "))
}

fn those(names: &Names) -> &'static str {
    if names.len() == 1 { "that group" } else { "those groups" }
}

/// `kin` and what the other node lacks, or `None` if it is older.
fn tell(all: &Names, name: &str, there: Option<(bool, Names)>) -> Vec<String> {
    if all.is_empty() {
        return vec![];
    }
    let until = |n: &Names| format!("Until an administrator of {name} adds it there, in Networks, nothing that the rules allow to {} counts for it", those(n));
    match there {
        Some((true, lacks)) => {
            let goes: Names = all.difference(&lacks).cloned().collect();
            let mut out = vec![];
            if !goes.is_empty() {
                out.push(format!("On {name} it is in the {} of its networks, as here", list(&goes)));
            }
            if !lacks.is_empty() {
                out.push(format!("{LEAVES} {} of its networks, because {name} has none with that name. {}", list(&lacks), until(&lacks)));
            }
            out
        }
        Some((false, _)) => vec![format!("{LEAVES} {} of its networks: {name} is not in the same cluster. {}", list(all), until(all))],
        None => vec![format!("{LEAVES} {} of its networks: the Oxhive of {name} is older. {}", list(all), until(all))],
    }
}

impl Manager {
    /// In which groups of the firewall a machine or a container is, asked now. `None` if the network module does not say it.
    pub(super) async fn groups_asked(&self, id: u32) -> Option<Names> {
        let state = self.net()?.call("GET", "/v1/vm/state", &Value::Null, 10).await.ok()?;
        Some(groups_with(&state, id))
    }

    /// `None` if it has no such card, or if it is not known.
    pub(super) fn groups_to_send(&self, vm: &Vm) -> Option<Value> {
        self.groups_of(vm).map(|g| json!(g))
    }

    pub(super) fn groups_of(&self, vm: &Vm) -> Option<Names> {
        // It has just come, and it may have to go on before the module takes them.
        if let Some(c) = self.net_groups.came.lock().unwrap().get(&vm.id).filter(|c| c.uid == vm.identity) {
            return Some(c.names.clone());
        }
        self.net_groups.now.lock().unwrap().get(&vm.id).filter(|_| has_card(vm)).cloned()
    }

    /// Of a machine that comes. It never prevents anything.
    pub(super) fn take_groups(&self, who: impl Into<Who>, from: &str, theirs: Option<&Value>, trust: Trust) {
        let Who { id, uid, card } = who.into();
        let good = |n: &String| !n.is_empty() && n.chars().count() <= 200 && !n.chars().any(char::is_control);
        // Whatever it left the other time.
        self.change_left(|l| drop(l.remove(&id)));
        self.net_groups.said.lock().unwrap().remove(&id);
        self.net_groups.came.lock().unwrap().remove(&id);
        let theirs = theirs.and_then(|v| serde_json::from_value::<Names>(v.clone()).ok());
        if !card {
            return;
        }
        // What cannot be understood is none, and also not those where one with its number was.
        let names = theirs.filter(|t| t.len() <= MOST && t.iter().all(good)).unwrap_or_default();
        let from = from.to_string();
        if trust == Trust::Again && !names.is_empty() {
            // Nobody else has them written, and the module may take long: it is taken out of here when it is in them.
            let left = Left { uid: uid.clone(), from: from.clone(), groups: names.clone(), why: Some(NOT_YET.into()), unknown: false };
            self.change_left(|l| drop(l.insert(id, left)));
        }
        let counts = if trust.counts() { names.clone() } else { Names::new() };
        self.net_groups.came.lock().unwrap().insert(id, Came { uid: uid.clone(), from: from.clone(), trust, names: counts, here: Names::new() });
        if !trust.counts() && !names.is_empty() {
            self.left_these(id, Said { uid, from, trust, is_in: Names::new(), lacks: names });
        }
    }

    /// After `take_groups`: somebody had put it in these here before it was known which ones came with it.
    pub(super) fn keep_groups(&self, id: u32, here: Names) {
        if let Some(c) = self.net_groups.came.lock().unwrap().get_mut(&id) {
            c.here = here.difference(&c.names).cloned().collect();
            c.names.extend(here);
        }
    }

    /// Of one that has just been restored from a backup with those settings. `apart`: why it was left without its networks.
    pub(super) async fn groups_again(&self, who: Who, config: &Value, apart: Option<&'static str>) {
        if !who.card || self.net().is_none() {
            return;
        }
        // What the node does by itself has nobody who may.
        let may = asking().is_some_and(|me| me.access.may(NetworksManage, What::Node));
        let was = config["identity"].as_str().filter(|u| !u.is_empty());
        let (names, trust) = if let Some(id) = was.and_then(|u| self.number_here(u)) {
            (self.groups_asked(id).await, Trust::Backup(BESIDE))
        } else if let Some(why) = apart {
            (was.and_then(|u| self.groups_when_gone(u, false)).map(|(n, _)| n), Trust::Backup(why))
        } else {
            match was.and_then(|u| self.groups_when_gone(u, may)) {
                Some((names, true)) => (Some(names), Trust::Again),
                Some((names, false)) => (Some(names), Trust::Backup(if may { ALREADY } else { NOT_THEIRS })),
                None => (None, Trust::Backup(ONLY_THE_BACKUP)),
            }
        };
        let (id, uid, known) = (who.id, who.uid.clone(), names.or_else(|| groups_in(config)));
        self.take_groups(who, "", Some(&json!(known.clone().unwrap_or_default())), trust);
        if known.is_none() {
            let left = Left { uid, from: String::new(), groups: Names::new(), why: Some(NOT_KNOWN.into()), unknown: true };
            self.change_left(|l| drop(l.insert(id, left)));
        }
        self.check_ports();
    }

    /// The number of what has that identity on this node.
    fn number_here(&self, uid: &str) -> Option<u32> {
        let vm = self.entries().iter().map(|e| e.vm()).find(|v| v.identity.as_deref() == Some(uid)).map(|v| v.id);
        vm.or_else(|| self.box_identities().into_iter().find(|(_, u)| u == uid).map(|(id, _)| id))
    }

    /// The identity of what has that number now, if anything does.
    fn identity_here(&self, id: u32) -> Option<Option<String>> {
        self.entry(id).ok().map(|e| e.vm().identity).or_else(|| self.known_box(id).map(|v| Some(v.identity).filter(|u| !u.is_empty())))
    }

    /// What the module has to be told of the machines that are here now.
    pub(super) fn groups_that_came(&self, here: &[(u32, Option<String>)]) -> BTreeMap<u32, Names> {
        let mut came = self.net_groups.came.lock().unwrap();
        // Another machine has its number.
        came.retain(|id, c| here.iter().all(|(i, uid)| i != id || *uid == c.uid));
        came.iter().filter(|(id, _)| here.iter().any(|(i, _)| i == *id)).map(|(id, c)| (*id, c.names.clone())).collect()
    }

    /// What the module answered after being told `sent`. Returns the machines whose groups are others now.
    pub(super) fn groups_are(&self, ports: &[Plugged], sent: &BTreeMap<u32, Names>) -> Vec<u32> {
        let mut now: BTreeMap<u32, Names> = BTreeMap::new();
        for p in ports {
            now.entry(p.vm).or_default().extend(p.groups.iter().cloned());
        }
        let mut taken = vec![];
        for (id, names) in sent {
            let Some(c) = self.net_groups.came.lock().unwrap().get(id).filter(|c| c.names == *names).cloned() else { continue };
            let has = now.get(id).cloned().unwrap_or_default();
            let (is_in, lacks): (Names, Names) = c.names.difference(&c.here).cloned().partition(|n| has.contains(n));
            if !is_in.is_empty() || !lacks.is_empty() {
                self.left_these(*id, Said { uid: c.uid.clone(), from: c.from.clone(), trust: c.trust, is_in, lacks });
            }
            taken.push((*id, c));
        }
        // It is in them now, by whoever put it there.
        self.change_left(|l| {
            for (id, has) in &now {
                if let Some(l) = l.get_mut(id) {
                    l.groups.retain(|g| !has.contains(g));
                    // Somebody has already decided.
                    l.unknown &= has.is_empty();
                }
            }
            l.retain(|_, l| l.unknown || !l.groups.is_empty());
        });
        let was = std::mem::replace(&mut *self.net_groups.now.lock().unwrap(), now.clone());
        // Only now, so that nobody finds it in none meanwhile.
        for (id, c) in taken {
            let mut came = self.net_groups.came.lock().unwrap();
            if came.get(&id) == Some(&c) {
                came.remove(&id);
            }
        }
        // What was not known counts as changed: it may have been taken out of them while nobody looked.
        now.into_iter().filter(|(id, n)| was.get(id) != Some(n)).map(|(id, _)| id).collect()
    }

    /// The groups of a machine are others: it was put in one, or taken out. `groups_to_send` says which are left.
    pub(super) fn groups_changed(self: &Arc<Self>, e: &Arc<Entry>) {
        self.share_rules(e);
        if e.ha.is_marked() {
            self.tell_cluster_soon(e);
        }
    }

    fn change_left(&self, change: impl FnOnce(&mut BTreeMap<u32, Left>)) {
        let mut kept = self.net_groups.left.lock().unwrap();
        let file = self.data.join(FILE);
        let now = kept.get_or_insert_with(|| match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| { eprintln!("Warning: damaged file: {}: {e}", file.display()); BTreeMap::new() }),
            Err(_) => BTreeMap::new(),
        });
        let was = now.clone();
        change(now);
        if *now != was
            && let Err(e) = serde_json::to_vec_pretty(now).map_err(anyhow::Error::from).and_then(|b| write_atomic(&file, &b))
        {
            eprintln!("Warning: the groups of the networks where some machines were cannot be written down: {e:#}");
        }
    }

    fn left_these(&self, id: u32, s: Said) {
        if !s.lacks.is_empty() {
            let left = Left { uid: s.uid.clone(), from: s.from.clone(), groups: s.lacks.clone(), why: s.trust.restored().then(|| s.trust.why().into()), unknown: false };
            self.change_left(|l| drop(l.insert(id, left)));
        }
        self.net_groups.said.lock().unwrap().insert(id, s);
    }

    /// The groups that each machine left when it came here, until somebody decides.
    pub fn left_groups(&self) -> BTreeMap<u32, Left> {
        let mut all = BTreeMap::new();
        self.change_left(|l| all = l.clone());
        all.retain(|id, l| self.identity_here(*id).is_some_and(|uid| uid == l.uid));
        all
    }

    pub fn left_groups_view(&self) -> Value {
        self.left_groups().into_iter().map(|(id, l)| json!({ "vm": id, "from": l.from, "groups": l.groups, "why": l.why, "unknown": l.unknown })).collect()
    }

    pub fn forget_groups(&self, id: u32) -> Result<()> {
        if self.identity_here(id).is_none() {
            return Err(Error::not_found(format!("There is no machine and no container {id}")));
        }
        // Also what the module has not taken yet.
        if let Some(c) = self.net_groups.came.lock().unwrap().get_mut(&id) {
            c.names = c.here.clone();
        }
        self.change_left(|l| drop(l.remove(&id)));
        Ok(())
    }

    /// For the Activity of the node that has it now.
    pub(super) async fn groups_said(&self, id: u32) -> Vec<String> {
        if self.net_groups.came.lock().unwrap().contains_key(&id) {
            // What it cannot do now is done later, and it is told here that it was not.
            let _ = self.sync_ports().await;
        }
        let uid = self.identity_here(id).flatten();
        if let Some(c) = self.net_groups.came.lock().unwrap().get(&id).filter(|c| c.uid == uid && c.names != c.here) {
            let names = c.names.difference(&c.here).cloned().collect();
            return vec![format!("It could not be put yet in the {} of its networks, where it was {}: the network module of this node does not take it now, and it is tried again", list(&names), c.trust.there(&c.from))];
        }
        if self.left_groups().get(&id).is_some_and(|l| l.unknown) {
            return vec![UNKNOWN.into()];
        }
        let Some(s) = self.net_groups.said.lock().unwrap().remove(&id).filter(|s| s.uid == uid) else { return vec![] };
        let mut out = vec![];
        if !s.is_in.is_empty() {
            out.push(format!("It is in the {} of its networks, as {}", list(&s.is_in), s.trust.there(&s.from)));
        }
        if !s.lacks.is_empty() {
            let (there, why) = (s.trust.there(&s.from), s.trust.why());
            out.push(format!("It is no longer in the {} of its networks, where it was {there}: {why}. Until it is added here, in Networks, nothing that the rules allow to {} counts for it", list(&s.lacks), those(&s.lacks)));
        }
        out
    }

    /// Of the names of whoever asks, those that no group of this node has.
    pub(super) async fn groups_lacking(&self, names: Names) -> Names {
        let Some(net) = self.net() else { return names };
        // Without its networks it does not come, and that is said apart.
        let Ok(state) = net.call("GET", "/v1/vm/state", &Value::Null, 15).await else { return Names::new() };
        let has: Names = state["intent"]["groups"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str().map(String::from)).collect();
        names.difference(&has).cloned().collect()
    }

    /// For whoever is about to move it.
    pub(super) fn groups_there(&self, vm: &Vm, name: &str, there: Option<(bool, Names)>) -> Vec<String> {
        tell(&self.groups_of(vm).unwrap_or_default(), name, there)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(l: &[&str]) -> Names {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_backup_says_in_which_groups_it_was() {
        let state = json!({ "intent": { "groups": [{ "name": "web", "vms": ["vm-1000001", "vm-7"] }, { "name": "db", "vms": ["vm-10000012"] }, { "name": "all", "vms": ["vm-1000001"] }] } });
        assert_eq!(groups_with(&state, 1_000_001), names(&["all", "web"]));
        assert!(groups_with(&state, 1_000_002).is_empty() && groups_with(&Value::Null, 7).is_empty());
    }

    #[test]
    fn what_a_backup_does_not_say_is_not_none() {
        assert_eq!(groups_in(&json!({ GROUPS: ["web", "a/b"] })), Some(names(&["web"])));
        assert_eq!(groups_in(&json!({ GROUPS: [] })), Some(Names::new()));
        for unknown in [json!({}), json!({ GROUPS: null }), json!({ GROUPS: 3 })] {
            assert_eq!(groups_in(&unknown), None);
        }
        let left = |groups: &[&str], unknown| Left { uid: None, from: String::new(), groups: names(groups), why: None, unknown };
        let told = |l: Option<&Left>, rules| { let mut v = json!({}); tell_left(&mut v, l, rules); v };
        assert_eq!(told(None, true), json!({ "was_in": null, "groups_unknown": false }));
        assert_eq!(told(Some(&left(&["web"], false)), true), json!({ "was_in": ["web"], "groups_unknown": false }));
        assert_eq!(told(Some(&left(&["web"], false)), false), json!({ "was_in": [], "groups_unknown": false }), "which ones is only for whoever manages them");
        assert_eq!(told(Some(&left(&[], true)), false), json!({ "was_in": null, "groups_unknown": true }));
    }

    #[test]
    fn whoever_moves_it_knows_which_groups_it_leaves() {
        let all = names(&["db", "web"]);
        assert!(tell(&Names::new(), "b", None).is_empty());
        assert_eq!(tell(&all, "b", Some((true, Names::new()))), ["On b it is in the groups db, web of its networks, as here"]);
        let some = tell(&all, "b", Some((true, names(&["db"]))));
        assert_eq!(some, [
            "On b it is in the group web of its networks, as here",
            "It leaves the group db of its networks, because b has none with that name. Until an administrator of b adds it there, in Networks, nothing that the rules allow to that group counts for it",
        ]);
        let apart = tell(&all, "b", Some((false, Names::new())));
        assert!(apart.len() == 1 && apart[0].contains("groups db, web") && apart[0].contains("not in the same cluster") && apart[0].contains("to those groups"), "{apart:?}");
        assert!(tell(&all, "b", None)[0].contains("the Oxhive of b is older"));
    }

    // ---- A machine that is restored ----

    use super::super::backup::tests::Lab;
    use super::super::migrate::tests::groups::{Table, module};
    use crate::auth::Identity;
    use crate::users::{Access, Role};
    use crate::users_api::as_whoever;

    fn who(role: Role) -> Option<Arc<Identity>> {
        Some(Arc::new(Identity { user: "ana".into(), access: Access { role, vms: None }.into(), session: Some("s".into()), token: None }))
    }

    fn of(t: &Table, id: u32) -> Names {
        t.lock().unwrap().iter().filter(|(_, vms)| vms.contains(&id)).map(|(g, _)| g.clone()).collect()
    }

    /// Machine 100 in `db` and `web`, with a backup.
    async fn guarded() -> (Lab, Table, String) {
        let lab = Lab::new().await;
        let t = module(&lab.0, &["db", "web", "other"]);
        let settings = json!({ "name": "lab", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "red" }] });
        lab.0.update(100, serde_json::from_value(settings).unwrap(), false).await.unwrap();
        for g in ["db", "web"] {
            t.lock().unwrap().get_mut(g).unwrap().insert(100);
        }
        lab.0.sync_ports().await.unwrap();
        lab.0.backup(100, false).await.unwrap();
        let b = lab.newest().await["id"].as_str().unwrap().to_string();
        (lab, t, b)
    }

    /// The new one, and what its task says.
    async fn back(m: &Arc<Manager>, by: Role, backup: &str) -> (u32, String) {
        let id = as_whoever(who(by), m.restore_backup(backup.into(), None, false, vec![])).await.unwrap();
        (id, m.restored_note(id).await.unwrap_or_default())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_machine_is_in_its_groups_again_once() {
        let (lab, t, b) = guarded().await;
        let m = &lab.0;
        let (twin, said) = back(m, Role::Administrator, &b).await;
        assert!(of(&t, twin).is_empty() && said.contains("the original is still on this node"), "{said}");
        assert_eq!(m.left_groups()[&twin].groups, names(&["db", "web"]));
        m.delete(twin).await.unwrap();
        // What counts is where it was at the end.
        t.lock().unwrap().get_mut("db").unwrap().remove(&100);
        t.lock().unwrap().get_mut("other").unwrap().insert(100);
        m.delete(100).await.unwrap();
        // Whoever may not manage the networks does not use it up.
        let (hers, said) = back(m, Role::Operator, &b).await;
        assert!(of(&t, hers).is_empty() && said.contains("is up to whoever manages the networks"), "{said}");
        let (new, said) = back(m, Role::Administrator, &b).await;
        assert!(of(&t, new) == names(&["other", "web"]) && said.contains("It is in the groups other, web of its networks, as before"), "{said}");
        assert!(!m.left_groups().contains_key(&new));
        let (second, said) = back(m, Role::Administrator, &b).await;
        assert!(of(&t, second).is_empty() && said.contains("has already been put in them"), "{said}");
        assert_eq!(m.left_groups()[&second].groups, names(&["other", "web"]));
        // It is still said after the server starts again.
        assert!(Lab::open(&lab.1).left_groups().contains_key(&second));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_whose_groups_nobody_knows_says_so_until_somebody_decides() {
        let (lab, t, _) = guarded().await;
        let m = &lab.0;
        // As a backup made while the module did not answer, or by an earlier version.
        let (token, aside) = (lab.1.join("net-token"), lab.1.join("net-token.aside"));
        std::fs::rename(&token, &aside).unwrap();
        m.net_groups.now.lock().unwrap().clear();
        m.backup(100, false).await.unwrap();
        let b = lab.newest().await["id"].as_str().unwrap().to_string();
        m.delete(100).await.unwrap();
        let (id, said) = back(m, Role::Administrator, &b).await;
        assert!(said.contains("does not say in which groups of the firewall it was"), "{said}");
        assert!(m.left_groups()[&id].unknown);
        // Being told of the ports does not end it, and being put in one does.
        std::fs::rename(&aside, &token).unwrap();
        m.sync_ports().await.unwrap();
        assert!(m.left_groups()[&id].unknown && of(&t, id).is_empty(), "nor does it get those of the number that it has now");
        t.lock().unwrap().get_mut("db").unwrap().insert(id);
        m.sync_ports().await.unwrap();
        assert!(!m.left_groups().contains_key(&id));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_started_without_its_networks_is_only_offered_its_groups() {
        let (lab, t, b) = guarded().await;
        let m = &lab.0;
        m.delete(100).await.unwrap();
        let id = as_whoever(who(Role::Administrator), m.run_backup(b.clone(), None, false, vec![], false, true)).await.unwrap();
        let said = m.restored_note(id).await.unwrap_or_default();
        assert!(of(&t, id).is_empty() && said.contains("it was started without its networks"), "{said}");
        // It did not use up what this node wrote down.
        let (new, _) = back(m, Role::Administrator, &b).await;
        assert_eq!(of(&t, new), names(&["db", "web"]));
    }
}
