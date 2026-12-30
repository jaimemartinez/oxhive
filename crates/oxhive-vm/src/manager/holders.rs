//! Who has a machine is written in each node, by its number, and does not go with it (docs/ACCESS.md). So
//! whoever is about to move it is told who would lose it, and when high availability brings one, an alert says who has.

use super::*;
use crate::nodes::Peer;
use crate::auth::{Holder, Holders, sealed};

const FILE: &str = "left-behind.json";
/// In the configuration of a backup, for whoever starts the machine in another site.
pub(super) const PEOPLE: &str = "people";
/// Who has the protected machines of the other nodes of the cluster, by the node, as each one tells it.
const TOLD: &str = "names-of-others.json";
/// Between two times of telling them.
const PAUSE: Duration = Duration::from_secs(30);
/// With more than this they are not told, and those that are left behind have no names.
const ROOM: usize = 512 << 10;
/// How long it is told to who watches, if nobody solves it before.
const DAY: u64 = 24 * 3600;
/// Those that a node understands of another one, and those that are named.
const MOST: usize = 2000;
const NAMED: usize = 12;

/// Who loses a machine where it goes, or where it has come.
#[derive(Clone, Debug, Default)]
pub struct Left {
    to: String,
    people: Vec<String>,
    tokens: Vec<String>,
    rules: usize,
    /// Of those above, how many have no name here.
    unnamed: usize,
    /// Why the other node could not be asked. Then they are all those who have it.
    unknown: Option<String>,
}

fn list(mut all: Vec<String>) -> String {
    let last = all.pop().unwrap_or_default();
    if all.is_empty() { last } else { format!("{} and {last}", all.join(", ")) }
}

fn some(n: usize, one: &str, many: &str) -> Option<String> {
    (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
}

impl Left {
    fn is_empty(&self) -> bool {
        self.people.is_empty() && self.tokens.is_empty() && self.rules == 0 && self.unnamed == 0
    }

    /// Names are only for who decides what others may do.
    fn who(&self, names: bool) -> String {
        let mut all = vec![];
        if names {
            all.extend(self.people.iter().take(NAMED).cloned());
            all.extend(some(self.people.len().saturating_sub(NAMED), "other person", "other people"));
            all.extend(self.tokens.iter().take(NAMED).map(|n| format!("an access token of {n}")));
            all.extend(some(self.tokens.len().saturating_sub(NAMED), "other access token", "other access tokens"));
            all.extend(some(self.unnamed, "person or token whose name is not known here", "people or tokens whose names are not known here"));
        } else {
            all.extend(some(self.people.len(), "person", "people"));
            all.extend(some(self.unnamed, "person or token whose name is not known here", "people or tokens whose names are not known here"));
            all.extend(some(self.tokens.len(), "access token", "access tokens"));
        }
        all.extend(some(self.rules, "rule of the company accounts or the directory", "rules of the company accounts or the directory"));
        list(all)
    }

    /// It ends the sentence "It is left where it is: ".
    pub fn tell(&self, names: bool) -> String {
        match &self.unknown {
            Some(why) => format!("it is not known whether {} would have it on {}: {why}", self.who(names), self.to),
            None => format!("{} would lose it, or part of what they may do with it, on {}", self.who(names), self.to),
        }
    }
}

type Names = BTreeMap<String, Vec<String>>;

/// How the others are told who has the protected machines of this node.
#[derive(Default)]
pub(super) struct Telling {
    /// The last thing that each node took.
    took: BTreeMap<String, String>,
    last: Option<Instant>,
}

/// A machine that high availability brought, for as long as somebody is without it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Came {
    uid: String,
    from: String,
    at: u64,
    had: Holders,
}

/// What the shared folder says: whoever writes there could write anything, and it is only shown.
fn read(v: &Value) -> Option<Holders> {
    let h: Holders = serde_json::from_value(v.clone()).ok()?;
    let good = |n: &String| !n.is_empty() && n.chars().count() <= 64 && !n.chars().any(char::is_control);
    let few = h.people.len() <= MOST && h.tokens.len() <= MOST && h.people.iter().all(|p| p.may.len() <= 200);
    (few && h.people.iter().map(|p| &p.name).chain(&h.tokens).all(good)).then_some(h)
}

impl Manager {
    /// `None` if nobody has it but those who have all of them.
    fn holders_of(&self, id: u32) -> Option<Holders> {
        self.known_people()?.holders(id).some()
    }

    /// For the shared copy: nobody could ask this node if it dies.
    pub(super) fn holders_to_send(&self, vm: &Vm) -> Option<Value> {
        // Also if there is nobody: not saying it is what an earlier version does.
        self.known_people().map(|a| json!(a.holders(vm.id).sealed(vm.identity.as_deref().unwrap_or_default())))
    }

    /// The names go only to the nodes of the cluster, which keep them for the day that this one is gone. Each time all of them, so
    /// one that was off is told when it is back, and what is no longer so goes away.
    pub(super) fn tell_names(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move {
            let Ok(mut t) = this.telling.try_lock() else { return };
            let Some(auth) = this.known_people().filter(|_| t.last.is_none_or(|l| l.elapsed() >= PAUSE)).cloned() else { return };
            t.last = Some(Instant::now());
            let vms = this.entries().into_iter().filter(|e| e.ha.is_marked()).map(|e| e.vm());
            let mut all = Names::new();
            for vm in vms {
                let h = auth.holders(vm.id);
                let names: BTreeSet<_> = h.people.into_iter().map(|p| p.name).chain(h.tokens).collect();
                if let Some(uid) = vm.identity.filter(|_| !names.is_empty()) {
                    all.insert(uid, names.into_iter().collect());
                }
            }
            let text = json!(all).to_string();
            if text.len() > ROOM {
                all.clear();
            }
            for p in this.nodes.peers() {
                if t.took.get(&p.fingerprint) == Some(&text) || !this.is_kin(&p.name).await {
                    continue;
                }
                if this.names_go(&p, &all).await {
                    t.took.insert(p.fingerprint, text.clone());
                }
            }
        });
    }

    fn names_told(&self) -> BTreeMap<String, Names> {
        std::fs::read(self.data.join(TOLD)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// What another node says of its own.
    pub(super) async fn hear_names(&self, from: &Peer, names: Names) -> anyhow::Result<()> {
        anyhow::ensure!(self.is_kin(&from.name).await, "this node does not have that one in its cluster");
        let _one = self.tags.turn();
        let mut all = self.names_told();
        let peers: BTreeSet<_> = self.nodes.peers().into_iter().map(|p| p.fingerprint).collect();
        all.retain(|f, _| peers.contains(f));
        all.insert(from.fingerprint.clone(), names);
        write_atomic(&self.data.join(TOLD), &serde_json::to_vec(&all)?)
    }

    /// Who would lose the machine if it went there. `None` is nobody.
    pub async fn left_if_moved(&self, id: u32, node: &str) -> Result<Option<Left>> {
        let (vm, peer) = (self.entry(id)?.vm(), self.nodes.peer(node)?);
        let Some(had) = self.holders_of(id) else { return Ok(None) };
        let mut left = Left { to: peer.name.clone(), tokens: had.tokens, rules: had.rules, ..Default::default() };
        let asked = if had.people.is_empty() { Ok(vec![]) } else { self.who_loses_there(&vm, &peer, had.people.clone()).await };
        match asked {
            // Whatever it says, only those who have it here.
            Ok(names) => left.people = had.people.into_iter().map(|p| p.name).filter(|n| names.contains(n)).collect(),
            Err(why) => (left.people, left.unknown) = (had.people.into_iter().map(|p| p.name).collect(), Some(why)),
        }
        Ok((!left.is_empty()).then_some(left))
    }

    /// Who has it in another site and would not have it here, as the copy that came from there says. The names
    /// are sealed in it, so only those who are known here have one.
    pub(super) fn left_from_a_copy(&self, config: &Value, names: bool) -> Option<String> {
        let auth = self.known_people()?;
        let Some(had) = config.get(PEOPLE).and_then(read) else {
            return Some("its copy does not say who has it there, so it is not known who would not have it here".into());
        };
        // It comes as a new machine, that nobody has and whose tags nobody has accepted: no number of here is of it yet.
        let lost = auth.left_behind(&had.people, 0, Some(&[]));
        let (known, unknown): (Vec<_>, Vec<_>) = had.people.iter().filter(|h| lost.contains(&h.name)).map(|h| auth.named_here(h)).partition(Option::is_some);
        let left = Left { people: known.into_iter().flatten().collect(), unnamed: unknown.len() + had.tokens.len(), rules: had.rules, ..Default::default() };
        (!left.is_empty()).then(|| format!("in the other site it is of {}, who would not have it here, or not all of what they may do with it", left.who(names)))
    }

    /// The same for the machines of an emptied node, each one where it would go.
    pub async fn left_there(&self, id: u32, to: &str, names: bool) -> Option<String> {
        let name = self.entry(id).ok()?.vm().settings.name;
        let said = match self.paired(to) {
            Ok(p) => self.left_if_moved(id, &p.fingerprint).await.ok()??.tell(names),
            Err(_) => return None,
        };
        Some(format!("{name} ({id}): {said}"))
    }

    /// What another node asks before sending a machine.
    pub(super) async fn who_would_lose(&self, from: &str, id: u32, identity: &str, has: &[String], tags: Option<&Value>, those: &[Holder]) -> Vec<String> {
        let tags = if self.is_kin(from).await { self.tags_that_would_count(identity, has, tags) } else { vec![] };
        let all = || those.iter().map(|h| h.name.clone()).collect();
        self.known_people().map_or_else(all, |a| a.left_behind(those, id, Some(&tags)))
    }

    pub(super) fn all_that_came(&self) -> BTreeMap<u32, Came> {
        std::fs::read(self.data.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// High availability has brought it from the shared copy. It never prevents anything.
    pub(super) fn note_who_had(&self, vm: &Vm, from: &str, had: Option<&Value>) {
        let had = had.and_then(read).unwrap_or_default();
        let _one = self.tags.turn();
        let mut all = self.all_that_came();
        all.retain(|id, c| now().saturating_sub(c.at) < DAY && self.entry(*id).is_ok());
        all.insert(vm.id, Came { uid: vm.identity.clone().unwrap_or_default(), from: from.into(), at: now(), had });
        if let Err(e) = serde_json::to_vec_pretty(&all).map_err(anyhow::Error::from).and_then(|b| write_atomic(&self.data.join(FILE), &b)) {
            eprintln!("Warning: nobody will be told who had machine {} on {from}: {e:#}", vm.id);
        }
    }

    /// The machine, where it came from and who is without it now.
    fn who_is_without(&self) -> Vec<(Vm, Came, Left)> {
        let Some(auth) = self.known_people() else { return vec![] };
        let told: Vec<Names> = self.names_told().into_values().collect();
        let all = self.all_that_came().into_iter().filter(|(_, c)| now().saturating_sub(c.at) < DAY);
        all.filter_map(|(id, c)| {
            let vm = self.entry(id).ok()?.vm();
            if vm.identity.as_deref() != Some(&c.uid) {
                return None;
            }
            let names: BTreeMap<String, String> = told.iter().filter_map(|l| l.get(&c.uid)).flatten().map(|n| (sealed(&c.uid, n), n.clone())).collect();
            let mut left = Left { rules: c.had.rules, ..Default::default() };
            let mut lost = auth.left_behind(&c.had.people, id, None);
            if self.is_due(&vm) {
                // Until the cluster is read, only those who would not have it whatever it says of its tags.
                let sure = auth.left_behind(&c.had.people, id, Some(&vm.settings.tags));
                lost.retain(|n| sure.contains(n));
            }
            for h in c.had.people.iter().filter(|h| lost.contains(&h.name)) {
                match names.get(&h.name).cloned().or_else(|| auth.named_here(h)) {
                    Some(n) => left.people.push(n),
                    None => left.unnamed += 1,
                }
            }
            for t in &c.had.tokens {
                match names.get(t) {
                    Some(n) => left.tokens.push(n.clone()),
                    None => left.unnamed += 1,
                }
            }
            (!left.is_empty()).then_some((vm, c, left))
        }).collect()
    }

    /// For the Activity of the node that has it now.
    pub(super) fn holders_said(&self, id: u32) -> Option<String> {
        let (_, c, left) = self.who_is_without().into_iter().find(|(vm, ..)| vm.id == id)?;
        // The activity is seen by whoever sees the machine.
        Some(format!("On {} it was also of {}, who do not have all of that here", c.from, left.who(false)))
    }

    /// For the alerts. The tags that nobody could say whether they were accepted have their own (`known_of`).
    pub(crate) fn left_notices(&self) -> Vec<Value> {
        self.who_is_without().into_iter().map(|(vm, c, left)| {
            let text = format!("High availability started it here because {0} was gone. Who has a machine is written in each node, and it does not come with it. As {0} left it written in the shared folder, it was of {1}, who do not have all of that here. If it has to be so, give it to them again on this node.", c.from, left.who(true));
            json!({ "subject": vm.id.to_string(), "title": format!("Somebody may be without machine {}, which came from {}", vm.settings.name, c.from), "detail": text })
        }).collect()
    }
}
