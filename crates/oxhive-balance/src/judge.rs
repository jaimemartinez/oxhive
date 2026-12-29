//! What is worth moving, and why. It has no clock, disk or network: it is given everything and it always answers
//! the same, so that every node that knows the same says the same.
//!
//! It does not look for symmetry. A machine is only moved because a rule is not met, or because a node has had too
//! much work for an hour and still has, and then to where it does not become a problem again. Each move
//! leaves the rules nearer to being met, or the same rules and less excess of work: that cannot go on for ever.

use crate::model::{Check, Pause, Used};
use oxhive_ha::model::Settings;
use oxhive_ha::plan::{self, Key, World};
use oxhive_placement::rules::{Book, Kind, Rule};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Of the memory of a node, percent.
pub const MEMORY_LIMIT: f64 = 90.0;
/// A node is not left closer than this to its limit, or the next hour would undo it.
pub const MARGIN: f64 = 15.0;
/// Fewer points than this are not worth moving anything.
const LEAST_GAIN: f64 = 5.0;
/// MiB per second, of a network of 1 Gbit/s.
pub const SPEED: f64 = 110.0;
/// What a move takes besides the copy, for preparing it at both ends and ending it: 12 s between two small busy nodes.
const AROUND: u64 = 12;
/// And if it is protected, for high availability to let it go and to protect it there: 5 to 6 s with disks that take
/// 0.3 s for each write, and 10 s with 0.9 s.
const GUARDED: u64 = 7;
/// From here on a drive is slow, as for the alert about it: nobody knows how long a move takes, and none begins by itself.
pub const SLOW_DRIVE: u64 = 250;
/// Of the last moves between two nodes, how many say how long the next one takes and stops.
const LAST: usize = 5;
/// A copy much longer than those already seen, from this many seconds on, may find what they did not.
const LONG_COPY: f64 = 60.0;
/// Copying for longer than this costs more than the work that it saves.
const PATIENCE: u64 = 15 * 60;
/// A preference is met for much longer than an hour of work.
const PATIENCE_RULE: u64 = 60 * 60;
/// More machines than these at once are for a person to think about.
const MOST_TOGETHER: usize = 8;

#[derive(Clone, Debug)]
pub struct Node {
    pub cores: f64,
    pub memory_mib: f64,
    /// Cores and MiB in use. None if there is no recent news: nothing is decided about it.
    pub used: Option<Used>,
    /// Milliseconds that its drive takes for a write.
    pub disk_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Machine {
    pub key: Key,
    pub id: u32,
    pub identity: String,
    pub name: String,
    pub node: u64,
    pub memory_mib: u64,
    pub used: Option<Used>,
    /// Why it is left where it is.
    pub fixed: Option<String>,
    /// Why it is only moved for a rule that must be met, or for another one to start.
    pub spared: Option<String>,
    pub checks: BTreeMap<u64, Check>,
}

impl Machine {
    pub fn protected(&self) -> bool {
        matches!(self.key, Key::Protected(_))
    }
}

/// A protected machine that should run and does not.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub id: u32,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub nodes: BTreeMap<u64, Node>,
    /// The ones that run.
    pub machines: Vec<Machine>,
    pub waiting: Vec<Waiting>,
    /// What high availability would count with, also with the rules.
    pub world: World,
    /// Whether each protected machine could start on each node, as its node says.
    pub can_start: BTreeMap<(u32, u64), Result<(), String>>,
    pub settings: Settings,
    pub limit: f64,
    pub dismissed: BTreeSet<String>,
    /// How long the last machines that left each node were stopped, from old to new.
    pub pauses: BTreeMap<u64, Vec<Pause>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub identity: String,
    pub id: u32,
    pub name: String,
    pub protected: bool,
    pub from: u64,
    pub to: u64,
    /// The most that it is expected to take: what is decided by.
    pub seconds: u64,
    /// The least. None if no move like it has been seen between these nodes: then `seconds` is only a beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub least: Option<u64>,
    /// Milliseconds that it will be stopped, by what was measured before, if anything was.
    pub pause: Option<u64>,
    /// Of disks.
    pub copy_mib: u64,
    /// Both nodes have said that it can be done.
    pub checked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub node: u64,
    /// Percent of processor and of memory, before and after.
    pub cpu: [f64; 2],
    pub memory: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Rule,
    /// Another machine cannot start until this one leaves.
    Start,
    Work,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    /// The same advice has the same one while nothing important changes.
    pub key: String,
    pub reason: Reason,
    pub title: String,
    pub wrong: String,
    pub gains: String,
    pub costs: String,
    /// In this order.
    pub steps: Vec<Step>,
    pub changes: Vec<Change>,
}

/// Something that is wrong and that no move solves.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stuck {
    pub title: String,
    pub why: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Verdict {
    /// Each one counts on the ones before it being done.
    pub proposals: Vec<Proposal>,
    pub stuck: Vec<Stuck>,
}

type Exposed = BTreeSet<(u32, u64)>;

struct State<'a> {
    p: &'a Picture,
    world: World,
    /// By the index of each machine.
    node: Vec<u64>,
    /// Where every machine that a rule may name is.
    at: HashMap<String, u64>,
    ruled: BTreeSet<String>,
    used: BTreeMap<u64, Used>,
    declared: BTreeMap<u64, (u64, u64)>,
}

struct Trial {
    unit: Vec<usize>,
    to: u64,
    distance: u64,
    seconds: u64,
}

fn percent(used: f64, whole: f64) -> f64 {
    if whole > 0.0 { used / whole * 100.0 } else { 100.0 }
}

impl<'a> State<'a> {
    fn new(p: &'a Picture) -> Self {
        let mut declared = BTreeMap::<u64, (u64, u64)>::new();
        for m in p.world.machines.values() {
            if let Some(n) = m.node {
                let d = declared.entry(n).or_default();
                *d = (d.0.saturating_add(m.cpu), d.1.saturating_add(m.whole()));
            }
        }
        // One that a rule names and does not run is no obstacle to anybody.
        let at = p.machines.iter().map(|m| (m.identity.clone(), m.node)).collect();
        Self {
            p, world: p.world.clone(), node: p.machines.iter().map(|m| m.node).collect(), at,
            ruled: p.world.rules.rules.iter().flat_map(|r| r.machines.keys().cloned()).collect(),
            used: p.nodes.iter().filter_map(|(n, x)| Some((*n, x.used?))).collect(), declared,
        }
    }

    fn book(&self) -> &Book {
        &self.world.rules
    }

    fn distance(&self) -> u64 {
        self.book().distance(&|i| self.at.get(i).copied())
    }

    fn name(&self, n: u64) -> String {
        self.world.name(n)
    }

    /// Percent of processor and of memory: in the last hour, and in the last ten minutes.
    fn busy(&self, n: u64) -> Option<([f64; 2], [f64; 2])> {
        let (u, x) = (self.used.get(&n)?, &self.p.nodes[&n]);
        Some((u.cpu.map(|c| percent(c, x.cores)), u.memory.map(|m| percent(m, x.memory_mib))))
    }

    fn open(&self, n: u64) -> Result<(), String> {
        match self.world.nodes.get(&n) {
            None => Err("it is not in the cluster".into()),
            Some(s) => s.closed.clone().map_or(Ok(()), Err),
        }
    }

    /// Points over its limits, both an hour ago and now.
    fn excess(&self, n: u64) -> (f64, f64) {
        let Some((cpu, memory)) = self.busy(n).filter(|_| self.open(n).is_ok()) else { return (0.0, 0.0) };
        let over = |v: [f64; 2], limit: f64| (v[0].min(v[1]) - limit).max(0.0);
        (over(cpu, self.p.limit), over(memory, MEMORY_LIMIT))
    }

    fn shift(&mut self, i: usize, to: u64) {
        let m = &self.p.machines[i];
        let from = std::mem::replace(&mut self.node[i], to);
        self.at.insert(m.identity.clone(), to);
        self.world.put(m.key, to);
        if let Some(l) = self.world.machines.get(&m.key) {
            let (cpu, memory) = (l.cpu, l.whole());
            let d = self.declared.entry(from).or_default();
            *d = (d.0.saturating_sub(cpu), d.1.saturating_sub(memory));
            let d = self.declared.entry(to).or_default();
            *d = (d.0.saturating_add(cpu), d.1.saturating_add(memory));
        }
        if let Some(u) = m.used {
            for k in 0..2 {
                if let Some(x) = self.used.get_mut(&from) {
                    (x.cpu[k], x.memory[k]) = ((x.cpu[k] - u.cpu[k]).max(0.0), (x.memory[k] - u.memory[k]).max(0.0));
                }
                if let Some(x) = self.used.get_mut(&to) {
                    (x.cpu[k], x.memory[k]) = (x.cpu[k] + u.cpu[k], x.memory[k] + u.memory[k]);
                }
            }
        }
    }

    /// How long it may be stopped, and where that comes from: its own last move or the longest of the last five from that
    /// node to that one, whichever was longer. A way says nothing of the way back. If there is neither, of those from that node.
    fn pause(&self, identity: &str, from: u64, to: u64) -> Option<(u64, String)> {
        let own = last_pause(self.p, identity).map(|ms| (ms, "its last move".to_string()));
        let there = self.name(to);
        let all = || self.p.pauses.get(&from).into_iter().flatten();
        let way = longest(all().filter(|x| x.to == there)).map(|ms| (ms, format!("the last moves from {} to {there}", self.name(from))));
        way.into_iter().chain(own).max_by_key(|(ms, _)| *ms)
            .or_else(|| longest(all()).map(|ms| (ms, format!("the last moves from {}", self.name(from)))))
    }

    /// The most that it is expected to take, and the least if moves like it have been seen from there to there: what they
    /// took besides copying what they had is what changes from one pair of nodes to another.
    fn seconds(&self, i: usize, to: u64) -> (u64, Option<u64>) {
        let m = &self.p.machines[i];
        // What is not known yet is all of it.
        let memory = m.used.map_or(m.memory_mib as f64, |u| u.memory[1].min(m.memory_mib as f64));
        let disks = m.checks.get(&to).map_or(0, |c| c.disks_mib);
        let copy = (memory + disks as f64) / SPEED;
        let there = self.name(to);
        let seen: Vec<(f64, f64)> = self.p.pauses.get(&self.node[i]).into_iter().flatten().rev().filter(|x| x.to == there)
            .filter_map(|x| Some((x.took? as f64, x.mib? as f64 / SPEED))).take(LAST).collect();
        let around = |(took, copied): &(f64, f64)| (took - copied).max(0.0);
        let guarded = if m.protected() { GUARDED } else { 0 };
        // A faster network is seen in those that took less than their copy.
        let faster = |(took, copied): &(f64, f64)| if took < copied { took / copied } else { 1.0 };
        let most = seen.iter().map(around).reduce(f64::max).unwrap_or(AROUND as f64) + copy * seen.iter().map(faster).reduce(f64::max).unwrap_or(1.0);
        let least = seen.iter().map(around).reduce(f64::min).map(|a| a + copy * seen.iter().map(faster).fold(1.0, f64::min));
        let new = copy > LONG_COPY && seen.iter().all(|(_, copied)| copy > copied * 2.0);
        (most.ceil() as u64 + guarded, least.filter(|_| !new).map(|l| l.floor() as u64 + guarded))
    }

    /// Whether these can go there: all that does not depend on what is gained with it.
    fn may(&self, unit: &[usize], to: u64, room: f64) -> Result<u64, String> {
        self.open(to)?;
        let Some((cpu, memory)) = self.busy(to) else { return Err("there is no recent news of how busy it is".into()) };
        let mut seconds = 0;
        let (mut more, mut declared) = (Used::default(), self.declared.get(&to).copied().unwrap_or_default());
        for i in unit {
            let m = &self.p.machines[*i];
            let from = self.node[*i];
            let which = if unit.len() > 1 { format!("{}: ", m.name) } else { String::new() };
            if let Some(f) = &m.fixed {
                return Err(format!("{which}{f}"));
            }
            self.open(from).map_err(|e| format!("{}: {e}", self.name(from)))?;
            if !self.used.contains_key(&from) {
                return Err(format!("{}: there is no recent news of how busy it is", self.name(from)));
            }
            let Some(u) = m.used else { return Err(format!("{which}it has not been measured for long enough")) };
            if let Some(c) = m.checks.get(&to).filter(|c| !c.no.is_empty()) {
                return Err(format!("{which}{}", c.no));
            }
            for k in 0..2 {
                more.cpu[k] += u.cpu[k];
                more.memory[k] += u.memory[k];
            }
            if let Some(l) = self.world.machines.get(&m.key) {
                declared = (declared.0.saturating_add(l.cpu), declared.1.saturating_add(l.whole()));
            }
            seconds += self.seconds(*i, to).0;
        }
        let (site, node) = (&self.world.nodes[&to], &self.p.nodes[&to]);
        if !self.world.holds(to, declared.1) {
            return Err("its memory does not fit there with that of the others and what their QEMU take".into());
        }
        if declared.0 > site.cpu.saturating_mul(self.p.settings.cpu_overcommit) {
            return Err("too many processors are already promised there".into());
        }
        for k in 0..2 {
            if cpu[k] + percent(more.cpu[k], node.cores) > self.p.limit - room {
                return Err("its processor would be too close to the limit".into());
            }
            if memory[k] + percent(more.memory[k], node.memory_mib) > MEMORY_LIMIT - room {
                return Err("its memory would be too close to the limit".into());
            }
        }
        Ok(seconds)
    }

    /// How the rules would be, with everything as it was afterwards.
    fn then(&mut self, unit: &[usize], to: u64) -> u64 {
        let before: Vec<(usize, u64)> = unit.iter().map(|i| (*i, self.node[*i])).collect();
        for i in unit {
            self.at.insert(self.p.machines[*i].identity.clone(), to);
        }
        let d = self.distance();
        for (i, n) in before {
            self.at.insert(self.p.machines[i].identity.clone(), n);
        }
        d
    }

    fn exposed(&self) -> Exposed {
        let ids: Vec<u32> = self.world.machines.keys().filter_map(|k| if let Key::Protected(id) = k { Some(*id) } else { None }).collect();
        if ids.is_empty() {
            return Exposed::new();
        }
        let no = || Err("it has not said whether it could start it".to_string());
        plan::exposed(&self.world, &ids, &self.p.settings, &|id, n| self.p.can_start.get(&(id, n)).cloned().unwrap_or_else(no)).into_iter().collect()
    }

    /// The first of these, the best one first, that leaves no protected machine worse than it is.
    fn first(&mut self, mut trials: Vec<Trial>, by: impl Fn(&Self, &Trial) -> (u64, u64, u64), exposed: &Exposed, why: &mut Vec<String>) -> Option<Trial> {
        trials.sort_by_cached_key(|t| (by(self, t), t.unit.clone(), t.to));
        for t in trials {
            let key = self.key(&t.unit, t.to);
            if self.p.dismissed.contains(&key) {
                note(why, &self.about(&t.unit), &self.name(t.to), "somebody put away that advice".into());
                continue;
            }
            // Nobody who is not protected changes who could start where, except by the room that it takes.
            let before: Vec<(usize, u64)> = t.unit.iter().map(|i| (*i, self.node[*i])).collect();
            let used = self.used.clone();
            t.unit.iter().for_each(|i| self.shift(*i, t.to));
            let after = self.exposed();
            before.into_iter().for_each(|(i, n)| self.shift(i, n));
            self.used = used;
            if let Some((id, n)) = after.difference(exposed).next() {
                let who = self.world_name(*id);
                note(why, &self.about(&t.unit), &self.name(t.to), format!("then {who} would have nowhere to start if {} failed", self.name(*n)));
                continue;
            }
            return Some(t);
        }
        None
    }

    fn world_name(&self, id: u32) -> String {
        let m = self.p.machines.iter().find(|m| m.key == Key::Protected(id)).map(|m| &m.name);
        m.or_else(|| self.p.waiting.iter().find(|w| w.id == id).map(|w| &w.name)).cloned().unwrap_or_else(|| format!("machine {id}"))
    }

    fn about(&self, unit: &[usize]) -> String {
        unit.iter().map(|i| self.p.machines[*i].name.as_str()).collect::<Vec<_>>().join(", ")
    }

    fn key(&self, unit: &[usize], to: u64) -> String {
        let who = unit.iter().map(|i| self.p.machines[*i].identity.as_str()).collect::<Vec<_>>();
        plan::fingerprint(&(who, to))
    }

    fn propose(&mut self, t: &Trial, reason: Reason, wrong: String, gains: String) -> Proposal {
        let there = self.name(t.to);
        let nodes: BTreeSet<u64> = t.unit.iter().map(|i| self.node[*i]).chain([t.to]).collect();
        let now = |s: &Self, n: u64| s.busy(n).map_or((0.0, 0.0), |(c, m)| (c[0], m[0]));
        let before: Vec<_> = nodes.iter().map(|n| (*n, now(self, *n))).collect();
        let steps: Vec<Step> = t.unit.iter().filter(|i| self.node[**i] != t.to).map(|i| {
            let m = &self.p.machines[*i];
            let check = m.checks.get(&t.to);
            let (seconds, least) = self.seconds(*i, t.to);
            Step { identity: m.identity.clone(), id: m.id, name: m.name.clone(), protected: m.protected(), from: self.node[*i], to: t.to, seconds, least, pause: self.pause(&m.identity, self.node[*i], t.to).map(|p| p.0), copy_mib: check.map_or(0, |c| c.disks_mib), checked: check.is_some() }
        }).collect();
        let title = format!("Move {} to {there}", self.about(&t.unit));
        let key = self.key(&t.unit, t.to);
        t.unit.iter().for_each(|i| self.shift(*i, t.to));
        let changes: Vec<Change> = before.into_iter().map(|(node, b)| {
            let a = now(self, node);
            Change { node, cpu: [b.0, a.0], memory: [b.1, a.1] }
        }).collect();
        let costs = self.costs(&steps);
        Proposal { key, reason, title, wrong, gains, costs, steps, changes }
    }

    fn costs(&self, steps: &[Step]) -> String {
        let (seconds, disks) = (steps.iter().map(|s| s.seconds).sum::<u64>(), steps.iter().map(|s| s.copy_mib).sum::<u64>());
        let what = if disks > 0 { format!("the memory and {} of disks", size(disks)) } else { "the memory".into() };
        let mut out = match steps.iter().map(|s| s.least).sum::<Option<u64>>() {
            Some(least) => format!("{} in all, copying {what} over the network.", between(least, seconds)),
            None => {
                let seen = steps.iter().filter(|s| s.least.is_none()).all(|s| self.p.pauses.get(&s.from).into_iter().flatten().any(|x| x.to == self.name(s.to)));
                let why = if seen { "No move like this one has been seen between these nodes yet" } else { "Nothing has been moved between these nodes yet" };
                format!("At least {} in all, copying {what} over the network. {why}.", time(seconds))
            }
        };
        for s in steps {
            if let Some(took) = last_move(self.p, &s.identity).and_then(|x| x.took) {
                out += &format!(" The last move of {} took {}.", s.name, time(took));
            }
        }
        let nodes: BTreeSet<u64> = steps.iter().flat_map(|s| [s.from, s.to]).collect();
        let slow: Vec<String> = nodes.iter().filter_map(|n| slow_drive(&self.name(*n), self.p.nodes.get(n)?.disk_ms)).collect();
        if !slow.is_empty() {
            out += &format!(" It may take longer, and stop for longer: {}.", slow.join(", and "));
        }
        for s in steps {
            let who = if steps.len() == 1 { "it" } else { &s.name };
            out += &match self.pause(&s.identity, s.from, s.to) {
                Some((ms, of)) if of == "its last move" => format!(" At the end {who} is stopped for a moment: {of} stopped it for {:.1} s.", tenths(ms)),
                Some((ms, of)) => format!(" At the end {who} is stopped for a moment: up to {:.1} s in {of}.", tenths(ms)),
                None => format!(" At the end {who} is stopped for a moment. How long is not known yet, because nothing has been moved from there."),
            };
        }
        for s in steps {
            let check = self.p.machines.iter().find(|m| m.identity == s.identity).and_then(|m| m.checks.get(&s.to));
            if let Some(people) = check.and_then(|c| c.people.as_ref()) {
                out += &format!(" {} only moves if somebody asks: {}.", s.name, people.trim_end_matches('.'));
            }
        }
        out += " If its disks and its memory are not all there 15 s after stopping it, it goes on where it was. Starting it on the other node comes after that, and may take longer.";
        if steps.iter().any(|s| !s.checked) {
            out += " Whether disks have to be copied too is still being asked.";
        }
        let guarded: Vec<&str> = steps.iter().filter(|s| s.protected).map(|s| s.name.as_str()).collect();
        if !guarded.is_empty() {
            out += &format!(" While it is copied, {} is without protection: if its node failed then, it would stay off until that node is back.", guarded.join(", "));
        }
        out
    }

    // ---- Rules ----

    fn unit_of(&self, i: usize) -> Vec<usize> {
        let company = self.book().company(&self.p.machines[i].identity, false);
        (0..self.p.machines.len()).filter(|j| company.contains(&self.p.machines[*j].identity[..])).collect()
    }

    fn for_rules(&mut self, exposed: &Exposed, why: &mut BTreeMap<String, Vec<String>>) -> Option<Proposal> {
        let now = self.distance();
        if now == 0 {
            return None;
        }
        let places = self.at.clone();
        let at = |i: &str| places.get(i).copied();
        let mut broken: Vec<Rule> = self.book().rules.iter().filter(|r| !r.unmet(&at).is_empty()).cloned().collect();
        broken.sort_by_key(|r| !r.must);
        for r in broken {
            let mut reasons = vec![];
            let mut trials = vec![];
            let mut units = BTreeSet::new();
            for i in (0..self.p.machines.len()).filter(|i| r.machines.contains_key(&self.p.machines[*i].identity)) {
                units.insert(vec![i]);
                let all = self.unit_of(i);
                if all.len() > 1 {
                    units.insert(all);
                }
            }
            for unit in &units {
                for to in self.p.nodes.keys().copied() {
                    let some: Vec<usize> = unit.iter().copied().filter(|i| self.node[*i] != to).collect();
                    if some.is_empty() || some.len() > MOST_TOGETHER {
                        continue;
                    }
                    let distance = self.then(&some, to);
                    if distance >= now {
                        continue;
                    }
                    match self.may(&some, to, if r.must { 0.0 } else { MARGIN }) {
                        Ok(_) if !r.must && some.iter().any(|i| self.p.machines[*i].spared.is_some()) => {
                            let who = some.iter().find_map(|i| self.p.machines[*i].spared.clone()).unwrap_or_default();
                            note(&mut reasons, &self.about(&some), &self.name(to), who);
                        }
                        Ok(s) if !r.must && s > PATIENCE_RULE => note(&mut reasons, &self.about(&some), &self.name(to), format!("copying it could take {}, too long for a preference", time(s))),
                        Ok(seconds) => trials.push(Trial { unit: some, to, distance, seconds }),
                        Err(e) => note(&mut reasons, &self.about(&some), &self.name(to), e),
                    }
                }
            }
            let best = self.first(trials, |s, t| (t.distance, t.seconds, s.busy(t.to).map_or(0, |b| b.0[0] as u64)), exposed, &mut reasons);
            if let Some(t) = best {
                let wrong = self.broken(&r, &at);
                // It may take more than one.
                let gains = if self.met_with(&r, &t) { format!("With it, the rule “{}” is met.", r.name) } else { format!("With it, the rule “{}” is nearer to being met.", r.name) };
                let after = |i: &str| if t.unit.iter().any(|x| self.p.machines[*x].identity == i) { Some(t.to) } else { at(i) };
                let others: Vec<String> = self.book().rules.iter().filter(|r| r.unmet(&at).is_empty() && !r.unmet(&after).is_empty()).map(|r| format!("“{}”", r.name)).collect();
                let gains = match &others[..] {
                    [] => gains,
                    [one] => format!("{gains} But the rule {one} stops being met, and another move may follow."),
                    all => format!("{gains} But the rules {} stop being met, and more moves may follow.", all.join(", ")),
                };
                return Some(self.propose(&t, Reason::Rule, wrong, gains));
            }
            why.insert(self.broken(&r, &at), reasons);
        }
        None
    }

    fn met_with(&self, r: &Rule, t: &Trial) -> bool {
        r.unmet(&|i| if t.unit.iter().any(|x| self.p.machines[*x].identity == i) { Some(t.to) } else { self.at.get(i).copied() }).is_empty()
    }

    fn broken(&self, r: &Rule, at: &dyn Fn(&str) -> Option<u64>) -> String {
        let who = |list: &[&str]| list.iter().map(|i| self.p.machines.iter().find(|m| m.identity == *i).map_or_else(|| r.machines[*i].clone(), |m| m.name.clone())).collect::<Vec<_>>().join(", ");
        let unmet = r.unmet(at);
        let on: BTreeSet<String> = unmet.iter().filter_map(|i| at(i)).map(|n| self.name(n)).collect();
        let on = on.into_iter().collect::<Vec<_>>().join(", ");
        let said = match r.kind {
            Kind::Together => format!("{} should be with the others and {} on {on}", who(&unmet), if unmet.len() == 1 { "is" } else { "are" }),
            Kind::Apart => format!("{} should be apart and are together on {on}", who(&unmet)),
            Kind::Only | Kind::Never => format!("{} should not be on {on}", who(&unmet)),
        };
        format!("The rule “{}” is not met: {said}.", r.name)
    }

    // ---- Machines that a rule keeps off ----

    fn for_waiting(&mut self, exposed: &Exposed, why: &mut BTreeMap<String, Vec<String>>) -> Option<Proposal> {
        let now = self.distance();
        for w in &self.p.waiting {
            let key = Key::Protected(w.id);
            let no = || Err("it has not said whether it could start it".to_string());
            let can = |n| self.p.can_start.get(&(w.id, n)).cloned().unwrap_or_else(no);
            let Err(nowhere) = self.world.place(key, &self.p.settings, &can) else { continue };
            let Some(me) = self.world.machines.get(&key).map(|m| m.identity.clone()) else { continue };
            let rivals: BTreeSet<String> = self.book().rules.iter().filter(|r| r.must && r.kind == Kind::Apart && r.machines.contains_key(&me)).flat_map(|r| r.machines.keys().cloned()).collect();
            let (mut reasons, mut trials) = (vec![], vec![]);
            for i in (0..self.p.machines.len()).filter(|i| rivals.contains(&self.p.machines[*i].identity)) {
                let others: Vec<u64> = self.p.nodes.keys().copied().filter(|n| *n != self.node[i]).collect();
                for to in others {
                    let distance = self.then(&[i], to);
                    if distance > now {
                        continue;
                    }
                    let mut world = self.world.clone();
                    world.put(self.p.machines[i].key, to);
                    if world.place(key, &self.p.settings, &can).is_err() {
                        continue;
                    }
                    match self.may(&[i], to, 0.0) {
                        Ok(seconds) => trials.push(Trial { unit: vec![i], to, distance, seconds }),
                        Err(e) => note(&mut reasons, &self.p.machines[i].name.clone(), &self.name(to), e),
                    }
                }
            }
            let wrong = format!("{} is off, and no node can have it: {nowhere}.", w.name);
            // The one that waits is off anyway: it is not worse than it is.
            let mut allowed = exposed.clone();
            allowed.extend(self.p.nodes.keys().map(|n| (w.id, *n)));
            if let Some(t) = self.first(trials, |_, t| (t.distance, t.seconds, 0), &allowed, &mut reasons) {
                let m = &self.p.machines[t.unit[0]];
                let mut gains = format!("{} can start.", w.name);
                if let Some(e) = &m.spared {
                    gains += &format!(" About {}: {e}. It is moved all the same, because a protected machine that is off is worse than that pause.", m.name);
                }
                return Some(self.propose(&t, Reason::Start, wrong, gains));
            }
            if !rivals.is_empty() {
                why.insert(wrong, reasons);
            }
        }
        None
    }

    // ---- Work ----

    fn for_work(&mut self, exposed: &Exposed, why: &mut BTreeMap<String, Vec<String>>) -> Option<Proposal> {
        let mut hot: Vec<(u64, f64, f64)> = self.p.nodes.keys().map(|n| (*n, self.excess(*n))).filter(|(_, e)| e.0 + e.1 > 0.0).map(|(n, e)| (n, e.0, e.1)).collect();
        hot.sort_by(|a, b| (b.1 + b.2).total_cmp(&(a.1 + a.2)).then(a.0.cmp(&b.0)));
        let now = self.distance();
        for (n, cpu, memory) in hot {
            let (mut reasons, mut trials) = (vec![], vec![]);
            let mut here: Vec<usize> = (0..self.p.machines.len()).filter(|i| self.node[*i] == n).collect();
            let node = &self.p.nodes[&n];
            let gain = |i: usize| {
                let u = self.p.machines[i].used.unwrap_or_default();
                let of = |v: [f64; 2], whole: f64| percent(v[0].min(v[1]), whole);
                (of(u.cpu, node.cores), of(u.memory, node.memory_mib))
            };
            // It helps with what is wrong: all of it, or at least enough to be worth it.
            let helps = |i: usize| {
                let g = gain(i);
                let solved = (cpu == 0.0 || g.0 >= cpu) && (memory == 0.0 || g.1 >= memory);
                let some = cpu > 0.0 && g.0 >= LEAST_GAIN || memory > 0.0 && g.1 >= LEAST_GAIN;
                (solved, some)
            };
            here.sort_by(|a, b| {
                let (a, b) = (gain(*a), gain(*b));
                let of = |g: (f64, f64)| if cpu >= memory { g.0 } else { g.1 };
                of(b).total_cmp(&of(a))
            });
            let mut rank = HashMap::new();
            for i in here {
                let (solved, some) = helps(i);
                if !some {
                    continue;
                }
                let g = gain(i);
                rank.insert(i, if solved { 0 } else { 1 + (100.0 - g.0.max(g.1)).max(0.0) as u64 });
                for to in self.p.nodes.keys().copied().filter(|t| *t != n) {
                    if self.ruled.contains(&self.p.machines[i].identity) {
                        let d = self.then(&[i], to);
                        if d > now {
                            note(&mut reasons, &self.p.machines[i].name.clone(), &self.name(to), "a rule says no".into());
                            continue;
                        }
                    }
                    match self.may(&[i], to, MARGIN) {
                        Ok(_) if self.p.machines[i].spared.is_some() => note(&mut reasons, &self.p.machines[i].name.clone(), &self.name(to), self.p.machines[i].spared.clone().unwrap_or_default()),
                        Ok(s) if s > PATIENCE => note(&mut reasons, &self.p.machines[i].name.clone(), &self.name(to), format!("copying it could take {}, more than it is worth", time(s))),
                        Ok(seconds) => trials.push(Trial { unit: vec![i], to, distance: now, seconds }),
                        Err(e) => note(&mut reasons, &self.p.machines[i].name.clone(), &self.name(to), e),
                    }
                }
            }
            let (c, m) = self.busy(n).unwrap_or_default();
            let name = self.name(n);
            let mut wrong = vec![];
            if cpu > 0.0 {
                wrong.push(format!("{name} has used {:.0} % of its processor for the last hour, and {:.0} % in the last ten minutes", c[0], c[1]));
            }
            if memory > 0.0 {
                wrong.push(format!("{name} has {:.0} % of its memory in use", m[1]));
            }
            let wrong = format!("{}.", wrong.join(". "));
            if rank.is_empty() {
                reasons.push("No machine there uses enough for moving it to help".into());
            }
            let best = self.first(trials, |s, t| (rank[&t.unit[0]], t.seconds, s.busy(t.to).map_or(0, |b| b.0[0] as u64)), exposed, &mut reasons);
            if let Some(t) = best {
                let i = t.unit[0];
                let (u, there) = (self.p.machines[i].used.unwrap_or_default(), &self.p.nodes[&t.to]);
                let (tc, tm) = self.busy(t.to).unwrap_or_default();
                let to = self.name(t.to);
                let gains = if cpu > 0.0 {
                    format!("The processor of {name} goes down to about {:.0} %, and that of {to} goes up to {:.0} %.", (c[0] - percent(u.cpu[0], node.cores)).max(0.0), tc[0] + percent(u.cpu[0], there.cores))
                } else {
                    format!("The memory in use on {name} goes down to about {:.0} %, and on {to} it goes up to {:.0} %.", (m[1] - percent(u.memory[1], node.memory_mib)).max(0.0), tm[1] + percent(u.memory[1], there.memory_mib))
                };
                return Some(self.propose(&t, Reason::Work, wrong, gains));
            }
            why.insert(wrong, reasons);
        }
        None
    }
}

/// What keeps each rule that is not met from being so, by its identifier.
pub fn unmet(p: &Picture) -> BTreeMap<String, String> {
    let s = State::new(p);
    let at = |i: &str| s.at.get(i).copied();
    s.book().rules.iter().filter(|r| !r.unmet(&at).is_empty()).map(|r| (r.id.clone(), s.broken(r, &at))).collect()
}

/// What would stay off because of a rule if one more node failed. A node that has not said yet whether it could start one, as with
/// one that has just been protected, is taken for one that could: the rule says no all the same, and it has to be told.
pub fn kept_off(p: &Picture) -> Vec<String> {
    let mut out = vec![];
    for (failed, site) in p.world.nodes.iter().filter(|(_, n)| n.closed.is_none()) {
        let mut w = p.world.clone();
        w.nodes.get_mut(failed).unwrap().closed = Some("it failed".into());
        for m in p.machines.iter().filter(|m| m.protected() && m.node == *failed) {
            let can = |n| p.can_start.get(&(m.id, n)).cloned().unwrap_or(Ok(()));
            match w.place(m.key, &p.settings, &can) {
                Ok(n) => w.put(m.key, n),
                Err(_) => {
                    let mut free = w.clone();
                    free.rules = Book::default();
                    if free.place(m.key, &p.settings, &can).is_ok() {
                        out.push(format!("If {} failed, {} would stay off, because no other node that could have it is allowed by the rules.", site.name, m.name));
                    }
                }
            }
        }
    }
    out
}

/// A few are enough to understand it.
fn note(why: &mut Vec<String>, who: &str, to: &str, e: String) {
    if why.len() < 6 {
        why.push(format!("{who} to {to}: {e}"));
    }
}

/// Seconds, never less than what was measured.
pub fn tenths(ms: u64) -> f64 {
    ms.div_ceil(100) as f64 / 10.0
}

/// Of the last five.
fn longest<'a>(some: impl DoubleEndedIterator<Item = &'a Pause>) -> Option<u64> {
    some.rev().take(LAST).map(|x| x.ms).max()
}

/// How long the last move of a machine stopped it.
pub fn last_pause(p: &Picture, identity: &str) -> Option<u64> {
    last_move(p, identity).map(|x| x.ms)
}

fn last_move<'a>(p: &'a Picture, identity: &str) -> Option<&'a Pause> {
    p.pauses.values().flatten().filter(|x| x.machine.as_deref() == Some(identity)).max_by_key(|x| x.at)
}

/// What is said of a drive that is too slow to know how long anything takes.
pub fn slow_drive(name: &str, ms: Option<u64>) -> Option<String> {
    ms.filter(|ms| *ms >= SLOW_DRIVE).map(|ms| format!("each write takes {:.2} s on {name}", ms as f64 / 1000.0))
}

pub fn time(seconds: u64) -> String {
    match seconds {
        0..90 => format!("{} s", seconds.max(1)),
        90..5400 => format!("{} minutes", seconds.div_ceil(60)),
        _ => format!("{:.1} hours", seconds as f64 / 3600.0),
    }
}

/// From the least to the most that something may take.
pub fn between(least: u64, most: u64) -> String {
    let (a, b) = (time(least), time(most));
    if a == b {
        return format!("About {b}");
    }
    let unit = |t: &str| t.split_once(' ').map(|(_, u)| u.to_owned());
    format!("Between {} and {b}", if unit(&a) == unit(&b) { a.split(' ').next().unwrap_or_default() } else { &a })
}

fn size(mib: u64) -> String {
    if mib < 1024 { format!("{mib} MiB") } else { format!("{:.0} GiB", mib as f64 / 1024.0) }
}

/// Up to `most` moves, each one thought of as if those before it were done.
pub fn judge(p: &Picture, most: usize) -> Verdict {
    let mut s = State::new(p);
    let mut v = Verdict::default();
    let mut why = BTreeMap::new();
    while v.proposals.len() < most {
        why.clear();
        let exposed = s.exposed();
        let next = s.for_waiting(&exposed, &mut why).or_else(|| s.for_rules(&exposed, &mut why)).or_else(|| s.for_work(&exposed, &mut why));
        let Some(next) = next else { break };
        let done = next.reason == Reason::Start;
        v.proposals.push(next);
        if done {
            // Where it starts is for high availability to decide, and the rest depends on that.
            break;
        }
    }
    v.stuck = why.into_iter().map(|(title, why)| Stuck { title, why }).collect();
    v
}
