//! That somebody accepted the tags of a machine goes with it to the other nodes of the cluster, with
//! who did it and where. What gives access is always the table of `access.json`: this file only says
//! where each part of it comes from, and it is matched with the table before it is sent.
//!
//! Each decision has a revision of the machine, higher than all the ones before it, so an old copy of
//! the configuration never brings back a tag that was taken off. No clock is compared.
//!
//! A node that is only paired, and not in the same cluster, decides for itself: nothing that it is told counts.

use super::*;
use crate::audit::{Actor, Audit, Draft, Machine, Outcome, actions};
use crate::auth::Auth;
use crate::model::is_tag;
use std::pin::Pin;

const FILE: &str = "accepted-tags.json";
/// Those of a machine, also the ones taken off.
const MOST: usize = 256;
/// Machines that are no longer here are forgotten from this many on.
const MACHINES: usize = 4096;

/// The names of the nodes of the cluster, or `None` without one, or if it does not answer.
pub type Kin = Box<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Vec<String>>> + Send>> + Send + Sync>;

/// What somebody decided about a tag of a machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Mark {
    pub(super) rev: u64,
    pub(super) on: bool,
    /// Empty if it is from before this was written down.
    pub(super) by: String,
    pub(super) node: String,
    pub(super) at: u64,
}

pub(super) type Marks = BTreeMap<String, Mark>;

struct Follow {
    auth: Arc<Auth>,
    audit: Arc<Audit>,
    kin: Kin,
}

#[derive(Default)]
pub(super) struct Tags {
    follow: std::sync::OnceLock<Follow>,
    /// While the file is read, changed and written.
    turn: Mutex<()>,
}

pub(super) fn this_node() -> String {
    System::host_name().unwrap_or_else(|| "another node".into())
}

pub(super) fn newest(marks: &Marks) -> u64 {
    marks.values().map(|m| m.rev).max().unwrap_or(0)
}

fn next(marks: &Marks) -> u64 {
    newest(marks).saturating_add(1)
}

/// What was taken off on another node that nobody could hear. In doubt, it is taken off.
pub(super) fn without(mine: &mut Marks, off: &Marks) -> Vec<String> {
    let mut gone = vec![];
    for (t, theirs) in off.iter().filter(|(_, m)| !m.on) {
        let was = mine.get(t);
        if was.is_none_or(|m| m.rev <= theirs.rev) {
            if was.is_some_and(|m| m.on) {
                gone.push(t.clone());
            }
            mine.insert(t.clone(), theirs.clone());
        }
    }
    gone
}

/// Brings them up to date with what counts here. `used` are the tags that give something on this node, and
/// whether the machine is accepted for each: of the others nothing is known here, and they stay as they came.
pub(super) fn match_with(marks: &mut Marks, used: &BTreeMap<String, bool>, has: &[String], by: &str, node: &str, at: u64) {
    let mut names: BTreeSet<String> = marks.keys().cloned().collect();
    names.extend(used.iter().filter(|(_, on)| **on).map(|(t, _)| t.clone()));
    for t in names {
        let was = marks.get(&t).is_some_and(|m| m.on);
        let on = has.contains(&t) && used.get(&t).copied().unwrap_or(was);
        if on != was {
            let rev = next(marks);
            marks.insert(t, Mark { rev, on, by: by.into(), node: node.into(), at });
        } else if on && !by.is_empty() && let Some(m) = marks.get_mut(&t) && m.by.is_empty() && m.node == node {
            // It was seen in the table before knowing whose it is.
            m.by = by.into();
        }
    }
    while marks.len() > MOST && let Some(t) = marks.iter().filter(|(_, m)| !m.on).min_by_key(|(_, m)| m.rev).map(|(t, _)| t.clone()) {
        marks.remove(&t);
    }
}

/// What counts of a machine that comes. Accepted is only what `theirs` says so, and only if nothing
/// as new here says that it was taken off.
pub(super) fn join(mine: &Marks, theirs: &Marks) -> Marks {
    let mut out = Marks::new();
    for t in mine.keys().chain(theirs.keys()) {
        let mark = match (mine.get(t), theirs.get(t)) {
            (Some(m), Some(t)) if !m.on && m.rev >= t.rev => m.clone(),
            (Some(m), Some(t)) if !t.on => Mark { rev: t.rev.max(m.rev), ..t.clone() },
            (_, Some(t)) => t.clone(),
            (Some(m), None) => Mark { on: false, rev: m.rev.saturating_add(m.on.into()), ..m.clone() },
            (None, None) => continue,
        };
        out.insert(t.clone(), mark);
    }
    out
}

/// `None` if it cannot be understood: then nothing is accepted.
fn read(v: &Value) -> Option<Marks> {
    let all: Marks = serde_json::from_value(v.clone()).ok()?;
    let good = |m: &Mark| [&m.by, &m.node].iter().all(|s| s.chars().count() <= 200 && !s.chars().any(char::is_control));
    (all.len() <= MOST && all.iter().all(|(t, m)| is_tag(t) && good(m))).then_some(all)
}

fn whose(m: &Mark) -> String {
    if m.by.is_empty() { format!("accepted in {}", m.node) } else { format!("accepted in {} by {}", m.node, m.by) }
}

fn list(tags: &[String]) -> String {
    let its = if tags.len() == 1 { "Its tag" } else { "Its tags" };
    format!("{its} {}", tags.join(", "))
}

impl Tags {
    pub(super) fn turn(&self) -> std::sync::MutexGuard<'_, ()> {
        self.turn.lock().unwrap()
    }
}

impl Manager {
    /// From now on what is accepted here is known.
    pub fn follow_tags(&self, auth: Arc<Auth>, audit: Arc<Audit>, kin: Kin) {
        let _ = self.tags.follow.set(Follow { auth, audit, kin });
    }

    fn all_marks(&self) -> anyhow::Result<BTreeMap<String, Marks>> {
        let file = self.data.join(FILE);
        match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("damaged file: {}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    /// `true` if something changed.
    fn change_marks(&self, uid: &str, change: impl FnOnce(&mut Marks)) -> anyhow::Result<(Marks, bool)> {
        let _one = self.tags.turn.lock().unwrap();
        let mut all = self.all_marks()?;
        let was = all.get(uid).cloned().unwrap_or_default();
        let mut now = was.clone();
        change(&mut now);
        if now == was {
            return Ok((now, false));
        }
        all.insert(uid.into(), now.clone());
        if all.len() > MACHINES {
            let here: BTreeSet<_> = self.entries().into_iter().filter_map(|e| e.vm().identity).chain([uid.to_string()]).collect();
            let mut gone: Vec<_> = all.iter().filter(|(u, _)| !here.contains(*u)).map(|(u, m)| (m.values().map(|m| m.at).max(), u.clone())).collect();
            gone.sort();
            gone.iter().take(all.len() - MACHINES).for_each(|(_, u)| drop(all.remove(u)));
        }
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&all)?)?;
        Ok((now, true))
    }

    /// What is accepted of a machine that is here, as it is told to other nodes. `None` if it is not known.
    pub(super) fn marks_of(&self, vm: &Vm, by: &str) -> Option<(Marks, bool)> {
        if self.is_due(vm) {
            return None;
        }
        let (uid, used) = (vm.identity.as_deref()?, self.tags.follow.get()?.auth.accepts(vm.id)?);
        let done = self.change_marks(uid, |m| match_with(m, &used, &vm.settings.tags, by, &this_node(), now()));
        done.map_err(|e| eprintln!("Warning: the accepted tags of machine {}: {e:#}", vm.id)).ok()
    }

    pub(super) fn tags_to_send(&self, vm: &Vm) -> Option<Value> {
        self.marks_of(vm, "").map(|(m, _)| json!(m))
    }

    /// After somebody decided something about the tags of these machines, or of all. What the cluster keeps of
    /// them is brought up to date at once: it is what counts if this node dies.
    pub fn sign_tags(self: &Arc<Self>, only: Option<u32>, by: &str) {
        for e in self.entries().into_iter().filter(|e| only.is_none_or(|id| e.vm().id == id)) {
            if self.marks_of(&e.vm(), by).is_some_and(|(_, changed)| changed) {
                self.tell_cluster_soon(&e);
            }
        }
    }

    pub(super) fn known_people(&self) -> Option<&Arc<Auth>> {
        self.tags.follow.get().map(|f| &f.auth)
    }

    /// The tags that would count here if the machine came with this from a node of the cluster.
    pub(super) fn tags_that_would_count(&self, uid: &str, has: &[String], theirs: Option<&Value>) -> Vec<String> {
        let Ok(mine) = self.all_marks().map(|mut all| all.remove(uid).unwrap_or_default()) else { return vec![] };
        let all = join(&mine, &theirs.and_then(read).unwrap_or_default());
        all.into_iter().filter(|(t, m)| m.on && has.contains(t)).map(|(t, _)| t).collect()
    }

    /// The names of the nodes of the cluster. Nothing without one, or if it does not answer soon.
    pub(super) async fn kin_names(&self) -> Option<Vec<String>> {
        let f = self.tags.follow.get()?;
        tokio::time::timeout(Duration::from_secs(5), (f.kin)()).await.ok().flatten()
    }

    /// Whether a paired node is in the same cluster as this one. They are matched by name, as high availability does.
    /// The name is the one that an administrator of this node gave to the certificate with which the other one
    /// proves who it is, never one that it says of itself. If two have it, it is not known which one is meant.
    pub(super) async fn is_kin(&self, name: &str) -> bool {
        let Some(f) = self.tags.follow.get() else { return false };
        if self.nodes.peers().iter().filter(|p| p.name.eq_ignore_ascii_case(name)).count() != 1 {
            return false;
        }
        (f.kin)().await.is_some_and(|all| all.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }

    /// Of a machine that comes. `kin` says whether what the other node says counts. It never prevents anything.
    /// A node that says nothing is older: then what there was here is what counts, if the machine still has the tag.
    /// With `late`, somebody may have accepted some here already.
    pub(super) async fn take_tags_of(&self, vm: &Vm, from: &str, theirs: Option<&Value>, kin: bool, late: bool) {
        let (Some(f), Some(uid)) = (self.tags.follow.get(), vm.identity.as_deref()) else { return };
        if kin && theirs.is_none() {
            if let Err(e) = f.auth.untag(vm.id, &vm.settings.tags) {
                eprintln!("Warning: the tags of machine {}: {}", vm.id, e.message);
            }
            return;
        }
        let theirs = theirs.filter(|_| kin).and_then(read).unwrap_or_default();
        let has = |t: &str| vm.settings.tags.iter().any(|x| x == t);
        let on = match self.change_marks(uid, |m| *m = join(m, &theirs)) {
            Ok((marks, _)) => marks.into_iter().filter(|(t, m)| m.on && has(t)).collect::<Marks>(),
            Err(e) => {
                eprintln!("Warning: the tags of machine {}, which came from {from}, have to be accepted here: {e:#}", vm.id);
                Marks::new()
            }
        };
        // Exactly those: the number may have been of another machine.
        let here = f.auth.accepts(vm.id).filter(|_| late).unwrap_or_default().into_iter().filter(|(_, on)| *on).map(|(t, _)| t);
        if let Err(e) = f.auth.set_accepted(vm.id, &on.keys().cloned().chain(here).collect()) {
            eprintln!("Warning: the tags of machine {}, which came from {from}, have to be accepted here: {}", vm.id, e.message);
            return;
        }
        let counts = f.auth.accepts(vm.id).unwrap_or_default();
        let said: Vec<_> = on.iter().filter(|(t, _)| counts.get(*t) == Some(&true)).map(|(t, m)| format!("{t} ({})", whose(m))).collect();
        if !said.is_empty() {
            let machine = Machine { id: vm.id, name: Some(vm.settings.name.clone()) };
            let draft = Draft { vm: Some(machine), ..Draft::new(actions::TAGS_CAME, Actor::System) };
            f.audit.event(draft.field("tags", said.join(", ")).field("by", from), Outcome::Ok).await;
        }
    }

    /// Until it is known what counts of it, nothing does: the number may have been of another machine.
    pub(super) fn close_tags(&self, id: u32) {
        if let Some(f) = self.tags.follow.get()
            && let Err(e) = f.auth.set_accepted(id, &BTreeSet::new())
        {
            eprintln!("Warning: the access that machine {id} has by its tags: {}", e.message);
        }
    }

    /// Those that would give access, and are not accepted.
    pub(super) fn waiting_tags(&self, vm: &Vm) -> Vec<String> {
        let used = self.tags.follow.get().and_then(|f| f.auth.accepts(vm.id)).unwrap_or_default();
        vm.settings.tags.iter().filter(|t| used.get(*t) == Some(&false)).cloned().collect()
    }

    /// Those of `off` that counted here and no longer do.
    pub(super) fn take_off(&self, vm: &Vm, off: &Value) -> anyhow::Result<Vec<String>> {
        let (Some(f), Some(uid), Some(off)) = (self.tags.follow.get(), vm.identity.as_deref(), read(off)) else { return Ok(vec![]) };
        // What was decided here meanwhile has to have its revision first.
        self.marks_of(vm, "");
        let mut gone = vec![];
        let (marks, _) = self.change_marks(uid, |m| gone = without(m, &off))?;
        // Also if this was left halfway the last time.
        let on = f.auth.accepts(vm.id).unwrap_or_default().into_iter().filter(|(t, on)| *on && marks.get(t).is_none_or(|m| m.on)).map(|(t, _)| t);
        f.auth.set_accepted(vm.id, &on.collect()).map_err(|e| anyhow::anyhow!(e.message))?;
        Ok(gone)
    }

    /// Its number is of nobody here.
    pub(super) fn drop_tags(&self, vm: &Vm) {
        if let Some(f) = self.tags.follow.get()
            && self.entry(vm.id).is_err()
            && let Err(e) = f.auth.set_accepted(vm.id, &BTreeSet::new())
        {
            eprintln!("Warning: the access that machine {}, which is not here, had by its tags: {}", vm.id, e.message);
        }
    }

    /// For the Activity of the node that has it now.
    pub(super) fn tags_said(self: &Arc<Self>, id: u32) -> Vec<String> {
        let (Some(f), Ok(e)) = (self.tags.follow.get(), self.entry(id)) else { return vec![] };
        let (vm, used) = (e.vm(), f.auth.accepts(id).unwrap_or_default());
        let marks = vm.identity.as_ref().and_then(|u| self.all_marks().ok()?.remove(u)).unwrap_or_default();
        let mut out: Vec<_> = marks.iter().filter(|(t, m)| m.on && used.get(*t) == Some(&true)).map(|(t, m)| format!("Its tag {t} counts here, {}", whose(m))).collect();
        let waiting = self.waiting_tags(&vm);
        if !waiting.is_empty() && self.is_due(&vm) {
            out.push(format!("{} {} here if the cluster says that it was accepted: this log says it when it is read", list(&waiting), if waiting.len() == 1 { "counts" } else { "count" }));
        } else if !waiting.is_empty() {
            out.push(format!("{} {} to be accepted here before giving access to anybody", list(&waiting), if waiting.len() == 1 { "has" } else { "have" }));
        }
        out.extend(crate::projects::past(&f.auth, self, id));
        out
    }

    /// For whoever is about to move it. `kin` is what the other node says of this one, `None` if it is older.
    pub(super) fn tags_there(&self, vm: &Vm, name: &str, kin: Option<bool>) -> Option<String> {
        let on: Vec<_> = self.marks_of(vm, "")?.0.into_iter().filter(|(t, m)| m.on && vm.settings.tags.contains(t)).map(|(t, _)| t).collect();
        let (has, stays) = if on.len() == 1 { ("has", "stays") } else { ("have", "stay") };
        match kin {
            _ if on.is_empty() => None,
            Some(true) => Some(format!("{} {stays} accepted on {name}, which is in the same cluster", list(&on))),
            Some(false) => Some(format!("{} {has} to be accepted there: {name} is not in the same cluster, so whoever has the machine by them does not see it on {name} until an administrator of {name} accepts them", list(&on))),
            None => Some(format!("{} {has} to be accepted there: the Oxhive of {name} is older, so whoever has the machine by them does not see it on {name} until an administrator of {name} accepts them", list(&on))),
        }
    }

    /// For the page of who has access: by tag, the machines accepted for it.
    pub fn accepted_tags(&self) -> BTreeMap<String, Vec<Value>> {
        let (Some(f), Ok(marks)) = (self.tags.follow.get(), self.all_marks()) else { return BTreeMap::new() };
        let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for vm in self.entries().into_iter().map(|e| e.vm()) {
            let own = vm.identity.as_ref().and_then(|u| marks.get(u));
            for (t, _) in f.auth.accepts(vm.id).unwrap_or_default().into_iter().filter(|(_, on)| *on) {
                if let Some(m) = own.and_then(|o| o.get(&t)).filter(|m| m.on) {
                    out.entry(t).or_default().push(json!({ "machine": vm.id, "by": m.by, "node": m.node, "at": m.at }));
                }
            }
        }
        out
    }
}

/// Nodes that know who has access, for the tests that move machines.
#[cfg(test)]
pub(super) mod lab {
    use super::*;
    use crate::auth::{Change, ProjectChange};
    use crate::projects::ProjectLimits;

    /// One in a cluster with these, or in none. In it `web` is a project where only one machine fits.
    pub fn follow(m: &Arc<Manager>, kin: Option<&[&str]>) -> Arc<Auth> {
        let auth = Arc::new(Auth::load(&m.data).unwrap().0);
        let kin = kin.map(|l| l.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        m.follow_tags(auth.clone(), Audit::new(m.data.join("audit")), Box::new(move || {
            let kin = kin.clone();
            Box::pin(async move { kin })
        }));
        let limits = ProjectLimits { machines: Some(1), cores: None, memory_mib: None, disk_gib: None };
        // Somebody else's is there, so with one more it is past the limit.
        let tagged = [("web".to_string(), BTreeSet::new())].into();
        auth.change_grants(Change { project: Some(ProjectChange { tag: "web".into(), limits: Some(limits), snapshots: None }), ..Default::default() }, &tagged, None).unwrap();
        auth
    }

    /// Before `follow`: users with their company account, if they have one, and the machine that was given to them.
    pub fn people(m: &Manager, all: &[(&str, Option<&str>, &str, Option<u32>)]) {
        // A real one, and the same for all: making it takes long.
        static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let hash = HASH.get_or_init(|| crate::auth::hash_password("a password of the tests").unwrap());
        let one = |(name, subject, role, vm): &(&str, Option<&str>, &str, Option<u32>)| {
            let mut u = json!({ "hash": hash, "access": { "role": role, "vms": vm.map(|v| vec![v]) } });
            if let Some(s) = subject {
                u["company"] = json!({ "issuer": "https://id.example.com", "subject": s, "label": s });
            }
            (name.to_string(), u)
        };
        let users: BTreeMap<String, Value> = all.iter().map(one).collect();
        std::fs::write(m.data.join("users.json"), json!(users).to_string()).unwrap();
    }

    /// As an administrator does at the page.
    pub fn accept(m: &Arc<Manager>, auth: &Auth, id: u32, by: &str) {
        auth.accept(id, &["web".into()]).unwrap();
        m.sign_tags(Some(id), by);
    }

    pub fn counts(auth: &Auth, id: u32) -> bool {
        auth.projects()["web"].vms.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Tagged;
    use crate::auth::Lost;

    fn mark(rev: u64, on: bool) -> Mark {
        Mark { rev, on, by: "ana".into(), node: "n1".into(), at: 1 }
    }

    fn marks(all: &[(&str, u64, bool)]) -> Marks {
        all.iter().map(|(t, r, on)| (t.to_string(), mark(*r, *on))).collect()
    }

    fn on(m: &Marks) -> Vec<&str> {
        m.iter().filter(|(_, m)| m.on).map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn the_newest_wins_by_revision() {
        let of = |mine: &[(&str, u64, bool)], theirs: &[(&str, u64, bool)]| on(&join(&marks(mine), &marks(theirs))).join(",");
        assert_eq!(of(&[], &[("web", 1, true)]), "web");
        // Taken off here, and the copy that comes is from before.
        assert_eq!(of(&[("web", 4, false)], &[("web", 3, true)]), "");
        assert_eq!(of(&[("web", 4, false)], &[("web", 4, true)]), "", "in doubt, no");
        assert_eq!(of(&[("web", 4, false)], &[("web", 5, true)]), "web");
        // What the other one does not say is accepted never is, whatever there was here.
        assert_eq!(of(&[("web", 9, true)], &[("web", 2, false)]), "");
        assert_eq!(of(&[("web", 9, true)], &[]), "");
        let left = join(&marks(&[("web", 9, true)]), &marks(&[("web", 2, false)]));
        assert_eq!(left["web"].rev, 9, "an older copy does not bring it back later");
        assert_eq!(join(&marks(&[("web", 9, true)]), &Marks::new())["web"].rev, 10);
        assert_eq!(on(&join(&left, &marks(&[("web", 9, true)]))), Vec::<&str>::new());
    }

    #[test]
    fn what_is_sent_is_what_counts_here() {
        let tags = ["web".to_string(), "db".to_string()];
        let used = |l: &[(&str, bool)]| l.iter().map(|(t, on)| (t.to_string(), *on)).collect::<BTreeMap<_, _>>();
        let mut m = Marks::new();
        // One that waits is not said to be accepted.
        match_with(&mut m, &used(&[("web", true), ("db", false)]), &tags, "ana", "n1", 5);
        assert_eq!((on(&m), m["web"].rev, m["web"].by.as_str(), m.len()), (vec!["web"], 1, "ana", 1));
        let same = m.clone();
        match_with(&mut m, &used(&[("web", true)]), &tags, "bea", "n1", 6);
        assert_eq!(m, same, "looking at it changes nothing, nor whose it is");
        // Where the tag gives nothing, it goes on as it came.
        match_with(&mut m, &used(&[]), &tags, "", "n2", 7);
        assert_eq!(m, same);
        // Taken off the machine there, although nobody used it.
        match_with(&mut m, &used(&[]), &tags[1..], "eva", "n2", 8);
        assert_eq!((m["web"].on, m["web"].rev), (false, 2));
        match_with(&mut m, &used(&[("web", true), ("db", true)]), &tags, "eva", "n2", 9);
        assert_eq!(on(&m), ["db", "web"]);
        assert!(m["web"].rev > 2 && m["db"].rev > 2 && m["web"].rev != m["db"].rev);
        // By an earlier version, which changes the table and writes nothing here.
        match_with(&mut m, &used(&[("web", false), ("db", true)]), &tags, "", "n2", 9);
        assert_eq!(on(&m), ["db"]);
    }

    /// The shared copy is of whoever can write in that folder: it says which tags are accepted, and nothing else.
    #[tokio::test]
    async fn only_tags_travel_never_a_role_a_person_nor_a_limit() {
        let data = std::env::temp_dir().join(format!("oxhive-tags-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let m = crate::manager::backup::tests::Lab::open(&data);
        let auth = lab::follow(&m, Some(&["a"]));
        let settings = json!({ "name": "web", "cores": 1, "memory_mib": 64, "networks": [], "tags": ["web", "db"] });
        let id = m.create(None, serde_json::from_value(settings).unwrap(), vec![]).await.unwrap();
        let vm = m.entry(id).unwrap().vm();
        let seen = || {
            let mut v = auth.grants(&Tagged::default(), &Lost::default()).unwrap();
            let tags = v["tags"].take();
            (v, tags)
        };
        let web = |machines: &[u32]| json!([{ "tag": "web", "machines": machines, "waiting": [], "volumes": [], "volumes_waiting": [], "missing": { "containers": [], "volumes": [] } }]);
        let before = seen();
        assert_eq!(before.1, web(&[]));
        let limits = json!({ "machines": 99, "cores": null, "memory_mib": null, "disk_gib": null });
        let more = json!({ "roles": { "viewer": ["vm-delete"], "all": ["vm-delete"] }, "people": { "eva": [{ "role": "administrator", "on": { "kind": "all" } }] },
            "groups": { "ops": { "members": ["eva"], "grants": [] } }, "projects": { "web": limits, "db": limits } });
        let one = json!({ "rev": 3, "on": true, "by": "eva", "node": "a", "at": 1 });
        let with = |mut v: Value| {
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        // Beside the tags, and inside of one.
        let copy = with(json!({ "own": {}, "tags": { "web": with(one.clone()), "db": one } }));
        let l = super::luggage::Luggage::read(&copy).unwrap();
        m.take_tags_of(&vm, "a", l.tags.as_ref(), true, false).await;
        let after = seen();
        assert_eq!(after.0, before.0, "no role, person, group nor limit");
        assert_eq!(after.1, web(&[id]), "nor a tag that gave nothing here");
        assert!(!std::fs::read_to_string(data.join(FILE)).unwrap().contains("vm-delete"));
        // And as if they were tags.
        m.take_tags_of(&vm, "a", Some(&with(json!({ "web": { "rev": 9, "on": true } }))), true, false).await;
        assert_eq!(seen(), after);
        drop(m);
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn who_did_it_is_known_even_if_it_was_sent_before() {
        let used: BTreeMap<_, _> = [("web".to_string(), true)].into();
        let mut m = Marks::new();
        match_with(&mut m, &used, &["web".into()], "", "n1", 5);
        assert_eq!(whose(&m["web"]), "accepted in n1");
        match_with(&mut m, &used, &["web".into()], "bea", "n2", 6);
        assert_eq!(m["web"].by, "", "it is not of here");
        match_with(&mut m, &used, &["web".into()], "ana", "n1", 6);
        assert_eq!((whose(&m["web"]), m["web"].rev), ("accepted in n1 by ana".into(), 1));
    }

    #[test]
    fn those_taken_off_do_not_pile_up_and_what_cannot_be_understood_accepts_nothing() {
        let mut m: Marks = (0..MOST as u64 + 9).map(|i| (format!("t{i}"), mark(i, i == 0))).collect();
        match_with(&mut m, &BTreeMap::new(), &["t0".into()], "", "n1", 1);
        assert!(m.len() == MOST && m.contains_key("t0") && !m.contains_key("t1"));
        assert_eq!(read(&json!(m)), Some(m));
        assert!(read(&json!({ "a/b": mark(1, true) })).is_none() && read(&json!([1])).is_none());
        assert!(read(&json!({ "web": { "rev": 1, "on": true, "by": "a\nb" } })).is_none());
        // Of a later version, with more to say.
        assert!(read(&json!({ "web": { "rev": 1, "on": true, "by": "ana", "until": 3 } })).unwrap()["web"].on);
    }
}
