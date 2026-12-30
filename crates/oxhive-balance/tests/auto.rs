//! Thousands of hours of clusters where the moves are made by themselves: several nodes that decide at once with what
//! each one knows, writes whose answer is lost, services and nodes that die, and people who move machines and change
//! rules meanwhile. One move at a time, none twice in a day, and for a broken rule no more moves
//! than are needed.

use oxhive_balance::mind::{Act, Doing, Mind, QUIET, START, think};
use oxhive_balance::model::{Arrival, Check, DAY, Machine, Pause, Report, SETTINGS, Seen, Settings, Used, WORK, Went, Work, report_key};
use oxhive_ha::model::Machine as Guarded;
use oxhive_ha::shared::{Capacity, Consensus, NodeView, Record, Snapshot};
use oxhive_placement::rules::{self, Book, Kind, Rule};
use serde_json::json;
use std::collections::BTreeMap;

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
    fn one_in(&mut self, n: u64) -> bool {
        self.to(n) == 0
    }
}

const CORES: f64 = 8.0;
const MEMORY: u64 = 32768;

/// Which node carries it, of which order and which step.
type Whose = (u64, u64, usize);
/// Where to, when it ends, whether well, and whose it is if nobody asked for it.
type Trip = (u64, u64, bool, Option<Whose>);

#[derive(Clone)]
struct Vm {
    id: u32,
    node: u64,
    cpu: f64,
    protected: bool,
    trip: Option<Trip>,
    /// When it last arrived somewhere because somebody moved it.
    arrived: Option<u64>,
    /// When it last left each node, which its VM manager remembers.
    left: BTreeMap<u64, u64>,
    /// Since when it is where it is, for its figures.
    since: u64,
    /// When its last move began.
    since_trip: u64,
}

struct Node {
    mind: Mind,
    /// Its service is off until then, and it does not hear the rest until then.
    off: u64,
    cut: u64,
    skew: u64,
    told: Option<u64>,
    own: Option<Report>,
    seen: Option<Seen>,
    /// Since when its clock counts.
    began: u64,
}

struct World {
    r: Rng,
    t: u64,
    records: BTreeMap<String, Record>,
    applied: u64,
    nodes: BTreeMap<u64, Node>,
    vms: BTreeMap<String, Vm>,
    maintenance: Option<(u64, u64)>,
    /// Of every machine moved by itself: when it began.
    moves: Vec<(String, u64)>,
    failed: usize,
    /// Until then the cluster takes seconds to write, or longer than what anybody waits.
    slow: u64,
    /// Of this node, the drive takes 0.9 s for each write.
    drive: Option<u64>,
    /// What it will write, and when: the key, the value and the version that was read.
    late: Vec<(u64, String, String, Option<u64>)>,
    /// Services that died with an order written and not begun, and with one begun; nodes that died with one begun;
    /// targets in maintenance with one on its way; and writes that arrived late or never.
    died: [usize; 5],
    /// Moves by hand, begun.
    by_hand: usize,
    chaos: bool,
    /// For each way, what a move really takes besides copying: one after another, and again. By chance if it is not here.
    /// For each machine, who would lose it in another node.
    people: BTreeMap<String, String>,
    roads: BTreeMap<(u64, u64), Vec<u64>>,
    /// What each VM manager remembers of those that left.
    pauses: BTreeMap<u64, Vec<Pause>>,
    seed: u64,
    /// What has happened, and what should never have.
    story: Vec<String>,
    wrong: Vec<String>,
}

fn name(i: &str) -> String {
    i.replace('i', "m")
}

impl World {
    fn new(seed: u64, chaos: bool) -> Self {
        let mut r = Rng(seed);
        let count = 2 + r.to(4);
        let start = 40 * DAY;
        let nodes = (1..=count).map(|n| (n, Node { mind: Mind::default(), off: start + r.to(60), cut: 0, skew: r.to(100), told: None, own: None, seen: None, began: start - r.to(5000) })).collect();
        let vms = (0..2 + r.to(count * 3)).map(|i| (format!("i{i}"), Vm { id: 100 + i as u32, node: 1 + r.to(count), cpu: 0.2 + r.to(100) as f64 / 60.0, protected: r.one_in(4), trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })).collect();
        let mut w = Self { r, t: start, records: BTreeMap::new(), applied: 1, nodes, vms, maintenance: None, moves: vec![], failed: 0, slow: 0, drive: None, late: vec![], died: [0; 5], by_hand: 0, chaos, people: BTreeMap::new(), roads: BTreeMap::new(), pauses: BTreeMap::new(), seed, story: vec![], wrong: vec![] };
        w.guard();
        w.always_there();
        w
    }

    /// All were made where they are, with their services looking.
    fn always_there(&mut self) {
        for (n, x) in &mut self.nodes {
            x.seen = Some(self.vms.iter().filter(|(_, v)| v.node == *n).map(|(i, _)| (i.clone(), Arrival::default())).collect());
        }
    }

    fn put(&mut self, key: &str, value: String) {
        self.applied += 1;
        self.records.insert(key.into(), Record { value, version: self.applied });
    }

    /// Whether it was written, or None if whoever asked does not know. It may still be written afterwards.
    fn write(&mut self, key: &str, value: String, expect: Option<u64>) -> Option<bool> {
        if self.chaos && (self.t < self.slow && !self.r.one_in(3) || self.r.one_in(40)) {
            self.died[4] += 1;
            if !self.r.one_in(3) {
                let at = self.t + self.r.to(40);
                self.late.push((at, key.into(), value, expect));
            }
            return None;
        }
        let same = expect.is_none_or(|v| self.records.get(key).map_or(0, |r| r.version) == v);
        if same {
            self.put(key, value);
        }
        Some(same)
    }

    /// What high availability has written: it always knows where its machines are.
    fn guard(&mut self) {
        for (i, v) in self.vms.clone().into_iter().filter(|(_, v)| v.protected) {
            let g = Guarded { identity: i.clone(), name: name(&i), cpu: 1, memory_mib: 1024, target: Some(v.node), armed: true, running: Some(1), ..Default::default() };
            self.put(&format!("ha-vm-{}", v.id), serde_json::to_string(&g).unwrap());
        }
        for n in self.nodes.keys().copied().collect::<Vec<_>>() {
            let can: BTreeMap<String, _> = self.vms.values().filter(|v| v.protected && v.node != n).map(|v| (v.id.to_string(), json!({ "yes": true, "why": "" }))).collect();
            self.put(&format!("ha-node-{n}"), json!({ "machines": [], "can_start": can, "knows": 3 }).to_string());
        }
    }

    fn snapshot(&self, id: u64) -> Snapshot {
        let nodes = self.nodes.keys().map(|n| NodeView { id: *n, name: format!("n{n}"), capacity: Capacity { cpus: CORES as u64, memory_mib: MEMORY }, maintenance: self.maintenance.is_some_and(|(m, _)| m == *n), voter: true }).collect();
        Snapshot { id, quorum: true, consensus: Consensus { saves: true }, third: None, memory: Default::default(), applied: self.applied, nodes, leases: vec![], records: self.records.clone() }
    }

    fn work(&self) -> Work {
        self.records.get(WORK).map_or_else(Work::default, |r| serde_json::from_str(&r.value).unwrap())
    }

    fn report(&self, n: u64) -> Report {
        let here = || self.vms.iter().filter(|(_, v)| v.node == n);
        // The averages of an hour and of ten minutes, of what has run here.
        let part = |v: &Vm, of: u64| (self.t.saturating_sub(v.since)).min(of) as f64 / of as f64;
        let cpu = [3600, 600].map(|of| 0.3 + here().map(|(_, v)| v.cpu * part(v, of)).sum::<f64>());
        let memory = [3600, 600].map(|of| 800.0 + here().map(|(_, v)| 1024.0 * part(v, of)).sum::<f64>());
        let machines = here().map(|(i, v)| {
            let used = (self.t - v.since >= 2700).then_some(Used { cpu: [v.cpu; 2], memory: [1024.0; 2] });
            (i.clone(), Machine { id: v.id, name: name(i), cpu: 1, memory_mib: 1024, running: true, moving: v.trip.is_some(), used, ..Default::default() })
        }).collect();
        Report { at: self.t * 1000, cores: CORES, memory_mib: MEMORY as f64, used: Some(Used { cpu: cpu.map(|c| c.min(CORES)), memory }), machines, disk_ms: Some(self.drive_of(n)), pauses: self.pauses.get(&n).cloned().unwrap_or_default(), ..Default::default() }
    }

    /// Without using up any chance, for half an hour each time.
    fn drive_of(&self, n: u64) -> u64 {
        let slow = self.drive == Some(n) || self.chaos && Rng(self.seed ^ (n << 32) ^ (self.t / 1800 * 7919)).one_in(6);
        if slow { 900 } else { 5 }
    }

    fn begin(&mut self, i: &str, to: u64, whose: Option<Whose>) {
        let (long, well) = (12 + self.r.to(200), !(self.chaos && self.r.one_in(8)));
        let road = (self.vms[i].node, to);
        let made = self.pauses.get(&road.0).map_or(0, |p| p.iter().filter(|x| x.to == format!("n{to}")).count());
        let long = self.roads.get(&road).map_or(long, |all| all[made % all.len()] + 1024 / 110);
        let v = self.vms.get_mut(i).unwrap();
        v.since_trip = self.t;
        v.trip = Some((to, self.t + long, well, whose));
        let from = v.node;
        self.tell(format!("{} {i} from n{from} to n{to}", if whose.is_some() { "by itself" } else { "by hand" }));
    }

    fn arrive(&mut self) {
        for (i, (to, end, well, whose)) in self.vms.iter().filter_map(|(i, v)| Some((i.clone(), v.trip?))).collect::<Vec<_>>() {
            if end > self.t {
                continue;
            }
            let t = self.t;
            let v = self.vms.get_mut(&i).unwrap();
            v.trip = None;
            let (from, took) = (v.node, t - v.since_trip);
            if well {
                let mib = self.nodes.get(&from).and_then(|x| x.mind.copied(&i, &format!("n{to}")));
                self.pauses.entry(from).or_default().push(Pause { machine: Some(i.clone()), to: format!("n{to}"), ms: 289, at: t, took: Some(took), mib });
                v.left.insert(v.node, t);
                (v.node, v.since, v.arrived) = (to, t, Some(t));
            } else {
                self.failed += 1;
            }
            self.tell(format!("ended {i} to n{to}: {well}"));
            self.guard();
            if let Some((n, order, at)) = whose && let Some(d) = self.nodes.get_mut(&n).and_then(|x| x.mind.doing.as_mut()).filter(|d| (d.n, d.at) == (order, at)) {
                d.end = Some(if well { Ok(Went { stopped: Some(289), took }) } else { Err("the network was cut".into()) });
            }
        }
    }

    /// What `Service` does in each round.
    fn tick(&mut self, n: u64) {
        let snap = self.snapshot(n);
        let mut x = self.nodes.remove(&n).unwrap();
        (x.mind.clock, x.mind.wall) = (self.t - x.began, self.t + x.skew);
        x.mind.learn(snap);
        let mut own = self.report(n);
        let as_told = |r: &Report| r.machines.iter().map(|(i, m)| (i.clone(), m.moving)).collect::<Vec<_>>();
        let differs = x.own.as_ref().is_none_or(|o| as_told(o) != as_told(&own));
        if differs || x.told.is_none_or(|t| self.t - t >= 300) {
            if !self.chaos || !self.r.one_in(20) {
                x.mind.went = Some(self.vms.values().filter_map(|v| Some((v.id, *v.left.get(&n)?))).collect());
            }
            x.seen = x.mind.arrivals(&mut own, x.seen.as_ref());
            x.mind.answers(&mut own);
            own.at = x.mind.wall * 1000;
            self.write(&report_key(n), serde_json::to_string(&own).unwrap(), None);
            (x.told, x.own) = (Some(self.t), Some(own));
            let mut snap = self.snapshot(n);
            snap.nodes.push(NodeView { id: n, name: format!("n{n}"), capacity: Capacity { cpus: CORES as u64, memory_mib: MEMORY }, maintenance: self.maintenance.is_some_and(|(m, _)| m == n), voter: true });
            snap.nodes.sort_by_key(|v| v.id);
            x.mind.learn(snap);
        }
        if let Some(t) = x.mind.task() {
            x.mind.thought(think(t));
        }
        let act = x.mind.act();
        let (work, expect, step) = match act {
            Act::Nothing => (None, 0, None),
            Act::Write(w, v) => (Some(w), v, None),
            Act::Begin(w, v, s) => (Some(w), v, Some(s)),
        };
        let (mut work, mut step) = (work, step);
        if let Some((w, s)) = work.as_mut().zip(step.as_ref()) {
            let answer = Check { people: self.people.get(&s.identity).cloned(), ..Default::default() };
            if let Some(other) = x.mind.asked_again(w, s, answer) {
                (**w, step) = (other, None);
                x.told = None;
            }
        }
        if let Some(w) = work {
            let wrote = self.write(WORK, serde_json::to_string(&w).unwrap(), Some(expect));
            if let Some(s) = step && wrote != Some(false) {
                let o = w.order.unwrap();
                let begins = wrote.is_some();
                if begins && self.chaos && self.r.one_in(7) {
                    // It dies between writing it and beginning.
                    self.died[0] += 1;
                    self.nodes.insert(n, x);
                    self.restart(n, 1500);
                    return;
                }
                x.mind.doing = Some(Doing { n: o.n, at: o.at, end: (!begins).then(|| Err(format!("the cluster took more than {START} s"))) });
                if begins {
                    let v = &self.vms[&s.identity];
                    if v.node != n || v.trip.is_some() {
                        x.mind.doing.as_mut().unwrap().end = Some(Err("it is no longer there".into()));
                    } else {
                        self.check(&s.identity, n, s.to);
                        self.moves.push((s.identity.clone(), self.t));
                        self.begin(&s.identity, s.to, Some((n, o.n, o.at)));
                        match self.r.to(if self.chaos { 8 } else { u64::MAX }) {
                            0 => {
                                self.died[1] += 1;
                                self.nodes.insert(n, x);
                                self.restart(n, 1500);
                                return;
                            }
                            // The whole node: the move fails, and it is silent for long enough to be taken for lost.
                            1 => {
                                self.died[2] += 1;
                                let v = self.vms.get_mut(&s.identity).unwrap();
                                v.trip = v.trip.map(|(to, _, _, whose)| (to, self.t + 5, false, whose));
                                self.nodes.insert(n, x);
                                self.restart(n, 4000);
                                return;
                            }
                            2 if self.maintenance.is_none() => {
                                self.died[3] += 1;
                                self.maintenance = Some((s.to, self.t + 5));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if let Some((s, _)) = x.mind.to_ask() {
            let key = (s.identity.clone(), s.to);
            let no = if self.chaos && self.r.one_in(10) { "it has a device of the node".into() } else { String::new() };
            let clock = x.mind.clock;
            let people = self.people.get(&key.0).cloned();
            x.mind.checks.insert(key, (Check { no, people, ..Default::default() }, clock));
            // It is told soon.
            x.told = x.told.map(|t| t.min(self.t.saturating_sub(285)));
        }
        self.nodes.insert(n, x);
    }

    fn tell(&mut self, what: String) {
        self.story.push(format!("{} {what}", self.t - 40 * DAY));
    }

    /// What must be true whenever a machine begins to move without anybody asking.
    fn check(&mut self, i: &str, from: u64, to: u64) {
        let v = &self.vms[i];
        let slow = [from, to].iter().any(|n| serde_json::from_str::<Report>(&self.records[&report_key(*n)].value).unwrap().disk_ms >= Some(250));
        let late = self.work().order.is_some_and(|o| o.at > 0);
        let wrong = [
            (self.vms.values().any(|v| v.trip.is_some_and(|t| t.3.is_some())), "with another on its way".to_string()),
            (v.protected && !self.settings().protected, "and it is protected".into()),
            (v.arrived.is_some_and(|t| self.t - t < DAY - 200), format!("and it had just been moved, {} s ago", self.t - v.arrived.unwrap_or(self.t))),
            (self.maintenance.is_some_and(|(_, since)| self.t.saturating_sub(since) >= 5), "with a node in maintenance".into()),
            (slow && !late, "with a slow drive".into()),
            (!self.settings().itself, "and nothing was to move by itself".into()),
        ];
        for (_, why) in wrong.into_iter().filter(|(is, _)| *is) {
            // Only what has to do with it.
            let of = |l: &&String| !l.contains(" i") || l.contains(&format!(" {i} "));
            let story: Vec<String> = self.story.iter().filter(of).cloned().collect();
            self.wrong.push(format!("seed {}: {i} from n{from} to n{to} at {} {why}\n    {}", self.seed, self.t - 40 * DAY, story.join("\n    ")));
        }
    }

    fn settings(&self) -> Settings {
        self.records.get(SETTINGS).map_or_else(Settings::default, |r| serde_json::from_str(&r.value).unwrap())
    }

    fn set(&mut self, itself: bool, protected: bool) {
        let s = Settings { itself, protected, since: self.t, ..Default::default() };
        self.put(SETTINGS, serde_json::to_string(&s).unwrap());
    }

    fn rule(&mut self, i: usize) -> Rule {
        let all: Vec<String> = self.vms.keys().cloned().collect();
        let (a, b) = (self.r.to(all.len() as u64) as usize, self.r.to(all.len() as u64 - 1) as usize);
        let b = if b >= a { b + 1 } else { b };
        let n = 1 + self.r.to(self.nodes.len() as u64);
        let (kind, nodes) = [(Kind::Apart, vec![]), (Kind::Together, vec![]), (Kind::Never, vec![n]), (Kind::Only, vec![n])][self.r.to(4) as usize].clone();
        let who: &[usize] = if nodes.is_empty() { &[a, b] } else { &[a] };
        Rule { id: format!("r{i}"), name: format!("r{i}"), kind, must: self.r.one_in(2), machines: who.iter().map(|x| (all[*x].clone(), name(&all[*x]))).collect(), nodes: nodes.into_iter().collect() }
    }

    fn broken(&self, book: &Book) -> usize {
        book.rules.iter().filter(|r| !r.unmet(&|i| self.vms.get(i).map(|v| v.node)).is_empty()).count()
    }

    /// The fewest machines that would have to move from `places` to be as near to these rules as now, trying every
    /// way of placing them that meets at least the ones that are met now. A rule that must be met may need to break a preference first.
    fn fewest(&self, book: &Book, places: &BTreeMap<String, u64>) -> usize {
        let here = |i: &str| self.vms.get(i).map(|v| v.node);
        let now = book.distance(&here);
        // Leaving one that was met for another that was not is as near, but it is not the same done with less.
        let met: Vec<&Rule> = book.rules.iter().filter(|r| r.unmet(&here).is_empty()).collect();
        let who: Vec<&String> = book.rules.iter().flat_map(|r| r.machines.keys()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let nodes = self.nodes.len();
        (0..nodes.pow(who.len() as u32)).filter_map(|n| {
            let at: BTreeMap<&str, u64> = who.iter().enumerate().map(|(k, i)| (i.as_str(), 1 + (n / nodes.pow(k as u32) % nodes) as u64)).collect();
            let there = |i: &str| at.get(i).copied();
            (book.distance(&there) <= now && met.iter().all(|r| r.unmet(&there).is_empty())).then(|| who.iter().filter(|i| at[i.as_str()] != places[**i]).count())
        }).min().unwrap()
    }

    /// People, and what breaks.
    fn trouble(&mut self) {
        let count = self.nodes.len() as u64;
        let n = 1 + self.r.to(count);
        match self.r.to(9000) {
            0..7 => {
                let i = self.vms.keys().nth(self.r.to(self.vms.len() as u64) as usize).unwrap().clone();
                if self.vms[&i].trip.is_none() && self.vms[&i].node != n {
                    self.by_hand += 1;
                    self.begin(&i, n, None);
                }
            }
            7..30 => {
                let rules = (0..self.r.to(4) as usize).map(|i| self.rule(i)).collect();
                let b = Book { rules };
                if b.valid().is_ok() {
                    self.put(rules::RECORD, serde_json::to_string(&b).unwrap());
                }
            }
            // The service starts again, and what it had in its head is lost.
            30..50 => self.restart(n, 0),
            50..56 => self.restart(n, 2000),
            56..62 => {
                let end = self.t + self.r.to(3000);
                self.tell(format!("n{n} cut until {}", end - 40 * DAY));
                self.nodes.get_mut(&n).unwrap().cut = end;
            }
            62..66 => self.maintenance = if self.maintenance.is_some() { None } else { Some((n, self.t)) },
            66..69 => {
                let (a, b) = (!self.r.one_in(4), self.r.one_in(2));
                self.set(a, b);
            }
            69..72 => {
                self.slow = self.t + self.r.to(3000);
                self.tell(format!("slow until {}", self.slow - 40 * DAY));
            }
            _ => {}
        }
    }

    fn restart(&mut self, n: u64, long: u64) {
        let (off, skew) = (self.t + 5 + self.r.to(long + 1), self.r.to(100));
        self.tell(format!("n{n} off until {}", off - 40 * DAY));
        let forgets = self.r.one_in(10);
        let x = self.nodes.get_mut(&n).unwrap();
        *x = Node { mind: Mind::default(), off, cut: 0, skew, told: None, own: None, seen: x.seen.take().filter(|_| !forgets), began: self.t - skew };
    }

    fn run(&mut self, seconds: u64, trouble: bool) {
        let end = self.t + seconds;
        while self.t < end {
            self.t += 5;
            self.arrive();
            let (now, later) = std::mem::take(&mut self.late).into_iter().partition(|l| l.0 <= self.t);
            self.late = later;
            for (_, key, value, expect) in now {
                if expect.is_none_or(|v| self.records.get(&key).map_or(0, |r| r.version) == v) {
                    self.put(&key, value);
                }
            }
            if trouble {
                self.trouble();
            }
            for n in self.nodes.keys().copied().collect::<Vec<_>>() {
                let x = &self.nodes[&n];
                if (self.t / 5 + n).is_multiple_of(2) && x.off <= self.t && x.cut <= self.t {
                    self.tick(n);
                }
            }
        }
    }
}

fn seeds(few: u64) -> std::ops::RangeInclusive<u64> {
    let of = |k: &str| std::env::var(k).ok().and_then(|s| s.parse::<u64>().ok());
    let first = of("OXHIVE_BALANCE_FIRST").unwrap_or(1);
    first..=first + of("OXHIVE_BALANCE_SEEDS").unwrap_or(few) - 1
}

#[test]
fn whatever_happens_it_moves_one_at_a_time_and_none_twice() {
    let (mut moves, mut failed, mut by_hand, mut ended, mut died, mut wrong) = (0, 0, 0, 0, [0; 5], vec![]);
    for seed in seeds(60) {
        let mut w = World::new(seed, true);
        w.set(true, seed % 2 == 0);
        w.run(8 * 3600, true);
        // Nobody touches it any more: what is under way ends, and what remains has a reason.
        w.chaos = false;
        w.maintenance = None;
        w.set(true, true);
        w.run(8 * 3600, false);
        if let Some(o) = w.work().order {
            w.run(1200, false);
            if w.work().order.is_some_and(|x| x.n == o.n) {
                wrong.push(format!("seed {seed}: it did not end: {o:?}"));
            }
        }
        let work = w.work();
        for i in w.vms.keys() {
            let mine: Vec<u64> = w.moves.iter().filter(|(m, _)| m == i).map(|(_, t)| *t).collect();
            // One that failed may be tried again if somebody has chosen again how it is done.
            let done = work.log.iter().flat_map(|e| &e.made).filter(|m| m.name == name(i)).count();
            if done > 1 {
                wrong.push(format!("seed {seed}: {i} was moved {done} times, begun at {mine:?}"));
            }
        }
        wrong.append(&mut w.wrong);
        (moves, failed, by_hand, ended) = (moves + w.moves.len(), failed + w.failed, by_hand + w.by_hand, ended + work.log.len());
        (0..5).for_each(|k| died[k] += w.died[k]);
    }
    println!("services that died with an order written, and begun; nodes that died with one; targets put in maintenance; writes late or lost: {died:?}");
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    println!("{moves} moves begun by themselves, {failed} of all failed, {by_hand} by hand; {ended} orders written down");
    assert!(moves > 40 && failed > 0 && by_hand > 0 && died.iter().all(|d| *d > 0), "a test in which nothing happens proves nothing");
}

#[test]
fn a_broken_rule_costs_the_fewest_moves_that_there_can_be() {
    let (mut broken, mut moves, mut left, mut wrong) = (0, 0, 0, vec![]);
    // In 2992 there are two nodes, and one move less would meet one rule by leaving another.
    for seed in seeds(60).chain([2992]) {
        let mut w = World::new(seed, false);
        w.set(true, true);
        w.run(3 * 3600, false);
        let (before, mut costs, mut before_it, mut rows, mut over) = (w.moves.len(), 0, 0, vec![], false);
        for i in 0..3 {
            let mut rule = w.rule(i);
            let when = w.t - 40 * DAY;
            // To be together may take as many as there are.
            if rule.kind == Kind::Together {
                (rule.kind, rule.nodes) = (Kind::Apart, Default::default());
            }
            let mut book: Book = w.records.get(rules::RECORD).map_or_else(Book::default, |r| serde_json::from_str(&r.value).unwrap());
            rows.push(format!("{when} rule {rule:?}"));
            book.rules.push(rule);
            // What the last one left is counted once.
            costs += w.broken(&book) - before_it;
            w.put(rules::RECORD, serde_json::to_string(&book).unwrap());
            let (places, begun): (BTreeMap<String, u64>, usize) = (w.vms.iter().map(|(i, v)| (i.clone(), v.node)).collect(), w.moves.len());
            w.run(3600, false);
            // The last one ends.
            (0..30).for_each(|_| if w.work().order.is_some() { w.run(60, false) });
            let (stage, fewest) = (w.moves.len() - begun, w.fewest(&book, &places));
            let work = w.work().log.iter().rev().take(stage).filter(|e| !e.wrong.contains("The rule")).count();
            if stage - work > fewest {
                over = true;
                rows.push(format!("{when} {stage} moves, {work} of them for work, and {fewest} were enough. Not met: {:?}", w.nodes[&1].mind.verdict().stuck));
            }
            before_it = w.broken(&book);
            left += usize::from(before_it > 0);
        }
        let made = w.moves.len() - before;
        // Too much work may cost some of its own, and says so.
        let work = w.work().log.iter().rev().take(made).filter(|e| !e.wrong.contains("The rule")).count();
        if over {
            rows.extend(w.work().log.iter().map(|e| format!("{e:?}")));
            rows.extend(w.vms.iter().map(|(i, v)| format!("{i} in n{} with {:.2}{}", v.node, v.cpu, if v.protected { ", protected" } else { "" })));
            wrong.push(format!("seed {seed}: {made} moves, {work} of them for work, and {costs} broken rules\n    {}", rows.join("\n    ")));
        }
        broken += costs;
        moves += made - work;
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    println!("{broken} broken rules cost {moves} moves; {left} times one could not be met");
    assert!(broken > 30 && moves > 30);
}

/// Updating or starting again does not begin another day.
#[test]
fn not_knowing_when_it_arrived_lasts_a_day_and_only_the_first_time() {
    let w = World::new(3, false);
    let n = *w.vms.values().map(|v| &v.node).next().unwrap();
    let look = |wall: u64, seen: Option<&Seen>| {
        let mut m = Mind::default();
        (m.wall, m.went) = (wall, Some(BTreeMap::new()));
        m.learn(w.snapshot(n));
        let mut r = w.report(n);
        let seen = m.arrivals(&mut r, seen).unwrap();
        let rests: Vec<(u64, bool)> = r.machines.values().map(|m| (m.rests, m.doubt)).collect();
        assert!(!rests.is_empty() && rests.iter().all(|x| *x == rests[0]), "{rests:?}");
        (seen, rests[0])
    };
    let (first, rests) = look(w.t, None);
    assert_eq!(rests, (DAY, true));
    let kept: Seen = serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
    let (again, rests) = look(w.t + 3600, Some(&kept));
    assert_eq!((&again, rests), (&first, (DAY - 3600, true)));
    assert_eq!(look(w.t + DAY, Some(&again)).1, (0, false));
    // The first versions wrote 0 also when they did not know.
    let old: Seen = first.keys().map(|i| (i.clone(), serde_json::from_str("0").unwrap())).collect();
    let (new, rests) = look(w.t, Some(&old));
    assert_eq!((new, rests), (first, (DAY, true)));
}

/// The rule is turned round after each move, and the services start again every hour: it waits a whole day each time,
/// and no longer.
#[test]
fn a_moved_machine_rests_a_whole_day_and_then_it_can_move_again() {
    for seed in 1..=5 {
        let mut w = World::new(seed, false);
        w.nodes.retain(|n, _| *n <= 2);
        w.vms = [("i0".to_string(), Vm { id: 100, node: 1, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })].into();
        w.records.clear();
        w.always_there();
        w.set(true, true);
        let not_on = |n: u64| serde_json::to_string(&Book { rules: vec![Rule { id: "r".into(), name: "r".into(), kind: Kind::Never, must: true, machines: [("i0".into(), "m0".into())].into(), nodes: [n].into() }] }).unwrap();
        w.put(rules::RECORD, not_on(1));
        w.run(3600, false);
        for made in 1..=2 {
            let (now, arrived) = (w.vms["i0"].node, w.vms["i0"].arrived.unwrap());
            assert_eq!((w.moves.len(), now), (made, 1 + made as u64 % 2));
            w.put(rules::RECORD, not_on(now));
            for hour in 0..23 {
                w.restart(1 + hour % 2, 0);
                w.run(3600, false);
            }
            let left = arrived + DAY - 200 - w.t;
            w.run(left, false);
            assert_eq!(w.moves.len(), made, "seed {seed}: {:?}, and it arrived at {arrived}", w.moves);
            w.run(3600, false);
            let waited = w.moves[made].1 - arrived;
            println!("seed {seed}: it moved again {waited} s after it arrived");
            assert!((DAY - 200..DAY + 1800).contains(&waited), "seed {seed}: {waited}");
        }
        assert!(w.wrong.is_empty(), "{:?}", w.wrong);
    }
}

/// It says why, and it is done as soon as it can be.
#[test]
fn it_waits_while_the_drive_of_either_node_is_slow() {
    for slow in [1, 2] {
        let mut w = World::new(1, false);
        w.nodes.retain(|n, _| *n <= 2);
        w.vms = [("i0".to_string(), Vm { id: 100, node: 1, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })].into();
        w.records.clear();
        w.always_there();
        w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![Rule { id: "r".into(), name: "r".into(), kind: Kind::Never, must: true, machines: [("i0".into(), "m0".into())].into(), nodes: [1].into() }] }).unwrap());
        w.set(true, true);
        w.drive = Some(slow);
        w.run(3 * 3600, false);
        assert_eq!(w.moves.len(), 0);
        let mind = &w.nodes[&1].mind;
        let waits = mind.view(mind.snap.as_ref().unwrap())["waits"].to_string();
        assert!(waits.contains(&format!("each write takes 0.90 s on n{slow}")), "{waits}");
        w.drive = None;
        w.run(1200, false);
        assert!(w.wrong.is_empty() && w.moves.len() == 1 && w.vms["i0"].node == 2, "{:?} {:?}", w.wrong, w.moves);
    }
}

/// Without looking at what the others wrote, two nodes order two things.
#[test]
fn only_one_of_two_that_decide_at_once_can_write() {
    let mut w = World::new(1, false);
    w.vms = [("i0", 1), ("i1", 1), ("i2", 2), ("i3", 2)].map(|(i, n)| (i.to_string(), Vm { id: 100 + i[1..].parse::<u32>().unwrap(), node: n, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })).into();
    w.records.clear();
    w.always_there();
    let two = |a: &str, b: &str| Rule { id: a.into(), name: a.into(), kind: Kind::Apart, must: true, machines: [a, b].map(|i| (i.to_string(), name(i))).into(), nodes: Default::default() };
    w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![two("i0", "i1"), two("i2", "i3")] }).unwrap());
    w.set(true, false);
    w.run(3600, false);
    assert_eq!(w.moves.len(), 2, "{:?}", w.moves);
    assert!(w.moves[1].1 - w.moves[0].1 >= 600, "{:?}", w.moves);
    assert_eq!(w.broken(&serde_json::from_str(&w.records[rules::RECORD].value).unwrap()), 0);
    // Turned off, nothing else begins.
    w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![two("i0", "i2"), two("i1", "i3"), two("i0", "i3")] }).unwrap());
    w.set(false, false);
    w.run(3600, false);
    assert_eq!(w.moves.len(), 2);
}

/// A node works out when a machine arrived from what it told before. Each time it could be a second less.
#[test]
fn the_rest_does_not_get_shorter_by_telling_it() {
    for doubt in [true, false] {
        let mut w = World::new(3, false);
        let n = *w.vms.values().map(|v| &v.node).next().unwrap();
        let mut m = Mind::default();
        m.wall = w.t;
        let mut seen: Seen = w.vms.keys().map(|i| (i.clone(), Arrival { at: w.t, doubt })).collect();
        for _ in 0..280 {
            m.wall += 300;
            m.went = Some(BTreeMap::new());
            m.learn(w.snapshot(n));
            let mut r = w.report(n);
            seen = m.arrivals(&mut r, Some(&seen)).unwrap();
            // It was measured a moment before.
            r.at = (m.wall - 1) * 1000;
            w.put(&report_key(n), serde_json::to_string(&r).unwrap());
        }
        assert!(!seen.is_empty() && seen.values().all(|a| *a == Arrival { at: w.t, doubt }), "{seen:?}");
    }
}

/// The rest know their machines for long, and one was moved to a node whose service had never started: it starts
/// just afterwards, with nothing kept.
#[test]
fn one_moved_to_a_node_before_its_service_ever_started_rests_there_too() {
    for heard in [true, false] {
        let mut w = World::new(1, false);
        let start = w.t;
        w.nodes.retain(|n, _| *n <= 3);
        for n in 1..=3 {
            w.nodes.entry(n).or_insert_with(|| Node { mind: Mind::default(), off: 0, cut: 0, skew: 0, told: None, own: None, seen: None, began: start - 1000 });
        }
        w.vms = ["i0", "i1"].map(|i| (i.to_string(), Vm { id: 100 + i[1..].parse::<u32>().unwrap(), node: 1, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })).into();
        w.records.clear();
        w.always_there();
        for (n, x) in &mut w.nodes {
            // Either the node that it left tells that it had it, or nobody ever does.
            x.off = match n { 1 if heard => 0, 1 => start + 100, 2 => 0, _ => start + 60 };
        }
        w.nodes.get_mut(&3).unwrap().seen = None;
        let never = |i: &str, n: u64| Rule { id: i.into(), name: i.into(), kind: Kind::Never, must: true, machines: [(i.to_string(), name(i))].into(), nodes: [n].into() };
        w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![never("i0", 3), never("i1", 1)] }).unwrap());
        w.set(true, true);
        w.run(5, false);
        w.vms.get_mut("i0").unwrap().trip = Some((3, start + 30, true, None));
        w.run(4 * 3600, false);
        assert!(w.wrong.is_empty(), "{:?}", w.wrong);
        assert_eq!(w.vms["i0"].node, 3);
        // The other one moves, so it was not that nothing could.
        assert_eq!(w.moves.iter().map(|m| &m.0[..]).collect::<Vec<_>>(), ["i1"], "{heard}");
        // And this one when its day is over.
        w.t = start + DAY - 1800;
        w.run(2 * 3600, false);
        assert!(w.wrong.is_empty(), "{:?}", w.wrong);
        assert_eq!(w.moves.iter().map(|m| &m.0[..]).collect::<Vec<_>>(), ["i1", "i0"], "{heard}");
        assert!(w.moves[1].1 >= start + DAY);
    }
}

/// The real times are not those that it thinks, and each way has its own. What it expects gets to be true, and with
/// that a move does not begin if it could end after the hours that somebody chose.
#[test]
fn it_learns_how_long_each_way_takes_and_keeps_within_the_chosen_hours() {
    let mut w = World::new(1, false);
    w.nodes.retain(|n, _| *n <= 2);
    w.vms = [("i0".to_string(), Vm { id: 100, node: 1, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })].into();
    w.records.clear();
    w.always_there();
    w.roads = [((1, 2), vec![70, 55, 90]), ((2, 1), vec![200, 260, 230])].into();
    let must_leave = |w: &mut World, n: u64| w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![Rule { id: "r".into(), name: "r".into(), kind: Kind::Never, must: true, machines: [("i0".into(), "m0".into())].into(), nodes: [n].into() }] }).unwrap());
    w.nodes.values_mut().for_each(|x| x.skew = 0);
    w.set(true, true);
    w.run(3600, false);
    for i in 0..14 {
        let from = w.vms["i0"].node;
        must_leave(&mut w, from);
        w.run(DAY + 3600, false);
        assert_eq!((w.moves.len(), w.vms["i0"].node), (i + 1, 3 - from), "{:?}", w.wrong);
        let m = w.work().log.last().unwrap().made[0].clone();
        // The first of each way is not known, and it says so.
        assert_eq!(m.least.is_none(), i < 2, "{m:?}");
        // From the fourth of each way on it has seen all that there is to see.
        assert!(i < 6 || m.least.unwrap() <= m.took && m.took <= m.promised, "{m:?}");
        assert!(i < 6 || m.promised < if from == 1 { 110 } else { 290 }, "one way has nothing of the other: {m:?}");
    }
    // Two or three minutes left, once it could begin: enough for what it thought at first, and for one of the two ways.
    for _ in 0..2 {
        let from = w.vms["i0"].node;
        let (now, begun) = (w.t, w.moves.len());
        must_leave(&mut w, from);
        let end = (now + QUIET + 60).div_ceil(60) + 2;
        let s = Settings { itself: true, protected: true, from: Some((now / 60 % 1440) as u32), to: Some((end % 1440) as u32), since: w.t, ..Default::default() };
        w.put(SETTINGS, serde_json::to_string(&s).unwrap());
        w.run(end * 60 - now + 600, false);
        assert_eq!(w.moves.len() - begun, usize::from(from == 1), "from n{from}: {:?}", w.moves.last());
        assert!(w.vms["i0"].trip.is_none() && w.vms["i0"].arrived.unwrap() <= end * 60, "it ended after the time chosen");
        w.set(true, true);
        w.run(DAY + 7200, false);
    }
    assert!(w.wrong.is_empty(), "{:?}", w.wrong);
}

/// Two nodes, and one machine that must leave the first one.
fn must_leave() -> World {
    let mut w = World::new(1, false);
    w.nodes.retain(|n, _| *n <= 2);
    w.vms = [("i0".to_string(), Vm { id: 100, node: 1, cpu: 0.5, protected: false, trip: None, arrived: None, left: BTreeMap::new(), since: 0, since_trip: 0 })].into();
    w.records.clear();
    w.always_there();
    w.put(rules::RECORD, serde_json::to_string(&Book { rules: vec![Rule { id: "r".into(), name: "r".into(), kind: Kind::Never, must: true, machines: [("i0".into(), "m0".into())].into(), nodes: [1].into() }] }).unwrap());
    w.set(true, true);
    w
}

/// Somebody may still do it, knowing it.
#[test]
fn it_does_not_move_a_machine_that_people_would_lose() {
    let lost = || [("i0".to_string(), "2 people have access to it here and would not have it on n2".to_string())].into();
    // Known from the first time that it was asked.
    let mut w = must_leave();
    w.people = lost();
    w.run(3 * 3600, false);
    assert_eq!((w.moves.len(), w.work().count), (0, 0));
    let mind = &w.nodes[&1].mind;
    let advised = &mind.verdict().proposals[0];
    assert!(advised.costs.contains("m0 only moves if somebody asks: 2 people have access to it here and would not have it on n2."), "{}", advised.costs);
    let waits = mind.view(mind.snap.as_ref().unwrap())["waits"].to_string();
    assert!(waits.contains("m0 only moves if somebody asks: 2 people"), "{waits}");
    w.people.clear();
    w.run(3 * 3600, false);
    assert_eq!((w.moves.len(), w.vms["i0"].node), (1, 2));
    // Given to somebody after it was asked, and before it begins.
    let mut w = must_leave();
    while w.work().order.is_none() {
        w.run(5, false);
        // Both answers and the wait of ten minutes go before.
        assert!(w.t < 41 * DAY && w.moves.is_empty());
        if w.t % DAY > QUIET - 60 {
            w.people = lost();
        }
    }
    w.run(2 * 3600, false);
    assert!(w.moves.is_empty() && w.work().order.is_none() && w.work().log.is_empty(), "{:?} {:?}", w.moves, w.work());
}

/// It is said beside the pause, or it would seem that nobody looks at what was chosen.
#[test]
fn it_says_why_it_moves_one_with_a_longer_pause_than_what_was_chosen() {
    for (own, said) in [
        (None, "although it may be stopped for longer than the 1.0 s that were chosen: what counts for that is its own last move, and it has not had any."),
        (Some(300), "what counts for that is its own last move, which stopped it for 0.3 s."),
        (Some(1500), "a rule that must be met counts for more."),
        (Some(5000), "a rule that must be met counts for more."),
    ] {
        let mut w = must_leave();
        let of = |machine: Option<&str>, to: &str, ms| Pause { machine: machine.map(Into::into), to: to.into(), ms, at: w.t - 2 * DAY, took: None, mib: None };
        w.pauses = [(1, vec![of(None, "n2", 4000)]), (2, own.map(|ms| of(Some("i0"), "n1", ms)).into_iter().collect())].into();
        while w.work().order.is_none() {
            w.run(5, false);
            assert!(w.t < 41 * DAY);
        }
        let costs = w.work().order.unwrap().proposal.costs;
        assert!(costs.contains("m0 moves by itself although it may be stopped for longer than the 1.0 s") && costs.contains(said), "{costs}");
        assert!(w.nodes[&1].mind.verdict().proposals[0].costs.contains(said));
    }
    let mut w = must_leave();
    w.pauses = [(1, vec![Pause { machine: None, to: "n2".into(), ms: 900, at: w.t - 2 * DAY, took: None, mib: None }])].into();
    while w.work().order.is_none() {
        w.run(5, false);
        assert!(w.t < 41 * DAY);
    }
    let costs = w.work().order.unwrap().proposal.costs;
    assert!(costs.contains("up to 0.9 s") && !costs.contains("by itself although"), "{costs}");
}
