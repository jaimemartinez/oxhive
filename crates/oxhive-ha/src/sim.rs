//! A whole cluster in one thread, with virtual time and everything that can go wrong: cuts,
//! crashes, slow disks, lost and late messages, clocks at different speeds, suspended hosts. The
//! decisions are the real ones and so is the replicated state of `oxhive-cluster`; consensus
//! itself is reduced to "only a majority commits, in order". A seed always gives the same story.

use crate::clock::Ms;
use crate::core::{Action, Core, Done, Reply, Weak};
use crate::driver::{Ask, Failure, Got, Local, Off, State};
use crate::model::{Answer, COORDINATOR, Left, Locked, Machine, Settings, Wanted, machine_key, node_key};
use crate::shared::{Capacity, Consensus, Heard, LeaseView, NodeView, Record, Say, Snapshot};
use crate::simulated::{Host, hand_over, machine};
use oxhive_cluster::model::{Command, Data, NodeSpec, Outcome, PublicKey};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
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
    /// The VM manager looks at the number of a machine and not at whose it is.
    Numbers,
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
    Person,
    Enter(usize),
    Autostart(usize),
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
    /// Nodes that the cluster has and do not vote.
    silent: BTreeSet<u64>,
    /// The leader answers, but nothing is saved in time.
    stuck: bool,
    pending: HashMap<u64, (usize, u32, Action, Ms)>,
    ops: u64,
    calm: bool,
    /// Every answer arrives, and soon. Without it one in many is lost or slow even when calm, and
    /// two in a row are enough to reach a deadline.
    prompt: bool,
    /// Its disk hangs: it is answered, but what the others write does not reach what it reads. As a leader it
    /// can do nothing, not even say that it is there, so another one is elected.
    behind: Option<usize>,
    /// Nodes whose module is of an earlier version.
    old: BTreeSet<usize>,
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
/// Until then nobody does anything: what is to run has to be running by itself.
const ALONE_UNTIL: u64 = 700_000;
const END: u64 = 1_300_000;
const MACHINES: u32 = 4;
/// Not protected at the beginning.
const EXTRA: u32 = 5;

/// Whether that number is there of a machine that a person made, and not of the one of the others.
fn taken(h: &Host, id: u32) -> bool {
    h.machines.get(&id).is_some_and(|l| l.identity.starts_with("mine-"))
}

fn runs(h: &Host, id: u32) -> bool {
    h.runs(id) && !taken(h, id)
}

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
            silent: BTreeSet::new(),
            stuck: false,
            pending: HashMap::new(),
            ops: 0,
            calm: false,
            prompt: false,
            behind: None,
            old: if seed % 4 == 1 && weak.is_none() { [seed as usize / 4 % n].into() } else { BTreeSet::new() },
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
        w.at(15_000, Ev::Person);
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

    /// The last that was said of a machine.
    fn told(&self, id: u32) -> String {
        let of = [format!("id: {id},"), format!("id: {id} "), format!("achine {id} "), format!("ha-vm-{id}\"")];
        let l: Vec<&str> = self.trace.iter().flatten().filter(|l| of.iter().any(|o| l.contains(o))).map(|l| l.as_str()).collect();
        l[l.len().saturating_sub(60)..].join("\n")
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
        if self.prompt {
            return self.rng.range(1, 60);
        }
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
        if self.nodes[n].applied >= upto || self.behind == Some(n) {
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
        let actions = core.step(now, done);
        if self.broken.is_none() && self.weak.is_none() {
            let held = core.holding(now);
            if let Some(e) = self.overheld(n, held) {
                self.wrong.get_or_insert(e);
            }
        }
        for action in actions {
            self.ask(n, action);
        }
    }

    fn ask(&mut self, n: usize, action: Action) {
        if let Action::Driver(Ask::Shutdown { id, .. }) = &action
            && let Some(e) = self.uncalled(n, *id)
        {
            self.wrong.get_or_insert(e);
        }
        if let Action::Shared(Say::Put { key, value: Some(v), expect }) = &action
            && let Some(e) = self.gone_for_itself(n, key, v, *expect).or_else(|| self.given_to_the_gone(n, key, v, *expect))
        {
            self.wrong.get_or_insert(e);
        }
        if let Action::Driver(Ask::CanMove { id, .. }) = &action
            && self.pending.values().any(|(m, life, a, _)| (*m, *life) == (n, self.nodes[n].ha_life) && matches!(a, Action::Driver(Ask::CanMove { id: other, .. }) if other == id))
        {
            self.wrong.get_or_insert(format!("n{} asks twice at once whether {id} can move, and the second is refused", n + 1));
        }
        self.ops += 1;
        let (id, now) = (self.ops, self.clock(n));
        self.pending.insert(id, (n, self.nodes[n].ha_life, action.clone(), now));
        let wait = self.rng.range(1, 10);
        let patience = if matches!(action, Action::Shared(_)) { 8_000 } else { 5_000 };
        let op = Op { id, node: n, action, started: 0, give_up: self.t + patience };
        match &op.action {
            Action::Shared(_) => {
                self.at(10_000, Ev::Timeout(id));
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
            voter: !self.silent.contains(&x.id),
        });
        let leases = node.data.leases.values().map(|l| LeaseView { vm: l.vm.clone(), node: l.node, epoch: l.epoch, renewed: l.renewed });
        let records = node.data.records.iter().map(|(k, r)| (k.clone(), Record { value: r.value.clone(), version: r.version }));
        Snapshot {
            id: node.id,
            quorum: self.leader.is_some_and(|l| self.linked(n, l)),
            consensus: Consensus { saves: !self.stuck },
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
        if self.stuck || self.leader != Some(l) || !self.majority(l) || self.behind == Some(l) {
            // Part of the cluster may have it, and a later leader may commit it.
            if self.rng.one_in(2) {
                let wait = self.rng.range(500, 15_000);
                self.at(wait, Ev::LateCommit(command));
            }
            return;
        }
        let (index, outcome) = self.append(l, command);
        if self.prompt || !self.rng.one_in(50) {
            let wait = self.rng.range(1, 40);
            let life = self.nodes[op.node].cluster_life;
            self.at(wait, Ev::Back(op, life, index, outcome));
        } else {
            self.say(|| format!("n{} is not told of {index}: {:?}", op.node + 1, op.action));
        }
    }

    fn append(&mut self, l: usize, command: Command) -> (u64, Outcome) {
        self.apply(l, self.log.len() as u64);
        self.check_delete(l, &command);
        let index = self.log.len() as u64 + 1;
        if !matches!(command, Command::Renew { .. }) {
            self.say(|| format!("{index}: {command:?}"));
        }
        self.log.push(command);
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
                Ok(Heard::Lease { epoch: l.epoch, lasts: l.duration_ms })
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
        let mut ask = ask.clone();
        if self.broken == Some(Broken::Numbers) {
            match &mut ask {
                Ask::Extend { id, identity, .. } | Ask::Mark { id, identity, .. } | Ask::Shutdown { id, identity } | Ask::Stop { id, identity, .. } | Ask::Free { id, identity, .. } => {
                    if let Some(l) = host.machines.get(id) {
                        *identity = l.identity.clone();
                    }
                }
                _ => {}
            }
        }
        let ask = &ask;
        if let (Some(Broken::Epochs), Ask::Start { id, .. }) = (self.broken, ask)
            && let Some(l) = host.machines.get_mut(id)
        {
            l.epoch = 0;
        }
        let mut r = host.call(now, ask);
        // The other host has to have the number free.
        if let Ask::CanMove { id, to } = ask
            && r.is_ok()
            && !self.has_room(n, to.id, *id)
        {
            r = Ok(Got::Answer(Answer::no("another machine has that number there")));
        }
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
                Ask::Shutdown { id, .. } if !self.rng.one_in(4) => {
                    let wait = self.rng.range(500, 12_000);
                    let epoch = self.hosts[&(n as u64 + 1)].machines.get(&id).map_or(0, |l| l.epoch);
                    self.at(wait, Ev::GuestOff(n, id, epoch));
                }
                Ask::Migrate { id, to, .. } => {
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
            && !l.identity.starts_with("mine-")
            && l.epoch >= epoch
            && matches!(l.state, State::Running { .. })
        {
            l.state = State::Off { why };
            self.say(|| format!("n{} machine {id} went off: {why:?}", n + 1));
        }
    }

    /// Whether the machine that `from` has with that number can go to `to` with it.
    fn has_room(&self, from: usize, to: u64, id: u32) -> bool {
        let here = self.hosts[&(from as u64 + 1)].machines.get(&id).map(|l| &l.identity);
        self.hosts[&to].machines.get(&id).is_none_or(|l| Some(&l.identity) == here)
    }

    fn hand_over(&mut self, a: usize, b: usize, id: u32) {
        let (from, to) = (a as u64 + 1, b as u64 + 1);
        let ok = self.nodes[a].manager && self.nodes[b].manager && self.linked(a, b) && !self.rng.one_in(4) && self.has_room(a, to, id);
        if ok {
            hand_over(&mut self.hosts, id, from, to);
            self.moves += 1;
        } else if let Some(l) = self.hosts.get_mut(&from).unwrap().machines.get_mut(&id).filter(|l| l.state == State::Moving) {
            l.state = State::Running { until: None };
            l.note = "the network was cut".into();
            self.hosts.get_mut(&from).unwrap().leaving.remove(&id);
        }
        self.say(|| format!("machine {id} from n{from} to n{to}: {ok}"));
    }

    /// Nodes on which it is executing right now.
    fn copies(&self, id: u32) -> Vec<u64> {
        let on = |n: &usize| {
            let x = &self.nodes[*n];
            x.up && !x.asleep && (runs(&self.hosts[&x.id], id) || self.dying.contains_key(&(*n, id)))
        };
        (0..self.nodes.len()).filter(on).map(|n| n as u64 + 1).collect()
    }

    // ---- What goes wrong ----

    fn ha_up(&mut self, n: usize) {
        let mut core = Core::new(self.settings.clone());
        core.weak = if self.old.contains(&n) { Some(Weak::EarlierVersion) } else { self.weak };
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
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        if forget {
            host.closed.clear();
        }
        for l in host.machines.values_mut() {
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
        let what = if self.t < 25_000 { 0 } else { self.rng.range(0, 16) };
        let now = self.clock(n);
        if what <= 4 {
            self.start_by_hand(n, id);
        }
        if !self.nodes[n].asleep && let Some(core) = &mut self.nodes[n].ha {
            let say = match what {
                0..=4 => {
                    // Of those that a person makes, nobody else could start them.
                    let ours = |s: &Say| matches!(s, Say::Put { value: Some(v), .. } if v.contains("\"uuid-"));
                    (1..=MACHINES).find_map(|id| core.protect(id, id % 2, now).ok().filter(ours))
                },
                5 => core.want(id, Wanted::Stopped).ok(),
                6..=9 => core.want(id, Wanted::Running).ok(),
                10 => core.unprotect_request(id).ok(),
                11 | 12 => {
                    core.want_plan(now);
                    self.at(6_000, Ev::Enter(n));
                    None
                }
                13 | 14 => (1..=5).find_map(|n| (1..=MACHINES).find_map(|id| core.accept_restart(n, id).ok())),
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

    /// Somebody, or the host when it boots, starts a machine that runs nowhere and that is not
    /// marked there: nobody protects it, or its protection was removed to move it.
    fn start_by_hand(&mut self, n: usize, id: u32) {
        let last = self.nodes.iter().max_by_key(|x| x.applied).unwrap();
        let free = last.applied == self.log.len() as u64 && last.data.records.get(&machine_key(id)).is_none_or(|r| serde_json::from_str::<Machine>(&r.value).unwrap().target == Some(n as u64 + 1));
        let nowhere = self.copies(id).is_empty() && !self.hosts.values().any(|h| runs(h, id));
        if !free || !nowhere || !self.nodes[n].manager || self.nodes[n].asleep {
            return;
        }
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        if let Some(l) = host.machines.get_mut(&id).filter(|l| !l.identity.starts_with("mine-") && !l.marked && matches!(l.state, State::Off { .. })) {
            l.state = State::Running { until: None };
            self.say(|| format!("n{} machine {id} started by hand", n + 1));
        }
    }

    /// Somebody makes machines of their own with numbers that are free on that node, above all when the
    /// protected one of the same number has just been given to it, and starts, stops and deletes them.
    fn person(&mut self) {
        if self.calm {
            return;
        }
        let wait = self.rng.range(300, 3_000);
        self.at(wait, Ev::Person);
        let last = self.nodes.iter().max_by_key(|x| x.applied).unwrap();
        let given = (1..=MACHINES).find_map(|id| {
            let m: Machine = serde_json::from_str(&last.data.records.get(&machine_key(id))?.value).ok()?;
            let on = m.target.filter(|t| m.running.is_none() && !self.hosts[t].machines.contains_key(&id))?;
            Some((on as usize - 1, id))
        });
        let (n, id) = match given {
            Some(x) if self.rng.one_in(4) => x,
            _ if self.rng.one_in(6) => (self.rng.range(0, self.nodes.len() as u64 - 1) as usize, self.rng.range(1, MACHINES.into()) as u32),
            _ => return,
        };
        // Its folder is there until it has ended.
        if !self.nodes[n].manager || self.nodes[n].asleep || self.dying.contains_key(&(n, id)) {
            return;
        }
        let (new, delete, on) = (format!("mine-{}", self.seq), self.rng.one_in(3), self.rng.one_in(2));
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        let state = if on { State::Running { until: None } } else { State::Off { why: Off::Asked } };
        match host.machines.get_mut(&id) {
            None => {
                let epoch = host.closed.get(&id).copied().unwrap_or(0);
                host.machines.insert(id, Local { identity: new, state, epoch, ..machine(id, 20) });
            }
            Some(l) if !l.identity.starts_with("mine-") || matches!(l.state, State::Moving | State::Moved { .. }) => return,
            Some(_) if delete => Self::delete_theirs(host, id),
            Some(l) => l.state = state,
        }
        let now = host.machines.get(&id).map(|l| (l.identity.clone(), l.state.clone()));
        self.say(|| format!("person on n{} with a machine {id} of their own: {now:?}", n + 1));
    }

    fn delete_theirs(host: &mut Host, id: u32) {
        if let Some(l) = host.machines.remove(&id) {
            host.closed.insert(id, l.epoch);
        }
    }

    /// Nobody but its owner does anything to it, whatever happens to the protected one of the same number.
    fn harmed(&self) -> Option<String> {
        self.hosts.iter().flat_map(|(n, h)| h.machines.values().map(move |l| (n, l))).filter(|(_, l)| l.identity.starts_with("mine-")).find_map(|(n, l)| {
            let bad = l.marked || matches!(l.state, State::Running { until: Some(_) } | State::Off { why: Off::Ended | Off::Crashed });
            bad.then(|| format!("the machine of a person was touched on node {n}: {l:?}"))
        })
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
            if self.rng.one_in(3) {
                self.hosts.get_mut(&(n as u64 + 1)).unwrap().stays = true;
                let long = self.rng.range(1_000, 90_000);
                self.at(long, Ev::Mended(n));
            }
        }
    }

    /// A node counts on a lease that is no longer its own.
    fn overheld(&self, n: usize, held: Vec<(String, u64)>) -> Option<String> {
        let (me, last) = (n as u64 + 1, self.nodes.iter().max_by_key(|x| x.applied)?);
        let (lease, epoch) = held.into_iter().find(|(l, epoch)| last.data.leases.get(l).is_none_or(|c| c.node != me || c.epoch < *epoch))?;
        Some(format!("n{me} counts on {lease} with epoch {epoch}, and it is {:?}", last.data.leases.get(&lease)))
    }

    /// A node gives away what it has because it does not answer, says the node itself. What it writes later
    /// keeps the note of when another one said it, and what comes from an older record is refused.
    fn gone_for_itself(&self, n: usize, key: &str, value: &str, expect: u64) -> Option<String> {
        let me = Some(n as u64 + 1);
        let had: Machine = serde_json::from_str(&self.nodes[n].data.records.get(key).filter(|r| key.starts_with("ha-vm-") && r.version == expect)?.value).unwrap();
        let new: Machine = serde_json::from_str(value).unwrap();
        let gone = had.target == me && new.target != me && new.note.contains(&format!("n{} stopped answering", n + 1));
        gone.then(|| format!("n{} takes itself for gone and gives away {key}: {had:?}, {value}", n + 1))
    }

    /// What moves away because its node is gone cannot go to one that is gone too, for whoever decides it.
    fn given_to_the_gone(&self, n: usize, key: &str, value: &str, expect: u64) -> Option<String> {
        if !matches!(self.weak, None | Some(Weak::GiveToTheGone)) || !key.starts_with("ha-vm-") {
            return None;
        }
        let had: Machine = serde_json::from_str(&self.nodes[n].data.records.get(key).filter(|r| r.version == expect)?.value).unwrap();
        let new: Machine = serde_json::from_str(value).unwrap();
        // Whoever changes something else keeps the note.
        let to = new.target.filter(|_| new.note != had.note)?;
        let given = new.note.starts_with(&format!("assigned to n{to}: ")) && !self.nodes[n].ha.as_ref()?.alive(to, self.clock(n));
        given.then(|| format!("n{} gives {key} to n{to}, which is gone for it: {value}", n + 1))
    }

    /// Of one that was taken or sent from this node, with what the node knew when it decided it: whether nothing
    /// kept it from going on here. Nothing if it is not one of those, or what a person accepted can still be done.
    fn for_nothing(&self, n: usize, id: u32) -> Option<bool> {
        let (me, core) = (n as u64 + 1, self.nodes[n].ha.as_ref()?);
        let m = core.known(id).filter(|m| m.target != Some(me) && m.wanted == Wanted::Running && m.armed)?;
        let to = m.left.filter(|l| l.node == me)?.to;
        if to.is_some_and(|to| m.target == Some(to) && core.alive(to, self.clock(n))) && !m.gave_up && !m.leaving {
            return None;
        }
        let held = core.holding(self.clock(n));
        let has = |lease: String, over: u64| held.iter().any(|(l, epoch)| *l == lease && *epoch > over);
        let begun = m.claim.is_some() || m.running.is_some();
        Some(!begun && has(node_key(me), 0) && has(machine_key(id), m.floor))
    }

    /// A healthy machine is about to be shut down to empty its node, and nobody accepted it.
    fn uncalled(&self, n: usize, id: u32) -> Option<String> {
        let (me, records) = (n as u64 + 1, &self.nodes[n].data.records);
        if let Some(r) = self.for_nothing(n, id) {
            return r.then(|| format!("machine {id} is shut down on n{me} without asking, and nobody else starts it: {:?}", self.nodes[n].ha.as_ref().unwrap().known(id)));
        }
        let m: Machine = serde_json::from_str(&records.get(&machine_key(id))?.value).unwrap();
        let x: crate::model::Maintenance = serde_json::from_str(&records.get(&format!("ha-maint-{me}"))?.value).unwrap();
        // Its node was gone, or the order to start it was given up and came late.
        let excused = m.note.contains("stopped answering") || m.avoid.contains(&me);
        let moved = m.note.starts_with("restarted on") || m.note.starts_with("assigned to") && !excused;
        let here = m.target == Some(me) && !m.armed;
        ((here || moved && m.target != Some(me)) && !m.leaving && !x.restart.contains(&id)).then(|| format!("machine {id} is shut down on n{me} without asking: {m:?}, {x:?}"))
    }

    fn elect(&mut self) {
        if self.leader.is_some_and(|l| !self.majority(l) || self.behind == Some(l)) {
            self.leader = None;
        }
        // Sometimes it changes for no reason.
        if self.leader.is_none() && self.rng.one_in(3) || self.rng.one_in(120) {
            let l = self.rng.range(0, self.nodes.len() as u64 - 1) as usize;
            if self.majority(l) && self.behind != Some(l) {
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
            (h.broken, h.stays) = (false, false);
            h.cannot.clear();
        }
        // One node goes on with the machines that a person made there.
        let n = self.rng.range(1, self.nodes.len() as u64);
        for (_, h) in self.hosts.iter_mut().filter(|(k, _)| **k != n) {
            for id in (1..=MACHINES).filter(|id| taken(h, *id)).collect::<Vec<_>>() {
                Self::delete_theirs(h, id);
            }
        }
        // One node goes on without the storage of some of them.
        let n = self.rng.range(1, self.nodes.len() as u64);
        for id in 1..=MACHINES {
            let there = &self.hosts[&n].machines;
            // It would run there without being able to come back, which is another matter.
            if self.rng.one_in(3) && there.get(&id).is_none_or(|l| matches!(l.state, State::Off { .. })) {
                self.hosts.get_mut(&n).unwrap().cannot.insert(id, "its disk is not reachable".into());
            }
        }
    }

    // ---- Time ----

    fn node_of(ev: &Ev) -> Option<usize> {
        match ev {
            Ev::Tick(n, _) | Ev::Applied(n, _) | Ev::Deadline(n) | Ev::GuestOff(n, ..) | Ev::Enter(n) | Ev::Autostart(n) => Some(*n),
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
                    let wait = self.rng.range(0, 10_000);
                    self.at(wait, Ev::Autostart(n));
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
            Ev::Mended(n) => {
                let h = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
                (h.broken, h.stays) = (false, false);
            }
            Ev::User => self.user(),
            Ev::Person => self.person(),
            Ev::Enter(n) => self.enter(n),
            Ev::Autostart(n) => {
                let leaving = std::mem::take(&mut self.hosts.get_mut(&(n as u64 + 1)).unwrap().leaving);
                (1..=MACHINES).filter(|id| !leaving.contains(id)).for_each(|id| self.start_by_hand(n, id));
            }
            Ev::Calm => self.repair(),
        }
    }

    /// Until something that must never happen happens, or the end.
    fn run(&mut self) -> Result<(), String> {
        let (mut next, mut asked, mut good, mut alone) = (FAULTS_UNTIL + 20_000, 0, 0, 0);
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
                if alone < 4 {
                    let left = self.nobody_starts();
                    alone = if left.is_none() { alone + 1 } else { 0 };
                    if let Some(e) = left.filter(|_| t > ALONE_UNTIL) {
                        return Err(e);
                    }
                } else {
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
            }
            self.handle(ev);
            if let Some(e) = self.wrong.take() {
                return Err(e);
            }
            if let Some(e) = self.harmed() {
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

    /// Its maintenance has begun, with the flag or still without it.
    fn emptied(&self, n: u64) -> bool {
        self.nodes[0].data.records.get(&format!("ha-maint-{n}")).is_some_and(|r| !r.value.contains("\"ending\""))
    }

    /// Its node cannot leave it to the others while it does not reach its storage, but it says so. With a mark it could.
    fn left_off(&self, id: u32, m: &Machine) -> bool {
        let without = |t: u64| {
            let h = &self.hosts[&t];
            h.cannot.contains_key(&id) && h.machines.get(&id).is_some_and(|l| matches!(l.state, State::Off { .. }) && !(l.marked && l.epoch > m.floor))
        };
        !m.armed && m.target.is_some_and(without) && m.note.contains("no node may start it")
    }

    /// A protected machine that should run and does not, although some node could have it.
    fn nobody_starts(&self) -> Option<String> {
        let data = &self.nodes[0].data;
        (1..=MACHINES).find_map(|id| {
            let m: Machine = serde_json::from_str(&data.records.get(&machine_key(id))?.value).unwrap();
            let on = self.copies(id);
            let could = data.nodes.values().any(|n| !n.maintenance && !self.emptied(n.id) && !self.hosts[&n.id].cannot.contains_key(&id) && !taken(&self.hosts[&n.id], id));
            let wanted = m.wanted == Wanted::Running && !m.gave_up && !m.leaving && could;
            (wanted && !self.left_off(id, &m) && on.len() != 1).then(|| format!("nobody starts machine {id}: on {on:?}, {m:?}"))
        })
    }

    /// With everything repaired, what is protected runs, and what was asked for is done.
    fn settled(&self) -> Result<(), String> {
        let data = &self.nodes[0].data;
        if let Some(n) = data.nodes.values().find(|n| n.maintenance) {
            return Err(format!("{} is still in maintenance", n.data.name));
        }
        if let Some(n) = (1..=self.nodes.len() as u64).find(|n| self.emptied(*n)) {
            return Err(format!("n{n} is still being emptied"));
        }
        for id in 1..=MACHINES {
            let Some(r) = data.records.get(&machine_key(id)) else { continue };
            let m: Machine = serde_json::from_str(&r.value).unwrap();
            let on = self.copies(id);
            if self.left_off(id, &m) {
                continue;
            }
            if m.leaving || !m.armed || m.left.is_some() && m.running.is_some() || m.wanted == Wanted::Running && on.len() != 1 {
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

/// The lease of a node lapses between two readings.
#[test]
fn nothing_is_given_to_a_node_that_is_gone() {
    let count = |weak| (0..300).filter(|s| story(*s, None, weak, false).1.is_err_and(|e| e.contains("gone for it"))).count();
    let without = count(Some(Weak::GiveToTheGone));
    println!("{without} of 300 without looking at its lease again");
    assert!(without > 0, "it proves nothing");
    assert_eq!(count(None), 0);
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

/// Without that rule, the simulator has to find two copies at once, or that somebody else's is touched.
fn goes_wrong_without(broken: Option<Broken>, weak: Option<Weak>) {
    let found = std::sync::Mutex::new(None);
    many(8_000, broken, weak, |seed, _, r| match r {
        Err(e) if e.contains("runs at once") || e.contains("still runs") || e.contains("was touched") => {
            found.lock().unwrap().get_or_insert((seed, e));
            true
        }
        _ => false,
    });
    let (seed, e) = found.into_inner().unwrap().expect("nothing goes wrong without it");
    println!("seed {seed}: {e}");
}

macro_rules! needed {
    ($($name:ident: $broken:expr, $weak:expr;)*) => {
        mod needed {
            use super::*;
            $(#[test]
            fn $name() {
                goes_wrong_without($broken, $weak);
            })*
        }
    };
}

// The claim, the mark, the epochs and stopping before giving back a lease have stories of their own: chance
// hardly ever finds what they are for.
needed! {
    deadline_from_before_asking: None, Some(Weak::DeadlineFromReply);
    take_after_waiting: None, Some(Weak::TakeWithoutWaiting);
    arm_with_a_deadline: None, Some(Weak::ArmWithoutDeadline);
    move_unarmed: None, Some(Weak::MoveWhileArmed);
    delete_with_the_lease: None, Some(Weak::DeleteWithoutLease);
    deadlines: Some(Broken::Deadlines), None;
    clocks: Some(Broken::Clocks), None;
    suspended_clock: Some(Broken::SuspendedClock), None;
    numbers: Some(Broken::Numbers), None;
}

/// Five nodes without surprises, all the machines protected on the first one, up to 30 s.
fn quiet() -> World {
    let mut w = World::new(12, None, None, true);
    w.queue.retain(|_, e| !matches!(e, Ev::Fault | Ev::User | Ev::Person | Ev::Calm));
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
        // Never back, or the clocks of the nodes would go back with it.
        self.t = self.t.max(end);
    }

    /// The same, but what `lost` says of each node does not reach the cluster.
    fn without(&mut self, end: u64, mut lost: impl FnMut(usize, &Say) -> bool) {
        while self.t < end {
            self.queue.retain(|_, e| !matches!(e, Ev::AtCluster(Op { node, action: Action::Shared(say), .. }, _) if lost(*node, say)));
            self.until(self.t + 1);
        }
    }

    fn record(&self, id: u32) -> Machine {
        let last = self.nodes.iter().max_by_key(|n| n.applied).unwrap();
        serde_json::from_str(&last.data.records[&machine_key(id)].value).unwrap()
    }
}

/// Its machines have a deadline that does not wait for it.
#[test]
fn a_new_process_renews_with_the_first_answers() {
    let lease = machine_key(1);
    let record = Machine { identity: "uuid-1".into(), target: Some(1), armed: true, running: Some(7), ..Default::default() };
    let shared = Snapshot {
        id: 1,
        quorum: true,
        applied: 9,
        leases: vec![LeaseView { vm: lease.clone(), node: 1, epoch: 7, renewed: 3 }],
        records: [(lease.clone(), Record { value: serde_json::to_string(&record).unwrap(), version: 8 })].into(),
        ..Default::default()
    };
    let here = Local { marked: true, epoch: 7, state: State::Running { until: Some(5_000) }, ..machine(1, 100) };
    let read = Done { action: Action::Shared(Say::Read), sent: 1_000, reply: Reply::Shared(Ok(Heard::Snapshot(Box::new(shared)))) };
    let list = Done { action: Action::Driver(Ask::List), sent: 1_000, reply: Reply::Driver(Ok(Got::Machines(vec![here], BTreeMap::new()))) };
    for (first, last) in [(&read, &list), (&list, &read)] {
        let mut ha = Core::new(Settings::default());
        let asked = |l: Vec<Action>| l.contains(&read.action) && l.contains(&list.action);
        assert!(asked(ha.step(0, None)));
        for d in [&read, &list] {
            let reply = match d.reply {
                Reply::Shared(_) => Reply::Shared(Err(Failure::Unknown("starting".into()))),
                Reply::Driver(_) => Reply::Driver(Err(Failure::Unknown("starting".into()))),
            };
            ha.step(5, Some(Done { sent: 0, reply, ..d.clone() }));
        }
        assert!(asked(ha.step(200, None)), "nobody answered, and it did not ask again");
        ha.step(1_010, Some(first.clone()));
        let renew = Action::Shared(Say::Renew { lease: lease.clone(), epoch: 7 });
        assert!(ha.step(1_020, Some(last.clone())).contains(&renew));
        let done = Done { action: renew, sent: 1_020, reply: Reply::Shared(Ok(Heard::Lease { epoch: 7, lasts: 20_000 })) };
        assert!(ha.step(1_030, Some(done)).contains(&Action::Driver(Ask::Extend { id: 1, identity: "uuid-1".into(), epoch: 7, until: 18_020 })));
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

/// It had started: it goes on there, instead of being shut down to start elsewhere while the rest wait.
#[test]
fn a_start_without_an_answer_is_asked_again() {
    let mut w = quiet();
    w.prompt = true;
    let before = w.starts;
    w.crash(0);
    let since = w.t;
    let mut mute = None;
    while !(1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.record(m).running.is_some()) {
        w.until(w.t + 1);
        mute = mute.or_else(|| w.pending.iter().find(|(_, (_, _, a, _))| matches!(a, Action::Driver(Ask::Start { .. }))).map(|(id, _)| *id));
        w.queue.retain(|_, e| !matches!(e, Ev::Answer(id, _) if Some(*id) == mute));
        assert!(w.t < since + 60_000, "{:?}", (1..=MACHINES).map(|m| w.record(m)).collect::<Vec<_>>());
    }
    w.until(w.t + 30_000);
    assert!(mute.is_some() && w.starts - before == u64::from(MACHINES), "{} starts", w.starts - before);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.record(m).attempts <= 1));
}

/// The first one never gets to start. The others wait for its first attempt, not for the rest.
#[test]
fn one_that_fails_holds_up_nobody() {
    let mut w = quiet();
    w.prompt = true;
    w.crash(0);
    let mut since = None;
    while !(1..MACHINES).all(|m| w.copies(m).len() == 1) {
        w.until(w.t + 1);
        w.queue.retain(|_, e| !matches!(e, Ev::AtManager(op, _) if matches!(op.action, Action::Driver(Ask::Start { id: MACHINES, .. }))));
        let (m, now) = (w.record(MACHINES), w.t);
        if m.claim.is_some() && m.attempts == 1 {
            since.get_or_insert(now);
            assert!((1..MACHINES).all(|m| w.copies(m).is_empty()), "somebody did not wait for its turn");
        }
        assert!(now < since.unwrap_or(now) + 35_000 && now < 200_000, "{:?}", (1..=MACHINES).map(|m| w.record(m)).collect::<Vec<_>>());
    }
    assert!(since.is_some() && w.copies(MACHINES).is_empty());
}

/// Its node was taken for gone, or the one that it was sent to cannot start it: nobody switches it off.
#[test]
fn one_that_nobody_else_starts_goes_on_where_it_runs() {
    for (target, to) in [(Some(2), None), (None, None), (None, Some(2)), (Some(3), Some(2))] {
        let mut w = quiet();
        let (m, version) = (w.record(1), w.nodes[1].data.records[&machine_key(1)].version);
        let ran = m.running;
        w.hosts.get_mut(&2).unwrap().cannot.insert(1, "its disk is not reachable".into());
        let given = Machine { target, claim: None, running: None, left: Some(Left { node: 1, to }), note: "it cannot start on n2: no".into(), ..m };
        w.ask(1, Action::Shared(Say::Put { key: machine_key(1), value: Some(serde_json::to_string(&given).unwrap()), expect: version }));
        let since = w.t;
        while w.t < since + 60_000 {
            w.until(w.t + 100);
            assert!(w.wrong.is_none() && w.copies(1) == [1], "{:?} {:?} {:?}", w.wrong, w.copies(1), w.record(1));
            assert!(w.hosts[&1].machines[&1].state != State::Off { why: Off::Ended });
        }
        let m = w.record(1);
        assert!(m.target == Some(1) && m.running == ran && m.left.is_none() && m.armed && m.attempts == 0, "{m:?}");
        assert!(m.note.contains(if to.is_some() { "goes on running on n1: it cannot start on n2" } else { "went on running on n1" }), "{m:?}");
    }
}

/// A person accepted that they are shut down to start on another node, to empty theirs. That node is silent since
/// a moment before, and is taken for gone at every instant around the decision.
#[test]
fn nothing_is_shut_down_for_a_node_that_is_found_gone_as_this_one_is_emptied() {
    let mut kept = 0;
    for step in 0..60 {
        let mut w = quiet();
        (w.prompt, w.hosts.get_mut(&1).unwrap().stays) = (true, true);
        for n in (1..=w.nodes.len() as u64).filter(|n| ![1, 3].contains(n)) {
            w.hosts.get_mut(&n).unwrap().cannot = (1..=MACHINES).map(|m| (m, "its disk is not reachable".into())).collect();
        }
        w.until(w.t + 60_000);
        w.sides[2] = 1;
        w.until(w.t + 5_000 + step * 200);
        let now = w.clock(0);
        w.nodes[0].ha.as_mut().unwrap().want_plan(now);
        w.until(w.t + 8_000);
        let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
        // From here on it is already known to be gone.
        let Ok(say) = core.start_maintenance(&core.plan(now).unwrap().id, true, now) else { break };
        w.ask(0, Action::Shared(say));
        w.until(w.t + 40_000);
        assert!(w.wrong.is_none(), "{step}: {:?}", w.wrong);
        let back = |m: u32| w.record(m).note.contains("goes on running on n1: n3 stopped answering") && w.copies(m) == [1];
        kept += (1..=MACHINES).filter(|m| back(*m)).count();
    }
    assert!(kept > 0, "it never happened");
}

/// Empties the first node, which can move nothing live. How long each machine was off, how many at once, and
/// how long it took. `meanwhile` is told which are off.
fn emptied_by_restarts(w: &mut World, end: u64, mut meanwhile: impl FnMut(&mut World, &[u32])) -> (BTreeMap<u32, u64>, usize, u64) {
    (w.prompt, w.hosts.get_mut(&1).unwrap().stays) = (true, true);
    empty(w, 0);
    let (since, mut off, mut most) = (w.t, BTreeMap::new(), 0);
    while w.t < since + end && !(1..=MACHINES).all(|m| w.copies(m).iter().any(|n| *n != 1)) {
        w.until(w.t + 100);
        assert!(w.wrong.is_none(), "{:?}", w.wrong);
        let now: Vec<u32> = (1..=MACHINES).filter(|m| w.copies(*m).is_empty()).collect();
        now.iter().for_each(|m| *off.entry(*m).or_insert(0) += 100);
        most = most.max(now.len());
        meanwhile(w, &now);
    }
    println!("emptied in {} ms, {most} off at once at most, each one for {off:?}", w.t - since);
    (off, most, w.t - since)
}

/// The last one to leave is the first one to start: they go one by one, so none that is off waits for one that
/// still runs.
#[test]
fn each_one_is_off_for_seconds_while_its_node_is_emptied() {
    let (off, most, took) = emptied_by_restarts(&mut quiet(), 200_000, |_, _| {});
    assert!(off.len() == MACHINES as usize && off.values().all(|t| *t < 8_000) && most == 1 && took < 100_000, "{off:?} {most} {took}");
}

/// The first one fails to start where it was sent, or has nowhere to start once it is off: the others leave all
/// the same, and one by one.
#[test]
fn one_that_does_not_start_does_not_stop_the_emptying() {
    for nowhere in [false, true] {
        let mut w = quiet();
        let mut first = None;
        let (off, most, took) = emptied_by_restarts(&mut w, 400_000, |w, now| {
            if first.is_none() && let Some(id) = now.first() {
                let to = w.record(*id).target.unwrap();
                first = Some(*id);
                if nowhere {
                    w.hosts.values_mut().for_each(|h| drop(h.cannot.insert(*id, "its disk is not reachable".into())));
                } else {
                    w.hosts.get_mut(&to).unwrap().broken = true;
                }
            } else if first.is_some_and(|id| !now.contains(&id)) {
                // Only that one failed.
                w.hosts.values_mut().for_each(|h| h.broken = false);
            }
        });
        let first = first.unwrap();
        assert!((1..=MACHINES).filter(|m| *m != first).all(|m| off[&m] < 8_000 && w.copies(m) != [1] && w.copies(m).len() == 1), "{off:?}");
        if nowhere {
            assert!(most == 2 && w.copies(first).is_empty(), "{most} {off:?}");
            w.hosts.values_mut().for_each(|h| h.cannot.clear());
            w.until(w.t + 60_000);
            assert!(w.copies(first).len() == 1 && w.copies(first) != [1], "{:?}", w.record(first));
        } else {
            assert!(most == 1 && off[&first] < 20_000 && took < 120_000, "{most} {off:?} {took}");
        }
    }
}

/// It could not start where it was sent, and a person takes its protection away, or switches it off, before its
/// node has taken it back.
#[test]
fn what_a_person_asks_of_one_that_was_left_is_done() {
    for (target, wanted) in [(None, Wanted::Running), (Some(2), Wanted::Running), (None, Wanted::Stopped)] {
        let mut w = quiet();
        let (m, version) = (w.record(1), w.nodes[1].data.records[&machine_key(1)].version);
        w.hosts.get_mut(&2).unwrap().cannot.insert(1, "its disk is not reachable".into());
        let off = wanted == Wanted::Stopped;
        let given = Machine { target, wanted, leaving: !off, claim: None, running: None, left: Some(Left { node: 1, to: Some(2) }), ..m };
        w.ask(1, Action::Shared(Say::Put { key: machine_key(1), value: Some(serde_json::to_string(&given).unwrap()), expect: version }));
        w.until(w.t + 60_000);
        assert!(w.wrong.is_none(), "{:?}", w.wrong);
        if off {
            assert!(w.copies(1).is_empty() && w.record(1).wanted == Wanted::Stopped, "{:?}", w.record(1));
            let say = w.nodes[1].ha.as_ref().unwrap().want(1, Wanted::Running).unwrap();
            w.ask(1, Action::Shared(say));
            w.until(w.t + 60_000);
            let m = w.record(1);
            assert!(w.copies(1).len() == 1 && w.copies(1) != [2] && m.running.is_some() && m.left.is_none(), "{m:?}");
        } else {
            assert!(w.copies(1) == [1] && !w.nodes[1].data.records.contains_key(&machine_key(1)), "{:?}", w.copies(1));
            assert_eq!(w.hosts[&1].machines[&1].state, State::Running { until: None });
            // Protected again, nothing is left of before.
            let say = w.nodes[0].ha.as_ref().unwrap().protect(1, 3, w.clock(0)).unwrap();
            w.ask(0, Action::Shared(say));
            w.until(w.t + 30_000);
            let m = w.record(1);
            assert!(w.copies(1) == [1] && m.armed && m.running.is_some() && m.left.is_none(), "{m:?}");
        }
    }
}

/// The server keeps the locks of the node that died for longer than five failed starts take.
#[test]
fn a_disk_that_stays_locked_is_no_failed_start() {
    let mut w = quiet();
    let (died, ends) = (w.t, w.t + 400_000);
    // By the clock of each node, which begins at a number of its own and may be 1 % away.
    for n in 0..w.nodes.len() {
        let until = w.clock(n) + 400_000;
        w.hosts.get_mut(&(n as u64 + 1)).unwrap().locked = [(1, until)].into();
    }
    w.crash(0);
    let (mut tried, mut others) = (BTreeSet::new(), None);
    while w.t < ends - 5_000 {
        w.until(w.t + 100);
        let m = w.record(1);
        assert!(w.copies(1).is_empty() && !m.gave_up && m.attempts <= 1, "{m:?}");
        tried.extend(m.claim);
        if others.is_none() && (2..=MACHINES).all(|m| w.copies(m).len() == 1) {
            others = Some(w.t - died);
        }
        let long = m.locked == Some(Locked::Long);
        // From the first refusal, some 20 s after it died.
        assert!(!long || w.t > died + 300_000, "too soon to call it long");
        assert!(long || w.t < died + 380_000, "nobody is told: {m:?}");
        let warned = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).warnings.iter().any(|x| x.contains("m1 (1) does not start"));
        assert!(!long || warned || w.t < died + 380_000);
    }
    assert!(others.is_some_and(|t| t < 60_000), "it holds up the others: {others:?}");
    assert!(tried.len() > 25, "{}", tried.len());
    // About as soon as it is free, and nothing is left of it. Two answers lost in a row would cost a lease more.
    w.prompt = true;
    w.until(ends + 20_000);
    let m = w.record(1);
    assert!(w.copies(1).len() == 1 && m.running.is_some() && m.locked.is_none(), "{m:?}");
}

/// One node has its own copy, which nobody has open: it does not wait for the lock of the others.
#[test]
fn it_starts_where_the_disk_is_not_locked() {
    for free in 2..=5 {
        let mut w = quiet();
        let never = u64::MAX / 2;
        w.hosts.iter_mut().filter(|(n, _)| **n != free).for_each(|(_, h)| h.locked = [(1, never)].into());
        w.crash(0);
        w.until(w.t + 60_000);
        assert_eq!(w.copies(1), [free], "{:?}", w.record(1));
    }
}

/// Its node fails, and on the one that is to start it somebody has just made another with its number.
#[test]
fn if_its_number_is_taken_it_starts_on_another_node() {
    for running in [false, true] {
        let mut w = quiet();
        w.crash(0);
        while matches!(w.record(1).target, None | Some(1)) {
            w.until(w.t + 10);
            assert!(w.t < 200_000, "{:?}", w.record(1));
        }
        let n = w.record(1).target.unwrap();
        let state = if running { State::Running { until: None } } else { State::Off { why: Off::Idle } };
        let theirs = Local { identity: "mine-1".into(), state, ..machine(1, 20) };
        assert!(w.hosts.get_mut(&n).unwrap().machines.insert(1, theirs.clone()).is_none());
        w.until(w.t + 60_000);
        assert!(w.copies(1).len() == 1 && w.copies(1) != [n], "{:?} {:?}", w.copies(1), w.record(1));
        let now = &w.hosts[&n].machines[&1];
        assert_eq!((&now.identity, &now.state, now.marked), (&theirs.identity, &theirs.state, false));
    }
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

/// Nodes die under it long before it counts as settled: alone, after a move and in the middle of one.
#[test]
fn a_machine_whose_nodes_die_never_gives_up() {
    let mut w = quiet();
    for round in 0..12 {
        let n = w.copies(1)[0] as usize - 1;
        let maintenance = format!("ha-maint-{}", n + 1);
        if round % 3 > 0 {
            let say = loop {
                let now = w.clock(n);
                w.nodes[n].ha.as_mut().unwrap().want_plan(now);
                w.until(w.t + 8_000);
                let (core, now) = (w.nodes[n].ha.as_ref().unwrap(), w.clock(n));
                if let Some(say) = core.plan(now).and_then(|p| core.start_maintenance(&p.id, true, now).ok()) {
                    break say;
                }
            };
            w.ask(n, Action::Shared(say));
            let since = w.t;
            let halfway = |w: &World| w.hosts[&(n as u64 + 1)].machines.get(&1).is_some_and(|l| l.state == State::Moving);
            while if round % 3 == 1 { !halfway(&w) } else { w.copies(1) == [n as u64 + 1] || w.record(1).running.is_none() } {
                w.until(w.t + 20);
                assert!(w.t < since + 200_000, "round {round}: {:?}", w.record(1));
            }
        }
        let dies = if round % 3 == 2 { w.copies(1)[0] as usize - 1 } else { n };
        w.until(w.t + if round % 3 == 1 { 0 } else { 10_000 });
        w.crash(dies);
        w.at(20_000, Ev::HostUp(dies));
        let since = w.t;
        while w.copies(1).is_empty() || !w.record(1).armed || w.record(1).running.is_none() {
            w.until(w.t + 100);
            assert!(!w.record(1).gave_up && w.t < since + 60_000, "round {round}: {:?}", w.record(1));
        }
        w.until(since + 25_000);
        while w.nodes[0].data.records.get(&maintenance).is_some_and(|r| !r.value.contains("ending")) {
            let say = w.nodes[0].ha.as_ref().unwrap().stop_maintenance(n as u64 + 1).unwrap();
            w.ask(0, Action::Shared(say));
            w.until(w.t + 1_200);
        }
        w.until(w.t + 15_000);
        assert!(w.copies(1).len() == 1 && w.record(1).attempts <= 1, "round {round}: {:?}", w.record(1));
    }
}

/// It would go through all of them.
#[test]
fn a_machine_that_takes_its_nodes_down_as_it_starts_gives_up() {
    let mut w = quiet();
    w.guest_off(0, 1, 0, Off::Crashed);
    let (end, mut down) = (w.t + 1_500_000, 0);
    while w.t < end && !w.record(1).gave_up {
        if let Some(n) = w.copies(1).first().map(|n| *n as usize - 1) {
            w.crash(n);
            w.at(20_000, Ev::HostUp(n));
            down += 1;
        }
        w.until(w.t + 20);
    }
    assert!(w.record(1).gave_up && down == w.settings.max_attempts, "{down} {:?}", w.record(1));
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

/// Nothing that needs a change is promised, and what was under way goes on by itself.
#[test]
fn a_majority_that_does_not_save_promises_nothing() {
    let mut w = quiet();
    let status = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1));
    let wait_for = |w: &mut World, promised: bool| {
        let since = w.t;
        while status(w).machines.iter().any(|m| m.could_start_on.is_empty() == promised) {
            w.until(w.t + 100);
            assert!(w.t < since + 120_000, "{:?}", status(w));
        }
    };
    wait_for(&mut w, true);
    w.stuck = true;
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 5_000);
    let since = w.t;
    while w.nodes[0].ha.as_ref().unwrap().plan(w.clock(0)).is_none() {
        w.until(w.t + 100);
        assert!(w.t < since + 20_000, "the VM manager does not answer to the plan");
    }
    let s = status(&w);
    assert!(s.machines.iter().all(|m| m.undecided && m.could_start_on.is_empty()) && s.problems.iter().any(|p| p.contains("does not save")), "{s:?}");
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let plan = core.plan(now).unwrap();
    assert!(plan.blockers.iter().any(|b| b.contains("does not save")) && core.start_maintenance(&plan.id, true, now).is_err(), "{plan:?}");

    // The promise would have been false: none starts elsewhere while it lasts.
    w.crash(0);
    w.until(w.t + 60_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).is_empty()));
    w.stuck = false;
    w.until(w.t + 120_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1), "{:?}", status(&w));
    assert!(status(&w).problems.is_empty(), "{:?}", status(&w).problems);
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

/// With five nodes and only two votes, losing one that votes stops everything: it is not promised.
#[test]
fn without_enough_votes_it_does_not_promise_to_start_elsewhere() {
    let mut w = quiet();
    let told = |w: &World| w.nodes[0].ha.as_ref().unwrap().status(w.clock(0));
    let s = told(&w);
    assert!(s.warnings.is_empty() && s.machines.iter().all(|m| !m.could_start_on.is_empty()), "{s:?}");
    w.silent = [3, 4, 5].into();
    w.until(w.t + 5_000);
    let s = told(&w);
    // The module works, so nobody has to restart it.
    assert!(s.problems.is_empty() && s.warnings.len() == 4 && s.warnings[0].contains("does not vote yet") && s.warnings[3].contains("only 2 of the nodes vote. If one more"), "{s:?}");
    for m in &s.machines {
        assert!(m.undecided && !m.text.contains("could not start anywhere else") && m.could_start_on.is_empty() && m.cannot.len() == 4, "{m:?}");
        assert!(m.cannot.values().all(|e| e.contains("only 1 of the 2 nodes that vote") && e.contains("does not vote yet")), "{m:?}");
    }
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let plan = w.nodes[0].ha.as_ref().unwrap().plan(w.clock(0)).unwrap();
    assert!(plan.risks.iter().any(|r| r.contains("every protected machine stops until it is back")), "{plan:?}");
    // Three vote and one of them is lost: what helps is that one, and it is said once.
    w.silent = [4, 5].into();
    w.nodes[2].up = false;
    w.until(w.t + 40_000);
    let s = told(&w);
    let of_it: Vec<_> = s.warnings.iter().filter(|e| e.contains("Bring n3 back")).collect();
    assert!(of_it.len() == 1 && of_it[0].contains("1 of the 3 nodes that vote does not answer: n3."), "{:?}", s.warnings);
    assert!(s.machines.iter().all(|m| m.undecided && m.could_start_on.is_empty()), "{s:?}");
    w.nodes[2].up = true;
    w.silent.clear();
    w.until(w.t + 60_000);
    let s = told(&w);
    assert!(s.warnings.is_empty() && s.machines.iter().all(|m| !m.could_start_on.is_empty()), "{s:?}");
}

/// Moves that fail, one to each of the other nodes: it is not left without protection for long.
#[test]
fn a_failed_move_is_soon_tried_again() {
    let mut w = quiet();
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, false, now).unwrap();
    w.ask(0, Action::Shared(say));
    let (mut first, mut left) = (None, w.nodes.len() - 1);
    while left > 0 {
        w.until(w.t + 20);
        assert!(w.t < 300_000, "{left} left to fail");
        let on_its_way = w.hosts.get_mut(&1).unwrap().machines.values_mut().find(|l| l.state == State::Moving && first.is_none_or(|id| l.id == id));
        if let Some(l) = on_its_way {
            (l.state, l.note) = (State::Running { until: None }, "the manager was gone".into());
            (first, left) = (Some(l.id), left - 1);
        }
    }
    let (id, since) = (first.unwrap(), w.t);
    while w.copies(id) == [1] || !w.record(id).armed {
        w.until(w.t + 100);
        assert!(w.copies(id).len() == 1 && w.t < since + 100_000, "{:?}", w.record(id));
    }
}

/// The plan said that nothing would stop, and then the first node cannot move what runs. It waits for
/// that to change or for a person, who accepts it for one machine only. Its module starts again meanwhile.
#[test]
fn what_was_accepted_without_stopping_is_never_shut_down() {
    let mut w = quiet();
    w.prompt = true;
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let plan = core.plan(now).unwrap();
    assert!(plan.steps.len() == MACHINES as usize && plan.steps.iter().all(|s| s.how == crate::plan::How::Live));
    let say = core.start_maintenance(&plan.id, false, now).unwrap();
    w.hosts.get_mut(&1).unwrap().stays = true;
    w.ask(0, Action::Shared(say));
    let maintenance = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].clone();
    let here = |w: &World| (1..=MACHINES).filter(|m| w.copies(*m) == [1]).count();
    for restarts in [true, false] {
        w.until(w.t + 100_000);
        if restarts {
            w.nodes[0].ha = None;
            w.nodes[0].ha_life += 1;
            w.at(5_000, Ev::HaUp(0));
        }
    }
    let m = maintenance(&w);
    assert!(w.wrong.is_none() && here(&w) == MACHINES as usize, "{:?} {m:?}", w.wrong);
    assert!((1..=MACHINES).all(|m| w.record(m).running.is_some()));
    let id = m.waits.expect(&m.note);
    assert!(m.note.contains("cannot leave without stopping it") && m.note.contains("the other node does not answer"), "{}", m.note);
    let core = w.nodes[2].ha.as_ref().unwrap();
    assert!(core.accept_restart(1, id % MACHINES + 1).is_err());
    let say = core.accept_restart(1, id).unwrap();
    w.ask(2, Action::Shared(say));
    w.until(w.t + 100_000);
    let m = maintenance(&w);
    assert!(w.copies(id).len() == 1 && w.copies(id) != [1] && here(&w) == MACHINES as usize - 1 && m.waits.is_some_and(|o| o != id), "{m:?} {:?} {:?}", w.copies(id), w.record(id));
    w.hosts.get_mut(&1).unwrap().stays = false;
    w.until(w.t + 300_000);
    assert!(w.wrong.is_none() && here(&w) == 0 && maintenance(&w).phase == crate::model::Phase::Ready, "{:?} {:?}", w.wrong, maintenance(&w));
}

/// What was accepted was to move them live, and for a moment no node can receive them. It waits, and
/// goes on as soon as it can, with nothing stopped.
#[test]
fn a_moment_without_a_live_move_stops_nothing() {
    let mut w = quiet();
    w.prompt = true;
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now, before) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0), w.starts);
    let say = core.start_maintenance(&core.plan(now).unwrap().id, false, now).unwrap();
    w.hosts.get_mut(&1).unwrap().stays = true;
    // The answers that the plan had are asked again only now.
    w.nodes[0].ha.as_mut().unwrap().forget_answers();
    w.ask(0, Action::Shared(say));
    let maintenance = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].clone();
    w.until(w.t + 20_000);
    let m = maintenance(&w);
    assert!(m.waits.is_some() && (1..=MACHINES).all(|m| w.copies(m) == [1]), "{m:?}");
    w.hosts.get_mut(&1).unwrap().stays = false;
    let since = w.t;
    while maintenance(&w).waits.is_some() {
        w.until(w.t + 100);
        assert!(w.t < since + 12_000, "it does not try again");
    }
    w.until(w.t + 120_000);
    assert!(w.wrong.is_none() && w.starts == before && maintenance(&w).phase == crate::model::Phase::Ready, "{:?} {:?}", w.wrong, maintenance(&w));
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.copies(m) != [1]));
}

/// Its node has just received them and has not written yet that they run, when it is to be emptied.
#[test]
fn what_runs_on_a_node_in_maintenance_is_not_given_to_another() {
    let mut w = quiet();
    w.prompt = true;
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, false, now).unwrap();
    w.hosts.get_mut(&1).unwrap().stays = true;
    w.ask(0, Action::Shared(say));
    w.until(w.t + 20_000);
    for _ in 0..40 {
        for id in (1..=MACHINES).filter(|id| w.record(*id).armed).collect::<Vec<_>>() {
            let (key, m) = (machine_key(id), Machine { running: None, ..w.record(id) });
            let expect = w.nodes[1].data.records[&key].version;
            w.ask(1, Action::Shared(Say::Put { key, value: Some(serde_json::to_string(&m).unwrap()), expect }));
        }
        w.until(w.t + 5_130);
        assert!(w.wrong.is_none() && (1..=MACHINES).all(|m| w.copies(m) == [1] && w.record(m).target == Some(1)), "{:?}", w.wrong);
    }
}

/// It decides for the cluster while it is emptied, and the renewals of its own lease do not arrive.
#[test]
fn a_node_in_maintenance_does_not_take_itself_for_gone() {
    let mut w = quiet();
    w.prompt = true;
    let about = |say: &Say, of: &str| matches!(say, Say::Acquire { lease, .. } | Say::Renew { lease, .. } if lease == of);
    w.without(w.t + 60_000, |n, say| n != 0 && about(say, COORDINATOR));
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, false, now).unwrap();
    w.hosts.get_mut(&1).unwrap().stays = true;
    w.ask(0, Action::Shared(say));
    w.without(w.t + 60_000, |_, say| about(say, &node_key(1)));
    let [status, other] = [0, 1].map(|n| w.nodes[n].ha.as_ref().unwrap().status(w.clock(n)));
    assert!(status.coordinator.as_deref() == Some("n1") && !other.nodes[0].alive, "{other:?}");
    // On its own page it does not say that it does not answer, nor that what runs there waits for a node.
    // The ones that could not be moved are still without protection there, and that is what it says of them.
    let told = |m: &crate::core::MachineStatus| m.text.starts_with("it runs on n1") || !m.record.armed && m.text.starts_with("it is not protected yet");
    assert!(status.nodes[0].alive && status.machines.iter().all(told) && status.machines.iter().any(|m| m.record.armed), "{status:?}");
    assert!(w.wrong.is_none() && (1..=MACHINES).all(|m| w.copies(m) == [1] && w.record(m).target == Some(1)), "{:?}", w.wrong);
}

fn others_coordinate(n: usize, say: &Say) -> bool {
    n != 4 && matches!(say, Say::Acquire { lease, .. } | Say::Renew { lease, .. } if lease == COORDINATOR)
}

/// The fifth node returns after a cut and is made coordinator before it has read what it missed.
fn returns_behind(mut w: World, weak: Option<Weak>) -> World {
    w.prompt = true;
    w.nodes[4].ha.as_mut().unwrap().weak = weak;
    w.leader = Some(0);
    w.sides[4] = 1;
    w.without(w.t + 40_000, others_coordinate);
    (w.sides[4], w.behind) = (0, Some(4));
    w
}

#[test]
fn a_node_that_returns_reads_before_it_decides() {
    let story = |weak: Option<Weak>| {
        let (mut w, mut taken) = (returns_behind(quiet(), weak), false);
        let mut watch = |w: &mut World, end: u64| {
            while w.t < end {
                w.without(w.t + 1, others_coordinate);
                taken |= (1..=MACHINES).any(|m| w.record(m).target != Some(1) || w.copies(m) != [1]);
            }
        };
        let end = w.t + 5_000;
        watch(&mut w, end);
        assert!(w.nodes[4].ha.as_ref().unwrap().holding(w.clock(4)).iter().any(|(l, _)| l == COORDINATOR), "it proves nothing");
        w.behind = None;
        watch(&mut w, end + 20_000);
        (w, taken)
    };
    assert!(story(Some(Weak::CoordinateBeforeReading)).1, "without the rule it should take them");
    let (mut w, taken) = story(None);
    assert!(!taken && w.wrong.is_none(), "{:?}", w.wrong);
    // Once it has read, it does decide.
    w.leader = Some(1);
    w.crash(0);
    w.without(w.t + 90_000, others_coordinate);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.copies(m) != [1]), "{:?}", w.wrong);
}

/// It catches up some seconds after a cut that was longer than what it takes to say that it reads nothing.
#[test]
fn a_node_that_returns_is_not_taken_for_one_that_reads_nothing() {
    let mut w = returns_behind(quiet(), None);
    let end = w.t + 60_000;
    let (reads, mut back) = (w.t + 10_000, false);
    while w.t < end {
        if w.t >= reads {
            w.behind = None;
        }
        w.until(w.t + 1);
        let ha = w.nodes[4].ha.as_ref().unwrap();
        assert!(!ha.reads_nothing(), "{} ms after it returned", w.t + 60_000 - end);
        back |= w.t < reads && ha.alive(5, w.clock(4));
        assert!(!w.nodes[0].data.leases.contains_key(&crate::model::deaf_key(5)));
    }
    assert!(back && w.wrong.is_none(), "it proves nothing: {:?}", w.wrong);
    // And one that does not catch up is.
    let mut w = returns_behind(quiet(), None);
    w.until(w.t + 40_000);
    assert!(w.nodes[4].ha.as_ref().unwrap().reads_nothing());
}

/// The coordinator reads nothing new, since it was made it or from some time later.
#[test]
fn a_coordinator_that_does_not_catch_up_leaves_it_to_another() {
    let story = |weak: Option<Weak>, later: bool| {
        let mut w = returns_behind(quiet(), weak);
        if later {
            w.behind = None;
            w.without(w.t + 30_000, others_coordinate);
            w.behind = Some(4);
        }
        w.without(w.t + 5_000, others_coordinate);
        w.until(w.t + 90_000);
        assert!(w.wrong.is_none(), "{:?}", w.wrong);
        (0..4).any(|n| w.nodes[n].ha.as_ref().unwrap().holding(w.clock(n)).iter().any(|(l, _)| l == COORDINATOR))
    };
    for later in [false, true] {
        assert!(!story(Some(Weak::CoordinatorForEver), later), "it proves nothing");
        assert!(story(None, later), "{later}");
    }
}

/// A node renews its lease and reads nothing new, and it is given machines. It reads again at any moment.
#[test]
fn what_a_node_does_not_take_goes_to_another() {
    let story = |weak: Option<Weak>, reads: Option<u64>| {
        let mut w = quiet();
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.leader = Some(1);
        let fifth = |n: usize, say: &Say| n == 4 && matches!(say, Say::Acquire { lease, .. } | Say::Renew { lease, .. } if lease == COORDINATOR);
        w.without(w.t + 60_000, fifth);
        w.behind = Some(4);
        w.without(w.t + 5_000, fifth);
        w.crash(0);
        let (from, mut given) = (w.t, false);
        while w.t < from + 300_000 {
            if reads.is_some_and(|r| w.t >= from + r) {
                w.behind = None;
            }
            w.without(w.t + 1, fifth);
            given |= (1..=MACHINES).any(|m| w.record(m).target == Some(5));
            assert!((1..=MACHINES).all(|m| w.copies(m).len() < 2) && w.wrong.is_none(), "{reads:?} {:?}", w.wrong);
        }
        // One that says it is given nothing. An earlier version does not say it.
        assert_eq!(given, weak.is_some(), "{weak:?} {reads:?}");
        (1..=MACHINES).filter(|m| w.copies(*m).is_empty()).count()
    };
    assert!(story(Some(Weak::WaitForEver), None) > 0, "it proves nothing");
    assert_eq!((story(None, None), story(Some(Weak::SayNothing), None)), (0, 0));
    // Also just before and after it is given to another.
    for reads in (110_000..150_000).step_by(970) {
        assert_eq!(story(Some(Weak::SayNothing), Some(reads)), 0, "{reads}");
    }
}

/// A node has read nothing new for a while when another one dies.
#[test]
fn a_node_that_says_that_it_reads_nothing_is_given_nothing() {
    let story = |weak: Option<Weak>| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.leader = Some(1);
        let fifth = |n: usize, say: &Say| n == 4 && matches!(say, Say::Acquire { lease, .. } | Say::Renew { lease, .. } if lease == COORDINATOR);
        w.without(w.t + 60_000, fifth);
        w.behind = Some(4);
        w.without(w.t + 30_000, fifth);
        w.crash(0);
        let (from, mut given, mut back) = (w.t, false, None);
        while w.t < from + 200_000 {
            w.without(w.t + 1, fifth);
            given |= (1..=MACHINES).any(|m| w.record(m).target == Some(5));
            assert!((1..=MACHINES).all(|m| w.copies(m).len() < 2) && w.wrong.is_none(), "{:?}", w.wrong);
            back = back.or((1..=MACHINES).all(|m| w.copies(m).len() == 1).then_some(w.t - from));
        }
        // It reads again, and receives machines as before.
        w.behind = None;
        w.without(w.t + 90_000, fifth);
        assert!(w.nodes[1].ha.as_ref().unwrap().stable(5, w.clock(1)).is_ok());
        println!("all back after {back:?}, given to the one that reads nothing: {given}");
        (given, back)
    };
    assert!(story(Some(Weak::SayNothing)).0, "it proves nothing");
    let (given, back) = story(None);
    assert!(!given && back.is_some_and(|t| t < 60_000), "{back:?}");
}

/// The node where they run reads nothing new, and one of them stops there.
#[test]
fn one_that_stops_where_nothing_is_read_starts_on_another_node() {
    let story = |weak: Option<Weak>, after: u64| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.leader = Some(1);
        let first = |n: usize, say: &Say| n == 0 && matches!(say, Say::Acquire { lease, .. } | Say::Renew { lease, .. } if lease == COORDINATOR);
        w.without(w.t + 60_000, first);
        w.behind = Some(0);
        w.without(w.t + after, first);
        w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap().state = State::Off { why: Off::Crashed };
        let from = w.t;
        let mut back = None;
        while w.t < from + 240_000 {
            if w.t >= from + 200_000 {
                w.behind = None;
            }
            w.without(w.t + 1, first);
            assert!((2..=MACHINES).all(|m| w.copies(m) == [1]) && w.copies(1).len() < 2 && w.wrong.is_none(), "{after} {:?}", w.wrong);
            back = back.or((!w.copies(1).is_empty()).then_some(w.t - from));
        }
        (back, w.copies(1))
    };
    assert!(story(Some(Weak::WaitForEver), 5_000).0.is_none_or(|t| t >= 200_000), "it proves nothing");
    for after in [5_000, 30_000, 90_000] {
        let (back, on) = story(None, after);
        println!("reads nothing for {after} ms, one stops: it is back after {back:?} on {on:?}");
        assert!(back.is_some_and(|t| t < 100_000) && on.len() == 1 && on != [1], "{after}: {back:?} {on:?}");
    }
}

/// Two renewals in a row of every lease of a node are lost, without anybody telling it, in a cluster that
/// answers soon.
#[test]
fn lost_renewals_stop_nothing() {
    let story = |weak: Option<Weak>, times: u32| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.until(w.t + 10_000);
        let (said, mut lost) = (w.trace.as_ref().unwrap().len(), BTreeMap::<String, u32>::new());
        w.without(w.t + 60_000, |n, say| {
            let Say::Renew { lease, .. } = say else { return false };
            let times_lost = lost.entry(lease.clone()).or_default();
            *times_lost += u32::from(n == 0 && *times_lost <= times);
            n == 0 && *times_lost <= times
        });
        assert!(lost.len() > MACHINES as usize && lost.values().all(|t| *t == 0 || *t >= times), "{weak:?} {lost:?}");
        let stopped = w.trace.as_ref().unwrap()[said..].iter().any(|l| l.contains("deadline of") || l.contains(" Stop {"));
        (stopped, (1..=MACHINES).all(|m| w.copies(m) == [1]))
    };
    assert_eq!(story(None, 1), (false, true));
    assert_eq!(story(None, 2), (false, true));
    assert!(story(Some(Weak::OneRenewal), 2).0, "it proves nothing");
}

/// The first answer comes after the last, and neither makes the lease longer than it is nor brings it
/// back once it is given back.
#[test]
fn renewals_side_by_side() {
    let lease = machine_key(1);
    let shared = |applied: u64, m: &Machine| Snapshot {
        id: 1,
        quorum: true,
        applied,
        leases: vec![LeaseView { vm: machine_key(1), node: 1, epoch: 7, renewed: 3 }],
        records: [(machine_key(1), Record { value: serde_json::to_string(m).unwrap(), version: applied })].into(),
        ..Default::default()
    };
    let read = |sent: Ms, s: Snapshot| Some(Done { action: Action::Shared(Say::Read), sent, reply: Reply::Shared(Ok(Heard::Snapshot(Box::new(s)))) });
    let list = |sent: Ms, state: State| {
        let l = Local { marked: true, epoch: 7, state, ..machine(1, 100) };
        Some(Done { action: Action::Driver(Ask::List), sent, reply: Reply::Driver(Ok(Got::Machines(vec![l], BTreeMap::new()))) })
    };
    let renew = Action::Shared(Say::Renew { lease: lease.clone(), epoch: 7 });
    let renewed = |sent: Ms| Some(Done { action: renew.clone(), sent, reply: Reply::Shared(Ok(Heard::Lease { epoch: 7, lasts: 20_000 })) });
    let extended = |l: &[Action]| l.iter().find_map(|a| if let Action::Driver(Ask::Extend { until, .. }) = a { Some(*until) } else { None });
    let release = |l: &[Action]| l.iter().any(|a| matches!(a, Action::Shared(Say::Release { .. })));

    let here = Machine { identity: "uuid-1".into(), target: Some(1), armed: true, running: Some(7), ..Default::default() };
    let mut ha = Core::new(Settings::default());
    ha.step(0, read(0, shared(9, &here)));
    assert!(ha.step(10, list(0, State::Running { until: Some(17_000) })).contains(&renew));
    ha.step(20, renewed(10));
    assert!(ha.step(5_010, None).contains(&renew));
    assert!(!ha.step(8_000, list(7_900, State::Running { until: Some(17_000) })).contains(&renew), "too soon");
    assert!(ha.step(8_010, None).contains(&renew));
    assert!(ha.step(11_010, None).contains(&renew));
    assert!(!ha.step(14_100, list(14_050, State::Running { until: Some(17_000) })).contains(&renew), "a fourth one");
    let now = ha.step(14_110, renewed(11_010));
    // The host has not answered to this yet, so the other answers say nothing new to it.
    assert_eq!(extended(&now), Some(28_010));
    ha.step(14_120, renewed(5_010));
    ha.step(14_130, renewed(8_010));
    assert_eq!(ha.holding(31_009), [(lease.clone(), 7)]);
    assert!(ha.holding(31_010).is_empty());

    // The cluster was already slow to save: only one more, and later.
    let mut ha = Core::new(Settings::default());
    ha.step(0, read(0, shared(9, &here)));
    ha.step(10, list(0, State::Running { until: Some(17_000) }));
    ha.step(1_010, renewed(10));
    assert!(ha.step(5_010, None).contains(&renew));
    assert!(!ha.step(10_000, list(9_900, State::Running { until: Some(17_000) })).contains(&renew), "too soon");
    assert!(ha.step(10_010, None).contains(&renew));
    assert!(!ha.step(16_000, list(15_900, State::Running { until: Some(17_000) })).contains(&renew), "a third one");

    // It goes to another node, with two renewals on their way.
    let stop = Action::Driver(Ask::Stop { id: 1, identity: "uuid-1".into(), epoch: 7 });
    let mut ha = Core::new(Settings::default());
    ha.step(0, read(0, shared(9, &here)));
    ha.step(10, list(0, State::Running { until: Some(17_000) }));
    ha.step(20, renewed(10));
    ha.step(4_000, list(3_900, State::Running { until: Some(17_000) }));
    assert!(ha.step(5_020, None).contains(&renew));
    ha.step(8_000, list(7_900, State::Running { until: Some(17_000) }));
    assert!(ha.step(8_030, None).contains(&renew));
    let off = || State::Off { why: Off::Asked };
    ha.step(10_040, read(10_035, shared(12, &Machine { target: Some(2), running: None, ..here.clone() })));
    let ended = |action: &Action, at: Ms| Some(Done { action: action.clone(), sent: at, reply: Reply::Driver(Ok(Got::Done)) });
    ha.step(10_042, ended(&Action::Driver(Ask::Shutdown { id: 1, identity: "uuid-1".into() }), 10_040));
    let mut said = ha.step(10_050, list(10_045, off()));
    said.extend(ha.step(11_100, list(11_090, off())));
    assert!(said.contains(&stop) && !release(&said), "{said:?}");
    assert!(!release(&ha.step(11_200, ended(&stop, 11_100))));
    assert!(!release(&ha.step(12_000, renewed(5_020))));
    assert!(!release(&ha.step(12_010, list(12_005, off()))));
    let mut last = ha.step(12_100, renewed(8_030));
    last.extend(ha.step(12_200, list(12_150, off())));
    assert!(release(&last) && !last.contains(&renew) && ha.holding(12_200).is_empty(), "{last:?}");
    assert!(!ha.step(18_000, list(17_900, off())).contains(&renew) && ha.holding(18_000).is_empty());
}

/// Of the same drive, and only if both say who they are.
#[test]
fn is_not_protected_where_the_server_takes_two_nodes_for_one() {
    let on = |mark: &str, who: &str| BTreeMap::from([(mark.to_string(), who.to_string())]);
    for (theirs, refused) in [(on("store", "debian"), true), (on("store", "other"), false), (on("another", "debian"), false), (BTreeMap::new(), false)] {
        let mut w = quiet();
        w.hosts.get_mut(&1).unwrap().drives = on("store", "debian");
        w.hosts.get_mut(&2).unwrap().drives = theirs;
        let l = Local { state: State::Running { until: None }, drives: ["store".to_string()].into(), ..machine(9, 100) };
        w.hosts.get_mut(&1).unwrap().machines.insert(9, l);
        w.until(w.t + 20_000);
        let r = w.nodes[0].ha.as_ref().unwrap().protect(9, 0, w.clock(0));
        assert_eq!(r.is_err(), refused, "{r:?}");
        assert!(r.is_ok() || r.unwrap_err().contains("n1 and n2 have the same host name"));
    }
}

/// Two nodes believe that a machine is theirs. The second one has an old record and asks for the lease
/// slowly; meanwhile it starts on the first one, and a person removes its protection there. It is the
/// one that waits for no other.
fn two_believe_it_is_theirs(weak: Option<Weak>) -> World {
    let (mut w, id) = (quiet(), MACHINES);
    w.prompt = true;
    w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
    let lease = |say: &Say| matches!(say, Say::Acquire { lease, .. } if *lease == machine_key(id));
    let believes = |w: &World, n: usize| w.nodes[n].ha.as_ref().unwrap().status(w.clock(n)).machines.iter().find(|m| m.id == id).and_then(|m| m.record.target);
    let assign = |w: &mut World, to: u64| {
        let (key, m) = (machine_key(id), Machine { wanted: Wanted::Running, target: Some(to), claim: None, running: None, ..w.record(id) });
        let expect = w.nodes[0].data.records[&key].version;
        w.ask(0, Action::Shared(Say::Put { key, value: Some(serde_json::to_string(&m).unwrap()), expect }));
    };
    let say = w.nodes[0].ha.as_ref().unwrap().want(id, Wanted::Stopped).unwrap();
    w.ask(0, Action::Shared(say));
    w.until(w.t + 120_000);
    assert!(w.copies(id).is_empty() && !w.nodes[0].data.leases.contains_key(&machine_key(id)));
    assign(&mut w, 2);
    w.without(w.t + 5_000, |n, say| n == 1 && lease(say));
    assert_eq!(believes(&w, 1), Some(2));
    // From here on the second one reads nothing new.
    let blind = |n: usize, say: &Say| n == 1 && *say == Say::Read;
    assign(&mut w, 1);
    w.without(w.t + 20_000, |n, say| blind(n, say) || n == 1 && lease(say));
    assert_eq!((w.copies(id), believes(&w, 0), believes(&w, 1)), (vec![1], Some(1), Some(2)));
    let say = w.nodes[0].ha.as_ref().unwrap().unprotect_request(id).unwrap();
    w.ask(0, Action::Shared(say));
    w.without(w.t + 20_000, |n, say| blind(n, say) || n == 1 && lease(say));
    assert!(w.copies(id) == [1] && !w.nodes[0].data.records.contains_key(&machine_key(id)));
    assert!(!w.nodes[0].data.leases.contains_key(&machine_key(id)));
    let since = w.t;
    if weak.is_none() {
        let mut asked = false;
        w.without(since + 30_000, |n, say| {
            asked |= n == 1 && lease(say);
            blind(n, say)
        });
        assert!(!asked, "it reads nothing, and asks for it");
        return w;
    }
    // Now it gets the lease, which nobody has, once it is tired of waiting for the last request.
    while w.nodes[0].data.leases.get(&machine_key(id)).is_none_or(|l| l.node != 2) {
        w.without(w.t + 100, blind);
        assert!(w.t < since + 15_000, "it does not get it");
    }
    w.without(w.t + 5_000, blind);
    w
}

#[test]
fn a_lease_without_its_claim_starts_nothing() {
    assert_eq!(two_believe_it_is_theirs(None).copies(MACHINES), [1]);
    // One of an earlier version does ask for it, and gets it.
    let mut w = two_believe_it_is_theirs(Some(Weak::WaitForEver));
    assert_eq!(w.copies(MACHINES), [1]);
    w.until(w.t + 60_000);
    // Without a record nobody renews it, and it ends by itself.
    let held = (0..w.nodes.len()).any(|n| w.nodes[n].ha.as_ref().unwrap().holding(w.clock(n)).iter().any(|(l, _)| *l == machine_key(MACHINES)));
    assert!(w.copies(MACHINES) == [1] && !held, "{:?}", w.copies(MACHINES));
    assert_eq!(two_believe_it_is_theirs(Some(Weak::StartWithoutClaim)).copies(MACHINES), [1, 2]);
}

/// A move that failed left a machine off and without protection on a node that has the flag, so it gets no
/// lease. A person starts it there once it runs on another node. Where it runs then.
fn started_by_hand_where_it_was_left(weak: Option<Weak>) -> Vec<u64> {
    let (mut w, id) = (quiet(), MACHINES);
    w.prompt = true;
    weak.into_iter().for_each(|x| w.weaken(x));
    w.ask(0, Action::Shared(Say::Flag { node: 1, active: true }));
    w.until(w.t + 2_000);
    assert!(w.is_flagged(1));
    let epoch = w.nodes[0].applied;
    let l = w.hosts.get_mut(&1).unwrap().machines.get_mut(&id).unwrap();
    (l.state, l.marked, l.epoch) = (State::Off { why: Off::Crashed }, false, epoch);
    let (key, m) = (machine_key(id), Machine { armed: false, claim: None, running: None, floor: epoch, ..w.record(id) });
    let expect = w.nodes[0].data.records[&key].version;
    w.ask(0, Action::Shared(Say::Put { key, value: Some(serde_json::to_string(&m).unwrap()), expect }));
    let since = w.t;
    while w.copies(id).is_empty() {
        w.until(w.t + 20);
        assert!(w.t < since + 100_000, "{:?}", w.record(id));
    }
    assert_ne!(w.copies(id), [1]);
    // The VM manager only looks at the mark.
    let l = w.hosts.get_mut(&1).unwrap().machines.get_mut(&id).unwrap();
    if !l.marked && matches!(l.state, State::Off { .. }) {
        l.state = State::Running { until: None };
    }
    w.copies(id)
}

#[test]
fn what_is_left_to_others_cannot_be_started_by_hand() {
    assert_eq!(started_by_hand_where_it_was_left(None).len(), 1);
    assert_eq!(started_by_hand_where_it_was_left(Some(Weak::ArmWithoutMark)).len(), 2, "the mark is not needed");
}

/// The orders to start it wait in the queue of the VM manager of the first node that tries, until it runs on
/// another one. Where it runs once they are carried out.
fn starts_that_arrive_late(broken: Option<Broken>, weak: Option<Weak>) -> Vec<u64> {
    let (mut w, id) = (quiet(), MACHINES);
    w.prompt = true;
    (w.broken, w.weak) = (broken, weak);
    w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
    // It has been on all of them.
    w.hosts.values_mut().skip(1).for_each(|h| drop(h.machines.insert(id, machine(id, 100))));
    w.crash(0);
    let (mut late, mut first) = (vec![], None);
    let since = w.t;
    while w.copies(id).is_empty() {
        w.until(w.t + 1);
        let starts = |e: &Ev| matches!(e, Ev::AtManager(op, _) if matches!(&op.action, Action::Driver(Ask::Start { id: m, .. }) if *m == id));
        let found = w.queue.iter().find(|(_, e)| starts(e)).map(|(k, _)| *k);
        if let Some(k) = found
            && let Some(Ev::AtManager(op, life)) = w.queue.remove(&k)
        {
            if *first.get_or_insert(op.node) == op.node { late.push(Ev::AtManager(op, life)) } else { drop(w.queue.insert(k, Ev::AtManager(op, life))) }
        }
        assert!(w.t < since + 100_000, "{:?}", w.record(id));
    }
    assert!(late.len() == 2 && w.copies(id) != [first.unwrap() as u64 + 1], "{} orders", late.len());
    late.into_iter().for_each(|e| w.at(1, e));
    w.until(w.t + 100);
    w.copies(id)
}

/// The order was asked for twice with the same epoch, and nobody answered either.
#[test]
fn a_start_that_arrives_late_starts_nothing() {
    assert_eq!(starts_that_arrive_late(None, None).len(), 1);
    assert_eq!(starts_that_arrive_late(Some(Broken::Epochs), None).len(), 2, "the epochs are not needed");
    assert_eq!(starts_that_arrive_late(None, Some(Weak::ReleaseWithoutStopping)).len(), 2, "it need not be stopped first");
}

/// The first node is being emptied, and dies with a machine on its way. Returns it.
fn dies_while_it_is_emptied(memory: u32) -> (World, u32) {
    let mut w = quiet();
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, false, now).unwrap();
    w.ask(0, Action::Shared(say));
    let on_its_way = |w: &World| w.hosts[&1].machines.values().find(|l| l.state == State::Moving).map(|l| l.id);
    while on_its_way(&w).is_none() {
        w.until(w.t + 20);
        assert!(w.t < 300_000);
    }
    let id = on_its_way(&w).unwrap();
    // Each time what the manager remembers is another.
    for _ in 0..memory {
        w.rng.next();
    }
    w.crash(0);
    w.at(20_000, Ev::HostUp(0));
    (w, id)
}

/// The machine is off at a node that may not start it.
#[test]
fn a_node_that_dies_while_it_is_emptied_leaves_nothing_off() {
    for memory in 0..8 {
        let (mut w, id) = dies_while_it_is_emptied(memory);
        w.until(w.t + 20_010);
        w.queue.retain(|_, e| !matches!(e, Ev::Autostart(_)));
        w.until(w.t + 200_000);
        let m = w.record(id);
        assert!(w.copies(id).len() == 1 && w.copies(id) != [1] && m.armed, "{:?} {m:?}", w.copies(id));
        // Two renewals in a row may get no answer, and then it starts again.
        let since = w.t;
        while !(1..=MACHINES).all(|m| w.copies(m).len() == 1) {
            w.until(w.t + 100);
            assert!(w.t < since + 60_000);
        }
    }
}

/// It would run there without protection until it could leave: it is left to the others instead.
#[test]
fn what_was_leaving_does_not_start_with_its_node() {
    for memory in 0..8 {
        let (mut w, id) = dies_while_it_is_emptied(memory);
        let since = w.t;
        w.until(w.t + 20_001);
        // Once per boot, and here at once.
        w.queue.retain(|_, e| !matches!(e, Ev::Autostart(_)));
        w.at(1, Ev::Autostart(0));
        while w.copies(id).is_empty() || !w.record(id).armed || w.record(id).running.is_none() {
            w.until(w.t + 20);
            assert!(w.copies(id) != [1], "it started with its node: {:?}", w.record(id));
            assert!(w.t < since + 60_000, "{:?}", w.record(id));
        }
    }
}

/// Its node died once it had marked it and before writing it, and returns without its storage. The mark is
/// enough for the others to start it.
#[test]
fn a_marked_machine_that_is_off_is_left_to_the_others_without_its_storage() {
    let mut w = quiet();
    w.prompt = true;
    let (id, key) = (1, machine_key(1));
    let m = Machine { armed: false, claim: None, running: None, ..w.record(id) };
    w.crash(0);
    let host = w.hosts.get_mut(&1).unwrap();
    host.cannot.insert(id, "its disk is not reachable".into());
    let l = host.machines.get_mut(&id).unwrap();
    (l.marked, l.epoch) = (true, m.floor + 1);
    let expect = w.nodes[1].data.records[&key].version;
    w.ask(1, Action::Shared(Say::Put { key, value: Some(serde_json::to_string(&m).unwrap()), expect }));
    w.at(5_000, Ev::HostUp(0));
    w.until(w.t + 120_000);
    assert!(w.wrong.is_none() && w.copies(id).len() == 1 && w.copies(id) != [1], "{:?} {:?}", w.wrong, w.record(id));
}

/// The same without a mark, and without maintenance: nobody may start it until its storage returns, and then
/// it starts by itself.
#[test]
fn what_nobody_may_start_starts_once_its_storage_returns() {
    let mut w = quiet();
    w.prompt = true;
    let (id, key) = (1, machine_key(1));
    let m = Machine { armed: false, claim: None, running: None, ..w.record(id) };
    w.crash(0);
    let host = w.hosts.get_mut(&1).unwrap();
    host.cannot.insert(id, "its disk is not reachable".into());
    host.machines.get_mut(&id).unwrap().marked = false;
    let expect = w.nodes[1].data.records[&key].version;
    w.ask(1, Action::Shared(Say::Put { key, value: Some(serde_json::to_string(&m).unwrap()), expect }));
    w.at(5_000, Ev::HostUp(0));
    w.until(w.t + 5_010);
    w.queue.retain(|_, e| !matches!(e, Ev::Autostart(_)));
    w.until(w.t + 120_000);
    let m = w.record(id);
    assert!(w.copies(id).is_empty() && w.left_off(id, &m), "{:?} {m:?}", w.copies(id));
    w.hosts.get_mut(&1).unwrap().cannot.clear();
    assert!(!w.left_off(id, &m), "its storage is there again: from here on it has to start");
    w.until(w.t + 60_000);
    let m = w.record(id);
    assert!(w.wrong.is_none() && w.copies(id).len() == 1 && m.armed && !m.note.contains("no node may start it"), "{:?} {:?} {m:?}", w.wrong, w.copies(id));
}

/// Without its storage, that node cannot leave it to the others: every node says so, and what to do.
#[test]
fn what_nobody_may_start_is_told_everywhere() {
    let (mut w, id) = dies_while_it_is_emptied(0);
    w.until(w.t + 20_010);
    w.queue.retain(|_, e| !matches!(e, Ev::Autostart(_)));
    w.hosts.get_mut(&1).unwrap().cannot.insert(id, "its disk is not reachable".into());
    w.until(w.t + 100_000);
    assert!(w.copies(id).is_empty());
    for n in 0..w.nodes.len() {
        let status = w.nodes[n].ha.as_ref().unwrap().status(w.clock(n));
        let text = &status.machines.iter().find(|m| m.id == id).unwrap().text;
        assert!(text.contains("no node may start it") && text.contains("its disk is not reachable") && text.contains("starts by itself once"), "n{}: {text}", n + 1);
    }
    w.hosts.get_mut(&1).unwrap().cannot.clear();
    w.until(w.t + 60_000);
    assert!(w.copies(id).len() == 1 && w.copies(id) != [1]);
}

/// Just before the mark, somebody starts it: it is not ended for that, and leaves without stopping.
#[test]
fn what_is_started_before_its_mark_goes_on() {
    let back = |memory| {
        let (mut w, id) = dies_while_it_is_emptied(memory);
        w.until(w.t + 20_010);
        w.queue.retain(|_, e| !matches!(e, Ev::Autostart(_)));
        w.prompt = true;
        (w, id)
    };
    let (mut tried, mut early) = (0, 0);
    for memory in 0..8 {
        // From when it is seen off until its mark, without anybody in between.
        let (mut w, id) = back(memory);
        let waits = |w: &World| w.hosts[&1].machines.get(&id).is_some_and(|l| !l.marked && matches!(l.state, State::Off { .. }));
        let end = w.t + 100_000;
        while !waits(&w) && w.t < end {
            w.until(w.t + 1);
        }
        let from = w.t;
        while waits(&w) && w.t < end {
            w.until(w.t + 1);
        }
        let to = w.t;
        for k in 0..8 {
            if from == to {
                break;
            }
            let (mut w, id) = back(memory);
            w.until(from + (to - from) * k / 8);
            w.start_by_hand(0, id);
            let mine = w.copies(id) == [1];
            (tried, early) = (tried + 1, early + u32::from(mine));
            let since = w.t;
            while w.t < since + 200_000 {
                w.until(w.t + 20);
                assert!(w.copies(id).len() <= 1);
                assert!(!mine || w.copies(id).len() == 1, "it was ended {} ms after somebody started it\n{}", w.t - since, w.told(id));
            }
            assert!(w.copies(id).len() == 1 && w.record(id).armed, "{:?} {:?}", w.copies(id), w.record(id));
        }
    }
    assert!(early >= 8 && early * 2 > tried, "in time: {early} of {tried}");
}

/// A node alone, whose lease arrives after the mark that replaces it.
#[test]
fn a_lease_from_before_the_mark_is_not_used() {
    let key = machine_key(1);
    let mut record = Machine { identity: "uuid-1".into(), target: Some(1), floor: 5, ..Default::default() };
    let mut here = Local { epoch: 5, ..machine(1, 100) };
    let (mut version, mut applied, mut flagged, mut late) = (6, 6, false, None);
    let mut ha = Core::new(Settings::default());
    let mut todo: VecDeque<Action> = ha.step(0, None).into();
    for t in 1..4_000 {
        let now = t * 10;
        // Asked for before the node was flagged, and answered after the mark.
        if here.marked && let Some(action) = late.take() {
            todo.extend(ha.step(now, Some(Done { action, sent: now, reply: Reply::Shared(Ok(Heard::Lease { epoch: 7, lasts: 20_000 })) })));
        }
        let Some(a) = todo.pop_front() else {
            todo.extend(ha.step(now, None));
            continue;
        };
        let reply = match &a {
            Action::Shared(Say::Read) => {
                let node = NodeView { id: 1, name: "n1".into(), capacity: Capacity { cpus: 8, memory_mib: 1000 }, maintenance: flagged, voter: true };
                let value = serde_json::to_string(&record).unwrap();
                Reply::Shared(Ok(Heard::Snapshot(Box::new(Snapshot { id: 1, quorum: true, applied, nodes: vec![node], records: [(key.clone(), Record { value, version })].into(), ..Default::default() }))))
            }
            Action::Shared(Say::Acquire { lease, .. }) if *lease == key => {
                (flagged, applied, late) = (true, 9, Some(a));
                continue;
            }
            Action::Shared(Say::Put { key: k, value: Some(v), .. }) if *k == key => {
                record = serde_json::from_str(v).unwrap();
                (applied, version) = (applied + 1, applied + 1);
                Reply::Shared(Ok(Heard::Done))
            }
            Action::Driver(Ask::List) => Reply::Driver(Ok(Got::Machines(vec![here.clone()], BTreeMap::new()))),
            Action::Driver(Ask::Mark { epoch, .. }) => {
                (here.marked, here.epoch) = (true, *epoch);
                Reply::Driver(Ok(Got::Done))
            }
            Action::Driver(Ask::Extend { epoch, .. } | Ask::Start { epoch, .. }) => panic!("it uses epoch {epoch}: {here:?}"),
            Action::Shared(_) => Reply::Shared(Err(Failure::Refused("not now".into()))),
            Action::Driver(_) => Reply::Driver(Err(Failure::Refused("not now".into()))),
        };
        todo.extend(ha.step(now, Some(Done { action: a, sent: now, reply })));
        if record.armed {
            // Whoever starts it elsewhere needs a lease from after the mark, too.
            assert!(record.floor >= here.epoch && here.epoch > 7, "{record:?} {here:?}");
            return;
        }
    }
    panic!("it is never armed: {record:?} {here:?}");
}

/// Another node still holds a lease from before the mark: the floor of the record rules it out.
#[test]
fn an_older_lease_of_another_node_does_not_start_it() {
    // The mark was 9. With the floor below it, as if it had not been raised, that lease is used.
    for (floor, used) in [(9, 12), (5, 7)] {
        let key = machine_key(1);
        let mut record = Machine { identity: "uuid-1".into(), target: Some(1), ..Default::default() };
        let (mut applied, mut version, mut leases) = (6, 6, vec![7, 12]);
        let mut ha = Core::new(Settings::default());
        let mut todo: VecDeque<Action> = ha.step(0, None).into();
        let mut started = None;
        for t in 1..3_000 {
            let now = t * 10;
            let Some(a) = todo.pop_front() else {
                todo.extend(ha.step(now, None));
                continue;
            };
            let reply = match &a {
                Action::Shared(Say::Read) => {
                    let node = NodeView { id: 1, name: "n1".into(), capacity: Capacity { cpus: 8, memory_mib: 1000 }, maintenance: false, voter: true };
                    let value = serde_json::to_string(&record).unwrap();
                    Reply::Shared(Ok(Heard::Snapshot(Box::new(Snapshot { id: 1, quorum: true, applied, nodes: vec![node], records: [(key.clone(), Record { value, version })].into(), ..Default::default() }))))
                }
                Action::Shared(Say::Acquire { lease, .. }) if *lease == key => {
                    let epoch = leases.remove(0);
                    if epoch == 7 {
                        // Just then, the first node arms it and it is assigned to this one.
                        (record.armed, record.floor, record.wanted, applied, version) = (true, floor, Wanted::Running, 11, 11);
                    } else {
                        applied = 12;
                    }
                    Reply::Shared(Ok(Heard::Lease { epoch, lasts: 1_000_000 }))
                }
                Action::Shared(Say::Put { key: k, value: Some(v), .. }) if *k == key => {
                    record = serde_json::from_str(v).unwrap();
                    (applied, version) = (applied + 1, applied + 1);
                    Reply::Shared(Ok(Heard::Done))
                }
                Action::Driver(Ask::List) => Reply::Driver(Ok(Got::Machines(vec![machine(1, 100)], BTreeMap::new()))),
                Action::Driver(Ask::CanStart { .. }) => Reply::Driver(Ok(Got::Answer(Answer::yes()))),
                Action::Driver(Ask::Start { epoch, .. }) => {
                    started = Some(*epoch);
                    break;
                }
                Action::Shared(_) => Reply::Shared(Err(Failure::Refused("not now".into()))),
                Action::Driver(_) => Reply::Driver(Err(Failure::Refused("not now".into()))),
            };
            todo.extend(ha.step(now, Some(Done { action: a, sent: now, reply })));
        }
        assert_eq!(started, Some(used), "floor {floor}: {record:?}");
    }
}

/// A person asks to empty a node with what its plan says now.
fn empty(w: &mut World, n: usize) {
    let now = w.clock(n);
    w.nodes[n].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[n].ha.as_ref().unwrap(), w.clock(n));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, true, now).unwrap();
    w.ask(n, Action::Shared(say));
}

/// As the API does, until it gets in between the changes of the node itself.
fn end(w: &mut World, by: usize, n: u64) {
    while w.nodes[by].data.records.get(&format!("ha-maint-{n}")).is_some_and(|r| !r.value.contains("ending")) {
        // Refused while that node has not read that it began.
        if let Ok(say) = w.nodes[by].ha.as_ref().unwrap().stop_maintenance(n) {
            w.ask(by, Action::Shared(say));
        }
        w.until(w.t + 1_200);
    }
}

impl World {
    fn weaken(&mut self, weak: Weak) {
        self.weak = Some(weak);
        self.nodes.iter_mut().flat_map(|n| &mut n.ha).for_each(|c| c.weak = Some(weak));
    }

    fn is_flagged(&self, n: u64) -> bool {
        self.nodes.iter().max_by_key(|x| x.applied).unwrap().data.nodes[&n].maintenance
    }

    fn phase(&self, by: usize, n: u64) -> Option<crate::model::Phase> {
        self.nodes[by].ha.as_ref().unwrap().status(self.clock(by)).maintenance.get(&n).map(|m| m.phase)
    }
}

/// The longest that a machine is without protection in five minutes of moves that all fail.
fn unprotected(weak: Option<Weak>) -> u64 {
    let mut w = quiet();
    w.prompt = true;
    weak.into_iter().for_each(|x| w.weaken(x));
    empty(&mut w, 0);
    let (end, mut since, mut worst, mut failed) = (w.t + 300_000, BTreeMap::new(), 0, 0);
    while w.t < end {
        w.until(w.t + 20);
        for l in w.hosts.get_mut(&1).unwrap().machines.values_mut().filter(|l| l.state == State::Moving) {
            (l.state, l.note, failed) = (State::Running { until: None }, "the network was cut".into(), failed + 1);
        }
        for id in 1..=MACHINES {
            assert_eq!(w.copies(id), [1]);
            if w.record(id).armed { since.remove(&id); } else { worst = worst.max(w.t - *since.entry(id).or_insert(w.t)); }
        }
    }
    assert!(failed > 4 && w.wrong.is_none(), "{failed} {:?}", w.wrong);
    worst
}

#[test]
fn what_could_not_be_moved_is_soon_protected_again() {
    let (now, before) = (unprotected(None), unprotected(Some(Weak::FlagBeforeEmpty)));
    println!("without protection for {now} ms at most, and {before} ms if the node is flagged first");
    assert!(now < 12_000, "{now} ms");
    assert!(before > 60_000, "flagged first it should be much longer: {before} ms");
}

/// The third node cannot be emptied, and the first one, which has everything, is lost. A machine of it could
/// only start on the third. Returns whether it did.
fn arrives_at_one_being_emptied(weak: Option<Weak>) -> (World, bool) {
    let mut w = quiet();
    w.prompt = true;
    for h in w.hosts.iter_mut().filter(|(n, _)| **n != 1 && **n != 3).map(|(_, h)| h) {
        h.cannot.insert(1, "its disk is not reachable".into());
    }
    weak.into_iter().for_each(|x| w.weaken(x));
    let own = Local { state: State::Running { until: None }, ..machine(9, 100) };
    w.hosts.get_mut(&3).unwrap().machines.insert(9, own);
    w.until(w.t + 10_000);
    empty(&mut w, 2);
    w.hosts.get_mut(&3).unwrap().stays = true;
    w.until(w.t + 10_000);
    assert!(w.phase(1, 3) == Some(crate::model::Phase::Draining) && !w.is_flagged(3));
    w.crash(0);
    w.until(w.t + 100_000);
    assert!(w.wrong.is_none() && (2..=MACHINES).all(|m| w.copies(m).len() == 1), "{:?}", w.wrong);
    let there = w.copies(1) == [3];
    assert!(there || w.copies(1).is_empty() && w.hosts[&3].machines.len() == 1);
    (w, there)
}

#[test]
fn nothing_goes_to_a_node_that_is_being_emptied() {
    assert!(arrives_at_one_being_emptied(Some(Weak::OpenUntilFlagged)).1, "without the rule it should go there");
    let (mut w, there) = arrives_at_one_being_emptied(None);
    assert!(!there);
    // It dies without having been flagged. It is not used when it returns either, until somebody ends it.
    w.crash(2);
    w.until(w.t + 60_000);
    assert!(!w.is_flagged(3) && w.phase(1, 3) == Some(crate::model::Phase::Draining));
    let status = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1));
    assert!(status.nodes[2].maintenance && status.machines.iter().all(|m| m.cannot.get("n3").is_some_and(|e| e.contains("maintenance"))), "{status:?}");
    end(&mut w, 1, 3);
    w.at(1, Ev::HostUp(2));
    w.until(w.t + 120_000);
    assert!(w.phase(1, 3).is_none() && !w.is_flagged(3) && w.copies(1) == [3], "{:?}", w.record(1));
}

/// A node dies while it is emptied, somebody ends that, and it returns `after` that with what it knew. Whether
/// it has the flag for good.
fn keeps_the_flag(after: u64, weak: Option<Weak>) -> bool {
    let mut w = quiet();
    weak.into_iter().for_each(|x| w.weaken(x));
    let own = Local { state: State::Running { until: None }, ..machine(9, 100) };
    w.hosts.get_mut(&3).unwrap().machines.insert(9, own);
    w.until(w.t + 10_000);
    empty(&mut w, 2);
    w.hosts.get_mut(&3).unwrap().stays = true;
    w.until(w.t + 10_000);
    assert!(w.phase(1, 3) == Some(crate::model::Phase::Draining) && !w.is_flagged(3));
    w.crash(2);
    w.until(w.t + 60_000);
    end(&mut w, 1, 3);
    w.at(1 + after, Ev::HostUp(2));
    w.until(w.t + 60_000);
    assert!(w.phase(1, 3).is_none());
    w.is_flagged(3)
}

#[test]
fn the_flag_does_not_outlive_its_maintenance() {
    let kept = |weak| (0..20).filter(|k| keeps_the_flag(k * 100, weak)).count();
    assert_eq!(kept(None), 0);
    assert!(kept(Some(Weak::FlagFromAnOldRecord)) > 0, "the record need not be written first");
}

#[test]
fn the_flag_comes_when_it_is_empty_and_goes_if_something_runs_again() {
    let mut w = quiet();
    empty(&mut w, 0);
    let since = w.t;
    while !w.is_flagged(1) {
        w.until(w.t + 20);
        assert!(w.t < since + 300_000);
        assert!(!w.is_flagged(1) || (1..=MACHINES).all(|m| w.copies(m) != [1]), "flagged with something on it");
    }
    w.until(w.t + 10_000);
    assert_eq!(w.phase(1, 1), Some(crate::model::Phase::Ready));
    w.hosts.get_mut(&1).unwrap().machines.insert(9, Local { state: State::Running { until: None }, ..machine(9, 100) });
    let since = w.t;
    while w.is_flagged(1) {
        w.until(w.t + 20);
        assert!(w.t < since + 10_000);
    }
    w.until(w.t + 60_000);
    assert!(w.is_flagged(1) && w.phase(1, 1) == Some(crate::model::Phase::Ready) && w.copies(9).len() == 1 && w.copies(9) != [1]);
}

/// The second node would give machines to one without a flag.
#[test]
fn with_an_earlier_version_in_the_cluster_the_flag_comes_first() {
    let mut w = quiet();
    w.old = [1].into();
    w.ha_up(1);
    w.until(w.t + 100_000);
    empty(&mut w, 0);
    w.hosts.get_mut(&1).unwrap().stays = true;
    w.until(w.t + 10_000);
    assert!(w.is_flagged(1) && w.copies(1) == [1]);
    // Once it is updated the flag is not needed yet, and what runs has its protection.
    w.old.clear();
    w.ha_up(1);
    let since = w.t;
    // Between two attempts to move them.
    while w.is_flagged(1) || !(1..=MACHINES).all(|m| w.record(m).armed) {
        w.until(w.t + 20);
        let armed: Vec<_> = (1..=MACHINES).filter(|m| w.record(*m).armed).collect();
        assert!(w.t < since + 10_000, "flagged {}, protected {armed:?}", w.is_flagged(1));
    }
    assert!((1..=MACHINES).all(|m| w.copies(m) == [1]));
    w.hosts.get_mut(&1).unwrap().stays = false;
    w.until(w.t + 300_000);
    assert!(w.is_flagged(1) && w.phase(2, 1) == Some(crate::model::Phase::Ready), "{:?}", w.phase(2, 1));
}

#[test]
fn it_can_be_ended_at_any_moment() {
    for k in 0..60 {
        let mut w = quiet();
        empty(&mut w, 0);
        w.until(w.t + 1_000);
        w.until(w.t + k * 700);
        end(&mut w, 1 + (k as usize % 3), 1);
        w.until(w.t + 60_000);
        assert!(w.wrong.is_none() && !w.is_flagged(1) && w.phase(1, 1).is_none(), "{k}: {:?} {:?}", w.wrong, w.phase(1, 1));
        assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1 && w.record(m).armed && w.record(m).running.is_some()), "{k}");
    }
}
