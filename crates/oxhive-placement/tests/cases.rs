mod common;
use common::*;
use oxhive_placement::{model::*, reason::*, *};

fn cluster(nodes: Vec<Node>, vms: Vec<Vm>) -> Cluster {
    Cluster { nodes, vms }
}
fn one(c: &Cluster) -> Decision {
    let mut r = place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap();
    assert_eq!(r.decisions.len(), 1);
    r.decisions.remove(0)
}
fn on(mut v: Vm, node: &str) -> Vm {
    v.node = Some(node.into());
    v
}
fn safe(mut v: Vm, f: u32) -> Vm {
    v.intent.tolerate = tolerate(f);
    v
}
fn disk(mut v: Vm, gib: u64, replicas: u32) -> Vm {
    v.disk_gib = gib;
    v.intent.replicas = replicas;
    v.intent.class = Some("ssd".into());
    v
}
fn apart(mut v: Vm, other: u32, required: bool) -> Vm {
    v.intent.apart.push(Peer { vm: other, required });
    v
}
fn together(mut v: Vm, other: u32) -> Vm {
    v.intent.together.push(Peer { vm: other, required: true });
    v
}
fn drain(c: &Cluster, node: &str, reduced: bool) -> MaintenanceReply {
    maintenance(MaintenanceRequest { cluster: c.clone(), node: node.into(), allow_reduced_redundancy: reduced }).unwrap()
}
fn has(d: &Decision, f: impl Fn(&Reason) -> bool) -> bool {
    d.blockers.iter().chain(d.discarded.iter().flat_map(|x| &x.reasons)).any(|r| f(&r.what))
}

#[test]
fn explains_each_discarded_node_and_the_winner() {
    let mut off = a_node("c", 8, 100, 0);
    off.online = false;
    let mut maint = a_node("d", 8, 100, 0);
    maint.maintenance = true;
    let c = cluster(vec![a_node("a", 8, 10, 0), a_node("b", 8, 64, 0), off, maint], vec![a_vm(1, 2, 16)]);
    let d = one(&c);
    assert_eq!(d.node.as_deref(), Some("b"));
    let why: Vec<_> = d.discarded.iter().map(|x| (x.node.as_str(), x.reasons[0].text.as_str())).collect();
    assert_eq!(why, [("a", "6 MiB of memory short"), ("c", "it is offline"), ("d", "it is in maintenance")]);
    assert_eq!(d.factors.iter().map(|f| f.value * f.weight).sum::<i64>(), d.score);
}

#[test]
fn smallest_growth_is_exact() {
    let c = cluster(vec![a_node("a", 8, 10, 0), a_node("b", 8, 12, 0)], vec![a_vm(1, 2, 16)]);
    let d = one(&c);
    assert!(!d.placed);
    let grow = Change::GrowNode { node: "b".into(), cpu: 0, memory_mib: 4, storage_gib: Default::default() };
    assert_eq!(d.changes[0].what, grow);
    assert!(d.summary.contains("grow 'b' by 0 vCPU, 4 MiB"), "{}", d.summary);
}

#[test]
fn total_free_memory_is_not_a_reserve() {
    // When a node fails, the total free memory would suffice, but it is split into gaps that are too small.
    let vms = vec![on(safe(a_vm(1, 1, 4), 1), "a"), on(a_vm(2, 1, 4), "b"), on(a_vm(3, 1, 4), "c"), safe(a_vm(4, 1, 6), 1)];
    let mut c = cluster(vec![a_node("a", 9, 10, 0), a_node("b", 9, 10, 0), a_node("c", 9, 10, 0)], vms);
    assert!(one(&c).placed);
    c.vms[1].memory_mib = 6;
    c.vms[2].memory_mib = 6;
    let d = one(&c);
    assert!(!d.placed);
    assert!(has(&d, |r| matches!(r, Reason::Reserve { vm: 4, missing_mib: 2, .. })), "{}", d.summary);
}

#[test]
fn reserve_respects_separation() {
    // With two nodes, two separated VMs cannot end up on the same one after a failure.
    let vms = vec![on(safe(a_vm(1, 1, 1), 1), "a"), apart(safe(a_vm(2, 1, 1), 1), 1, true)];
    let mut c = cluster(vec![a_node("a", 9, 99, 0), a_node("b", 9, 99, 0)], vms);
    let d = one(&c);
    assert!(!d.placed);
    assert!(d.changes.iter().any(|c| matches!(c.what, Change::PreferApart { .. })));
    c.nodes.push(a_node("c", 9, 99, 0));
    assert!(one(&c).placed);
}

#[test]
fn replicas_go_to_distinct_domains() {
    let mut nodes: Vec<Node> = (0..6).map(|i| a_node(format!("n{i}"), 8, 64, 100)).collect();
    for (i, n) in nodes.iter_mut().enumerate() {
        n.domain = Some(format!("rack-{}", i / 2));
    }
    let mut v = disk(safe(a_vm(1, 1, 1), 1), 10, 3);
    v.intent.tolerate.level = Level::Domain;
    let mut c = cluster(nodes, vec![v]);
    let d = one(&c);
    assert!(d.replicas[&1].contains(d.node.as_ref().unwrap()));
    let domains: std::collections::BTreeSet<_> = d.replicas[&1].iter().map(|r| domain(&c.nodes[node(&c, r)])).collect();
    assert_eq!(domains.len(), 3);
    c.nodes.truncate(4);
    let d = one(&c);
    assert!(has(&d, |r| matches!(r, Reason::TooFewDomains { found: 2, needed: 3, .. })));
    assert_eq!(d.replica_discarded.len(), 0, "all four nodes are suitable; what is missing is another domain");
    assert!(d.changes.iter().any(|c| matches!(c.what, Change::AddNodes { count: 1, .. })));
}

#[test]
fn two_replicas_cannot_promise_a_failure() {
    let c = cluster((0..3).map(|i| a_node(format!("n{i}"), 8, 64, 100)).collect(), vec![disk(safe(a_vm(1, 1, 1), 1), 10, 2)]);
    let d = one(&c);
    assert!(has(&d, |r| matches!(r, Reason::TooFewReplicas { needed: 3, .. })));
    assert_eq!(d.changes[0].what, Change::SetIntent { vm: 1, replicas: 3, tolerate: tolerate(1) });
}

#[test]
fn existing_replicas_must_survive_one_more_failure() {
    let mut v = disk(safe(a_vm(1, 1, 1), 1), 10, 3);
    v.replicas_on = vec!["n0".into(), "n1".into(), "n2".into()];
    let mut c = cluster((0..4).map(|i| a_node(format!("n{i}"), 8, 64, 100)).collect(), vec![v]);
    assert!(one(&c).placed);
    // With one replica unreachable, two of three remain: another failure would lose the majority.
    c.nodes[2].maintenance = true;
    let d = one(&c);
    assert!(has(&d, |r| *r == Reason::DataAtRisk { vm: 1 }), "{}", d.summary);
    assert_eq!(d.changes[0].what, Change::EndMaintenance { node: "n2".into() });
}

#[test]
fn inseparable_vms_are_placed_as_one() {
    let nodes = vec![a_node("a", 8, 10, 0), a_node("b", 8, 16, 0)];
    let c = cluster(nodes, vec![a_vm(1, 1, 8), together(a_vm(2, 1, 8), 1)]);
    let d = one(&c);
    assert_eq!((d.vms.as_slice(), d.node.as_deref()), ([1, 2].as_slice(), Some("b")));
    let mut c = c;
    c.vms[1].intent.apart.push(Peer { vm: 1, required: true });
    let d = one(&c);
    assert!(has(&d, |r| matches!(r, Reason::Contradiction { .. })));
    assert!(d.changes.iter().any(|c| matches!(c.what, Change::PreferApart { .. })));
}

#[test]
fn preferences_yield_but_requirements_do_not() {
    let c = cluster(vec![a_node("a", 8, 64, 0)], vec![on(a_vm(1, 1, 1), "a"), apart(a_vm(2, 1, 1), 1, false)]);
    assert!(one(&c).placed);
    let c = cluster(vec![a_node("a", 8, 64, 0)], vec![on(a_vm(1, 1, 1), "a"), apart(a_vm(2, 1, 1), 1, true)]);
    assert!(!one(&c).placed);
}

#[test]
fn recovery_may_spend_the_reserve() {
    let mut c = cluster(
        vec![a_node("a", 8, 8, 0), a_node("b", 8, 8, 0)],
        vec![on(safe(a_vm(1, 1, 6), 1), "a"), on(safe(a_vm(2, 1, 6), 1), "a")],
    );
    c.nodes[0].online = false;
    c.vms[1].priority = 5;
    // Nothing is recovered unless asked: the engine cannot tell whether the node is still alive.
    assert!(place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap().decisions.is_empty());
    let r = place(PlaceRequest { cluster: c, vms: Some(vec![1, 2]) }).unwrap();
    assert_eq!(r.decisions[0].vms, [2], "highest priority first");
    assert!(r.decisions[0].placed && !r.decisions[0].warnings.is_empty());
    assert!(!r.decisions[1].placed);
}

#[test]
fn maintenance_plans_or_explains() {
    let nodes: Vec<Node> = ["a", "b", "c", "d"].map(|i| a_node(i, 8, 16, 50)).into();
    let mut v = disk(on(safe(a_vm(1, 1, 8), 1), "a"), 10, 3);
    v.replicas_on = vec!["a".into(), "b".into(), "c".into()];
    let c = cluster(nodes, vec![v, on(a_vm(2, 1, 8), "a")]);
    let r = drain(&c, "a", false);
    assert!(r.accepted, "{}", r.summary);
    assert_eq!(r.steps[0].what, Step::MoveReplica { vm: 1, from: "a".into(), to: "d".into() });
    assert_eq!(r.steps.len(), 3);

    // With three nodes there is no fourth domain for the replica.
    let mut c3 = c.clone();
    c3.nodes.pop();
    let r = drain(&c3, "a", false);
    assert!(!r.accepted && matches!(r.reasons[0].what, Reason::NoReplicaTarget { vm: 1 }));
    let r = drain(&c3, "a", true);
    assert!(r.accepted && r.reduced == [1], "{}", r.summary);
    // A second node at the same time would leave the data without a majority (lesson 10).
    c3.nodes[0].maintenance = true;
    c3.vms.iter_mut().for_each(|v| v.node = Some("c".into()));
    let r = drain(&c3, "b", true);
    assert!(!r.accepted, "{}", r.summary);

    let mut fixed = c;
    fixed.vms[1].intent.movable = false;
    assert_eq!(drain(&fixed, "a", false).reasons[0].what, Reason::NotMovable { vm: 2 });
}

#[test]
fn an_empty_node_may_still_be_the_reserve() {
    let c = cluster(
        vec![a_node("a", 8, 8, 0), a_node("b", 8, 8, 0), a_node("c", 8, 8, 0)],
        vec![on(safe(a_vm(1, 1, 6), 1), "a"), on(safe(a_vm(2, 1, 6), 1), "b")],
    );
    let r = drain(&c, "c", false);
    assert!(!r.accepted && matches!(r.reasons[0].what, Reason::Reserve { .. }));
}

#[test]
fn rebalance_moves_little_and_then_stops() {
    let vms = (1..=8).map(|i| on(a_vm(i, 1, 10), "a")).collect();
    let mut c = cluster(vec![a_node("a", 100, 100, 0), a_node("b", 100, 100, 0)], vms);
    let r = rebalance(RebalanceRequest::new(c.clone())).unwrap();
    assert_eq!((r.spread_before, r.steps.len()), (800, 4), "{}", r.summary);
    r.steps.iter().for_each(|s| s.what.apply(&mut c));
    assert!(rebalance(RebalanceRequest::new(c.clone())).unwrap().steps.is_empty());
    // A small load variation does not trigger it again either.
    c.vms.push(on(a_vm(99, 1, 5), "a"));
    assert!(rebalance(RebalanceRequest::new(c)).unwrap().steps.is_empty());
}

#[test]
fn rejects_ambiguous_input() {
    let base = cluster(vec![a_node("a", 8, 8, 0)], vec![a_vm(1, 1, 1)]);
    let broken: [fn(&mut Cluster); 9] = [
        |c| c.nodes.push(c.nodes[0].clone()),
        |c| c.vms.push(c.vms[0].clone()),
        |c| c.vms[0].node = Some("x".into()),
        |c| c.vms[0].intent.apart.push(Peer { vm: 7, required: true }),
        |c| c.vms[0].intent.together.push(Peer { vm: 1, required: true }),
        |c| c.vms[0].memory_mib = u64::MAX,
        |c| c.vms[0].disk_gib = 5,
        |c| c.vms[0].intent.tolerate.failures = 9,
        |c| c.nodes[0].cpu = 0,
    ];
    for f in broken {
        let mut c = base.clone();
        f(&mut c);
        assert!(place(PlaceRequest { cluster: c, vms: None }).is_err());
    }
    // A typo in the intent must not be silently ignored.
    assert!(serde_json::from_str::<Intent>(r#"{"appart":[]}"#).is_err());
}
