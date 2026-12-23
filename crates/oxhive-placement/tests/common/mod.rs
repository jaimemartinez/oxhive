//! Independent verifier: only uses the public model and applies the definitions literally, by
//! brute force. It shares no checking code with the engine.
#![allow(dead_code)]
use oxhive_placement::model::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub fn node(c: &Cluster, id: &str) -> usize {
    c.nodes.iter().position(|n| n.id == id).unwrap()
}
pub fn vm(c: &Cluster, id: u32) -> &Vm {
    c.vms.iter().find(|v| v.id == id).unwrap()
}
pub fn vm_mut(c: &mut Cluster, id: u32) -> &mut Vm {
    c.vms.iter_mut().find(|v| v.id == id).unwrap()
}
pub fn domain(n: &Node) -> &str {
    n.domain.as_deref().unwrap_or(&n.id)
}

/// Usage of each resource of a node, added up from scratch.
fn used(c: &Cluster, n: &Node) -> BTreeMap<String, u64> {
    let mut u = BTreeMap::from([("cpu".to_string(), n.reserved.cpu), ("mem".into(), n.reserved.memory_mib)]);
    for k in n.storage_gib.keys() {
        u.insert(format!("disk {k}"), n.reserved.storage_gib.get(k).copied().unwrap_or(0));
    }
    for v in &c.vms {
        if v.node.as_ref() == Some(&n.id) {
            *u.get_mut("cpu").unwrap() += v.cpu;
            *u.get_mut("mem").unwrap() += v.memory_mib;
        }
        if v.replicas_on.contains(&n.id) {
            *u.entry(format!("disk {}", v.intent.class.as_ref().unwrap())).or_default() += v.disk_gib;
        }
    }
    u
}

fn capacity(n: &Node, key: &str) -> u64 {
    match key {
        "cpu" => n.cpu,
        "mem" => n.memory_mib,
        k => n.storage_gib.get(k.strip_prefix("disk ").unwrap()).copied().unwrap_or(0),
    }
}

/// No resource whose usage grew exceeds capacity.
pub fn capacity_ok(before: &Cluster, after: &Cluster) -> bool {
    before.nodes.iter().zip(&after.nodes).all(|(b, a)| {
        let old = used(before, b);
        used(after, a).iter().all(|(k, u)| *u <= capacity(a, k) || old.get(k).is_some_and(|o| u <= o))
    })
}

/// Pairs that break a required separation or affinity. Affinity is transitive.
pub fn violations(c: &Cluster) -> BTreeSet<(u32, u32, bool)> {
    let mut out = BTreeSet::new();
    for v in &c.vms {
        let near = group(c, v.id).into_iter().filter(|w| *w != v.id).map(|w| (w, true));
        let far = v.intent.apart.iter().filter(|p| p.required).map(|p| (p.vm, false));
        for (w, together) in near.chain(far) {
            if let (Some(a), Some(b)) = (&v.node, &vm(c, w).node) && (a == b) != together {
                out.insert((v.id.min(w), v.id.max(w), together));
            }
        }
    }
    out
}

pub fn group(c: &Cluster, id: u32) -> BTreeSet<u32> {
    let mut g = BTreeSet::from([id]);
    loop {
        let n = g.len();
        for v in &c.vms {
            for p in v.intent.together.iter().filter(|p| p.required) {
                if g.contains(&v.id) || g.contains(&p.vm) {
                    g.extend([v.id, p.vm]);
                }
            }
        }
        if g.len() == n {
            return g;
        }
    }
}

fn covered(c: &Cluster, v: &Vm, down: &BTreeSet<usize>) -> bool {
    let t = v.intent.tolerate;
    let failed = match t.level {
        Level::Node => down.len(),
        Level::Domain => down.iter().map(|n| domain(&c.nodes[*n])).collect::<BTreeSet<_>>().len(),
    };
    failed <= t.failures as usize
}

/// All possible sets of down nodes that contain those already down.
fn all_down(c: &Cluster) -> impl Iterator<Item = BTreeSet<usize>> {
    (1u32..1 << c.nodes.len()).filter_map(|bits| {
        let s: BTreeSet<usize> = (0..c.nodes.len()).filter(|i| bits >> i & 1 == 1).collect();
        c.nodes.iter().enumerate().all(|(i, n)| n.online || s.contains(&i)).then_some(s)
    })
}

/// Exact definition of the reserve: for each set of failures, tries every assignment.
pub fn reserve_ok(c: &Cluster) -> bool {
    all_down(c).all(|down| {
        let mut groups = BTreeSet::new();
        for v in &c.vms {
            let on_down = v.node.as_ref().is_some_and(|n| down.contains(&node(c, n)));
            let g = group(c, v.id);
            if on_down && g.iter().any(|w| covered(c, vm(c, *w), &down)) {
                groups.insert(g.into_iter().filter(|w| {
                    vm(c, *w).node.as_ref().is_some_and(|n| down.contains(&node(c, n)))
                }).collect::<Vec<_>>());
            }
        }
        let targets: Vec<usize> = (0..c.nodes.len())
            .filter(|n| c.nodes[*n].online && !c.nodes[*n].maintenance && !down.contains(n))
            .collect();
        refit(c, &groups.into_iter().collect::<Vec<_>>(), &targets)
    })
}

/// Is there any assignment of the groups to the nodes? Exhaustive.
fn refit(c: &Cluster, groups: &[Vec<u32>], targets: &[usize]) -> bool {
    let Some((g, rest)) = groups.split_first() else { return true };
    targets.iter().any(|t| {
        try_move(c, g, *t).is_some_and(|after| refit(&after, rest, targets))
    })
}

/// Moves `vms` to `t` if that breaks nothing new.
pub fn try_move(c: &Cluster, vms: &[u32], t: usize) -> Option<Cluster> {
    let mut after = c.clone();
    vms.iter().for_each(|v| vm_mut(&mut after, *v).node = Some(c.nodes[t].id.clone()));
    let clean = violations(&after).iter().all(|(a, b, _)| !vms.contains(a) && !vms.contains(b));
    (capacity_ok(c, &after) && clean).then_some(after)
}

/// Replicas in distinct domains and with a majority after any failure promised to the group.
pub fn data_ok(c: &Cluster, id: u32) -> bool {
    let v = vm(c, id);
    let on: Vec<usize> = v.replicas_on.iter().map(|r| node(c, r)).collect();
    let domains: BTreeSet<&str> = on.iter().map(|r| domain(&c.nodes[*r])).collect();
    let majority = |down: &BTreeSet<usize>| {
        let alive = on.iter().filter(|r| !down.contains(r) && !c.nodes[**r].maintenance && c.nodes[**r].online).count();
        alive * 2 > on.len()
    };
    let g = group(c, id);
    v.disk_gib == 0
        || domains.len() == on.len()
            && on.len() >= v.intent.replicas as usize
            && majority(&BTreeSet::new())
            && all_down(c).all(|down| !g.iter().any(|w| covered(c, vm(c, *w), &down)) || majority(&down))
}

/// Every way of giving `id` the replicas it lacks.
fn replica_choices(c: &Cluster, id: u32) -> Vec<Cluster> {
    let v = vm(c, id);
    if v.disk_gib == 0 || v.replicas_on.len() >= v.intent.replicas as usize {
        return vec![c.clone()];
    }
    (0..c.nodes.len())
        .filter(|n| {
            let x = &c.nodes[*n];
            x.online && !x.maintenance && !v.replicas_on.contains(&x.id) && x.storage_gib.contains_key(v.intent.class.as_ref().unwrap())
        })
        .flat_map(|n| {
            let mut after = c.clone();
            vm_mut(&mut after, id).replicas_on.push(c.nodes[n].id.clone());
            if capacity_ok(c, &after) { replica_choices(&after, id) } else { vec![] }
        })
        .collect()
}

fn place_replicas(c: &Cluster, vms: &[u32]) -> bool {
    let Some((v, rest)) = vms.split_first() else { return true };
    replica_choices(c, *v).iter().any(|a| data_ok(a, *v) && place_replicas(a, rest))
}

/// Is there a way to place all these groups at once while meeting every rule?
/// Replicas and compute share no resources, so they are searched separately.
pub fn placeable(c: &Cluster, groups: &[Vec<u32>]) -> bool {
    fn compute(c: &Cluster, groups: &[Vec<u32>]) -> bool {
        let Some((g, rest)) = groups.split_first() else { return reserve_ok(c) };
        (0..c.nodes.len())
            .filter(|n| c.nodes[*n].online && !c.nodes[*n].maintenance)
            .any(|n| try_move(c, g, n).is_some_and(|a| compute(&a, rest)))
    }
    place_replicas(c, &groups.concat()) && compute(c, groups)
}

/// Can the node be drained by moving only what is on it? Exhaustive.
pub fn drainable(c: &Cluster, id: &str) -> bool {
    let mut c = c.clone();
    let n = node(&c, id);
    c.nodes[n].maintenance = true;
    let on: Vec<u32> = c.vms.iter().filter(|v| v.node.as_deref() == Some(id)).map(|v| v.id).collect();
    if on.iter().any(|v| !vm(&c, *v).intent.movable) {
        return false;
    }
    fn copies(c: &Cluster, vms: &[u32], id: &str) -> bool {
        let Some((v, rest)) = vms.split_first() else { return true };
        c.nodes.iter().filter(|t| t.online && !t.maintenance).any(|t| {
            let x = vm(c, *v);
            let clash = x.replicas_on.iter().any(|r| r == &t.id || r != id && domain(&c.nodes[node(c, r)]) == domain(t));
            let has = t.storage_gib.contains_key(x.intent.class.as_ref().unwrap());
            let mut a = c.clone();
            vm_mut(&mut a, *v).replicas_on.iter_mut().filter(|r| *r == id).for_each(|r| *r = t.id.clone());
            has && !clash && capacity_ok(c, &a) && copies(&a, rest, id)
        })
    }
    fn compute(c: &Cluster, groups: &[Vec<u32>]) -> bool {
        let Some((g, rest)) = groups.split_first() else { return reserve_ok(c) };
        (0..c.nodes.len())
            .filter(|n| c.nodes[*n].online && !c.nodes[*n].maintenance)
            .any(|n| try_move(c, g, n).is_some_and(|a| compute(&a, rest)))
    }
    let with_copy: Vec<u32> = c.vms.iter().filter(|v| v.replicas_on.iter().any(|r| r == id)).map(|v| v.id).collect();
    let groups: BTreeSet<Vec<u32>> =
        on.iter().map(|v| group(&c, *v).into_iter().filter(|w| on.contains(w)).collect()).collect();
    copies(&c, &with_copy, id) && compute(&c, &groups.into_iter().collect::<Vec<_>>())
}

// ---------- Generators ----------

pub fn a_node(id: impl Into<String>, cpu: u64, memory_mib: u64, ssd: u64) -> Node {
    Node {
        id: id.into(),
        domain: None,
        cpu,
        memory_mib,
        storage_gib: BTreeMap::from([("ssd".into(), ssd)]),
        reserved: Usage::default(),
        online: true,
        maintenance: false,
    }
}

pub fn a_vm(id: u32, cpu: u64, memory_mib: u64) -> Vm {
    Vm { id, cpu, memory_mib, disk_gib: 0, priority: 0, node: None, replicas_on: vec![], intent: Intent::default() }
}

pub fn tolerate(f: u32) -> Tolerate {
    Tolerate { level: Level::Node, failures: f }
}

fn gen_node(i: usize) -> impl Strategy<Value = Node> {
    (prop::option::weighted(0.6, 0..4u8), 6..=16u64, 8..=24u64, 0..=30u64, prop::option::of(5..=30u64), 0..=2u64, prop::bool::weighted(0.93), prop::bool::weighted(0.07))
        .prop_map(move |(d, cpu, mem, ssd, hdd, reserved, online, maintenance)| {
            let mut n = a_node(format!("n{i}"), cpu, mem, ssd);
            n.domain = d.map(|d| format!("d{d}"));
            n.storage_gib.extend(hdd.map(|h| ("hdd".to_string(), h)));
            n.reserved = Usage { cpu: reserved, memory_mib: reserved, storage_gib: BTreeMap::new() };
            (n.online, n.maintenance) = (online, maintenance);
            n
        })
}

type Links = Vec<(prop::sample::Index, bool, bool)>;

fn gen_vm(id: u32) -> impl Strategy<Value = (Vm, prop::sample::Index, Vec<prop::sample::Index>, Links)> {
    use prop::sample::Index;
    (
        (1..=6u64, 1..=9u64, prop_oneof![Just(0u64), 1..=8u64], 0..3u32),
        (prop_oneof![4 => Just(0u32), 5 => Just(1), 1 => Just(2)], any::<bool>(), 0..=1u32, prop::bool::weighted(0.8), prop::bool::weighted(0.9)),
        any::<Index>(),
        prop::collection::vec(any::<Index>(), 5),
        prop::collection::vec((any::<Index>(), prop::bool::weighted(0.25), prop::bool::weighted(0.7)), 0..=1),
    )
        .prop_map(move |((cpu, mem, disk, priority), (f, by_domain, more, ssd, movable), at, on, links)| {
            let mut v = a_vm(id, cpu, mem);
            v.disk_gib = disk;
            v.priority = priority;
            v.intent.class = Some(if ssd { "ssd" } else { "hdd" }.into());
            v.intent.replicas = replicas_for(f) + more;
            v.intent.tolerate = Tolerate { level: if by_domain { Level::Domain } else { Level::Node }, failures: f };
            v.intent.movable = movable;
            (v, at, on, links)
        })
}

/// Small cluster whose starting situation respects capacities and affinities, but which may
/// have a broken reserve, or nodes down or in maintenance. The last `pending` VMs are left
/// to be placed.
pub fn gen_cluster(nodes: std::ops::RangeInclusive<usize>, vms: usize, pending: usize) -> impl Strategy<Value = Cluster> {
    let nodes = nodes.prop_flat_map(|n| (0..n).map(gen_node).collect::<Vec<_>>());
    let vms = (0..=vms).prop_flat_map(move |n| (0..(n + pending) as u32).map(|i| gen_vm(100 + i)).collect::<Vec<_>>());
    (nodes, vms).prop_map(move |(nodes, raw)| {
        let mut c = Cluster { nodes, vms: raw.iter().map(|r| r.0.clone()).collect() };
        let fixed = raw.len() - pending;
        for (i, (_, at, on, links)) in raw.iter().enumerate() {
            for (to, together, required) in links {
                let to = to.index(raw.len());
                if to != i {
                    let peer = Peer { vm: 100 + to as u32, required: *required };
                    let it = &mut c.vms[i].intent;
                    if *together { it.together.push(peer) } else { it.apart.push(peer) }
                }
            }
            if i >= fixed {
                continue;
            }
            // Only what fits is accepted: the rest of the VM is left unplaced.
            for r in on.iter().take(c.vms[i].intent.replicas as usize) {
                let mut a = c.clone();
                let n = &c.nodes[r.index(c.nodes.len())];
                let v = &mut a.vms[i];
                let free = !v.replicas_on.iter().any(|x| domain(&c.nodes[node(&c, x)]) == domain(n));
                if v.disk_gib > 0 && free && n.storage_gib.contains_key(v.intent.class.as_ref().unwrap()) {
                    v.replicas_on.push(n.id.clone());
                    if capacity_ok(&c, &a) {
                        c = a;
                    }
                }
            }
            if let Some(a) = try_move(&c, &[100 + i as u32], at.index(c.nodes.len())) {
                c = a;
            }
        }
        // Links are added along the way: drop positions that ended up in conflict.
        for (a, _, _) in violations(&c) {
            vm_mut(&mut c, a).node = None;
        }
        c
    })
}
