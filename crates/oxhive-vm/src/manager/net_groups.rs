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

use super::*;
use crate::model::Network;
use crate::networks::Plugged;

pub type Names = BTreeSet<String>;

const FILE: &str = "left-groups.json";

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
}

#[derive(Clone, Debug, PartialEq)]
struct Came {
    /// The number may be of another machine later.
    uid: Option<String>,
    from: String,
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
}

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
    vm.settings.networks.iter().any(|c| matches!(c.network, Network::Named { .. }))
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
    pub(super) fn take_groups(&self, vm: &Vm, from: &str, theirs: Option<&Value>, trust: Trust) {
        let good = |n: &String| !n.is_empty() && n.chars().count() <= 200 && !n.chars().any(char::is_control);
        // Whatever it left the other time.
        self.change_left(|l| drop(l.remove(&vm.id)));
        self.net_groups.said.lock().unwrap().remove(&vm.id);
        self.net_groups.came.lock().unwrap().remove(&vm.id);
        let theirs = theirs.and_then(|v| serde_json::from_value::<Names>(v.clone()).ok());
        if !has_card(vm) {
            return;
        }
        // What cannot be understood is none, and also not those where one with its number was.
        let names = theirs.filter(|t| t.len() <= MOST && t.iter().all(good)).unwrap_or_default();
        let (uid, from) = (vm.identity.clone(), from.to_string());
        let counts = if trust == Trust::Kin { names.clone() } else { Names::new() };
        self.net_groups.came.lock().unwrap().insert(vm.id, Came { uid: uid.clone(), from: from.clone(), names: counts, here: Names::new() });
        if trust != Trust::Kin && !names.is_empty() {
            self.left_these(vm.id, Said { uid, from, trust, is_in: Names::new(), lacks: names });
        }
    }

    /// After `take_groups`: somebody had put it in these here before it was known which ones came with it.
    pub(super) fn keep_groups(&self, id: u32, here: Names) {
        if let Some(c) = self.net_groups.came.lock().unwrap().get_mut(&id) {
            c.here = here.difference(&c.names).cloned().collect();
            c.names.extend(here);
        }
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
                self.left_these(*id, Said { uid: c.uid.clone(), from: c.from.clone(), trust: Trust::Kin, is_in, lacks });
            }
            taken.push((*id, c));
        }
        // It is in them now, by whoever put it there.
        self.change_left(|l| {
            for (id, has) in &now {
                if let Some(l) = l.get_mut(id) {
                    l.groups.retain(|g| !has.contains(g));
                }
            }
            l.retain(|_, l| !l.groups.is_empty());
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
            let left = Left { uid: s.uid.clone(), from: s.from.clone(), groups: s.lacks.clone() };
            self.change_left(|l| drop(l.insert(id, left)));
        }
        self.net_groups.said.lock().unwrap().insert(id, s);
    }

    /// The groups that each machine left when it came here, until somebody decides.
    pub fn left_groups(&self) -> BTreeMap<u32, Left> {
        let mut all = BTreeMap::new();
        self.change_left(|l| all = l.clone());
        all.retain(|id, l| self.entry(*id).is_ok_and(|e| e.vm().identity == l.uid));
        all
    }

    pub fn left_groups_view(&self) -> Value {
        self.left_groups().into_iter().map(|(id, l)| json!({ "vm": id, "from": l.from, "groups": l.groups })).collect()
    }

    pub fn forget_groups(&self, id: u32) -> Result<()> {
        self.entry(id)?;
        self.change_left(|l| drop(l.remove(&id)));
        Ok(())
    }

    /// For the Activity of the node that has it now.
    pub(super) async fn groups_said(&self, id: u32) -> Vec<String> {
        if self.net_groups.came.lock().unwrap().contains_key(&id) {
            // What it cannot do now is done later, and it is told here that it was not.
            let _ = self.sync_ports().await;
        }
        let uid = self.entry(id).ok().and_then(|e| e.vm().identity);
        if let Some(c) = self.net_groups.came.lock().unwrap().get(&id).filter(|c| c.uid == uid && c.names != c.here) {
            let names = c.names.difference(&c.here).cloned().collect();
            return vec![format!("It could not be put yet in the {} of its networks, where it was on {}: the network module of this node does not take it now, and it is tried again", list(&names), c.from)];
        }
        let Some(s) = self.net_groups.said.lock().unwrap().remove(&id).filter(|s| s.uid == uid) else { return vec![] };
        let mut out = vec![];
        if !s.is_in.is_empty() {
            out.push(format!("It is in the {} of its networks, as on {}", list(&s.is_in), s.from));
        }
        if !s.lacks.is_empty() {
            let why = match s.trust {
                Trust::Kin => "this node has none with that name",
                Trust::Apart => "it is not in the same cluster",
                Trust::Copy => "it did not come from that node itself, but from the shared copy of its settings, which does not decide who gets through the firewall",
            };
            out.push(format!("It is no longer in the {} of its networks, where it was on {}: {why}. Until it is added here, in Networks, nothing that the rules allow to {} counts for it", list(&s.lacks), s.from, those(&s.lacks)));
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
}
