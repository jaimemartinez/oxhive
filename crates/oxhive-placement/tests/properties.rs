//! Properties over random clusters, checked against the independent verifier.
mod common;
use common::*;
use oxhive_placement::{model::*, reason::*, *};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use std::collections::BTreeSet;

/// Cases per test; `PLACEMENT_CASES` enlarges the sample.
fn cases(default: usize) -> usize {
    std::env::var("PLACEMENT_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(default)
}

fn accept(c: &mut Cluster, d: &Decision) {
    for id in &d.vms {
        let v = vm_mut(c, *id);
        v.node = d.node.clone();
        v.replicas_on = d.replicas[id].clone();
    }
}

fn pending(c: &Cluster) -> Vec<Vec<u32>> {
    let g: BTreeSet<Vec<u32>> = c.vms.iter().filter(|v| v.node.is_none()).map(|v| {
        group(c, v.id).into_iter().filter(|w| vm(c, *w).node.is_none()).collect()
    }).collect();
    g.into_iter().collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: cases(200) as u32, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn placing_never_breaks_anything(c in gen_cluster(1..=5, 6, 2)) {
        let reply = place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap();
        let mut now = c.clone();
        for d in &reply.decisions {
            if !d.placed {
                prop_assert!(!d.blockers.is_empty());
                continue;
            }
            let mut after = now.clone();
            accept(&mut after, d);
            prop_assert!(capacity_ok(&now, &after));
            prop_assert!(violations(&after).is_subset(&violations(&now)));
            for id in &d.vms {
                let (old, new) = (vm(&now, *id), vm(&after, *id));
                prop_assert!(old.replicas_on.iter().all(|r| new.replicas_on.contains(r)));
                if old.node.is_none() {
                    let n = &after.nodes[node(&after, new.node.as_ref().unwrap())];
                    prop_assert!(n.online && !n.maintenance);
                    prop_assert!(data_ok(&after, *id), "replicas of {id}");
                }
                let on: BTreeSet<&str> = new.replicas_on.iter().map(|r| domain(&after.nodes[node(&after, r)])).collect();
                prop_assert_eq!(on.len(), new.replicas_on.len());
            }
            if d.vms.iter().any(|v| vm(&now, *v).node.is_none()) {
                prop_assert!(reserve_ok(&after), "broken reserve: {}", d.summary);
            }
            now = after;
        }
    }

    #[test]
    fn recovery_restarts_without_breaking_limits(mut c in gen_cluster(2..=5, 6, 0), lost in any::<prop::sample::Index>()) {
        let i = lost.index(c.nodes.len());
        c.nodes[i].online = false;
        let dead: Vec<u32> = c.vms.iter().filter(|v| v.node.as_ref() == Some(&c.nodes[i].id)).map(|v| v.id).collect();
        let had_reserve = reserve_ok(&c);
        let reply = place(PlaceRequest { cluster: c.clone(), vms: Some(dead) }).unwrap();
        let mut now = c.clone();
        for d in reply.decisions.iter().filter(|d| d.placed) {
            let mut after = now.clone();
            accept(&mut after, d);
            prop_assert!(capacity_ok(&now, &after));
            prop_assert!(violations(&after).is_subset(&violations(&now)));
            prop_assert!(!had_reserve || !d.warnings.is_empty() || reserve_ok(&after));
            now = after;
        }
    }

    #[test]
    fn proposed_changes_really_work(c in gen_cluster(1..=5, 5, 1)) {
        let Some(g) = pending(&c).pop() else { return Ok(()) };
        let d = place(PlaceRequest { cluster: c.clone(), vms: Some(g.clone()) }).unwrap().decisions.remove(0);
        prop_assert!(!d.placed || d.changes.is_empty());
        for change in &d.changes {
            let mut c = c.clone();
            change.what.apply(&mut c);
            let again = place(PlaceRequest { cluster: c.clone(), vms: Some(g.clone()) }).unwrap().decisions.remove(0);
            prop_assert!(again.placed, "'{}' is not enough: {}", change.text, again.summary);
            accept(&mut c, &again);
            prop_assert!(reserve_ok(&c));
        }
    }

    #[test]
    fn maintenance_is_safe_at_every_step(c in gen_cluster(2..=5, 8, 0), at in any::<prop::sample::Index>(), reduced in any::<bool>()) {
        let i = at.index(c.nodes.len());
        let id = c.nodes[i].id.clone();
        let r = maintenance(MaintenanceRequest { cluster: c.clone(), node: id.clone(), allow_reduced_redundancy: reduced }).unwrap();
        prop_assert_eq!(r.accepted, r.reasons.is_empty());
        if !r.accepted {
            prop_assert!(r.steps.is_empty());
            return Ok(());
        }
        let mut now = c.clone();
        now.nodes[i].maintenance = true;
        // In reduced mode the node counts as a failure that already happened.
        now.nodes[i].online = !reduced;
        prop_assert!(reserve_ok(&now));
        for s in &r.steps {
            let mut after = now.clone();
            s.what.apply(&mut after);
            prop_assert!(after != now);
            prop_assert!(capacity_ok(&now, &after), "{}", s.text);
            prop_assert!(violations(&after).is_subset(&violations(&now)));
            prop_assert!(reserve_ok(&after), "{}", s.text);
            if let Step::MoveReplica { vm: v, .. } = &s.what {
                let on = |c: &Cluster| vm(c, *v).replicas_on.iter().map(|r| domain(&c.nodes[node(c, r)]).to_string()).collect::<BTreeSet<_>>();
                prop_assert_eq!(on(&after).len(), vm(&after, *v).replicas_on.len());
            }
            if let Step::MoveVms { vms, .. } = &s.what {
                prop_assert!(vms.iter().all(|v| vm(&after, *v).intent.movable));
            }
            now = after;
        }
        prop_assert!(now.vms.iter().all(|v| v.node.as_ref() != Some(&id)));
        for v in now.vms.iter().filter(|v| v.replicas_on.contains(&id)) {
            prop_assert!(reduced && r.reduced.contains(&v.id));
            let alive = v.replicas_on.iter().map(|r| &now.nodes[node(&now, r)]).filter(|n| n.online && !n.maintenance).count();
            prop_assert!(alive * 2 > v.replicas_on.len());
        }
    }

    #[test]
    fn rebalance_is_safe_and_settles(c in gen_cluster(2..=5, 8, 0), min_gain in 1..40_000u32, max in prop::option::of(1..3usize)) {
        let ask = |c: &Cluster| rebalance(RebalanceRequest { min_spread: 50, min_gain, max_moves: max, ..RebalanceRequest::new(c.clone()) }).unwrap();
        let mut now = c.clone();
        let places = |c: &Cluster| c.vms.iter().map(|v| v.node.clone()).collect::<Vec<_>>();
        let mut seen = BTreeSet::from([places(&now)]);
        loop {
            let r = ask(&now);
            for s in &r.steps {
                let mut after = now.clone();
                s.what.apply(&mut after);
                prop_assert!(capacity_ok(&now, &after));
                prop_assert!(violations(&after).is_subset(&violations(&now)));
                prop_assert!(reserve_ok(&after));
                prop_assert!(seen.insert(places(&after)), "back and forth: a situation repeats");
                now = after;
            }
            if r.complete {
                let again = ask(&now);
                prop_assert!(again.steps.is_empty(), "the second call proposes {:?}", again.steps);
                break;
            }
        }
    }

    #[test]
    fn input_order_does_not_matter(
        (a, b) in gen_cluster(1..=5, 6, 2).prop_flat_map(|c| {
            let s = (Just(c.nodes.clone()).prop_shuffle(), Just(c.vms.clone()).prop_shuffle());
            (Just(c), s.prop_map(|(nodes, vms)| Cluster { nodes, vms }))
        })
    ) {
        let node = a.nodes[0].id.clone();
        let m = |c: &Cluster| maintenance(MaintenanceRequest { cluster: c.clone(), node: node.clone(), allow_reduced_redundancy: false });
        prop_assert_eq!(m(&a), m(&b));
        prop_assert_eq!(rebalance(RebalanceRequest::new(a.clone())), rebalance(RebalanceRequest::new(b.clone())));
        let p = |c: Cluster| place(PlaceRequest { cluster: c, vms: None });
        prop_assert_eq!(p(a.clone()), p(a.clone()));
        prop_assert_eq!(p(a), p(b));
    }
}

/// How often something solvable is rejected, compared with exhaustive search.
#[test]
fn false_rejections_against_brute_force() {
    let cases = cases(600);
    let mut rng = TestRunner::deterministic();
    let mut sample = |vms, pending| gen_cluster(2..=5, vms, pending).new_tree(&mut rng).unwrap().current();
    let healthy = |c: &mut Cluster| c.nodes.iter_mut().for_each(|n| (n.online, n.maintenance) = (true, false));

    let (mut possible, mut wrong) = (0, 0);
    for _ in 0..cases {
        let mut c = sample(6, 1);
        healthy(&mut c);
        let Some(g) = pending(&c).pop() else { continue };
        let ours = place(PlaceRequest { cluster: c.clone(), vms: Some(g.clone()) }).unwrap().decisions[0].placed;
        let brute = placeable(&c, &[g]);
        assert!(brute || !ours, "the engine accepts something impossible");
        possible += usize::from(brute);
        wrong += usize::from(brute && !ours);
    }
    println!("one VM or group: {wrong} false rejections out of {possible} solvable ({cases} cases)");
    assert!(possible > cases / 10 && wrong * 100 <= possible);

    let (mut possible, mut wrong) = (0, 0);
    for _ in 0..cases {
        let mut c = sample(3, 3);
        healthy(&mut c);
        let g = pending(&c);
        let ours = place(PlaceRequest { cluster: c.clone(), vms: None }).unwrap();
        // Replica repairs are not part of the comparison.
        let ours = ours.decisions.iter().filter(|d| g.iter().any(|g| g.contains(&d.vms[0]))).all(|d| d.placed);
        let brute = placeable(&c, &g);
        possible += usize::from(brute);
        wrong += usize::from(brute && !ours);
    }
    println!("whole batch: {wrong} false rejections out of {possible} solvable ({cases} cases)");
    assert!(possible > cases / 20 && wrong * 100 <= possible * 25);

    let (mut possible, mut wrong) = (0, 0);
    for _ in 0..cases {
        let mut c = sample(8, 0);
        healthy(&mut c);
        let id = c.nodes[0].id.clone();
        let ours = maintenance(MaintenanceRequest { cluster: c.clone(), node: id.clone(), allow_reduced_redundancy: false }).unwrap().accepted;
        let brute = drainable(&c, &id);
        assert!(brute || !ours, "the engine accepts an impossible maintenance");
        possible += usize::from(brute);
        wrong += usize::from(brute && !ours);
    }
    println!("maintenance: {wrong} false rejections out of {possible} solvable ({cases} cases)");
    assert!(possible > cases / 10 && wrong * 100 <= possible * 2);
}
