//! Where machines fit, with the engine of `oxhive-placement`, and the plan to empty a node.

use crate::model::{Answer, Settings};
use oxhive_placement as engine;
use oxhive_placement::promise::{self, Memory, Promise, Room, size};
use oxhive_placement::rules::{Book, Kind, Rule};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The cluster as the engine needs it.
#[derive(Clone, Debug, Default)]
pub struct World {
    pub nodes: BTreeMap<u64, Site>,
    /// Those that run, or are about to, and where.
    pub machines: BTreeMap<Key, Load>,
    pub rules: Book,
    /// Where one would be translated, because the processor of the node is another.
    pub slow: BTreeSet<(Key, u64)>,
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
    /// What of it is for its machines, if it says so.
    pub for_machines: Option<Memory>,
    /// Why it cannot receive machines now, if it cannot.
    pub closed: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Load {
    /// The rules name it by this.
    pub identity: String,
    pub cpu: u64,
    pub memory_mib: u64,
    /// Of the maps of its disks: see `promise::map`.
    pub maps: u64,
    pub node: Option<u64>,
    pub promise: Promise,
    /// Where it is going: until it is known, it may be on either.
    pub moving: Option<u64>,
}

impl Load {
    /// The memory that it takes from its node, with what its QEMU takes. Whoever adds up what a node has adds this.
    pub fn whole(&self) -> u64 {
        promise::taken(self.memory_mib, self.maps)
    }
}

impl World {
    /// Whether what machines take together, each with `Load::whole`, is no more than what `node` has for them. High availability
    /// prefers a node where it is so, and the balance advises no other.
    pub fn holds(&self, node: u64, taken: u64) -> bool {
        self.nodes.get(&node).is_none_or(|n| taken <= n.for_machines.as_ref().map_or(n.memory_mib, |m| m.mib))
    }

    /// Where each machine counts for the rules. One whose node receives nothing, because it is gone or being
    /// emptied, is still to be placed: it is no obstacle, and whoever comes later looks at it.
    fn at(&self, identity: &str) -> Option<u64> {
        let on = self.machines.values().find(|m| m.identity == identity)?.node?;
        self.nodes.get(&on).is_some_and(|n| n.closed.is_none()).then_some(on)
    }

    /// The rules that `key` on `node` would go against.
    pub fn against(&self, key: Key, node: u64) -> Vec<&Rule> {
        let Some(m) = self.machines.get(&key) else { return vec![] };
        let soon = |i: &str| self.machines.values().find(|m| m.identity == i).and_then(|m| m.moving);
        let clash = |r: &&Rule| r.against(&m.identity, node, &|i| self.at(i)) || r.kind == Kind::Apart && r.against(&m.identity, node, &soon);
        self.rules.rules.iter().filter(clash).collect()
    }

    /// Why it may not be there, although that leaves it off.
    pub fn forbids(&self, key: Key, node: u64) -> Result<(), String> {
        let rule = self.against(key, node).into_iter().find(|r| r.must && r.kind != Kind::Together);
        rule.map_or(Ok(()), |r| Err(format!("the rule “{}” does not allow it", r.name)))
    }

    /// Whether those that go together with it, and are still to be placed, would not fit there too.
    fn cramped(&self, key: Key, node: u64, s: &Settings) -> bool {
        let Some(m) = self.machines.get(&key) else { return false };
        let company = self.rules.company(&m.identity, true);
        if company.len() < 2 {
            return false;
        }
        let (mut cpu, mut memory) = (0u64, 0u64);
        for o in self.machines.values().filter(|o| o.node == Some(node) || company.contains(&o.identity[..]) && self.at(&o.identity).is_none()) {
            (cpu, memory) = (cpu.saturating_add(o.cpu), memory.saturating_add(o.whole()));
        }
        !self.holds(node, memory) || self.nodes.get(&node).is_none_or(|n| cpu > n.cpu.saturating_mul(s.cpu_overcommit))
    }

    /// Node for `key` among those `allowed` accepts, or why there is none. What must be is met or there is
    /// none, except being together, which is never worth a machine that is off. Then, the one that goes
    /// against the fewest rules. One where what the machines were guaranteed is kept goes before
    /// the rest, but being off is worse than not having it. So is it than being translated, which is only for when nobody else can.
    pub fn place(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        let slow = |n| self.slow.contains(&(key, n));
        if self.nodes.keys().any(|n| slow(*n))
            && let Ok(n) = self.place_as_promised(key, s, &|n| if slow(n) { Err(String::new()) } else { allowed(n) })
        {
            return Ok(n);
        }
        self.place_as_promised(key, s, allowed)
    }

    fn place_as_promised(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        let passed = std::cell::Cell::new(false);
        let keeps = |n| {
            allowed(n)?;
            if self.keeps(key, n) { Ok(()) } else { passed.set(true); Err(String::new()) }
        };
        let found = self.place_by_rules(key, s, &keeps);
        if found.is_err() && passed.get() { self.place_by_rules(key, s, allowed) } else { found }
    }

    /// Whether `node` could keep what it has promised, and this too.
    fn keeps(&self, key: Key, node: u64) -> bool {
        let (Some(site), Some(new)) = (self.nodes.get(&node), self.machines.get(&key)) else { return true };
        let load = |m: &Load| promise::Load { memory_mib: m.whole(), besides: 0, promise: m.promise };
        let others: Vec<_> = self.machines.iter().filter(|(k, m)| **k != key && m.node == Some(node)).map(|(_, m)| load(m)).collect();
        let mut room = Room::of(site.cpu, site.memory_mib, 0, None);
        if let Some(m) = &site.for_machines {
            room.memory_mib = m.mib;
        }
        room.check(&others, &load(new)).is_empty()
    }

    fn place_by_rules(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        if self.rules.rules.is_empty() {
            return self.fit(key, s, allowed);
        }
        // What a node keeps for itself is worth more than what is only preferred, and than being together: without memory
        // for what their QEMU take, the kernel may end one that has nothing to do with the rule.
        let cost = |n: u64| {
            let (must, rest): (Vec<_>, Vec<_>) = self.against(key, n).into_iter().partition(|r| r.must);
            let together = must.iter().filter(|r| r.kind == Kind::Together).count();
            (must.len() - together + usize::from(self.cramped(key, n, s)), usize::from(!self.roomy(key, n)), together, rest.len())
        };
        let costs: BTreeMap<u64, (usize, usize, usize, usize)> = self.nodes.keys().map(|n| (*n, cost(*n))).collect();
        let may = |n: u64| allowed(n).and_then(|()| self.forbids(key, n));
        // The engine says how it fits; which of them is better for the rules is tried from the best.
        for most in costs.values().collect::<BTreeSet<_>>() {
            if let Ok(n) = self.fit(key, s, &|n| if costs[&n] <= *most { may(n) } else { Err(String::new()) }) {
                return Ok(n);
            }
        }
        self.fit(key, s, &may)
    }

    /// Whether it would fit on that node with what is there, and why not. The rules are not looked at.
    pub fn fits(&self, key: Key, node: u64, s: &Settings) -> Result<(), String> {
        let mut w = self.clone();
        w.nodes.retain(|n, _| *n == node);
        w.fit(key, s, &|_| Ok(())).map(drop).map_err(|e| e.strip_prefix(&format!("{}: ", self.name(node))).map(Into::into).unwrap_or(e))
    }

    /// What to tell of a machine that goes to a node against some rule, or nothing.
    pub fn regrets(&self, key: Key, node: u64) -> String {
        let names: Vec<_> = self.against(key, node).iter().map(|r| format!("“{}”", r.name)).collect();
        let rules = match names.len() {
            0 => None,
            1 => Some(format!("the rule {} is not met there", names[0])),
            _ => Some(format!("the rules {} are not met there", names.join(", "))),
        };
        let slow = self.slow.contains(&(key, node)).then(|| "its processor is of another kind, so it is many times slower there".to_string());
        rules.into_iter().chain(slow).collect::<Vec<_>>().join(", and ")
    }

    /// One with memory for all of them, with what their QEMU take, and without touching what it keeps for itself, goes first.
    /// But being off is worse: `place_among` only counts what they were assigned.
    fn fit(&self, key: Key, s: &Settings, allowed: &dyn Fn(u64) -> Result<(), String>) -> Result<u64, String> {
        let passed = std::cell::Cell::new(false);
        let found = self.place_among(key, s, &|n| {
            allowed(n)?;
            if self.roomy(key, n) { Ok(()) } else { passed.set(true); Err(String::new()) }
        });
        if found.is_err() && passed.get() { self.place_among(key, s, allowed) } else { found }
    }

    /// What the machines of `node` have together, without `but`.
    fn taken(&self, node: u64, but: Option<Key>) -> u64 {
        self.machines.iter().filter(|(k, m)| Some(**k) != but && m.node == Some(node)).fold(0, |a, (_, m)| a.saturating_add(m.whole()))
    }

    /// Whether it goes there without touching what the node keeps for itself.
    fn roomy(&self, key: Key, node: u64) -> bool {
        self.machines.get(&key).is_none_or(|new| self.holds(node, self.taken(node, Some(key)).saturating_add(new.whole())))
    }

    /// What is said of a node with more machines than it has memory for.
    pub fn beyond(&self, node: u64) -> Option<String> {
        let (name, room) = self.nodes.get(&node).and_then(|n| Some((&n.name, n.for_machines.as_ref()?)))?;
        let taken = self.taken(node, None);
        (!self.holds(node, taken)).then(|| format!("the machines of {name} have {} together, and it has {} for them. {}", size(taken), size(room.mib), room.rest))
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
            (m.node, m.moving) = (Some(node), None);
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

/// A machine that is shut down.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stops {
    pub id: u32,
    pub name: String,
}

/// A machine of which something is not known yet. It is asked again. Until it is known, or a person says what to do
/// with it, nothing begins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Doubt {
    pub id: u32,
    pub name: String,
    pub text: String,
    /// Where it could start if a person decides to shut it down.
    pub start_on: Option<String>,
}

/// What would happen, or why it is refused. Nothing has been touched yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub node: u64,
    pub accepted: bool,
    /// Those that are shut down. Refused unless a person accepts it apart.
    pub stops: Vec<Stops>,
    /// In order, one at a time.
    pub steps: Vec<Step>,
    pub undecided: Vec<Doubt>,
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
    /// A person accepted that it is shut down, also if it is not known whether it could be moved.
    pub stop: bool,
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
        // RULE: what is not known is never a no, or a slow answer would shut a machine down.
        let unknown = |a: Option<&Answer>| a.is_none_or(|a| a.late);
        let perhaps = |answers: &BTreeMap<u64, Answer>, w: &World| {
            let to = w.place(m.key, s, &|n| if unknown(answers.get(&n)) { Ok(()) } else { Err(String::new()) }).ok()?;
            let why = w.nodes.iter().filter(|(n, x)| x.closed.is_none() && unknown(answers.get(n)));
            let why = why.map(|(n, x)| format!("{}: {}", x.name, no(answers.get(n)).unwrap_or_default()));
            Some((to, why.collect::<Vec<_>>().join("; ")))
        };
        let protected = matches!(m.key, Key::Protected(_));
        let first = world.place(m.key, s, &live).map(|n| (n, How::Live, String::new()));
        let doubt = if first.is_ok() {
            None
        } else if let Some((to, why)) = perhaps(&m.live, &world).filter(|_| !(m.stop && protected)) {
            Some((to, format!("whether {} ({}) can be moved without stopping it ({why})", m.name, m.id)))
        } else if protected && world.place(m.key, s, &any).is_err() {
            perhaps(&m.start, &world).map(|(to, why)| (to, format!("whether {} ({}) could start on another node ({why})", m.name, m.id)))
        } else {
            None
        };
        if let Some((to, text)) = doubt {
            let start = |n| no(m.start.get(&n)).map_or(Ok(()), Err);
            let start_on = protected.then(|| world.place(m.key, s, &start).ok()).flatten().map(|n| world.name(n));
            plan.undecided.push(Doubt { id: m.id, name: m.name.clone(), text, start_on });
            // Its room is kept for it.
            world.put(m.key, to);
            continue;
        }
        let choice = if protected { first.or_else(|e| world.place(m.key, s, &any).map(|n| (n, How::Restart, e))) } else { first };
        match choice {
            Ok((to, how, why)) => {
                let regrets = world.regrets(m.key, to);
                if !regrets.is_empty() {
                    plan.warnings.push(format!("{} ({}) would go to {}: {regrets}", m.name, m.id, world.name(to)));
                }
                world.put(m.key, to);
                let there = world.name(to);
                let text = match how {
                    How::Live => format!("move {} ({}) to {there} without stopping it", m.name, m.id),
                    How::Restart => {
                        plan.stops.push(Stops { id: m.id, name: m.name.clone() });
                        format!("shut down {} ({}) and start it on {there}", m.name, m.id)
                    }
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
        let site = |n: &str| Site { name: n.into(), cpu: 4, memory_mib: 100, for_machines: None, closed: None };
        let load = |i: &str, m, n| Load { identity: i.into(), cpu: 1, memory_mib: m, maps: 0, node: Some(n), moving: None, promise: Promise::default() };
        World {
            rules: Default::default(),
            slow: Default::default(),
            nodes: [(1, site("a")), (2, site("b")), (3, site("c"))].into(),
            machines: [(Key::Protected(1), load("p1", 60, 1)), (Key::Protected(2), load("p2", 50, 1)), (Key::Other(2, 1), load("o1", 45, 2))].into(),
        }
    }

    fn mover(id: u32, live: &[(u64, bool)], start: &[(u64, bool)]) -> Mover {
        let answers = |l: &[(u64, bool)]| l.iter().map(|(n, y)| (*n, if *y { Answer::yes() } else { Answer::no("no disk") })).collect();
        Mover { key: Key::Protected(id), id, name: format!("m{id}"), live: answers(live), start: answers(start), stop: false }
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
    fn it_is_translated_only_if_nobody_else_can() {
        let (mut w, s, key) = (world(), Settings::default(), Key::Protected(1));
        w.nodes.values_mut().for_each(|n| n.memory_mib = 1000);
        let but = |no: u64| move |n| if n == 1 || n == no { Err("no".to_string()) } else { Ok(()) };
        for (slow, other) in [(2, 3), (3, 2)] {
            w.slow = [(key, slow)].into();
            assert_eq!((w.place(key, &s, &but(0)), w.place(key, &s, &but(other))), (Ok(other), Ok(slow)));
            assert!(w.regrets(key, slow).contains("many times slower") && w.regrets(key, other).is_empty());
        }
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
            w.machines.insert(Key::Other(other, 9), Load { identity: "other".into(), cpu: 1, memory_mib: 1, maps: 0, node: Some(other), moving: None, promise: promised(161) });
            assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(chosen));
            // With nowhere to keep it, the same node as without it.
            w.machines.insert(Key::Other(chosen, 9), Load { identity: "chosen".into(), cpu: 1, memory_mib: 1, maps: 0, node: Some(chosen), moving: None, promise: promised(161) });
            assert!(w.place(Key::Protected(1), &s, &but).is_ok());
        }
        w.machines.get_mut(&Key::Protected(1)).unwrap().promise = promised(10_000);
        assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(free));
        // Memory: 744 can be promised, and one that asks for nothing does not take what another one was promised.
        w.machines.insert(Key::Other(free, 9), Load { identity: "free".into(), cpu: 1, memory_mib: 690, maps: 0, node: Some(free), moving: None, promise: Promise { cpu: 0, memory_mib: 5 } });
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
                w.machines.insert(Key::Other(n, 9), Load { identity: String::new(), cpu: 1, memory_mib: 4096, maps: 0, node: Some(n), moving: None, promise: Promise::default() });
            }
            assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == 1 { Err("no".into()) } else { Ok(()) }), Ok(roomy));
            assert_eq!(w.place(Key::Protected(1), &s, &|n| if n == tight { Ok(()) } else { Err("no".into()) }), Ok(tight));
        }
    }

    #[test]
    fn what_a_node_keeps_for_itself_is_the_last_to_be_used() {
        let (mut w, s) = (world(), Settings::default());
        let but = |n| if n == 1 { Err("no".to_string()) } else { Ok(()) };
        // 45 of 100 are taken on b and none on c, besides what each QEMU takes.
        let q = promise::taken(0, 0);
        let of = |mib| Some(Memory { mib, rest: "The rest is for the node itself".into() });
        w.machines.insert(Key::Protected(1), Load { identity: String::new(), cpu: 1, memory_mib: 50, maps: 0, node: Some(1), moving: None, promise: Promise::default() });
        for (b, c, chosen) in [(95, 40, 2), (40, 95, 3), (94, 50, 3)] {
            (w.nodes.get_mut(&2).unwrap().for_machines, w.nodes.get_mut(&3).unwrap().for_machines) = (of(b + 2 * q), of(c + q));
            assert_eq!(w.place(Key::Protected(1), &s, &but), Ok(chosen), "{b} {c}");
        }
        // Being off is worse. It is said.
        for n in [2, 3] {
            w.nodes.get_mut(&n).unwrap().for_machines = of(49);
        }
        let to = w.place(Key::Protected(1), &s, &but).unwrap();
        assert_eq!(w.beyond(to), None);
        w.put(Key::Protected(1), to);
        let said = w.beyond(to).unwrap();
        assert!(said.ends_with("and it has 49 MiB for them. The rest is for the node itself"), "{said}");
        assert_eq!(world().beyond(1), None, "a node of before does not say it");
        // What there is not is never used.
        w.machines.get_mut(&Key::Protected(1)).unwrap().memory_mib = 101;
        assert!(w.place(Key::Protected(1), &s, &but).unwrap_err().contains("c: 1 MiB of memory short"));
    }

    #[test]
    fn what_must_be_goes_before_the_memory_of_the_node_and_what_is_preferred_after() {
        let s = Settings::default();
        let place = |must, b, c| {
            let mut w = world();
            w.machines.remove(&Key::Other(2, 1));
            w.rules.rules = vec![rule(Kind::Only, must, &["p1"], &[2])];
            let of = |mib| Some(Memory { mib: mib + promise::taken(0, 0), rest: String::new() });
            (w.nodes.get_mut(&2).unwrap().for_machines, w.nodes.get_mut(&3).unwrap().for_machines) = (of(b), of(c));
            w.place(Key::Protected(1), &s, &|n| if n == 1 { Err("no".into()) } else { Ok(()) })
        };
        assert_eq!([place(true, 90, 90), place(false, 90, 90)], [Ok(2), Ok(2)]);
        assert_eq!([place(true, 59, 90), place(false, 59, 90)], [Ok(2), Ok(3)]);
        assert_eq!([place(true, 59, 59), place(false, 59, 59)], [Ok(2), Ok(2)]);
    }

    #[test]
    fn drains_in_order_or_explains() {
        let s = Settings::default();
        let yes = [(2, true), (3, true)];
        let p = drain(world(), 1, vec![mover(2, &yes, &[]), mover(1, &yes, &[])], &s);
        assert!(p.blockers.is_empty(), "{:?}", p.blockers);
        assert_eq!(p.steps.iter().map(|x| (x.id, x.to, x.how)).collect::<Vec<_>>(), [(1, 3, How::Live), (2, 2, How::Live)]);
        // The second one can only be restarted, and only where the first one leaves no room.
        let p = drain(world(), 1, vec![mover(1, &yes, &[]), mover(2, &[(2, false), (3, false)], &[(2, false), (3, true)])], &s);
        assert_eq!(p.steps.len(), 1);
        assert_eq!(
            p.blockers,
            ["m2 (2) cannot leave a: b: it cannot be moved running (no disk) nor started there (no disk); c: 10 MiB of memory short"]
        );
    }

    /// Whatever is known of the rest: an answer that did not come decides nothing.
    #[test]
    fn what_is_not_known_shuts_nothing_down() {
        let s = Settings::default();
        let late = || Answer { late: true, ..Answer::no("it does not answer in time") };
        let asked = |live: Vec<(u64, Answer)>, start: Vec<(u64, Answer)>, stop| {
            let m = Mover { key: Key::Protected(2), id: 2, name: "m2".into(), live: live.into_iter().collect(), start: start.into_iter().collect(), stop };
            drain(world(), 1, vec![m], &s)
        };
        let one = |live, start| asked(live, start, false);
        let (yes, no) = (Answer::yes, || Answer::no("no disk"));
        for live in [vec![(2, late()), (3, no())], vec![(2, no()), (3, late())], vec![(2, late()), (3, late())], vec![(2, no())], vec![]] {
            let p = one(live, vec![(2, yes()), (3, yes())]);
            assert!(p.steps.is_empty() && p.stops.is_empty() && p.blockers.is_empty() && p.undecided.len() == 1 && p.undecided[0].text.contains("can be moved without stopping it") && p.undecided[0].start_on.is_some(), "{p:?}");
        }
        // A person says that it is shut down all the same. If it can be moved, it is moved.
        let p = asked(vec![(2, late()), (3, late())], vec![(2, yes()), (3, yes())], true);
        assert!(p.undecided.is_empty() && p.steps[0].how == How::Restart, "{p:?}");
        let p = asked(vec![(2, late()), (3, yes())], vec![(2, yes()), (3, yes())], true);
        assert!(p.stops.is_empty() && p.steps[0].how == How::Live, "{p:?}");
        // Another node is known to take it.
        let p = one(vec![(2, late()), (3, yes())], vec![]);
        assert!(p.undecided.is_empty() && p.steps[0].how == How::Live && p.steps[0].to == 3, "{p:?}");
        // It is known that it has to stop, and not where it could start.
        let p = one(vec![(2, no()), (3, no())], vec![(2, late()), (3, no())]);
        assert!(p.steps.is_empty() && p.blockers.is_empty() && p.undecided[0].text == "whether m2 (2) could start on another node (b: it does not answer in time)" && p.undecided[0].start_on.is_none(), "{p:?}");
        let p = one(vec![(2, no()), (3, no())], vec![(2, late()), (3, yes())]);
        assert!(p.steps[0].how == How::Restart && p.stops == [Stops { id: 2, name: "m2".into() }], "{p:?}");
        // Neither would do where there is no room for it.
        let p = drain(world(), 1, vec![mover(1, &[(3, true)], &[]), Mover { key: Key::Protected(2), id: 2, name: "m2".into(), live: [(2, no()), (3, late())].into(), start: [(2, no()), (3, no())].into(), stop: false }], &s);
        assert!(p.undecided.is_empty() && p.blockers.len() == 1, "{p:?}");
    }

    fn rule(kind: Kind, must: bool, machines: &[&str], nodes: &[u64]) -> Rule {
        let machines = machines.iter().map(|m| (m.to_string(), m.to_string())).collect();
        Rule { id: "r".into(), name: "R".into(), kind, must, machines, nodes: nodes.iter().copied().collect() }
    }

    #[test]
    fn rules_choose_and_forbid() {
        let s = Settings::default();
        // From a node that is gone, with nothing else anywhere.
        let place = |rules: Vec<Rule>, id: u32, put: Option<(u32, u64)>, only: &[u64]| {
            let mut w = world();
            w.rules.rules = rules;
            w.machines.remove(&Key::Other(2, 1));
            w.nodes.get_mut(&1).unwrap().closed = Some("it does not answer".into());
            if let Some((o, n)) = put {
                w.put(Key::Protected(o), n);
            }
            w.place(Key::Protected(id), &s, &|n| if only.contains(&n) { Ok(()) } else { Err("no disk".into()) })
        };
        let apart = |must| vec![rule(Kind::Apart, must, &["p1", "p2"], &[])];
        for must in [true, false] {
            for there in [2, 3] {
                // The one that was placed just before counts, and the dead node does not.
                assert_eq!(place(apart(must), 1, Some((2, there)), &[2, 3]), Ok(5 - there));
            }
        }
        // 60 and 50 do not fit together in 100: here they do.
        let small = |rules| {
            let mut w = world();
            w.rules.rules = rules;
            w.machines.clear();
            for (i, n) in [(1, 1), (2, 2)] {
                w.machines.insert(Key::Protected(i), Load { identity: format!("p{i}"), cpu: 1, memory_mib: 10, maps: 0, node: Some(n), moving: None, promise: Promise::default() });
            }
            w.nodes.get_mut(&1).unwrap().closed = Some("it does not answer".into());
            w.place(Key::Protected(1), &s, &|n| if n == 2 { Ok(()) } else { Err("no disk".into()) })
        };
        assert_eq!(small(apart(false)), Ok(2), "a preference leaves nothing off");
        // While the other one moves, it counts on both nodes.
        let mut w = world();
        w.rules.rules = apart(true);
        w.machines.get_mut(&Key::Protected(2)).unwrap().moving = Some(3);
        assert_eq!([1, 2, 3].map(|n| w.forbids(Key::Protected(1), n).is_ok()), [false, true, false]);
        let e = small(apart(true)).unwrap_err();
        assert!(e.contains("b: the rule “R” does not allow it"), "{e}");
        assert_eq!(place(vec![rule(Kind::Only, true, &["p1"], &[3])], 1, None, &[2, 3]), Ok(3));
        assert_eq!(place(vec![rule(Kind::Never, false, &["p1"], &[2])], 1, None, &[2, 3]), Ok(3));
        assert!(place(vec![rule(Kind::Never, true, &["p1"], &[2])], 1, None, &[2]).is_err());
        // Together even with "must", they start apart if both do not fit in one.
        assert_eq!(place(vec![rule(Kind::Together, true, &["p1", "p2"], &[])], 1, Some((2, 2)), &[2, 3]), Ok(3));
    }

    #[test]
    fn those_that_go_together_look_for_room_for_all() {
        let s = Settings::default();
        let mut w = world();
        w.nodes.get_mut(&1).unwrap().closed = Some("it does not answer".into());
        // Each QEMU takes something too.
        let three = 3 * promise::taken(0, 0);
        w.nodes.get_mut(&2).unwrap().memory_mib = 100 + three;
        w.nodes.get_mut(&3).unwrap().memory_mib = 120 + three;
        w.machines.insert(Key::Other(2, 1), Load { identity: "o1".into(), cpu: 1, memory_mib: 0, maps: 0, node: Some(2), moving: None, promise: Promise::default() });
        w.machines.insert(Key::Other(3, 1), Load { identity: "o2".into(), cpu: 1, memory_mib: 5, maps: 0, node: Some(3), moving: None, promise: Promise::default() });
        w.rules.rules = vec![rule(Kind::Together, true, &["p1", "p2"], &[])];
        for first in [1, 2] {
            let mut w = w.clone();
            assert_eq!(w.place(Key::Protected(first), &s, &|_| Ok(())), Ok(3), "in b there is no room for both");
            w.put(Key::Protected(first), 3);
            assert_eq!(w.place(Key::Protected(3 - first), &s, &|_| Ok(())), Ok(3));
        }
    }

    #[test]
    fn being_together_is_not_worth_the_memory_that_qemu_takes() {
        let s = Settings::default();
        let mut w = world();
        w.machines.remove(&Key::Other(2, 1));
        w.machines.values_mut().for_each(|m| m.memory_mib = 4000);
        w.nodes.values_mut().for_each(|n| n.memory_mib = 16384);
        w.nodes.get_mut(&1).unwrap().closed = Some("it does not answer".into());
        w.rules.rules = vec![rule(Kind::Together, true, &["p1", "p2"], &[])];
        w.put(Key::Protected(1), 2);
        let both = 2 * promise::taken(4000, 0);
        for (mib, open, to) in [(both, true, 2), (both - 1, true, 3), (2 * 4000 + 1, true, 3), (2 * 4000 + 1, false, 2)] {
            w.nodes.get_mut(&2).unwrap().for_machines = Some(Memory { mib, rest: String::new() });
            assert_eq!(w.place(Key::Protected(2), &s, &|n| if n == 2 || open { Ok(()) } else { Err("no disk".into()) }), Ok(to), "{mib} {open}");
        }
        assert!(w.regrets(Key::Protected(2), 3).contains("“R” is not met there"));
    }

    #[test]
    fn maintenance_does_not_go_against_what_must_be() {
        let s = Settings::default();
        let yes = [(2, true), (3, true)];
        let plan = |must| {
            let mut w = world();
            w.rules.rules = vec![rule(Kind::Only, must, &["p1"], &[1])];
            drain(w, 1, vec![mover(1, &yes, &yes)], &s)
        };
        let p = plan(true);
        assert!(p.steps.is_empty() && p.blockers[0].contains("the rule “R” does not allow it"), "{p:?}");
        let p = plan(false);
        assert!(p.steps.len() == 1 && p.blockers.is_empty() && p.warnings[0].contains("the rule “R” is not met there"), "{p:?}");
    }

    #[test]
    fn says_what_one_more_failure_would_break() {
        let (w, s) = (world(), Settings::default());
        assert_eq!(exposed(&w, &[1, 2], &s, &|_, _| Ok(())), []);
        assert_eq!(exposed(&w, &[1, 2], &s, &|_, n| if n == 3 { Ok(()) } else { Err(String::new()) }), [(2, 1)]);
    }
}
