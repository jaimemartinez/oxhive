//! Every decision of a node, without clock, disk or network: `step` receives the time and what
//! came back, and says what to ask next. It looks at the whole state each time instead of
//! remembering where it was, so it can stop at any point and go on from what it finds.
//!
//! The rules that keep a machine from running twice are marked with `RULE`; docs/HA.md
//! explains why they are enough. Emptying a node is in `drain` and what people see in `ask`.

mod ask;
mod drain;
mod wish;

pub use ask::{MachineStatus, NodeStatus, Status};
pub use drain::Place;

use crate::clock::Ms;
use crate::driver::{Ask, Failure, Got, Local, NodeRef, Off, State};
use crate::model::*;
use crate::plan::{Key, Load, Site, World};
use crate::shared::{Choice, Heard, Say, Snapshot};
use oxhive_placement::promise::{Given, Memory, Promise};
use oxhive_placement::rules::{self, Book};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Shared(Say),
    Driver(Ask),
}

#[derive(Clone, Debug)]
pub enum Reply {
    Shared(Result<Heard, Failure>),
    Driver(Result<Got, Failure>),
}

/// Something asked before, with the time just before asking.
#[derive(Clone, Debug)]
pub struct Done {
    pub action: Action,
    pub sent: Ms,
    pub reply: Reply,
}

/// Things that are asked one at a time.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lane {
    Read,
    List,
    Lease(String),
    Record(String),
    Machine(u32),
    CanStart(u32),
    CanMove(u32, u64),
    Flag,
}

/// A lease of this node, until when its own clock says.
#[derive(Clone, Copy, Debug)]
struct Own {
    epoch: u64,
    until: Ms,
    renewed: Ms,
    /// When it was asked for, or found here by a new process.
    since: Ms,
}

/// Last renewal of somebody's lease and when this node saw it.
#[derive(Clone, Copy, Debug)]
struct Watch {
    epoch: u64,
    renewed: u64,
    at: Ms,
}

#[derive(Clone, Debug, Default)]
struct Presence {
    up: bool,
    since: Ms,
    drops: Vec<Ms>,
}

/// Rules that the tests break on purpose, to check that the simulator notices.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weak {
    DeadlineFromReply,
    StartWithoutClaim,
    /// Does no harm to the copies, but stops machines when a renewal is lost.
    OneRenewal,
    /// Nor closing it before its claim is withdrawn, which is enough by itself.
    ReleaseWithoutStopping,
    TakeWithoutWaiting,
    ArmWithoutDeadline,
    /// The deadline that the list tells is enough, also if it is from before the guard was asked to let go.
    ArmFromAnOldList,
    ArmWithoutMark,
    MoveWhileArmed,
    DeleteWithoutLease,
    PlaceWithoutRules,
    FlagBeforeEmpty,
    OpenUntilFlagged,
    FlagFromAnOldRecord,
    CoordinateBeforeReading,
    CoordinatorForEver,
    WaitForEver,
    SayNothing,
    GiveToTheGone,
    ForgetStarved,
    WithdrawWithoutClosing,
    ForgetCrashes,
    ForgetLocked,
    WaitTheSame,
    CountTheSilent,
    ForgetNewLeases,
    GiveBackWithoutSaying,
    WaitForTheFree,
    DeleteWithoutAsking,
    LetBothRun,
    OnlyTheNodeThatWasSaid,
    HoldWithoutAsking,
    /// Whoever was removed from the cluster counts as gone at once.
    RemovedIsGone,
    /// Not a rule: it does as the first version did.
    EarlierVersion,
}

const RETRY: Ms = 1_000;
/// Before a machine goes back to a node that had no memory left for it. A no of the others may be about something
/// that ends soon.
const BEFORE_BACK: Ms = 30_000;
/// A lease granted or renewed within this says that the cluster saves without effort. A disk with 0.4 s for
/// each write takes longer.
const QUICK: Ms = 1_000;
/// A node that did not take what it was given is tried again after this. It may have nothing new to write, and what it did not
/// take may be of a time when it was cut off.
const DEAF: Ms = 180_000;
const REPORT_EVERY: Ms = 5_000;
/// An answer about starting is asked again if it is older than this when it matters.
const FRESH_ANSWER: Ms = 5_000;
/// A failed move to a node is tried again after this, then after twice that, and so on. Each time the
/// machine is without protection until it is known how it went.
const MOVE_RETRY: Ms = 10_000;
/// What a machine has to have left of its deadline to be let go: longer than the VM manager is waited for.
const FREE_ROOM: Ms = 7_000;
/// A move that the VM manager did not answer to may begin later: it is not taken for failed before.
const MOVE_LATE: Ms = 12_000;
/// One that was asked to shut down may still do it for this long after that was given up.
const LATE_OFF: Ms = 600_000;
const MAX_BACKOFF: Ms = 300_000;
const HOUR: Ms = 3_600_000;
/// Between two starts on the same node while another one has the disks locked, if it is not seen before that they are free.
const LOCK_RETRY: Ms = 10_000;
/// Meanwhile it is looked at this often.
const LOCK_LOOK: Ms = 2_000;
/// Servers usually give up the locks of a node that failed after 90 s.
const LOCK_LONG: Ms = 300_000;
/// Two refusals further apart than this are not the same wait.
const LOCK_GAP: Ms = 120_000;
/// Failures on the node where it runs before trying another one.
const TRIES_HERE: u32 = 3;
/// In the note of a machine that is off at a node that cannot leave it to the others.
const NOBODY: &str = "no node may start it";

#[derive(Default)]
pub struct Core {
    s: Settings,
    snap: Snapshot,
    /// When the last snapshot was asked for.
    snap_at: Option<Ms>,
    snap_error: Option<String>,
    write_error: Option<String>,
    machines: BTreeMap<u32, (Machine, u64)>,
    /// The last one known with each number, also once its record is gone.
    identities: BTreeMap<u32, String>,
    reports: BTreeMap<u64, (Report, u64)>,
    /// The last known `seen` of each protected machine: the node that had it may say nothing more.
    seen: BTreeMap<u32, String>,
    /// The cluster has taken a write of the maintenance of this node from this process, so it goes on.
    goes_on: bool,
    /// When the last order about its flag was answered, and until when one without an answer may still arrive.
    flag_told: Option<Ms>,
    /// Why the cluster did not let this node leave.
    not_removed: Option<String>,
    flag_late: Option<Ms>,
    /// Who this node is for the server of each drive.
    drives: BTreeMap<String, String>,
    for_machines: Option<Memory>,
    maintenance: BTreeMap<u64, (Maintenance, u64)>,
    /// None if they cannot be read: a machine that is off is worse than a rule that is not met.
    rules: Book,
    unreadable: BTreeSet<String>,
    /// Version of each record and when this node first saw it.
    versions: BTreeMap<String, (u64, Ms)>,
    watches: BTreeMap<String, Watch>,
    presence: BTreeMap<u64, Presence>,
    /// Nodes that did not take what they were given, and have written nothing since. And when that was seen.
    deaf: BTreeMap<u64, Ms>,
    own: BTreeMap<String, Own>,
    /// Last try on each lease or record, and why it was refused.
    tried: BTreeMap<String, Ms>,
    refused: BTreeMap<String, String>,
    /// Records just written: what the snapshot says about them is old until the next one.
    written: BTreeMap<String, Ms>,
    local: BTreeMap<u32, Local>,
    local_at: Option<Ms>,
    local_error: Option<String>,
    /// When the last order about each machine finished: a list asked for earlier does not count.
    ordered: BTreeMap<u32, Ms>,
    /// Epoch up to which the VM manager has confirmed that nothing can start.
    fenced: BTreeMap<u32, u64>,
    busy: BTreeSet<Lane>,
    /// Renewals of each lease without an answer yet.
    renewing: BTreeMap<String, u32>,
    /// The last lease that was granted or renewed came within `QUICK`.
    quick: bool,
    /// Claims made by this process: those of an earlier one may have been used.
    claims: BTreeSet<(u32, u64)>,
    failed_start: BTreeMap<u32, (u64, String)>,
    /// The ones that failed because the disks were locked or their drive did not answer, with their epoch.
    locked_start: BTreeMap<u32, u64>,
    /// First and last time in a row that this node was refused the disks.
    locked: BTreeMap<u32, (Ms, Ms)>,
    /// Those that were seen free, and then the start was refused all the same: the next one waits for its time.
    misled: BTreeSet<u32>,
    /// Epoch of the last start of each machine that nobody answered.
    unanswered: BTreeMap<u32, u64>,
    /// Epoch that is being closed to withdraw a claim, and how many times that was refused.
    closing: BTreeMap<u32, (u64, u32)>,
    /// Since when only nodes that had no memory left are left for each one.
    cornered: BTreeMap<u32, Ms>,
    failed_order: BTreeMap<u32, String>,
    can_start: BTreeMap<u32, (Answer, Ms)>,
    can_move: BTreeMap<(u32, u64), (Answer, Ms)>,
    /// Since what hour the answers to that come too late.
    silent: BTreeMap<(u32, u64), String>,
    asked_move: BTreeMap<u32, u64>,
    /// The next answer about the record of each says whether the one here is a second copy, and those of which it did.
    proving: BTreeSet<u32>,
    second: BTreeSet<u32>,
    /// Those that nobody answered: until when to wait for them, the note that the machine already had, and the error.
    late_move: BTreeMap<u32, (Ms, String, String)>,
    /// When this node first saw that a person wants to move each one.
    wishing: BTreeMap<u32, Ms>,
    /// Epoch of the last of the `ends` of a machine on a node, and when it was read.
    ended: BTreeMap<(u32, u64), (u64, Ms)>,
    /// When it failed last, how many times in a row, and why.
    failed_move: BTreeMap<(u32, u64), (Ms, u32, String)>,
    shutting: BTreeMap<u32, Ms>,
    /// Those that did not shut down in time and stay here: with which epoch they ran, and when it was given up.
    kept: BTreeMap<u32, (u64, Ms)>,
    up_since: BTreeMap<u32, Ms>,
    held_back: BTreeMap<u32, Ms>,
    /// Being unprotected on behalf of a node that is gone.
    taking: BTreeSet<u32>,
    /// Why each machine waits, when it is not written in its record.
    why: BTreeMap<u32, String>,
    reported: Option<Ms>,
    plan_asked: Option<Ms>,
    /// Machines about which somebody asks where they could be moved.
    move_asked: BTreeMap<u32, Ms>,
    /// Machine sent to start elsewhere, which the next one waits for.
    stepping: Option<(u32, Ms)>,
    /// When an order about each machine was last refused.
    denied: BTreeMap<u32, Ms>,
    now: Ms,
    /// For the log of this node: the next change of a record writes over its reason.
    pub(crate) said: Vec<String>,
    out: Vec<Action>,
    #[cfg(test)]
    pub weak: Option<Weak>,
}

macro_rules! weak {
    ($self:ident, $rule:ident) => {{
        #[cfg(test)]
        let weak = $self.weak == Some(crate::core::Weak::$rule);
        #[cfg(not(test))]
        let weak = false;
        weak
    }};
}
use weak;

impl Core {
    pub fn new(s: Settings) -> Self {
        Self { s, ..Default::default() }
    }

    pub fn me(&self) -> u64 {
        self.snap.id
    }

    pub fn step(&mut self, now: Ms, done: Option<Done>) -> Vec<Action> {
        self.now = now;
        if let Some(d) = done {
            self.finish(now, d);
        }
        self.look(now);
        if self.snap_at.is_some() {
            self.keep_leases(now);
            let mut ids: Vec<(u32, u32)> = self.machines.iter().map(|(id, (m, _))| (m.order, *id)).collect();
            ids.extend(self.local.keys().filter(|id| !self.machines.contains_key(id)).map(|id| (0, *id)));
            // Asked to move, and gone without a trace.
            ids.extend(self.asked_move.keys().filter(|id| !self.machines.contains_key(id) && !self.local.contains_key(id)).map(|id| (0, *id)));
            ids.sort_unstable();
            for (_, id) in ids {
                self.attend(id, now);
            }
            self.coordinate(now);
            self.report(now);
            self.maintain(now);
        }
        std::mem::take(&mut self.out)
    }

    // ---- Asking ----

    fn send(&mut self, action: Action) -> bool {
        let lane = lane(&action);
        if let Action::Shared(Say::Renew { lease, .. }) = &action {
            // More than one may be on its way, but none beside a request or a release.
            if self.busy.contains(&lane) {
                return false;
            }
            *self.renewing.entry(lease.clone()).or_default() += 1;
        } else if matches!(&lane, Lane::Lease(l) if self.renewing.contains_key(l)) || !self.busy.insert(lane) {
            // RULE: a lease is not given back while a renewal could still bring it back.
            return false;
        }
        self.out.push(action);
        true
    }

    fn due(&self, key: &str, now: Ms) -> bool {
        self.tried.get(key).is_none_or(|t| now >= t + RETRY)
    }

    /// At most one try per second for each `key`.
    fn try_shared(&mut self, say: Say, key: &str, now: Ms) {
        if self.due(key, now) && self.send(Action::Shared(say)) {
            self.tried.insert(key.into(), now);
        }
    }

    fn put<T: Serialize>(&mut self, key: String, value: Option<&T>, expect: u64, now: Ms) -> bool {
        let value = value.map(|v| serde_json::to_string(v).expect("records are plain data"));
        let tried = format!("put {key}");
        if !self.due(&tried, now) || !self.send(Action::Shared(Say::Put { key, value, expect })) {
            return false;
        }
        self.tried.insert(tried, now);
        true
    }

    /// Changes the record of a machine, unless somebody has done it since it was read.
    fn change(&mut self, id: u32, now: Ms, f: impl FnOnce(&mut Machine)) -> bool {
        let Some((mut m, version)) = self.machines.get(&id).cloned() else { return false };
        let waited = m.wish.as_ref().is_some_and(Wish::is_pending);
        let from = m.target;
        f(&mut m);
        m.note = clean(&m.note);
        let sent = self.put(machine_key(id), Some(&m), version, now);
        if sent && waited && let Some(w) = m.wish.as_ref().filter(|w| w.state == Progress::Failed) {
            let from = from.map_or("no node".into(), |n| self.name(n));
            self.said.push(format!("machine {id} ({}) was not moved from {from} to {}: {}", m.name, self.name(w.to), clean(&w.why)));
        }
        sent
    }

    /// What has just been refused is not asked again at once.
    fn order(&mut self, ask: Ask) -> bool {
        let action = Action::Driver(ask);
        if let Lane::Machine(id) = lane(&action)
            && self.denied.get(&id).is_some_and(|t| self.now < t + RETRY)
        {
            return false;
        }
        self.send(action)
    }

    fn look(&mut self, now: Ms) {
        let known = [self.snap_at.is_some(), self.local_at.is_some()];
        for ((key, action), known) in [("read", Action::Shared(Say::Read)), ("list", Action::Driver(Ask::List { given: self.given() }))].into_iter().zip(known) {
            // In an upgrade the others start with this module, and its machines have a deadline.
            let every = if known { self.s.poll } else { self.s.poll / 5 };
            let due = self.tried.get(key).is_none_or(|t| now >= t + every);
            if due && self.send(action) {
                self.tried.insert(key.into(), now);
            }
        }
    }

    /// Without waiting for its turn, unless both are known from `since` on.
    pub fn look_again(&mut self, since: Ms) -> bool {
        for (key, at) in [("read", self.snap_at), ("list", self.local_at)] {
            if at < Some(since) {
                self.tried.remove(key);
            }
        }
        self.snap_at.min(self.local_at) >= Some(since)
    }

    /// The memory with which this node is in the cluster, unless it is all that it has.
    fn given(&self) -> Option<Given> {
        let n = self.snap.nodes.iter().find(|n| n.id == self.snap.id).filter(|_| self.snap.memory != Choice::Automatic)?;
        Some(Given { mib: n.capacity.memory_mib, chosen: self.snap.memory == Choice::Chosen })
    }

    // ---- What comes back ----

    fn finish(&mut self, now: Ms, d: Done) {
        match &d.action {
            Action::Shared(Say::Renew { lease, .. }) => match self.renewing.get_mut(lease) {
                Some(n) if *n > 1 => *n -= 1,
                _ => drop(self.renewing.remove(lease)),
            },
            a => drop(self.busy.remove(&lane(a))),
        }
        match (d.action, d.reply) {
            (Action::Shared(say), Reply::Shared(r)) => self.heard(now, d.sent, say, r),
            (Action::Driver(ask), Reply::Driver(r)) => self.got(now, d.sent, ask, r),
            _ => {}
        }
    }

    fn heard(&mut self, now: Ms, sent: Ms, say: Say, r: Result<Heard, Failure>) {
        if !matches!(say, Say::Read) && r.is_ok() {
            // To see the result without waiting for the next turn.
            self.tried.remove("read");
        }
        match (say, r) {
            (Say::Read, Ok(Heard::Snapshot(s))) => {
                self.snap_error = None;
                self.learn(now, sent, *s);
            }
            (Say::Read, Err(Failure::Refused(e) | Failure::Unknown(e))) => self.snap_error = Some(e),
            (Say::Acquire { lease, .. } | Say::Renew { lease, .. }, Ok(Heard::Lease { epoch, lasts })) => {
                self.refused.remove(&lease);
                self.quick = now < sent + QUICK;
                // RULE: it counts from before asking, however long the answer took.
                let from = if weak!(self, DeadlineFromReply) { now } else { sent };
                let new = Own { epoch, until: from + lasts, renewed: sent, since: sent };
                let o = self.own.entry(lease).or_insert(new);
                if o.epoch < epoch {
                    *o = new;
                } else if o.epoch == epoch {
                    // The answers may come in another order.
                    (o.until, o.renewed) = (o.until.max(new.until), o.renewed.max(sent));
                }
            }
            (Say::Renew { lease, epoch }, Err(Failure::Refused(e))) => {
                if self.own.get(&lease).is_none_or(|o| o.epoch <= epoch) {
                    self.own.remove(&lease);
                    self.refused.insert(lease, e);
                }
            }
            (Say::Acquire { lease, .. }, Err(Failure::Refused(e) | Failure::Unknown(e))) => {
                self.refused.insert(lease, e);
            }
            (Say::Flag { .. }, r) => {
                self.flag_told = Some(now);
                if matches!(r, Err(Failure::Unknown(_))) {
                    self.flag_late = Some(now + self.s.lease);
                }
            }
            (Say::Remove { .. }, r) => self.not_removed = r.err().map(|(Failure::Refused(e) | Failure::Unknown(e))| e),
            (Say::Put { key, .. }, r) => {
                if key == maintenance_key(self.me()) {
                    self.goes_on = r.is_ok();
                }
                if let Some(id) = key.strip_prefix("ha-vm-").and_then(|n| n.parse().ok())
                    && self.proving.remove(&id)
                    && r.is_ok()
                {
                    self.second.insert(id);
                }
                self.written.insert(key, now);
                match r {
                    Ok(_) => self.write_error = None,
                    // Somebody else changed it first: it is read again and thought over.
                    Err(Failure::Refused(e)) if e.contains("has changed") => {}
                    Err(Failure::Refused(e)) => self.write_error = Some(e),
                    Err(Failure::Unknown(_)) => {}
                }
            }
            _ => {}
        }
    }

    fn learn(&mut self, now: Ms, sent: Ms, s: Snapshot) {
        for (key, r) in &s.records {
            if self.versions.get(key).is_some_and(|(v, _)| *v == r.version) {
                continue;
            }
            self.versions.insert(key.clone(), (r.version, now));
            let number = |p: &str| key.strip_prefix(p).and_then(|n| n.parse::<u64>().ok());
            if let Some(n) = number("ha-node-") {
                self.deaf.remove(&n);
            }
            let read = if let Some(id) = number("ha-vm-").and_then(|n| u32::try_from(n).ok()) {
                serde_json::from_str(&r.value).map(|m: Machine| {
                    self.identities.insert(id, m.identity.clone());
                    if m.claim.or(m.running).is_some() && let Some(n) = m.target {
                        self.deaf.remove(&n);
                    }
                    self.machines.insert(id, (m, r.version));
                })
            } else if let Some(id) = number("ha-node-") {
                serde_json::from_str(&r.value).map(|m| drop(self.reports.insert(id, (m, r.version))))
            } else if let Some(id) = number("ha-maint-") {
                serde_json::from_str(&r.value).map(|m| drop(self.maintenance.insert(id, (m, r.version))))
            } else if key == rules::RECORD {
                let read = Book::read(&r.value);
                let ok = read.is_ok();
                self.rules = read.unwrap_or_default();
                if ok { Ok(()) } else { Err(serde::de::Error::custom("not valid")) }
            } else {
                continue;
            };
            match read {
                Ok(()) => self.unreadable.remove(key),
                Err(_) => self.unreadable.insert(key.clone()),
            };
        }
        self.versions.retain(|k, _| s.records.contains_key(k));
        self.unreadable.retain(|k| s.records.contains_key(k));
        // What cannot be read is not acted upon: a newer version may have written it.
        let bad = &self.unreadable;
        let there = |k: String| s.records.contains_key(&k) && !bad.contains(&k);
        if !there(rules::RECORD.into()) {
            self.rules = Book::default();
        }
        self.machines.retain(|id, _| there(machine_key(*id)));
        self.reports.retain(|id, _| there(node_key(*id)));
        self.seen.retain(|id, _| self.machines.contains_key(id));
        self.closing.retain(|id, _| self.machines.contains_key(id));
        self.cornered.retain(|id, _| self.machines.get(id).is_some_and(|(m, _)| !m.ends.is_empty()));
        self.ended.retain(|(id, n), _| self.machines.get(id).is_some_and(|(m, _)| m.ends.iter().any(|e| e.node == *n)));
        for (id, (m, _)) in &self.machines {
            for e in &m.ends {
                let known = self.ended.entry((*id, e.node)).or_insert((e.epoch, now));
                if known.0 != e.epoch {
                    *known = (e.epoch, now);
                }
            }
        }
        self.maintenance.retain(|id, _| there(maintenance_key(*id)));

        for l in &s.leases {
            if self.watches.get(&l.vm).is_none_or(|w| (w.epoch, w.renewed) != (l.epoch, l.renewed)) {
                self.watches.insert(l.vm.clone(), Watch { epoch: l.epoch, renewed: l.renewed, at: now });
            }
        }
        self.watches.retain(|k, _| s.leases.iter().any(|l| l.vm == *k));
        self.snap = s;
        self.snap_at = Some(sent);
        for id in self.snap.nodes.iter().map(|n| n.id).collect::<Vec<_>>() {
            let up = self.alive(id, now);
            let p = self.presence.entry(id).or_insert(Presence { up, since: now, drops: vec![] });
            if p.up != up {
                (p.up, p.since) = (up, now);
                if !up {
                    p.drops.push(now);
                }
            }
            p.drops.retain(|t| now < t + HOUR);
        }
    }

    fn got(&mut self, now: Ms, sent: Ms, ask: Ask, r: Result<Got, Failure>) {
        let id = match &ask {
            Ask::List { .. } => {
                match r {
                    Ok(Got::Machines(l, drives, for_machines)) => {
                        (self.drives, self.for_machines) = (drives, for_machines);
                        self.local = l.into_iter().map(|l| (l.id, l)).collect();
                        // If it comes back, what was said before it left does not count.
                        let local = &self.local;
                        let runs = |id: &u32| local.get(id).is_some_and(|l| matches!(l.state, State::Running { .. } | State::Moving));
                        self.can_move.retain(|(id, _), _| runs(id));
                        self.silent.retain(|(id, _), _| runs(id));
                        self.local_at = Some(sent);
                        self.local_error = None;
                    }
                    Err(Failure::Refused(e) | Failure::Unknown(e)) => self.local_error = Some(e),
                    Ok(_) => self.local_error = Some("unexpected answer from the VM manager".into()),
                }
                return;
            }
            Ask::CanStart { id, .. } => {
                self.can_start.insert(*id, (answer(r), now));
                return;
            }
            Ask::CanMove { id, to } => {
                let (key, a) = ((*id, to.id), answer(r));
                if a.late {
                    self.silent.entry(key).or_insert_with(|| {
                        let m = crate::runner::unix() / 60;
                        format!("{:02}:{:02} UTC", m / 60 % 24, m % 60)
                    });
                } else {
                    self.silent.remove(&key);
                }
                self.can_move.insert(key, (a, now));
                return;
            }
            Ask::Start { id, .. } | Ask::Extend { id, .. } | Ask::Mark { id, .. } | Ask::Shutdown { id, .. } => *id,
            Ask::Stop { id, .. } | Ask::Free { id, .. } | Ask::Migrate { id, .. } | Ask::Hold { id, .. } => *id,
        };
        self.ordered.insert(id, now);
        self.tried.remove("list");
        if matches!(r, Err(Failure::Refused(_))) {
            self.denied.insert(id, now);
        }
        let error = match &r {
            Err(Failure::Refused(e) | Failure::Unknown(e)) => Some(clean(e)),
            Ok(_) => None,
        };
        match (&ask, error) {
            // No answer is not a no. It is asked again with the same epoch, which starts it once at most, and
            // if it had started, the next list says so.
            (Ask::Start { epoch, .. }, Some(_)) if matches!(r, Err(Failure::Unknown(_))) && self.unanswered.insert(id, *epoch) != Some(*epoch) => {}
            (Ask::Start { epoch, .. }, Some(e)) => drop(self.failed_start.insert(id, (*epoch, e))),
            (Ask::Start { epoch, .. }, None) if let Ok(Got::Locked(why)) = &r => {
                self.failed_start.insert(id, (*epoch, clean(why)));
                self.locked_start.insert(id, *epoch);
            }
            // RULE: only the answer to these proves that a start still on its way will not happen.
            (Ask::Stop { epoch, .. } | Ask::Free { epoch, .. }, None) => {
                let f = self.fenced.entry(id).or_default();
                *f = (*f).max(*epoch);
            }
            (Ask::Mark { epoch, .. } | Ask::Stop { epoch, .. }, Some(_)) if matches!(r, Err(Failure::Refused(_))) && self.closing.get(&id).is_some_and(|(e, _)| e == epoch) => {
                self.closing.get_mut(&id).unwrap().1 += 1;
            }
            (Ask::Migrate { to, .. }, Some(e)) if matches!(r, Err(Failure::Refused(_))) => {
                self.asked_move.remove(&id);
                self.move_failed(id, to.id, e, now);
            }
            // It goes on where it is, protected again, and not without knowing whether it still has its deadline.
            (Ask::Free { .. }, Some(e)) => {
                if let Some(to) = self.machines.get(&id).and_then(|(m, _)| m.moving) {
                    self.move_failed(id, to, e.clone(), now);
                }
                self.failed_order.insert(id, e);
            }
            // No answer is not a no: the list tells.
            (Ask::Migrate { .. }, Some(e)) => {
                let had = self.local.get(&id).map(|l| clean(&l.note)).unwrap_or_default();
                self.late_move.insert(id, (now + MOVE_LATE, had, e));
            }
            (Ask::Extend { until, .. }, None) => {
                self.failed_order.remove(&id);
                if let Some(State::Running { until: Some(u) }) = self.local.get_mut(&id).map(|l| &mut l.state) {
                    *u = (*u).max(*until);
                }
            }
            (Ask::Mark { .. }, None) => drop(self.failed_order.remove(&id)),
            (_, Some(e)) => drop(self.failed_order.insert(id, e)),
            _ => {}
        }
    }

    // ---- What is known ----

    /// To write a record, or to create it: then, an old copy of the request will not do it again.
    fn version(&self, key: &str) -> u64 {
        self.versions.get(key).map_or(self.snap.applied, |(v, _)| *v)
    }

    fn holds(&self, lease: &str, now: Ms) -> Option<Own> {
        self.own.get(lease).copied().filter(|o| now < o.until)
    }

    /// It was made coordinator and has not read yet what was written before that, or its renewals are answered and
    /// it no longer sees them in what it reads.
    fn behind(&self) -> bool {
        let unread = self.own.get(COORDINATOR).is_some_and(|o| self.snap.applied < o.epoch);
        (unread || self.unseen(COORDINATOR)) && !weak!(self, CoordinateBeforeReading)
    }

    /// The renewals of this lease of its own are answered, but it does not see them in what it reads. After a cut
    /// it counts from when it got the lease back.
    fn unseen(&self, lease: &str) -> bool {
        let seen = self.watches.get(lease).map_or(0, |w| w.at);
        self.own.get(lease).is_some_and(|o| o.since.max(seen) + 3 * self.s.renew_every < o.renewed)
    }

    /// RULE: a node that comes back is answered by the cluster before it has caught up. With what it knew when it
    /// left, the others are gone.
    fn coordinates(&self, now: Ms) -> bool {
        self.holds(COORDINATOR, now).is_some() && !self.behind()
    }

    /// Whoever does not catch up lets the lease lapse, and gives the others time to take it.
    fn stands_aside(&self, now: Ms) -> bool {
        self.behind() && self.own.get(COORDINATOR).is_some_and(|o| now < o.until + 2 * self.s.lease) && !weak!(self, CoordinatorForEver)
    }

    #[cfg(test)]
    pub fn holding(&self, now: Ms) -> Vec<(String, u64)> {
        self.own.iter().filter(|(_, o)| now < o.until).map(|(l, o)| (l.clone(), o.epoch)).collect()
    }

    #[cfg(test)]
    pub fn known(&self, id: u32) -> Option<&Machine> {
        self.machines.get(&id).map(|(m, _)| m)
    }

    /// When a machine under this lease has to begin to end.
    fn run_until(&self, o: Own) -> Ms {
        o.until.saturating_sub(self.s.kill_budget)
    }

    /// Its module reaches both the cluster and its VM manager.
    pub fn alive(&self, node: u64, now: Ms) -> bool {
        let lease = node_key(node);
        if node == self.me() {
            return self.holds(&lease, now).is_some();
        }
        if weak!(self, RemovedIsGone) && self.removed_name(node).is_some() {
            return false;
        }
        self.watches.get(&lease).is_some_and(|w| now < w.at + self.s.lease + self.s.lease / 10)
    }

    /// The same, for a person who reads it on this node: its own lease may have lapsed, but it answers.
    fn answers(&self, node: u64, now: Ms) -> bool {
        self.alive(node, now) || node == self.me() && self.snap.quorum && self.healthy(now)
    }

    /// Its disk may hang: what it writes goes through the others, but it reads nothing new.
    pub(crate) fn reads_nothing(&self) -> bool {
        self.unseen(&node_key(self.me())) && !weak!(self, WaitForEver) && !weak!(self, StartWithoutClaim)
    }

    /// It says so itself.
    fn deaf_by_itself(&self, node: u64, now: Ms) -> bool {
        self.watches.get(&deaf_key(node)).is_some_and(|w| now < w.at + self.s.lease + self.s.lease / 10)
    }

    /// Present for long enough, more so if it comes and goes while another one does not. If all of them did, as two nodes whose
    /// cable fails, waiting for longer would only leave the machines off.
    pub(crate) fn stable(&self, node: u64, now: Ms) -> Result<(), String> {
        let long = self.stays(node, now, true);
        let another = || self.snap.nodes.iter().any(|n| n.id != node && !self.shut(n.id) && self.stays(n.id, now, true).is_ok());
        if long.is_ok() || another() { long } else { self.stays(node, now, false) }
    }

    fn stays(&self, node: u64, now: Ms, longer: bool) -> Result<(), String> {
        if node == self.me() && self.reads_nothing() || self.deaf_by_itself(node, now) {
            return Err("it does not read what the cluster writes: look at its disk".into());
        }
        // It is noted when something is read, and its lease may have lapsed since.
        let up = |p: &&Presence| p.up && (self.alive(node, now) || weak!(self, GiveToTheGone));
        let Some(p) = self.presence.get(&node).filter(up) else {
            return Err(if self.answers(node, now) { "its own lease has lapsed, and it asks for it again" } else { "it does not answer" }.into());
        };
        let wait = self.s.node_stable << if longer { p.drops.len().min(5) } else { 0 };
        let been = now.saturating_sub(p.since);
        if been >= wait {
            return Ok(());
        }
        let left = (wait - been).div_ceil(1000);
        Err(if p.drops.is_empty() {
            format!("it has been here for a short time and is given {left} s more")
        } else {
            format!("it has gone {} in the last hour and is given {left} s more", counted(p.drops.len(), "time"))
        })
    }

    fn flagged(&self, node: u64) -> bool {
        self.snap.nodes.iter().any(|n| n.id == node && n.maintenance)
    }

    /// Nothing is to arrive or start there: it is in maintenance or being emptied for it.
    fn shut(&self, node: u64) -> bool {
        let begun = self.maintenance.get(&node).is_some_and(|(m, _)| m.phase != Phase::Ending);
        self.flagged(node) || begun && !weak!(self, OpenUntilFlagged) && !weak!(self, EarlierVersion)
    }

    /// The VM manager has answered lately. Without it nothing here can be started or renewed.
    fn healthy(&self, now: Ms) -> bool {
        self.local_at.is_some_and(|t| now < t + self.s.lease / 2)
    }

    fn holder(&self, lease: &str) -> Option<(u64, u64)> {
        self.snap.leases.iter().find(|l| l.vm == lease).map(|l| (l.node, l.epoch))
    }

    /// What the snapshot says about a record that this node has just written may be old.
    fn read_since_written(&self, key: &str) -> bool {
        !self.busy.contains(&Lane::Record(key.into())) && self.written.get(key).is_none_or(|w| self.snap_at >= Some(*w))
    }

    fn name(&self, node: u64) -> String {
        let there = self.snap.nodes.iter().find(|n| n.id == node).map(|n| n.name.clone());
        there.or_else(|| self.removed_name(node)).unwrap_or_else(|| format!("node {node}"))
    }

    /// Of one that is no longer in the cluster, which writes down who they were.
    fn removed_name(&self, node: u64) -> Option<String> {
        let all: Vec<serde_json::Value> = serde_json::from_str(&self.snap.records.get("cluster-removed")?.value).ok()?;
        all.iter().find(|g| g["id"] == node)?["name"].as_str().map(clean)
    }

    // ---- Leases ----

    fn keep_leases(&mut self, now: Ms) {
        let healthy = self.healthy(now);
        let me = self.me();
        let deaf = (self.reads_nothing() && !weak!(self, SayNothing)).then(|| deaf_key(me));
        for lease in [node_key(me), COORDINATOR.to_string()].into_iter().chain(deaf) {
            if !healthy {
                break;
            }
            if lease == COORDINATOR && self.stands_aside(now) {
                continue;
            }
            match (self.holds(&lease, now), self.holder(&lease)) {
                (Some(o), _) if now < o.renewed + self.s.renew_every => {}
                (Some(o), _) => self.renew(&lease, o.epoch, true, now),
                (None, Some((n, _))) if n != me && self.recent(&lease, now) => {}
                // This process is new, but the node is not gone: its machines run.
                (None, Some((n, epoch))) if n == me && self.flagged(me) && lease != COORDINATOR => {
                    self.renew(&lease, epoch, true, now);
                }
                (None, _) if self.flagged(me) => {}
                (None, _) => self.try_shared(Say::Acquire { lease: lease.clone(), duration: self.s.lease }, &lease, now),
            }
        }
        for id in self.machines.keys().chain(self.local.keys()).copied().collect::<BTreeSet<_>>() {
            self.keep_machine(id, healthy, now);
        }
    }

    /// The answer of one that is slow still counts, and one that was lost is not waited for: with `again`,
    /// up to two more go out beside it, with time for the last one to arrive before the deadline. If the
    /// cluster was already slow to save it is only one, and later: more writes would only make it slower.
    fn renew(&mut self, lease: &str, epoch: u64, again: bool, now: Ms) {
        let wait = match self.renewing.get(lease) {
            None => RETRY,
            Some(_) if !again || weak!(self, OneRenewal) => return,
            Some(1..=2) if self.quick => (self.s.lease - self.s.kill_budget - self.s.renew_every) / 4,
            Some(1) => self.s.renew_every,
            Some(_) => return,
        };
        if self.tried.get(lease).is_none_or(|t| now >= t + wait) && self.send(Action::Shared(Say::Renew { lease: lease.into(), epoch })) {
            self.tried.insert(lease.into(), now);
        }
    }

    fn recent(&self, lease: &str, now: Ms) -> bool {
        if weak!(self, RemovedIsGone) && self.holder(lease).is_some_and(|(n, _)| self.removed_name(n).is_some()) {
            return false;
        }
        self.watches.get(lease).is_some_and(|w| now < w.at + self.s.lease) && !weak!(self, TakeWithoutWaiting)
    }

    fn keep_machine(&mut self, id: u32, healthy: bool, now: Ms) {
        let lease = machine_key(id);
        let (own, holder, me) = (self.holds(&lease, now), self.holder(&lease), self.me());
        let deadline = self.local.get(&id).and_then(|l| match l.state {
            State::Running { until: Some(u) } => Some((l.epoch, u, l.identity.clone())),
            _ => None,
        });
        let ours = self.machines.get(&id).is_some_and(|(m, _)| m.target == Some(me) && (m.armed || m.moving.is_none()));
        let off = self.local.get(&id).is_none_or(|l| matches!(l.state, State::Off { .. })) && !self.busy.contains(&Lane::Machine(id));
        // It could do nothing with it, and the others would take it for running.
        let idle = off && self.reads_nothing();
        // A manager that does not answer cannot move the deadline: better to let another node have it.
        if healthy && !idle && (ours || deadline.is_some() || self.taking.contains(&id)) {
            match (own, holder) {
                (Some(o), _) if now >= o.renewed + self.s.renew_every => {
                    self.renew(&lease, o.epoch, deadline.is_some(), now);
                }
                // This process is new, but the machine and its lease are not.
                (None, Some((n, epoch))) if n == me && deadline.is_some() => {
                    self.renew(&lease, epoch, true, now);
                }
                _ => {}
            }
        }
        let Some((epoch, until, identity)) = deadline else { return };
        if let Some(o) = own.filter(|o| o.epoch >= epoch) {
            let run_until = self.run_until(o);
            if run_until > until + 500 {
                self.order(Ask::Extend { id, identity: identity.clone(), epoch: o.epoch, until: run_until });
            }
        }
        let lost = own.is_none()
            && match holder {
                Some((n, e)) => n != me && e > epoch,
                None => self.snap.applied >= epoch,
            };
        // The deadline does it too. This is sooner when the lease is known to be gone.
        if lost || now >= until {
            self.order(Ask::Stop { id, identity, epoch });
        }
    }

    /// A valid lease with an epoch above `over`, or asks for one.
    fn obtain(&mut self, id: u32, over: u64, now: Ms) -> Option<Own> {
        let lease = machine_key(id);
        if let Some(o) = self.holds(&lease, now).filter(|o| o.epoch > over) {
            return Some(o);
        }
        if self.flagged(self.me()) {
            self.refused.insert(lease, "this node is in maintenance".into());
            return None;
        }
        if self.reads_nothing() {
            self.refused.insert(lease, "this node does not read what the cluster writes".into());
            return None;
        }
        // While somebody else renews it, there is no point in asking.
        if self.holder(&lease).is_none_or(|(n, _)| n == self.me()) || !self.recent(&lease, now) {
            self.try_shared(Say::Acquire { lease: lease.clone(), duration: self.s.lease }, &lease, now);
        }
        None
    }

    /// Epoch up to which the VM manager accepts nothing more about this machine.
    fn closed(&self, id: u32, last: u64) -> u64 {
        self.fenced.get(&id).copied().unwrap_or(0).max(last)
    }

    /// Whether to wait before saying that a claim is not used. `last` is the epoch that the VM manager tells, if it
    /// has the machine.
    fn withdraw(&mut self, id: u32, claim: u64, last: Option<u64>) -> bool {
        // One that was refused, and never left without an answer, is not on its way.
        let doubt = !self.claims.contains(&(id, claim)) || self.unanswered.get(&id) == Some(&claim) || self.busy.contains(&Lane::Machine(id));
        if !doubt || self.closed(id, last.unwrap_or(0)) >= claim || weak!(self, WithdrawWithoutClosing) || weak!(self, ReleaseWithoutStopping) {
            return false;
        }
        // Not the epoch of the claim itself, which would say that it was used.
        let epoch = claim + 1;
        let refused = match self.closing.get(&id) {
            Some((e, n)) if *e == epoch => *n,
            _ => {
                self.closing.insert(id, (epoch, 0));
                0
            }
        };
        let identity = self.whose(id);
        // RULE: an order to start it that is still on its way has to find its epoch closed.
        match (refused, last) {
            // Refused if it has just started: then it goes on.
            (0, Some(_)) => self.order(Ask::Mark { id, identity, epoch }),
            (0 | 1, _) => self.order(Ask::Stop { id, identity, epoch }),
            // It cannot write what it is told, and it would have to in order to start it.
            _ => return false,
        };
        true
    }

    /// Gives back the lease of a machine that is not to run here.
    fn give_back(&mut self, id: u32, now: Ms) {
        let lease = machine_key(id);
        let Some(o) = self.holds(&lease, now) else { return };
        // RULE: off, and with nothing on its way that could start it.
        if self.fenced.get(&id).is_none_or(|f| *f < o.epoch) && !weak!(self, ReleaseWithoutStopping) {
            self.order(Ask::Stop { id, identity: self.whose(id), epoch: o.epoch });
        } else if self.send(Action::Shared(Say::Release { lease: lease.clone(), epoch: o.epoch })) {
            self.own.remove(&lease);
        }
    }

    /// It may go on running: without protection, the lease no longer speaks for it.
    fn give_back_unarmed(&mut self, id: u32, floor: u64) {
        let lease = machine_key(id);
        let Some(epoch) = self.own.get(&lease).map(|o| o.epoch) else { return };
        if self.fenced.get(&id).is_none_or(|f| *f < epoch) {
            self.order(Ask::Free { id, identity: self.whose(id), epoch: epoch.max(floor), to: None });
        } else if self.send(Action::Shared(Say::Release { lease: lease.clone(), epoch })) {
            self.own.remove(&lease);
        }
    }

    // ---- The machines of this node ----

    /// The machine that an order is about, whatever has its number here.
    fn whose(&self, id: u32) -> String {
        let here = || self.local.get(&id).map(|l| l.identity.clone());
        self.identities.get(&id).cloned().or_else(here).unwrap_or_default()
    }

    /// Whether the number of a protected machine is another one's here.
    fn is_other(&self, l: &Local) -> bool {
        self.machines.get(&l.id).is_some_and(|(m, _)| m.identity != l.identity)
    }

    /// `None` if what is known of it is older than what was last asked of it.
    fn see(&self, id: u32, now: Ms) -> Option<Option<Local>> {
        let fresh = self.healthy(now)
            && !self.busy.contains(&Lane::Machine(id))
            && self.ordered.get(&id).is_none_or(|t| self.local_at >= Some(*t));
        fresh.then(|| self.local.get(&id).cloned())
    }

    fn attend(&mut self, id: u32, now: Ms) {
        let Some(loc) = self.see(id, now) else { return };
        if matches!(loc, Some(Local { state: State::Running { .. }, starting: false, .. })) {
            self.up_since.entry(id).or_insert(now);
        } else {
            self.up_since.remove(&id);
        }
        if loc.as_ref().is_none_or(|l| l.held || l.state != State::Running { until: None }) {
            self.second.remove(&id);
        }
        if loc.as_ref().is_none_or(|l| l.state == State::Moving) {
            self.late_move.remove(&id);
        }
        // The move ended without moving it, or has not begun.
        if let Some(to) = self.asked_move.get(&id).copied()
            && loc.as_ref().is_none_or(|l| l.state != State::Moving)
        {
            let same = |had: &String| loc.as_ref().is_some_and(|l| clean(&l.note) == *had);
            let runs = matches!(loc, Some(Local { state: State::Running { until: None }, .. }));
            if runs && self.late_move.get(&id).is_some_and(|(until, had, _)| now < *until && same(had)) {
                self.why.insert(id, format!("the VM manager did not answer when it was asked to move it to {}: waiting to see whether it does", self.name(to)));
                return;
            }
            self.asked_move.remove(&id);
            // What it says of an earlier move is not the reason of this one.
            let late = self.late_move.remove(&id).filter(|(_, had, _)| same(had));
            if let Some(l) = loc.as_ref().filter(|l| !matches!(l.state, State::Moved { .. })) {
                let why = late.map_or_else(|| if l.note.is_empty() { "the move failed".into() } else { clean(&l.note) }, |(.., e)| e);
                self.move_failed(id, to, why, now);
            }
        }
        self.why.remove(&id);
        let Some((m, _)) = self.machines.get(&id).cloned() else { return self.forget(id, loc, now) };
        if !self.read_since_written(&machine_key(id)) {
            return;
        }
        // Nothing is asked of that one: for the protected one it is as if there were nothing here, so it
        // cannot start and goes to another node.
        let loc = match loc {
            Some(Local { state: State::Moved { .. }, epoch, identity, .. }) if identity != m.identity => {
                self.order(Ask::Free { id, identity, epoch: epoch + 1, to: None });
                return;
            }
            l => l.filter(|l| l.identity == m.identity),
        };
        // RULE: one that was paused because another one ran is only for a person.
        if let Some(l) = loc.as_ref().filter(|l| l.held && !m.leaving) {
            return self.wait_for_a_person(l);
        }
        let there = loc.as_ref().is_some_and(|l| !matches!(l.state, State::Off { .. } | State::Moved { .. }));
        if !there && m.word.as_ref().is_some_and(|w| w.node == self.me()) && self.change(id, now, |m| m.word = None) {
            return;
        }
        if m.target != Some(self.me()) {
            return self.part_with(id, &m, loc, now);
        }
        if m.leaving {
            return self.unprotect(id, &m, loc, now);
        }
        if self.carry_out(id, &m, loc.as_ref(), now) {
            return;
        }
        if let Some(to) = m.moving
            && (!m.armed || weak!(self, MoveWhileArmed))
        {
            return self.move_live(id, &m, to, loc, now);
        }
        if !m.armed {
            return self.arm(id, &m, loc, now);
        }
        match m.wanted {
            Wanted::Running if !m.gave_up => self.run(id, &m, loc, now),
            _ => self.stop_here(id, &m, loc, now),
        }
    }

    /// Without a record, it is not protected.
    fn forget(&mut self, id: u32, loc: Option<Local>, now: Ms) {
        if self.unreadable.contains(&machine_key(id)) {
            return;
        }
        let Some(l) = loc else { return self.give_back(id, now) };
        match l.state {
            State::Moved { .. } => drop(self.order(Ask::Free { id, identity: l.identity, epoch: l.epoch + 1, to: None })),
            // With a deadline and nobody to renew it: it ends by itself.
            State::Running { until: Some(_) } | State::Moving => {}
            State::Off { .. } if self.holds(&machine_key(id), now).is_some() => self.give_back(id, now),
            // Unless the snapshot is from before it was protected.
            _ if l.marked && self.snap.quorum && self.snap.applied > l.epoch => drop(self.order(Ask::Free { id, identity: l.identity, epoch: l.epoch, to: None })),
            _ => {}
        }
    }

    /// If it does, it is told.
    fn wait_for_a_person(&mut self, l: &Local) {
        if let Some(why) = l.stuck().map(|w| self.for_a_person(w)) {
            self.why.insert(l.id, why);
        }
    }

    fn for_a_person(&self, why: &str) -> String {
        format!("a person has to look at it on {}: {}", self.name(self.me()), clean(why))
    }

    /// Another node is to have it.
    fn part_with(&mut self, id: u32, m: &Machine, loc: Option<Local>, now: Ms) {
        match loc.as_ref().map(|l| (&l.state, l.epoch)) {
            Some((State::Moved { .. }, epoch)) => drop(self.order(Ask::Free { id, identity: self.whose(id), epoch: epoch + 1, to: None })),
            Some((State::Running { until: Some(_) }, epoch)) => {
                if !self.keep_what_was_left(id, m, now) && !self.stays_running(id, m, epoch, now) {
                    self.shut_down(id, epoch, self.may_cut(id, m), now);
                }
            }
            // It was moved just when it was being protected. Nobody can start it until its deadline
            // is in place, and only the node that has it can do that.
            Some((State::Running { until: None }, _)) if !m.armed && m.moving.is_none() && !m.leaving => {
                let me = self.me();
                let note = format!("it was found running on {}", self.name(me));
                self.change(id, now, |m| (m.target, m.left, m.note) = (Some(me), None, note));
            }
            Some((State::Running { until: None }, epoch)) if m.armed && m.moving.is_none() && !m.leaving => self.second_copy(id, m, epoch, now),
            // It may have arrived before the record says so.
            Some((State::Running { until: None } | State::Moving, _)) => {}
            _ => {
                self.shutting.remove(&id);
                if !(self.taking.contains(&id) && m.leaving) {
                    self.give_back(id, now);
                }
            }
        }
    }

    /// It runs here without a deadline, and the record says that another node may start it. Somebody who could not know it said that
    /// it was off here, or this record is from before it was moved here.
    fn second_copy(&mut self, id: u32, m: &Machine, epoch: u64, now: Ms) {
        if weak!(self, LetBothRun) {
            return;
        }
        // RULE: only a write that is refused if anything has changed tells one from the other. Until it is accepted, this may be
        // the only copy.
        if self.second.contains(&id) || weak!(self, HoldWithoutAsking) {
            if self.order(Ask::Hold { id, identity: self.whose(id) }) {
                self.second.remove(&id);
            }
            return;
        }
        if !self.snap.quorum {
            self.why.insert(id, "another node may have started it, and without a majority it is not known: this one goes on".into());
            return;
        }
        let me = self.me();
        // Also of one that had just arrived here when a person said it of the node that sent it.
        let started = m.word.as_ref().filter(|w| w.node == me || !weak!(self, OnlyTheNodeThatWasSaid)).map(|w| w.started);
        if started.flatten().is_some_and(|e| m.claim == Some(e) && m.running.is_none()) {
            self.why.insert(id, "another node is trying to start it, and it is not known yet whether it can: this one goes on".into());
            return;
        }
        // RULE: nobody else had it since, so this one is good, and it goes on. Whoever was about to start it reads this first.
        if started == Some(None) {
            let note = format!("it was still running on {}, so no other node starts it", self.name(me));
            self.change(id, now, |m| {
                (m.target, m.armed, m.claim, m.running, m.left, m.locked, m.word) = (Some(me), false, None, None, None, None, None);
                (m.floor, m.note) = (m.floor.max(epoch), note);
            });
            return;
        }
        let sent = self.change(id, now, |m| {
            m.word = Some(Word { node: me, back: true, ..m.word.take().unwrap_or_default() });
        });
        if sent {
            self.proving.insert(id);
            self.said.push(format!("machine {id} ({}) runs here, and the cluster gave it to {}: if nobody has changed that, this copy is paused", m.name, m.target.map_or_else(|| "no node".into(), |t| self.name(t))));
        }
    }

    /// The others took this node for gone, or the one that it was sent to cannot start it, and it still runs here
    /// with its lease: to start it anywhere else would switch it off for nothing.
    fn keep_what_was_left(&mut self, id: u32, m: &Machine, now: Ms) -> bool {
        let me = self.me();
        // What a person accepted goes on while it can be done, and not to a node that has just gone.
        let gone = m.left.and_then(|l| l.to).filter(|to| m.target == Some(*to) && !self.alive(*to, now));
        let still = |l: Left| l.to.is_some() && l.to == m.target && gone.is_none() && !m.gave_up && !m.leaving;
        let left = m.left.is_some_and(|l| l.node == me && !still(l));
        // RULE: whoever starts it needs the lease that is held here, and its claim would be seen in the record.
        let mine = m.claim.is_none() && m.running.is_none() && self.holds(&machine_key(id), now).is_some_and(|o| o.epoch > m.floor);
        let wanted = m.armed && m.moving.is_none() && m.wanted == Wanted::Running;
        if !left || !mine || !wanted || self.shutting.contains_key(&id) || !self.alive(me, now) {
            return false;
        }
        let here = self.name(me);
        let sent = m.left.is_some_and(|l| l.to.is_some());
        let because = gone.map_or_else(|| m.note.clone(), |to| format!("{} stopped answering", self.name(to)));
        let note = if sent { format!("it goes on running on {here}: {because}") } else { format!("it went on running on {here}, which answers again") };
        self.change(id, now, |m| {
            m.end_wish(Err(note.clone()));
            (m.target, m.left, m.gave_up, m.note) = (Some(me), None, false, note);
        });
        true
    }

    /// RULE: one that leaves because its node is emptied, or because a person moves it, loses its power only if
    /// that was accepted too.
    fn may_cut(&self, id: u32, m: &Machine) -> bool {
        let me = self.me();
        !m.left.is_some_and(|l| l.node == me && l.to.is_some())
            || m.wish.as_ref().is_some_and(|w| w.cut && w.is_pending())
            || self.maintenance.get(&me).is_some_and(|(x, _)| x.phase == Phase::Draining && x.cut.contains(&id))
    }

    /// Asked to shut down, and it has not done it in the time that it has.
    fn overdue(&self, id: u32, now: Ms) -> bool {
        self.shutting.get(&id).is_some_and(|t| now >= t + self.s.shutdown)
    }

    /// It did not shut down and its power may not be cut: it is not given to another node any more. While its node
    /// is being emptied it is waited for, because a person may still accept it.
    fn stays_running(&mut self, id: u32, m: &Machine, epoch: u64, now: Ms) -> bool {
        if !self.overdue(id, now) || self.may_cut(id, m) {
            return false;
        }
        let me = self.me();
        let waited = self.maintenance.get(&me).is_some_and(|(x, _)| x.phase == Phase::Draining && x.restart.contains(&id));
        // RULE: as in `keep_what_was_left`.
        let mine = m.claim.is_none() && m.running.is_none() && self.holds(&machine_key(id), now).is_some_and(|o| o.epoch > m.floor);
        if waited || !mine {
            return true;
        }
        let note = format!("it did not shut down within {} s, and nobody accepted to cut its power: it goes on running on {}", self.s.shutdown / 1000, self.name(me));
        let sent = self.change(id, now, |m| {
            m.end_wish(Err(note.clone()));
            (m.target, m.left, m.gave_up, m.note) = (Some(me), None, false, note);
        });
        if sent {
            self.kept.insert(id, (epoch, now));
        }
        true
    }

    /// First politely, and then, with `cut`, not. The lease is kept meanwhile.
    fn shut_down(&mut self, id: u32, epoch: u64, cut: bool, now: Ms) {
        match self.shutting.get(&id) {
            None => {
                if self.order(Ask::Shutdown { id, identity: self.whose(id) }) {
                    self.shutting.insert(id, now);
                }
            }
            Some(_) if cut && self.overdue(id, now) => drop(self.order(Ask::Stop { id, identity: self.whose(id), epoch })),
            Some(_) => {}
        }
    }

    fn unprotect(&mut self, id: u32, m: &Machine, loc: Option<Local>, now: Ms) {
        let epoch = loc.as_ref().map_or(0, |l| l.epoch);
        if m.armed {
            // RULE: first everyone knows that nobody else may start it, then it loses its deadline.
            if let Some(o) = self.obtain(id, 0, now) {
                self.change(id, now, |m| {
                    m.armed = false;
                    m.floor = m.floor.max(o.epoch).max(epoch);
                });
            }
        } else if loc.as_ref().is_some_and(|l| l.marked) {
            self.order(Ask::Free { id, identity: self.whose(id), epoch: m.floor.max(epoch), to: None });
        } else if self.holds(&machine_key(id), now).is_some() {
            self.give_back_unarmed(id, m.floor);
        } else {
            self.delete(id, now);
        }
    }

    fn delete(&mut self, id: u32, now: Ms) {
        if let Some(version) = self.machines.get(&id).map(|(_, v)| *v) {
            self.put::<Machine>(machine_key(id), None, version, now);
        }
    }

    /// The VM manager moves it with its own guarantee of a single copy, so it needs no lease.
    fn move_live(&mut self, id: u32, m: &Machine, to: u64, loc: Option<Local>, now: Ms) {
        let Some(l) = loc else {
            // The host may have lost the trace of the move, by restarting for instance.
            if self.reports.get(&to).is_some_and(|(r, _)| r.machines.iter().any(|o| o.identity == m.identity)) {
                return self.moved(id, to, now);
            }
            self.why.insert(id, "it was being moved and this node no longer has it: a person has to look at it".into());
            return;
        };
        match l.state {
            State::Running { until } => {
                if let Some(why) = self.not_yet(id, to, now) {
                    let there = self.name(to);
                    self.change(id, now, |m| {
                        m.moving = None;
                        m.end_wish(Err(why.clone()));
                        m.note = format!("it could not be moved to {there}: {why}");
                    });
                } else if let Some(until) = until {
                    // RULE: its deadline cannot be moved while it is let go, so there has to be time for that. `keep_machine` gives it.
                    if now + FREE_ROOM.min((self.s.lease - self.s.kill_budget) / 2) <= until {
                        self.order(Ask::Free { id, identity: self.whose(id), epoch: m.floor.max(l.epoch), to: Some(NodeRef { id: to, name: self.name(to) }) });
                    }
                } else if self.holds(&machine_key(id), now).is_some() {
                    self.give_back_unarmed(id, m.floor);
                } else if self.order(Ask::Migrate { id, identity: self.whose(id), to: NodeRef { id: to, name: self.name(to) } }) {
                    self.asked_move.insert(id, to);
                }
            }
            State::Moving => self.wait_for_a_person(&l),
            State::Moved { to } => self.moved(id, to, now),
            State::Off { why } => {
                let what = match why {
                    Off::Asked => "it was switched off while it was being moved".to_string(),
                    _ if l.note.is_empty() => "it stopped while it was being moved".into(),
                    _ => format!("it stopped while it was being moved: {}", clean(&l.note)),
                };
                self.change(id, now, |m| {
                    m.moving = None;
                    m.end_wish(Err(what));
                });
            }
        }
    }

    fn move_failed(&mut self, id: u32, to: u64, why: String, now: Ms) {
        let times = self.failed_move.get(&(id, to)).filter(|(t, ..)| now < t + HOUR).map_or(0, |(_, n, _)| *n);
        self.failed_move.insert((id, to), (now, times + 1, why));
    }

    /// Why it is not moved to that node again for now.
    fn not_yet(&self, id: u32, to: u64, now: Ms) -> Option<String> {
        let (t, times, why) = self.failed_move.get(&(id, to))?;
        (now < t + (MOVE_RETRY << (times - 1).min(16)).min(MAX_BACKOFF)).then(|| why.clone())
    }

    fn moved(&mut self, id: u32, to: u64, now: Ms) {
        self.failed_move.retain(|(m, _), _| *m != id);
        let (here, there) = (self.name(self.me()), self.name(to));
        self.change(id, now, |m| {
            (m.target, m.moving, m.claim, m.running, m.left) = (Some(to), None, None, None, None);
            m.arrived(to);
            // Only one that runs well gets there.
            (m.attempts, m.proven) = (0, false);
            m.note = format!("it was moved from {here} to {there} without stopping it");
        });
    }

    /// Gives a deadline to what may be running, and only then lets others start it.
    fn arm(&mut self, id: u32, m: &Machine, loc: Option<Local>, now: Ms) {
        let Some(l) = loc else {
            let other = self.local.contains_key(&id);
            let why = if other { "another machine of this node has the same number" } else { "the VM manager does not have it" };
            self.why.insert(id, format!("it is not protected yet: {why}"));
            return;
        };
        match l.state {
            State::Moved { to } => return self.moved(id, to, now),
            State::Moving => return self.wait_for_a_person(&l),
            // Its mark is enough, also with a lease: to mark it again it would need its storage.
            State::Off { .. } if l.marked && l.epoch > m.floor => return self.arm_off(id, m, &l, now),
            _ => {}
        }
        // RULE: an epoch that was closed is not used again, or an old order could undo this.
        // The one of its mark still counts, but an earlier one that arrives late does not.
        let last = if l.marked { l.epoch.saturating_sub(1) } else { l.epoch };
        let Some(o) = self.obtain(id, m.floor.max(self.closed(id, last)), now) else {
            // A move that failed left it off here, and a node in maintenance gets no lease.
            if matches!(l.state, State::Off { .. }) && self.flagged(self.me()) {
                return self.arm_off(id, m, &l, now);
            }
            let why = self.refused.get(&machine_key(id)).cloned().unwrap_or_else(|| "waiting for its lease".into());
            self.why.insert(id, format!("it is not protected yet: {why}"));
            return;
        };
        // RULE: what the list says of its deadline may be from before it was asked to let go of it, and the guard may still do it. The
        // number of this lease is above that of every such order, and the VM manager only tells it once the guard has moved the deadline
        // for it: what a guard is asked it attends in order, so by then it had not let go, or there is another one.
        let guarded = l.marked && (l.epoch == o.epoch || weak!(self, ArmFromAnOldList)) && l.state != State::Running { until: None };
        if guarded || weak!(self, ArmWithoutDeadline) {
            // RULE: from here on others may start it once the lease ends. It is written at once that it runs, or
            // if somebody switched it off just now it would seem that it never started.
            let running = matches!(l.state, State::Running { .. }).then_some(l.epoch);
            self.change(id, now, |m| {
                (m.armed, m.running) = (true, running.or(m.running));
                if m.note.contains(NOBODY) {
                    m.note.clear();
                }
            });
        } else {
            if matches!(l.state, State::Off { .. }) && self.tell_nobody(id, m, now) {
                return;
            }
            if let Some(e) = self.failed_order.get(&id) {
                self.why.insert(id, format!("it is not protected yet: {e}"));
            }
            self.order(Ask::Extend { id, identity: self.whose(id), epoch: o.epoch, until: self.run_until(o) });
        }
    }

    /// The same without a lease, so that others can start what this node cannot.
    fn arm_off(&mut self, id: u32, m: &Machine, l: &Local, now: Ms) {
        // RULE: off and marked, only a lease from after that mark can start it, here or elsewhere. The
        // epoch of the mark is above all those of before the move, whatever the manager may have
        // forgotten. Without quorum this may be an old one, but then nothing is written either.
        if l.marked && l.epoch > m.floor || weak!(self, ArmWithoutMark) {
            self.change(id, now, |m| {
                (m.armed, m.floor) = (true, m.floor.max(l.epoch));
                if m.note.contains(NOBODY) {
                    m.note.clear();
                }
            });
            return;
        }
        if self.tell_nobody(id, m, now) {
            return;
        }
        // Refused if somebody has just started it: then it goes on, and leaves as the others do.
        self.order(Ask::Mark { id, identity: self.whose(id), epoch: self.snap.applied });
    }

    /// Why it can be left to nobody, in its record, so that every node tells it. False if it is there already.
    fn tell_nobody(&mut self, id: u32, m: &Machine, now: Ms) -> bool {
        let Some(e) = self.failed_order.get(&id) else { return false };
        let here = self.name(self.me());
        let note = clean(&format!("it is off on {here} and {NOBODY}. It starts by itself once {here} can write where its disks are: {e}"));
        if m.note == note {
            return false;
        }
        self.change(id, now, |m| m.note = note);
        true
    }

    fn stop_here(&mut self, id: u32, m: &Machine, loc: Option<Local>, now: Ms) {
        match loc.as_ref().map(|l| (&l.state, l.epoch)) {
            Some((State::Running { until: Some(_) }, epoch)) => self.shut_down(id, epoch, true, now),
            // Somebody started it behind our back, and its lease may be elsewhere.
            Some((State::Running { until: None }, _)) => drop(self.order(Ask::Stop { id, identity: self.whose(id), epoch: self.snap.applied })),
            Some((State::Moving | State::Moved { .. }, _)) => {}
            _ => {
                self.shutting.remove(&id);
                if m.claim.is_some_and(|c| self.withdraw(id, c, loc.as_ref().map(|l| l.epoch))) {
                    return;
                }
                if m.claim.is_some() || m.running.is_some() {
                    self.change(id, now, |m| (m.claim, m.running) = (None, None));
                }
                self.give_back(id, now);
            }
        }
    }

    fn run(&mut self, id: u32, m: &Machine, loc: Option<Local>, now: Ms) {
        self.shutting.remove(&id);
        let me = self.me();
        let own = self.holds(&machine_key(id), now);
        let here = loc.is_some();
        let (state, last, note, starting, starved) = match loc {
            Some(l) => (l.state, l.epoch, l.note, l.starting, l.starved),
            None => (State::Off { why: Off::Idle }, 0, String::new(), false, false),
        };
        let why = match state {
            // `keep` moves its deadline. Until it runs it is one of those that are starting, and an attempt.
            State::Running { until: Some(_) } if starting => {
                self.why.insert(id, "it is starting, and it takes long: it is waited for as long as it advances".into());
                return;
            }
            State::Running { until: Some(_) } => {
                if let Some((first, _)) = self.locked.remove(&id) {
                    self.said.push(format!("machine {id} ({}) has its disks and runs here, {} s after it was first refused them", m.name, now.saturating_sub(first).div_ceil(1000)));
                }
                let up = |wait: Ms| self.up_since.get(&id).is_some_and(|t| now >= t + wait);
                let settled = up(self.s.settled);
                let proven = m.attempts > 0 && (m.proven || up(self.s.node_stable));
                // It is only forgotten where it runs: elsewhere the VM manager still says it of its last run there.
                let over = |e: &Ends| settled && e.node == me && !self.lately(id, m, now).iter().any(|e| e.node == me);
                let ends: Vec<Ends> = m.ends.iter().filter(|e| !over(e)).cloned().collect();
                if m.running.is_none() || proven != m.proven || ends != m.ends || settled && (m.attempts > 0 || !m.avoid.is_empty()) {
                    self.change(id, now, |m| {
                        (m.running, m.proven, m.locked, m.left) = (Some(last), proven && !settled, None, None);
                        m.arrived(me);
                        m.ends = ends;
                        if settled {
                            m.attempts = 0;
                            m.avoid.clear();
                        }
                    });
                }
                return;
            }
            State::Running { until: None } => {
                // Nobody should have started it like this.
                match own.filter(|o| o.epoch > self.closed(id, last)) {
                    Some(o) => self.order(Ask::Extend { id, identity: self.whose(id), epoch: o.epoch, until: self.run_until(o) }),
                    None => self.order(Ask::Stop { id, identity: self.whose(id), epoch: self.snap.applied }),
                };
                return;
            }
            State::Moving | State::Moved { .. } => {
                let why = if state == State::Moving && !note.is_empty() { self.for_a_person(&note) } else { "the VM manager is moving it on its own: a person has to look at it".into() };
                self.why.insert(id, why);
                return;
            }
            State::Off { why } => why,
        };
        // Also one that had not got to run.
        if why == Off::Asked && (m.running.is_some_and(|e| last >= e) || m.running.is_none() && m.claim == Some(last)) {
            // It is this that was asked of it before.
            if self.kept.get(&id).is_some_and(|(epoch, t)| *epoch == last && now < t + LATE_OFF) {
                self.change(id, now, |m| {
                    (m.claim, m.running) = (None, None);
                    m.note = "it shut down late, when it was no longer to be moved, and it is started again".into();
                });
                return;
            }
            self.change(id, now, |m| {
                (m.wanted, m.claim, m.running) = (Wanted::Stopped, None, None);
                m.end_wish(Err("it was switched off".into()));
                m.note = "it was switched off from inside or by a person, so it stays off".into();
            });
            return;
        }
        let starved = starved && why == Off::Crashed && !weak!(self, ForgetStarved);
        let ended = (why == Off::Crashed).then_some((last, starved));
        if let Some(c) = m.claim {
            let failed = self.failed_start.get(&id).filter(|(e, _)| *e == c).map(|(_, w)| w.clone());
            let unused = self.claims.contains(&(id, c)) && last < c && failed.is_none();
            if let Some(o) = own.filter(|o| unused && o.epoch == c) {
                let until = self.run_until(o);
                if now + RETRY < until {
                    self.order(Ask::Start { id, identity: m.identity.clone(), epoch: c, until });
                }
                return;
            }
            if self.withdraw(id, c, here.then_some(last)) {
                self.why.insert(id, "an order to start it had no answer: it is made sure that it is not carried out later".into());
                return;
            }
            // It has a higher one if its lease was lost and given again while it ran.
            let ran = last == c || last > c && m.running.is_some() && !weak!(self, ForgetNewLeases);
            return self.over(id, m, why, failed, note, ended.filter(|_| ran), now);
        }
        if m.running.is_some() {
            return self.over(id, m, why, None, note, ended, now);
        }
        // The proof may come some seconds after it was seen off.
        // One that was closed to withdraw a claim says nothing new.
        let closed = self.closing.get(&id).is_some_and(|(e, _)| *e == last);
        if starved && !closed && m.ends.iter().all(|e| e.node != me || e.epoch < last || e.epoch == last && !e.hungry) {
            let note = format!("it was ended on {}: {}", self.name(me), said(&note));
            let ends = self.ended_again(id, m, last, true, now);
            self.change(id, now, |m| (m.target, m.ends, m.note) = (None, ends, note));
            return;
        }
        self.begin(id, m, last, now);
    }

    /// Nodes that had no memory left for it less than an hour ago.
    fn starving(&self, id: u32, m: &Machine, now: Ms) -> Vec<u64> {
        if weak!(self, ForgetStarved) { vec![] } else { self.lately(id, m, now).into_iter().filter(|e| e.starved > 0).map(|e| e.node).collect() }
    }

    /// Nodes where it has stopped by itself so many times that another one is better.
    fn crashing(&self, id: u32, m: &Machine, now: Ms) -> Vec<u64> {
        if weak!(self, ForgetCrashes) { vec![] } else { self.lately(id, m, now).into_iter().filter(|e| e.crashed >= TRIES_HERE).map(|e| e.node).collect() }
    }

    /// Those of its ends that still count.
    fn lately<'a>(&self, id: u32, m: &'a Machine, now: Ms) -> Vec<&'a Ends> {
        m.ends.iter().filter(|e| self.ended.get(&(id, e.node)).is_none_or(|(epoch, t)| *epoch != e.epoch || now < t + HOUR)).collect()
    }

    fn ended_again(&self, id: u32, m: &Machine, epoch: u64, starved: bool, now: Ms) -> Vec<Ends> {
        let me = self.me();
        let mut e = self.lately(id, m, now).into_iter().find(|e| e.node == me).cloned().unwrap_or(Ends { node: me, ..Default::default() });
        if e.epoch == epoch && !e.hungry {
            // It counted as another thing until the proof came.
            e.crashed = e.crashed.saturating_sub(1);
        }
        (e.epoch, e.hungry) = (epoch, starved);
        let n = if starved { &mut e.starved } else { &mut e.crashed };
        *n = n.saturating_add(1);
        m.ends.iter().filter(|e| e.node != me).cloned().chain([e]).collect()
    }

    /// What the waits grow with: running for a while forgets the attempts, but not how it ended before. After the
    /// first time that it stops by itself it does not wait.
    fn tries(&self, id: u32, m: &Machine, now: Ms) -> u32 {
        if weak!(self, WaitTheSame) {
            return m.attempts;
        }
        let sum = |of: fn(&Ends) -> u32| self.lately(id, m, now).into_iter().fold(0u32, |n, e| n.saturating_add(of(e)));
        let starved = if weak!(self, ForgetStarved) { 0 } else { sum(|e| e.starved) };
        let crashed = if weak!(self, ForgetCrashes) { 0 } else { sum(|e| e.crashed) };
        m.attempts.max(starved.saturating_add(crashed.saturating_sub(1)))
    }

    /// An attempt has ended: what now. `ended` is its epoch if it stopped without anybody asking, and whether that was
    /// because its node had no memory left.
    #[allow(clippy::too_many_arguments)]
    fn over(&mut self, id: u32, m: &Machine, off: Off, failed: Option<String>, note: String, ended: Option<(u64, bool)>, now: Ms) {
        if let Some((epoch, why)) = failed.as_ref().zip(m.claim).map(|(w, c)| (c, w))
            && self.locked_start.get(&id) == Some(&epoch)
        {
            return self.locked_out(id, why.clone(), now);
        }
        let me = self.me();
        let here = self.name(me);
        let ended = ended.filter(|_| failed.is_none());
        let ends = ended.map(|(epoch, starved)| self.ended_again(id, m, epoch, starved, now));
        let starved = ended.is_some_and(|(_, starved)| starved);
        let times = ends.iter().flatten().find(|e| e.node == me).map_or(0, |e| e.crashed);
        let crashes = !starved && times >= TRIES_HERE && !weak!(self, ForgetCrashes);
        let what = match (&failed, off) {
            (Some(e), _) => format!("it could not start on {here}: {e}"),
            (None, Off::Crashed) if crashes => {
                let why = if note.is_empty() { String::new() } else { format!(". The last time: {}", clean(&note)) };
                format!("it has stopped by itself on {here} {times} times, with less than an hour between them{why}")
            }
            (None, Off::Crashed) if starved => format!("it was ended on {here}: {}", said(&note)),
            (None, Off::Crashed) if !note.is_empty() => format!("it stopped by itself on {here}: {}", clean(&note)),
            (None, Off::Crashed) => format!("it stopped by itself on {here}"),
            (None, Off::Ended) if !note.is_empty() => format!("{here} gave up starting it: {}", clean(&note)),
            (None, Off::Ended) => format!("{here} stopped it because it could not renew its lease"),
            _ if !note.is_empty() => format!("it is off on {here}: {}", clean(&note)),
            _ => format!("{here} started again or lost track of it"),
        };
        let max = self.s.max_attempts;
        // What comes next writes over the reason in the record.
        let log = (failed.is_some() || off == Off::Ended && !note.is_empty()).then(|| format!("machine {id} ({}) did not start: {what}", m.name));
        let sent = self.change(id, now, |r| {
            (r.claim, r.running) = (None, None);
            if let Some(ends) = ends {
                r.ends = ends;
            }
            if failed.is_none() && off != Off::Crashed {
                r.excuse();
            }
            (r.proven, r.locked) = (false, None);
            if r.attempts >= max {
                r.gave_up = true;
                r.end_wish(Err(what.clone()));
                r.note = format!("given up after {}: {what}", counted(r.attempts as usize, "attempt"));
                return;
            }
            r.note = what;
            // The others go first for an hour because of `ends`, and not only until it runs well elsewhere.
            if starved || crashes {
                r.target = None;
            } else if failed.is_some() || off == Off::Crashed && m.attempts >= TRIES_HERE {
                r.target = None;
                r.avoid.retain(|n| *n != me);
                r.avoid.push(me);
            }
        });
        self.said.extend(log.filter(|_| sent));
    }

    /// Nothing is wrong with it, so it is not a failed attempt and has no end. Another node may have a copy that
    /// nobody has open, so the others go first.
    fn locked_out(&mut self, id: u32, why: String, now: Ms) {
        let me = self.me();
        let first = self.locked.get(&id).filter(|(_, last)| now < last + LOCK_GAP).map_or(now, |(first, _)| *first);
        let (long, forget) = (now >= first + LOCK_LONG, weak!(self, ForgetLocked));
        // Of the same wait it is said once: it is tried again and again.
        let log = (first == now).then(|| {
            let m = self.machines.get(&id).map_or("", |(m, _)| &m.name);
            format!("machine {id} ({m}) did not start on {}: {why}. It is tried again until it does, here or on another node", self.name(me))
        });
        let sent = self.change(id, now, |r| {
            if let Some(w) = r.word.as_mut().filter(|w| w.started == r.claim) {
                // Its guest has run nothing. It may be the one of that node that has the disk.
                w.started = None;
            }
            (r.claim, r.running) = (None, None);
            r.attempts = r.attempts.saturating_sub(1);
            let long = long || r.locked == Some(Locked::Long);
            r.locked = Some(if long { Locked::Long } else { Locked::Waiting });
            r.note = if long { format!("{why}. It has been so for more than 5 minutes") } else { why };
            r.target = None;
            r.avoid.retain(|n| *n != me);
            if !forget {
                r.avoid.push(me);
            }
        });
        if !sent {
            return;
        }
        self.said.extend(log);
        if self.locked.insert(id, (first, now)).is_some_and(|(_, last)| now < last + LOCK_RETRY) {
            self.misled.insert(id);
        } else {
            self.misled.remove(&id);
        }
    }

    /// Between one attempt and the next.
    fn whole_wait(&self, attempts: u32) -> Ms {
        if attempts == 0 { 0 } else { (self.s.backoff << (attempts - 1).min(16)).min(MAX_BACKOFF) }
    }

    /// Time left before the next attempt.
    fn backoff(&self, id: u32, attempts: u32, now: Ms) -> Ms {
        let wait = self.whole_wait(attempts);
        let since = self.versions.get(&machine_key(id)).map_or(now, |(_, t)| *t);
        (since + wait).saturating_sub(now)
    }

    fn begin(&mut self, id: u32, m: &Machine, last: u64, now: Ms) {
        let me = self.me();
        if self.shut(me) {
            let note = format!("{} is in maintenance and starts nothing", self.name(me));
            self.change(id, now, |m| (m.target, m.note) = (None, note));
            return;
        }
        if m.attempts >= self.s.max_attempts {
            self.change(id, now, |m| {
                m.gave_up = true;
                m.note = format!("given up after {}: {}", counted(m.attempts as usize, "attempt"), m.note);
                m.end_wish(Err(m.note.clone()));
            });
            return;
        }
        if let Some((_, last)) = self.locked.get(&id).copied()
            && m.locked.is_some()
            && now < last + LOCK_RETRY
            && !self.are_free(id, m, last, now)
        {
            self.why.insert(id, format!("{}. It is tried again in {} s", m.note, (last + LOCK_RETRY - now).div_ceil(1000)));
            return;
        }
        let left = self.backoff(id, self.tries(id, m, now), now);
        if left > 0 {
            self.why.insert(id, format!("attempt {} of {} in {} s; {}", m.attempts + 1, self.s.max_attempts, left.div_ceil(1000), m.note));
            return;
        }
        if let Some(first) = self.ahead(m) {
            let since = *self.held_back.entry(id).or_insert(now);
            if now < since + self.s.order_patience {
                self.why.insert(id, format!("waiting for {first}, which goes first"));
                return;
            }
        }
        let starting = self.machines.values().filter(|(m, _)| m.target == Some(me) && m.claim.is_some() && m.running.is_none()).count()
            + self.busy.iter().filter(|l| matches!(l, Lane::Record(k) if k.starts_with("ha-vm-"))).count();
        if starting >= self.s.starts {
            self.why.insert(id, "waiting for others that are starting on the same node".into());
            return;
        }
        match self.can_start.get(&id) {
            Some((a, t)) if now < t + FRESH_ANSWER && a.yes => {}
            Some((a, t)) if now < t + FRESH_ANSWER => {
                let note = format!("it cannot start on {}: {}", self.name(me), a.why);
                // What this node says of it is read first, or it would be given here again.
                let said = self.reports.get(&me).and_then(|(r, _)| r.can_start.get(&id));
                if said.is_some_and(|a| a.yes) && !weak!(self, GiveBackWithoutSaying) {
                    self.why.insert(id, note);
                    self.reported = None;
                    return;
                }
                self.change(id, now, |m| (m.target, m.note) = (None, note));
                return;
            }
            _ => {
                let seen = self.seen_of(id);
                self.order(Ask::CanStart { id, identity: m.identity.clone(), seen });
                return;
            }
        }
        let Some(o) = self.obtain(id, m.floor.max(self.closed(id, last)), now) else {
            let why = self.refused.get(&machine_key(id)).cloned().unwrap_or_else(|| "waiting for its lease".into());
            self.why.insert(id, why);
            return;
        };
        if weak!(self, StartWithoutClaim) {
            self.order(Ask::Start { id, identity: m.identity.clone(), epoch: o.epoch, until: self.run_until(o) });
            return;
        }
        // RULE: this write fails if the record that names this node was old, and it comes after
        // the lease was granted. It also counts a machine that takes its node down with it.
        let claimed = self.change(id, now, |m| {
            (m.claim, m.left) = (Some(o.epoch), None);
            if let Some(w) = &mut m.word {
                w.started.get_or_insert(o.epoch);
            }
            m.attempts += 1;
            m.proven = false;
        });
        if claimed {
            self.claims.insert((id, o.epoch));
            self.held_back.remove(&id);
        }
    }

    /// Whether the disks that were refused here at `last` are free now. It only says when to try again: the lock itself is what keeps two
    /// from writing, and the start has to get it like any other.
    fn are_free(&mut self, id: u32, m: &Machine, last: Ms, now: Ms) -> bool {
        if self.misled.contains(&id) {
            return false;
        }
        match self.can_start.get(&id) {
            Some((a, t)) if *t > last && now < t + LOCK_LOOK => a.yes && a.free == Some(true),
            _ => {
                let seen = self.seen_of(id);
                self.order(Ask::CanStart { id, identity: m.identity.clone(), seen });
                false
            }
        }
    }

    /// A machine with a lower order that is on its way for the first time: one that has failed has had its turn.
    fn ahead(&self, m: &Machine) -> Option<String> {
        let mut all = self.machines.values().map(|(o, _)| o);
        let first = |o: &Machine| o.locked.is_none() && (o.attempts == 0 || o.attempts == 1 && o.claim.is_some());
        let waits = |o: &Machine| o.order < m.order && first(o) && o.armed && !o.gave_up && o.wanted == Wanted::Running && o.running.is_none();
        all.find(|o| waits(o) && o.target.is_some()).map(|o| o.name.clone())
    }

    // ---- Decisions for the whole cluster ----

    fn world(&self, now: Ms) -> World {
        let mut w = World { rules: if weak!(self, PlaceWithoutRules) { Book::default() } else { self.rules.clone() }, ..Default::default() };
        for n in &self.snap.nodes {
            let closed = if self.shut(n.id) { Some("it is in maintenance".to_string()) } else { self.stable(n.id, now).err() };
            w.nodes.insert(n.id, Site { name: n.name.clone(), cpu: n.capacity.cpus, memory_mib: n.capacity.memory_mib, for_machines: self.reports.get(&n.id).and_then(|(r, _)| r.for_machines.clone()), closed });
        }
        let promise = |l: &Listed| Promise { cpu: l.cpu_guaranteed, memory_mib: l.memory_guaranteed };
        for (id, (m, _)) in self.machines.iter().filter(|(_, (m, _))| m.wanted == Wanted::Running && !m.gave_up) {
            // It changes while it runs, so it is what the last node that had it said, also of one that is gone.
            let of = |n: &u64| self.reports.get(n)?.0.machines.iter().find(|l| l.id == *id && l.identity == m.identity).map(|l| (promise(l), l.disks_memory));
            let (said, maps) = m.target.as_ref().and_then(of).or_else(|| self.reports.keys().find_map(of)).unwrap_or_default();
            w.machines.insert(Key::Protected(*id), Load { identity: m.identity.clone(), cpu: m.cpu, memory_mib: m.memory_mib, maps, node: m.target, moving: m.moving, promise: said });
        }
        for (node, (r, _)) in &self.reports {
            w.slow.extend(r.can_start.iter().filter(|(_, a)| a.slow).map(|(id, _)| (Key::Protected(*id), *node)));
            for l in r.machines.iter().filter(|l| l.running) {
                if self.machines.get(&l.id).is_none_or(|(m, _)| m.identity != l.identity) {
                    w.machines.insert(Key::Other(*node, l.id), Load { identity: l.identity.clone(), cpu: l.cpu, memory_mib: l.memory_mib, maps: l.disks_memory, node: Some(*node), moving: None, promise: promise(l) });
                }
            }
        }
        w
    }

    fn says_yes(&self, id: u32, node: u64) -> Result<(), String> {
        Some(self.could_start(id, node)).filter(|a| !a.yes).map_or(Ok(()), |a| Err(a.why))
    }

    fn could_start(&self, id: u32, node: u64) -> Answer {
        if self.deaf.contains_key(&node) {
            return Answer::no("it does not take what it is given");
        }
        let said = self.reports.get(&node).and_then(|(r, _)| r.can_start.get(&id));
        said.cloned().unwrap_or_else(|| Answer { late: true, ..Answer::no("it has not said whether it could start it") })
    }

    /// Its node renews its own lease, but this one is off and it does nothing: it may not read what is written.
    /// A slow start does not count, because its lease is held meanwhile, nor one whose disks are locked. The
    /// time covers waiting for others and for the lease of before.
    fn not_taken(&self, id: u32, m: &Machine, now: Ms) -> bool {
        let key = machine_key(id);
        let renewed = self.watches.get(&key).map_or(0, |w| w.at);
        let held = now < renewed + self.s.lease + self.s.lease / 10;
        // One that ran there has nobody to wait for, nor one whose node says that it reads nothing.
        let known = m.running.is_some() || m.target.is_some_and(|t| self.deaf_by_itself(t, now));
        let begin = if known { 0 } else { self.s.order_patience + self.whole_wait(self.tries(id, m, now)) };
        let wait = 2 * self.s.lease + begin;
        let since = self.versions.get(&key).map_or(now, |(_, t)| *t).max(renewed);
        m.target != Some(self.me()) && m.locked.is_none() && !held && now >= since + wait && !weak!(self, WaitForEver)
    }

    fn coordinate(&mut self, now: Ms) {
        if !self.coordinates(now) || !self.snap.quorum {
            self.taking.clear();
            return;
        }
        // It would take itself for gone. With the flag it could not have the lease of its node back.
        if !self.alive(self.me(), now) && !self.flagged(self.me()) {
            return;
        }
        let machines = &self.machines;
        self.taking.retain(|id| machines.get(id).is_some_and(|(m, _)| m.leaving));
        self.deaf.retain(|_, seen| now < *seen + DEAF);
        let mut list: Vec<(u32, u32)> = self.machines.iter().map(|(id, (m, _))| (m.order, *id)).collect();
        list.sort_unstable();
        let mut world = None;
        for (_, id) in list {
            if !self.read_since_written(&machine_key(id)) {
                continue;
            }
            let m = self.machines[&id].0.clone();
            // In maintenance it may decide without the lease of its node, but it is not gone for itself.
            let there = m.target.is_some_and(|t| t == self.me() || self.alive(t, now));
            if m.leaving {
                if there && !weak!(self, DeleteWithoutLease) {
                    self.taking.remove(&id);
                } else {
                    self.unprotect_for(id, now);
                }
                continue;
            }
            if m.target != Some(self.me()) {
                self.why.remove(&id);
            }
            if m.wanted != Wanted::Running || m.gave_up {
                continue;
            }
            if !m.armed {
                // Its node has already said why, in the record. If it is not there, `left_on` says it on every node.
                if m.moving.is_none() && m.note.contains(NOBODY) {
                    self.why.remove(&id);
                }
                continue;
            }
            // Even in maintenance: only its node knows whether it runs, and it leaves what does not.
            let not_taken = m.target.filter(|_| there && self.not_taken(id, &m, now));
            if there && not_taken.is_none() {
                self.cornered.remove(&id);
                continue;
            }
            self.deaf.extend(not_taken.map(|n| (n, now)));
            let w = world.get_or_insert_with(|| self.world(now));
            let (starving, crashing) = (self.starving(id, &m, now), self.crashing(id, &m, now));
            // If it stops wherever it goes, the fault goes with it: it does not go round all of them.
            let last = m.ends.iter().max_by_key(|e| e.epoch).map(|e| e.node).filter(|n| crashing.contains(n));
            let place = |avoid: bool, hungry: bool, crashes: bool, stays: bool| {
                w.place(Key::Protected(id), &self.s, &|n| {
                    if avoid && m.avoid.contains(&n) {
                        return Err("it has just failed there".into());
                    }
                    if hungry && starving.contains(&n) {
                        return Err("it had no memory left there less than an hour ago".into());
                    }
                    if crashes && crashing.contains(&n) || stays && last != Some(n) {
                        return Err("it has stopped by itself there several times".into());
                    }
                    self.says_yes(id, n)?;
                    let queue = self.machines.iter().filter(|(o, (m, _))| {
                        // One whose disks are locked may wait for ever.
                        **o != id && m.target == Some(n) && m.wanted == Wanted::Running && !m.gave_up && m.running.is_none() && m.locked.is_none()
                    });
                    if queue.count() >= self.s.starts { Err("it is already starting others".into()) } else { Ok(()) }
                })
            };
            // If only the ones where it failed are left, there is nothing better to try.
            let mut chosen = place(true, true, true, false);
            let corner = chosen.is_err() && !(starving.is_empty() && crashing.is_empty());
            let waits = corner && self.cornered.get(&id).is_none_or(|t| now < t + BEFORE_BACK);
            let next = [
                (last.is_some(), [true, true, false, true]),
                (!crashing.is_empty(), [true, true, false, false]),
                (!starving.is_empty(), [true, false, false, false]),
                (!m.avoid.is_empty(), [false; 4]),
            ];
            for (_, [avoid, hungry, crashes, stays]) in next.into_iter().filter(|(there, _)| *there && !waits) {
                if chosen.is_err() {
                    chosen = place(avoid, hungry, crashes, stays);
                }
            }
            if corner {
                self.cornered.entry(id).or_insert(now);
            } else {
                self.cornered.remove(&id);
            }
            match chosen {
                Ok(n) => {
                    let what = if not_taken.is_some() { "has not taken it" } else { "stopped answering" };
                    let gone = m.target.map(|t| format!("{} {what}", self.name(t)));
                    let reason = gone.unwrap_or_else(|| if m.note.is_empty() { "it had no node".into() } else { m.note.clone() });
                    let mut note = format!("assigned to {}: {reason}", self.name(n));
                    if starving.contains(&n) {
                        note = format!("{note}. It had no memory left there less than an hour ago, and no other node can have it now");
                    }
                    if crashing.contains(&n) {
                        note = format!("{note}. No node where it has not done so can have it now: the fault may be in the machine");
                    }
                    let regrets = w.regrets(Key::Protected(id), n);
                    if !regrets.is_empty() {
                        note = format!("{note}. Also, {regrets}");
                    }
                    self.cornered.remove(&id);
                    w.put(Key::Protected(id), n);
                    let assign = |m: &mut Machine| (m.target, m.claim, m.running) = (Some(n), None, None);
                    let sent = self.change(id, now, |m| {
                        m.excuse();
                        // It goes where it can run, and the move is not tried again. One that had ended is old.
                        m.wish = m.wish.take().filter(Wish::is_pending);
                        m.end_wish(Err(note.clone()));
                        m.left = m.left.or(m.target.map(|node| Left { node, to: None }));
                        assign(m);
                        m.note = note;
                    });
                    // So that the next ones count it. It is read again before acting on it.
                    if sent && let Some((m, _)) = self.machines.get_mut(&id) {
                        assign(m);
                        self.versions.remove(&machine_key(id));
                    }
                }
                Err(e) => drop(self.why.insert(id, format!("no node can start it: {e}"))),
            }
        }
    }

    /// Its node is gone, but it may still be running there until its lease ends.
    fn unprotect_for(&mut self, id: u32, now: Ms) {
        self.taking.insert(id);
        if weak!(self, DeleteWithoutLease) {
            return self.delete(id, now);
        }
        // It may still be shutting down on this very node.
        let Some(loc) = self.see(id, now) else { return };
        if let Some(l) = loc.filter(|l| !self.is_other(l) && !matches!(l.state, State::Off { .. })) {
            // It was left without protection by the node that this one was before it was removed, and it goes on: nothing is left to do.
            let free = !l.marked && matches!(l.state, State::Running { until: None }) && self.machines.get(&id).is_some_and(|(m, _)| !m.armed);
            if free && !weak!(self, WaitForTheFree) {
                self.delete(id, now);
            }
            return;
        }
        // RULE: having the lease proves that it no longer runs there, and closing its epoch, that
        // it is not going to run here.
        let Some(o) = self.obtain(id, 0, now) else { return };
        if self.fenced.get(&id).is_none_or(|f| *f < o.epoch) {
            self.order(Ask::Stop { id, identity: self.whose(id), epoch: o.epoch });
            return;
        }
        // RULE: the lease only proves it of this cluster. A node of another one, that somebody took for lost, may still run it, and without
        // protection anybody could start it here by hand. Not to know it is not enough to keep it protected. One that had no deadline goes on
        // there for as long as it likes: that was already so before.
        let armed = self.machines.get(&id).is_some_and(|(m, _)| m.armed);
        match self.can_start.get(&id) {
            _ if !armed => self.delete(id, now),
            Some((a, t)) if now < t + FRESH_ANSWER && a.other && !weak!(self, DeleteWithoutAsking) => {
                self.why.insert(id, format!("its protection ends when no other cluster has it: {}", a.why));
            }
            Some((_, t)) if now < t + FRESH_ANSWER => self.delete(id, now),
            _ => {
                let seen = self.seen_of(id);
                self.order(Ask::CanStart { id, identity: self.whose(id), seen });
            }
        }
    }

    // ---- What this node tells ----

    fn seen_of(&mut self, id: u32) -> String {
        let new = self.machines.get(&id).and_then(|(m, _)| {
            let (r, _) = self.reports.get(&m.target?)?;
            r.machines.iter().find(|l| l.identity == m.identity && !l.seen.is_empty()).map(|l| l.seen.clone())
        });
        match new {
            Some(s) => {
                self.seen.insert(id, s.clone());
                s
            }
            None => self.seen.get(&id).cloned().unwrap_or_default(),
        }
    }

    fn report(&mut self, now: Ms) {
        if !self.healthy(now) || !self.snap.quorum {
            return;
        }
        let me = self.me();
        let mut can = BTreeMap::new();
        let away = self.machines.iter().filter(|(_, (m, _))| m.target != Some(me) || m.running.is_none());
        // One that waits for a node to say yes cannot go by a no from before it was ended.
        let every = |m: &Machine| if m.target.is_none() && m.wanted == Wanted::Running && !m.gave_up { REPORT_EVERY.min(self.s.ask_every) } else { self.s.ask_every };
        for (id, identity, every) in away.map(|(id, (m, _))| (*id, m.identity.clone(), every(m))).collect::<Vec<_>>() {
            if let Some((a, t)) = self.can_start.get(&id) {
                can.insert(id, Answer { free: None, ..a.clone() });
                if now < t + every {
                    continue;
                }
            }
            let seen = self.seen_of(id);
            self.order(Ask::CanStart { id, identity, seen });
        }
        let listed = |l: &Local| Listed {
            id: l.id,
            identity: l.identity.clone(),
            name: l.name.clone(),
            cpu: l.cpu,
            memory_mib: l.memory_mib,
            cpu_guaranteed: l.cpu_guaranteed,
            memory_guaranteed: l.memory_guaranteed,
            disks_memory: l.disks_memory,
            running: matches!(l.state, State::Running { .. } | State::Moving) && !l.held,
            seen: l.seen.clone(),
        };
        let machines = self.local.values().filter(|l| !matches!(l.state, State::Moved { .. })).map(listed).collect();
        let stuck = self.local.values().filter_map(|l| Some((l.id, self.for_a_person(l.stuck()?)))).collect();
        let report = Report { machines, stuck, can_start: can, drives: self.drives.clone(), for_machines: self.for_machines.clone(), knows: if weak!(self, EarlierVersion) { 0 } else { KNOWS } };
        if self.reports.get(&me).is_some_and(|(r, _)| *r == report) {
            return;
        }
        let version = self.version(&node_key(me));
        let due = self.reported.is_none_or(|t| now >= t + REPORT_EVERY);
        if due && self.read_since_written(&node_key(me)) && self.put(node_key(me), Some(&report), version, now) {
            self.reported = Some(now);
        }
    }
}

/// What the VM manager says of it, or what is known without that.
fn said(note: &str) -> String {
    if note.is_empty() { "the node had no memory left".into() } else { clean(note) }
}

fn lane(a: &Action) -> Lane {
    match a {
        Action::Shared(Say::Read) => Lane::Read,
        Action::Shared(Say::Acquire { lease, .. } | Say::Renew { lease, .. } | Say::Release { lease, .. }) => Lane::Lease(lease.clone()),
        Action::Shared(Say::Put { key, .. }) => Lane::Record(key.clone()),
        Action::Shared(Say::Flag { .. } | Say::Remove { .. }) => Lane::Flag,
        Action::Driver(Ask::List { .. }) => Lane::List,
        Action::Driver(Ask::CanStart { id, .. }) => Lane::CanStart(*id),
        Action::Driver(Ask::CanMove { id, to }) => Lane::CanMove(*id, to.id),
        Action::Driver(Ask::Start { id, .. } | Ask::Extend { id, .. } | Ask::Mark { id, .. } | Ask::Shutdown { id, .. }) => Lane::Machine(*id),
        Action::Driver(Ask::Stop { id, .. } | Ask::Free { id, .. } | Ask::Migrate { id, .. } | Ask::Hold { id, .. }) => Lane::Machine(*id),
    }
}

/// Anything other than a clear yes is a no.
fn answer(r: Result<Got, Failure>) -> Answer {
    match r {
        Ok(Got::Answer(a)) => Answer { why: clean(&a.why), ..a },
        Ok(_) => Answer::no("unexpected answer from the VM manager"),
        Err(Failure::Refused(e)) => Answer::no(clean(&e)),
        Err(Failure::Unknown(e)) => Answer { late: true, ..Answer::no(clean(&e)) },
    }
}

/// For people: 1 machine, 2 machines.
pub(crate) fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Records admit no control characters, and nobody reads long ones.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}
