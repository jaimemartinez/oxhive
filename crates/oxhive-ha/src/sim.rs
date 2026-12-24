//! A whole cluster in one thread, with virtual time and everything that can go wrong: cuts,
//! crashes, slow disks, lost and late messages, clocks at different speeds, suspended hosts. The
//! decisions are the real ones and so is the replicated state of `oxhive-cluster`; consensus
//! itself is reduced to "only a majority commits, in order". A seed always gives the same story.

use crate::clock::Ms;
use crate::core::{Action, Core, Done, Reply, Weak};
use crate::driver::{Ask, Failure, Got, Local, Off, State};
use crate::model::{Machine, Settings, Wanted, machine_key};
use crate::shared::{Capacity, Heard, LeaseView, NodeView, Record, Say, Snapshot};
use crate::simulated::{Host, hand_over, machine};
use oxhive_cluster::model::{Command, Data, NodeSpec, Outcome, PublicKey};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn range(&mut self, a: u64, b: u64) -> u64 {
        a + self.next() % (b - a + 1)
    }
    fn one_in(&mut self, n: u64) -> bool {
        self.next().is_multiple_of(n)
    }
}

/// What is taken away from the world around the decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Broken {
    /// The deadline of a machine depends on this module being alive.
    Deadlines,
    /// The VM manager starts machines without looking at the epoch.
    Epochs,
    /// Clocks much further apart than what is allowed for.
    Clocks,
    /// The clock stops while the host is suspended.
    SuspendedClock,
}

#[derive(Clone, Debug)]
struct Op {
    id: u64,
    node: usize,
    action: Action,
    /// When it reached the module of the cluster, by its clock.
    started: Ms,
    give_up: u64,
}

#[derive(Clone, Debug)]
enum Ev {
    Tick(usize, u32),
    Timeout(u64),
    Answer(u64, Reply),
    AtCluster(Op, u32),
    AtLeader(Op, usize),
    Commit(Op, usize, Command),
    LateCommit(Command),
    Applied(usize, u64),
    Back(Op, u32, u64, Outcome),
    AtManager(Op, u32),
    Deadline(usize),
    GuestOff(usize, u32, u64),
    HandOver(usize, usize, u32),
    Elect,
    Fault,
    Heal,
    HostUp(usize),
    HaUp(usize),
    ClusterUp(usize),
    ManagerUp(usize),
    Wake(usize),
    Mended(usize),
    User,
    Enter(usize),
    Calm,
}

#[derive(Default)]
struct Node {
    id: u64,
    /// How fast its clock runs, in millionths.
    rate: u64,
    /// Real time and reading of its clock when it last booted.
    boot: (u64, Ms),
    up: bool,
    asleep: bool,
    /// What it will find when it wakes up.
    frozen: Vec<Ev>,
    ha: Option<Core>,
    ha_life: u32,
    cluster: bool,
    cluster_life: u32,
    manager: bool,
    manager_life: u32,
    slow: bool,
    data: Data,
    applied: u64,
    seen: HashMap<String, (u64, Ms)>,
}

pub struct World {
    rng: Rng,
    t: u64,
    seq: u64,
    queue: BTreeMap<(u64, u64), Ev>,
    nodes: Vec<Node>,
    hosts: BTreeMap<u64, Host>,
    /// Machines being ended: they still run until then.
    dying: BTreeMap<(usize, u32), u64>,
    log: Vec<Command>,
    /// Side of each node while the network is cut.
    sides: Vec<u8>,
    leader: Option<usize>,
    pending: HashMap<u64, (usize, u32, Action, Ms)>,
    ops: u64,
    calm: bool,
    broken: Option<Broken>,
    weak: Option<Weak>,
    settings: Settings,
    trace: Option<Vec<String>>,
    wrong: Option<String>,
    pub starts: u64,
    pub takeovers: u64,
    pub moves: u64,
}

const FAULTS_UNTIL: u64 = 300_000;
const END: u64 = 900_000;
const MACHINES: u32 = 4;
/// Not protected at the beginning.
const EXTRA: u32 = 5;

impl World {
    fn new(seed: u64, broken: Option<Broken>, weak: Option<Weak>, trace: bool) -> Self {
        let mut rng = Rng(seed);
        let n = if rng.one_in(3) { 5 } else { 3 };
        let settings = Settings { poll: 1_500, node_stable: 500, backoff: 2_000, settled: 60_000, shutdown: 15_000, ..Settings::default() };
        settings.validate().unwrap();
        let mut w = Self {
            t: 0,
            seq: 0,
            queue: BTreeMap::new(),
            nodes: vec![],
            hosts: BTreeMap::new(),
            dying: BTreeMap::new(),
            log: vec![],
            sides: vec![0; n],
            leader: None,
            pending: HashMap::new(),
            ops: 0,
            calm: false,
            broken,
            weak,
            settings,
            trace: trace.then(Vec::new),
            wrong: None,
            starts: 0,
            takeovers: 0,
            moves: 0,
            rng,
        };
        for i in 0..n {
            let spec = NodeSpec {
                name: format!("n{}", i + 1),
                address: format!("n{i}:1"),
                domain: "a".into(),
                capacity: oxhive_cluster::model::Capacity { cpus: 8, memory_mib: 1000 },
            };
            w.log.push(Command::Register { data: spec, key: PublicKey([i as u8; 32]) });
        }
        // Up to 1 % faster or slower: a hundred times worse than a cheap crystal.
        let drift = if broken == Some(Broken::Clocks) { 300_000 } else { 10_000 };
        for i in 0..n {
            let rate = w.rng.range(1_000_000 - drift, 1_000_000 + drift);
            let id = if i == 0 { 1 } else { i as u64 + 1 };
            let start = w.rng.range(0, 1 << 40);
            w.nodes.push(Node { id, rate, boot: (0, start), up: true, cluster: true, manager: true, ..Default::default() });
            w.apply(i, n as u64);
            let mut h = Host::default();
            for m in 1..=MACHINES {
                h.reachable.insert(m, machine(m, 100));
                if w.rng.one_in(5) {
                    h.cannot.insert(m, "its disk is not reachable".into());
                }
            }
            w.hosts.insert(id, h);
            w.ha_up(i);
        }
        for m in 1..=EXTRA {
            let at = w.rng.range(1, n as u64);
            let h = w.hosts.get_mut(&at).unwrap();
            h.cannot.remove(&m);
            h.machines.insert(m, Local { state: State::Running { until: None }, ..machine(m, 100) });
        }
        w.at(0, Ev::Elect);
        w.at(3_000, Ev::User);
        w.at(20_000, Ev::Fault);
        w.at(FAULTS_UNTIL, Ev::Calm);
        w
    }

    fn at(&mut self, delay: u64, ev: Ev) {
        self.seq += 1;
        self.queue.insert((self.t + delay, self.seq), ev);
    }

    fn say(&mut self, what: impl FnOnce() -> String) {
        let t = self.t;
        if let Some(v) = &mut self.trace {
            v.push(format!("{:>7}.{:03} {}", t / 1000, t % 1000, what()));
        }
    }

    fn clock(&self, n: usize) -> Ms {
        let (t, base) = self.nodes[n].boot;
        base + (self.t - t) * self.nodes[n].rate / 1_000_000
    }

    fn linked(&self, a: usize, b: usize) -> bool {
        let ok = |n: usize| self.nodes[n].up && !self.nodes[n].asleep && self.nodes[n].cluster;
        ok(a) && ok(b) && self.sides[a] == self.sides[b]
    }

    fn majority(&self, n: usize) -> bool {
        (0..self.nodes.len()).filter(|o| self.linked(n, *o)).count() * 2 > self.nodes.len()
    }

    /// Mostly quick, sometimes not, and much worse with a slow disk.
    fn delay(&mut self, n: usize) -> u64 {
        let slow = self.nodes[n].slow;
        match self.rng.range(0, 99) {
            0..=2 => self.rng.range(1_000, 8_000),
            3..=30 if slow => self.rng.range(1_000, 12_000),
            _ if slow => self.rng.range(20, 1_000),
            _ => self.rng.range(1, 60),
        }
    }

    fn apply(&mut self, n: usize, upto: u64) -> Outcome {
        let now = self.clock(n);
        let mut last = Outcome::Done;
        if self.nodes[n].applied >= upto {
            return last;
        }
        let voters: BTreeSet<u64> = (1..=self.nodes.len() as u64).collect();
        let node = &mut self.nodes[n];
        while node.applied < upto {
            let i = node.applied + 1;
            // The first ones register the nodes: 1, 2, 3...
            last = node.data.apply(i, &self.log[node.applied as usize], &if i <= voters.len() as u64 { BTreeSet::new() } else { voters.clone() });
            node.applied = i;
        }
        let leases = &node.data.leases;
        node.seen.retain(|k, (r, _)| leases.get(k).is_some_and(|l| l.renewed == *r));
        for (k, l) in leases {
            if !node.seen.contains_key(k) {
                node.seen.insert(k.clone(), (l.renewed, now));
            }
        }
        last
    }

    // ---- What the module asks ----

    fn step(&mut self, n: usize, done: Option<Done>) {
        let now = self.clock(n);
        let Some(core) = &mut self.nodes[n].ha else { return };
        for action in core.step(now, done) {
            self.ask(n, action);
        }
    }

    fn ask(&mut self, n: usize, action: Action) {
        self.ops += 1;
        let (id, now) = (self.ops, self.clock(n));
        self.pending.insert(id, (n, self.nodes[n].ha_life, action.clone(), now));
        let wait = self.rng.range(1, 10);
        let op = Op { id, node: n, action, started: 0, give_up: self.t + 5_000 };
        match &op.action {
            Action::Shared(_) => {
                self.at(7_000, Ev::Timeout(id));
                self.at(wait, Ev::AtCluster(op, self.nodes[n].cluster_life));
            }
            Action::Driver(_) => {
                self.at(5_000, Ev::Timeout(id));
                // Some wait in a queue until long after whoever asked has given up.
                let wait = if !self.calm && self.rng.one_in(25) { self.rng.range(3_000, 16_000) } else { self.delay(n) };
                self.at(wait, Ev::AtManager(op, self.nodes[n].manager_life));
            }
        }
    }

    fn unknown(op: &Op) -> Reply {
        let e = Failure::Unknown("no answer".into());
        if matches!(op.action, Action::Shared(_)) { Reply::Shared(Err(e)) } else { Reply::Driver(Err(e)) }
    }

    fn answer(&mut self, id: u64, reply: Reply) {
        // Whoever asked may no longer be there, or be tired of waiting.
        let Some((n, life, action, sent)) = self.pending.remove(&id) else { return };
        if self.nodes[n].ha_life == life && self.nodes[n].ha.is_some() {
            self.step(n, Some(Done { action, sent, reply }));
        }
    }

    fn snapshot(&self, n: usize) -> Snapshot {
        let node = &self.nodes[n];
        let nodes = node.data.nodes.values().map(|x| NodeView {
            id: x.id,
            name: x.data.name.clone(),
            capacity: Capacity { cpus: x.data.capacity.cpus.into(), memory_mib: x.data.capacity.memory_mib },
            maintenance: x.maintenance,
            voter: true,
        });
        let leases = node.data.leases.values().map(|l| LeaseView { vm: l.vm.clone(), node: l.node, epoch: l.epoch, renewed: l.renewed });
        let records = node.data.records.iter().map(|(k, r)| (k.clone(), Record { value: r.value.clone(), version: r.version }));
        Snapshot {
            id: node.id,
            quorum: self.leader.is_some_and(|l| self.linked(n, l)),
            applied: node.applied,
            nodes: nodes.collect(),
            leases: leases.collect(),
            records: records.collect(),
        }
    }

    fn at_cluster(&mut self, mut op: Op, life: u32) {
        let n = op.node;
        if !self.nodes[n].cluster || self.nodes[n].cluster_life != life {
            return self.answer(op.id, Self::unknown(&op));
        }
        let Action::Shared(say) = &op.action else { return };
        if *say == Say::Read {
            let s = Box::new(self.snapshot(n));
            let late = !self.calm && self.rng.one_in(12);
            let wait = if late { self.rng.range(500, 6_900) } else { self.rng.range(1, 30) };
            return self.at(wait, Ev::Answer(op.id, Reply::Shared(Ok(Heard::Snapshot(s)))));
        }
        if op.started == 0 {
            op.started = self.clock(n);
        }
        match self.leader.filter(|l| self.linked(n, *l)) {
            Some(l) => {
                let wait = self.rng.range(1, 40);
                // Repeating a request is allowed, and the copy may arrive very late.
                if self.rng.one_in(40) {
                    let late = self.rng.range(100, 40_000);
                    self.at(late, Ev::AtLeader(Op { id: 0, ..op.clone() }, l));
                }
                self.at(wait, Ev::AtLeader(op, l));
            }
            None if self.t < op.give_up => self.at(200, Ev::AtCluster(op, life)),
            None => self.answer(op.id, Self::unknown(&op)),
        }
    }

    fn at_leader(&mut self, op: Op, l: usize) {
        if !self.linked(op.node, l) || self.leader != Some(l) {
            return;
        }
        let me = self.nodes[op.node].id;
        let Action::Shared(say) = op.action.clone() else { return };
        let command = match say {
            Say::Read => return,
            Say::Acquire { lease, duration } => {
                let mut expired = None;
                let node = &self.nodes[l];
                if let Some(c) = node.data.leases.get(&lease).filter(|c| c.node != me) {
                    let (renewed, seen) = node.seen[&lease];
                    let wait = c.wait().as_millis() as u64;
                    let wait = if self.weak == Some(Weak::TakeWithoutWaiting) { 0 } else { wait };
                    if self.clock(l) < seen + wait {
                        return self.answer(op.id, Reply::Shared(Err(Failure::Refused("held by another node".into()))));
                    }
                    expired = Some(renewed);
                }
                Command::Grant { vm: lease, node: me, duration_ms: duration, expired }
            }
            Say::Renew { lease, epoch } => Command::Renew { vm: lease, node: me, epoch },
            Say::Release { lease, epoch } => {
                // The origin adds the renewal it knows about.
                let Some(c) = self.nodes[op.node].data.leases.get(&lease).filter(|c| c.epoch == epoch) else { return };
                Command::Release { vm: lease, node: me, epoch, renewed: c.renewed }
            }
            Say::Put { key, value, expect } => Command::Record { key, value, expect },
            Say::Flag { node, active } => Command::Maintenance { node, active },
        };
        let wait = self.delay(l);
        self.at(wait, Ev::Commit(op, l, command));
    }

    fn commit(&mut self, op: Op, l: usize, command: Command) {
        if self.leader != Some(l) || !self.majority(l) {
            // Part of the cluster may have it, and a later leader may commit it.
            if self.rng.one_in(2) {
                let wait = self.rng.range(500, 15_000);
                self.at(wait, Ev::LateCommit(command));
            }
            return;
        }
        let (index, outcome) = self.append(l, command);
        if !self.rng.one_in(50) {
            let wait = self.rng.range(1, 40);
            let life = self.nodes[op.node].cluster_life;
            self.at(wait, Ev::Back(op, life, index, outcome));
        }
    }

    fn append(&mut self, l: usize, command: Command) -> (u64, Outcome) {
        self.apply(l, self.log.len() as u64);
        self.check_delete(l, &command);
        self.log.push(command);
        let index = self.log.len() as u64;
        let outcome = self.apply(l, index);
        for o in (0..self.nodes.len()).filter(|o| *o != l && self.linked(l, *o)).collect::<Vec<_>>() {
            let wait = self.delay(o);
            self.at(wait, Ev::Applied(o, index));
        }
        (index, outcome)
    }

    /// Whoever sees that the protection is gone may start it by hand wherever they like.
    fn check_delete(&mut self, l: usize, command: &Command) {
        let Command::Record { key, value: None, expect } = command else { return };
        let Some(r) = self.nodes[l].data.records.get(key).filter(|r| r.version == *expect) else { return };
        let Ok(m) = serde_json::from_str::<Machine>(&r.value) else { return };
        let id: u32 = key.rsplit('-').next().unwrap().parse().unwrap();
        if m.armed && !self.copies(id).is_empty() {
            self.wrong = Some(format!("machine {id} is no longer protected but still runs on {:?}", self.copies(id)));
        }
    }

    fn back(&mut self, op: Op, life: u32, index: u64, outcome: Outcome) {
        let n = op.node;
        if op.id == 0 || self.nodes[n].cluster_life != life || !self.nodes[n].cluster {
            return;
        }
        if !self.leader.is_some_and(|l| self.linked(n, l)) {
            return;
        }
        // Whoever writes sees its own change afterwards.
        self.apply(n, index);
        let r = match outcome {
            Outcome::Rejection(r) => Err(Failure::Refused(r.message)),
            Outcome::Lease(l) => {
                let valid = (op.started + l.duration_ms).saturating_sub(self.clock(n));
                Ok(Heard::Lease { epoch: l.epoch, valid })
            }
            _ => Ok(Heard::Done),
        };
        let wait = self.delay(n);
        self.at(wait, Ev::Answer(op.id, Reply::Shared(r)));
    }

    // ---- The VM manager and its machines ----

    fn at_manager(&mut self, op: Op, life: u32) {
        let n = op.node;
        if !self.nodes[n].manager || self.nodes[n].manager_life != life {
            return self.answer(op.id, Self::unknown(&op));
        }
        // It says that a machine is off when it is, not before.
        if let Some(until) = self.dying.iter().filter(|((h, _), _)| *h == n).map(|(_, t)| *t).max() {
            return self.at(until - self.t + 1, Ev::AtManager(op, life));
        }
        let Action::Driver(ask) = &op.action else { return };
        let (now, id) = (self.clock(n), self.nodes[n].id);
        let host = self.hosts.get_mut(&id).unwrap();
        if let (Some(Broken::Epochs), Ask::Start { id, .. }) = (self.broken, ask)
            && let Some(l) = host.machines.get_mut(id)
        {
            l.epoch = 0;
        }
        let r = host.call(now, ask);
        if !matches!(ask, Ask::List | Ask::CanStart { .. } | Ask::CanMove { .. }) && (r.is_err() || !matches!(ask, Ask::Extend { .. })) {
            let (name, r) = (format!("n{id} {ask:?}"), r.clone());
            self.say(|| format!("{name} -> {r:?}"));
        }
        if r == Ok(Got::Done) {
            match ask.clone() {
                Ask::Start { epoch, .. } => {
                    self.starts += 1;
                    self.takeovers += u64::from(epoch > 0);
                }
                Ask::Shutdown { id } if !self.rng.one_in(4) => {
                    let wait = self.rng.range(500, 12_000);
                    let epoch = self.hosts[&(n as u64 + 1)].machines.get(&id).map_or(0, |l| l.epoch);
                    self.at(wait, Ev::GuestOff(n, id, epoch));
                }
                Ask::Migrate { id, to } => {
                    let wait = self.rng.range(1_000, 25_000);
                    self.at(wait, Ev::HandOver(n, to.id as usize - 1, id));
                }
                _ => {}
            }
        }
        self.set_deadlines(n);
        let wait = self.rng.range(1, 30);
        self.at(wait, Ev::Answer(op.id, Reply::Driver(r)));
    }

    fn set_deadlines(&mut self, n: usize) {
        if self.broken == Some(Broken::Deadlines) {
            // Kept in the head of a process that may die.
            for l in self.hosts.get_mut(&(n as u64 + 1)).unwrap().machines.values_mut() {
                if let State::Running { until: Some(u) } = &mut l.state {
                    *u = Ms::MAX / 4;
                }
            }
            return;
        }
        let (now, rate) = (self.clock(n), self.nodes[n].rate);
        let next = self.hosts[&(n as u64 + 1)].machines.values().filter_map(|l| match l.state {
            State::Running { until: Some(u) } => Some(u.saturating_sub(now)),
            _ => None,
        });
        if let Some(left) = next.min() {
            self.at(left * 1_000_000 / rate + 1, Ev::Deadline(n));
        }
    }

    fn deadline(&mut self, n: usize, at_once: bool) {
        let now = self.clock(n);
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        let before: Vec<u32> = host.machines.keys().copied().filter(|m| host.runs(*m)).collect();
        host.expire(now);
        let ended: Vec<u32> = before.into_iter().filter(|m| !host.runs(*m)).collect();
        for m in ended {
            self.say(|| format!("n{} deadline of {m}", n + 1));
            if !at_once {
                let take = self.rng.range(0, self.settings.kill_budget * 9 / 10);
                self.dying.insert((n, m), self.t + take);
                self.at(take, Ev::Deadline(n));
            }
        }
        let t = self.t;
        self.dying.retain(|_, end| *end > t);
        self.set_deadlines(n);
    }

    fn guest_off(&mut self, n: usize, id: u32, epoch: u64, why: Off) {
        if let Some(l) = self.hosts.get_mut(&(n as u64 + 1)).unwrap().machines.get_mut(&id)
            && l.epoch >= epoch
            && matches!(l.state, State::Running { .. })
        {
            l.state = State::Off { why };
            self.say(|| format!("n{} machine {id} went off: {why:?}", n + 1));
        }
    }

    fn hand_over(&mut self, a: usize, b: usize, id: u32) {
        let (from, to) = (a as u64 + 1, b as u64 + 1);
        let ok = self.nodes[a].manager && self.nodes[b].manager && self.linked(a, b) && !self.rng.one_in(4);
        if ok {
            hand_over(&mut self.hosts, id, from, to);
            self.moves += 1;
        } else if let Some(l) = self.hosts.get_mut(&from).unwrap().machines.get_mut(&id).filter(|l| l.state == State::Moving) {
            l.state = State::Running { until: None };
            l.note = "the network was cut".into();
        }
        self.say(|| format!("machine {id} from n{from} to n{to}: {ok}"));
    }

    /// Nodes on which it is executing right now.
    fn copies(&self, id: u32) -> Vec<u64> {
        let on = |n: &usize| {
            let x = &self.nodes[*n];
            x.up && !x.asleep && (self.hosts[&x.id].runs(id) || self.dying.contains_key(&(*n, id)))
        };
        (0..self.nodes.len()).filter(on).map(|n| n as u64 + 1).collect()
    }

    // ---- What goes wrong ----

    fn ha_up(&mut self, n: usize) {
        let mut core = Core::new(self.settings.clone());
        core.weak = self.weak;
        self.nodes[n].ha = Some(core);
        self.nodes[n].ha_life += 1;
        self.at(0, Ev::Tick(n, self.nodes[n].ha_life));
    }

    fn cluster_up(&mut self, n: usize) {
        if self.nodes[n].cluster {
            return;
        }
        self.nodes[n].cluster = true;
        // It does not know when it saw each renewal, so it counts from now.
        let now = self.clock(n);
        self.nodes[n].seen.values_mut().for_each(|(_, at)| *at = now);
    }

    fn crash(&mut self, n: usize) {
        let x = &mut self.nodes[n];
        (x.up, x.asleep, x.ha, x.cluster, x.manager) = (false, false, None, false, false);
        x.frozen.clear();
        x.ha_life += 1;
        x.cluster_life += 1;
        x.manager_life += 1;
        self.dying.retain(|(h, _), _| *h != n);
        let forget = self.rng.one_in(2);
        for l in self.hosts.get_mut(&(n as u64 + 1)).unwrap().machines.values_mut() {
            if matches!(l.state, State::Running { .. } | State::Moving) {
                l.state = State::Off { why: Off::Idle };
            }
            if forget {
                l.epoch = 0;
            }
        }
    }

    fn fault(&mut self) {
        if self.calm {
            return;
        }
        let n = self.rng.range(0, self.nodes.len() as u64 - 1) as usize;
        let long = self.rng.range(500, 70_000);
        let what = self.rng.range(0, 11);
        self.say(|| format!("fault {what} on n{} for {long}", n + 1));
        match what {
            0..=2 => {
                for i in 0..self.sides.len() {
                    self.sides[i] = self.rng.range(0, 1) as u8;
                }
                self.at(long, Ev::Heal);
            }
            3 if self.nodes[n].up => {
                self.crash(n);
                self.at(long, Ev::HostUp(n));
            }
            4 | 5 if self.nodes[n].up => {
                self.nodes[n].ha = None;
                self.nodes[n].ha_life += 1;
                self.at(long, Ev::HaUp(n));
            }
            6 if self.nodes[n].up => {
                self.nodes[n].cluster = false;
                self.nodes[n].cluster_life += 1;
                self.at(long / 3, Ev::ClusterUp(n));
            }
            7 if self.nodes[n].up => {
                self.nodes[n].manager = false;
                self.nodes[n].manager_life += 1;
                self.at(long / 2, Ev::ManagerUp(n));
            }
            8 if self.nodes[n].up && !self.nodes[n].asleep => {
                self.nodes[n].asleep = true;
                self.at(long, Ev::Wake(n));
            }
            9 => self.nodes[n].slow = !self.nodes[n].slow,
            10 => {
                let id = self.rng.range(1, EXTRA.into()) as u32;
                if !self.nodes[n].asleep {
                    self.guest_off(n, id, 0, Off::Crashed);
                }
            }
            _ => {
                self.hosts.get_mut(&(n as u64 + 1)).unwrap().broken = true;
                self.at(long / 2, Ev::Mended(n));
            }
        }
        let wait = self.rng.range(500, 25_000);
        self.at(wait, Ev::Fault);
    }

    fn wake(&mut self, n: usize) {
        if !self.nodes[n].asleep {
            return;
        }
        if self.broken == Some(Broken::SuspendedClock) {
            // As if the time it slept had not existed.
            let back = self.rng.range(10_000, 60_000);
            self.nodes[n].boot.1 = self.nodes[n].boot.1.saturating_sub(back);
        }
        self.nodes[n].asleep = false;
        let t = self.t;
        self.dying.retain(|(h, _), end| *h != n || *end > t);
        // docs/HA.md says why this instant is assumed to be nothing.
        self.deadline(n, true);
        for ev in std::mem::take(&mut self.nodes[n].frozen) {
            self.at(1, ev);
        }
    }

    fn user(&mut self) {
        let n = self.rng.range(0, self.nodes.len() as u64 - 1) as usize;
        let id = self.rng.range(1, MACHINES.into()) as u32;
        let what = if self.t < 25_000 { 0 } else { self.rng.range(0, 14) };
        let now = self.clock(n);
        if what <= 4 {
            self.start_by_hand(n, id);
        }
        if !self.nodes[n].asleep && let Some(core) = &mut self.nodes[n].ha {
            let say = match what {
                0..=4 => (1..=MACHINES).find_map(|id| core.protect(id, id % 2, now).ok()),
                5 => core.want(id, Wanted::Stopped).ok(),
                6..=9 => core.want(id, Wanted::Running).ok(),
                10 => core.unprotect_request(id).ok(),
                11 | 12 => {
                    core.want_plan(now);
                    self.at(6_000, Ev::Enter(n));
                    None
                }
                _ => (1..=5).find_map(|n| core.stop_maintenance(n).ok()),
            };
            if let Some(say) = say {
                self.say(|| format!("person on n{}: {say:?}", n + 1));
                self.ask(n, Action::Shared(say));
            }
        }
        if !self.calm {
            let wait = if self.t < 25_000 { 700 } else { self.rng.range(1_000, 25_000) };
            self.at(wait, Ev::User);
        }
    }

    /// Somebody starts a machine that nobody protects and that runs nowhere, as they always did.
    fn start_by_hand(&mut self, n: usize, id: u32) {
        let last = self.nodes.iter().max_by_key(|x| x.applied).unwrap();
        let free = last.applied == self.log.len() as u64 && !last.data.records.contains_key(&machine_key(id));
        let nowhere = self.copies(id).is_empty() && !self.hosts.values().any(|h| h.runs(id));
        if !free || !nowhere || !self.nodes[n].manager || self.nodes[n].asleep {
            return;
        }
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        if let Some(l) = host.machines.get_mut(&id).filter(|l| !l.marked && matches!(l.state, State::Off { .. })) {
            l.state = State::Running { until: None };
            self.say(|| format!("n{} machine {id} started by hand", n + 1));
        }
    }

    fn enter(&mut self, n: usize) {
        let now = self.clock(n);
        if self.calm || self.nodes[n].asleep {
            return;
        }
        let Some(core) = &self.nodes[n].ha else { return };
        if let Some(p) = core.plan(now)
            && let Ok(say) = core.start_maintenance(&p.id, true, now)
        {
            self.say(|| format!("maintenance of n{}: {}", n + 1, p.summary));
            self.ask(n, Action::Shared(say));
        }
    }

    fn elect(&mut self) {
        if self.leader.is_some_and(|l| !self.majority(l)) {
            self.leader = None;
        }
        // Sometimes it changes for no reason.
        if self.leader.is_none() && self.rng.one_in(3) || self.rng.one_in(120) {
            let l = self.rng.range(0, self.nodes.len() as u64 - 1) as usize;
            if self.majority(l) {
                self.leader = Some(l);
            }
        }
        if let Some(l) = self.leader {
            for o in (0..self.nodes.len()).filter(|o| self.linked(l, *o)).collect::<Vec<_>>() {
                if self.nodes[o].applied < self.log.len() as u64 {
                    let wait = self.delay(o);
                    self.at(wait, Ev::Applied(o, self.log.len() as u64));
                }
            }
        }
        self.at(400, Ev::Elect);
    }

    /// Everything is repaired. From here on it has to sort itself out.
    fn repair(&mut self) {
        self.calm = true;
        self.sides.fill(0);
        for n in 0..self.nodes.len() {
            self.nodes[n].slow = false;
            self.at(1, Ev::HostUp(n));
            self.at(2, Ev::Wake(n));
            self.at(3, Ev::HaUp(n));
            self.at(3, Ev::ClusterUp(n));
            self.at(3, Ev::ManagerUp(n));
        }
        for h in self.hosts.values_mut() {
            h.broken = false;
            h.cannot.clear();
        }
    }

    // ---- Time ----

    fn node_of(ev: &Ev) -> Option<usize> {
        match ev {
            Ev::Tick(n, _) | Ev::Applied(n, _) | Ev::Deadline(n) | Ev::GuestOff(n, ..) | Ev::Enter(n) => Some(*n),
            Ev::AtCluster(op, _) | Ev::AtManager(op, _) | Ev::Back(op, ..) => Some(op.node),
            Ev::AtLeader(_, l) | Ev::Commit(_, l, _) => Some(*l),
            _ => None,
        }
    }

    fn handle(&mut self, ev: Ev) {
        let asleep = match &ev {
            Ev::Answer(id, _) | Ev::Timeout(id) => self.pending.get(id).map(|p| p.0),
            e => Self::node_of(e),
        };
        if let Some(n) = asleep.filter(|n| self.nodes[*n].asleep) {
            return self.nodes[n].frozen.push(ev);
        }
        match ev {
            Ev::Tick(n, life) => {
                if self.nodes[n].ha_life == life && self.nodes[n].ha.is_some() {
                    self.step(n, None);
                    self.at(1_000, Ev::Tick(n, life));
                }
            }
            Ev::Timeout(id) => {
                if let Some((node, _, action, _)) = self.pending.get(&id).cloned() {
                    self.answer(id, Self::unknown(&Op { id, node, action, started: 0, give_up: 0 }));
                }
            }
            Ev::Answer(id, r) => self.answer(id, r),
            Ev::AtCluster(op, life) => self.at_cluster(op, life),
            Ev::AtLeader(op, l) => self.at_leader(op, l),
            Ev::Commit(op, l, c) => self.commit(op, l, c),
            Ev::LateCommit(c) => {
                if let Some(l) = self.leader.filter(|l| self.majority(*l)) {
                    self.append(l, c);
                }
            }
            Ev::Applied(n, upto) => {
                if self.nodes[n].cluster {
                    self.apply(n, upto);
                }
            }
            Ev::Back(op, life, i, o) => self.back(op, life, i, o),
            Ev::AtManager(op, life) => self.at_manager(op, life),
            Ev::Deadline(n) => {
                if self.nodes[n].up {
                    self.deadline(n, false);
                }
            }
            Ev::GuestOff(n, id, epoch) => self.guest_off(n, id, epoch, Off::Asked),
            Ev::HandOver(a, b, id) => self.hand_over(a, b, id),
            Ev::Elect => self.elect(),
            Ev::Fault => self.fault(),
            Ev::Heal => self.sides.fill(0),
            Ev::HostUp(n) => {
                if !self.nodes[n].up {
                    self.nodes[n].up = true;
                    let since = self.rng.range(0, 100_000);
                    self.nodes[n].boot = (self.t, since);
                    self.nodes[n].manager = true;
                    self.cluster_up(n);
                    self.ha_up(n);
                }
            }
            Ev::HaUp(n) => {
                if self.nodes[n].up && self.nodes[n].ha.is_none() {
                    self.ha_up(n);
                }
            }
            Ev::ClusterUp(n) => {
                if self.nodes[n].up {
                    self.cluster_up(n);
                }
            }
            Ev::ManagerUp(n) => self.nodes[n].manager |= self.nodes[n].up,
            Ev::Wake(n) => self.wake(n),
            Ev::Mended(n) => self.hosts.get_mut(&(n as u64 + 1)).unwrap().broken = false,
            Ev::User => self.user(),
            Ev::Enter(n) => self.enter(n),
            Ev::Calm => self.repair(),
        }
    }

    /// Until something that must never happen happens, or the end.
    fn run(&mut self) -> Result<(), String> {
        let (mut next, mut asked, mut good) = (FAULTS_UNTIL + 20_000, 0, 0);
        while let Some(((t, _), ev)) = self.queue.pop_first() {
            self.t = t;
            if t >= END {
                break;
            }
            if self.calm && (self.broken.is_some() || self.weak.is_some()) {
                // Only the damage matters.
                return Ok(());
            }
            if self.calm && t > next {
                next += 10_000;
                good = if self.settled().is_ok() { good + 1 } else { 0 };
                if good == 4 {
                    return Ok(());
                }
                // A person puts back what gave up, was off or in maintenance, a few times.
                if asked < 10 {
                    asked += 1;
                    self.tidy();
                }
            }
            self.handle(ev);
            if let Some(e) = self.wrong.take() {
                return Err(e);
            }
            for id in 1..=EXTRA {
                let on = self.copies(id);
                if on.len() > 1 {
                    return Err(format!("machine {id} runs at once on nodes {on:?}"));
                }
            }
        }
        self.settled()
    }

    fn tidy(&mut self) {
        let Some(n) = (0..self.nodes.len()).find(|n| self.nodes[*n].ha.is_some()) else { return };
        let mut says = vec![];
        let core = self.nodes[n].ha.as_ref().unwrap();
        for node in 1..=self.nodes.len() as u64 {
            says.extend(core.stop_maintenance(node));
        }
        for m in core.status(0).machines {
            if m.record.gave_up || m.record.wanted == Wanted::Stopped && !m.record.leaving {
                says.extend(core.want(m.id, Wanted::Running));
            }
        }
        for s in says {
            self.ask(n, Action::Shared(s));
        }
    }

    /// With everything repaired, what is protected runs, and what was asked for is done.
    fn settled(&self) -> Result<(), String> {
        let data = &self.nodes[0].data;
        if let Some(n) = data.nodes.values().find(|n| n.maintenance) {
            return Err(format!("{} is still in maintenance", n.data.name));
        }
        for id in 1..=MACHINES {
            let Some(r) = data.records.get(&machine_key(id)) else { continue };
            let m: Machine = serde_json::from_str(&r.value).unwrap();
            let on = self.copies(id);
            if m.leaving || !m.armed || m.wanted == Wanted::Running && on.len() != 1 {
                return Err(format!("machine {id} did not settle: on {on:?}, {m:?}"));
            }
        }
        Ok(())
    }
}

fn story(seed: u64, broken: Option<Broken>, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    let mut w = World::new(seed, broken, weak, trace);
    let r = w.run();
    (w, r)
}

/// Runs `count` seeds on all processors, until `stop` says so.
fn many(count: u64, broken: Option<Broken>, weak: Option<Weak>, stop: impl Fn(u64, World, Result<(), String>) -> bool + Sync) {
    let next = AtomicU64::new(std::env::var("OXHIVE_HA_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1));
    let last = next.load(Ordering::Relaxed) + count;
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get()).min(8) {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= last {
                        return;
                    }
                    let (w, r) = story(seed, broken, weak, false);
                    if stop(seed, w, r) {
                        next.store(last, Ordering::Relaxed);
                    }
                }
            });
        }
    });
}

#[test]
fn never_two_and_always_one_in_the_end() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2_000);
    let failed = std::sync::Mutex::new(vec![]);
    let (starts, moves) = (AtomicU64::new(0), AtomicU64::new(0));
    many(count, None, None, |seed, w, r| {
        starts.fetch_add(w.starts, Ordering::Relaxed);
        moves.fetch_add(w.moves, Ordering::Relaxed);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let (w, _) = story(*seed, None, None, true);
        w.nodes.iter().enumerate().for_each(|(n, x)| {
            let status = x.ha.as_ref().map(|c| serde_json::to_string_pretty(&c.status(w.clock(n))).unwrap());
            println!("n{}: {}\n{:?}", n + 1, status.unwrap_or_default(), w.hosts[&x.id].machines.values().collect::<Vec<_>>());
        });
        let trace = w.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    println!("{count} seeds, {starts:?} starts, {moves:?} moves");
    // A simulator in which nothing happens proves nothing.
    assert!(count < 100 || starts.into_inner() > count * 2 && moves.into_inner() > count / 20);
}

/// Without each of the rules, the simulator has to find two copies at once.
#[test]
fn every_rule_is_needed() {
    let weak = [
        Weak::DeadlineFromReply,
        Weak::StartWithoutClaim,
        Weak::ReleaseWithoutStopping,
        Weak::TakeWithoutWaiting,
        Weak::ArmWithoutDeadline,
        Weak::MoveWhileArmed,
        Weak::DeleteWithoutLease,
    ];
    let broken = [Broken::Deadlines, Broken::Epochs, Broken::Clocks, Broken::SuspendedClock];
    let all = weak.map(|w| (None, Some(w))).into_iter().chain(broken.map(|b| (Some(b), None)));
    let mut unnoticed = vec![];
    for (broken, weak) in all {
        let name = broken.map(|b| format!("{b:?}")).or(weak.map(|w| format!("{w:?}"))).unwrap_or_default();
        if std::env::var("OXHIVE_HA_RULE").is_ok_and(|r| r != name) {
            continue;
        }
        let found = std::sync::Mutex::new(None);
        many(8_000, broken, weak, |seed, _, r| match r {
            Err(e) if e.contains("runs at once") || e.contains("still runs") => {
                found.lock().unwrap().get_or_insert((seed, e));
                true
            }
            _ => false,
        });
        match found.into_inner().unwrap() {
            Some((seed, e)) => println!("without {name}: seed {seed}: {e}"),
            None => unnoticed.push(name),
        }
    }
    assert!(unnoticed.is_empty(), "nothing goes wrong without {unnoticed:?}");
}

/// Five nodes without surprises, all the machines protected on the first one, up to 30 s.
fn quiet() -> World {
    let mut w = World::new(12, None, None, true);
    w.queue.retain(|_, e| !matches!(e, Ev::Fault | Ev::User | Ev::Calm));
    w.calm = true;
    for h in w.hosts.values_mut() {
        h.cannot.clear();
        h.machines.clear();
    }
    let first = w.hosts.get_mut(&1).unwrap();
    first.machines = (1..=MACHINES).map(|m| (m, Local { state: State::Running { until: None }, ..machine(m, 100) })).collect();
    w.until(10_000);
    let now = w.clock(0);
    for m in 1..=MACHINES {
        // The last one goes first.
        let say = w.nodes[0].ha.as_ref().unwrap().protect(m, MACHINES - m, now).unwrap();
        w.ask(0, Action::Shared(say));
    }
    w.until(30_000);
    assert!((1..=MACHINES).all(|m| w.record(m).armed && w.record(m).running.is_some()));
    w
}

impl World {
    fn until(&mut self, end: u64) {
        while self.queue.first_key_value().is_some_and(|((t, _), _)| *t < end) {
            let ((t, _), ev) = self.queue.pop_first().unwrap();
            self.t = t;
            self.handle(ev);
        }
        self.t = end;
    }

    fn record(&self, id: u32) -> Machine {
        let last = self.nodes.iter().max_by_key(|n| n.applied).unwrap();
        serde_json::from_str(&last.data.records[&machine_key(id)].value).unwrap()
    }
}

#[test]
fn starts_in_order_and_a_few_at_a_time() {
    let mut w = quiet();
    let before = w.starts;
    w.crash(0);
    let mut order = vec![];
    while order.len() < MACHINES as usize {
        w.until(w.t + 10);
        assert!(w.t < 200_000, "they do not start: {order:?}");
        for m in 1..=MACHINES {
            if !order.contains(&m) && !w.copies(m).is_empty() {
                order.push(m);
                assert!(w.t >= 47_000, "before the lease of the other could end");
            }
        }
        for n in 2..=5 {
            let starting = (1..=MACHINES).map(|m| w.record(m)).filter(|m| m.target == Some(n) && m.claim.is_some() && m.running.is_none());
            assert!(starting.count() <= w.settings.starts);
        }
    }
    assert_eq!((order, w.starts - before), (vec![4, 3, 2, 1], 4));
    // The one that comes back takes nothing with it, nor starts anything.
    let where_they_are: Vec<_> = (1..=MACHINES).map(|m| w.copies(m)).collect();
    w.at(1, Ev::HostUp(0));
    w.until(w.t + 200_000);
    assert_eq!(where_they_are, (1..=MACHINES).map(|m| w.copies(m)).collect::<Vec<_>>());
}

#[test]
fn gives_up_after_a_few_attempts_until_a_person_asks() {
    let mut w = quiet();
    w.hosts.values_mut().for_each(|h| h.broken = true);
    let before = w.starts;
    w.guest_off(0, 1, 0, Off::Crashed);
    w.until(w.t + 600_000);
    let m = w.record(1);
    assert!(m.gave_up && m.attempts == w.settings.max_attempts, "{m:?}");
    assert!(m.note.contains("given up after 5 attempts") && m.note.contains("QEMU did not start"), "{}", m.note);
    let tries = w.trace.as_ref().unwrap().iter().filter(|l| l.contains("Start { id: 1,")).count();
    assert_eq!((tries, w.starts), (5, before));
    // Repairing it is not enough: somebody has to want it.
    w.hosts.values_mut().for_each(|h| h.broken = false);
    w.until(w.t + 100_000);
    assert!(w.copies(1).is_empty());
    let say = w.nodes[1].ha.as_ref().unwrap().want(1, Wanted::Running).unwrap();
    w.ask(1, Action::Shared(say));
    w.until(w.t + 60_000);
    assert_eq!(w.copies(1).len(), 1);
}

#[test]
fn what_a_person_switches_off_stays_off() {
    let mut w = quiet();
    w.guest_off(0, 2, 0, Off::Asked);
    w.until(w.t + 300_000);
    assert!(w.copies(2).is_empty() && w.record(2).wanted == Wanted::Stopped);
}

#[test]
fn a_whole_cluster_without_quorum_stops_what_is_protected_and_recovers_alone() {
    let mut w = quiet();
    w.hosts.get_mut(&3).unwrap().machines.insert(9, Local { state: State::Running { until: None }, ..machine(9, 100) });
    w.sides = (0..w.nodes.len() as u8).collect();
    w.until(w.t + 22_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).is_empty()) && w.hosts[&3].runs(9));
    w.until(w.t + 100_000);
    w.sides.fill(0);
    w.until(w.t + 120_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1));
}

#[test]
fn maintenance_can_be_cancelled_and_repeated() {
    let mut w = quiet();
    let enter = |w: &mut World| {
        let now = w.clock(0);
        w.nodes[0].ha.as_mut().unwrap().want_plan(now);
        w.until(w.t + 8_000);
        let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
        let p = core.plan(now).unwrap();
        assert!(p.accepted && p.steps.len() == (1..=MACHINES).filter(|m| w.copies(*m) == [1]).count(), "{p:?}");
        let say = core.start_maintenance(&p.id, false, now).unwrap();
        w.ask(0, Action::Shared(say));
    };
    enter(&mut w);
    while w.moves == 0 {
        w.until(w.t + 100);
        assert!(w.t < 300_000);
    }
    // As the API does, until it gets in between the changes of the node itself.
    while w.nodes[2].data.records.get("ha-maint-1").is_some_and(|r| !r.value.contains("ending")) {
        let say = w.nodes[2].ha.as_ref().unwrap().stop_maintenance(1).unwrap();
        w.ask(2, Action::Shared(say));
        w.until(w.t + 1_200);
    }
    w.until(w.t + 60_000);
    let left = (1..=MACHINES).filter(|m| w.copies(*m) == [1]).count();
    assert!(left > 0 && !w.nodes[0].data.nodes[&1].maintenance, "{left} left");
    // The module starts again halfway through the second time, and goes on.
    enter(&mut w);
    w.until(w.t + 15_000);
    w.ha_up(0);
    w.until(w.t + 300_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.copies(m) != [1] && w.record(m).armed));
    let status = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1));
    assert_eq!(status.maintenance[&1].phase, crate::model::Phase::Ready, "{status:?}");
}
