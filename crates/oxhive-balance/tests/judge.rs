//! Thousands of clusters and loads by chance: it ends, it improves, and it never breaks a rule or a protection.
//! What is checked is worked out here again from the machines, not taken from what it says.

use oxhive_balance::judge::{MARGIN, MEMORY_LIMIT, Machine, Node, Picture, Proposal, Reason, Waiting, judge, kept_off};
use oxhive_balance::model::{Check, Pause, Used};
use oxhive_ha::model::Settings;
use oxhive_ha::plan::{self, Key, Load, Site, World};
use oxhive_placement::promise::{Memory, taken};
use oxhive_placement::rules::{Book, Kind, Rule};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn to(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn part(&mut self) -> f64 {
        self.to(10_000) as f64 / 10_000.0
    }
}

/// Processors, and memory with what each QEMU takes.
fn taken_on(w: &World, node: u64) -> (u64, u64) {
    w.machines.values().filter(|m| m.node == Some(node)).fold((0, 0), |a, m| (a.0 + m.cpu, a.1 + taken(m.memory_mib, m.maps)))
}

fn for_them(s: &Site) -> u64 {
    s.for_machines.as_ref().map_or(s.memory_mib, |m| m.mib)
}

fn picture(seed: u64) -> Picture {
    let mut r = Rng(seed);
    let count = 2 + r.to(7);
    let busy = 0.3 + r.part();
    let mut world = World::default();
    let (mut nodes, mut machines, mut waiting) = (BTreeMap::new(), vec![], vec![]);
    for n in 1..=count {
        let (cores, memory) = ([4, 8, 16, 32][r.to(4) as usize], [16, 32, 64, 128][r.to(4) as usize] * 1024);
        let closed = (r.to(12) == 0).then(|| "it is in maintenance".to_string());
        world.nodes.insert(n, Site { name: format!("n{n}"), cpu: cores, memory_mib: memory, for_machines: (n % 2 == 0).then(|| Memory { mib: memory / 16 * 15, rest: String::new() }), closed });
        nodes.insert(n, Node { cores: cores as f64, memory_mib: memory as f64, used: None, disk_ms: None });
    }
    for id in 0..r.to(count * 8) as u32 {
        let node = if r.to(2) == 0 { 1 + r.to(count.min(2)) } else { 1 + r.to(count) };
        let (cpu, memory) = (1 + r.to(8), 512 * (1 + r.to(24)));
        let site = &world.nodes[&node];
        let maps = u64::from(id % 4) * 16;
        let has = taken_on(&world, node);
        if has.1 + taken(memory, maps) > for_them(site) || has.0 + cpu > site.cpu * 4 {
            continue;
        }
        let protected = r.to(3) == 0;
        let key = if protected { Key::Protected(id) } else { Key::Other(node, id) };
        let off = protected && r.to(12) == 0;
        let identity = format!("i{id}");
        world.machines.insert(key, Load { identity: identity.clone(), cpu, memory_mib: memory, maps, node: (!off).then_some(node), moving: None, promise: Default::default() });
        if off {
            waiting.push(Waiting { id, name: format!("m{id}") });
            continue;
        }
        let (c, m) = (cpu as f64 * (r.part() * busy).min(1.0), memory as f64 * (0.3 + 0.7 * r.part()));
        let now = (0.7 + 0.6 * r.part()).min(cpu as f64 / c.max(1e-6));
        let asked: Vec<u64> = (1..=count).filter(|_| r.to(3) == 0).collect();
        let checks = asked.into_iter().map(|n| (n, Check { no: if r.to(4) == 0 { "no".into() } else { String::new() }, disks_mib: r.to(3) * 20_000, nfs: false, people: None })).collect::<Vec<_>>();
        machines.push(Machine {
            key, id, identity, name: format!("m{id}"), node, memory_mib: memory, checks: checks.into_iter().collect(),
            used: (r.to(15) > 0).then_some(Used { cpu: [c, c * now], memory: [m, m] }),
            fixed: (r.to(10) == 0).then(|| "it rests".to_string()),
            spared: None,
        });
    }
    for (n, x) in &mut nodes {
        let own = [r.part() * 0.1 * x.cores, 1500.0];
        let sum = |f: fn(&Used, usize) -> f64, k| machines.iter().filter(|m| m.node == *n).filter_map(|m| m.used.as_ref()).map(|u| f(u, k)).sum::<f64>();
        let cpu = [0, 1].map(|k| (sum(|u, k| u.cpu[k], k) + own[0]).min(x.cores));
        let memory = [0, 1].map(|k| (sum(|u, k| u.memory[k], k) + own[1]).min(x.memory_mib));
        x.used = (r.to(15) > 0).then_some(Used { cpu, memory });
    }
    let all: Vec<String> = world.machines.values().map(|m| m.identity.clone()).collect();
    if all.len() > 1 {
        for i in 0..r.to(5) {
            let kind = [Kind::Together, Kind::Apart, Kind::Only, Kind::Never][r.to(4) as usize];
            let mut who = BTreeMap::new();
            while who.len() < 2 || r.to(3) == 0 && who.len() < all.len() {
                let m = &all[r.to(all.len() as u64) as usize];
                who.insert(m.clone(), m.clone());
            }
            let nodes = if matches!(kind, Kind::Only | Kind::Never) { (0..1 + r.to(2)).map(|_| 1 + r.to(count)).collect() } else { BTreeSet::new() };
            world.rules.rules.push(Rule { id: format!("r{i}"), name: format!("r{i}"), kind, must: r.to(2) == 0, machines: who, nodes });
        }
        assert_eq!(world.rules.valid(), Ok(()));
    }
    let mut can_start = world.machines.keys().filter_map(|k| if let Key::Protected(id) = k { Some(*id) } else { None })
        .flat_map(|id| (1..=count).map(move |n| (id, n))).map(|k| (k, if r.to(6) == 0 { Err("no disk".into()) } else { Ok(()) })).collect::<BTreeMap<_, _>>();
    // By chance alone hardly any machine is kept off by a rule: some can only start where one is that they are to be apart from.
    if r.to(3) == 0 && let Some(w) = waiting.first() && !machines.is_empty() {
        let m = &machines[r.to(machines.len() as u64) as usize];
        let who = [format!("i{}", w.id), m.identity.clone()].map(|i| (i.clone(), i)).into();
        world.rules.rules.push(Rule { id: "off".into(), name: "off".into(), kind: Kind::Apart, must: true, machines: who, nodes: BTreeSet::new() });
        assert_eq!(world.rules.valid(), Ok(()));
        (1..=count).filter(|n| *n != m.node).for_each(|n| drop(can_start.insert((w.id, n), Err("no disk".into()))));
        can_start.insert((w.id, m.node), Ok(()));
    }
    Picture { nodes, machines, waiting, world, can_start, settings: Settings::default(), limit: 80.0, dismissed: BTreeSet::new(), pauses: BTreeMap::new() }
}

#[test]
fn a_rule_that_keeps_one_off_is_told_before_the_nodes_say_whether_they_could_start_it() {
    let mut world = World::default();
    for n in 1..=3 {
        world.nodes.insert(n, Site { name: format!("n{n}"), cpu: 4, memory_mib: 16384, for_machines: None, closed: None });
    }
    let nodes = (1..=3).map(|n| (n, Node { cores: 4.0, memory_mib: 16384.0, used: None, disk_ms: None })).collect();
    world.machines.insert(Key::Protected(7), Load { identity: "i7".into(), cpu: 1, memory_mib: 1024, maps: 0, node: Some(1), moving: None, promise: Default::default() });
    let one = Machine { key: Key::Protected(7), id: 7, identity: "i7".into(), name: "m7".into(), node: 1, memory_mib: 1024, checks: BTreeMap::new(), used: None, fixed: None, spared: None };
    world.rules.rules.push(Rule { id: "r".into(), name: "r".into(), kind: Kind::Only, must: true, machines: [("i7".to_string(), "m7".to_string())].into(), nodes: [1].into() });
    let mut p = Picture { nodes, machines: vec![one], waiting: vec![], world, can_start: BTreeMap::new(), settings: Settings::default(), limit: 80.0, dismissed: BTreeSet::new(), pauses: BTreeMap::new() };
    let said = kept_off(&p);
    assert!(said.len() == 1 && said[0].contains("If n1 failed, m7 would stay off"), "{said:?}");
    // It is not because of the rule if no other node could start it.
    p.can_start = [2, 3].map(|n| ((7, n), Err("no disk".to_string()))).into();
    assert!(kept_off(&p).is_empty());
    p.can_start.clear();
    p.world.rules.rules[0].nodes = [1, 2].into();
    assert!(kept_off(&p).is_empty());
}

/// Points over the limits of each node that something is known of.
fn over(p: &Picture) -> BTreeMap<u64, f64> {
    p.nodes.iter().filter(|(n, _)| p.world.nodes[n].closed.is_none()).filter_map(|(n, x)| {
        let u = x.used?;
        let of = |v: [f64; 2], whole: f64, limit: f64| (v[0].min(v[1]) / whole * 100.0 - limit).max(0.0);
        Some((*n, of(u.cpu, x.cores, p.limit) + of(u.memory, x.memory_mib, MEMORY_LIMIT)))
    }).collect()
}

fn distance(p: &Picture) -> u64 {
    p.world.rules.distance(&|i| p.machines.iter().find(|m| m.identity == i).map(|m| m.node))
}

fn exposed(p: &Picture) -> BTreeSet<(u32, u64)> {
    let ids: Vec<u32> = p.world.machines.keys().filter_map(|k| if let Key::Protected(id) = k { Some(*id) } else { None }).collect();
    plan::exposed(&p.world, &ids, &p.settings, &|id, n| p.can_start[&(id, n)].clone()).into_iter().collect()
}

/// As if it had been done.
fn apply(p: &mut Picture, x: &Proposal) {
    for s in &x.steps {
        let m = p.machines.iter_mut().find(|m| m.identity == s.identity).unwrap();
        assert_eq!((m.node, m.protected()), (s.from, s.protected));
        assert!(m.fixed.is_none(), "{} was to stay: {x:?}", m.name);
        assert!(m.checks.get(&s.to).is_none_or(|c| c.no.is_empty()), "it was already known that it cannot: {x:?}");
        for n in [s.from, s.to] {
            assert!(p.world.nodes[&n].closed.is_none() && p.nodes[&n].used.is_some(), "with a node of which nothing is known: {x:?}");
        }
        let u = m.used.expect("what is not measured is not moved");
        m.node = s.to;
        p.world.put(m.key, s.to);
        for k in 0..2 {
            let from = p.nodes.get_mut(&s.from).unwrap().used.as_mut().unwrap();
            (from.cpu[k], from.memory[k]) = ((from.cpu[k] - u.cpu[k]).max(0.0), (from.memory[k] - u.memory[k]).max(0.0));
            let to = p.nodes.get_mut(&s.to).unwrap().used.as_mut().unwrap();
            (to.cpu[k], to.memory[k]) = (to.cpu[k] + u.cpu[k], to.memory[k] + u.memory[k]);
        }
        let site = &p.world.nodes[&s.to];
        let has = taken_on(&p.world, s.to);
        assert!(has.0 <= site.cpu * 4 && has.1 <= for_them(site), "it does not fit: {x:?}");
    }
}

#[test]
fn it_ends_improves_and_breaks_nothing() {
    let count: u64 = std::env::var("OXHIVE_BALANCE_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(5_000);
    let (mut moves, mut kinds, mut hot, mut solved, mut rules, mut met, mut longest) = (0, [0; 3], 0, 0, 0, 0, 0);
    for seed in 1..=count {
        let mut p = picture(seed);
        let first = (over(&p), distance(&p));
        let whole = judge(&p, usize::MAX);
        let mut worked = BTreeSet::new();
        let mut done = 0;
        while let Some(x) = judge(&p, 1).proposals.into_iter().next() {
            let (o, d, e) = (over(&p), distance(&p), exposed(&p));
            apply(&mut p, &x);
            let (o2, d2, e2) = (over(&p), distance(&p), exposed(&p));
            assert_eq!(whole.proposals.get(done).map(|w| &w.steps), Some(&x.steps), "seed {seed}: the plan was another");
            assert!(d2 <= d, "seed {seed}: a rule is worse: {x:?}");
            assert!(o2.iter().all(|(n, v)| *v <= o[n] + 1e-6), "seed {seed}: it moves the problem to another node: {x:?}");
            match x.reason {
                Reason::Rule => assert!(d2 < d, "seed {seed}: no rule is better: {x:?}"),
                Reason::Work => {
                    let (from, to) = (x.steps[0].from, x.steps[0].to);
                    assert!(o2[&from] < o[&from], "seed {seed}: it does not help: {x:?}");
                    let (u, n) = (p.nodes[&to].used.unwrap(), &p.nodes[&to]);
                    assert!(u.cpu.iter().all(|c| c / n.cores * 100.0 <= p.limit - MARGIN + 1e-6), "seed {seed}: too close to the limit: {x:?}");
                    assert!(worked.insert(x.steps[0].identity.clone()), "seed {seed}: the same machine twice: {x:?}");
                }
                Reason::Start => {}
            }
            let off: BTreeSet<u32> = p.waiting.iter().map(|w| w.id).collect();
            let worse: Vec<_> = e2.difference(&e).filter(|(id, _)| !(x.reason == Reason::Start && off.contains(id))).collect();
            assert!(worse.is_empty(), "seed {seed}: worse protected: {worse:?}, {x:?}");
            moves += x.steps.len();
            kinds[x.reason as usize] += 1;
            done += 1;
            assert!(done <= 200, "seed {seed}: it does not end");
            if x.reason == Reason::Start {
                break;
            }
        }
        longest = longest.max(done);
        let end = (over(&p), distance(&p));
        hot += first.0.values().filter(|v| **v > 0.0).count();
        solved += first.0.iter().filter(|(n, v)| **v > 0.0 && end.0[n] == 0.0).count();
        rules += usize::from(first.1 > 0);
        met += usize::from(first.1 > 0 && end.1 == 0);
        if first.1 == 0 && first.0.values().all(|v| *v == 0.0) {
            assert!(whole.proposals.iter().all(|x| x.reason == Reason::Start), "seed {seed}: nothing was wrong");
        }
    }
    println!("{count} clusters: {moves} moves (for rules, to start another, for work: {kinds:?}), at most {longest} in one");
    println!("nodes with too much work: {hot}, solved {solved}. Clusters with rules not met: {rules}, all met in {met}");
    assert!(moves as u64 > count / 10 && kinds.iter().all(|k| *k > 0) && solved > 0 && met > 0, "a test in which nothing happens proves nothing");
}

fn small() -> Picture {
    let mut world = World::default();
    let mut nodes = BTreeMap::new();
    for n in 1..=3 {
        world.nodes.insert(n, Site { name: format!("n{n}"), cpu: 10, memory_mib: 100_000, for_machines: None, closed: None });
        nodes.insert(n, Node { cores: 10.0, memory_mib: 100_000.0, used: Some(Used::default()), disk_ms: None });
    }
    Picture { nodes, machines: vec![], waiting: vec![], world, can_start: BTreeMap::new(), settings: Settings::default(), limit: 80.0, dismissed: BTreeSet::new(), pauses: BTreeMap::new() }
}

fn add(p: &mut Picture, id: u32, node: u64, cpu: f64, protected: bool) {
    let key = if protected { Key::Protected(id) } else { Key::Other(node, id) };
    let identity = format!("i{id}");
    p.world.machines.insert(key, Load { identity: identity.clone(), cpu: 4, memory_mib: 4000, maps: 0, node: Some(node), moving: None, promise: Default::default() });
    let used = Used { cpu: [cpu; 2], memory: [4000.0; 2] };
    let n = p.nodes.get_mut(&node).unwrap().used.as_mut().unwrap();
    for k in 0..2 {
        (n.cpu[k], n.memory[k]) = (n.cpu[k] + cpu, n.memory[k] + 4000.0);
    }
    p.machines.push(Machine { key, id, identity, name: format!("m{id}"), node, memory_mib: 4000, used: Some(used), fixed: None, spared: None, checks: BTreeMap::new() });
    (1..=3).for_each(|n| drop(p.can_start.insert((id, n), Ok(()))));
}

fn rule(kind: Kind, must: bool, who: &[u32], nodes: &[u64]) -> Rule {
    Rule { id: "r".into(), name: "R".into(), kind, must, machines: who.iter().map(|i| (format!("i{i}"), format!("m{i}"))).collect(), nodes: nodes.iter().copied().collect() }
}

#[test]
fn it_says_what_is_wrong_what_is_gained_and_what_it_costs() {
    let mut p = small();
    for (id, cpu) in [(1, 4.0), (2, 3.0), (3, 2.0)] {
        add(&mut p, id, 1, cpu, id == 3);
    }
    let v = judge(&p, 5);
    // The one that is enough and no more is asked of the others.
    assert_eq!(v.proposals.len(), 1, "{v:?}");
    let x = &v.proposals[0];
    assert!(x.wrong.contains("n1 has used 90 % of its processor for the last hour"), "{}", x.wrong);
    assert!(x.gains.contains("goes down to about") && x.costs.contains("49 s in all, copying the memory"), "{} {}", x.gains, x.costs);
    // Without having seen any, it does not promise a pause.
    assert!(x.costs.contains("How long is not known yet") && x.steps[0].pause.is_none(), "{}", x.costs);
    let pause = |m: Option<&str>, to: &str, ms, at| Pause { machine: m.map(Into::into), to: to.into(), ms, at, took: None, mib: None };
    let to = format!("n{}", x.steps[0].to);
    let other = if to == "n2" { "n3" } else { "n2" };
    for (pauses, said, ms) in [
        (vec![pause(None, other, 900, 1)], "up to 0.9 s in the last moves from n1.", 900),
        (vec![pause(None, other, 900, 1), pause(None, &to, 210, 2)], "up to 0.3 s in the last moves from n1 to n", 210),
        (vec![pause(Some(&x.steps[0].identity), other, 1191, 1), pause(None, &to, 210, 2)], "its last move stopped it for 1.2 s.", 1191),
    ] {
        p.pauses = [(1, pauses)].into();
        let x = &judge(&p, 1).proposals[0];
        assert!(x.costs.contains(said) && x.steps[0].pause == Some(ms), "{}", x.costs);
    }
    // The bad case of that way counts, also if the last move of this one went better.
    p.pauses = [(1, vec![pause(None, &to, 4056, 1), pause(Some(&x.steps[0].identity), other, 342, 2)])].into();
    assert_eq!(judge(&p, 1).proposals[0].steps[0].pause, Some(4056));
    let last = |i: &str| Pause { took: Some(5000), ..pause(Some(i), other, 200, 1) };
    p.pauses = [(1, ["i1", "i2", "i3"].map(last).into())].into();
    // What it took is said apart from what is expected, and a slow drive too.
    let said = |p: &Picture| judge(p, 1).proposals[0].costs.clone();
    assert!(said(&p).contains(" took 84 minutes.") && !said(&p).contains("each write"), "{}", said(&p));
    p.nodes.get_mut(&1).unwrap().disk_ms = Some(880);
    assert!(said(&p).contains("each write takes 0.88 s on n1."), "{}", said(&p));
    p.nodes.get_mut(&1).unwrap().disk_ms = Some(249);
    assert!(!said(&p).contains("each write"), "{}", said(&p));
    p.pauses.clear();
    // One that a move stops for too long is not moved for work, nor for a preference.
    let who = p.machines.iter().position(|m| m.identity == x.steps[0].identity).unwrap();
    let mut q = p.clone();
    q.machines[who].spared = Some("too long".into());
    assert!(judge(&q, 5).proposals.iter().all(|y| y.steps[0].identity != x.steps[0].identity));
    for must in [false, true] {
        q.world.rules.rules = vec![rule(Kind::Never, must, &[q.machines[who].id], &[1])];
        let asked = judge(&q, 1).proposals.first().is_some_and(|y| y.reason == Reason::Rule);
        assert_eq!(asked, must);
    }
    // Only for the last ten minutes, or not any more: it is left alone.
    for k in 0..2 {
        let mut p = p.clone();
        p.nodes.get_mut(&1).unwrap().used.as_mut().unwrap().cpu[k] = 5.0;
        assert_eq!(judge(&p, 5).proposals, []);
    }
    // Uneven, but nobody is short of anything.
    p.limit = 95.0;
    assert_eq!(judge(&p, 5), Default::default());
}

#[test]
fn what_has_no_solution_is_explained() {
    let mut p = small();
    add(&mut p, 1, 1, 9.0, false);
    let v = judge(&p, 5);
    assert!(v.proposals.is_empty() && v.stuck[0].why[0].contains("m1 to n2: its processor would be too close to the limit"), "{v:?}");
    let mut p = small();
    add(&mut p, 1, 1, 5.0, false);
    add(&mut p, 2, 1, 4.0, false);
    p.machines.iter_mut().for_each(|m| m.fixed = Some("somebody moved it today".into()));
    let v = judge(&p, 5);
    assert!(v.proposals.is_empty() && v.stuck[0].why[0].contains("somebody moved it today"), "{v:?}");
}

#[test]
fn rules_are_met_one_by_one_or_all_together() {
    let mut p = small();
    (1..=3).for_each(|i| add(&mut p, i, 1, 1.0, false));
    p.world.rules = Book { rules: vec![rule(Kind::Apart, true, &[1, 2, 3], &[])] };
    let v = judge(&p, 9);
    assert_eq!((v.proposals.len(), v.stuck.len()), (2, 0), "{v:?}");
    assert!(v.proposals[0].gains.contains("nearer") && v.proposals[1].gains.contains("is met"));
    // Those that go together leave together where one of them may not be.
    let mut two = rule(Kind::Never, true, &[1], &[1]);
    (two.id, two.name) = ("s".into(), "S".into());
    p.world.rules = Book { rules: vec![rule(Kind::Together, true, &[1, 2, 3], &[]), two] };
    let v = judge(&p, 9);
    assert_eq!((v.proposals.len(), v.proposals[0].steps.len(), v.stuck.len()), (1, 3, 0), "{v:?}");
}

#[test]
fn it_says_that_another_move_may_follow() {
    let mut p = small();
    (1..=2).for_each(|i| add(&mut p, i, i.into(), 1.0, false));
    // The first may only be where the second is.
    let (mut soft, hard) = (rule(Kind::Apart, false, &[1, 2], &[]), rule(Kind::Only, true, &[1], &[2]));
    (soft.id, soft.name) = ("s".into(), "S".into());
    p.world.rules = Book { rules: vec![soft, hard] };
    let v = judge(&p, 9);
    assert_eq!(v.proposals.iter().map(|x| &x.steps[0].name[..]).collect::<Vec<_>>(), ["m1", "m2"], "{v:?}");
    assert!(v.proposals[0].gains.ends_with("“R” is met. But the rule “S” stops being met, and another move may follow."), "{v:?}");
    assert!(v.proposals[1].gains.ends_with("“S” is met."), "{v:?}");
}

#[test]
fn one_move_is_enough_for_two_rules_that_are_known_at_once() {
    let mut p = small();
    (1..=2).for_each(|i| add(&mut p, i, 1, 1.0, false));
    let (mut soft, hard) = (rule(Kind::Apart, false, &[1, 2], &[]), rule(Kind::Never, true, &[1], &[1]));
    (soft.id, soft.name) = ("s".into(), "S".into());
    for rules in [vec![soft.clone(), hard.clone()], vec![hard, soft]] {
        p.world.rules = Book { rules };
        let v = judge(&p, 9);
        assert_eq!(v.proposals.iter().map(|x| &x.steps[0].name[..]).collect::<Vec<_>>(), ["m1"], "{v:?}");
    }
}

#[test]
fn it_makes_way_for_one_that_a_rule_keeps_off() {
    let mut p = small();
    add(&mut p, 1, 1, 1.0, true);
    add(&mut p, 2, 2, 1.0, true);
    // The second one can only start where the first one is.
    p.machines.pop();
    p.world.machines.get_mut(&Key::Protected(2)).unwrap().node = None;
    p.waiting.push(Waiting { id: 2, name: "m2".into() });
    p.can_start.insert((2, 2), Err("no disk".into()));
    p.can_start.insert((2, 3), Err("no disk".into()));
    assert_eq!(judge(&p, 5).proposals, []);
    p.world.rules = Book { rules: vec![rule(Kind::Apart, true, &[1, 2], &[])] };
    let v = judge(&p, 5);
    assert_eq!((v.proposals.len(), v.proposals[0].reason, v.proposals[0].steps[0].id), (1, Reason::Start, 1), "{v:?}");
    // Even one that a move stops for long, and then it says why.
    p.machines[0].spared = Some("its last move stopped it for 1.2 s".into());
    let v = judge(&p, 5);
    assert!(v.proposals.len() == 1 && v.proposals[0].gains.contains("1.2 s. It is moved all the same"), "{v:?}");
}

#[test]
fn a_protected_machine_is_not_left_without_anywhere_to_start() {
    let mut p = small();
    add(&mut p, 1, 1, 5.0, false);
    add(&mut p, 2, 1, 4.0, false);
    // If the third node fails, this one can only start on the second.
    add(&mut p, 3, 3, 0.1, true);
    p.can_start.insert((3, 1), Err("no disk".into()));
    p.machines[..2].iter_mut().for_each(|m| drop(m.checks.insert(3, Check { no: "no disk".into(), ..Default::default() })));
    assert_eq!(judge(&p, 5).proposals.len(), 1);
    // There is room there for one, but not for both.
    p.world.nodes.get_mut(&2).unwrap().memory_mib = 6000;
    let v = judge(&p, 5);
    assert!(v.proposals.is_empty() && v.stuck[0].why.iter().any(|w| w.contains("then m3 would have nowhere to start if n3 failed")), "{v:?}");
}

/// Both count what QEMU takes, the maps of the disks, and what the node keeps for itself.
#[test]
fn it_advises_no_node_where_high_availability_would_be_short_of_memory() {
    let bare = 2 * 4000;
    for (maps, spare) in [(0, 0), (32, 0), (0, 1), (32, 1), (32, 64)] {
        let mut p = small();
        add(&mut p, 1, 1, 5.0, false);
        add(&mut p, 2, 1, 4.0, false);
        add(&mut p, 3, 2, 0.1, false);
        p.machines[..2].iter_mut().for_each(|m| drop(m.checks.insert(3, Check { no: "no disk".into(), ..Default::default() })));
        p.world.machines.values_mut().for_each(|m| m.maps = maps);
        let mib = 2 * taken(4000, maps) - spare;
        assert!(mib > bare, "with what they were assigned alone it would fit");
        p.world.nodes.get_mut(&2).unwrap().for_machines = Some(Memory { mib, rest: String::new() });
        let v = judge(&p, 5);
        let mut then = p.world.clone();
        then.put(Key::Other(1, 1), 2);
        assert_eq!((v.proposals.len(), then.beyond(2).is_none()), if spare == 0 { (1, true) } else { (0, false) }, "{maps} {spare} {v:?}");
        assert!(spare == 0 || v.stuck[0].why.iter().any(|w| w.contains("its memory does not fit there with that of the others and what their QEMU take")), "{v:?}");
    }
}

#[test]
fn nothing_leaves_a_node_of_which_nothing_is_known() {
    let mut p = small();
    add(&mut p, 1, 1, 1.0, false);
    p.world.rules = Book { rules: vec![rule(Kind::Never, true, &[1], &[1])] };
    assert_eq!(judge(&p, 5).proposals.len(), 1);
    p.nodes.get_mut(&1).unwrap().used = None;
    let v = judge(&p, 5);
    assert!(v.proposals.is_empty() && v.stuck[0].why.iter().any(|w| w.contains("n1: there is no recent news")), "{v:?}");
}

/// What moves took besides copying is learned for each way, and the most is what counts.
#[test]
fn how_long_it_takes_is_learned_from_the_last_moves_of_that_way() {
    let mut p = small();
    for (id, cpu) in [(1, 4.0), (2, 3.0), (3, 2.0)] {
        add(&mut p, id, 1, cpu, false);
    }
    let went = |to: &str, took, mib, at| Pause { machine: None, to: to.into(), ms: 200, at, took: Some(took), mib };
    let both = |some: &[(u64, Option<u64>)]| -> Vec<Pause> { ["n2", "n3"].iter().flat_map(|n| some.iter().enumerate().map(move |(at, (took, mib))| went(n, *took, *mib, at as u64))).collect() };
    let asked = |p: &Picture| {
        let x = judge(p, 1).proposals.remove(0);
        (x.steps[0].least, x.steps[0].seconds, x.costs)
    };
    let (least, most, said) = asked(&p);
    assert_eq!((least, most), (None, 49));
    assert!(said.starts_with("At least 49 s in all, copying the memory over the network. Nothing has been moved between these nodes yet."), "{said}");
    // 1100 MiB are 10 s: 10 s and 40 s besides. This one copies 4000 MiB.
    let seen = [(20, Some(1100)), (50, Some(1100))];
    p.pauses = [(1, both(&seen))].into();
    let (least, most, said) = asked(&p);
    assert_eq!((least, most), (Some(46), 77));
    assert!(said.starts_with("Between 46 and 77 s in all, copying the memory over the network."), "{said}");
    // The way back says nothing of this one.
    p.pauses = [(2, vec![went("n1", 50, Some(1100), 1)]), (3, vec![went("n1", 50, Some(1100), 1)])].into();
    assert_eq!(asked(&p).0, None);
    // Without knowing what it copied, neither.
    p.pauses = [(1, both(&[(50, None)]))].into();
    let (least, most, said) = asked(&p);
    assert_eq!((least, most), (None, 49));
    assert!(said.contains("No move like this one has been seen between these nodes yet."), "{said}");
    // A network ten times as fast: 11000 MiB, that are 100 s, in 10.
    p.pauses = [(1, both(&[(10, Some(11_000))]))].into();
    assert_eq!((asked(&p).0, asked(&p).1), (Some(3), 4));
    // Only the last five count.
    p.pauses = [(1, both(&[&[(600, Some(1100))][..], &[(20, Some(1100)); 5]].concat()))].into();
    assert_eq!((asked(&p).0, asked(&p).1), (Some(46), 47));
    p.pauses = [(1, both(&[&[(20, Some(1100)); 5][..], &[(600, Some(1100))]].concat()))].into();
    // Then it is too long to be worth it, or almost: it is said as it is.
    assert!(asked(&p).2.starts_with("Between 46 s and 11 minutes in all"), "{}", asked(&p).2);
    // Of a copy much longer than all of those, only the least that it can be is known.
    p.pauses = [(1, both(&seen))].into();
    p.machines.iter_mut().for_each(|m| m.checks = (2..=3).map(|n| (n, Check { disks_mib: 20_000, ..Default::default() })).collect());
    let (least, most, said) = asked(&p);
    assert_eq!((least, most), (None, 259));
    assert!(said.starts_with("At least 5 minutes in all") && said.contains("No move like this one"), "{said}");
}
