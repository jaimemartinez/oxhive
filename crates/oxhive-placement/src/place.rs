//! Placement: hard constraints, integer scoring and explanation.
use crate::model::*;
use crate::pack::Budget;
use crate::reason::*;
use crate::state::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Beyond this no changes are searched for: each search repeats the decision many times.
const MAX_CHANGE_SEARCHES: usize = 20;
const MAX_ALTERNATIVES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceRequest {
    pub cluster: Cluster,
    /// VMs to place. If missing, all those without a node or lacking replicas.
    /// Including a VM whose node is offline means recovering it: the caller guarantees
    /// that it no longer runs there.
    #[serde(default)]
    pub vms: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlaceReply {
    /// One per group of inseparable VMs, in the order they were decided. Each one assumes
    /// that the previous ones are applied.
    pub decisions: Vec<Decision>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub vms: Vec<u32>,
    pub placed: bool,
    pub node: Option<String>,
    /// All replicas of each VM, both existing and new.
    pub replicas: BTreeMap<u32, Vec<String>>,
    pub summary: String,
    pub score: i64,
    pub factors: Vec<Factor>,
    /// The next best nodes by score (their reserve is not checked).
    pub runners_up: Vec<RunnerUp>,
    pub discarded: Vec<Discard>,
    /// Nodes unsuitable for a replica. Only when there was no room for all of them.
    pub replica_discarded: Vec<ReplicaDiscard>,
    /// What prevents placement, regardless of the node.
    pub blockers: Vec<Explained<Reason>>,
    /// Verified changes, each sufficient on its own, roughly from least to most costly.
    pub changes: Vec<Explained<Change>>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Factor {
    pub name: &'static str,
    /// From 0 to 1000.
    pub value: i64,
    pub weight: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerUp {
    pub node: String,
    pub score: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Discard {
    pub node: String,
    pub reasons: Vec<Explained<Reason>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplicaDiscard {
    pub vm: u32,
    pub node: String,
    pub reasons: Vec<Explained<Reason>>,
}

pub fn place(req: PlaceRequest) -> Result<PlaceReply, InputError> {
    let mut st = State::new(req.cluster)?;
    let missing = |st: &State, v: usize| {
        let vm = &st.input.vms[v];
        vm.disk_gib > 0 && st.replicas[v].len() < vm.intent.replicas as usize
    };
    let all = 0..st.input.vms.len();
    let chosen: BTreeSet<usize> = match &req.vms {
        None => all.filter(|v| st.pos[*v] == NONE || missing(&st, *v)).collect(),
        Some(ids) => {
            let mut set = BTreeSet::new();
            for id in ids {
                let v = st.input.vms.binary_search_by_key(id, |v| v.id);
                let v = v.map_err(|_| InputError(format!("VM {id} does not exist")))?;
                if st.pos[v] != NONE && st.online(st.pos[v]) && !missing(&st, v) {
                    return Err(InputError(format!("VM {id} is already placed")));
                }
                set.insert(v);
            }
            set
        }
    };
    let mut warnings: Vec<String> = (0..st.input.vms.len())
        .filter(|v| !chosen.contains(v) && !(st.data_available(*v) && st.data_survives(*v)))
        .map(|v| format!("VM {}: reduced redundancy, its replicas would not survive the promised failures", st.vm_id(v)))
        .collect();
    let overfull = (0..st.cap.len()).filter(|n| {
        st.free[*n].iter().any(|f| *f < 0) || st.disk_free[*n].values().any(|f| *f < 0)
    });
    warnings.extend(overfull.map(|n| format!("node '{}': already over capacity", st.node_id(n))));

    let mut units = BTreeMap::<usize, Vec<usize>>::new();
    for v in chosen {
        units.entry(st.group[v]).or_default().push(v);
    }
    let mut units: Vec<(usize, Vec<usize>)> = units.into_iter().collect();
    units.sort_by_key(|(g, vms)| {
        let priority = vms.iter().map(|v| st.input.vms[*v].priority).max();
        (std::cmp::Reverse(priority), st.rank[*g])
    });
    let mut searches = 0;
    let mut reserve_ok = false;
    let decisions = units
        .into_iter()
        .map(|(_, vms)| {
            let mut d = decide(&mut st, &vms, &mut reserve_ok);
            if !d.placed {
                searches += 1;
                if searches <= MAX_CHANGE_SEARCHES {
                    d.changes = changes(&st, &vms, &d).into_iter().map(Into::into).collect();
                    d.summary += &match d.changes.first() {
                        Some(c) => format!(" It would be enough to {}.", c.text),
                        None => " No single change was found that solves it.".into(),
                    };
                } else {
                    d.warnings.push("changes were not searched for: too many VMs without room in this request".into());
                }
            }
            d
        })
        .collect();
    Ok(PlaceReply { decisions, warnings })
}

/// Decides a whole group or nothing. If placed, updates the state. `reserve_ok` tells whether
/// the reserve of the current state was already checked, to avoid repeating it across a batch.
fn decide(st: &mut State, vms: &[usize], reserve_ok: &mut bool) -> Decision {
    let mut d = Decision { vms: st.ids(vms), ..Default::default() };
    let budget = &mut Budget::new();
    let mut hint = 0;
    let moving: Vec<usize> = vms.iter().copied().filter(|v| st.pos[*v] == NONE || !st.online(st.pos[*v])).collect();
    let group = st.groups[st.group[vms[0]]].clone();
    let promise = group.iter().map(|v| st.tolerate(*v).failures).max().unwrap_or(0);
    // After a failure the reserve is there to be spent: warn, but do not prevent the restart.
    let recovering = promise > 0 && !moving.is_empty() && moving.iter().all(|v| st.pos[*v] != NONE);

    let mut blockers = vec![];
    if !moving.is_empty() {
        for &v in &group {
            for &o in st.apart[v].iter().filter(|o| **o > v && group.contains(o)) {
                blockers.push(Reason::Contradiction { vm: st.vm_id(v), other: st.vm_id(o) });
            }
        }
    }
    for &v in vms {
        let vm = &st.input.vms[v];
        let needed = replicas_for(promise);
        if vm.disk_gib > 0 && vm.intent.replicas < needed && moving.contains(&v) && !recovering {
            blockers.push(Reason::TooFewReplicas { vm: vm.id, replicas: vm.intent.replicas, needed });
        }
        if !st.data_available(v) {
            blockers.push(Reason::DataUnavailable { vm: vm.id, alive: st.alive(v), total: st.replicas[v].len() });
        }
    }
    let before: Vec<_> = vms.iter().map(|v| st.replicas[*v].clone()).collect();
    if let Err((v, found, needed, discarded)) = add_replicas(st, vms, None) {
        blockers.push(Reason::TooFewDomains { vm: st.vm_id(v), found, needed });
        d.replica_discarded = discarded;
    } else {
        let risky: Vec<usize> = vms.iter().copied().filter(|v| !st.data_survives(*v)).collect();
        for v in risky {
            let r = Reason::DataAtRisk { vm: st.vm_id(v) };
            if recovering || !moving.contains(&v) {
                d.warnings.push(r.to_string());
            } else if !blockers.iter().any(|b| matches!(b, Reason::TooFewReplicas { .. })) {
                blockers.push(r);
            }
        }
    }
    restore(st, vms, &before);

    let mut target = None;
    if !moving.is_empty() {
        let unit = st.unit(&moving);
        let mut valid = vec![];
        for n in 0..st.cap.len() {
            let reasons = st.reasons(&unit, n);
            if reasons.is_empty() {
                let factors = score(st, &unit, n);
                valid.push((factors.iter().map(|f| f.value * f.weight).sum::<i64>(), n, factors));
            } else {
                d.discarded.push(Discard { node: st.node_id(n), reasons: reasons.into_iter().map(Into::into).collect() });
            }
        }
        valid.sort_by_key(|(s, n, _)| (std::cmp::Reverse(*s), *n));
        if valid.is_empty() {
            blockers.push(Reason::NoNodeFits);
        } else if !recovering && !*reserve_ok {
            match st.check_reserve(budget, &mut hint) {
                Ok(()) => *reserve_ok = true,
                Err(mut r) => {
                    if let Reason::Reserve { already_broken, .. } = &mut r {
                        *already_broken = true;
                    }
                    blockers.push(r);
                }
            }
        }
        if blockers.is_empty() {
            let from: Vec<usize> = moving.iter().map(|v| st.pos[*v]).collect();
            let mut failed = vec![];
            for (i, (_, n, _)) in valid.iter().enumerate() {
                st.set_pos(&moving, *n);
                match st.check_reserve(budget, &mut hint) {
                    Ok(()) => {
                        target = Some(i);
                        *reserve_ok = true;
                        break;
                    }
                    Err(r) => failed.push((*n, r)),
                }
                moving.iter().zip(&from).for_each(|(v, p)| st.set_pos(&[*v], *p));
            }
            if target.is_none() && recovering {
                target = Some(0);
                *reserve_ok = false;
                st.set_pos(&moving, valid[0].1);
                d.warnings.push(format!("recovered by spending the reserve: {}", failed.remove(0).1));
            } else if target.is_none() {
                blockers.push(Reason::NoNodeFits);
            }
            d.discarded.extend(failed.into_iter().map(|(n, r)| Discard { node: st.node_id(n), reasons: vec![r.into()] }));
            d.discarded.sort_by(|a, b| a.node.cmp(&b.node));
        }
        if let Some(i) = target {
            let rest = valid.iter().enumerate().filter(|(j, (_, n, _))| {
                *j != i && !d.discarded.iter().any(|x| x.node == st.input.nodes[*n].id)
            });
            d.runners_up =
                rest.take(MAX_ALTERNATIVES).map(|(_, (s, n, _))| RunnerUp { node: st.node_id(*n), score: *s }).collect();
            let (s, n, f) = valid.swap_remove(i);
            (d.score, d.factors, d.node) = (s, f, Some(st.node_id(n)));
            target = Some(n);
        }
    } else {
        d.node = Some(st.node_id(st.pos[vms[0]]));
    }

    d.placed = blockers.is_empty();
    if d.placed {
        // Preferring the compute node; without that preference they are known to fit.
        if add_replicas(st, vms, target).is_err() {
            restore(st, vms, &before);
            let _ = add_replicas(st, vms, None);
        }
        d.replicas = vms.iter().map(|v| (st.vm_id(*v), st.input.vms[*v].replicas_on.clone())).collect();
        d.summary = format!("{} on '{}'.", list(&d.vms), d.node.as_deref().unwrap_or_default());
    } else {
        d.summary = format!("No room for {}: {}.", list(&d.vms), summary(&blockers, &d.discarded));
        d.blockers = blockers.into_iter().map(Into::into).collect();
    }
    d
}

fn summary(blockers: &[Reason], discarded: &[Discard]) -> String {
    let mut parts: Vec<String> = blockers.iter().map(|b| b.to_string()).collect();
    if blockers.contains(&Reason::NoNodeFits) {
        let mut count = BTreeMap::<&str, usize>::new();
        for r in discarded.iter().flat_map(|d| &d.reasons) {
            *count
                .entry(match r.what {
                    Reason::Offline => "offline",
                    Reason::Maintenance => "in maintenance",
                    Reason::Cpu { .. } => "short of CPU",
                    Reason::Memory { .. } => "short of memory",
                    Reason::Apart { .. } => "by separation",
                    Reason::Together { .. } => "by affinity",
                    _ => "by the failure reserve",
                })
                .or_default() += 1;
        }
        let count: Vec<_> = count.into_iter().map(|(k, n)| format!("{n} {k}")).collect();
        parts.push(if count.is_empty() { "there are no nodes".into() } else { format!("discarded nodes: {}", count.join(", ")) });
    }
    parts.join("; ")
}

fn restore(st: &mut State, vms: &[usize], before: &[Vec<usize>]) {
    for (v, old) in vms.iter().zip(before) {
        for n in st.replicas[*v].clone().into_iter().filter(|n| !old.contains(n)) {
            st.drop_replica(*v, n);
        }
    }
}

/// Why `n` cannot hold a new replica of `v`, `taken` being the domains in use.
pub(crate) fn replica_reasons(st: &State, v: usize, n: usize, taken: &[usize]) -> Vec<Reason> {
    let vm = &st.input.vms[v];
    let class = vm.intent.class.clone().unwrap_or_default();
    let mut out = vec![];
    if !st.online(n) {
        out.push(Reason::Offline);
    } else if !st.usable(n) {
        out.push(Reason::Maintenance);
    }
    match st.disk_free[n].get(&class) {
        None => out.push(Reason::NoClass { class }),
        Some(f) if *f < vm.disk_gib as i64 => {
            out.push(Reason::Storage { class, missing_gib: (vm.disk_gib as i64 - f) as u64 })
        }
        _ => {}
    }
    if taken.contains(&st.domain[n]) {
        out.push(Reason::DomainInUse { domain: st.domains[st.domain[n]].clone() });
    }
    out
}

/// Free space, in thousandths, for the class of `v`.
pub(crate) fn disk_room(st: &State, v: usize, n: usize) -> i64 {
    let class = st.input.vms[v].intent.class.as_ref().unwrap();
    let cap = st.input.nodes[n].storage_gib.get(class).copied().unwrap_or(0).max(1) as i64;
    st.disk_free[n].get(class).copied().unwrap_or(0) * 1000 / cap
}

type NoReplicas = (usize, usize, usize, Vec<ReplicaDiscard>);

/// Adds the missing replicas, each in a distinct domain and where there is most room.
/// If it cannot add them all, leaves the state as it was.
fn add_replicas(st: &mut State, vms: &[usize], prefer: Option<usize>) -> Result<(), NoReplicas> {
    let before: Vec<_> = vms.iter().map(|v| st.replicas[*v].clone()).collect();
    for &v in vms {
        let vm = &st.input.vms[v];
        if vm.disk_gib == 0 {
            continue;
        }
        let needed = (vm.intent.replicas as usize).saturating_sub(st.replicas[v].len());
        let taken: Vec<usize> = st.replicas[v].iter().map(|r| st.domain[*r]).collect();
        let (mut ok, mut discarded) = (vec![], vec![]);
        for n in 0..st.cap.len() {
            let r = replica_reasons(st, v, n, &taken);
            if r.is_empty() {
                ok.push(n);
            } else {
                let reasons = r.into_iter().map(Into::into).collect();
                discarded.push(ReplicaDiscard { vm: st.vm_id(v), node: st.node_id(n), reasons });
            }
        }
        ok.sort_by_key(|n| (Some(*n) != prefer, std::cmp::Reverse(disk_room(st, v, *n)), *n));
        let mut seen = BTreeSet::new();
        ok.retain(|n| seen.insert(st.domain[*n]));
        if ok.len() < needed {
            let found = ok.len();
            restore(st, vms, &before);
            return Err((v, found, needed, discarded));
        }
        ok[..needed].iter().for_each(|n| st.add_replica(v, *n));
    }
    Ok(())
}

/// Factors from 0 to 1000 with integer weights. They cannot override a hard constraint.
pub(crate) fn score(st: &State, u: &Unit, n: usize) -> Vec<Factor> {
    let load = st.load(n, u.need);
    let (met, all) = preferences(st, &u.vms, n);
    let disks: Vec<usize> = u.vms.iter().copied().filter(|v| st.input.vms[*v].disk_gib > 0).collect();
    let local = disks.iter().filter(|v| {
        let taken: Vec<usize> = st.replicas[**v].iter().map(|r| st.domain[*r]).collect();
        let more = st.replicas[**v].len() < st.input.vms[**v].intent.replicas as usize;
        st.replicas[**v].contains(&n) || more && replica_reasons(st, **v, n, &taken).is_empty()
    });
    let local = local.count();
    let ratio = |a: usize, b: usize| (a * 1000).checked_div(b).map_or(1000, |r| r as i64);
    vec![
        Factor {
            name: "headroom",
            value: (1000 - load).max(0),
            weight: 4,
            text: format!("would be at {}% usage", (load + 5) / 10),
        },
        Factor {
            name: "preferences",
            value: ratio(met, all),
            weight: 3,
            text: format!("meets {met} of {all} affinity or separation preferences"),
        },
        Factor {
            name: "locality",
            value: ratio(local, disks.len()),
            weight: 2,
            text: format!("{local} of {} VMs with a disk would have a replica on the same node", disks.len()),
        },
    ]
}

/// Met and total preferences of `vms` if they ran on `n`. Those pointing to VMs without a node do not count.
pub(crate) fn preferences(st: &State, vms: &[usize], n: usize) -> (usize, usize) {
    let (mut met, mut all) = (0, 0);
    for v in vms {
        for (list, together) in [(&st.soft_together[*v], true), (&st.soft_apart[*v], false)] {
            for o in list {
                let p = if vms.contains(o) { n } else { st.pos[*o] };
                if p != NONE {
                    all += 1;
                    met += usize::from((p == n) == together);
                }
            }
        }
    }
    (met, all)
}

/// Searches for single changes that suffice. Each is applied to a copy and decided again, so
/// none is a guess. Free ones come first.
fn changes(st: &State, vms: &[usize], d: &Decision) -> Vec<Change> {
    let works = |c: &Change| {
        let mut input = st.input.clone();
        c.apply(&mut input);
        State::new(input).is_ok_and(|mut s| {
            // Adding nodes does not alter the VM order: the indices remain valid.
            decide(&mut s, vms, &mut false).placed
        })
    };
    let mut out = vec![];
    let contradiction = d.blockers.iter().any(|b| matches!(b.what, Reason::Contradiction { .. }));

    let idle = st.input.nodes.iter().filter(|n| n.online && n.maintenance);
    out.extend(idle.map(|n| Change::EndMaintenance { node: n.id.clone() }).take(5).find(&works));

    let grown = (!contradiction).then(|| grow(st, vms, &works)).flatten();
    out.extend(grown);

    let group = &st.groups[st.group[vms[0]]];
    let pairs = group.iter().flat_map(|v| st.apart[*v].iter().map(move |o| (*v, *o)));
    out.extend(pairs.map(|(v, o)| Change::PreferApart { vm: st.vm_id(v), other: st.vm_id(o) }).take(8).find(&works));

    let promise = group.iter().map(|v| st.tolerate(*v).failures).max().unwrap_or(0);
    let intents = vms.iter().flat_map(|v| {
        let vm = &st.input.vms[*v];
        let t = vm.intent.tolerate;
        let full = (vm.intent.replicas < replicas_for(promise)).then_some((replicas_for(promise), t));
        let less = (0..t.failures).rev().flat_map(move |f| {
            let t = Tolerate { failures: f, ..t };
            let keep = vm.intent.replicas;
            [Some(keep), (keep > replicas_for(f)).then_some(replicas_for(f))].into_iter().flatten().map(move |r| (r, t))
        });
        let fewer = (replicas_for(promise)..vm.intent.replicas).rev().map(move |r| (r, t));
        full.into_iter().chain(fewer).chain(less).map(|(replicas, tolerate)| Change::SetIntent { vm: vm.id, replicas, tolerate })
    });
    out.extend(intents.take(16).find(&works));

    if !d.replica_discarded.is_empty() {
        let classes: BTreeSet<&String> = st.input.nodes.iter().flat_map(|n| n.storage_gib.keys()).collect();
        let options = vms.iter().filter(|v| st.input.vms[**v].disk_gib > 0 && st.replicas[**v].is_empty()).flat_map(|v| {
            let own = st.input.vms[*v].intent.class.as_ref();
            classes.iter().filter(move |c| Some(**c) != own).map(|c| Change::SetClass { vm: st.vm_id(*v), class: (*c).clone() })
        });
        out.extend(options.take(8).find(&works));
    }

    // Skip nodes hosting the VMs being recovered: bringing them back would be another decision.
    let lost = (0..st.cap.len()).filter(|n| !st.online(*n) && !vms.iter().any(|v| st.pos[*v] == *n));
    out.extend(lost.map(|n| Change::BringOnline { node: st.node_id(n) }).take(5).find(&works));

    if !contradiction {
        let (need, disk) = generous(st, vms);
        let count = 1..=(2 * MAX_FAILURES + 1);
        let add = count.map(|count| Change::AddNodes { count, cpu: need[0], memory_mib: need[1], storage_gib: disk.clone() });
        out.extend(add.into_iter().find(&works));
    }
    out
}

/// A generous node size: these VMs plus the largest protected load on any node.
fn generous(st: &State, vms: &[usize]) -> ([u64; 2], BTreeMap<String, u64>) {
    let mut need = st.unit(vms).need;
    let busiest = |d: usize| {
        let per = (0..st.cap.len()).map(|n| {
            let units = st.units_on(&[n], |g| g.iter().any(|v| st.tolerate(*v).failures > 0));
            units.iter().map(|u| u.need[d]).sum::<i64>()
        });
        per.max().unwrap_or(0)
    };
    (0..2).for_each(|d| need[d] = (need[d] + busiest(d)).max(1));
    let mut disk = BTreeMap::new();
    for v in vms {
        let vm = &st.input.vms[*v];
        if let Some(c) = vm.intent.class.as_ref().filter(|_| vm.disk_gib > 0) {
            *disk.entry(c.clone()).or_default() += vm.disk_gib;
        }
    }
    (need.map(|x| x as u64), disk)
}

/// The smallest growth of one node. Starts from one that suffices and trims each resource by
/// bisection: taking one unit off any of them, leaving the rest alone, would no longer be
/// enough (unless the refitting heuristic is not monotonic right there).
fn grow(st: &State, vms: &[usize], works: &impl Fn(&Change) -> bool) -> Option<Change> {
    let moving: Vec<usize> = vms.iter().copied().filter(|v| st.pos[*v] == NONE || !st.online(st.pos[*v])).collect();
    let need = if moving.is_empty() { [0, 0] } else { st.unit(&moving).need };
    let (extra, disk) = generous(st, vms);
    let mut nodes: Vec<usize> = (0..st.cap.len()).filter(|n| st.usable(*n)).collect();
    nodes.sort_by_key(|n| (st.size([0, 1].map(|d| (need[d] - st.free[*n][d]).max(0))), *n));
    nodes.truncate(5);
    let mut best: Option<(i128, Change)> = None;
    for n in nodes {
        let short = |d: usize| (need[d] - st.free[n][d]).max(0) as u64;
        let make = |r: &[u64]| Change::GrowNode {
            node: st.node_id(n),
            cpu: r[0],
            memory_mib: r[1],
            storage_gib: disk.keys().cloned().zip(r[2..].iter().copied()).filter(|(_, g)| *g > 0).collect(),
        };
        let mut r = vec![short(0) + extra[0], short(1) + extra[1]];
        r.extend(disk.iter().map(|(c, g)| {
            let free = st.disk_free[n].get(c).copied().unwrap_or(0);
            g + (-free).max(0) as u64
        }));
        if !works(&make(&r)) {
            continue;
        }
        for i in 0..r.len() {
            let (mut lo, mut hi) = (0, r[i]);
            while lo < hi {
                let mid = (lo + hi) / 2;
                r[i] = mid;
                if works(&make(&r)) { hi = mid } else { lo = mid + 1 }
            }
            r[i] = hi;
        }
        let cost = st.size([r[0] as i64, r[1] as i64]) + r[2..].iter().map(|g| *g as i128).sum::<i128>();
        if best.as_ref().is_none_or(|(c, _)| cost < *c) {
            best = Some((cost, make(&r)));
        }
    }
    best.map(|(_, c)| c)
}
