//! Which node was not needed, and for how long. It has no clock, disk or network, and it only tells: nothing is ever
//! switched off. What it looks at is in docs/BALANCE.md.
//!
//! What stays has to hold everything also if one more node fails, so nobody would depend on the one that rests waking
//! up. Whatever is not known counts as if it were needed.

use crate::gather::Gathered;
use crate::judge::Picture;
use oxhive_ha::plan::{self, Key, World};
use oxhive_ha::shared::NodeView;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Seconds of each value, which is the highest of its half hours.
pub const SLOT: u64 = 2 * 3600;
/// 28 days.
pub const SLOTS: usize = 336;
/// With less than a week nothing is said.
const LEAST: usize = 84;
/// Part of the processor of those that stay that may be in use. With the largest one gone, it is the limit of work.
const CALM: f64 = 0.55;
/// Four hours: less than that is not worth emptying a node.
const WORTH: usize = 2;
/// Twenty hours from when it rests until it may rest again.
const AGAIN: usize = 10;

pub fn key(node: u64) -> String {
    format!("bal-past-{node}")
}

/// What a node says of its last weeks, and of what lives in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Past {
    /// Which slot since 1970 the first value is.
    pub first: u64,
    /// Cores in use. None where it was not measured.
    pub cores: Vec<Option<f32>>,
    /// What does not leave with its machines, in words. None if it could not be asked.
    pub lives: Option<Vec<String>>,
    /// Watts with nothing to do, if somebody has written them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watts: Option<f64>,
    /// Of each kWh, and in what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<(f64, String)>,
}

/// From oldest to newest, one average each `step` seconds from `from`. The slot that has not ended is left out, and
/// so is one of which less than three quarters are known.
pub fn slots(from: u64, step: u64, values: &[Option<f32>], now: u64) -> (u64, Vec<Option<f32>>) {
    let end = now / SLOT;
    let first = end.saturating_sub(SLOTS as u64);
    let mut out: Vec<(Option<f32>, u64)> = vec![(None, 0); (end - first) as usize];
    for (i, v) in values.iter().enumerate() {
        let slot = (from + i as u64 * step) / SLOT;
        if let Some(v) = v.filter(|v| v.is_finite()) && slot >= first && slot < end {
            let o = &mut out[(slot - first) as usize];
            *o = (Some(o.0.map_or(v, |h| h.max(v))), o.1 + step);
        }
    }
    (first, out.into_iter().map(|(v, known)| v.filter(|_| known >= SLOT * 3 / 4)).collect())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Rest {
    pub node: u64,
    pub name: String,
    /// Why it is needed. Empty if it could have rested.
    pub needed: Vec<String>,
    /// Hours that it could have rested in those days, and in how many times.
    pub hours: u64,
    pub times: usize,
    /// Machines of which nobody has asked whether they can be moved where they would go.
    pub unknown: Vec<String>,
    pub kwh: Option<f64>,
    pub money: Option<(f64, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Advice {
    /// Why nothing can be said, of any node.
    pub hold: Option<String>,
    /// Of which all the nodes have figures.
    pub days: u64,
    pub nodes: Vec<Rest>,
}

/// Whether a majority of all that vote and three nodes are left without this one, and after losing one more.
fn votes(nodes: &[NodeView], id: u64) -> bool {
    let all = nodes.iter().filter(|n| n.voter).count();
    let left = nodes.iter().filter(|n| n.id != id);
    let on = left.clone().filter(|n| n.voter).count();
    left.count() > 3 && on.saturating_sub(1) * 2 > all
}

/// Why everything that is on it cannot be in the others, also with one of those gone. And who was not asked.
fn moves(p: &Picture, id: u64) -> (Vec<String>, Vec<String>) {
    let (mut no, mut unknown) = (vec![], vec![]);
    let mut w: World = p.world.clone();
    w.nodes.remove(&id);
    let mut mine: Vec<_> = p.machines.iter().filter(|m| m.node == id).collect();
    mine.sort_by_key(|m| (std::cmp::Reverse(m.memory_mib), m.key));
    for m in mine {
        let may = |n: u64| match m.checks.get(&n) {
            Some(c) if !c.no.is_empty() => Err(c.no.clone()),
            Some(c) if c.disks_mib > 0 => Err("its disks would have to be copied".into()),
            _ => Ok(()),
        };
        match w.place(m.key, &p.settings, &may) {
            Err(e) => no.push(format!("{} cannot be on any other: {e}", m.name)),
            Ok(n) => {
                let regrets = w.regrets(m.key, n);
                if !regrets.is_empty() {
                    no.push(format!("{} would go to {}: {regrets}", m.name, w.name(n)));
                }
                if !m.checks.contains_key(&n) {
                    unknown.push(m.name.clone());
                }
                w.put(m.key, n);
            }
        }
    }
    if no.is_empty() {
        let guarded: Vec<u32> = w.machines.keys().filter_map(|k| if let Key::Protected(n) = k { Some(*n) } else { None }).collect();
        let can = |m: u32, n: u64| p.can_start.get(&(m, n)).cloned().unwrap_or(Err("it has not answered yet".into()));
        for (m, failed) in plan::exposed(&w, &guarded, &p.settings, &can) {
            let name = p.machines.iter().find(|x| x.key == Key::Protected(m)).map_or_else(|| format!("machine {m}"), |x| x.name.clone());
            no.push(format!("{name} would have nowhere to start if {} failed", w.name(failed)));
        }
    }
    (no, unknown)
}

/// Hours in all and times, of the stretches that are worth it. `free` says each slot, from oldest to newest.
fn stretches(free: &[bool]) -> (u64, usize) {
    let (mut hours, mut times, mut i, mut next) = (0, 0, 0, 0);
    while i < free.len() {
        let long = free[i..].iter().take_while(|f| **f).count();
        // It begins when it may again, if there is enough left by then.
        let begins = usize::max(i, next);
        let left = (i + long).saturating_sub(begins);
        if left >= WORTH {
            (hours, times, next) = (hours + left as u64 * SLOT / 3600, times + 1, begins + AGAIN);
        }
        i += long.max(1);
    }
    (hours, times)
}

/// `past` has only what could be read of each node.
pub fn advise(nodes: &[NodeView], g: &Gathered, past: &BTreeMap<u64, Past>) -> Advice {
    let hold = |t: String, days: u64| Advice { hold: Some(t), days, ..Default::default() };
    if nodes.len() < 5 {
        let few = if nodes.len() < 4 { "three nodes or fewer" } else { "four nodes" };
        return hold(format!("With {few} none can rest: if one more failed, the others would not be a majority"), 0);
    }
    if let Some(h) = &g.hold {
        return hold(h.trim_end_matches('.').into(), 0);
    }
    let p = &g.picture;
    if let Some((s, why)) = p.world.nodes.values().find_map(|s| Some((s, s.closed.as_ref()?))) {
        return hold(format!("It is not known now, because of {}: {why}", s.name), 0);
    }
    if let Some(n) = nodes.iter().find(|n| !past.contains_key(&n.id)) {
        return hold(format!("{} has not said yet how it was in the last weeks", n.name), 0);
    }
    // One may have told it a while before another.
    let past: BTreeMap<u64, &Past> = nodes.iter().map(|n| (n.id, &past[&n.id])).collect();
    let end = past.values().map(|x| x.first + x.cores.len() as u64).min().unwrap_or(0);
    let start = end.saturating_sub(SLOTS as u64);
    let used = |x: &Past, slot: u64| x.cores.get(slot.checked_sub(x.first)? as usize).copied().flatten().map(f64::from);
    let total: Vec<Option<f64>> = (start..end).map(|s| past.values().map(|x| used(x, s)).sum()).collect();
    let known = total.iter().flatten().count();
    let days = known as u64 * SLOT / 86400;
    if known < LEAST {
        return hold(format!("It takes a week of figures of all the nodes at once, and there are {days} days"), days);
    }
    let of = |n: &NodeView| {
        let (x, mut r) = (past[&n.id], Rest { node: n.id, name: n.name.clone(), ..Default::default() });
        if !votes(nodes, n.id) {
            r.needed.push("if one more failed, the others would not be a majority".into());
        }
        r.needed.extend(x.lives.clone().unwrap_or_else(|| vec!["it cannot say what lives in it".into()]));
        let (no, unknown) = moves(p, n.id);
        r.needed.extend(no);
        r.unknown = unknown;
        if !r.needed.is_empty() {
            return r;
        }
        let rest: Vec<f64> = p.nodes.iter().filter(|(id, _)| **id != n.id).map(|(_, x)| x.cores).collect();
        let (all, largest) = (rest.iter().sum::<f64>(), rest.iter().copied().fold(0.0, f64::max));
        let most = f64::min(all * CALM, (all - largest) * p.limit / 100.0);
        (r.hours, r.times) = stretches(&total.iter().map(|t| t.is_some_and(|t| t <= most)).collect::<Vec<_>>());
        if r.hours == 0 {
            r.needed.push("the others never had little enough work for four hours in a row".into());
        } else {
            r.kwh = x.watts.map(|w| w * r.hours as f64 / 1000.0);
            r.money = r.kwh.zip(x.price.clone()).map(|(k, (each, what))| (k * each, what));
        }
        r
    };
    Advice { hold: None, days, nodes: nodes.iter().map(of).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::{Machine, Node};
    use crate::model::Check;
    use oxhive_ha::model::Settings;
    use oxhive_ha::plan::{Load, Site};
    use oxhive_ha::shared::Capacity;
    use std::collections::BTreeSet;

    struct Lab {
        nodes: Vec<NodeView>,
        g: Gathered,
        past: BTreeMap<u64, Past>,
    }

    /// Nodes of 8 cores and 16 GiB with one machine each of 2 GiB, that work by day: from 8 to 20 h.
    fn lab(n: u64) -> Lab {
        let name = |i: u64| format!("n{i}");
        let nodes = (1..=n).map(|id| NodeView { id, name: name(id), capacity: Capacity { cpus: 8, memory_mib: 16384 }, maintenance: false, voter: true }).collect();
        let mut world = World::default();
        let mut machines = vec![];
        for i in 1..=n {
            world.nodes.insert(i, Site { name: name(i), cpu: 8, memory_mib: 16384, for_machines: None, closed: None });
            let key = Key::Other(i, 100);
            world.machines.insert(key, Load { identity: format!("i{i}"), cpu: 2, memory_mib: 2048, maps: 0, node: Some(i), moving: None, promise: Default::default() });
            let checks = (1..=n).filter(|t| *t != i).map(|t| (t, Check::default())).collect();
            machines.push(Machine { key, id: 100, identity: format!("i{i}"), name: format!("m{i}"), node: i, memory_mib: 2048, used: None, fixed: None, spared: None, checks });
        }
        let picture = Picture {
            nodes: (1..=n).map(|i| (i, Node { cores: 8.0, memory_mib: 16384.0, used: None, disk_ms: None })).collect(),
            machines, waiting: vec![], world, can_start: BTreeMap::new(), settings: Settings::default(), limit: 80.0, dismissed: BTreeSet::new(), pauses: BTreeMap::new(),
        };
        let day = |s: u64| if (4..10).contains(&(s % 12)) { Some(6.0) } else { Some(1.0) };
        let first = 12 * 1000;
        let past = (1..=n).map(|i| (i, Past { first, cores: (first..first + SLOTS as u64).map(day).collect(), lives: Some(vec![]), watts: None, price: None })).collect();
        Lab { nodes, g: Gathered { picture, hold: None, busy: None, problems: vec![] }, past }
    }

    impl Lab {
        fn ask(&self) -> Advice {
            advise(&self.nodes, &self.g, &self.past)
        }
        fn why(&self, node: u64) -> String {
            self.ask().nodes.iter().find(|r| r.node == node).unwrap().needed.join("; ")
        }
    }

    #[test]
    fn every_night_of_five_nodes_and_what_it_is_worth() {
        let mut l = lab(5);
        let x = l.past.get_mut(&3).unwrap();
        (x.watts, x.price) = (Some(100.0), Some((0.25, "EUR".into())));
        let a = l.ask();
        assert_eq!((a.hold, a.days, a.nodes.len()), (None, 28, 5));
        // From 20 to 8 h: 28 nights, of which the first begins at midnight and the last ends there.
        let r = &a.nodes[2];
        assert_eq!((r.needed.len(), r.hours, r.times, r.unknown.len()), (0, 28 * 12, 29, 0));
        assert_eq!((r.kwh, r.money.clone()), (Some(33.6), Some((8.4, "EUR".into()))));
        assert_eq!((a.nodes[0].hours, a.nodes[0].kwh), (r.hours, None));
    }

    #[test]
    fn few_nodes_or_few_votes_never() {
        for n in [1, 3, 4] {
            let a = lab(n).ask();
            assert!(a.nodes.is_empty() && a.hold.unwrap().contains("majority"), "{n}");
        }
        assert_eq!(lab(6).why(1), "");
        // One with no vote does not make a majority.
        let mut l = lab(5);
        l.nodes[4].voter = false;
        l.nodes[3].voter = false;
        assert!(l.why(1).contains("majority"));
        assert_eq!(l.why(5), "");
    }

    #[test]
    fn each_thing_that_keeps_it_on_is_said() {
        let mut l = lab(5);
        l.past.get_mut(&1).unwrap().lives = Some(vec!["2 containers".into()]);
        l.past.get_mut(&2).unwrap().lives = None;
        assert_eq!(l.why(1), "2 containers");
        assert!(l.why(2).contains("cannot say"));
        for c in l.g.picture.machines[2].checks.values_mut() {
            c.disks_mib = 5;
        }
        assert!(l.why(3).contains("have to be copied"), "{}", l.why(3));
        l.g.picture.machines[3].checks.clear();
        let a = l.ask();
        assert!(a.nodes[3].needed.is_empty() && a.nodes[3].unknown == ["m4"]);
    }

    #[test]
    fn assigned_memory_counts_whole() {
        let mut l = lab(5);
        for m in l.g.picture.world.machines.values_mut() {
            m.memory_mib = 12000;
        }
        assert!(l.why(1).contains("m1 cannot be on any other"), "{}", l.why(1));
    }

    #[test]
    fn a_protected_one_needs_a_place_with_one_more_gone() {
        let mut l = lab(5);
        let p = &mut l.g.picture;
        let load = p.world.machines.remove(&Key::Other(2, 100)).unwrap();
        p.world.machines.insert(Key::Protected(7), load);
        p.machines[1].key = Key::Protected(7);
        assert!(l.why(1).contains("m2 would have nowhere to start if n2 failed"), "{}", l.why(1));
        l.g.picture.can_start = (1..=5).map(|n| ((7, n), Ok(()))).collect();
        assert_eq!(l.why(1), "");
        // The only other place where it can start is the one that would rest.
        l.g.picture.can_start.retain(|(_, n), _| [1, 2].contains(n));
        assert!(l.why(1).contains("nowhere to start"));
    }

    #[test]
    fn what_is_not_known_is_not_time_to_rest() {
        let mut l = lab(5);
        l.past.get_mut(&4).unwrap().cores[..SLOTS - 100].fill(None);
        let a = l.ask();
        assert_eq!((a.days, a.hold, a.nodes[0].hours), (8, None, 100));
        l.past.get_mut(&4).unwrap().cores[..SLOTS - 50].fill(None);
        let a = l.ask();
        assert!(a.hold.unwrap().contains("there are 4 days") && a.nodes.is_empty());
        l.past.remove(&4);
        assert!(l.ask().hold.unwrap().contains("n4 has not said"));
        let mut l = lab(5);
        l.g.picture.world.nodes.get_mut(&2).unwrap().closed = Some("there is no recent news of it".into());
        assert!(l.ask().hold.unwrap().contains("n2: there is no recent news"));
    }

    #[test]
    fn what_the_others_could_not_hold_does_not_count() {
        let mut l = lab(5);
        let mut always = |c: f32| {
            l.past.values_mut().for_each(|x| x.cores.fill(Some(c)));
            l.ask().nodes.remove(0)
        };
        // Four nodes of 8 cores are calm up to 17.6.
        assert!(always(4.0).needed[0].contains("little enough work"));
        // Never needed: one stretch of the four weeks.
        let r = always(3.0);
        assert_eq!((r.hours, r.times), (672, 1));
    }

    #[test]
    fn short_or_too_soon_is_not_a_rest() {
        let of = |s: &str| stretches(&s.bytes().map(|b| b == b'.').collect::<Vec<_>>());
        assert_eq!(of("#.#.#"), (0, 0));
        assert_eq!(of("#..#...#"), (4, 1), "the second begins before twenty hours");
        assert_eq!(of("..########...."), (12, 2));
        assert_eq!(of("..#......."), (4, 1), "nothing is left when it may again");
        assert_eq!(of("..#..........."), (12, 2), "it begins when it may");
        assert_eq!(of(""), (0, 0));
    }

    #[test]
    fn the_highest_of_each_two_hours_without_the_one_that_goes_on() {
        let now = SLOT * 1000 + 1800;
        let mut v = vec![Some(1.0); 13];
        (v[1], v[6], v[7]) = (Some(5.0), None, None);
        // Whole, with half of it known, whole, and the first half hour of the present one.
        let (first, s) = slots(SLOT * 997, 1800, &v, now);
        assert_eq!((first, s.len()), (1000 - SLOTS as u64, SLOTS));
        assert_eq!(s[SLOTS - 4..], [None, Some(5.0), None, Some(1.0)]);
        assert!(serde_json::to_string(&Past { cores: vec![Some(127.125); SLOTS], ..Default::default() }).unwrap().len() < 4096);
    }
}
