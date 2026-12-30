//! A whole cluster in one thread, with virtual time and everything that can go wrong: cuts,
//! crashes, slow disks, lost and late messages, clocks at different speeds, suspended hosts. The
//! decisions are the real ones and so is the replicated state of `oxhive-cluster`; consensus
//! itself is reduced to "only a majority commits, in order". A seed always gives the same story.

use crate::clock::Ms;
use crate::core::{Action, Core, Done, Reply, Weak};
use crate::driver::{Ask, Failure, Got, Local, Off, State};
use crate::model::{Accepted, Answer, COORDINATOR, Ends, Left, Locked, Machine, Progress, Settings, Wanted, Wish, machine_key, maintenance_key, node_key};
use crate::shared::{Capacity, Consensus, Heard, LeaseView, NodeView, Record, Say, Snapshot, Third};
use crate::simulated::{Host, hand_over, machine};
use oxhive_cluster::model::{Command, Data, NodeInfo, NodeSpec, Outcome, PublicKey, REMOVED};
use oxhive_placement::rules::{self, Book, Kind, Rule};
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
    /// Nodes go on with the first rules between machines, whatever is written later.
    OldRules,
    /// The leases of a node end when it is removed.
    LeasesEndWithIt,
    /// One that was removed is still heard.
    StillHeard,
    /// Of two removals at once, the second is not looked at again.
    NotJudgedAgain,
    /// Only the leader that agreed a removal takes the vote away.
    NobodyGoesOn,
    /// The log of the one that goes on alone follows from where it was.
    SameNumbers,
    /// A cluster starts what another one has in the same disks.
    NoSigns,
    /// The signs of the others are not looked at again after leaving its own.
    SignsOnce,
    /// Of two nodes: the drive with the third vote lost the last things that it had confirmed, and whoever leads with it alone gives leases
    /// at once.
    DriveForgets,
}

/// What the nodes of a cluster agree on. There is another one if some of them went on alone.
#[derive(Default)]
struct Group {
    log: Vec<Command>,
    /// Entries before the first one of `log`.
    base: u64,
    voters: BTreeSet<usize>,
    leader: Option<usize>,
    stuck: bool,
    behind: Option<usize>,
}

/// How long the sign of another cluster has to be still: a lease and its margin, and what a sign may be late.
const STILL: Ms = 30_000;
const SIGN_EVERY: u64 = 5_000;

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
    LateCommit(usize, Command),
    Applied(usize, u64),
    Back(Op, u32, u64, Outcome),
    AtManager(Op, u32),
    Deadline(usize),
    GuestOff(usize, u32, u64),
    HandOver(usize, usize, u32),
    Elect,
    Fault,
    Heal,
    DriveBack,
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
    Rules,
    Wish,
    Calm,
    /// Somebody takes a node out.
    Leave,
    /// The leader has judged it, and writes it.
    Removed(usize, usize, Command),
    /// A removed one comes in again as another node.
    Rejoin(usize),
    Alone,
    /// The machines that run leave their signs.
    Sign(usize),
    /// It has left its sign, and looks at the others again.
    Launch(Op, u32, Vec<(usize, u64)>),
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
    /// The ones that were removed, as far as it knows.
    gone: BTreeSet<u64>,
    /// The cluster it is in.
    of: usize,
    /// It knows that it was removed.
    out: bool,
    /// It came in again as another node, and this one is no more.
    buried: bool,
    /// The signs of other clusters for each machine: when each was written and since when it is seen.
    watched: BTreeMap<(u32, usize), (u64, Ms)>,
}

/// The third vote. That there is only one leader with it is for the simulator of `oxhive-cluster`, in `third`.
#[derive(Default)]
struct Drive {
    reach: [bool; 2],
    /// By its clock, since when somebody leads, and whether the other node gave it its vote.
    since: Ms,
    heard: bool,
    /// It may lose the last things that it confirmed, when only it and the node that failed knew of them.
    forgets: bool,
    /// How many times it did, and somebody led with it alone.
    lost: u64,
    led: u64,
    /// When it did for the last time.
    forgot: Option<u64>,
}

/// What a leader waits before it gives a lease, if only the third vote knows what the other node did.
const DOUBT: Ms = 22_000;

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
    base: u64,
    voters: BTreeSet<usize>,
    /// The cluster that `log`, `base`, `voters`, `leader`, `stuck` and `behind` are of, and the rest.
    active: usize,
    groups: Vec<Group>,
    /// The number that a node takes when it comes in again, by the entry that registers it.
    numbers: BTreeMap<u64, u64>,
    /// In the shared location, by machine and cluster: when it was last written.
    signs: BTreeMap<(u32, usize), u64>,
    /// Nodes whose cluster module is of an earlier version.
    unaware: BTreeSet<usize>,
    /// Chance of its own for who leaves, comes back and goes on alone.
    leaves: Option<Rng>,
    pub removed: u64,
    pub rejoined: u64,
    /// Removals that were undone by a leader that does not know them.
    pub taken_back: u64,
    /// Starts that waited for another cluster.
    pub not_ours: u64,
    /// Side of each node while the network is cut.
    sides: Vec<u8>,
    /// Of two nodes with a shared drive or a witness: which of them reach it. It votes like one more.
    drive: Option<Drive>,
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
    /// Its own chance, so that the stories without rules are the same as before there were any.
    rules: Option<Rng>,
    /// The same for the moves that people ask for.
    wishes: Option<Rng>,
    /// And for the guards that let go of a machine after nobody waits for it.
    guards: Option<Rng>,
    /// How many were asked and did not answer.
    pub let_go_late: u64,
    /// How many of them were done, and how many were not.
    pub wished: (u64, u64),
    /// When each record last changed.
    changed: HashMap<String, u64>,
    /// Machines that a rule kept off at some moment.
    pub kept_off: u64,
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
        Self::of(seed, broken, weak, trace, false)
    }

    /// `two`: nodes, with a drive.
    fn of(seed: u64, broken: Option<Broken>, weak: Option<Weak>, trace: bool, two: bool) -> Self {
        let mut rng = Rng(seed);
        let n = if two { 2 } else if rng.one_in(3) { 5 } else { 3 };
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
            base: 0,
            voters: (0..n).collect(),
            active: 0,
            groups: vec![Group::default()],
            numbers: BTreeMap::new(),
            signs: BTreeMap::new(),
            unaware: BTreeSet::new(),
            leaves: None,
            removed: 0,
            rejoined: 0,
            taken_back: 0,
            not_ours: 0,
            sides: vec![0; n],
            drive: two.then(|| Drive { reach: [true; 2], heard: true, forgets: seed.is_multiple_of(3) || broken == Some(Broken::DriveForgets), ..Drive::default() }),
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
            rules: None,
            wishes: None,
            guards: None,
            let_go_late: 0,
            wished: (0, 0),
            changed: HashMap::new(),
            kept_off: 0,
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
        // Nobody hears one that was removed, unless it has an earlier version. One that knows it asks for nothing.
        let hears = |x: usize, n: usize| self.unaware.contains(&x) || self.voters.contains(&n) || !self.nodes[x].gone.contains(&(n as u64 + 1));
        let heard = || hears(a, b) && hears(b, a) && !self.nodes[a].out && !self.nodes[b].out;
        self.reaches(a, b) && self.nodes[a].of == self.nodes[b].of && (a == b || heard() || self.broken == Some(Broken::StillHeard))
    }

    fn reaches(&self, a: usize, b: usize) -> bool {
        let ok = |n: usize| self.nodes[n].up && !self.nodes[n].asleep && self.nodes[n].cluster;
        ok(a) && ok(b) && self.sides[a] == self.sides[b]
    }

    fn last(&self) -> u64 {
        self.base + self.log.len() as u64
    }

    /// Makes the shared part that of the cluster of that node.
    fn turn_to(&mut self, group: usize) {
        if group == self.active {
            return;
        }
        for g in [self.active, group] {
            let o = &mut self.groups[g];
            std::mem::swap(&mut self.log, &mut o.log);
            std::mem::swap(&mut self.base, &mut o.base);
            std::mem::swap(&mut self.voters, &mut o.voters);
            std::mem::swap(&mut self.leader, &mut o.leader);
            std::mem::swap(&mut self.stuck, &mut o.stuck);
            std::mem::swap(&mut self.behind, &mut o.behind);
        }
        self.active = group;
    }

    fn turn_to_last(&mut self) {
        self.turn_to(self.groups.len() - 1);
    }

    /// The nodes of the cluster that is looked at.
    fn members(&self) -> impl Iterator<Item = usize> {
        (0..self.nodes.len()).filter(|n| self.nodes[*n].of == self.active && !self.nodes[*n].out && !self.nodes[*n].buried)
    }

    /// One whose state is looked at to judge the whole.
    fn first(&self) -> usize {
        self.members().find(|n| self.voters.contains(n)).unwrap_or(0)
    }

    fn majority(&self, n: usize) -> bool {
        let there = |d: &Drive| d.reach[n] && self.nodes[n].up && !self.nodes[n].asleep && self.nodes[n].cluster;
        let (one, yes) = self.drive.as_ref().map_or((0, 0), |d| (1, usize::from(there(d))));
        self.voters.contains(&n) && (self.voters.iter().filter(|o| self.linked(n, **o)).count() + yes) * 2 > self.voters.len() + one
    }

    /// Somebody leads from now on. With the vote of the drive alone, it knows what the other one did only by it.
    fn begins(&mut self, l: usize) {
        self.leader = Some(l);
        let (now, heard) = (self.clock(l), self.linked(l, 1 - l.min(1)));
        let Some(d) = &mut self.drive else { return };
        (d.since, d.heard) = (now, heard);
        d.led += u64::from(!heard);
        if heard || !d.forgets || !self.rng.one_in(2) {
            return;
        }
        // Not that a machine stopped being protected: if that is lost with the node cut off and working, nothing can know.
        let may = |c: &Command| match c {
            Command::Grant { .. } | Command::Renew { .. } => true,
            Command::Record { value: Some(v), .. } => v.contains("\"armed\":true"),
            _ => false,
        };
        let had = (self.nodes[l].applied - self.base) as usize;
        let end = self.last();
        let mut keep = self.log.len();
        while keep > had && may(&self.log[keep - 1]) {
            keep -= 1;
        }
        if keep == self.log.len() {
            return;
        }
        let d = self.drive.as_mut().expect("it is there");
        (d.lost, d.forgot) = (d.lost + 1, Some(self.t));
        self.say(|| format!("the drive forgot {} entries, and n{} leads with it", end - keep as u64, l + 1));
        self.log.truncate(keep);
        // As `rise` does: the numbers go above those that somebody may have used.
        while self.last() <= end {
            self.log.push(Command::Renew { vm: "nothing".into(), node: 0, epoch: 0 });
        }
        self.apply(l, self.last());
        // The other one comes back to what is left.
        let (data, applied, gone) = (self.nodes[l].data.clone(), self.nodes[l].applied, self.nodes[l].gone.clone());
        let o = 1 - l;
        let now = self.clock(o);
        let seen = data.leases.iter().map(|(k, l)| (k.clone(), (l.renewed, now))).collect();
        let x = &mut self.nodes[o];
        (x.data, x.applied, x.gone, x.seen) = (data, applied, gone, seen);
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
        // What a drive forgot is not there any more.
        let upto = if self.drive.is_some() { upto.min(self.last()) } else { upto };
        let now = self.clock(n);
        let mut last = Outcome::Done;
        if self.nodes[n].applied >= upto || self.behind == Some(n) {
            return last;
        }
        let voters: BTreeSet<u64> = self.voters.iter().map(|v| *v as u64 + 1).collect();
        let node = &mut self.nodes[n];
        while node.applied < upto {
            let i = node.applied + 1;
            // The first ones register the nodes: 1, 2, 3...
            let Some(command) = self.log.get((node.applied - self.base) as usize) else {
                assert!(self.broken.is_some(), "it has applied what nobody wrote");
                break;
            };
            last = node.data.apply(i, command, &if i <= voters.len() as u64 { BTreeSet::new() } else { voters.clone() });
            if let Some(new) = self.numbers.get(&i)
                && let Some(x) = node.data.nodes.remove(&i)
            {
                node.data.nodes.insert(*new, NodeInfo { id: *new, ..x });
            }
            node.applied = i;
            if matches!(command, Command::Record { key, .. } if key == REMOVED) {
                node.gone = node.data.gone().into_iter().map(|g| g.id).collect();
            }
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
            && let Some(e) = self.gone_for_itself(n, key, v, *expect).or_else(|| self.given_to_the_gone(n, key, v, *expect)).or_else(|| self.against_the_rules(n, key, v, *expect))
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
        let present = if self.unaware.contains(&n) { node.data.nodes.clone() } else { node.data.present() };
        let nodes = present.values().map(|x| NodeView {
            id: x.id,
            name: x.data.name.clone(),
            capacity: Capacity { cpus: x.data.capacity.cpus.into(), memory_mib: x.data.capacity.memory_mib },
            maintenance: x.maintenance,
            voter: !self.silent.contains(&x.id),
        });
        let leases = node.data.leases.values().map(|l| LeaseView { vm: l.vm.clone(), node: l.node, epoch: l.epoch, renewed: l.renewed });
        let old = self.log.iter().filter(|_| self.broken == Some(Broken::OldRules)).find_map(|c| match c {
            Command::Record { key, value, .. } if key == rules::RECORD => value.clone(),
            _ => None,
        });
        let value = |k: &str, v: &String| old.clone().filter(|_| k == rules::RECORD).unwrap_or_else(|| v.clone());
        let records = node.data.records.iter().map(|(k, r)| (k.clone(), Record { value: value(k, &r.value), version: r.version }));
        Snapshot {
            id: node.id,
            quorum: !node.out && self.leader.is_some_and(|l| self.linked(n, l)),
            consensus: Consensus { saves: !self.stuck },
            third: self.drive.as_ref().map(|d| Third { title: "the shared drive nas".into(), votes: true, answers: d.reach[n], spoilt: false }),
            memory: Default::default(),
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
        if !self.unaware.contains(&l) && self.broken != Some(Broken::StillHeard) && self.nodes[l].gone.contains(&me) {
            return;
        }
        let Action::Shared(say) = op.action.clone() else { return };
        let command = match say {
            Say::Read => return,
            Say::Acquire { lease, duration } => {
                let mut expired = None;
                let node = &self.nodes[l];
                let doubts = |d: &Drive| !d.heard && self.clock(l) < d.since + DOUBT && self.broken != Some(Broken::DriveForgets);
                if self.drive.as_ref().is_some_and(doubts) {
                    return self.answer(op.id, Reply::Shared(Err(Failure::Refused("it has just begun to lead with the third vote alone".into()))));
                }
                if let Some(c) = node.data.leases.get(&lease).filter(|c| c.node != me) {
                    let (renewed, seen) = node.seen[&lease];
                    let wait = c.wait().as_millis() as u64;
                    let ends = self.broken == Some(Broken::LeasesEndWithIt) && node.gone.contains(&c.node);
                    let wait = if self.weak == Some(Weak::TakeWithoutWaiting) || ends { 0 } else { wait };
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
            Say::Remove { node, by } => match self.judge(l, node as usize - 1) {
                Some(e) => return self.answer(op.id, Reply::Shared(Err(Failure::Refused(e)))),
                None => self.nodes[l].data.remove(node, &by, self.t / 1_000).unwrap(),
            },
        };
        let wait = self.delay(l);
        self.at(wait, Ev::Commit(op, l, command));
    }

    fn commit(&mut self, op: Op, l: usize, command: Command) {
        if self.stuck || self.leader != Some(l) || !self.majority(l) || self.behind == Some(l) {
            // Part of the cluster may have it, and a later leader may commit it.
            if self.rng.one_in(2) {
                let wait = self.rng.range(500, 15_000);
                self.at(wait, Ev::LateCommit(self.active, command));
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
        self.apply(l, self.last());
        self.check_delete(l, &command);
        self.note_change(l, &command);
        let index = self.last() + 1;
        if !matches!(command, Command::Renew { .. }) {
            self.say(|| format!("{index}: {command:?}"));
        }
        self.log.push(command);
        let given = match self.log.last() {
            Some(Command::Grant { node, .. }) => Some(*node),
            _ => None,
        };
        let outcome = self.apply(l, index);
        if let (Outcome::Lease(c), Some(node)) = (&outcome, given)
            && self.nodes[l].gone.contains(&node)
            // One with an earlier version leads without knowing that nodes are removed, and it is still one lease for one node.
            && !self.unaware.contains(&l)
        {
            self.wrong.get_or_insert(format!("n{node} was removed and is given {c:?}"));
        }
        for o in (0..self.nodes.len()).filter(|o| *o != l && self.linked(l, *o)).collect::<Vec<_>>() {
            let wait = self.delay(o);
            self.at(wait, Ev::Applied(o, index));
        }
        (index, outcome)
    }

    fn book(data: &Data) -> Book {
        data.records.get(rules::RECORD).map(|r| Book::read(&r.value).unwrap()).unwrap_or_default()
    }

    /// The rule that forbids `id` on `node`, with where each machine runs or is assigned by now. Only what has
    /// been so for `settled` counts: whoever decides may not know the rest yet. It is worked out here on
    /// purpose, without what the decisions use.
    fn forbidden(&self, data: &Data, id: u32, node: u64, settled: u64) -> Option<String> {
        let old = |key: &str| self.changed.get(key).is_none_or(|t| t + settled <= self.t);
        if !old(rules::RECORD) {
            return None;
        }
        let me = format!("uuid-{id}");
        let there = |o: &str| {
            let o: u32 = o.strip_prefix("uuid-").unwrap().parse().unwrap();
            let Some(r) = data.records.get(&machine_key(o)) else {
                // One that is not protected is only known by what its node tells, a while later: it counts
                // to judge whether another could run, and not to call a move wrong.
                return settled == 0 && self.copies(o) == [node];
            };
            if !old(&machine_key(o)) {
                return false;
            }
            let m: Machine = serde_json::from_str(&r.value).unwrap();
            // The node where it counts has to be there to be an obstacle.
            m.wanted == Wanted::Running && !m.gave_up && !m.leaving && m.target == Some(node) && self.copies(o) == [node]
        };
        Self::book(data).rules.into_iter().find(|r| {
            r.must && r.machines.contains_key(&me) && match r.kind {
                Kind::Together => false,
                Kind::Apart => r.machines.keys().any(|o| *o != me && there(o)),
                Kind::Only => !r.nodes.contains(&node),
                Kind::Never => r.nodes.contains(&node),
            }
        }).map(|r| r.name)
    }

    fn count_wishes(&mut self, l: usize, key: &str, value: Option<&str>) {
        let how = |v: Option<&str>| v.filter(|_| key.starts_with("ha-vm-")).and_then(|v| serde_json::from_str::<Machine>(v).ok()?.wish).map(|w| w.state);
        let before = how(self.nodes[l].data.records.get(key).map(|r| r.value.as_str()));
        match how(value) {
            Some(Progress::Done) if before != Some(Progress::Done) => self.wished.0 += 1,
            Some(Progress::Failed) if before != Some(Progress::Failed) => self.wished.1 += 1,
            _ => {}
        }
    }

    /// Nobody but a person puts a machine where a rule that must be met says no. It is looked at when it is written.
    /// A copy may be carried out 40 s later, against rules written meanwhile, and that is accepted: the record it changes
    /// has to be the same, the lease still keeps it from running twice, and it is as if the rule had come after it.
    fn against_the_rules(&self, who: usize, key: &str, value: &str, expect: u64) -> Option<String> {
        self.rules.as_ref()?;
        let data = &self.nodes.iter().max_by_key(|n| n.applied)?.data;
        let before = data.records.get(key).filter(|r| r.version == expect)?;
        let read = |v: &str| serde_json::from_str::<Machine>(v).ok().filter(|_| key.starts_with("ha-vm-"));
        let (b, a) = (read(&before.value)?, read(value)?);
        let id: u32 = key.rsplit('-').next()?.parse().ok()?;
        // Where it was found running, or that it left some time ago for where it was allowed then, is no decision.
        let left = |n: u64| self.hosts[&(who as u64 + 1)].machines.get(&id).is_some_and(|l| l.state == State::Moved { to: n });
        let told = |n: u64| a.target == b.target || a.target == b.moving || runs(&self.hosts[&n], id) || left(n);
        let n = a.moving.filter(|_| a.moving != b.moving).or(a.target.filter(|n| !told(*n)))?;
        let rule = self.forbidden(data, id, n, 30_000)?;
        Some(format!("machine {id} goes to node {n} against {rule}"))
    }

    fn note_change(&mut self, l: usize, command: &Command) {
        let Command::Record { key, value, expect } = command else { return };
        self.count_wishes(l, key, value.as_deref());
        if self.rules.is_some() && self.nodes[l].data.records.get(key).map_or(0, |r| r.version) == *expect {
            self.changed.insert(key.clone(), self.t);
        }
    }

    /// Somebody asks any node to move a machine.
    fn ask_a_move(&mut self) {
        let Some(mut rng) = self.wishes.take() else { return };
        let nodes = self.nodes.len() as u64;
        let (n, id, to, restart) = (rng.range(0, nodes - 1) as usize, rng.range(1, MACHINES.into()) as u32, rng.range(1, nodes), rng.one_in(2));
        let now = self.clock(n);
        if !self.nodes[n].asleep && let Some(Ok(say)) = self.nodes[n].ha.as_ref().map(|c| c.move_to(id, to, &yes(restart), "ana", now)) {
            self.say(|| format!("ana on n{} moves {id} to n{to}, restart {restart}", n + 1));
            self.ask(n, Action::Shared(say));
        }
        if !self.calm {
            let wait = rng.range(1_000, 12_000);
            self.at(wait, Ev::Wish);
        }
        self.wishes = Some(rng);
    }

    /// Somebody writes other rules.
    fn write_rules(&mut self) {
        let Some(mut rng) = self.rules.take() else { return };
        let nodes = self.nodes.len() as u64;
        let list = (0..rng.range(0, 4)).map(|i| {
            let kind = [Kind::Together, Kind::Apart, Kind::Only, Kind::Never][rng.range(0, 3) as usize];
            let mut machines = BTreeSet::new();
            while machines.len() < 2 {
                machines.insert(rng.range(1, MACHINES.into()));
            }
            let places = matches!(kind, Kind::Only | Kind::Never);
            Rule {
                id: format!("r{i}"), name: format!("r{i}"), kind, must: !rng.one_in(3),
                machines: machines.into_iter().map(|m| (format!("uuid-{m}"), format!("m{m}"))).collect(),
                nodes: if places { [rng.range(1, nodes), rng.range(1, nodes)].into() } else { BTreeSet::new() },
            }
        });
        let value = Some(Book { rules: list.collect() }.write().unwrap());
        // Before writing them, or the check would not note when they changed.
        let wait = rng.range(5_000, 60_000);
        self.rules = Some(rng);
        if let Some(l) = self.leader.filter(|l| self.majority(*l) && !self.stuck) {
            let expect = self.nodes[l].data.records.get(rules::RECORD).map_or(0, |r| r.version);
            self.append(l, Command::Record { key: rules::RECORD.into(), value, expect });
        }
        if !self.calm {
            self.at(wait, Ev::Rules);
        }
    }

    /// Whoever sees that the protection is gone may start it by hand wherever they like.
    fn check_delete(&mut self, l: usize, command: &Command) {
        let Command::Record { key, value: None, expect } = command else { return };
        let Some(r) = self.nodes[l].data.records.get(key).filter(|r| r.version == *expect) else { return };
        let Ok(m) = serde_json::from_str::<Machine>(&r.value) else { return };
        let id: u32 = key.rsplit('-').next().unwrap().parse().unwrap();
        // One that a node of another cluster runs without a deadline was let go there before: it is not this that leaves it unprotected.
        let let_go = |n: &u64| self.nodes[*n as usize - 1].of != self.active && matches!(self.hosts[n].machines[&id].state, State::Running { until: None });
        let on: Vec<u64> = self.copies(id).into_iter().filter(|n| !let_go(n)).collect();
        if m.armed && !on.is_empty() {
            self.wrong = Some(format!("machine {id} is no longer protected but still runs on {on:?}"));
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

    /// Why a machine is not touched here: another cluster has it, or had it until a moment ago.
    fn elsewhere(&mut self, n: usize, id: u32) -> Option<String> {
        if self.broken == Some(Broken::NoSigns) {
            return None;
        }
        let (now, of) = (self.clock(n), self.nodes[n].of);
        let mut why = None;
        for g in (0..self.groups.len()).filter(|g| *g != of) {
            let Some(at) = self.signs.get(&(id, g)) else { continue };
            let w = self.nodes[n].watched.entry((id, g)).or_insert((*at, now));
            if w.0 != *at {
                *w = (*at, now);
            }
            if now < w.1 + STILL {
                why = Some(format!("the cluster {g} may still have it"));
            }
        }
        self.not_ours += u64::from(why.is_some());
        why
    }

    fn sign(&mut self, n: usize) {
        if !self.nodes[n].up || self.nodes[n].buried {
            return;
        }
        if self.nodes[n].manager && !self.nodes[n].asleep {
            for id in (1..=EXTRA).filter(|id| runs(&self.hosts[&(n as u64 + 1)], *id)) {
                self.signs.insert((id, self.nodes[n].of), self.t);
            }
        }
        self.at(SIGN_EVERY, Ev::Sign(n));
    }

    /// The other half of a start: whoever wrote its sign while this one did is seen now.
    fn launch(&mut self, op: Op, life: u32, seen: Vec<(usize, u64)>) {
        let n = op.node;
        if !self.nodes[n].manager || self.nodes[n].manager_life != life {
            return self.answer(op.id, Self::unknown(&op));
        }
        let Action::Driver(Ask::Start { id, .. }) = &op.action else { return };
        let (id, of) = (*id, self.nodes[n].of);
        if self.others(id, of) != seen && self.broken != Some(Broken::SignsOnce) {
            self.signs.remove(&(id, of));
            self.not_ours += 1;
            return self.answer(op.id, Reply::Driver(Ok(Got::Locked("another cluster has just taken it".into()))));
        }
        self.carry_out(op, life);
    }

    fn others(&self, id: u32, of: usize) -> Vec<(usize, u64)> {
        self.signs.iter().filter(|((m, g), _)| *m == id && *g != of).map(|((_, g), t)| (*g, *t)).collect()
    }

    fn at_manager(&mut self, op: Op, life: u32) {
        let n = op.node;
        if self.leaves.is_some()
            && self.nodes[n].manager
            && self.nodes[n].manager_life == life
            && let Action::Driver(ask @ (Ask::Start { id, .. } | Ask::CanStart { id, .. } | Ask::Free { id, .. })) = &op.action
        {
            let id = *id;
            let (off, start) = (!runs(&self.hosts[&(n as u64 + 1)], id), matches!(ask, Ask::Start { .. }));
            let marked = self.hosts[&(n as u64 + 1)].machines.get(&id).is_some_and(|l| l.marked);
            let asked = matches!(ask, Ask::CanStart { .. });
            if off && (marked || start || asked)
                && let Some(why) = self.elsewhere(n, id)
            {
                let r = match ask {
                    Ask::CanStart { .. } => Ok(Got::Answer(Answer { other: true, ..Answer::no(why) })),
                    Ask::Start { .. } => Ok(Got::Locked(why)),
                    _ => Err(Failure::Refused(why)),
                };
                return self.at(5, Ev::Answer(op.id, Reply::Driver(r)));
            }
            if start {
                let of = self.nodes[n].of;
                let seen = self.others(id, of);
                self.signs.insert((id, of), self.t);
                let wait = self.rng.range(1, 2_000);
                return self.at(wait, Ev::Launch(op, life, seen));
            }
        }
        self.carry_out(op, life);
    }

    fn carry_out(&mut self, op: Op, life: u32) {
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
        if let (Ask::Free { id, .. }, Some(rng)) = (ask, self.guards.as_mut().filter(|_| !self.calm)) {
            if rng.one_in(2) {
                // Sooner than its deadline, or not.
                host.lets_go_late.insert(*id, rng.range(1, 30_000));
            } else {
                host.lets_go_late.remove(id);
            }
        }
        let late = host.letting_go.len();
        let mut r = host.call(now, ask);
        if matches!(ask, Ask::Free { .. }) && host.letting_go.len() > late {
            self.let_go_late += 1;
        }
        // The other host has to have the number free.
        if let Ask::CanMove { id, to } = ask
            && r.is_ok()
            && !self.has_room(n, to.id, *id)
        {
            r = Ok(Got::Answer(Answer::no("another machine has that number there")));
        }
        if !matches!(ask, Ask::List { .. } | Ask::CanStart { .. } | Ask::CanMove { .. }) && (r.is_err() || !matches!(ask, Ask::Extend { .. })) {
            let (name, r) = (format!("n{id} {ask:?}"), r.clone());
            self.say(|| format!("{name} -> {r:?}"));
        }
        if r == Ok(Got::Done) {
            match ask.clone() {
                Ask::Start { epoch, .. } => {
                    self.starts += 1;
                    self.takeovers += u64::from(epoch > 0);
                }
                Ask::Shutdown { id, .. } if !self.hosts[&(n as u64 + 1)].ignore.contains(&id) && !self.rng.one_in(4) => {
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
        // That one goes on is only said after a while.
        let late = matches!(ask, Ask::Start { id, .. } if self.hosts[&(n as u64 + 1)].is_starting(*id, now));
        let wait = self.rng.range(1, 30) + if late { 5_000 } else { 0 };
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
        // They ended with it, and its next clock is another one.
        host.ready.clear();
        host.letting_go.clear();
        host.lets_go_late.clear();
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
        // The cable of the drive goes by itself, or with whatever else fails.
        if self.drive.is_some() && self.rng.one_in(3) {
            let reach = [self.rng.one_in(2), self.rng.one_in(2)];
            self.say(|| format!("the drive answers {reach:?}"));
            self.drive.as_mut().expect("it is there").reach = reach;
            let wait = self.rng.range(500, 60_000);
            self.at(wait, Ev::DriveBack);
        }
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
                // It only has it in memory.
                self.nodes[n].watched.clear();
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
                    if long.is_multiple_of(3) && let Some(l) = self.hosts.get_mut(&(n as u64 + 1)).unwrap().machines.get_mut(&id) {
                        l.starved = l.state == State::Off { why: Off::Crashed };
                    }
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
                13 | 14 => (1..=5).find_map(|n| (1..=MACHINES).find_map(|id| core.accept_restart(n, id, true).ok())),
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
        let last = self.nodes.iter().filter(|x| x.of == self.active).max_by_key(|x| x.applied).unwrap();
        let free = self.nodes[n].of == self.active && last.applied == self.last() && last.data.records.get(&machine_key(id)).is_none_or(|r| serde_json::from_str::<Machine>(&r.value).unwrap().target == Some(n as u64 + 1));
        let nowhere = self.copies(id).is_empty() && !self.hosts.values().any(|h| runs(h, id));
        if !free || !nowhere || !self.nodes[n].manager || self.nodes[n].asleep {
            return;
        }
        let host = self.hosts.get_mut(&(n as u64 + 1)).unwrap();
        if let Some(l) = host.machines.get_mut(&id).filter(|l| !l.identity.starts_with("mine-") && !l.marked && matches!(l.state, State::Off { .. })) {
            l.state = State::Running { until: None };
            host.ready.remove(&id);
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
        // Half of them are not coming back.
        let leave = (self.leaves.is_some() && self.t.is_multiple_of(2)).then(|| "ana".to_string());
        if let Some(p) = core.plan_for(now, leave.is_some())
            && let Ok(say) = core.start_emptying(&p.id, &yes(true), leave, now)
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
        // What the drive forgot was given, and nothing else is until it has ended.
        if self.drive.as_ref().and_then(|d| d.forgot).is_some_and(|t| self.t < t + DOUBT) {
            return None;
        }
        let (me, last) = (n as u64 + 1, self.nodes.iter().filter(|x| x.of == self.nodes[n].of).max_by_key(|x| x.applied)?);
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
        // What it had read, as another node may have written since.
        let m = self.nodes[n].ha.as_ref()?.known(id)?;
        let x: crate::model::Maintenance = serde_json::from_str(&records.get(&format!("ha-maint-{me}"))?.value).unwrap();
        // Its node was gone.
        let excused = m.note.contains("stopped answering");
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
            if self.majority(l) && self.behind != Some(l) && self.leader != Some(l) {
                self.begins(l);
            }
        }
        if let Some(l) = self.leader {
            for o in (0..self.nodes.len()).filter(|o| self.linked(l, *o)).collect::<Vec<_>>() {
                if self.nodes[o].applied < self.last() {
                    let wait = self.delay(o);
                    self.at(wait, Ev::Applied(o, self.last()));
                }
            }
        }
        if self.leaves.is_some() {
            self.change_members();
        }
    }

    // ---- Nodes that leave for ever ----

    /// What the leader does by itself, a step each time, and what the removed ones learn. Nothing puts them in order.
    fn change_members(&mut self) {
        let votes_first = self.leaves.as_mut().is_some_and(|rng| rng.one_in(2));
        if votes_first {
            self.change_votes();
        }
        self.learn_removals();
        if !votes_first {
            self.change_votes();
        }
    }

    fn learn_removals(&mut self) {
        for n in 0..self.nodes.len() {
            let x = &self.nodes[n];
            if x.of != self.active || x.out || x.buried || self.unaware.contains(&n) {
                continue;
            }
            let me = |x: &Node| x.gone.contains(&(n as u64 + 1));
            let told = (0..self.nodes.len()).any(|o| {
                let y = &self.nodes[o];
                // It asks the ones that it knows, and the only one of a new cluster knows nobody else.
                let says = o != n && x.data.nodes.contains_key(&(o as u64 + 1)) && !y.out && !self.unaware.contains(&o) && self.reaches(n, o) && me(y);
                // If each one takes the other for removed, the newer cluster stays.
                says && if y.of == x.of { !self.voters.contains(&n) } else { !x.gone.contains(&(o as u64 + 1)) || y.of > x.of }
            });
            if told || me(x) && !self.voters.contains(&n) {
                self.say(|| format!("n{} learns that it was removed", n + 1));
                self.nodes[n].out = true;
                if self.leader == Some(n) {
                    self.leader = None;
                }
                if let Some(rng) = &mut self.leaves
                    && !rng.one_in(3)
                {
                    let wait = rng.range(5_000, 120_000);
                    self.at(wait, Ev::Rejoin(n));
                }
            }
        }
    }

    fn change_votes(&mut self) {
        let Some(l) = self.leader.filter(|l| self.majority(*l) && !self.stuck && self.behind != Some(*l)) else { return };
        if self.unaware.contains(&l) {
            // It sees one in the list that is not a member. One that knows that it was removed takes nothing.
            let back = self.nodes[l].data.nodes.keys().map(|id| *id as usize - 1).find(|n| !self.voters.contains(n) && self.linked(l, *n) && !self.nodes[*n].buried);
            if let Some(n) = back {
                self.say(|| format!("n{} gives its vote back to n{}", l + 1, n + 1));
                self.voters.insert(n);
                self.taken_back += 1;
            }
            return;
        }
        let gone = self.nodes[l].data.gone();
        let Some(n) = self.voters.iter().copied().find(|v| gone.iter().any(|g| g.id == *v as u64 + 1)) else { return };
        if self.broken == Some(Broken::NobodyGoesOn) && gone.iter().find(|g| g.id == n as u64 + 1).is_some_and(|g| g.by != format!("n{l}")) {
            return;
        }
        // Agreed by both: with its vote, which it already has, and without it.
        let left: Vec<usize> = self.voters.iter().copied().filter(|v| *v != n).collect();
        if left.iter().filter(|v| self.linked(l, **v)).count() * 2 > left.len() {
            self.say(|| format!("n{} no longer votes", n + 1));
            self.voters.remove(&n);
            if l == n {
                self.leader = None;
            }
        }
    }

    /// Somebody asks for any node to leave: one that is off or, as they do not look, one that works.
    fn leave(&mut self) {
        let Some(mut rng) = self.leaves.take() else { return };
        let all: Vec<usize> = self.members().collect();
        for _ in 0..rng.range(1, 2) {
            let n = all[rng.range(0, all.len() as u64 - 1) as usize];
            self.take_out(n);
        }
        if !self.calm {
            let wait = rng.range(3_000, 60_000);
            self.at(wait, Ev::Leave);
        }
        self.leaves = Some(rng);
    }

    fn take_out(&mut self, n: usize) {
        let Some(l) = self.leader.filter(|l| self.majority(*l) && !self.stuck && self.behind != Some(*l) && !self.unaware.contains(l)) else { return };
        if self.voters.iter().any(|v| self.unaware.contains(v) && self.linked(l, *v)) {
            return;
        }
        self.apply(l, self.last());
        if self.judge(l, n).is_some() {
            return;
        }
        let command = self.nodes[l].data.remove(n as u64 + 1, &format!("n{l}"), self.t / 1_000).unwrap();
        self.append(l, Command::Maintenance { node: n as u64 + 1, active: true });
        let wait = self.delay(l);
        self.at(wait, Ev::Removed(l, n, command));
    }

    fn judge(&self, l: usize, n: usize) -> Option<String> {
        let (x, now) = (&self.nodes[l], self.clock(l));
        let held = |c: &oxhive_cluster::model::Lease| now < x.seen.get(&c.vm).map_or(0, |(_, t)| *t) + c.wait().as_millis() as u64;
        let voters = self.voters.iter().map(|v| *v as u64 + 1).collect();
        x.data.removal(n as u64 + 1, &voters, |id| self.linked(l, id as usize - 1), held).refused
    }

    fn write_removal(&mut self, l: usize, n: usize, command: Command) {
        if self.stuck || self.leader != Some(l) || !self.majority(l) || self.behind == Some(l) {
            if self.rng.one_in(2) {
                self.at(5_000, Ev::LateCommit(self.active, command));
            }
            return;
        }
        self.apply(l, self.last());
        let command = match command {
            Command::Record { .. } if self.broken == Some(Broken::NotJudgedAgain) => self.nodes[l].data.remove(n as u64 + 1, &format!("n{l}"), self.t / 1_000).unwrap(),
            c => c,
        };
        let before = self.nodes[l].data.gone().len();
        self.append(l, command);
        let gone = self.nodes[l].data.gone();
        if gone.len() == before {
            return;
        }
        self.removed += 1;
        let left: Vec<usize> = self.voters.iter().copied().filter(|v| !gone.iter().any(|g| g.id == *v as u64 + 1)).collect();
        // One may have failed since it was judged; two did not.
        if left.is_empty() || (left.iter().filter(|v| self.linked(l, **v)).count() + 1) * 2 <= left.len() {
            self.wrong.get_or_insert(format!("removing n{} leaves {left:?} without a majority", n + 1));
        }
    }

    /// Its machines and what it knows of them stay; the rest is of another node.
    fn rejoin(&mut self, n: usize) {
        self.turn_to_last();
        let x = &self.nodes[n];
        let leader = self.leader.filter(|l| self.majority(*l) && !self.stuck && self.behind != Some(*l) && !self.unaware.contains(l));
        if x.buried || !x.out {
            return;
        }
        let Some(l) = leader.filter(|l| self.sides[*l] == self.sides[n] && x.up && !x.asleep && x.manager && !self.dying.keys().any(|(h, _)| *h == n) && !self.hosts[&(n as u64 + 1)].machines.values().any(|l| l.state == State::Moving)) else {
            return self.at(7_000, Ev::Rejoin(n));
        };
        let new = self.nodes.len();
        let spec = NodeSpec {
            name: format!("n{}", new + 1),
            address: format!("n{new}:1"),
            domain: "a".into(),
            capacity: oxhive_cluster::model::Capacity { cpus: 8, memory_mib: 1000 },
        };
        self.numbers.insert(self.last() + 1, new as u64 + 1);
        self.append(l, Command::Register { data: spec, key: PublicKey([new as u8; 32]) });
        self.say(|| format!("n{} comes in again as n{}", n + 1, new + 1));
        let host = std::mem::take(self.hosts.get_mut(&(n as u64 + 1)).unwrap());
        self.hosts.insert(new as u64 + 1, host);
        let (rate, boot) = (self.nodes[n].rate, self.nodes[n].boot);
        let x = Node {
            id: new as u64 + 1,
            rate,
            boot,
            up: true,
            cluster: true,
            manager: true,
            data: self.nodes[l].data.clone(),
            gone: self.nodes[l].gone.clone(),
            applied: self.nodes[l].applied,
            of: self.active,
            watched: std::mem::take(&mut self.nodes[n].watched),
            ..Default::default()
        };
        self.bury(n);
        self.nodes.push(x);
        let now = self.clock(new);
        let seen = self.nodes[new].data.leases.iter().map(|(k, c)| (k.clone(), (c.renewed, now))).collect();
        self.nodes[new].seen = seen;
        self.sides.push(self.sides[n]);
        self.voters.insert(new);
        self.rejoined += 1;
        self.ha_up(new);
        self.set_deadlines(new);
        self.at(1, Ev::Sign(new));
    }

    fn bury(&mut self, n: usize) {
        let x = &mut self.nodes[n];
        (x.up, x.ha, x.cluster, x.manager, x.buried, x.out) = (false, None, false, false, true, true);
        x.ha_life += 1;
        x.cluster_life += 1;
        x.manager_life += 1;
    }

    /// The others do not answer, and somebody believes them lost.
    fn alone(&mut self) {
        let Some(mut rng) = self.leaves.take() else { return };
        let left: Vec<usize> = self.members().filter(|n| self.nodes[*n].up && !self.nodes[*n].asleep && self.nodes[*n].cluster && !self.majority(*n) && !self.unaware.contains(n)
            // It is refused if its log says that it was removed.
            && !self.nodes[*n].data.gone().iter().any(|g| g.id == *n as u64 + 1)).collect();
        if self.groups.len() > 1 || self.calm || left.is_empty() {
            if !self.calm && self.groups.len() == 1 {
                self.at(1_000, Ev::Alone);
            }
            self.leaves = Some(rng);
            return;
        }
        self.go_on_alone(left[rng.range(0, left.len() as u64 - 1) as usize]);
        self.leaves = Some(rng);
    }

    fn go_on_alone(&mut self, n: usize) {
        let voters: Vec<usize> = self.voters.iter().copied().filter(|v| *v != n).collect();
        for v in voters {
            if let Some(Command::Record { key, value, expect }) = self.nodes[n].data.remove(v as u64 + 1, "ana", self.t / 1_000) {
                let index = self.nodes[n].applied + 1;
                self.nodes[n].data.apply(index, &Command::Record { key, value, expect }, &BTreeSet::new());
            }
        }
        self.nodes[n].gone = self.nodes[n].data.gone().into_iter().map(|g| g.id).collect();
        self.say(|| format!("n{} goes on alone", n + 1));
        self.begin(n);
    }

    /// One that was removed begins a cluster of one, which knows nothing of the other.
    fn begin_again(&mut self, n: usize) {
        let x = &mut self.nodes[n];
        x.data.nodes.retain(|id, _| *id == n as u64 + 1);
        x.data.nodes.values_mut().for_each(|i| i.maintenance = false);
        x.data.leases.clear();
        x.data.records.clear();
        x.gone.clear();
        x.seen.clear();
        self.begin(n);
    }

    fn begin(&mut self, n: usize) {
        let base = if self.broken == Some(Broken::SameNumbers) { self.nodes[n].applied } else { self.last() + 1_000_000 };
        let of = self.groups.len();
        self.groups.push(Group { base, voters: [n].into(), leader: Some(n), ..Default::default() });
        // It was stopped to do it: what was on its way to it is lost, and its numbers are of another log.
        let to_it = |e: &Ev| match e {
            Ev::AtLeader(_, l) | Ev::Commit(_, l, _) | Ev::Removed(l, ..) | Ev::Applied(l, _) => *l == n,
            Ev::Back(op, ..) => op.node == n,
            _ => false,
        };
        self.queue.retain(|_, e| !to_it(e));
        self.nodes[n].frozen.retain(|e| !to_it(e));
        self.nodes[n].cluster_life += 1;
        self.nodes[n].ha_life += 1;
        (self.nodes[n].of, self.nodes[n].applied, self.nodes[n].out) = (of, base, false);
        let now = self.clock(n);
        self.nodes[n].seen.values_mut().for_each(|(_, at)| *at = now);
        self.turn_to(of);
        self.ha_up(n);
    }

    /// Everything is repaired. From here on it has to sort itself out.
    fn repair(&mut self) {
        self.calm = true;
        self.sides.fill(0);
        self.drive.iter_mut().for_each(|d| d.reach = [true; 2]);
        for n in (0..self.nodes.len()).filter(|n| !self.nodes[*n].buried).collect::<Vec<_>>() {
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
            Ev::Launch(op, ..) => Some(op.node),
            Ev::AtLeader(_, l) | Ev::Commit(_, l, _) | Ev::Removed(l, ..) => Some(*l),
            _ => None,
        }
    }

    fn handle(&mut self, ev: Ev) {
        let asleep = match &ev {
            Ev::Answer(id, _) | Ev::Timeout(id) => self.pending.get(id).map(|p| p.0),
            e => Self::node_of(e),
        };
        if self.groups.len() > 1 {
            self.turn_to(asleep.map_or(self.groups.len() - 1, |n| self.nodes[n].of));
        }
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
            Ev::LateCommit(group, c) => {
                self.turn_to(group);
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
            Ev::Elect => {
                for g in 0..self.groups.len() {
                    self.turn_to(g);
                    self.elect();
                }
                self.at(400, Ev::Elect);
            }
            Ev::Leave => self.leave(),
            Ev::Removed(l, n, c) => self.write_removal(l, n, c),
            Ev::Rejoin(n) => self.rejoin(n),
            Ev::Alone => self.alone(),
            Ev::Sign(n) => self.sign(n),
            Ev::Launch(op, life, seen) => self.launch(op, life, seen),
            Ev::Fault => self.fault(),
            Ev::Heal => self.sides.fill(0),
            Ev::DriveBack => self.drive.iter_mut().for_each(|d| d.reach = [true; 2]),
            Ev::HostUp(n) => {
                if !self.nodes[n].up && !self.nodes[n].buried {
                    self.nodes[n].up = true;
                    if self.leaves.is_some() {
                        self.at(1, Ev::Sign(n));
                    }
                    let since = self.rng.range(0, 100_000);
                    self.nodes[n].boot = (self.t, since);
                    self.nodes[n].watched.clear();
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
            Ev::ManagerUp(n) => {
                if self.nodes[n].up && !self.nodes[n].manager {
                    self.nodes[n].manager = true;
                    let now = self.clock(n);
                    self.hosts.get_mut(&(n as u64 + 1)).unwrap().adopt(now);
                }
            }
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
            Ev::Rules => self.write_rules(),
            Ev::Wish => self.ask_a_move(),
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
            let slow = matches!(self.broken, Some(Broken::NobodyGoesOn | Broken::SameNumbers));
            if self.calm && (self.broken.is_some() && !slow || self.weak.is_some()) {
                // Only the damage matters.
                return Ok(());
            }
            if self.calm && t > next {
                next += 10_000;
                self.turn_to_last();
                if alone < 4 {
                    self.look_there();
                    let left = self.nobody_starts();
                    alone = if left.is_none() { alone + 1 } else { 0 };
                    if let Some(e) = left.filter(|_| t > ALONE_UNTIL) {
                        return Err(e);
                    }
                } else {
                    good = if self.settled().is_ok() { good + 1 } else { 0 };
                    if good == 4 {
                        let data = &self.nodes[self.first()].data;
                        let off = (1..=MACHINES).filter(|id| data.records.contains_key(&machine_key(*id)) && self.copies(*id).is_empty() && !self.could(data, *id));
                        let off = off.count() as u64;
                        self.kept_off += if self.rules.is_some() { off } else { 0 };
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

    /// A person reads which machines wait for one, and goes to the node to see that they are off.
    fn look_there(&mut self) {
        let Some(n) = self.members().find(|n| self.nodes[*n].ha.is_some() && self.voters.contains(n)) else { return };
        let (core, now) = (self.nodes[n].ha.as_ref().unwrap(), self.clock(n));
        let off = |id: u32| !self.hosts.values().any(|h| runs(h, id));
        let waiting = core.status(now).machines.into_iter().filter_map(|m| Some((m.id, m.left_on?))).filter(|(id, _)| off(*id));
        let says: Vec<_> = waiting.filter_map(|(id, node)| core.start_elsewhere(id, node, "ana", now).ok()).collect();
        for s in says {
            self.ask(n, Action::Shared(s));
        }
    }

    fn tidy(&mut self) {
        let Some(n) = self.members().find(|n| self.nodes[*n].ha.is_some() && self.voters.contains(n)) else { return };
        let mut says = vec![];
        let core = self.nodes[n].ha.as_ref().unwrap();
        for node in 1..=self.nodes.len() as u64 {
            says.extend(core.stop_maintenance(node));
        }
        for m in core.status(0).machines {
            // It was not protected yet when its node was removed.
            if !m.record.armed && !m.record.leaving && m.record.target.is_some_and(|t| self.nodes[n].gone.contains(&t)) {
                says.extend(core.unprotect_request(m.id));
            } else if m.record.gave_up || m.record.wanted == Wanted::Stopped && !m.record.leaving {
                says.extend(core.want(m.id, Wanted::Running));
            }
        }
        for s in says {
            self.ask(n, Action::Shared(s));
        }
    }

    /// Its maintenance has begun, with the flag or still without it.
    fn emptied(&self, n: u64) -> bool {
        self.nodes[self.first()].data.records.get(&format!("ha-maint-{n}")).is_some_and(|r| !r.value.contains("\"ending\""))
    }

    /// Its node cannot leave it to the others while it does not reach its storage, but it says so. With a mark it could.
    fn left_off(&self, id: u32, m: &Machine) -> bool {
        let without = |t: u64| {
            let h = &self.hosts[&t];
            h.cannot.contains_key(&id) && h.machines.get(&id).is_some_and(|l| matches!(l.state, State::Off { .. }) && !(l.marked && l.epoch > m.floor))
        };
        !m.armed && m.target.is_some_and(without) && m.note.contains("no node may start it")
    }

    /// Whether some node could have it, for all that this knows.
    fn could(&self, data: &Data, id: u32) -> bool {
        let may = |n: u64| !self.hosts[&n].cannot.contains_key(&id) && !taken(&self.hosts[&n], id) && self.forbidden(data, id, n, 0).is_none();
        data.present().values().any(|n| !n.maintenance && !self.emptied(n.id) && may(n.id))
    }

    /// It was found running where the record did not say it, so it is paused there until a person decides. One that comes in again has another
    /// number, and cannot know that the record speaks of what it was before.
    fn waits_for_a_person(&self, id: u32) -> bool {
        self.copies(id).is_empty() && self.hosts.values().any(|h| h.machines.get(&id).is_some_and(|l| l.held && l.identity == format!("uuid-{id}")))
    }

    /// A protected machine that should run and does not, although some node could have it.
    fn nobody_starts(&self) -> Option<String> {
        let data = &self.nodes[self.first()].data;
        (1..=MACHINES).find_map(|id| {
            let m: Machine = serde_json::from_str(&data.records.get(&machine_key(id))?.value).unwrap();
            let on = self.copies(id);
            let wanted = m.wanted == Wanted::Running && !m.gave_up && !m.leaving && self.could(data, id);
            (wanted && !self.left_off(id, &m) && !self.waits_for_a_person(id) && on.len() != 1).then(|| format!("nobody starts machine {id}: on {on:?}, {m:?}"))
        })
    }

    /// With everything repaired, what is protected runs, and what was asked for is done.
    fn settled(&self) -> Result<(), String> {
        let data = &self.nodes[self.first()].data;
        if let Some(n) = data.gone().iter().find(|g| self.voters.contains(&(g.id as usize - 1))) {
            return Err(format!("{} was removed and still votes", n.name));
        }
        // One that was to leave and is the only one that votes stays in it, and says so.
        let alone = |id: u64| self.voters.len() == 1 && data.records.get(&maintenance_key(id)).is_some_and(|r| r.value.contains("is the only one that votes"));
        if let Some((_, n)) = data.present().iter().find(|(id, n)| n.maintenance && !alone(**id)) {
            return Err(format!("{} is still in maintenance", n.data.name));
        }
        if let Some(n) = data.present().into_keys().find(|n| self.emptied(*n)) {
            return Err(format!("n{n} is still being emptied"));
        }
        for id in 1..=MACHINES {
            let Some(r) = data.records.get(&machine_key(id)) else { continue };
            let m: Machine = serde_json::from_str(&r.value).unwrap();
            let on = self.copies(id);
            if self.left_off(id, &m) || self.waits_for_a_person(id) || (self.rules.is_some() || self.leaves.is_some() || self.drive.is_some()) && on.is_empty() && !self.could(data, id) {
                continue;
            }
            if m.leaving || !m.armed || m.left.is_some() && m.running.is_some() || m.wanted == Wanted::Running && on.len() != 1 {
                let there: Vec<_> = self.hosts.iter().map(|(n, h)| format!("n{n}: {:?}, cannot {:?}", h.machines.get(&id), h.cannot.get(&id))).collect();
                return Err(format!("machine {id} did not settle: on {on:?}, {m:?}. {}", there.join("; ")));
            }
        }
        Ok(())
    }
}

fn story(seed: u64, broken: Option<Broken>, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    run(World::new(seed, broken, weak, trace))
}

/// Of two nodes with a drive.
fn paired(seed: u64, broken: Option<Broken>, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    run(World::of(seed, broken, weak, trace, true))
}

/// The same with rules between machines, that change as it goes on.
fn ruled(seed: u64, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    let mut w = World::new(seed, None, weak, trace);
    w.rules = Some(Rng(seed ^ 0x5eed));
    w.at(2_000, Ev::Rules);
    run(w)
}

/// And with people who ask for moves all the time.
fn wished(seed: u64, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    let mut w = World::new(seed, None, weak, trace);
    (w.rules, w.wishes) = (Some(Rng(seed ^ 0x5eed)), Some(Rng(seed ^ 0xa11a)));
    w.at(2_000, Ev::Rules);
    w.at(26_000, Ev::Wish);
    run(w)
}

/// And with guards that do not let go when they are asked, but later.
fn held(seed: u64, weak: Option<Weak>, trace: bool) -> (World, Result<(), String>) {
    let mut w = World::new(seed, None, weak, trace);
    (w.wishes, w.guards) = (Some(Rng(seed ^ 0xa11a)), Some(Rng(seed ^ 0x6a4d)));
    w.at(26_000, Ev::Wish);
    run(w)
}

/// The same, and some take up to two minutes to start.
fn slowly(seed: u64) -> (World, Result<(), String>) {
    let (mut w, mut rng) = (World::new(seed, None, None, false), Rng(seed ^ 0x510e));
    for h in w.hosts.values_mut() {
        h.slow = (1..=MACHINES).filter(|_| rng.one_in(2)).map(|m| (m, 0)).collect();
        h.slow.values_mut().for_each(|t| *t = rng.range(5_000, 120_000));
    }
    run(w)
}

/// And with nodes that leave for ever, that come in again and that go on alone.
fn leaving(seed: u64, broken: Option<Broken>, trace: bool) -> (World, Result<(), String>) {
    let mut w = World::new(seed, broken, None, trace);
    let mut rng = Rng(seed ^ 0x1eaf);
    if broken.is_none() {
        w.unaware = w.old.clone();
    } else {
        w.old.clear();
    }
    w.at(rng.range(26_000, 100_000), Ev::Leave);
    if rng.one_in(2) {
        w.at(rng.range(30_000, 200_000), Ev::Alone);
    }
    w.leaves = Some(rng);
    (0..w.nodes.len()).for_each(|n| w.at(1, Ev::Sign(n)));
    run(w)
}

fn run(mut w: World) -> (World, Result<(), String>) {
    let r = w.run();
    (w, r)
}

/// Runs `count` seeds on all processors, until `stop` says so.
fn many(count: u64, broken: Option<Broken>, weak: Option<Weak>, stop: impl Fn(u64, World, Result<(), String>) -> bool + Sync) {
    each(count, |seed| story(seed, broken, weak, false), stop)
}

fn each(count: u64, story: impl Fn(u64) -> (World, Result<(), String>) + Sync, stop: impl Fn(u64, World, Result<(), String>) -> bool + Sync) {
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
                    let (w, r) = story(seed);
                    if stop(seed, w, r) {
                        next.store(last, Ordering::Relaxed);
                    }
                }
            });
        }
    });
}

#[test]
fn nodes_that_leave_for_ever_cost_no_machine() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2_000);
    let failed = std::sync::Mutex::new(vec![]);
    let sums = std::sync::Mutex::new([0; 6]);
    let paused = AtomicU64::new(0);
    each(count, |seed| leaving(seed, None, false), |seed, w, r| {
        paused.fetch_add((1..=MACHINES).filter(|id| w.waits_for_a_person(*id)).count() as u64, Ordering::Relaxed);
        let new = [w.starts, w.removed, w.rejoined, w.taken_back, w.not_ours, w.groups.len() as u64 - 1];
        sums.lock().unwrap().iter_mut().zip(new).for_each(|(a, b)| *a += b);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let trace = leaving(*seed, None, true).0.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    let sums = sums.into_inner().unwrap();
    println!("{count} seeds: starts, removals, came in again, vote given back, waited for another cluster, went on alone: {sums:?}");
    // It takes that a node comes in again with a machine running that was being let go just when it left.
    let paused = paused.into_inner();
    println!("paused until a person decides: {paused}");
    assert!(paused * 100 <= count.max(100), "{paused} of {count}");
    assert!(count < 1000 || sums.iter().all(|n| *n > 0), "a part of this never happens: {sums:?}");
}

/// Five nodes, the protected machines on the first one, and nobody who leaves by chance.
fn leavers() -> World {
    let mut w = quiet();
    w.leaves = Some(Rng(5));
    (0..5).for_each(|n| w.at(1, Ev::Sign(n)));
    w
}

impl World {
    /// For so long, with a look at everything after each thing that happens.
    fn watched(&mut self, ms: u64) {
        let end = self.t + ms;
        while self.queue.first_key_value().is_some_and(|((t, _), _)| *t < end) {
            let next = self.queue.first_key_value().unwrap().0.0;
            // Only those of the story come in again.
            self.queue.retain(|(t, _), e| *t > next || !matches!(e, Ev::Rejoin(_)));
            if self.queue.first_key_value().is_none_or(|((t, _), _)| *t >= end) {
                break;
            }
            let ((t, _), ev) = self.queue.pop_first().unwrap();
            self.t = t;
            self.handle(ev);
            let twice = (1..=EXTRA).find(|id| self.copies(*id).len() > 1).map(|id| format!("machine {id} runs at once on {:?}", self.copies(id)));
            if let Some(e) = self.wrong.take().or_else(|| self.harmed()).or(twice) {
                let l = self.trace.as_ref().unwrap();
                panic!("{e}\n{}", l[l.len().saturating_sub(80)..].join("\n"));
            }
        }
        self.t = end;
    }

    fn lead(&mut self, l: usize) {
        self.turn_to(self.nodes[l].of);
        assert!(self.majority(l));
        self.leader = Some(l);
    }

    fn off(&mut self, n: usize) {
        self.crash(n);
        self.turn_to(self.nodes[n].of);
        if self.leader == Some(n) {
            self.leader = None;
        }
    }

    /// The cluster of that node takes the other one out.
    fn remove(&mut self, by: usize, n: usize) {
        self.lead(by);
        self.take_out(n);
    }

    fn voters_of(&mut self, n: usize) -> Vec<usize> {
        self.turn_to(self.nodes[n].of);
        self.voters.iter().copied().collect()
    }

    fn on(&self) -> Vec<Vec<u64>> {
        (1..=MACHINES).map(|id| self.copies(id)).collect()
    }

    fn all_elsewhere(&self, n: u64) -> bool {
        self.on().iter().all(|l| l.len() == 1 && l[0] != n)
    }
}

/// The first node is cut off with its machines, is removed meanwhile, and the network returns.
fn removed_while_cut() -> World {
    let mut w = leavers();
    w.hosts.get_mut(&1).unwrap().machines.insert(EXTRA, Local { state: State::Running { until: None }, ..machine(EXTRA, 100) });
    w.sides[0] = 1;
    w.watched(3_000);
    w.remove(1, 0);
    w.watched(6_000);
    assert_eq!(w.voters_of(1), [1, 2, 3, 4]);
    // Its leases last the same as without removing it.
    assert_eq!(w.on(), vec![vec![1]; 4], "they still run on it, and nowhere else");
    w.watched(60_000);
    assert!(w.all_elsewhere(1), "{:?}", w.on());
    assert!(!w.nodes[0].out, "nobody could tell it");
    w.sides.fill(0);
    w.watched(20_000);
    assert!(w.nodes[0].out);
    assert!(w.all_elsewhere(1), "{:?}", w.on());
    assert_eq!(w.copies(EXTRA), [1], "what is not protected goes on");
    w
}

#[test]
fn one_that_is_removed_during_a_cut_returns_to_nothing() {
    let mut w = removed_while_cut();
    w.off(0);
    w.at(1, Ev::HostUp(0));
    w.watched(60_000);
    assert!(w.nodes[0].out && w.all_elsewhere(1), "nor after it restarts: {:?}", w.on());
}

#[test]
fn one_that_was_removed_comes_in_as_another() {
    let mut w = removed_while_cut();
    while !w.nodes[0].buried {
        w.rejoin(0);
        w.watched(1_000);
    }
    w.watched(60_000);
    assert_eq!(w.voters_of(1), [1, 2, 3, 4, 5]);
    assert_eq!(w.copies(EXTRA), [6], "with its machine");
    assert_eq!(w.settled(), Ok(()));
    // It takes its part as any other: it leads, and takes out one that has no machine.
    let idle = (2..=5).find(|n| w.on().iter().all(|l| l[0] != *n)).map(|n| n as usize - 1);
    if let Some(n) = idle {
        w.remove(5, n);
        w.watched(20_000);
        assert!(w.nodes[n].out && !w.voters_of(5).contains(&n));
    }
    w.watched(20_000);
    assert_eq!(w.settled(), Ok(()));
}

/// The signs of another cluster that no longer change stop nobody for ever, although the node is restarted while it waits.
#[test]
fn a_restarted_node_does_not_wait_for_ever_for_another_cluster() {
    let mut w = leavers();
    w.groups.push(Group::default());
    w.signs.insert((1, 1), w.t);
    // It has been on for much longer than it will have been after it.
    w.nodes[2].boot.1 += 1 << 40;
    assert!(w.elsewhere(2, 1).is_some());
    w.off(2);
    w.t += 1_000;
    w.handle(Ev::HostUp(2));
    assert!(w.elsewhere(2, 1).is_some(), "it waits as at first");
    w.t += STILL + 2_000;
    assert_eq!(w.elsewhere(2, 1), None);
}

/// While it is moved it has no lease, and if its node left then nobody would start it.
#[test]
fn a_node_does_not_leave_in_the_middle_of_a_move() {
    let mut w = leavers();
    w.prompt = true;
    let mut seen = 0;
    // The second one leaves alone the node that it had gone to.
    for (from, to) in [(1, 2), (2, 3)] {
        let end = w.t + 200_000;
        while !(w.copies(1) == [to] && w.record(1).armed && w.record(1).running.is_some()) {
            assert!(w.t < end, "{:?}", w.record(1));
            // A move may fail, and is asked again.
            let n = from as usize - 1;
            if let Ok(say) = w.nodes[n].ha.as_ref().unwrap().move_to(1, to, &yes(false), "ana", w.clock(n)) {
                w.ask(n, Action::Shared(say));
            }
            w.watched(20);
            let Some(l) = w.leader.filter(|_| from == 2) else { continue };
            let data = &w.nodes[l].data;
            let m: Machine = serde_json::from_str(&data.records["ha-vm-1"].value).unwrap();
            if m.target == Some(2) && !m.armed && !data.leases.get("ha-vm-1").is_some_and(|l| l.node == 2) {
                seen += 1;
                assert!(w.judge(l, 1).is_some_and(|e| e.contains("being moved")), "{:?}", w.judge(l, 1));
            }
        }
        w.watched(5_000);
    }
    assert!(seen > 0, "it proves nothing");
    w.watched(25_000);
    assert_eq!(w.judge(w.leader.unwrap(), 1), None, "it is empty");
}

/// As soon as it is protected, before anything says that it runs.
#[test]
fn a_node_does_not_leave_just_after_protecting_a_machine() {
    let mut w = leavers();
    w.prompt = true;
    w.hosts.get_mut(&3).unwrap().machines.insert(EXTRA, Local { state: State::Running { until: None }, ..machine(EXTRA, 100) });
    w.watched(5_000);
    assert_eq!(w.judge(w.leader.unwrap(), 2), None, "it has nothing protected");
    let say = w.nodes[2].ha.as_ref().unwrap().protect(EXTRA, 0, w.clock(2)).unwrap();
    w.ask(2, Action::Shared(say));
    let (end, mut seen) = (w.t + 60_000, 0);
    loop {
        w.watched(20);
        let l = w.leader.unwrap();
        let Some(r) = w.nodes[l].data.records.get(&machine_key(EXTRA)) else { continue };
        let m: Machine = serde_json::from_str(&r.value).unwrap();
        if m.armed && m.running.is_some() {
            break;
        }
        assert!(w.t < end, "{m:?}");
        seen += 1;
        assert!(w.judge(l, 2).is_some(), "{m:?}");
    }
    assert!(seen > 0, "it proves nothing");
}

/// To be moved it has to lose its deadline first. If it does not in time it is not moved, and it goes on protected where it was.
#[test]
fn one_that_is_not_let_go_is_not_moved_and_goes_on() {
    let mut w = leavers();
    w.prompt = true;
    w.hosts.get_mut(&1).unwrap().held_fast.insert(1);
    let ask = |w: &mut World| {
        let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
        w.ask(0, Action::Shared(say));
    };
    let before = w.starts;
    ask(&mut w);
    let end = w.t + 60_000;
    while !w.record(1).wish.is_some_and(|x| x.state == Progress::Failed) {
        assert!(w.t < end, "{}", w.told(1));
        w.until(w.t + 10);
        assert_eq!(w.copies(1), [1], "{}", w.told(1));
    }
    assert!(w.record(1).wish.unwrap().why.contains("did not answer in time"), "{:?}", w.record(1));
    for _ in 0..600 {
        w.until(w.t + 100);
        assert_eq!(w.copies(1), [1], "{}", w.told(1));
    }
    assert!(w.record(1).armed && w.record(1).moving.is_none() && w.starts == before, "{}", w.told(1));
    w.hosts.get_mut(&1).unwrap().held_fast.clear();
    ask(&mut w);
    let end = w.t + 120_000;
    while w.copies(1) != [2] {
        assert!(w.t < end, "{}", w.told(1));
        w.until(w.t + 10);
    }
    // Its own protection is as good as before: its node dies, and another one starts it.
    w.until(w.t + 60_000);
    assert!(w.record(1).armed, "{}", w.told(1));
    w.crash(1);
    w.until(w.t + 120_000);
    assert!(w.copies(1).len() == 1 && w.copies(1) != [2], "{}", w.told(1));
}

/// Its node dies in the middle of a move, and is removed then. Nobody starts it, and every node says why.
#[test]
fn one_without_a_deadline_on_a_lost_node_waits_for_a_person_and_says_so() {
    let mut w = leavers();
    w.prompt = true;
    let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
    w.ask(0, Action::Shared(say));
    let end = w.t + 60_000;
    while !(w.record(1).moving.is_some() && !w.record(1).armed) {
        assert!(w.t < end, "{:?}", w.record(1));
        w.watched(1);
    }
    let order = |w: &World, n: usize| w.nodes[n].ha.as_ref().unwrap().start_elsewhere(1, 1, "ana", w.clock(n));
    assert!(order(&w, 1).unwrap_err().contains("n1 answers"));
    w.off(0);
    w.lead(1);
    w.watched(1_000);
    assert!(order(&w, 1).is_err(), "it may only be late");
    let told = |w: &World, since: &str| {
        for n in 1..5 {
            let s = w.nodes[n].ha.as_ref().unwrap().status(w.clock(n));
            let m = s.machines.iter().find(|m| m.id == 1).unwrap();
            assert!(m.left_on == Some(1) && m.text.contains(since), "n{}: {}", n + 1, m.text);
            assert_eq!(s.warnings.iter().filter(|x| x.contains("(1)") && x.contains(since)).count(), 1, "{:?}", s.warnings);
            assert!(s.machines.iter().filter(|m| m.id != 1).all(|m| m.left_on.is_none()));
        }
    };
    w.watched(40_000);
    told(&w, "since n1 stopped answering");
    w.remove(1, 0);
    w.watched(20_000);
    assert!(w.copies(1).is_empty(), "{:?}", w.record(1));
    told(&w, "since n1 was removed from the cluster");
    assert!(w.nodes[1].ha.as_ref().unwrap().start_elsewhere(1, 3, "ana", w.clock(1)).is_err(), "it was not there");
    // Somebody has looked.
    let say = order(&w, 1).unwrap();
    w.ask(1, Action::Shared(say));
    w.watched(60_000);
    let m = w.record(1);
    assert!(m.armed && m.running.is_some() && w.copies(1).len() == 1 && w.copies(1) != [1], "{:?} {m:?}", w.copies(1));
    assert!(order(&w, 1).is_err(), "it waits for nobody now");
}

/// The first node is cut off while machine 1 is being moved to the second one, so it has no deadline there.
fn cut_without_a_deadline(weak: Option<Weak>) -> World {
    let mut w = leavers();
    w.prompt = true;
    w.weak = weak;
    w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
    let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
    w.ask(0, Action::Shared(say));
    let end = w.t + 60_000;
    while w.record(1).armed || !matches!(w.hosts[&1].machines[&1].state, State::Running { until: None } | State::Moving) {
        assert!(w.t < end, "{:?}", w.record(1));
        w.watched(1);
    }
    w.sides[0] = 1;
    w.lead(1);
    w.watched(60_000);
    assert_eq!(w.copies(1), [1], "without anybody saying anything there is only that one");
    w
}

/// It ends while it is being moved: whoever asked for it reads why, and it starts again.
#[test]
fn one_that_ends_while_it_is_moved_says_why() {
    let mut w = leavers();
    let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
    w.ask(0, Action::Shared(say));
    let end = w.t + 60_000;
    while w.hosts[&1].machines[&1].state != State::Moving {
        assert!(w.t < end, "{:?}", w.record(1));
        w.watched(1);
    }
    let here = w.hosts.get_mut(&1).unwrap();
    here.leaving.remove(&1);
    let l = here.machines.get_mut(&1).unwrap();
    (l.state, l.note) = (State::Off { why: Off::Crashed }, "QEMU ended (signal: 6)".into());
    w.watched(60_000);
    let r = w.record(1);
    let why = format!("{:?}", r.wish);
    assert!(why.contains("it stopped while it was being moved: QEMU ended (signal: 6)"), "{why}");
    assert!(r.moving.is_none() && w.copies(1).len() == 1, "{r:?}");
}

/// A person says that it is off on the first node, and it is not true.
fn somebody_is_wrong(w: &mut World) {
    let say = w.nodes[1].ha.as_ref().unwrap().start_elsewhere(1, 1, "ana", w.clock(1)).unwrap();
    w.ask(1, Action::Shared(say));
}

/// How long it takes until only one of the two writes, if it happens in `limit`.
fn until_one_writes(w: &mut World, limit: u64) -> Option<u64> {
    let since = w.t;
    while w.t < since + limit {
        if w.copies(1).len() == 1 {
            return Some(w.t - since);
        }
        w.until(w.t + 20);
    }
    None
}

/// Nobody can keep two from running while the first node is away. Once it is back, it finds out by itself and writes nothing more. It
/// ends nothing: what it has in memory may be all that is left that is good.
#[test]
fn a_person_who_is_wrong_gets_two_copies_until_the_node_comes_back() {
    let story = |weak: Option<Weak>, dropped: bool| {
        let mut w = cut_without_a_deadline(weak);
        somebody_is_wrong(&mut w);
        // `watched` does not stand two copies.
        w.until(w.t + 60_000);
        let during = w.copies(1);
        assert!(during.len() == 2 && during[0] == 1, "{during:?} {:?}", w.record(1));
        if dropped {
            // As a node with an earlier version writes it, which does not know what the person said.
            for n in &mut w.nodes {
                let r = n.data.records.get_mut(&machine_key(1)).unwrap();
                let m: Machine = serde_json::from_str(&r.value).unwrap();
                r.value = serde_json::to_string(&Machine { word: None, ..m }).unwrap();
            }
        }
        // Its cluster service is back and has nobody to agree with: it knows nothing yet, and it may be the only one.
        w.nodes[0].cluster = false;
        w.nodes[0].cluster_life += 1;
        w.cluster_up(0);
        w.until(w.t + 20_000);
        assert_eq!(w.copies(1), during);
        w.sides.fill(0);
        let took = until_one_writes(&mut w, 60_000);
        (w, during, took)
    };
    assert_eq!(story(Some(Weak::LetBothRun), false).2, None, "it proves nothing");
    for dropped in [false, true] {
        let (mut w, during, took) = story(None, dropped);
        let took = took.unwrap_or_else(|| panic!("both go on: {}", w.told(1)));
        println!("two copies wrote for {took} ms after the node came back");
        assert!(took <= 10_000, "{took}");
        // The move that was cut may get there once the network is back, and then it is there where it is held.
        let holds = |w: &World| w.hosts.iter().filter(|(_, h)| h.machines.get(&1).is_some_and(|l| l.held && l.state == State::Running { until: None })).map(|(n, _)| *n).collect::<Vec<_>>();
        let paused = |w: &World| holds(w).len() == 1;
        assert!(paused(&w) && w.record(1).target != Some(holds(&w)[0]), "{:?} {}", holds(&w), w.told(1));
        let where_held = holds(&w)[0];
        assert!([1, 2].contains(&where_held), "{where_held}");
        println!("it is held on n{where_held}: {:?}", w.record(1).word);
        let word = w.record(1).word.unwrap();
        assert!(word.back && (word.by == "ana" || dropped && word.by.is_empty()), "{word:?}");
        w.until(w.t + 5_000);
        for n in 0..5 {
            let s = w.nodes[n].ha.as_ref().unwrap().status(w.clock(n));
            let m = s.machines.iter().find(|m| m.id == 1).unwrap();
            assert!(m.text.contains("two copies"), "n{}: {}", n + 1, m.text);
        }
        // Nobody ends it or lets it go on, whatever happens to the other one.
        w.off(during[1] as usize - 1);
        w.until(w.t + 60_000);
        assert!(paused(&w) && !w.copies(1).contains(&during[1]) && !w.copies(1).contains(&where_held), "{}", w.told(1));
        // A person switches it off there, and it is as any other.
        let l = w.hosts.get_mut(&where_held).unwrap().machines.get_mut(&1).unwrap();
        (l.held, l.state) = (false, State::Off { why: Off::Asked });
        w.until(w.t + 30_000);
        assert!(w.record(1).word.is_none() && w.copies(1).len() == 1, "{}", w.told(1));
    }
}

/// The node comes back before anybody else has had it: what runs there is good, and it goes on.
#[test]
fn a_person_who_is_wrong_is_put_right_if_nobody_had_started_it() {
    // They try it, but the one that runs still has the disk.
    for locked in [false, true] {
        let mut w = cut_without_a_deadline(None);
        for h in w.hosts.iter_mut().filter(|(n, _)| **n != 1).map(|(_, h)| h) {
            if locked {
                h.locked.insert(1, u64::MAX);
            } else {
                h.cannot.insert(1, "no disk".into());
            }
        }
        w.watched(20_000);
        somebody_is_wrong(&mut w);
        w.watched(60_000);
        assert!(w.record(1).word.is_some_and(|x| x.node == 1) && w.record(1).locked.is_some() == locked, "{:?}", w.record(1));
        w.sides.fill(0);
        w.watched(60_000);
        let (m, l) = (w.record(1), &w.hosts[&1].machines[&1]);
        assert!(m.target == Some(1) && m.armed && m.word.is_none() && !l.held && matches!(l.state, State::Running { until: Some(_) }), "{m:?} {l:?}");
    }
}

/// Both nodes of a move are cut off just after the machine has arrived, and a person says that it does not run on the one that sent
/// it. If nobody has started it since, the one that arrived is the only copy, and it goes on. If somebody has, it is paused.
#[test]
fn the_one_that_had_arrived_goes_on_if_a_person_spoke_of_the_node_that_sent_it() {
    let story = |weak: Option<Weak>, started: bool| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.lead(2);
        w.until(w.t + 5_000);
        let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
        w.ask(0, Action::Shared(say));
        let end = w.t + 60_000;
        while w.copies(1) != [2] {
            assert!(w.t < end, "{}", w.told(1));
            w.until(w.t + 1);
        }
        (w.sides[0], w.sides[1]) = (1, 1);
        for n in 3..=5 {
            if !started {
                w.hosts.get_mut(&n).unwrap().cannot.insert(1, "no disk".into());
            }
        }
        w.until(w.t + 60_000);
        assert!(w.record(1).moving == Some(2) && w.copies(1) == [2], "{}", w.told(1));
        let say = w.nodes[2].ha.as_ref().unwrap().start_elsewhere(1, 1, "ana", w.clock(2)).unwrap();
        w.ask(2, Action::Shared(say));
        w.until(w.t + 60_000);
        assert_eq!(w.copies(1).len(), if started { 2 } else { 1 }, "{}", w.told(1));
        w.sides[1] = 0;
        w.until(w.t + 60_000);
        w.sides[0] = 0;
        w.until(w.t + 60_000);
        (w.hosts[&2].machines[&1].held, w)
    };
    assert!(story(Some(Weak::OnlyTheNodeThatWasSaid), false).0, "it proves nothing");
    let (held, w) = story(None, false);
    let m = w.record(1);
    assert!(!held && w.copies(1) == [2] && m.target == Some(2) && m.armed && m.word.is_none(), "{}", w.told(1));
    let (held, w) = story(None, true);
    assert!(held && w.copies(1).len() == 1 && w.copies(1) != [2], "{}", w.told(1));
}

/// It has just arrived by a move, and its node still reads what was written before it: the first node has it. It is the only copy.
#[test]
fn a_machine_that_has_just_arrived_is_not_taken_for_a_second_copy() {
    let story = |weak: Option<Weak>| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes[1].ha.as_mut().unwrap().weak = weak;
        w.lead(0);
        w.until(w.t + 5_000);
        let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
        w.behind = Some(1);
        w.ask(0, Action::Shared(say));
        let end = w.t + 30_000;
        while w.copies(1) != [2] {
            assert!(w.t < end && w.copies(1).len() == 1, "{}", w.told(1));
            w.until(w.t + 1);
        }
        let old: Machine = serde_json::from_str(&w.nodes[1].data.records[&machine_key(1)].value).unwrap();
        assert!(old.armed && old.target == Some(1) && old.running.is_some(), "it proves nothing: {old:?}");
        let mut stopped = false;
        let end = w.t + 8_000;
        while w.t < end {
            w.until(w.t + 20);
            stopped |= w.copies(1) != [2];
        }
        w.behind = None;
        w.until(w.t + 40_000);
        (stopped, w)
    };
    assert!(story(Some(Weak::HoldWithoutAsking)).0, "it proves nothing");
    let (stopped, w) = story(None);
    assert!(!stopped && w.copies(1) == [2] && w.record(1).armed && w.record(1).target == Some(2) && w.record(1).word.is_none(), "{}", w.told(1));
}

/// Any of the two could leave, and not both: the fourth one is off.
#[test]
fn of_two_removals_at_once_only_one_is_done() {
    let mut w = leavers();
    w.off(4);
    w.watched(1_000);
    w.remove(0, 4);
    w.watched(10_000);
    assert_eq!(w.voters_of(0), [0, 1, 2, 3]);
    w.off(3);
    w.remove(0, 1);
    w.remove(0, 2);
    w.watched(20_000);
    let left = w.voters_of(0);
    assert!(left == [0, 1, 3] || left == [0, 2, 3], "{left:?}");
    assert_eq!(w.nodes[0].data.gone().len(), 2);
    assert_eq!(w.on(), vec![vec![1]; 4]);
}

/// The leader takes itself out, and loses its power after each step.
#[test]
fn a_leader_that_removes_itself_can_fail_at_any_step() {
    for step in 1..=3 {
        let mut w = leavers();
        w.remove(2, 2);
        match step {
            1 => w.queue.retain(|_, e| !matches!(e, Ev::Removed(..))),
            2 => while w.nodes[2].data.gone().is_empty() {
                w.watched(1);
            },
            _ => while w.voters_of(0).contains(&2) {
                w.watched(1);
            },
        }
        w.off(2);
        w.watched(30_000);
        w.at(1, Ev::HostUp(2));
        w.watched(30_000);
        let gone = step > 1;
        assert_eq!(w.voters_of(0).contains(&2), !gone, "step {step}");
        assert_eq!(w.nodes[2].out, gone, "step {step}");
        assert!(w.nodes[0].data.nodes[&3].maintenance, "step {step}");
        assert_eq!(w.on(), vec![vec![1]; 4], "step {step}");
    }
}

/// A leader of before gives the vote back to one that does not know yet that it was removed.
#[test]
fn an_earlier_version_brings_back_only_a_vote() {
    let mut w = leavers();
    w.unaware.insert(3);
    w.off(3);
    w.sides[4] = 1;
    w.watched(1_000);
    w.remove(1, 4);
    w.watched(10_000);
    assert_eq!(w.voters_of(1), [0, 1, 2, 3]);
    // Nobody takes this one away: it only ends.
    assert!(w.nodes[1].data.leases.get("ha-node-5").is_some_and(|l| l.node == 5));
    w.at(0, Ev::HostUp(3));
    while w.nodes[3].applied < w.nodes[1].applied {
        w.watched(100);
    }
    // The leader is quicker than the others, which would tell it.
    w.sides.fill(0);
    w.lead(3);
    w.change_votes();
    assert_eq!((w.taken_back, w.voters_of(1)), (1, vec![0, 1, 2, 3, 4]));
    // While it leads, whoever dies does not leave its machines to that one.
    w.off(0);
    while w.t < 200_000 && !w.on().iter().all(|l| l.len() == 1) {
        if w.majority(3) {
            w.lead(3);
        }
        w.watched(300);
        let given: Vec<_> = w.nodes[1].data.leases.values().filter(|l| l.node == 5 && l.vm != "ha-node-5").collect();
        assert!(given.is_empty(), "it is given nothing: {given:?}");
    }
    assert!(w.all_elsewhere(5), "{:?}", w.on());
    w.lead(1);
    w.watched(20_000);
    assert_eq!(w.voters_of(1), [0, 1, 2, 3]);
    assert!(w.nodes[4].out && w.all_elsewhere(5));
}

/// One goes on alone and the others were only cut off. Both see the disks.
#[test]
fn two_clusters_with_the_same_disks_never_run_the_same() {
    let mut w = leavers();
    w.sides[1] = 1;
    w.turn_to(0);
    w.lead(0);
    w.go_on_alone(1);
    w.watched(120_000);
    assert_eq!(w.on(), vec![vec![1]; 4], "they go on where they were");
    assert!(w.not_ours > 0);
    // Now they are really lost.
    [0, 2, 3, 4].into_iter().for_each(|n| w.off(n));
    w.watched(25_000);
    assert_eq!(w.on(), vec![Vec::<u64>::new(); 4], "their last sign is not old enough");
    w.watched(60_000);
    assert_eq!(w.on(), vec![vec![2]; 4]);
    // And they were not. They have a majority, and still no machine.
    [0, 2, 3, 4].into_iter().for_each(|n| w.at(1, Ev::HostUp(n)));
    w.watched(120_000);
    assert_eq!(w.on(), vec![vec![2]; 4]);
    w.sides.fill(0);
    w.watched(20_000);
    assert!([0, 2, 3, 4].iter().all(|n| w.nodes[*n].out) && !w.nodes[1].out, "the newer one stays");
    assert_eq!(w.on(), vec![vec![2]; 4]);
}

/// The way out for a machine whose disks only the removed node has.
#[test]
fn one_that_was_removed_begins_a_cluster_of_one() {
    let mut w = leavers();
    (2..=5).for_each(|n| _ = w.hosts.get_mut(&n).unwrap().cannot.insert(1, "its disks are on another node".into()));
    w.sides[0] = 1;
    w.watched(30_000);
    w.remove(1, 0);
    w.watched(60_000);
    w.sides.fill(0);
    w.watched(20_000);
    assert!(w.nodes[0].out && w.copies(1).is_empty(), "the others cannot, and it does not without them");
    w.turn_to(0);
    w.begin_again(0);
    while w.hosts[&1].machines[&1].marked {
        assert!(w.t < 400_000, "it is never freed: {}", w.told(1));
        w.watched(1_000);
    }
    w.turn_to(1);
    w.start_by_hand(0, 1);
    w.watched(5_000);
    assert_eq!(w.copies(1), [1]);
    let now = w.clock(0);
    let say = w.nodes[0].ha.as_ref().unwrap().protect(1, 0, now).unwrap();
    w.turn_to(1);
    w.ask(0, Action::Shared(say));
    w.watched(30_000);
    assert!(w.nodes[0].data.records.contains_key(&machine_key(1)));
    assert_eq!(w.copies(1), [1]);
    assert!((2..=MACHINES).all(|id| w.copies(id).len() == 1 && w.copies(id) != [1]), "the others go on in their cluster: {:?}", w.on());
}

/// High availability gives a node up 22 s after it last renewed, and by then what ran there was ended at 17 s. So chance hardly
/// ever needs that the cluster module waits as well. Here the nodes take whoever was removed for gone at once, and only it waits.
#[test]
fn the_leases_of_a_removed_node_last_the_same() {
    let story = |broken: Option<Broken>| {
        let mut w = leavers();
        w.prompt = true;
        w.broken = broken;
        w.sides[0] = 1;
        w.watched(1_000);
        w.remove(1, 0);
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = Some(Weak::RemovedIsGone));
        let (end, mut most) = (w.t + 60_000, 0);
        while w.t < end {
            w.until(w.t + 20);
            most = most.max((1..=MACHINES).map(|id| w.copies(id).len()).max().unwrap());
        }
        assert!(w.nodes[1].gone.contains(&1) && w.all_elsewhere(1), "{:?}", w.on());
        most
    };
    assert_eq!(story(Some(Broken::LeasesEndWithIt)), 2, "it proves nothing");
    assert_eq!(story(None), 1);
}

/// Each rule of leaving, taken away.
#[test]
fn leaving_goes_wrong_without_its_rules() {
    let all = [
        (Broken::StillHeard, "was removed and is given"),
        (Broken::NotJudgedAgain, "without a majority"),
        (Broken::NobodyGoesOn, "still votes"),
        (Broken::SameNumbers, "machine"),
        (Broken::NoSigns, "runs at once"),
        (Broken::SignsOnce, "runs at once"),
    ];
    let mut never = vec![];
    for (broken, how) in all {
        let found = std::sync::Mutex::new(None);
        each(8_000, |seed| leaving(seed, Some(broken), false), |seed, _, r| match r {
            Err(e) if e.contains(how) => {
                found.lock().unwrap().get_or_insert((seed, e));
                true
            }
            _ => false,
        });
        let found = found.into_inner().unwrap();
        println!("{broken:?}: {found:?}");
        if found.is_none() {
            never.push(broken);
        }
    }
    assert!(never.is_empty(), "nothing goes wrong without {never:?}");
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

#[test]
fn rules_are_kept_and_leave_nothing_off_without_need() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(1_000);
    let failed = std::sync::Mutex::new(vec![]);
    let (starts, off) = (AtomicU64::new(0), AtomicU64::new(0));
    each(count, |seed| ruled(seed, None, false), |seed, w, r| {
        starts.fetch_add(w.starts, Ordering::Relaxed);
        off.fetch_add(w.kept_off, Ordering::Relaxed);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let trace = ruled(*seed, None, true).0.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    println!("{count} seeds, {starts:?} starts, {off:?} machines kept off by a rule at the end");
    assert!(count < 100 || starts.into_inner() > count * 2 && off.into_inner() > 0);
}

/// The coordinator had just returned, and did not know the last rules.
#[test]
fn the_rules_of_before_a_cut_are_not_followed() {
    let r = ruled(30_610, None, false).1;
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn slow_starts_cost_no_machine() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(1_000);
    let failed = std::sync::Mutex::new(vec![]);
    each(count, slowly, |seed, _, r| {
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    assert!(failed.is_empty(), "{failed:?}");
}

/// Whatever people ask for, a machine never runs twice, the rules are kept and all end up running once.
#[test]
fn moves_that_people_ask_for_cost_no_machine() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(1_000);
    let failed = std::sync::Mutex::new(vec![]);
    let (done, not) = (AtomicU64::new(0), AtomicU64::new(0));
    each(count, |seed| wished(seed, None, false), |seed, w, r| {
        done.fetch_add(w.wished.0, Ordering::Relaxed);
        not.fetch_add(w.wished.1, Ordering::Relaxed);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let trace = wished(*seed, None, true).0.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    println!("{count} seeds, {done:?} moves done and {not:?} that were not");
    assert!(count < 100 || done.into_inner() > count / 4 && not.into_inner() > count / 20);
}

/// A guard that is asked to let go, does not answer and does it at any moment afterwards, with everything else that goes wrong: its machine
/// may be left without a deadline, and then nobody else may start it.
#[test]
fn guards_that_let_go_late_cost_no_machine() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(4_000);
    let failed = std::sync::Mutex::new(vec![]);
    let late = AtomicU64::new(0);
    each(count, |seed| held(seed, None, false), |seed, w, r| {
        late.fetch_add(w.let_go_late, Ordering::Relaxed);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let trace = held(*seed, None, true).0.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    println!("{count} seeds, {late:?} guards that did not answer and let go later");
    assert!(late.into_inner() > count / 2, "it proves nothing");
}

/// What the list told before is not enough to let the others start it: the guard has to have answered afterwards.
#[test]
fn a_deadline_from_before_it_was_asked_to_let_go_is_not_enough() {
    let found = std::sync::Mutex::new(None);
    each(20_000, |seed| held(seed, Some(Weak::ArmFromAnOldList), false), |seed, _, r| {
        let bad = r.is_err_and(|e| e.contains("runs at once"));
        if bad {
            found.lock().unwrap().get_or_insert(seed);
        }
        bad
    });
    println!("seed {}", found.into_inner().unwrap().expect("nothing goes wrong without it"));
}

/// The same without chance: its move is refused, its guard lets go, and in that instant its node is cut off and its servers end.
#[test]
fn a_node_that_is_cut_off_as_the_guard_lets_go_leaves_no_second_copy() {
    let story = |weak: Option<Weak>, wait: u64, server: bool| {
        let mut w = leavers();
        w.prompt = true;
        w.weak = weak;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.hosts.get_mut(&1).unwrap().lets_go_late.insert(1, wait);
        let say = w.nodes[0].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(0)).unwrap();
        w.ask(0, Action::Shared(say));
        let end = w.t + 60_000;
        while w.hosts[&1].letting_go.is_empty() {
            assert!(w.t < end, "{}", w.told(1));
            w.until(w.t + 10);
        }
        while w.hosts[&1].letting_go.get(&1).is_some_and(|(at, _)| w.clock(0) < *at) {
            w.until(w.t + 10);
        }
        if server {
            w.nodes[0].manager = false;
            w.nodes[0].manager_life += 1;
            w.at(200, Ev::ManagerUp(0));
            w.until(w.t + 400);
        }
        // Nothing there can give it another guard.
        (w.sides[0], w.nodes[0].ha) = (1, None);
        w.nodes[0].ha_life += 1;
        let mut most = 0;
        for _ in 0..12_000 {
            w.until(w.t + 10);
            most = most.max(w.copies(1).len());
        }
        most
    };
    let all = || (1..=12).flat_map(|n| [(n * 500, false), (n * 500, true)]);
    for (wait, server) in all() {
        assert_eq!(story(None, wait, server), 1, "it lets go after {wait} ms, server started again: {server}");
    }
    assert!(all().any(|(wait, server)| story(Some(Weak::ArmFromAnOldList), wait, server) == 2), "it proves nothing");
}

#[test]
fn a_move_that_is_asked_for_needs_it_unarmed() {
    let found = std::sync::Mutex::new(None);
    each(8_000, |seed| wished(seed, Some(Weak::MoveWhileArmed), false), |seed, _, r| {
        let bad = r.is_err_and(|e| e.contains("runs at once") || e.contains("still runs"));
        if bad {
            found.lock().unwrap().get_or_insert(seed);
        }
        bad
    });
    println!("seed {}", found.into_inner().unwrap().expect("nothing goes wrong without it"));
}

#[test]
fn without_looking_at_the_rules_they_are_broken() {
    let found = std::sync::Mutex::new(None);
    each(4_000, |seed| ruled(seed, Some(Weak::PlaceWithoutRules), false), |seed, _, r| {
        let bad = r.is_err_and(|e| e.contains("against r"));
        if bad {
            found.lock().unwrap().get_or_insert(seed);
        }
        bad
    });
    println!("seed {}", found.into_inner().unwrap().expect("nothing goes wrong without them"));
}

/// The lease of a node lapses between two readings. In the first seed that also breaks a rule: the one that ran
/// there is given to another node, and the one that may not be with it goes there.
#[test]
fn with_rules_nothing_is_given_to_a_node_that_is_gone() {
    let story = |weak| std::iter::once(939).chain(0..300).filter(|s| ruled(*s, weak, false).1.is_err_and(|e| e.contains("gone for it") || e.contains("against r"))).count();
    let without = story(Some(Weak::GiveToTheGone));
    println!("{without} of 301 without looking at its lease again");
    assert!(without > 0, "it proves nothing");
    assert_eq!(story(None), 0);
}

/// What the check looks at when an order is written has to be the rules of then, and not those that the node had.
#[test]
fn with_the_rules_of_before_they_are_broken() {
    let found = std::sync::Mutex::new(None);
    let old = |seed| {
        let mut w = World::new(seed, Some(Broken::OldRules), None, false);
        w.rules = Some(Rng(seed ^ 0x5eed));
        w.at(2_000, Ev::Rules);
        run(w)
    };
    each(4_000, old, |seed, _, r| {
        let bad = r.is_err_and(|e| e.contains("against r"));
        if bad {
            found.lock().unwrap().get_or_insert(seed);
        }
        bad
    });
    println!("seed {}", found.into_inner().unwrap().expect("nothing goes wrong with old rules"));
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
    let list = Done { action: Action::Driver(Ask::List { given: None }), sent: 1_000, reply: Reply::Driver(Ok(Got::Machines(vec![here], BTreeMap::new(), None))) };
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
        let Ok(say) = core.start_maintenance(&core.plan(now).unwrap().id, &yes(true), now) else { break };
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

/// What people read of it afterwards, with the notes that are really written.
#[test]
fn why_one_stopped_is_known_once_it_runs_again() {
    let mut w = quiet();
    let mut past = vec![crate::past::Past::default(); w.nodes.len()];
    let mut run = |w: &mut World, ms: u64| {
        let end = w.t + ms;
        while w.t < end {
            w.until(w.t + 1_000);
            for (n, p) in past.iter_mut().enumerate().filter(|(n, _)| w.nodes[*n].ha.is_some()) {
                p.look(w.nodes[n].ha.as_ref().unwrap().glance(w.clock(n)), w.t / 1_000);
            }
        }
        past.iter().map(|p| p.last("uuid-1", w.t / 1_000)).collect::<Vec<_>>()
    };
    assert!(run(&mut w, 5_000).iter().all(Option::is_none));
    // Nobody can have it meanwhile, so it starts again where it was.
    for n in 2..=w.nodes.len() as u64 {
        w.hosts.get_mut(&n).unwrap().cannot.insert(1, "its disk is not reachable".into());
    }
    let cut = w.t / 1_000;
    w.sides[0] = 1;
    run(&mut w, 40_000);
    assert!(w.copies(1).is_empty());
    w.sides[0] = 0;
    for last in run(&mut w, 90_000) {
        let last = last.expect("it is not told");
        let again = last.stop.again.clone().unwrap();
        assert!(last.times == 1 && last.stop.node == "n1" && again.node == "n1", "{:?}", last.stop.why);
        assert!(["n1 could not renew its lease", "n1 stopped answering"].contains(&&last.stop.why[..]), "{}", last.stop.why);
        assert!((cut + 10..cut + 30).contains(&last.stop.at) && again.at > cut + 39, "{cut} {} {}", last.stop.at, again.at);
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

/// The server lets go of the disk at any moment between two tries: it is seen, and nobody waits for the next one. What went wrong is said.
#[test]
fn a_disk_that_is_free_again_is_not_waited_for() {
    let mut all = vec![];
    for more in (0..10_000).step_by(1_000) {
        let mut w = quiet();
        w.prompt = true;
        let ends = w.t + 60_000 + more;
        for n in 0..w.nodes.len() {
            let until = w.clock(n) + 60_000 + more;
            w.hosts.get_mut(&(n as u64 + 1)).unwrap().locked = [(1, until)].into();
        }
        w.crash(0);
        while w.record(1).running.is_none_or(|_| w.copies(1).is_empty()) {
            w.until(w.t + 100);
            assert!(w.wrong.is_none() && w.t < ends + 30_000, "{:?} {:?}", w.wrong, w.record(1));
        }
        all.push(w.t.saturating_sub(ends));
        let said: Vec<&String> = w.nodes.iter().filter_map(|n| n.ha.as_ref()).flat_map(|h| &h.said).filter(|l| l.contains("machine 1 (m1)")).collect();
        assert!(said.iter().any(|l| l.contains("did not start on n") && l.contains("its disk is locked")), "{said:?}");
        assert!(said.iter().any(|l| l.contains("has its disks and runs here")), "{said:?}");
        assert!(said.len() < 8, "{said:?}");
    }
    assert!(all.iter().all(|t| *t < 7_000), "{all:?}");
}

/// The VM manager says that a disk is free and QEMU is refused: it is not tried without a pause.
#[test]
fn a_disk_that_only_seems_free_is_not_tried_all_the_time() {
    let mut w = quiet();
    for h in w.hosts.values_mut() {
        (h.locked, h.misleads) = ([(1, u64::MAX)].into(), true);
    }
    w.crash(0);
    w.until(w.t + 60_000);
    let (since, mut tried) = (w.t, BTreeSet::new());
    while w.t < since + 200_000 {
        w.until(w.t + 100);
        tried.extend(w.record(1).claim);
        assert!(w.wrong.is_none() && w.copies(1).is_empty() && !w.record(1).gave_up);
    }
    assert!((15..45).contains(&tried.len()), "{}", tried.len());
}

/// It starts, but the answer comes when nobody waits for it: whoever started it learns that it has it.
#[test]
fn a_start_whose_answer_is_late_is_not_lost() {
    let (mut w, id) = (quiet(), MACHINES);
    w.crash(0);
    let since = w.t;
    let starts = |e: &Ev| matches!(e, Ev::AtManager(op, _) if matches!(&op.action, Action::Driver(Ask::Start { id: m, .. }) if *m == id));
    while w.copies(id).is_empty() {
        w.until(w.t + 1);
        assert!(w.t < since + 100_000, "{:?}", w.record(id));
        let Some((t, _)) = w.queue.iter().find(|(_, e)| starts(e)).map(|(k, _)| *k) else { continue };
        w.until(t);
        let before: BTreeSet<_> = w.queue.keys().copied().collect();
        w.until(t + 1);
        w.queue.retain(|key, e| before.contains(key) || !matches!(e, Ev::Answer(..)));
    }
    let on = w.copies(id);
    for _ in 0..1_000 {
        w.until(w.t + 100);
        assert!(w.wrong.is_none() && w.copies(id) == on, "{:?} {:?}", w.wrong, w.copies(id));
    }
    let m = w.record(id);
    // By now it has run for long enough for its attempts not to count.
    assert!(on == [m.target.unwrap()] && m.running.is_some() && m.running == m.claim && m.armed && m.attempts == 0, "{on:?} {m:?}");
}

/// All its memory is set aside first. It outlives several of its deadlines, and it is started once.
#[test]
fn a_start_that_takes_a_minute_is_waited_for() {
    let mut w = quiet();
    w.hosts.values_mut().for_each(|h| h.slow = [(1, 60_000)].into());
    w.crash(0);
    let died = w.t;
    while w.copies(1).is_empty() {
        w.until(w.t + 10);
        assert!(w.t < died + 60_000, "{:?}", w.record(1));
    }
    let (begun, on, claim) = (w.t, w.copies(1), w.record(1).claim);
    let mut told = false;
    // Later its attempts would not count.
    while w.t < begun + 110_000 {
        w.until(w.t + 100);
        let (m, took) = (w.record(1), w.t - begun);
        assert!(w.wrong.is_none() && w.copies(1) == on && m.claim == claim && m.attempts == 1, "{took}: {:?} {:?} {m:?}", w.wrong, w.copies(1));
        assert!(m.running.is_none() || took > 59_000, "it is said to run too soon: {took}");
        assert!(m.running.is_some() || took < 65_000, "{m:?}");
        let n = on[0] as usize - 1;
        told |= w.nodes[n].ha.as_ref().unwrap().status(w.clock(n)).machines.iter().any(|m| m.id == 1 && m.text.contains("it is starting"));
        assert!(took < 30_000 || (2..=MACHINES).all(|m| w.copies(m).len() == 1), "it holds up the others");
    }
    assert!(told);
}

/// A person switches it off before it runs, whether or not it is known that it goes on: it stays off.
#[test]
fn a_slow_start_that_a_person_ends_stays_off() {
    for after in [2_000, 30_000] {
        let mut w = quiet();
        w.hosts.values_mut().for_each(|h| h.slow = [(1, 60_000)].into());
        w.crash(0);
        while w.copies(1).is_empty() {
            w.until(w.t + 10);
        }
        w.until(w.t + after);
        let on = w.copies(1)[0] as usize - 1;
        w.guest_off(on, 1, 0, Off::Asked);
        for _ in 0..600 {
            w.until(w.t + 100);
            assert!(w.wrong.is_none() && w.copies(1).is_empty(), "{:?} {:?}", w.wrong, w.record(1));
        }
        let m = w.record(1);
        assert!(m.wanted == Wanted::Stopped && m.claim.is_none() && !m.gave_up, "{m:?}");
    }
}

/// Its node dies halfway, or is left alone: another one starts it, and only when it can no longer run on the first.
#[test]
fn a_slow_start_that_loses_its_node_goes_on_elsewhere() {
    for dies in [true, false] {
        let mut w = quiet();
        w.hosts.values_mut().for_each(|h| h.slow = [(1, 60_000)].into());
        w.crash(0);
        while w.copies(1).is_empty() {
            w.until(w.t + 10);
        }
        w.until(w.t + 30_000);
        let on = w.copies(1)[0];
        if dies { w.crash(on as usize - 1) } else { w.sides[on as usize - 1] = 1 }
        let (since, mut off) = (w.t, None);
        while w.record(1).running.is_none() {
            w.until(w.t + 10);
            let now = w.copies(1);
            assert!(w.wrong.is_none() && now.len() <= 1 && w.t < since + 120_000, "{:?} {now:?} {:?}", w.wrong, w.record(1));
            if now.is_empty() {
                off.get_or_insert(w.t - since);
            }
        }
        assert!(w.copies(1) != [on] && off.is_some_and(|t| t <= 20_000), "{:?} {off:?}", w.copies(1));
    }
}

/// One node has its own copy, which nobody has open: it does not wait for the lock of the others.
#[test]
fn it_starts_where_the_disk_is_not_locked() {
    let story = |weak: Option<Weak>, free: u64| {
        let mut w = quiet();
        // One lost answer costs as much as trying one more node.
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        let never = u64::MAX / 2;
        w.hosts.iter_mut().filter(|(n, _)| **n != free).for_each(|(_, h)| h.locked = [(1, never)].into());
        w.crash(0);
        w.until(w.t + 60_000);
        (w.copies(1) == [free], w.record(1))
    };
    for free in 2..=5 {
        let (there, m) = story(None, free);
        assert!(there, "{free}: {m:?}");
    }
    let found = (2..=5).filter(|free| story(Some(Weak::ForgetLocked), *free).0).count();
    assert!(found < 4, "it proves nothing: it goes to the free one without looking for it");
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
    // An order whose answer is lost is given again with its epoch, which starts nothing twice: it is the same attempt.
    let epoch = |l: &String| l.contains("Start { id: 1,").then(|| l.split("epoch: ").nth(1).unwrap().split(',').next().unwrap().to_string());
    let tries: BTreeSet<String> = w.trace.as_ref().unwrap().iter().filter_map(epoch).collect();
    assert_eq!((tries.len(), w.starts), (5, before));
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
                if let Some(say) = core.plan(now).and_then(|p| core.start_maintenance(&p.id, &yes(true), now).ok()) {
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
    assert!(plan.blockers.iter().any(|b| b.contains("does not save")) && core.start_maintenance(&plan.id, &yes(true), now).is_err(), "{plan:?}");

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
fn says_where_a_protected_machine_could_be_moved() {
    let mut w = quiet();
    let ask = |w: &mut World| {
        let now = w.clock(0);
        w.nodes[0].ha.as_mut().unwrap().want_places(1, now);
        w.until(w.t + 8_000);
        w.nodes[0].ha.as_ref().unwrap().places(1, w.clock(0))
    };
    // Nobody has asked the VM manager yet.
    assert!(w.nodes[0].ha.as_ref().unwrap().places(1, w.clock(0)).unwrap().is_none());
    let places = ask(&mut w).unwrap().unwrap();
    assert!(places.len() >= 2 && places.iter().all(|p| p.id != 1 && p.yes && p.warnings.is_empty()), "{places:?}");
    assert_eq!(w.moves, 0, "it only asks");
    assert!(w.nodes[1].ha.as_ref().unwrap().places(1, w.clock(1)).unwrap_err().contains("does not run on this node"));

    let rule = |id: &str, must, node: u64| Rule { id: id.into(), name: id.into(), kind: Kind::Never, must, machines: [("uuid-1".to_string(), "m1".to_string())].into(), nodes: [node].into() };
    let book = Book { rules: vec![rule("hard", true, 2), rule("soft", false, 3)] };
    w.ask(0, Action::Shared(Say::Put { key: rules::RECORD.into(), value: Some(book.write().unwrap()), expect: 0 }));
    w.until(w.t + 5_000);
    let places = ask(&mut w).unwrap().unwrap();
    let of = |n: u64| places.iter().find(|p| p.id == n).unwrap();
    assert!(!of(2).yes && of(2).why.contains("“hard”"), "{places:?}");
    assert!(of(3).yes && of(3).warnings[0].contains("“soft”"), "{places:?}");

    // What the VM manager says counts.
    w.hosts.get_mut(&1).unwrap().stays = true;
    w.nodes[0].ha.as_mut().unwrap().forget_answers();
    let places = ask(&mut w).unwrap().unwrap();
    assert!(places.iter().all(|p| !p.yes), "{places:?}");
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
        let say = core.start_maintenance(&p.id, &yes(false), now).unwrap();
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

/// A node on its own does not say of itself that it does not answer, nor of the others more than it knows.
#[test]
fn a_node_without_a_majority_says_what_it_knows() {
    let mut w = quiet();
    w.leader = Some(1);
    w.sides[0] = 1;
    w.until(w.t + 60_000);
    let s = w.nodes[0].ha.as_ref().unwrap().status(w.clock(0));
    assert!(s.nodes[0].alive && s.nodes[0].text.contains("it answers") && s.nodes[0].text.contains("can decide nothing"), "{:?}", s.nodes[0]);
    assert!(s.nodes[1..].iter().all(|n| !n.alive && n.text.contains("nothing is heard of it from n1")), "{:?}", s.nodes);
    // The others do know that it is missing.
    let s = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1));
    assert!(!s.nodes[0].alive && s.nodes[0].text.contains("does not answer") && s.nodes[1].alive, "{:?}", s.nodes);
}

#[test]
fn what_is_counted_is_said_in_one_or_in_many() {
    assert_eq!([0, 1, 2].map(|n| crate::core::counted(n, "machine")), ["0 machines", "1 machine", "2 machines"]);
}

/// With five nodes and only two votes, losing one that votes stops everything: it is not promised.
#[test]
fn without_enough_votes_it_does_not_promise_to_start_elsewhere() {
    let mut w = quiet();
    // What a person reads is asked for at fixed moments, and one lost answer would hide it.
    w.prompt = true;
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
    w.nodes[0].ha.as_mut().unwrap().weak = Some(Weak::CountTheSilent);
    assert!(told(&w).machines.iter().all(|m| !m.could_start_on.is_empty()), "it proves nothing");
    w.nodes[0].ha.as_mut().unwrap().weak = None;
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

/// What a node keeps for itself does not leave a protected machine off, and it is said.
#[test]
fn a_node_without_memory_to_spare_starts_it_and_says_so() {
    let mut w = quiet();
    let memory = |mib| Some(oxhive_placement::promise::Memory { mib, rest: "The rest is for the node itself".into() });
    for h in w.hosts.values_mut() {
        h.for_machines = memory(100_000);
    }
    w.until(w.t + 30_000);
    let told = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).warnings;
    assert!(told(&w).is_empty(), "{:?}", told(&w));
    for h in w.hosts.values_mut() {
        h.for_machines = memory(50);
    }
    w.until(w.t + 30_000);
    w.crash(0);
    w.until(w.t + 200_000);
    assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1));
    let said = told(&w);
    assert!(said.iter().any(|s| s.starts_with("the machines of n") && s.ends_with("and it has 50 MiB for them. The rest is for the node itself")), "{said:?}");
}

/// Moves that fail, one to each of the other nodes: it is not left without protection for long.
#[test]
fn a_failed_move_is_soon_tried_again() {
    let mut w = quiet();
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(false), now).unwrap();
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
    let say = core.start_maintenance(&plan.id, &yes(false), now).unwrap();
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
    assert!(m.note.contains("cannot leave without stopping it") && m.note.contains("the other node does not see its disk"), "{}", m.note);
    let core = w.nodes[2].ha.as_ref().unwrap();
    assert!(core.accept_restart(1, id % MACHINES + 1, true).is_err());
    let say = core.accept_restart(1, id, true).unwrap();
    w.ask(2, Action::Shared(say));
    w.until(w.t + 100_000);
    let m = maintenance(&w);
    assert!(w.copies(id).len() == 1 && w.copies(id) != [1] && here(&w) == MACHINES as usize - 1 && m.waits.is_some_and(|o| o != id), "{m:?} {:?} {:?}", w.copies(id), w.record(id));
    w.hosts.get_mut(&1).unwrap().stays = false;
    w.until(w.t + 300_000);
    assert!(w.wrong.is_none() && here(&w) == 0 && maintenance(&w).phase == crate::model::Phase::Ready, "{:?} {:?}", w.wrong, maintenance(&w));
}

/// The plan of the first node, waited for as the API does.
fn planned(w: &mut World) -> crate::plan::Plan {
    let since = w.t;
    loop {
        let now = w.clock(0);
        let core = w.nodes[0].ha.as_mut().unwrap();
        core.want_plan(now);
        match core.plan(now) {
            Some(p) if p.undecided.is_empty() || w.t >= since + 20_000 => return p,
            p => assert!(p.is_some() || w.t < since + 20_000, "whoever asks for the plan waits 20 s"),
        }
        w.until(w.t + 200);
    }
}

/// Answers that come too late never turn a move into a stop, however many they are: nothing begins, whatever is accepted.
#[test]
fn a_late_answer_is_not_a_no() {
    for late in [1, 2, 3, u32::MAX] {
        let mut w = quiet();
        w.prompt = true;
        w.hosts.get_mut(&1).unwrap().late = (1..=MACHINES).map(|m| (m, late)).collect();
        let (plan, now) = (planned(&mut w), w.clock(0));
        assert!(plan.stops.is_empty() && plan.steps.iter().all(|s| s.how == crate::plan::How::Live), "{late}: {plan:?}");
        if late < u32::MAX {
            assert!(plan.undecided.is_empty() && plan.steps.len() == MACHINES as usize, "{late}: {plan:?}");
            continue;
        }
        assert!(plan.undecided.len() == MACHINES as usize && plan.summary.contains("does not answer in time") && !plan.accepted, "{plan:?}");
        assert!(w.nodes[0].ha.as_ref().unwrap().start_maintenance(&plan.id, &yes(true), now).unwrap_err().contains("not known yet"));
    }
}

/// Its drive does not answer yet: it stays protected where it is and everybody reads why, and it goes by itself when it does.
#[test]
fn a_move_waits_for_what_is_late_and_can_be_cancelled() {
    let ask = |w: &mut World| {
        w.hosts.get_mut(&1).unwrap().late = [(1, u32::MAX)].into();
        let say = w.nodes[1].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(1)).unwrap();
        w.ask(1, Action::Shared(say));
        w.until(w.t + 200_000);
        let m = w.record(1);
        assert!(m.armed && m.wish.is_some_and(|x| x.state == Progress::Waiting && !x.why.is_empty()) && w.copies(1) == [1], "{:?}", w.record(1));
    };
    let mut w = quiet();
    w.prompt = true;
    ask(&mut w);
    let say = w.nodes[2].ha.as_ref().unwrap().stay_here(1, "eva").unwrap();
    w.ask(2, Action::Shared(say));
    w.until(w.t + 20_000);
    let m = w.record(1);
    assert!(m.armed && m.wish.is_some_and(|x| x.state == Progress::Failed && x.why == "eva cancelled it") && w.copies(1) == [1]);
    assert!(w.nodes[2].ha.as_ref().unwrap().stay_here(1, "eva").is_err());
    // The network of the simulator cuts one of each four.
    let done = (0..12).any(|_| {
        ask(&mut w);
        w.hosts.get_mut(&1).unwrap().late.clear();
        w.until(w.t + 60_000);
        let x = w.record(1).wish.unwrap();
        let done = x.state == Progress::Done && x.why.is_empty() && w.copies(1) == [2];
        assert!(done || x.why == "the network was cut" && w.copies(1) == [1], "{x:?} {:?}", w.copies(1));
        done
    });
    assert!(done);
    // It has an end.
    let mut w = quiet();
    w.prompt = true;
    ask(&mut w);
    w.until(w.t + 130_000);
    assert!(w.record(1).wish.is_some_and(|x| x.state == Progress::Failed && x.why.contains("within five minutes")) && w.copies(1) == [1] && w.record(1).armed);
}

/// Nobody answers about the machines when the node is to be emptied. A person leaves one where it is, says of another by
/// its number that it is shut down, and waits for the third.
#[test]
fn a_person_decides_what_is_not_known() {
    let mut w = quiet();
    w.prompt = true;
    w.hosts.get_mut(&1).unwrap().late = (1..=MACHINES).map(|m| (m, u32::MAX)).collect();
    let (plan, now) = (planned(&mut w), w.clock(0));
    assert!(plan.undecided.iter().all(|d| d.start_on.is_some() && d.text.contains("not known since")), "{plan:?}");
    let core = w.nodes[0].ha.as_ref().unwrap();
    let with = |leave: &[u32], stop: &[u32]| Accepted { leave: leave.iter().copied().collect(), stop: stop.iter().copied().collect(), ..yes(true) };
    let all: Vec<u32> = (2..=MACHINES).collect();
    for (leave, stop) in [(&all[1..], &[2][..]), (&all[..], &[1, 2]), (&all[..], &[1, 99])] {
        assert!(core.start_maintenance(&plan.id, &with(leave, stop), now).is_err(), "{leave:?} {stop:?}");
    }
    let say = core.start_maintenance(&plan.id, &with(&all, &[1]), now).unwrap();
    w.ask(0, Action::Shared(say));
    let maintenance = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].clone();
    w.until(w.t + 150_000);
    let m = maintenance(&w);
    assert!(w.wrong.is_none() && w.copies(1).len() == 1 && w.copies(1) != [1], "{:?} {m:?}", w.wrong);
    assert!(all.iter().all(|m| w.copies(*m) == [1]) && m.phase == crate::model::Phase::Draining && m.note.contains("go on running here"), "{m:?}");
    // The answers come: what was left goes on where it is, until somebody says so.
    w.hosts.get_mut(&1).unwrap().late.clear();
    w.until(w.t + 60_000);
    assert!(all.iter().all(|m| w.copies(*m) == [1]));
    for id in &all {
        let say = w.nodes[2].ha.as_ref().unwrap().accept_restart(1, *id, true).unwrap();
        w.ask(2, Action::Shared(say));
        w.until(w.t + 60_000);
    }
    let m = maintenance(&w);
    assert!(w.wrong.is_none() && m.phase == crate::model::Phase::Ready, "{:?} {m:?}", w.wrong);
}

/// What was accepted was to move them without stopping them, and then nobody answers about it: they wait, however long.
#[test]
fn what_stops_being_known_waits() {
    let mut w = quiet();
    w.prompt = true;
    let (plan, now, before) = (planned(&mut w), w.clock(0), w.starts);
    let say = w.nodes[0].ha.as_ref().unwrap().start_maintenance(&plan.id, &yes(true), now).unwrap();
    w.hosts.get_mut(&1).unwrap().late = (1..=MACHINES).map(|m| (m, u32::MAX)).collect();
    w.nodes[0].ha.as_mut().unwrap().forget_answers();
    w.ask(0, Action::Shared(say));
    w.until(w.t + 300_000);
    let maintenance = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].clone();
    let m = maintenance(&w);
    assert!((1..=MACHINES).all(|m| w.copies(m) == [1]) && m.note.contains("not known yet") && m.waits.is_some(), "{m:?}");
    w.hosts.get_mut(&1).unwrap().late.clear();
    w.until(w.t + 200_000);
    let m = maintenance(&w);
    assert!(w.wrong.is_none() && w.starts == before && m.phase == crate::model::Phase::Ready, "{:?} {m:?}", w.wrong);
}

/// Their guests do not shut down. That they stop has its own yes, and that their power is cut another one for each: with
/// it for the first one only, the next one goes on running, and it is said which one does not do it.
#[test]
fn power_is_only_cut_with_its_own_yes() {
    let mut w = quiet();
    w.prompt = true;
    let host = w.hosts.get_mut(&1).unwrap();
    (host.stays, host.ignore) = (true, (1..=MACHINES).collect());
    let (plan, now) = (planned(&mut w), w.clock(0));
    assert!(plan.stops.len() == MACHINES as usize && plan.summary.starts_with(&format!("{MACHINES} machines are shut down")) && plan.stops.iter().all(|s| plan.summary.contains(&s.name)), "{plan:?}");
    let core = w.nodes[0].ha.as_ref().unwrap();
    let e = core.start_maintenance(&plan.id, &Accepted { stops: false, ..yes(true) }, now).unwrap_err();
    assert!(e.contains("accept_stops") && e.contains(&plan.stops[0].name), "{e}");
    let say = core.start_maintenance(&plan.id, &Accepted { cut: [plan.stops[0].id].into(), ..yes(true) }, now).unwrap();
    w.ask(0, Action::Shared(say));
    let maintenance = |w: &World| w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].clone();
    let here = |w: &World| (1..=MACHINES).filter(|m| w.copies(*m) == [1]).count();
    w.until(w.t + 300_000);
    let m = maintenance(&w);
    let id = m.waits.expect(&m.note);
    assert!(w.wrong.is_none() && w.copies(plan.stops[0].id) != [1] && here(&w) == MACHINES as usize - 1 && m.note.contains(&format!("has not done it in {} s", w.settings.shutdown / 1000)), "{:?} {m:?}", w.wrong);
    let text = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).machines.into_iter().find(|m| m.id == id).unwrap().text;
    assert!(text.contains("goes on running on n1"), "{text}");
    // For this one, somebody accepts it.
    let core = w.nodes[2].ha.as_ref().unwrap();
    assert!(core.accept_restart(1, id, false).unwrap_err().contains("accept_power_cut"));
    let say = core.accept_restart(1, id, true).unwrap();
    w.ask(2, Action::Shared(say));
    w.until(w.t + 200_000);
    let m = maintenance(&w);
    let next = m.waits.expect(&m.note);
    assert!(next != id && w.copies(id).len() == 1 && w.copies(id) != [1] && here(&w) == MACHINES as usize - 2, "{m:?}");
    // For the next one, the maintenance is ended: it is not given to anybody.
    end(&mut w, 2, 1);
    w.until(w.t + 30_000);
    let r = w.record(next);
    assert!(w.copies(next) == [1] && r.target == Some(1) && r.left.is_none() && r.note.contains("nobody accepted to cut its power"), "{r:?}");
    // It does it after all. Nobody asked for it to stay off.
    let epoch = w.hosts[&1].machines[&next].epoch;
    w.at(1, Ev::GuestOff(0, next, epoch));
    w.until(w.t + 60_000);
    assert!(w.wrong.is_none() && w.copies(next).len() == 1 && w.record(next).wanted == Wanted::Running, "{:?} {:?}", w.wrong, w.record(next));
}

/// The same when a person moves only one.
#[test]
fn a_move_cuts_the_power_only_if_it_was_accepted() {
    for cut in [false, true] {
        let mut w = quiet();
        w.prompt = true;
        let host = w.hosts.get_mut(&1).unwrap();
        (host.stays, host.ignore) = (true, [1].into());
        let say = w.nodes[1].ha.as_ref().unwrap().move_to(1, 3, &Accepted { cut: cut.then_some(1).into_iter().collect(), ..yes(true) }, "ana", w.clock(1)).unwrap();
        w.ask(1, Action::Shared(say));
        w.until(w.t + 150_000);
        let (r, on) = (w.record(1), if cut { 3 } else { 1 });
        assert!(w.wrong.is_none() && w.copies(1) == [on] && r.target == Some(on) && r.running.is_some(), "{cut}: {:?} {r:?}", w.wrong);
        let why = format!("did not shut down within {} s, and nobody accepted to cut its power", w.settings.shutdown / 1000);
        assert!(cut || r.failed_wish.as_ref().is_some_and(|f| f.why.contains(&why)), "{r:?}");
    }
}

/// While it is switched off where it was, both nodes say that, and not that it is about to start.
#[test]
fn one_that_is_being_shut_down_says_so() {
    let (mut said, mut w) = (BTreeSet::new(), quiet());
    (w.prompt, w.hosts.get_mut(&1).unwrap().stays) = (true, true);
    empty(&mut w, 0);
    let end = w.t + 100_000;
    while w.t < end {
        w.until(w.t + 100);
        for n in 0..2 {
            for m in w.nodes[n].ha.as_ref().unwrap().status(w.clock(n)).machines {
                if m.record.left.as_ref().is_some_and(|l| l.to.is_some()) && w.copies(m.id) == [1] && m.record.running.is_none() {
                    said.insert((n, m.text));
                }
            }
        }
    }
    assert!((0..2).all(|n| said.iter().any(|(o, t)| *o == n && t.starts_with("it is being shut down on n1"))), "{said:?}");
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
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(false), now).unwrap();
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
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(false), now).unwrap();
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
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(false), now).unwrap();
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

/// The others answer that they can start it from what they saw before, and it is no longer so on some of them.
#[test]
fn what_a_node_refuses_to_start_goes_to_another() {
    let story = |cannot: &[u64]| {
        let mut w = quiet();
        for h in w.hosts.values_mut() {
            h.remembers = true;
            h.machines.values_mut().chain(h.reachable.values_mut()).for_each(|l| l.seen = "1".into());
        }
        w.until(w.t + 60_000);
        for n in cannot {
            w.hosts.get_mut(n).unwrap().cannot = (1..=MACHINES).map(|m| (m, "its disk is not reachable".into())).collect();
        }
        w.until(w.t + 60_000);
        w.crash(0);
        let (from, mut back, mut refused) = (w.t, BTreeMap::new(), 0);
        while w.t < from + 300_000 {
            w.until(w.t + 100);
            refused = refused.max((1..=MACHINES).map(|m| w.record(m).attempts).max().unwrap());
            assert!((1..=MACHINES).all(|m| w.copies(m).len() < 2) && w.wrong.is_none(), "{:?}", w.wrong);
            for m in (1..=MACHINES).filter(|m| !w.copies(*m).is_empty()) {
                back.entry(m).or_insert(w.t - from);
            }
        }
        println!("{cannot:?} refuse: back after {back:?} ms, {refused} attempts at most");
        assert!((1..=MACHINES).all(|m| w.copies(m).len() == 1), "{cannot:?} {back:?}");
        refused
    };
    assert_eq!(story(&[]), 1);
    assert!(story(&[2]).max(story(&[3])).max(story(&[4])) > 1, "it proves nothing");
    assert!(story(&[2, 3, 4]) > 1, "it proves nothing");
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
        Some(Done { action: Action::Driver(Ask::List { given: None }), sent, reply: Reply::Driver(Ok(Got::Machines(vec![l], BTreeMap::new(), None))) })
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

/// The order was asked for twice with the same epoch, and nobody answered either. Closing the epoch before the claim is
/// withdrawn takes longer than the deadline of the order, so that the epochs are needed is seen without it.
#[test]
fn a_start_that_arrives_late_starts_nothing() {
    assert_eq!(starts_that_arrive_late(None, None).len(), 1);
    assert_eq!(starts_that_arrive_late(None, Some(Weak::WithdrawWithoutClosing)).len(), 1);
    assert_eq!(starts_that_arrive_late(Some(Broken::Epochs), Some(Weak::WithdrawWithoutClosing)).len(), 2, "the epochs are not needed");
    assert_eq!(starts_that_arrive_late(None, Some(Weak::ReleaseWithoutStopping)).len(), 2, "it need not be stopped first");
}

/// The orders to start it are still on their way when the claim is withdrawn, because `oxhive-ha` began again or because
/// nobody answered them. `again`: the VM manager has begun again too, and only knows what it had written. Where it runs
/// then.
fn starts_that_were_withdrawn(weak: Option<Weak>, forgets: bool, again: bool) -> Vec<u64> {
    let (mut w, id) = (quiet(), MACHINES);
    w.prompt = true;
    w.weak = weak;
    w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
    w.crash(0);
    let (mut late, mut first) = (vec![], None);
    let since = w.t;
    loop {
        w.until(w.t + 1);
        assert!(w.t < since + 100_000 && w.copies(id).is_empty(), "{:?}", w.record(id));
        if first.is_some_and(|(_, c)| w.record(id).claim != Some(c)) {
            break;
        }
        let starts = |e: &Ev| matches!(e, Ev::AtManager(op, _) if matches!(&op.action, Action::Driver(Ask::Start { id: m, .. }) if *m == id));
        let Some(k) = w.queue.iter().find(|(_, e)| starts(e)).map(|(k, _)| *k) else { continue };
        let Some(Ev::AtManager(op, _)) = w.queue.remove(&k) else { unreachable!() };
        let Action::Driver(Ask::Start { epoch, .. }) = op.action else { unreachable!() };
        assert!(*first.get_or_insert((op.node, epoch)) == (op.node, epoch));
        if forgets && late.is_empty() {
            w.nodes[op.node].ha = None;
            w.nodes[op.node].ha_life += 1;
            w.at(500, Ev::HaUp(op.node));
        }
        late.push(op);
    }
    assert!(late.len() == if forgets { 1 } else { 2 }, "{} orders", late.len());
    let n = first.unwrap().0;
    w.nodes[n].manager_life += u32::from(again);
    let life = w.nodes[n].manager_life;
    late.into_iter().for_each(|op| w.at(1, Ev::AtManager(op, life)));
    w.until(w.t + 3);
    let copies = w.copies(id);
    w.until(w.t + 60_000);
    assert!(w.wrong.is_none() && w.copies(id).len() == 1, "{:?} {:?}", w.wrong, w.record(id));
    copies
}

#[test]
fn a_start_that_was_withdrawn_does_not_happen() {
    for (forgets, again) in [(true, false), (true, true), (false, false), (false, true)] {
        assert!(starts_that_were_withdrawn(None, forgets, again).is_empty());
        assert_eq!(starts_that_were_withdrawn(Some(Weak::WithdrawWithoutClosing), forgets, again).len(), 1, "it proves nothing");
    }
}

/// The first node is being emptied, and dies with a machine on its way. Returns it.
fn dies_while_it_is_emptied(memory: u32) -> (World, u32) {
    let mut w = quiet();
    let now = w.clock(0);
    w.nodes[0].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[0].ha.as_ref().unwrap(), w.clock(0));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(false), now).unwrap();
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
            Action::Driver(Ask::List { .. }) => Reply::Driver(Ok(Got::Machines(vec![here.clone()], BTreeMap::new(), None))),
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
                Action::Driver(Ask::List { .. }) => Reply::Driver(Ok(Got::Machines(vec![machine(1, 100)], BTreeMap::new(), None))),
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

/// Asks the node `by`, and waits until it has ended. Returns how, and the longest without protection.
fn moved_by_ana(w: &mut World, by: usize, id: u32, to: u64, restart: bool, mut meanwhile: impl FnMut(&mut World)) -> (Wish, u64) {
    // That node may still see it as it was before the last move.
    w.until(w.t + 2_500);
    let asked = w.t;
    let say = loop {
        match w.nodes[by].ha.as_ref().unwrap().move_to(id, to, &yes(restart), "ana", w.clock(by)) {
            Ok(say) => break say,
            Err(e) => assert!(w.t < asked + 10_000, "{e}"),
        }
        w.until(w.t + 100);
    };
    // Until what was asked is written, the last one is still there.
    let mut last = w.record(id).wish;
    w.ask(by, Action::Shared(say));
    let (since, mut bare, mut worst) = (w.t, None, 0);
    loop {
        w.until(w.t + 20);
        meanwhile(w);
        assert!(w.wrong.is_none() && w.copies(id).len() <= 1, "{:?}", w.wrong);
        let m = w.record(id);
        if m.armed { bare = None } else { worst = worst.max(w.t - *bare.get_or_insert(w.t)) }
        if last.is_some() && m.wish != last {
            last = None;
        }
        if last.is_none() && let Some(wish) = m.wish.filter(|x| !x.is_pending()) && m.armed {
            assert_eq!((&wish.by[..], wish.to, wish.restart), ("ana", to, restart));
            return (wish, worst);
        }
        assert!(w.t < since + 200_000, "{:?}", w.record(id));
    }
}

#[test]
fn a_machine_moves_when_a_person_asks_any_node() {
    let mut w = quiet();
    let moves = w.moves;
    // Until it gets there: the network of the simulator cuts one of each four.
    let mut left = 10;
    loop {
        let (wish, _) = moved_by_ana(&mut w, 3, 1, 2, false, |_| {});
        if wish.state == Progress::Done {
            break;
        }
        assert!(wish.state == Progress::Failed && wish.why.contains("network was cut") && w.copies(1) == [1], "{wish:?}");
        left -= 1;
        assert!(left > 0);
    }
    assert!(w.copies(1) == [2] && w.moves == moves + 1 && (2..=MACHINES).all(|m| w.copies(m) == [1]));
    // It cannot leave while it runs: it goes on where it is, unless that was accepted.
    w.hosts.get_mut(&1).unwrap().stays = true;
    let (wish, bare) = moved_by_ana(&mut w, 1, 2, 3, false, |_| {});
    assert!(wish.state == Progress::Failed && wish.why.contains("does not see its disk") && w.copies(2) == [1] && bare == 0, "{wish:?} {bare}");
    let (wish, bare) = moved_by_ana(&mut w, 1, 2, 3, true, |_| {});
    assert!(wish.state == Progress::Done && w.copies(2) == [3] && bare == 0, "{wish:?} {bare}");
}

impl World {
    /// Lets `ms` pass. The system ends what has run for `life` on the nodes of `hungry`, and the proof comes `late`.
    /// With `NO_PROOF` it stops by itself. Returns when each one ended, and where.
    fn starve(&mut self, hungry: &[u64], ms: u64, life: u64, late: u64) -> Vec<(u64, u64)> {
        let (end, mut since, mut ends, mut told) = (self.t + ms, None, vec![], None);
        while self.t < end {
            self.until(self.t + 100);
            let on = self.copies(1);
            assert!(on.len() < 2 && self.wrong.is_none(), "{on:?} {:?}", self.wrong);
            if told.is_some_and(|(_, t)| self.t >= t) {
                let (n, _) = told.take().unwrap();
                let l = self.hosts.get_mut(&n).unwrap().machines.get_mut(&1).unwrap();
                l.starved = l.state == State::Off { why: Off::Crashed };
            }
            let now = on.first().copied();
            if since.is_none_or(|(n, _)| Some(n) != now) {
                since = now.map(|n| (n, self.t));
            }
            if let Some((n, _)) = since.filter(|(n, t)| hungry.contains(n) && self.t >= t + life) {
                self.guest_off(n as usize - 1, 1, 0, Off::Crashed);
                ends.push((self.t, n));
                (since, told) = (None, Some((n, self.t.saturating_add(late))));
                if late == 0 {
                    self.hosts.get_mut(&n).unwrap().machines.get_mut(&1).unwrap().starved = true;
                    told = None;
                }
            }
        }
        ends
    }

    /// Only these can have machine 1.
    fn only(&mut self, nodes: &[u64]) {
        for (n, h) in &mut self.hosts {
            if !nodes.contains(n) {
                h.cannot.insert(1, "its disk is not reachable".into());
            }
        }
        self.until(self.t + 60_000);
    }
}

const TEN_MINUTES: u64 = 600_000;
const NO_PROOF: u64 = u64::MAX;

/// It ends with a higher number than the one it began with, because its lease was lost and given again meanwhile. It counts the same.
#[test]
fn an_end_counts_also_if_its_lease_was_given_again() {
    let story = |weak: Option<Weak>| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.only(&[1]);
        let mut counted = vec![];
        for _ in 0..3 {
            let end = w.t + 200_000;
            while !(w.copies(1) == [1] && w.record(1).running.is_some()) {
                assert!(w.t < end, "{}", w.told(1));
                w.until(w.t + 100);
            }
            w.until(w.t + 5_000);
            let l = w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap();
            // As if it had been renewed with another lease just before.
            let had = l.epoch;
            l.epoch += 1;
            w.guest_off(0, 1, had, Off::Crashed);
            w.until(w.t + 3_000);
            counted.push(w.record(1).ends.iter().map(|e| e.crashed).sum::<u32>());
        }
        counted
    };
    // The first time it was already running when it was protected, so there was no claim to compare with.
    assert_eq!(story(Some(Weak::ForgetNewLeases)), [1; 3], "it proves nothing");
    assert_eq!(story(None), [1, 2, 3]);
}

/// Each node says that it could start it, and no longer can when it is given to it. It says so before it gives it back, so it is not
/// given to it again.
#[test]
fn a_node_that_can_no_longer_start_it_is_not_asked_again() {
    // Its last answer has to be old when it is given to it, and that depends on the instant.
    let story = |weak: Option<Weak>, late: u64| {
        let mut w = quiet();
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.until(w.t + late);
        w.off(0);
        let (end, mut last, mut given) = (w.t + 120_000, Some(1), vec![]);
        while w.copies(1).is_empty() || w.copies(1) == [1] {
            assert!(w.t < end, "{}", w.told(1));
            let to = w.record(1).target;
            if to != last {
                last = to;
                if let Some(n) = to {
                    given.push(n);
                    // The first one no longer can.
                    w.hosts.get_mut(&given[0]).unwrap().cannot.insert(1, "another machine has that number here".into());
                }
            }
            w.until(w.t + 1);
        }
        given.iter().filter(|n| **n == given[0]).count()
    };
    let worst = |weak: Option<Weak>| (0..120).map(|n| story(weak, n * 250)).max().unwrap();
    assert!(worst(Some(Weak::GiveBackWithoutSaying)) > 1, "it proves nothing");
    assert_eq!(worst(None), 1);
}

/// It runs for long enough to be settled, and then the system ends it.
#[test]
fn a_node_without_memory_does_not_get_back_what_it_ended() {
    let story = |weak: Option<Weak>, late: u64| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        let ends = w.starve(&[1], 9 * TEN_MINUTES, 2 * w.settings.settled, late);
        assert_eq!(w.copies(1).len(), 1);
        (ends, w.copies(1)[0], w.record(1))
    };
    let (ends, ..) = story(Some(Weak::ForgetStarved), 0);
    assert!(ends.len() > 2, "it proves nothing: {ends:?}");
    for late in [0, 500, 1_500] {
        let (ends, on, m) = story(None, late);
        assert!(ends.len() == 1 && on != 1 && m.attempts == 0 && !m.gave_up, "{late} {ends:?} {on} {m:?}");
    }
}

/// None of those that can have it has memory: it does not go from one to the other faster than the waits.
#[test]
fn between_nodes_without_memory_the_waits_grow() {
    let story = |weak: Option<Weak>, nodes: &[u64]| {
        let mut w = quiet();
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.only(nodes);
        let life = 2 * w.settings.settled;
        let ends = w.starve(nodes, 9 * TEN_MINUTES, life, 0);
        let off: Vec<u64> = ends.windows(2).map(|e| e[1].0 - e[0].0 - life).collect();
        println!("{nodes:?}: off for {off:?} ms");
        (w, ends, off)
    };
    let (.., off) = story(Some(Weak::WaitTheSame), &[1]);
    assert!(off.len() > 8 && off.iter().all(|t| *t < 250_000), "it proves nothing: {off:?}");
    for nodes in [&[1, 2][..], &[1]] {
        let (w, ends, off) = story(None, nodes);
        // Those that did not have it yet go first, without that wait.
        let back = nodes.len() - 1;
        assert!(off.len() > 8 && off[..back].iter().all(|t| *t < 25_000) && (30_000..45_000).contains(&off[back]) && off[8..].iter().all(|t| *t >= 250_000), "{off:?}");
        assert!(nodes.iter().all(|n| ends.iter().any(|e| e.1 == *n)));
        // A node that waits is not taken for one that does not take it.
        assert!(off.iter().all(|t| *t < 400_000), "{off:?}");
        let m = w.record(1);
        assert!(!m.gave_up && m.note.contains("no other node can have it now"), "{m:?}");
    }
}

/// The others say no for a while, just when it is ended.
#[test]
fn a_short_no_of_the_others_does_not_send_it_back() {
    for (no, back) in [(20_000, false), (60_000, true)] {
        let mut w = quiet();
        w.until(w.t + 60_000);
        let busy = |w: &mut World| (2..=w.nodes.len() as u64).for_each(|n| drop(w.hosts.get_mut(&n).unwrap().cannot.insert(1, "its disk is not reachable".into())));
        busy(&mut w);
        // So that their noes are already known.
        w.until(w.t + 60_000);
        w.guest_off(0, 1, 0, Off::Crashed);
        w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap().starved = true;
        w.until(w.t + no);
        assert!(w.copies(1).is_empty() || back);
        w.hosts.values_mut().for_each(|h| h.cannot.clear());
        w.until(w.t + 60_000);
        assert!(w.wrong.is_none() && w.copies(1).len() == 1 && (w.copies(1) == [1]) == back, "{no} {:?} {:?}", w.copies(1), w.record(1));
    }
}

/// It always stops soon after it is settled, so its attempts never add up.
#[test]
fn a_machine_that_stops_again_and_again_tries_the_others_once() {
    let story = |weak: Option<Weak>, nodes: &[u64]| {
        let mut w = quiet();
        // With lost answers some starts take long and are given to the other node, which is not what this looks at.
        w.prompt = true;
        w.nodes.iter_mut().for_each(|n| n.ha.as_mut().unwrap().weak = weak);
        w.only(nodes);
        let life = 2 * w.settings.settled;
        let ends = w.starve(nodes, 9 * TEN_MINUTES, life, NO_PROOF);
        let off: Vec<u64> = ends.windows(2).map(|e| e[1].0 - e[0].0 - life).collect();
        let on: Vec<u64> = ends.iter().map(|e| e.1).collect();
        println!("{nodes:?}: on {on:?}, off for {off:?} ms");
        w.starve(&[], TEN_MINUTES, life, 0);
        (on, off, w.record(1))
    };
    let (on, off, _) = story(Some(Weak::ForgetCrashes), &[1, 2]);
    // They do not grow.
    assert!(on.len() > 30 && on.iter().all(|n| *n == 1) && off.iter().all(|t| *t < 60_000), "it proves nothing: {on:?} {off:?}");
    let (on, off, m) = story(None, &[1, 2]);
    // Three on each one, and it stays on the second, until the first has gone an hour without it.
    assert!(on[..3] == [1; 3] && on[3..10].iter().all(|n| *n == 2), "{on:?}");
    assert!(off[0] < 10_000 && off[8] >= 250_000 && on.windows(2).filter(|n| n[0] != n[1]).count() <= 2, "{off:?} {on:?}");
    assert!(!m.gave_up, "{m:?}");
    let (on, off, m) = story(None, &[1]);
    assert!(on.len() > 10 && off[8..].iter().all(|t| *t >= 250_000) && !m.gave_up, "{off:?}");
    assert!(m.note.contains("it has stopped by itself on n1") && m.note.contains("the fault may be in the machine"), "{}", m.note);
}

/// Once there is memory again it stays where it is, and after an hour that node is like the others.
#[test]
fn a_node_that_has_memory_again_is_forgiven() {
    let mut w = quiet();
    w.only(&[1]);
    let life = 2 * w.settings.settled;
    assert!(w.starve(&[1], TEN_MINUTES, life, 0).len() > 2);
    assert!(w.starve(&[], 5 * TEN_MINUTES, life, 0).is_empty());
    let m = w.record(1);
    assert!(w.copies(1) == [1] && m.ends.len() == 1, "{m:?}");
    w.starve(&[], 2 * TEN_MINUTES, life, 0);
    assert!(w.copies(1) == [1] && w.record(1).ends.is_empty(), "{:?}", w.record(1));
}

/// An earlier version writes the record without what it does not know.
#[test]
fn the_record_of_what_ended_is_read_by_the_others() {
    let mut m = Machine { identity: "uuid-1".into(), ..Default::default() };
    let without = serde_json::to_string(&m).unwrap();
    assert!(!without.contains("ends") && serde_json::from_str::<Machine>(&without).unwrap() == m);
    m.ends = vec![Ends { node: 1, epoch: 7, starved: 2, crashed: 1, hungry: true }];
    assert_eq!(serde_json::from_str::<Machine>(&serde_json::to_string(&m).unwrap()).unwrap(), m);
}

/// The VM manager says that it can be moved, and then refuses it.
#[test]
fn a_move_that_fails_leaves_its_reason_in_the_log() {
    let mut w = quiet();
    let say = w.nodes[1].ha.as_ref().unwrap().move_to(2, 3, &yes(false), "ana", w.clock(1)).unwrap();
    w.ask(1, Action::Shared(say));
    let end = w.t + 60_000;
    while w.t < end && w.record(2).wish.is_none_or(|x| x.is_pending()) {
        w.until(w.t + 1);
        // It was asked already.
        if w.record(2).moving.is_some() {
            w.hosts.get_mut(&1).unwrap().stays = true;
        }
    }
    let why = w.record(2).wish.unwrap().why;
    let said = &w.nodes[0].ha.as_ref().unwrap().said;
    assert!(!why.is_empty() && said.len() == 1 && said[0] == format!("machine 2 (m2) was not moved from n1 to n3: {why}"), "{why} {said:?}");
    assert!(w.nodes[1..].iter().all(|n| n.ha.as_ref().unwrap().said.is_empty()));
    // The next one goes well, and the record still tells why that one did not.
    w.hosts.get_mut(&1).unwrap().stays = false;
    w.until(w.t + 60_000);
    let say = w.nodes[1].ha.as_ref().unwrap().move_to(2, 4, &yes(false), "ana", w.clock(1)).unwrap();
    w.ask(1, Action::Shared(say));
    w.until(w.t + 60_000);
    let m = w.record(2);
    assert!(m.wish.is_some_and(|x| x.state == Progress::Done) && m.failed_wish.is_some_and(|x| x.to == 3 && x.why == why));
}

#[test]
fn a_move_is_refused_with_its_reason() {
    let mut w = quiet();
    let ask = |w: &World, by: usize, id: u32, to: u64| w.nodes[by].ha.as_ref().unwrap().move_to(id, to, &yes(false), "ana", w.clock(by)).map(drop).unwrap_err();
    assert!(ask(&w, 1, 1, 1).contains("already runs on n1"));
    assert!(ask(&w, 1, 1, 9).contains("no such node"));
    assert!(ask(&w, 1, 9, 2).contains("not protected"));
    let say = w.nodes[1].ha.as_ref().unwrap().move_to(1, 2, &yes(false), "ana", w.clock(1)).unwrap();
    // The node that has it does nothing, so it goes on waiting until the third one has read it.
    w.nodes[0].ha = None;
    w.nodes[0].ha_life += 1;
    w.ask(1, Action::Shared(say));
    w.until(w.t + 3_000);
    assert!(ask(&w, 2, 1, 3).contains("already being moved"));
    let mut w = quiet();
    empty(&mut w, 1);
    w.until(w.t + 5_000);
    assert!(ask(&w, 2, 1, 2).contains("in maintenance"));
    let mut w = quiet();
    empty(&mut w, 0);
    // As soon as the third one reads it: later they are somewhere else.
    let since = w.t;
    while !w.nodes[2].ha.as_ref().unwrap().status(w.clock(2)).nodes[0].maintenance {
        w.until(w.t + 20);
        assert!(w.t < since + 5_000);
    }
    let why: Vec<_> = (1..=MACHINES).filter(|m| w.record(*m).target == Some(1)).map(|m| ask(&w, 2, m, 2)).collect();
    assert!(why.iter().any(|e| e.contains("n1 is in maintenance")) && why.iter().all(|e| e.contains("in maintenance") || e.contains("already being moved")), "{why:?}");
    let mut w = quiet();
    w.old = [0].into();
    w.ha_up(0);
    w.until(w.t + 8_000);
    assert!(ask(&w, 2, 1, 2).contains("earlier version"));
}

/// The VM manager does not answer when it is asked to move it. It may do it later, or never.
#[test]
fn a_move_without_an_answer_is_not_a_failed_one() {
    let asked = |e: &Ev| matches!(e, Ev::AtManager(op, _) if matches!(op.action, Action::Driver(Ask::Migrate { id: 1, .. })));
    for happens in [true, false] {
        let mut w = quiet();
        // Of some move of before.
        w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap().note = "an old reason".into();
        let (mut held, mut due) = (0, None);
        let (wish, _) = moved_by_ana(&mut w, 1, 1, 2, false, |w| {
            if let Some(k) = w.queue.iter().find(|(_, e)| asked(e)).map(|(k, _)| *k).filter(|_| due.is_none()) {
                let e = w.queue.remove(&k).unwrap();
                held += 1;
                if happens {
                    due = Some(w.t + 9_000);
                    w.at(9_000, e);
                }
            }
            let failed = w.record(1).wish.is_some_and(|x| x.state == Progress::Failed);
            assert!(!failed || due.is_none_or(|t| w.t > t), "it is said to have failed before it begins");
        });
        assert_eq!(held, 1);
        if happens {
            // The network of the simulator cuts one of each four.
            let cut = wish.state == Progress::Failed && wish.why == "the network was cut";
            assert!(wish.state == Progress::Done && w.copies(1) == [2] || cut && w.copies(1) == [1], "{wish:?} {:?}", w.copies(1));
        } else {
            assert!(wish.state == Progress::Failed && wish.why.contains("no answer") && w.copies(1) == [1], "{wish:?}");
        }
    }
}

#[test]
fn what_leaves_the_protection_no_longer_waits_to_be_moved() {
    let mut w = quiet();
    let say = w.nodes[1].ha.as_ref().unwrap().move_to(2, 3, &yes(false), "ana", w.clock(1)).unwrap();
    // Its node does nothing: both changes are still there to be seen.
    w.nodes[0].ha = None;
    w.nodes[0].ha_life += 1;
    w.ask(1, Action::Shared(say));
    w.until(w.t + 3_000);
    assert!(w.record(2).wish.is_some_and(|x| x.is_pending()));
    let say = w.nodes[1].ha.as_ref().unwrap().unprotect_request(2).unwrap();
    w.ask(1, Action::Shared(say));
    w.until(w.t + 1_000);
    let m = w.record(2);
    assert!(m.leaving && m.wish.as_ref().is_some_and(|x| x.state == Progress::Failed && x.why.contains("protection was removed")), "{m:?}");
}

/// High availability goes first.
#[test]
fn a_move_ends_if_its_node_dies_or_it_is_switched_off() {
    // The target dies when it is about to start there.
    let mut w = quiet();
    w.hosts.get_mut(&1).unwrap().stays = true;
    let mut dead = false;
    let (wish, _) = moved_by_ana(&mut w, 1, 2, 3, true, |w| if !dead && w.record(2).target == Some(3) {
        w.crash(2);
        dead = true;
    });
    assert!(dead && wish.state == Progress::Failed && wish.why.contains("n3 stopped answering"), "{wish:?}");
    w.until(w.t + 60_000);
    assert!(w.copies(2).len() == 1 && w.record(2).running.is_some());
    // Its node dies before it begins.
    let mut w = quiet();
    let say = w.nodes[1].ha.as_ref().unwrap().move_to(2, 3, &yes(false), "ana", w.clock(1)).unwrap();
    w.nodes[0].ha = None;
    w.nodes[0].ha_life += 1;
    w.ask(1, Action::Shared(say));
    w.until(w.t + 2_000);
    w.crash(0);
    w.until(w.t + 100_000);
    assert!(w.record(2).wish.is_some_and(|x| x.state == Progress::Failed && x.why.contains("n1 stopped answering")) && w.copies(2).len() == 1);
    // A person switches it off before it begins.
    let mut w = quiet();
    w.nodes[0].ha = None;
    w.nodes[0].ha_life += 1;
    for say in [|c: &Core, now| c.move_to(2, 3, &yes(false), "ana", now), |c: &Core, _| c.want(2, Wanted::Stopped)] {
        let say = say(w.nodes[1].ha.as_ref().unwrap(), w.clock(1)).unwrap();
        w.ask(1, Action::Shared(say));
        w.until(w.t + 1_500);
    }
    w.ha_up(0);
    w.until(w.t + 60_000);
    assert!(w.record(2).wish.is_some_and(|x| x.state == Progress::Failed && x.why.contains("asked for it to be off")) && w.copies(2).is_empty());
}

/// A person asks to empty a node with what its plan says now.
/// Everything that a plan or a move asks for, or nothing.
fn yes(all: bool) -> Accepted {
    Accepted { risk: all, stops: all, cut: (1..100).filter(|_| all).collect(), ..Default::default() }
}

fn empty(w: &mut World, n: usize) {
    let now = w.clock(n);
    w.nodes[n].ha.as_mut().unwrap().want_plan(now);
    w.until(w.t + 8_000);
    let (core, now) = (w.nodes[n].ha.as_ref().unwrap(), w.clock(n));
    let say = core.start_maintenance(&core.plan(now).unwrap().id, &yes(true), now).unwrap();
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

const DAMAGED: &str = "protected/1.json is damaged";

/// The first machine of the first node is off, and its files cannot be read.
fn unread(w: &mut World) {
    let l = w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap();
    (l.state, l.note) = (State::Moving, DAMAGED.into());
}

fn read_again(w: &mut World) {
    let l = w.hosts.get_mut(&1).unwrap().machines.get_mut(&1).unwrap();
    assert_eq!(l.state, State::Moving);
    (l.state, l.note) = (State::Off { why: Off::Ended }, String::new());
}

#[test]
fn one_that_cannot_be_read_waits_for_a_person() {
    for dies in [false, true] {
        let mut w = quiet();
        unread(&mut w);
        let end = w.t + 300_000;
        while w.t < end {
            w.until(w.t + 100);
            // Here `copies` counts it, although it is off.
            assert!(w.copies(1) == [1] && w.record(1).target == Some(1), "{:?} {:?}", w.copies(1), w.record(1));
        }
        for n in 0..w.nodes.len() {
            let status = w.nodes[n].ha.as_ref().unwrap().status(w.clock(n));
            let text = &status.machines.iter().find(|m| m.id == 1).unwrap().text;
            assert!(text.contains("a person has to look at it on n1") && text.contains(DAMAGED), "n{}: {text}", n + 1);
        }
        let why = w.nodes[1].ha.as_ref().unwrap().move_to(1, 3, &yes(true), "ana", w.clock(1)).unwrap_err();
        assert!(why.contains(DAMAGED), "{why}");
        if dies {
            w.crash(0);
        } else {
            read_again(&mut w);
        }
        w.until(w.t + 120_000);
        let m = w.record(1);
        assert!(w.wrong.is_none() && w.copies(1).len() == 1 && (w.copies(1) != [1]) == dies && m.armed && m.running.is_some(), "{dies}: {:?} {:?} {m:?}", w.wrong, w.copies(1));
        assert!((2..=MACHINES).all(|m| w.copies(m).len() == 1));
    }
}

/// The healthy ones leave, and the node is not ready while the other is there.
#[test]
fn one_that_cannot_be_read_does_not_hold_the_others() {
    for ends in [false, true] {
        let mut w = quiet();
        unread(&mut w);
        w.until(w.t + 5_000);
        empty(&mut w, 0);
        let plan = w.nodes[0].ha.as_ref().unwrap().plan(w.clock(0)).unwrap();
        assert!(plan.summary.contains(DAMAGED) && plan.warnings.iter().any(|x| x.contains("m1 (1)")), "{plan:?}");
        assert!(plan.blockers.is_empty() && plan.steps.iter().all(|s| s.id != 1), "{plan:?}");
        let end_of_wait = w.t + 300_000;
        while w.t < end_of_wait {
            w.until(w.t + 100);
            assert!(!w.is_flagged(1) && w.phase(1, 1) != Some(crate::model::Phase::Ready));
        }
        assert!((2..=MACHINES).all(|m| w.copies(m).len() == 1 && w.copies(m) != [1] && w.record(m).armed));
        let note = w.nodes[1].ha.as_ref().unwrap().status(w.clock(1)).maintenance[&1].note.clone();
        assert!(note.contains("m1 (1)") && note.contains(DAMAGED), "{note}");
        if ends {
            end(&mut w, 1, 1);
            w.until(w.t + 60_000);
            assert!(w.phase(1, 1).is_none() && !w.is_flagged(1) && w.copies(1) == [1]);
        } else {
            read_again(&mut w);
            w.until(w.t + 120_000);
            assert!(w.copies(1).len() == 1 && w.copies(1) != [1], "{:?} {:?}", w.copies(1), w.record(1));
            assert!(w.is_flagged(1) && w.phase(1, 1) == Some(crate::model::Phase::Ready), "{:?}", w.phase(1, 1));
        }
        assert!(w.wrong.is_none(), "{:?}", w.wrong);
    }
}

// ---- Two nodes and a third vote ----

#[test]
fn two_nodes_and_a_drive_never_run_the_same_and_always_run_it() {
    let count = std::env::var("OXHIVE_HA_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(3_000);
    let failed = std::sync::Mutex::new(vec![]);
    let (starts, takeovers, led, lost) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    each(count, |seed| paired(seed, None, None, false), |seed, w, r| {
        let d = w.drive.unwrap();
        starts.fetch_add(w.starts, Ordering::Relaxed);
        takeovers.fetch_add(w.takeovers, Ordering::Relaxed);
        led.fetch_add(d.led, Ordering::Relaxed);
        lost.fetch_add(d.lost, Ordering::Relaxed);
        r.is_err_and(|e| {
            failed.lock().unwrap().push((seed, e));
            true
        })
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, e)) = failed.first() {
        let trace = paired(*seed, None, None, true).0.trace.unwrap();
        panic!("seed {seed}: {e}\n{}\nseed {seed}: {e}", trace[trace.len().saturating_sub(150)..].join("\n"));
    }
    println!("{count} seeds, {starts:?} starts, {takeovers:?} with a lease, {led:?} times led with the drive alone, {lost:?} times it forgot");
    assert!(count < 100 || led.into_inner() > count && lost.into_inner() > count / 20);
}

/// The same rules hold it up, and one that only two nodes need.
#[test]
fn two_nodes_go_wrong_without_their_rules() {
    let rules = [
        (Some(Broken::DriveForgets), None),
        (Some(Broken::Deadlines), None),
        (Some(Broken::SuspendedClock), None),
        (Some(Broken::Clocks), None),
        (None, Some(Weak::TakeWithoutWaiting)),
        (None, Some(Weak::DeadlineFromReply)),
        (None, Some(Weak::ArmWithoutDeadline)),
    ];
    for (broken, weak) in rules {
        let found = std::sync::Mutex::new(None);
        each(20_000, |seed| paired(seed, broken, weak, false), |seed, _, r| match r {
            Err(e) if e.contains("runs at once") || e.contains("still runs") => {
                found.lock().unwrap().get_or_insert((seed, e));
                true
            }
            _ => false,
        });
        let found = found.into_inner().unwrap();
        println!("{broken:?} {weak:?}: {found:?}");
        assert!(found.is_some(), "nothing goes wrong without {broken:?} {weak:?}");
    }
}

/// Two nodes with a drive, and machine 1 protected on the first.
fn two_and_one_machine(seed: u64) -> World {
    let mut w = World::of(seed, None, None, true, true);
    w.queue.retain(|_, e| !matches!(e, Ev::Fault | Ev::User | Ev::Person | Ev::Calm));
    (w.calm, w.prompt) = (true, true);
    for h in w.hosts.values_mut() {
        h.cannot.clear();
        h.machines.clear();
    }
    w.hosts.get_mut(&1).unwrap().machines = [(1, Local { state: State::Running { until: None }, ..machine(1, 100) })].into();
    w.until(10_000);
    let say = w.nodes[0].ha.as_ref().unwrap().protect(1, 1, w.clock(0)).unwrap();
    w.ask(0, Action::Shared(say));
    w.until(30_000);
    w
}

/// A cable that fails again and again is of both nodes: neither of them is better than the other.
#[test]
fn two_nodes_that_are_all_cut_again_and_again_do_not_wait_for_longer_each_time() {
    let mut w = two_and_one_machine(13);
    w.until(w.t + 90_000);
    for turn in 0..4 {
        w.sides[0] = 1;
        w.drive.as_mut().unwrap().reach = [false; 2];
        w.until(w.t + 60_000);
        assert!(w.copies(1).is_empty(), "nobody decides");
        w.sides[0] = 0;
        w.drive.as_mut().unwrap().reach = [true; 2];
        let since = w.t;
        while w.copies(1).len() != 1 {
            assert!(w.t < since + 150_000, "turn {turn}: {}", w.told(1));
            w.until(w.t + 1_000);
        }
        println!("turn {turn}: it runs after {} s", (w.t - since) / 1_000);
        w.until(w.t + 90_000);
    }
}

#[test]
fn the_third_vote_counts_for_what_is_promised() {
    let mut w = two_and_one_machine(12);
    let told = |w: &World| w.nodes[0].ha.as_ref().unwrap().status(w.clock(0));
    let s = told(&w);
    assert!(s.warnings.is_empty() && !s.machines[0].undecided && s.machines[0].could_start_on == ["n2"], "{s:?}");
    // Without the drive the machine goes on, and it is said what is missing.
    w.drive.as_mut().unwrap().reach = [false; 2];
    w.until(w.t + 60_000);
    let s = told(&w);
    assert!(w.copies(1) == [1] && s.machines[0].undecided && s.warnings.iter().any(|e| e.contains("1 of the 3 votes does not answer: the shared drive nas")), "{s:?}");
    let e = &s.machines[0].cannot["n2"];
    assert!(e.contains("only 1 of the 3 votes") && e.contains("the shared drive nas, which does not answer"), "{e}");
    // With it, the other node takes it over.
    w.drive.as_mut().unwrap().reach = [true; 2];
    w.until(w.t + 10_000);
    w.crash(0);
    let since = w.t;
    while w.copies(1) != [2] {
        assert!(w.t < since + 90_000, "nobody starts it");
        w.until(w.t + 1_000);
    }
    println!("it works on the other node after {} s", (w.t - since) / 1_000);
}
