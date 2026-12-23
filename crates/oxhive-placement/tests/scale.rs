//! Scale and tight packing. Timings only mean something with `--release`.
mod common;
use common::*;
use oxhive_placement::{model::*, *};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        (z ^ (z >> 27)) % n
    }
}

fn big(nodes: usize, vms: u32, failures: u32) -> Cluster {
    let mut r = Rng(7);
    let nodes = (0..nodes).map(|i| {
        let mut n = a_node(format!("n{i:03}"), 128, 524_288, 40_000);
        n.domain = Some(format!("rack-{:02}", i / 5));
        n
    });
    let vms = (1..=vms).map(|i| {
        let mut v = a_vm(i, 1 + r.below(8), 2048 << r.below(4));
        v.disk_gib = 20 + r.below(200);
        v.priority = r.below(3) as u32;
        v.intent.class = Some("ssd".into());
        v.intent.tolerate = tolerate(if r.below(2) == 0 { failures } else { 0 });
        v.intent.replicas = replicas_for(v.intent.tolerate.failures);
        if i > 1 && r.below(5) == 0 {
            v.intent.apart.push(Peer { vm: i - 1, required: r.below(2) == 0 });
        }
        v
    });
    Cluster { nodes: nodes.collect(), vms: vms.collect() }
}

fn run(nodes: usize, vms: u32, failures: u32) {
    let mut c = big(nodes, vms, failures);
    let before = c.clone();
    let t = Instant::now();
    let r = place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap();
    let all = t.elapsed();
    let ok = r.decisions.iter().filter(|d| d.placed).count();
    for d in r.decisions.iter().filter(|d| d.placed) {
        for id in &d.vms {
            let v = vm_mut(&mut c, *id);
            (v.node, v.replicas_on) = (d.node.clone(), d.replicas[id].clone());
        }
    }
    assert!(capacity_ok(&before, &c) && violations(&c).is_empty());
    println!("{nodes} nodes, {vms} VMs, {failures} failure(s): place all {all:.2?} ({ok} placed)");
    assert_eq!(ok, r.decisions.len());

    let mut extra = a_vm(vms + 1, 4, 8192);
    extra.intent.tolerate = tolerate(failures);
    c.vms.push(extra);
    let t = Instant::now();
    assert!(place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap().decisions[0].placed);
    println!("  one more VM: {:.2?}", t.elapsed());
    c.vms.last_mut().unwrap().memory_mib = 600_000;
    let t = Instant::now();
    let d = place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap().decisions.remove(0);
    println!("  an impossible one, with change search: {:.2?} -> {}", t.elapsed(), d.changes[0].text);
    c.vms.pop();

    let t = Instant::now();
    let m = maintenance(MaintenanceRequest { cluster: c.clone(), node: "n000".into(), allow_reduced_redundancy: false }).unwrap();
    println!("  maintenance: {:.2?} ({} steps)", t.elapsed(), m.steps.len());
    assert!(m.accepted, "{}", m.summary);

    // Imbalance: a new, empty node.
    c.nodes.push(a_node("z", 128, 524_288, 40_000));
    let t = Instant::now();
    let b = rebalance(RebalanceRequest::new(c.clone())).unwrap();
    println!("  rebalance: {:.2?}: {}", t.elapsed(), b.summary);
    b.steps.iter().for_each(|s| s.what.apply(&mut c));
    assert!(rebalance(RebalanceRequest::new(c)).unwrap().steps.is_empty());
}

#[test]
fn hundred_nodes_two_thousand_vms() {
    if cfg!(debug_assertions) {
        run(20, 200, 1);
    } else {
        run(100, 2000, 1);
        run(100, 2000, 2);
    }
}

/// Cases with a known solution: when a node fails, its VMs fill the gaps on the rest, leaving
/// only a fraction free. Measures how often that fit is not found.
#[test]
fn tight_refits_with_a_planted_solution() {
    for slack in [0, 5, 10, 20] {
        let (cases, mut missed) = (if cfg!(debug_assertions) { 20 } else { 200 }, 0);
        for seed in 0..cases {
            let mut r = Rng(seed * 1000 + slack);
            let mut c = Cluster { nodes: vec![a_node("a", 1000, 100_000, 0)], vms: vec![] };
            for i in 0..8 {
                let room = 2000 + r.below(6000);
                let mut left = room;
                while left > 0 {
                    let part = if left < 500 { left } else { (300 + r.below(3000)).min(left) };
                    left -= part;
                    let mut v = a_vm(c.vms.len() as u32 + 1, 1, part);
                    v.node = Some("a".into());
                    v.intent.tolerate = tolerate(1);
                    c.vms.push(v);
                }
                c.nodes.push(a_node(format!("n{i}"), 1000, room + room * slack / 100, 0));
            }
            c.vms.push(a_vm(10_000, 0, 0));
            missed += u32::from(!place(PlaceRequest { cluster: c, vms: None }).unwrap().decisions[0].placed);
        }
        println!("slack {slack}%: {missed} of {cases} existing fits not found");
        assert!(slack < 20 || missed == 0);
    }
}
