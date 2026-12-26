//! "What if?", answered by the engine that places the machines (`oxhive-placement`), with the same
//! rules that high availability uses: what counts is what each machine has assigned with what its QEMU takes besides, and four
//! virtual cores go on each real one.

use crate::{bytes, plural};
use oxhive_placement as engine;
use oxhive_placement::promise::{Memory, Room, map, taken};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// As in `oxhive-ha`.
const OVERCOMMIT: u64 = 4;
pub const MOST: u32 = 200;
const FAILS: &str = "it is the one that fails";

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub cores: u64,
    /// All that it has.
    pub memory_mib: u64,
    /// What of it is for its machines.
    pub memory: Memory,
    /// Where new disks go. `None` if it is not known.
    pub disk_free: Option<u64>,
    /// Why it cannot be counted on now.
    pub away: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub id: u32,
    pub name: String,
    pub node: String,
    pub on: bool,
    pub cores: u64,
    pub memory_mib: u64,
    /// What its disks take, or their whole size if that is all that is known.
    pub disk: u64,
    /// In MiB, what its QEMU takes for the maps of its disks.
    pub maps: u64,
}

impl Machine {
    /// With what its QEMU takes besides.
    fn whole(&self) -> u64 {
        taken(self.memory_mib, self.maps)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    pub nodes: Vec<Node>,
    pub machines: Vec<Machine>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case", deny_unknown_fields)]
pub enum Question {
    /// A node stops, with what was on it.
    Fail { node: String },
    /// So many machines like this one.
    Add { count: u32, cores: u64, memory_mib: u64, disk_gib: u64 },
    /// The node is changed for another one, with its machines.
    Replace { node: String, cores: u64, memory_mib: u64 },
    /// A machine goes to another node.
    Move { vm: u32, node: String, to: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub name: String,
    pub node: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Left {
    pub name: String,
    pub why: String,
}

/// Of what can be assigned.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Load {
    pub name: String,
    pub away: Option<String>,
    pub cores: u64,
    pub cores_before: u64,
    pub cores_after: u64,
    pub memory_mib: u64,
    pub memory_before: u64,
    pub memory_after: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Answer {
    pub fits: bool,
    pub text: String,
    pub placed: Vec<Place>,
    pub left: Vec<Left>,
    pub nodes: Vec<Load>,
    /// What the answer does not count.
    pub but: Vec<String>,
}

fn clamp(v: u64) -> u64 {
    v.min(engine::model::MAX_AMOUNT)
}

/// Which node a machine goes on, among those that `refuse` has nothing against.
fn place(nodes: &[Node], machines: &[Machine], new: &Machine, refuse: &dyn Fn(&Node) -> Option<String>) -> Result<String, String> {
    let closed: Vec<Option<String>> = nodes.iter().map(|n| n.away.clone().or_else(|| refuse(n))).collect();
    let mut taken: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for m in machines.iter().filter(|m| m.on) {
        let t = taken.entry(&m.node).or_default();
        *t = (t.0 + m.cores, t.1 + m.whole());
    }
    let cluster = engine::model::Cluster {
        nodes: nodes.iter().zip(&closed).map(|(n, closed)| engine::model::Node {
            id: n.name.clone(), domain: None, cpu: clamp(n.cores.saturating_mul(OVERCOMMIT)).max(1), memory_mib: clamp(n.memory.mib).max(1),
            storage_gib: BTreeMap::new(), reserved: Default::default(), online: true, maintenance: closed.is_some(),
        }).collect(),
        // What is taken on each node, as if it was one machine: only the sums count, and a thousand of
        // them for each question would take a minute. The engine wants a number for each.
        vms: taken.iter().map(|(n, (c, r))| (Some(n.to_string()), *c, *r)).chain([(None, new.cores, new.whole())]).enumerate().map(|(i, (node, cores, memory))| engine::model::Vm {
            id: i as u32, cpu: clamp(cores), memory_mib: clamp(memory), disk_gib: 0, priority: 0, node, replicas_on: vec![], intent: Default::default(),
        }).collect(),
    };
    let last = cluster.vms.len() as u32 - 1;
    let reply = engine::place(engine::PlaceRequest { cluster, vms: Some(vec![last]) }).map_err(|e| e.to_string())?;
    let d = reply.decisions.into_iter().next().ok_or("the placement engine gave no answer")?;
    if let Some(n) = d.node.filter(|_| d.placed) {
        return Ok(n);
    }
    let why: Vec<String> = nodes.iter().zip(closed).filter(|(_, c)| c.as_deref() != Some(FAILS)).map(|(n, closed)| {
        let reasons = d.discarded.iter().filter(|x| x.node == n.name).flat_map(|x| &x.reasons);
        let text = closed.unwrap_or_else(|| reasons.map(|r| match r.what {
            engine::reason::Reason::Memory { missing_mib } => format!("{} of memory short", bytes((missing_mib << 20) as f64)),
            engine::reason::Reason::Cpu { missing } => format!("{} short", plural(missing as usize, "virtual core")),
            _ => r.text.clone(),
        }).collect::<Vec<_>>().join(" and "));
        format!("{}: {text}", n.name)
    }).collect();
    let mib = |n: u64| bytes((n << 20) as f64);
    // Or what is missing would not add up with what they gave it.
    let needs = if d.discarded.iter().flat_map(|x| &x.reasons).any(|r| matches!(r.what, engine::reason::Reason::Memory { .. })) {
        format!(". It needs {}: {} of its own and {} for the program that runs it", mib(new.whole()), mib(new.memory_mib), mib(new.whole() - new.memory_mib))
    } else {
        String::new()
    };
    Err(if why.is_empty() { "there is no other node".into() } else { why.join("; ") + &needs })
}

impl World {
    fn node(&self, name: &str) -> Result<usize, String> {
        self.nodes.iter().position(|n| n.name == name).ok_or_else(|| format!("There is no node {name}, or this one does not manage it"))
    }

    fn assigned(&self, node: &str) -> (u64, u64) {
        self.machines.iter().filter(|m| m.on && m.node == node).fold((0, 0), |(c, r), m| (c + m.cores, r + m.whole()))
    }

    pub fn ask(&self, q: &Question) -> Result<Answer, String> {
        let mut after = self.clone();
        let (mut placed, mut left, mut but) = (vec![], vec![], vec![]);
        but.push("Each machine counts with all its memory and what its QEMU takes besides.".into());
        let mut settle = |after: &mut World, m: Machine, refuse: &dyn Fn(&World, &Node) -> Option<String>| {
            match place(&after.nodes, &after.machines, &m, &|n| refuse(after, n)) {
                Ok(node) => {
                    placed.push(Place { name: m.name.clone(), node: node.clone() });
                    after.machines.push(Machine { node, on: true, ..m });
                }
                Err(why) => left.push(Left { name: m.name, why }),
            }
        };
        // The largest first, or nothing would be left for them.
        let take = |after: &mut World, node: &str| {
            let (mut out, rest): (Vec<Machine>, Vec<Machine>) = std::mem::take(&mut after.machines).into_iter().partition(|m| m.on && m.node == node);
            after.machines = rest;
            out.sort_by_key(|m| (std::cmp::Reverse((m.memory_mib, m.cores)), m.id));
            out
        };
        let subject = match q {
            Question::Fail { node } => {
                let n = self.node(node)?;
                let gone = take(&mut after, node);
                after.nodes[n].away = Some(FAILS.into());
                let many = gone.len();
                gone.into_iter().for_each(|m| settle(&mut after, m, &|_, _| None));
                but.push(format!("Their disks are on {node}. Without a copy of them on another node, they have to be restored from their backups first."));
                format!("the {} of {node}", plural(many, "machine"))
            }
            Question::Add { count, cores, memory_mib, disk_gib } => {
                if !(1..=MOST).contains(count) || !(1..=128).contains(cores) || !(64..=1 << 20).contains(memory_mib) || *disk_gib > 16 * 1024 {
                    return Err(format!("From 1 to {MOST} machines, with 1 to 128 cores, 64 MiB to 1 TiB of memory and at most 16 TiB of disk"));
                }
                let disk = disk_gib << 30;
                for i in 1..=*count {
                    let m = Machine { id: 0, name: format!("New machine {i}"), node: String::new(), on: true, cores: *cores, memory_mib: *memory_mib, disk, maps: map(*disk_gib) };
                    settle(&mut after, m, &|w, n| {
                        // Those that were put there just now have not taken it yet.
                        let taken: u64 = w.machines.iter().filter(|m| m.id == 0 && m.node == n.name).map(|m| m.disk).sum();
                        let free = n.disk_free?.saturating_sub(taken);
                        (free < disk).then(|| format!("{} of space short", bytes((disk - free) as f64)))
                    });
                }
                if *disk_gib > 0 {
                    but.push("The disks count whole, although at first they take little.".into());
                }
                plural(*count as usize, "new machine")
            }
            Question::Replace { node, cores, memory_mib } => {
                let n = self.node(node)?;
                if !(1..=1024).contains(cores) || !(1024..=64 << 20).contains(memory_mib) {
                    return Err("The new node needs from 1 to 1024 cores and from 1 GiB to 64 TiB of memory".into());
                }
                let memory = Room::of(*cores, *memory_mib, 0, None).memory();
                let room = memory.mib;
                after.nodes[n] = Node { cores: *cores, memory_mib: *memory_mib, memory, away: None, ..after.nodes[n].clone() };
                let mut mine = take(&mut after, node);
                let many = mine.len();
                // Whatever fits stays, and only the rest looks for another place.
                let (mut c, mut r) = (cores * OVERCOMMIT, room);
                mine.retain(|m| {
                    let fits = m.cores <= c && m.whole() <= r;
                    if fits {
                        (c, r) = (c - m.cores, r - m.whole());
                        after.machines.push(m.clone());
                    }
                    !fits
                });
                mine.into_iter().for_each(|m| settle(&mut after, m, &|_, _| None));
                but.push("It does not count moving the disks to the new node.".into());
                format!("the {} of {node}", plural(many, "machine"))
            }
            Question::Move { vm, node, to } => {
                self.node(node)?;
                self.node(to)?;
                let at = after.machines.iter().position(|m| m.id == *vm && m.node == *node).ok_or(format!("There is no machine {vm} on {node}"))?;
                if node == to {
                    return Err("It is already there".into());
                }
                let m = after.machines.remove(at);
                let (name, need, on) = (m.name.clone(), m.disk, m.on);
                settle(&mut after, m, &|_, n| {
                    if n.name != *to {
                        return Some(String::new());
                    }
                    let free = n.disk_free?;
                    (free < need).then(|| format!("{} of space short", bytes((need - free) as f64)))
                });
                // The others were never asked.
                left.iter_mut().for_each(|l| l.why = l.why.split("; ").find(|w| w.starts_with(&format!("{to}: "))).unwrap_or(&l.why).into());
                but.push(format!("It only looks at the room. Whether {name} can move there now is checked when you migrate it."));
                if !on {
                    but.push("The machine is off, and it is counted as if it was on.".into());
                }
                name
            }
        };
        let fits = left.is_empty();
        let text = match (fits, placed.len(), left.len()) {
            (true, 0, _) if matches!(q, Question::Fail { .. }) => "No machine is on in that node".into(),
            (true, 0, _) => format!("Yes: there is room for {subject}, where they are"),
            (true, ..) => format!("Yes: there is room for {subject}"),
            (false, 0, 1) => format!("No: there is no room for {subject}"),
            (false, n, l) => format!("Not for all: of {subject}, {} {} without room{}", l, if l == 1 { "is left" } else { "are left" }, if n > 0 { format!(" and {n} would go to another node") } else { String::new() }),
        };
        let text = if let (false, Question::Add { count, .. }) = (fits, q) { format!("No: there is room for {} of {count}", placed.len()) } else { text };
        let mut rest: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for n in after.nodes.iter().filter(|n| n.away.is_none()) {
            rest.entry(&n.memory.rest).or_default().push(&n.name);
        }
        but.push(match rest.len() {
            1 => format!("Only the memory that each node has for its machines is counted. {}.", rest.keys().next().unwrap()),
            _ => format!("Only the memory that each node has for its machines is counted. {}.", rest.iter().map(|(why, on)| format!("On {}: {why}", on.join(", "))).collect::<Vec<_>>().join(". ")),
        });
        let away: Vec<&str> = self.nodes.iter().filter(|n| n.away.is_some()).map(|n| n.name.as_str()).collect();
        if !away.is_empty() {
            but.push(format!("Not counted on, because they do not answer now: {}.", away.join(", ")));
        }
        let nodes = after.nodes.iter().zip(&self.nodes).map(|(n, was)| {
            let ((cb, mb), (ca, ma)) = (self.assigned(&was.name), after.assigned(&n.name));
            Load { name: n.name.clone(), away: n.away.clone(), cores: n.cores * OVERCOMMIT, cores_before: cb, cores_after: ca, memory_mib: n.memory.mib, memory_before: mb, memory_after: ma }
        }).collect();
        Ok(Answer { fits, text, placed, left, nodes, but })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let node = |name: &str| Node { name: name.into(), cores: 4, memory_mib: 32768, memory: Memory { mib: 32768, rest: "All of it".into() }, disk_free: Some(100 << 30), away: None };
        let vm = |id, node: &str, memory_mib| Machine { id, name: format!("m{id}"), node: node.into(), on: true, cores: 2, memory_mib, disk: 30 << 30, maps: 0 };
        World { nodes: vec![node("a"), node("b")], machines: vec![vm(100, "a", 8192), vm(101, "a", 20480), vm(100, "b", 16384), Machine { on: false, ..vm(102, "b", 32768) }] }
    }

    #[test]
    fn a_node_fails() {
        let a = world().ask(&Question::Fail { node: "a".into() }).unwrap();
        assert_eq!((a.fits, a.placed.len(), a.left.len()), (false, 1, 1));
        assert!(a.left[0].name == "m101" && a.left[0].why.contains("b: 4.4 GiB of memory short. It needs 20.2 GiB: 20 GiB of its own and 208 MiB for the program"), "{:?}", a.left);
        assert_eq!((a.nodes[1].memory_before, a.nodes[1].memory_after, a.nodes[0].memory_after), (taken(16384, 0), taken(16384, 0) + taken(8192, 0), 0));
        assert!(world().ask(&Question::Fail { node: "b".into() }).unwrap().left[0].why.contains("a: 12.5 GiB of memory short"));
        assert!(world().ask(&Question::Fail { node: "x".into() }).is_err());
    }

    #[test]
    fn what_the_nodes_keep_is_not_given_away() {
        let mut w = world();
        // Exactly what there is on b, with what their QEMU take.
        w.machines[0].memory_mib = 16004;
        assert_eq!(taken(16004, 0) + taken(16384, 0), 32768);
        w.machines.remove(1);
        let fail = |w: &World| w.ask(&Question::Fail { node: "a".into() }).unwrap();
        assert!(fail(&w).fits);
        let of = |cache, given| Room::of(4, 32768, cache, given).memory();
        for (memory, short, why) in [
            (of(0, None), "b: 2 GiB of memory short", "The rest is for the node itself."),
            (of(1024, None), "b: 3 GiB of memory short", "The rest is for the node itself and for the least that the cache of ZFS keeps."),
            // It was chosen, so nothing else is taken from it.
            (of(1024, Some(oxhive_placement::promise::Given { mib: 24576, chosen: true })), "b: 8 GiB of memory short", "It was given that much for the cluster."),
        ] {
            (w.nodes[0].memory, w.nodes[1].memory) = (of(0, None), memory.clone());
            let a = fail(&w);
            assert!(!a.fits && a.left[0].why.starts_with(short) && a.nodes[1].memory_mib == memory.mib, "{a:?}");
            let said = a.but.iter().find(|b| b.contains("Only the memory")).unwrap();
            // The one that fails has nothing for anybody.
            assert!(said.ends_with(&format!("is counted. {why}")), "{said}");
        }
        let said = w.ask(&Question::Add { count: 1, cores: 1, memory_mib: 64, disk_gib: 0 }).unwrap().but;
        assert!(said.iter().any(|b| b.contains("On b: It was given that much for the cluster. On a: The rest is for the node itself.")), "{said:?}");
    }

    #[test]
    fn more_machines() {
        let add = |count, memory_mib, disk_gib| world().ask(&Question::Add { count, cores: 1, memory_mib, disk_gib }).unwrap();
        let a = add(3, 4096, 10);
        assert!(a.fits && a.placed.len() == 3, "{a:?}");
        let a = add(10, 4096, 0);
        assert_eq!((a.fits, a.text.as_str()), (false, "No: there is room for 3 of 10"));
        // The space ends before the memory.
        let a = add(5, 1024, 60);
        assert!(a.placed.len() == 2 && a.left[0].why.contains("20 GiB of space short"), "{a:?}");
        assert!(world().ask(&Question::Add { count: 0, cores: 1, memory_mib: 1024, disk_gib: 0 }).is_err());
    }

    #[test]
    fn another_node_or_another_place() {
        let replace = |memory_mib| world().ask(&Question::Replace { node: "a".into(), cores: 4, memory_mib }).unwrap();
        let a = replace(65536);
        assert!(a.fits && a.placed.is_empty() && a.nodes[0].memory_mib == 61440);
        let a = replace(22 << 10);
        assert_eq!((a.fits, a.placed.as_slice()), (true, &[Place { name: "m100".into(), node: "b".into() }][..]));
        let go = |vm, node: &str, to: &str| world().ask(&Question::Move { vm, node: node.into(), to: to.into() });
        assert!(go(100, "a", "b").unwrap().fits);
        let a = go(101, "a", "b").unwrap();
        assert_eq!((a.fits, a.left[0].why.as_str()), (false, "b: 4.4 GiB of memory short. It needs 20.2 GiB: 20 GiB of its own and 208 MiB for the program that runs it"));
        assert!(go(101, "a", "a").is_err() && go(101, "b", "a").is_err());
        let mut w = world();
        w.nodes[1].disk_free = Some(1 << 30);
        assert!(w.ask(&Question::Move { vm: 100, node: "a".into(), to: "b".into() }).unwrap().left[0].why.contains("29 GiB of space short"));
        w.nodes[1].away = Some("it does not answer".into());
        let a = w.ask(&Question::Fail { node: "a".into() }).unwrap();
        assert!(a.left.len() == 2 && a.but.iter().any(|b| b.contains("do not answer now: b")), "{a:?}");
    }
}
