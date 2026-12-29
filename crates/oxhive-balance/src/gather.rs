//! From what the nodes say, and the records of high availability, to what there is to judge.

use crate::judge::{Machine, Node, Picture, Waiting};
use crate::model::Report;
use oxhive_ha::model::{Machine as Guarded, Report as Listed, Settings, Wanted};
use oxhive_ha::plan::{Key, Load, Site, World};
use oxhive_ha::shared::Snapshot;
use oxhive_placement::promise::Promise;
use oxhive_placement::rules::{self, Book};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// A report, and whether it is recent.
pub struct News<'a> {
    pub report: &'a Report,
    pub fresh: bool,
}

pub struct Gathered {
    pub picture: Picture,
    /// Why nothing is advised now, whatever the figures say.
    pub hold: Option<String>,
    /// Why nothing begins by itself, although it may be advised: somebody else is moving or starting something.
    pub busy: Option<String>,
    pub problems: Vec<String>,
}

fn numbered<'a, T: serde::de::DeserializeOwned>(snap: &'a Snapshot, prefix: &'a str) -> impl Iterator<Item = (u64, Option<T>)> + 'a {
    snap.records.iter().filter_map(move |(k, r)| Some((k.strip_prefix(prefix)?.parse().ok()?, serde_json::from_str(&r.value).ok())))
}

/// `lost` are those that ran a moment ago and no node has now.
pub fn gather(snap: &Snapshot, news: &BTreeMap<u64, News>, lost: &[String], limit: f64, dismissed: BTreeSet<String>) -> Gathered {
    let (mut problems, mut hold, mut busy) = (vec![], None, None);
    let mut world = World::default();
    if let Some(r) = snap.records.get(rules::RECORD) {
        world.rules = Book::read(&r.value).unwrap_or_else(|_| {
            problems.push("The rules cannot be read: they were written by a later version, or are damaged. High availability starts machines as if there were none".into());
            Book::default()
        });
    }
    let name = |id: u64| snap.nodes.iter().find(|n| n.id == id).map_or_else(|| format!("node {id}"), |n| n.name.clone());
    let mut nodes = BTreeMap::new();
    for n in &snap.nodes {
        let r = news.get(&n.id).filter(|r| r.fresh);
        let closed = if n.maintenance { Some("it is in maintenance") } else if r.is_none() { Some("there is no recent news of it") } else { None };
        world.nodes.insert(n.id, Site { name: n.name.clone(), cpu: n.capacity.cpus, memory_mib: n.capacity.memory_mib, for_machines: None, closed: closed.map(Into::into) });
        nodes.insert(n.id, Node { cores: r.map_or(n.capacity.cpus as f64, |r| r.report.cores), memory_mib: r.map_or(n.capacity.memory_mib as f64, |r| r.report.memory_mib), used: r.and_then(|r| r.report.used), disk_ms: r.and_then(|r| r.report.disk_ms) });
    }
    // The record is there from when it begins to be emptied until it is back.
    let emptied = numbered::<serde_json::Value>(snap, "ha-maint-").map(|(n, _)| n).chain(snap.nodes.iter().filter(|n| n.maintenance).map(|n| n.id)).next();
    if let Some(n) = emptied {
        hold = Some(format!("{} is in maintenance. Nothing is advised until it is back, because what fits now may not be what fits then.", name(n)));
    }
    if !snap.quorum || !snap.consensus.saves {
        hold = Some("The cluster has no majority, so it is not known how the other nodes are.".into());
    }

    if let Some(l) = lost.first() {
        hold.get_or_insert_with(|| format!("{l} is no longer where it was, and no node says yet that it has it. Nothing is advised until it is known, or for two minutes."));
    }

    let guarded: BTreeMap<u32, Guarded> = numbered::<Guarded>(snap, "ha-vm-").filter_map(|(id, m)| match m {
        Some(m) => Some((id as u32, m)),
        None => {
            problems.push(format!("The record of the protected machine {id} cannot be read"));
            None
        }
    }).collect();
    let whose: BTreeMap<&str, u32> = guarded.iter().map(|(id, m)| (m.identity.as_str(), *id)).collect();
    // What each node guaranteed to its machines.
    let said: BTreeMap<(u64, String), (Promise, u64)> = numbered::<Listed>(snap, "ha-node-").filter_map(|(n, r)| Some((n, r?))).flat_map(|(n, r)| r.machines.into_iter().map(move |l| ((n, l.identity), (Promise { cpu: l.cpu_guaranteed, memory_mib: l.memory_guaranteed }, l.disks_memory)))).collect();
    let promise = |n: u64, identity: &str| said.get(&(n, identity.to_string())).copied().unwrap_or_default();
    let mut machines: Vec<Machine> = vec![];
    let mut twice = BTreeSet::new();
    // What an old report says of a machine that another node has now is over.
    for (n, r) in news.iter().filter(|(_, r)| r.fresh).chain(news.iter().filter(|(_, r)| !r.fresh)) {
        for (identity, l) in r.report.machines.iter().filter(|(_, l)| l.running) {
            // Two nodes say that they have it: it is on its way, or one of them has not said the last word.
            if machines.iter().any(|m| m.identity == *identity) {
                if r.fresh {
                    twice.insert(identity.clone());
                }
                continue;
            }
            let key = whose.get(identity.as_str()).map_or(Key::Other(*n, l.id), |id| Key::Protected(*id));
            if l.moving {
                busy.get_or_insert_with(|| format!("{} is being moved", l.name));
            }
            let mut fixed = l.moving.then(|| "it is being moved".to_string()).or((l.rests > 0 && !l.doubt).then(|| format!("it was moved less than a day ago, and it is left alone for {} more", rest(l.rests))));
            if let Key::Protected(id) = key {
                let g = &guarded[&id];
                if g.leaving || !g.armed || g.moving.is_some() || g.target != Some(*n) {
                    fixed = Some("its protection is changing at the moment".into());
                }
            }
            machines.push(Machine { key, id: l.id, identity: identity.clone(), name: l.name.clone(), node: *n, memory_mib: l.memory_mib, used: l.used, fixed, spared: None, checks: l.checks.clone() });
            let (promise, maps) = promise(*n, identity);
            world.machines.insert(key, Load { identity: identity.clone(), cpu: l.cpu, memory_mib: l.memory_mib, maps, node: Some(*n), moving: None, promise });
        }
    }
    for m in machines.iter_mut().filter(|m| twice.contains(&m.identity)) {
        m.fixed = Some("it is being moved".into());
        // What it leaves behind may already be what was wanted: to move another one now could undo it.
        hold.get_or_insert_with(|| format!("{} is being moved. Nothing else is advised until both nodes say where it is.", m.name));
    }
    // An old report counts too: who a node is changes only when somebody writes it.
    let nfs = |n: u64| news.get(&n).and_then(|r| r.report.nfs.as_ref());
    let twins = |a: u64, b: u64| a != b && nfs(a).is_some() && nfs(a) == nfs(b);
    for m in &mut machines {
        let from = m.node;
        // One whose disks travel with it can go.
        for (to, c) in m.checks.iter_mut().filter(|(to, c)| c.nfs && c.no.is_empty() && twins(from, **to)) {
            c.no = format!("its disks are in an NFS drive whose server cannot tell {} and {} apart, and each would take away the locks of the other", name(from), name(*to));
        }
    }
    for (i, a) in snap.nodes.iter().enumerate() {
        for b in snap.nodes[i + 1..].iter().filter(|b| twins(a.id, b.id)) {
            problems.push(format!("{} and {} are the same one for NFS servers. A machine with its disks in an NFS drive that both use is not advised to move between them until each has its own name there", a.name, b.name));
        }
    }
    let mut waiting = vec![];
    for (id, m) in guarded.iter().filter(|(_, m)| m.wanted == Wanted::Running && !m.gave_up && !m.leaving) {
        if let Entry::Vacant(e) = world.machines.entry(Key::Protected(*id)) {
            let (promise, maps) = said.iter().find(|((_, i), _)| *i == m.identity).map(|(_, p)| *p).unwrap_or_default();
            e.insert(Load { identity: m.identity.clone(), cpu: m.cpu, memory_mib: m.memory_mib, maps, node: None, moving: None, promise });
            // One that is starting, or whose node says nothing, is not waiting for anybody to make way.
            if m.armed && m.running.is_none() && m.claim.is_none() && m.target.is_none_or(|t| world.nodes.get(&t).is_none_or(|s| s.closed.is_some())) {
                waiting.push(Waiting { id: *id, name: m.name.clone() });
            }
        }
    }
    let mut can_start = BTreeMap::new();
    let mut before = vec![];
    for (n, l) in numbered::<Listed>(snap, "ha-node-") {
        let Some(l) = l else { continue };
        if l.knows < 2 && snap.nodes.iter().any(|x| x.id == n) {
            before.push(name(n));
        }
        if let Some(site) = world.nodes.get_mut(&n) {
            site.for_machines = l.for_machines.clone();
        }
        // A node only speaks of those that do not run there, and one that runs there can start there.
        can_start.extend(guarded.iter().filter(|(_, m)| m.target == Some(n) && m.running.is_some()).map(|(id, _)| ((*id, n), Ok(()))));
        can_start.extend(l.can_start.into_iter().map(|(id, a)| ((id, n), if a.yes { Ok(()) } else { Err(a.why) })));
    }
    if !before.is_empty() && !world.rules.rules.is_empty() {
        problems.push(format!("{}: the version of high availability there does not know the rules between machines. Until it is updated, a machine may be started where a rule says no", before.join(", ")));
    }
    // High availability comes first: while it does something, nothing else begins.
    for (id, m) in &guarded {
        let starts = m.wanted == Wanted::Running && !m.gave_up && m.running.is_none() && (m.claim.is_some() || m.target.is_some_and(|t| world.nodes.get(&t).is_some_and(|s| s.closed.is_none())));
        if m.moving.is_some() || starts || m.wish.as_ref().is_some_and(|w| w.is_pending()) {
            busy.get_or_insert_with(|| format!("High availability is starting or moving {}", if m.name.is_empty() { format!("machine {id}") } else { m.name.clone() }));
        }
    }
    let pauses = news.iter().map(|(n, r)| (*n, r.report.pauses.clone())).collect();
    let picture = Picture { nodes, machines, waiting, world, can_start, settings: Settings::default(), limit, dismissed, pauses };
    Gathered { picture, hold, busy, problems }
}

pub fn rest(seconds: u64) -> String {
    let hours = seconds.div_ceil(3600);
    if hours == 1 { "one hour".into() } else { format!("{hours} hours") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::judge;
    use crate::model::Used;
    use oxhive_ha::shared::{Capacity, NodeView, Record};
    use serde_json::json;

    /// With two nodes, the one where a machine runs is the only other place that it has once it is moved.
    #[test]
    fn a_protected_machine_could_go_back_to_where_it_runs() {
        let node = |id: u64| NodeView { id, name: format!("n{id}"), capacity: Capacity { cpus: 8, memory_mib: 16384 }, maintenance: false, voter: true };
        let guarded = |id: u32| Guarded { identity: format!("i{id}"), name: format!("m{id}"), cpu: 1, memory_mib: 1024, target: Some(1), armed: true, running: Some(5), ..Default::default() };
        let mut records = BTreeMap::new();
        let mut put = |k: String, v: serde_json::Value| drop(records.insert(k, Record { value: v.to_string(), version: 1 }));
        (7..9).for_each(|id| put(format!("ha-vm-{id}"), serde_json::to_value(guarded(id)).unwrap()));
        put("ha-node-1".into(), json!({ "machines": [], "can_start": {}, "knows": 3 }));
        put("ha-node-2".into(), json!({ "machines": [], "can_start": { "7": { "yes": true, "why": "" }, "8": { "yes": true, "why": "" } }, "knows": 3 }));
        put(rules::RECORD.into(), json!({ "rules": [{ "id": "r", "name": "r", "kind": "apart", "must": false, "machines": { "i7": "m7", "i8": "m8" }, "nodes": [] }] }));
        let snap = Snapshot { id: 1, quorum: true, consensus: oxhive_ha::shared::Consensus { saves: true }, third: None, memory: Default::default(), applied: 9, nodes: vec![node(1), node(2)], leases: vec![], records };
        let used = Some(Used { cpu: [0.5; 2], memory: [900.0; 2] });
        let report = |machines| Report { cores: 8.0, memory_mib: 16384.0, used: Some(Used { cpu: [1.0; 2], memory: [2000.0; 2] }), machines, ..Default::default() };
        let one = |id: u32| (format!("i{id}"), crate::model::Machine { id, name: format!("m{id}"), cpu: 1, memory_mib: 1024, running: true, used, ..Default::default() });
        let (a, b) = (report([one(7), one(8)].into()), report(BTreeMap::new()));
        let news = BTreeMap::from([(1, News { report: &a, fresh: true }), (2, News { report: &b, fresh: true })]);
        let g = gather(&snap, &news, &[], 80.0, BTreeSet::new());
        let v = judge(&g.picture, 5);
        assert_eq!((g.hold, v.proposals.len()), (None, 1), "{:?}", v.stuck);
    }
}
