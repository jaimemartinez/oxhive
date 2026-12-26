//! Where machines fit, with the engine of `oxhive-placement`, and the plan to empty a node.

use crate::model::{Answer, Settings};
use oxhive_placement as engine;
use oxhive_placement::promise::{self, Promise, Room};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The cluster as the engine needs it.
#[derive(Clone, Debug, Default)]
pub struct World {
    pub nodes: BTreeMap<u64, Site>,
    /// Those that run, or are about to, and where.
    pub machines: BTreeMap<Key, Load>,
}

/// Protected machines have the same number everywhere. The others only mean something on their node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Protected(u32),
    Other(u64, u32),
}

#[derive(Clone, Debug, Default)]
pub struct Site {
    pub name: String,
    pub cpu: u64,
    pub memory_mib: u64,
    /// Why it cannot receive machines now, if it cannot.
    pub closed: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Load {
    pub cpu: u64,
    pub memory_mib: u64,
    /// Of the maps of its disks: see `promise::map`.
    pub maps: u64,
    pub node: Option<u64>,
    pub promise: Promise,
}

impl World {
    /// Node for `key` among those `allowed` accepts, or why there is none. One where what the machines were
    /// guaranteed is kept goes first, but being off is worse than not having it.
    pub fn place(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        let passed = std::cell::Cell::new(false);
        let keeps = |n| {
            allowed(n)?;
            if self.keeps(key, n) { Ok(()) } else { passed.set(true); Err(String::new()) }
        };
        let found = self.place_among(key, s, &keeps);
        if found.is_err() && passed.get() { self.place_among(key, s, allowed) } else { found }
    }

    /// Whether `node` could keep what it has promised, and this too, and whether it has memory for all of them with what their QEMU
    /// takes. Without that it is only the last choice: `place_among` counts what they were assigned.
    fn keeps(&self, key: Key, node: u64) -> bool {
        let (Some(site), Some(new)) = (self.nodes.get(&node), self.machines.get(&key)) else { return true };
        let load = |m: &Load| promise::Load { memory_mib: promise::taken(m.memory_mib, m.maps), besides: 0, promise: m.promise };
        let others: Vec<_> = self.machines.iter().filter(|(k, m)| **k != key && m.node == Some(node)).map(|(_, m)| load(m)).collect();
        let all = others.iter().fold(load(new).memory_mib, |a, l| a.saturating_add(l.memory_mib));
        all <= site.memory_mib && Room::of(site.cpu, site.memory_mib).check(&others, &load(new)).is_empty()
    }

    fn place_among(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        let mut why = vec![];
        let mut nodes = vec![];
        for (id, n) in &self.nodes {
            let closed = match &n.closed {
                Some(c) => Err(c.clone()),
                None if n.cpu == 0 || n.memory_mib == 0 => Err("its capacity is not known".into()),
                None => allowed(*id),
            };
            if let Err(e) = &closed {
                why.push(format!("{}: {e}", n.name));
            }
            nodes.push(engine::model::Node {
                id: id.to_string(),
                domain: None,
                cpu: clamp(n.cpu.saturating_mul(s.cpu_overcommit)).max(1),
                memory_mib: clamp(n.memory_mib).max(1),
                storage_gib: BTreeMap::new(),
                reserved: Default::default(),
                online: true,
                maintenance: closed.is_err(),
            });
        }
        // The engine wants numbers: positions will do.
        let vms = self.machines.iter().enumerate().map(|(i, (_, m))| engine::model::Vm {
            id: i as u32,
            cpu: clamp(m.cpu),
            memory_mib: clamp(m.memory_mib),
            disk_gib: 0,
            priority: 0,
            node: m.node.filter(|n| self.nodes.contains_key(n)).map(|n| n.to_string()),
            replicas_on: vec![],
            intent: Default::default(),
        });
        let mut vms: Vec<_> = vms.collect();
        let me = self.machines.keys().position(|k| *k == key).ok_or("the machine is not known")?;
        vms[me].node = None;
        let request = engine::PlaceRequest { cluster: engine::model::Cluster { nodes, vms }, vms: Some(vec![me as u32]) };
        let reply = engine::place(request).map_err(|e| e.to_string())?;
        let d = reply.decisions.into_iter().next().ok_or("the placement engine gave no answer")?;
        if let Some(n) = d.node.filter(|_| d.placed).and_then(|n| n.parse().ok()) {
            return Ok(n);
        }
        for x in &d.discarded {
            let id: u64 = x.node.parse().unwrap_or_default();
            let reasons: Vec<&str> =
                x.reasons.iter().filter(|r| r.what != engine::reason::Reason::Maintenance).map(|r| r.text.as_str()).collect();
            let site = &self.nodes[&id];
            if !why.iter().any(|w| w.starts_with(&format!("{}: ", site.name))) {
                why.push(format!("{}: {}", site.name, reasons.join(" and ")));
            }
        }
        Err(if why.is_empty() { "there are no other nodes".into() } else { why.join("; ") })
    }

    pub fn put(&mut self, key: Key, node: u64) {
        if let Some(m) = self.machines.get_mut(&key) {
            m.node = Some(node);
        }
    }

    pub fn name(&self, node: u64) -> String {
        self.nodes.get(&node).map_or_else(|| format!("node {node}"), |n| n.name.clone())
    }
}

fn clamp(v: u64) -> u64 {
    v.min(engine::model::MAX_AMOUNT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Without stopping it.
    Live,
    /// Shut down here and started there.
    Restart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub id: u32,
    pub protected: bool,
    pub to: u64,
    pub how: How,
    pub text: String,
    /// Why it has to be stopped.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// What would happen, or why it is refused. Nothing has been touched yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub node: u64,
    pub accepted: bool,
    /// In order, one at a time.
    pub steps: Vec<Step>,
    /// What cannot be moved, and why. It cannot be overridden.
    pub blockers: Vec<String>,
    /// Refused unless a person accepts them.
    pub risks: Vec<String>,
    pub warnings: Vec<String>,
    /// Asked for again when starting: if it is no longer the same, the plan has changed.
    pub id: String,
    pub summary: String,
}

pub struct Mover {
    pub key: Key,
    pub id: u32,
    pub name: String,
    /// Whether it can be moved without stopping it, to each node.
    pub live: BTreeMap<u64, Answer>,
    /// Whether it could be started there, for protected machines.
    pub start: BTreeMap<u64, Answer>,
}

/// Largest first, because the small ones are easier to fit in what is left.
pub fn drain(mut world: World, node: u64, mut movers: Vec<Mover>, s: &Settings) -> Plan {
    let here = world.name(node);
    // Not a place to look at, nor to explain.
    world.nodes.remove(&node);
    let size = |w: &World, k: &Key| w.machines.get(k).map_or((0, 0), |m| (m.memory_mib, m.cpu));
    movers.sort_by_key(|m| (std::cmp::Reverse(size(&world, &m.key)), m.key));
    let mut plan = Plan { node, ..Default::default() };
    let no = |a: Option<&Answer>| match a {
        Some(a) if a.yes => None,
        Some(a) => Some(a.why.clone()),
        None => Some("it has not answered yet".into()),
    };
    for m in &movers {
        let live = |n| no(m.live.get(&n)).map_or(Ok(()), |w| Err(format!("it cannot be moved running: {w}")));
        let any = |n| match (no(m.live.get(&n)), no(m.start.get(&n))) {
            (None, _) | (_, None) => Ok(()),
            (Some(a), Some(b)) => Err(format!("it cannot be moved running ({a}) nor started there ({b})")),
        };
        let protected = matches!(m.key, Key::Protected(_));
        let first = world.place(m.key, s, &live).map(|n| (n, How::Live, String::new()));
        let choice = if protected { first.or_else(|e| world.place(m.key, s, &any).map(|n| (n, How::Restart, e))) } else { first };
        match choice {
            Ok((to, how, why)) => {
                world.put(m.key, to);
                let there = world.name(to);
                let text = match how {
                    How::Live => format!("move {} ({}) to {there} without stopping it", m.name, m.id),
                    How::Restart => format!("shut down {} ({}) and start it on {there}", m.name, m.id),
                };
                plan.steps.push(Step { id: m.id, protected, to, how, text, why });
            }
            Err(why) => plan.blockers.push(format!("{} ({}) cannot leave {here}: {why}", m.name, m.id)),
        }
    }
    plan
}

/// Machines that would have nowhere to start if one more node failed.
pub fn exposed(world: &World, protected: &[u32], s: &Settings, can: &dyn Fn(u32, u64) -> Result<(), String>) -> Vec<(u32, u64)> {
    let mut out = vec![];
    for (failed, _) in world.nodes.iter().filter(|(_, n)| n.closed.is_none()) {
        let mut w = world.clone();
        w.nodes.get_mut(failed).unwrap().closed = Some("it is the one that fails".into());
        let hit: BTreeSet<u32> =
            protected.iter().copied().filter(|id| w.machines.get(&Key::Protected(*id)).is_some_and(|m| m.node == Some(*failed))).collect();
        for id in hit {
            match w.place(Key::Protected(id), s, &|n| can(id, n)) {
                Ok(n) => w.put(Key::Protected(id), n),
                Err(_) => out.push((id, *failed)),
            }
        }
    }
    out
}

/// Not cryptographic: it only tells two plans apart.
pub fn fingerprint(parts: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(parts).unwrap_or_default();
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let site = |n: &str| Site { name: n.into(), cpu: 4, memory_mib: 100, closed: None };
        let load = |m, n| Load { cpu: 1, memory_mib: m, maps: 0, node: Some(n), promise: Promise::default() };
        World {
            nodes: [(1, site("a")), (2, site("b")), (3, site("c"))].into(),
            machines: [(Key::Protected(1), load(60, 1)), (Key::Protected(2), load(50, 1)), (Key::Other(2, 1), load(45, 2))].into(),
        }
    }

    fn mover(id: u32, live: &[(u64, bool)], start: &[(u64, bool)]) -> Mover {
        let answers = |l: &[(u64, bool)]| l.iter().map(|(n, y)| (*n, if *y { Answer::yes() } else { Answer::no("no disk") })).collect();
        Mover { key: Key::Protected(id), id, name: format!("m{id}"), live: answers(live), start: answers(start) }
    }

    #[test]
    fn counts_the_others_and_says_why_not() {
        let (w, s) = (world(), Settings::default());
        // 55 free on b, 100 on c.
        assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == 1 { Err("no".into()) } else { Ok(()) }), Ok(3));
        let e = w.place(Key::Protected(1), &s, &|n| if n == 2 { Ok(()) } else { Err("its disk is not there".into()) }).unwrap_err();
        assert_eq!(e, "a: its disk is not there; c: its disk is not there; b: 5 MiB of memory short");
    }

    #[test]
    fn a_guarantee_chooses_the_node_but_keeps_nothing_off() {
        let (mut w, s) = (world(), Settings::default());
        w.nodes.values_mut().for_each(|n| n.memory_mib = 1000);
        let but = |n| if n == 1 { Err("no".to_string()) } else { Ok(()) };
        // 360 can be promised on each.
        let promised = |cpu| Promise { cpu, memory_mib: 0 };
        let free = w.place(Key::Protected(1), &s, &but).unwrap();
        for (other, chosen) in [(2, 3), (3, 2)] {
            let mut w = w.clone();
            w.machines.get_mut(&Key::Protected(1)).unwrap().promise = promised(200);
            w.machines.insert(Key::Other(other, 9), Load { cpu: 1, memory_mib: 1, maps: 0, node: Some(other), promise: promised(161) });
            assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(chosen));
            // With nowhere to keep it, the same node as without it.
            w.machines.insert(Key::Other(chosen, 9), Load { cpu: 1, memory_mib: 1, maps: 0, node: Some(chosen), promise: promised(161) });
            assert!(w.place(Key::Protected(1), &s, &but).is_ok());
        }
        w.machines.get_mut(&Key::Protected(1)).unwrap().promise = promised(10_000);
        assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(free));
        // Memory: 744 can be promised, and one that asks for nothing does not take what another one was promised.
        w.machines.insert(Key::Other(free, 9), Load { cpu: 1, memory_mib: 690, maps: 0, node: Some(free), promise: Promise { cpu: 0, memory_mib: 5 } });
        w.machines.get_mut(&Key::Protected(1)).unwrap().promise = Promise::default();
        assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(5 - free));
        assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == free { Ok(()) } else { Err(String::new()) }), Ok(free));
        // And the reasons are the ones of always.
        let e = world().place(Key::Protected(1), &s, &|n| if n == 2 { Ok(()) } else { Err("its disk is not there".into()) }).unwrap_err();
        assert_eq!(e, "a: its disk is not there; c: its disk is not there; b: 5 MiB of memory short");
    }

    /// Two of 4 GiB in a node of 8: there is no memory for what their QEMU takes.
    #[test]
    fn one_with_memory_for_what_qemu_takes_goes_first_but_keeps_nothing_off() {
        let (mut w, s) = (world(), Settings::default());
        w.machines.retain(|k, _| *k == Key::Protected(1));
        w.machines.get_mut(&Key::Protected(1)).unwrap().memory_mib = 4096;
        for (tight, roomy) in [(2, 3), (3, 2)] {
            let mut w = w.clone();
            for (n, mib) in [(tight, 8192), (roomy, 8192 + 512)] {
                w.nodes.get_mut(&n).unwrap().memory_mib = mib;
                w.machines.insert(Key::Other(n, 9), Load { cpu: 1, memory_mib: 4096, maps: 0, node: Some(n), promise: Promise::default() });
            }
            assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == 1 { Err("no".into()) } else { Ok(()) }), Ok(roomy));
            assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == tight { Ok(()) } else { Err("no".into()) }), Ok(tight));
        }
    }

    #[test]
    fn drains_in_order_or_explains() {
        let s = Settings::default();
        let yes = [(2, true), (3, true)];
        let p = drain(world(), 1, vec![mover(2, &yes, &[]), mover(1, &yes, &[])], &s);
        assert!(p.blockers.is_empty(), "{:?}", p.blockers);
        assert_eq!(p.steps.iter().map(|x| (x.id, x.to, x.how)).collect::<Vec<_>>(), [(1, 3, How::Live), (2, 2, How::Live)]);
        // The second one can only be restarted, and only where the first one leaves no room.
        let p = drain(world(), 1, vec![mover(1, &yes, &[]), mover(2, &[], &[(3, true)])], &s);
        assert_eq!(p.steps.len(), 1);
        assert_eq!(
            p.blockers,
            ["m2 (2) cannot leave a: b: it cannot be moved running (it has not answered yet) nor started there (it has not answered yet); c: 10 MiB of memory short"]
        );
    }

    #[test]
    fn says_what_one_more_failure_would_break() {
        let (w, s) = (world(), Settings::default());
        assert_eq!(exposed(&w, &[1, 2], &s, &|_, _| Ok(())), []);
        assert_eq!(exposed(&w, &[1, 2], &s, &|_, n| if n == 3 { Ok(()) } else { Err(String::new()) }), [(2, 1)]);
    }
}
