//! What a node knows, and what it does with it. It has no clock, disk or network: whoever drives it says what time
//! it is and carries out what it answers, so a simulator can drive thousands of clusters of them.
//!
//! Each node judges by itself with the same records, so all say the same. Only one can write what is going to be
//! done, because it is written from the version that was read; and only the node that has the machine begins.

use crate::gather::{Gathered, News, gather, rest};
use crate::judge::{Proposal, Reason, Step, Verdict, judge, last_pause, slow_drive, tenths};
use crate::model::{Arrival, Check, DAY, Entry, Order, Report, SETTINGS, Seen, Settings, WORK, Went, Work, report_key};
use oxhive_ha::shared::{Record, Snapshot};
use oxhive_placement::rules::{self, Book};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Two reports and a bit.
pub const STALE: u64 = 720;
const YES_LASTS: u64 = 1800;
const NO_LASTS: u64 = 600;
/// How long a move took says how long the next one takes, for a week.
const LEARNED: u64 = 7 * DAY;
/// From when a node says that it no longer has a machine until the one where it went tells it.
const ON_ITS_WAY: u64 = 120;
pub const MOST: usize = 5;
/// Nothing is done by itself until this long after a machine changed node or somebody changed a rule: the figures
/// of the last ten minutes have to be those of now.
pub const QUIET: u64 = 600;
/// For too much work, which is judged with those of an hour.
pub const QUIET_WORK: u64 = 3600;
/// The same advice has to stand for this long.
pub const RIPE: u64 = 180;
/// What was written has to begin before this, or it does not. It is much less than `STALE`, after which others
/// take it for lost.
pub const START: u64 = 60;
/// Without knowing how an order goes on, it ends.
const LOST: u64 = 1800;
/// Two times closer than this are the same one worked out twice. Taking one for the other each time that a node tells
/// how it is would shorten the rest of a machine little by little.
const CLOSE: u64 = 120;
/// So many failures in a row are not bad luck.
const FAILURES: usize = 3;
pub const LOG: usize = 60;

pub struct Known {
    pub report: Report,
    pub version: u64,
    /// When it was seen to change. One that was already there when this started may be from long ago.
    pub fresh: Option<u64>,
}

/// A move that this node is making, or has just made.
pub struct Doing {
    pub n: u64,
    pub at: usize,
    pub end: Option<Result<Went, String>>,
}

#[derive(Default)]
struct Thought {
    verdict: Verdict,
    hold: Option<String>,
    busy: Option<String>,
    /// The first thing that could be done without asking anybody.
    auto: Option<Proposal>,
    /// Why what is advised is only for somebody to accept.
    only_asked: Option<String>,
    applied: u64,
}

pub enum Act {
    Nothing,
    /// To be written from this version.
    Write(Box<Work>, u64),
    /// The same, and if it is written before `START`, the step begins.
    Begin(Box<Work>, u64, Box<Step>),
}

#[derive(Default)]
pub struct Mind {
    /// Seconds, of a clock that never goes back. Never compared with that of another node.
    pub clock: u64,
    /// Seconds since 1970.
    pub wall: u64,
    pub snap: Option<Snapshot>,
    pub known: BTreeMap<u64, Known>,
    /// Machines that another node has said it had, and when: that node may forget it before this one counts it.
    elsewhere: BTreeMap<String, u64>,
    /// Name of those that ran, and when their node said that it no longer has them.
    left: BTreeMap<String, (String, u64)>,
    pub checks: BTreeMap<(String, u64), (Check, u64)>,
    places: BTreeMap<String, u64>,
    /// The machines of this node have already been looked at once.
    counted: bool,
    /// When the last machine with each number left this node, as its VM manager says. It may have come back
    /// without this service, or the other node, ever telling that it was there. None if it has not said.
    pub went: Option<BTreeMap<u32, u64>>,
    /// Which machine has or had each number here.
    pub numbers: BTreeMap<u32, String>,
    /// MiB of memory that each machine of this node was using when it was last looked at.
    memory: BTreeMap<String, u64>,
    /// MiB of disks that would be copied, by the last answer: a move may last longer than what an answer counts for.
    disks: BTreeMap<(String, u64), u64>,
    /// Versions of the rules, of the settings and of the work, and when any of them or a place last changed.
    marks: Option<[u64; 3]>,
    stirred: u64,
    work_since: u64,
    ripe: Option<(String, u64)>,
    pub doing: Option<Doing>,
    thought: Thought,
}

pub fn version(s: &Snapshot, key: &str) -> u64 {
    s.records.get(key).map_or(0, |r| r.version)
}

pub fn settings(s: &Snapshot) -> Settings {
    s.records.get(SETTINGS).and_then(|r| serde_json::from_str(&r.value).ok()).unwrap_or_default()
}

/// If it cannot be read, nobody knows what is under way.
fn work(s: &Snapshot) -> Result<Work, String> {
    s.records.get(WORK).map_or(Ok(Work::default()), |r| serde_json::from_str(&r.value).map_err(|_| "What is being moved cannot be read: it was written by a later version, or is damaged".into()))
}

/// What has to be judged, taken out so that nobody waits for it.
pub struct Task {
    gathered: Gathered,
    fixed: BTreeMap<String, String>,
    protected: bool,
    /// The longest pause, in milliseconds.
    pause: u64,
    itself: bool,
    applied: u64,
}

impl Task {
    fn run(self) -> Thought {
        let Gathered { mut picture, hold, busy, .. } = self.gathered;
        if hold.is_some() {
            return Thought { hold, busy, applied: self.applied, ..Default::default() };
        }
        let mut verdict = judge(&picture, MOST);
        let mut only_asked = None;
        let auto = self.itself.then(|| {
            let long: BTreeMap<String, u64> = picture.machines.iter().filter_map(|m| Some((m.identity.clone(), last_pause(&picture, &m.identity).filter(|p| *p > self.pause)?))).collect();
            for m in &mut picture.machines {
                m.spared = long.get(&m.identity).map(|p| format!("its last move stopped it for {:.1} s, more than what was chosen", tenths(*p)));
                if m.protected() && !self.protected {
                    m.fixed = Some("high availability protects it, and those only move if somebody asks".into());
                } else if let Some(why) = self.fixed.get(&m.identity) {
                    m.fixed = Some(why.clone());
                }
                for c in m.checks.values_mut().filter(|c| c.no.is_empty()) {
                    c.no = c.people.clone().unwrap_or_default();
                }
            }
            let mut auto = judge(&picture, 1).proposals.pop();
            if let Some(p) = &mut auto {
                for s in p.steps.iter().filter(|s| p.reason != Reason::Start && s.pause.is_some_and(|ms| ms > self.pause)) {
                    let why = match last_pause(&picture, &s.identity) {
                        Some(ms) if ms > self.pause => "a rule that must be met counts for more".to_string(),
                        Some(ms) => format!("what counts for that is its own last move, which stopped it for {:.1} s", tenths(ms)),
                        None => "what counts for that is its own last move, and it has not had any".into(),
                    };
                    p.costs += &format!(" {} moves by itself although it may be stopped for longer than the {:.1} s that were chosen: {why}.", s.name, tenths(self.pause));
                }
                // The page shows the ones that are advised.
                for q in verdict.proposals.iter_mut().filter(|q| q.key == p.key) {
                    q.costs = p.costs.clone();
                }
            }
            if auto.is_none() {
                only_asked = verdict.proposals.iter().flat_map(|p| &p.steps).find_map(|s| {
                    let m = picture.machines.iter().find(|m| m.identity == s.identity)?;
                    Some(format!("{} only moves if somebody asks: {}", m.name, m.fixed.as_ref().or(m.checks.get(&s.to).and_then(|c| c.people.as_ref())).or(m.spared.as_ref())?))
                });
            }
            auto
        }).flatten();
        Thought { verdict, hold, busy, auto, only_asked, applied: self.applied }
    }
}

pub struct Answer(Thought);

pub fn think(t: Task) -> Answer {
    Answer(t.run())
}

impl Mind {
    fn since(&self, t: u64) -> u64 {
        self.clock.saturating_sub(t)
    }

    pub fn is_fresh(&self, k: &Known) -> bool {
        k.fresh.is_some_and(|t| self.since(t) < STALE)
    }

    pub fn gathered(&self, book: Option<&Book>) -> Option<Gathered> {
        let mut snap = self.snap.clone()?;
        if let Some(b) = book {
            snap.records.insert(rules::RECORD.into(), Record { value: serde_json::to_string(b).ok()?, version: 1 });
        }
        let s = settings(&snap);
        let news = self.known.iter().map(|(n, k)| (*n, News { report: &k.report, fresh: self.is_fresh(k) })).collect();
        let lost: Vec<String> = self.left.iter().filter(|(i, (_, t))| self.since(*t) < ON_ITS_WAY && !self.known.values().any(|k| k.report.machines.contains_key(*i))).map(|(_, (n, _))| n.clone()).collect();
        let mut g = gather(&snap, &news, &lost, s.limit.into(), s.dismissed.into_iter().filter(|(_, until)| *until > self.wall).map(|(k, _)| k).collect());
        // One that took too long could leave nothing worth moving there, and so no other to know better by.
        g.picture.pauses.values_mut().flatten().filter(|x| x.at + LEARNED < self.wall).for_each(|x| x.took = None);
        Some(g)
    }

    pub fn learn(&mut self, snap: Snapshot) {
        let clock = self.clock;
        self.known.retain(|n, _| snap.nodes.iter().any(|x| x.id == *n));
        for n in &snap.nodes {
            let Some(r) = snap.records.get(&report_key(n.id)) else { continue };
            let before = self.known.get(&n.id).map(|k| (k.version, k.fresh));
            if before.is_some_and(|(v, _)| v == r.version) {
                continue;
            }
            if let Ok(report) = serde_json::from_str::<Report>(&r.value) {
                if n.id != snap.id {
                    self.elsewhere.extend(report.machines.keys().map(|m| (m.clone(), clock)));
                }
                for (i, m) in self.known.get(&n.id).iter().flat_map(|k| &k.report.machines).filter(|(i, m)| m.running && !report.machines.contains_key(*i)) {
                    self.left.insert(i.clone(), (m.name.clone(), clock));
                }
                for i in report.machines.iter().filter(|(_, m)| m.running).map(|(i, _)| i) {
                    if self.places.insert(i.clone(), n.id).is_some_and(|b| b != n.id) {
                        self.stirred = clock;
                    }
                }
                self.known.insert(n.id, Known { report, version: r.version, fresh: before.map(|_| clock) });
            }
        }
        self.elsewhere.retain(|_, t| clock.saturating_sub(*t) < DAY);
        self.left.retain(|_, (_, t)| clock.saturating_sub(*t) < ON_ITS_WAY);
        let marks = [rules::RECORD, SETTINGS, WORK].map(|k| version(&snap, k));
        if self.marks.is_none_or(|m| m[2] != marks[2]) {
            self.work_since = clock;
        }
        // When it starts it does not know what has just happened.
        if self.marks != Some(marks) {
            (self.marks, self.stirred) = (Some(marks), clock);
        }
        self.snap = Some(snap);
    }

    /// When each machine arrived, which the caller keeps: one that another node had was moved. None if the cluster
    /// has not been read yet. Without what was kept, or if it cannot be right, it is what this node last told, or a
    /// doubt: not known is not never.
    pub fn arrivals(&mut self, r: &mut Report, saved: Option<&Seen>) -> Option<Seen> {
        let snap = self.snap.as_ref()?;
        let wall = self.wall;
        let last: Option<Report> = snap.records.get(&report_key(snap.id)).and_then(|r| serde_json::from_str(&r.value).ok());
        let mut new = BTreeMap::new();
        self.numbers.extend(r.machines.iter().map(|(i, m)| (m.id, i.clone())));
        self.memory.extend(r.machines.iter().map(|(i, m)| (i.clone(), m.used.map_or(m.memory_mib, |u| (u.memory[1] as u64).min(m.memory_mib)))));
        for (identity, m) in &mut r.machines {
            // One that came while this was off may have been moved: to leave it alone for a day does no harm.
            let came = !self.counted || self.elsewhere.contains_key(identity);
            // High availability brought it because its node failed: nobody chose this place.
            let rescued = snap.records.iter().any(|(k, r)| k.starts_with("ha-vm-") && r.value.contains(identity.as_str()) && r.value.contains("stopped answering"));
            let mut a = match saved.map(|s| s.get(identity)) {
                Some(Some(a)) if a.doubt && a.at == 0 => Arrival { at: wall, doubt: true },
                Some(Some(a)) => *a,
                Some(None) => Arrival { at: if came && !rescued { wall } else { 0 }, doubt: false },
                None => Arrival { at: wall, doubt: !self.elsewhere.contains_key(identity) },
            };
            // The clock was wrong then, or is now.
            if a.at > wall {
                a = Arrival { at: wall, doubt: a.doubt || a.at > wall + DAY };
            }
            let told = last.as_ref().and_then(|l| Some((l.at / 1000, l.machines.get(identity).filter(|m| m.rests > 0)?)));
            let told = told.map(|(at, m)| Arrival { at: (at + m.rests).saturating_sub(DAY).min(wall), doubt: m.doubt });
            // If it left and is here, it came back after that.
            let went = self.went.as_ref().and_then(|w| w.get(&m.id)).map(|at| Arrival { at: *at.min(&wall), doubt: false });
            for known in [told, went].into_iter().flatten() {
                if known.at + DAY > wall && (known.at > a.at + CLOSE && !known.doubt || a.doubt && (!known.doubt || known.at + CLOSE < a.at)) {
                    a = known;
                }
            }
            new.insert(identity.clone(), a);
            (m.rests, m.doubt) = ((a.at + DAY).saturating_sub(wall), a.doubt);
            // Until the VM manager says which ones left.
            if self.went.is_none() && (m.rests == 0 || m.doubt) {
                (m.rests, m.doubt) = (DAY, true);
            }
            m.doubt &= m.rests > 0;
        }
        self.counted = true;
        Some(new)
    }

    /// Adds to what this node is going to tell what was answered about moving its machines.
    pub fn answers(&mut self, r: &mut Report) {
        let clock = self.clock;
        self.checks.retain(|_, (c, t)| clock.saturating_sub(*t) < if c.no.is_empty() { YES_LASTS } else { NO_LASTS });
        for ((identity, to), (c, _)) in &self.checks {
            if c.no.is_empty() {
                self.disks.insert((identity.clone(), *to), c.disks_mib);
            }
            if let Some(m) = r.machines.get_mut(identity) {
                m.checks.insert(*to, c.clone());
            }
        }
    }

    /// What a machine that left this node had to copy. None if nobody had asked about its disks.
    pub fn copied(&self, identity: &str, to: &str) -> Option<u64> {
        let node = self.snap.as_ref()?.nodes.iter().find(|n| n.name == to)?.id;
        Some(self.memory.get(identity)? + self.disks.get(&(identity.to_owned(), node))?)
    }

    /// What both nodes answer just before a step begins. If it is not to begin, what has to be written instead.
    pub fn asked_again(&mut self, w: &Work, s: &Step, answer: Check) -> Option<Work> {
        let why = Some(&answer.no).filter(|n| !n.is_empty()).or(answer.people.as_ref()).cloned();
        self.checks.insert((s.identity.clone(), s.to), (answer, self.clock));
        let why = why?;
        // As if it had not been said, unless some of it is done.
        Some(if w.order.as_ref().is_some_and(|o| o.at > 0) { w.clone().end(self.wall, Some(format!("It was left half done. {}: {why}", s.name))) } else { Work { order: None, ..w.clone() } })
    }

    /// The first move advised for a machine of this node that nobody has asked about: machine and node.
    pub fn to_ask(&self) -> Option<(&Step, String)> {
        let snap = self.snap.as_ref()?;
        let mut all = self.thought.verdict.proposals.iter().chain(&self.thought.auto).flat_map(|p| &p.steps);
        let s = all.find(|s| s.from == snap.id && !s.checked && !self.checks.contains_key(&(s.identity.clone(), s.to)))?;
        Some((s, snap.nodes.iter().find(|n| n.id == s.to)?.name.clone()))
    }

    pub fn task(&self) -> Option<Task> {
        let (gathered, snap) = (self.gathered(None)?, self.snap.as_ref()?);
        let s = settings(snap);
        let doubts = self.known.values().flat_map(|k| &k.report.machines).filter(|(_, m)| m.doubt)
            .map(|(i, m)| (i.clone(), format!("it is not known whether it was moved in the last day, and it is left alone for {} more", rest(m.rests))));
        let fixed = doubts.chain(work(snap).unwrap_or_default().log.iter().filter(|e| self.recent(e, &s))
            .filter_map(|e| Some((e.stopped_at.clone()?, "it could not be moved less than a day ago".to_string())))).collect();
        Some(Task { gathered, fixed, protected: s.protected, pause: s.pause, itself: s.itself, applied: snap.applied })
    }

    pub fn thought(&mut self, a: Answer) {
        self.thought = a.0;
        let key = self.thought.auto.as_ref().filter(|p| p.steps.iter().all(|s| s.checked)).map(|p| p.key.clone());
        self.ripe = key.map(|k| match self.ripe.take() {
            Some((old, t)) if old == k => (old, t),
            _ => (k, self.clock),
        });
    }

    /// Whether this failure still counts. Somebody who chooses again how it is done has seen them.
    fn recent(&self, e: &Entry, s: &Settings) -> bool {
        e.failed.is_some() && e.ended + DAY > self.wall && e.ended > s.since
    }

    /// Why nothing is to begin by itself now, although it may be advised.
    fn no(&self, s: &Settings, w: &Work, seconds: u64) -> Option<String> {
        if !s.itself {
            return Some("Nothing moves by itself".into());
        }
        if let Some(e) = &self.thought.hold {
            return Some(e.clone());
        }
        if let Some(e) = &self.thought.busy {
            return Some(e.clone());
        }
        let last: Vec<&Entry> = w.log.iter().rev().take(FAILURES).collect();
        if last.len() == FAILURES && last.iter().all(|e| self.recent(e, s)) {
            return Some("The last three moves failed. Nothing else is moved by itself for a day, or until somebody saves again how it is done".into());
        }
        match s.left(self.wall) {
            None => Some("It is not the time chosen for moving".into()),
            Some(left) if left < seconds => Some("It might not end within the time chosen for moving".into()),
            Some(_) => None,
        }
    }

    /// Nothing that begins by itself is urgent, except what lets a protected machine that is off start.
    fn slow(&self, snap: &Snapshot, p: &Proposal) -> Option<String> {
        let mut nodes = p.steps.iter().filter(|_| p.reason != Reason::Start).flat_map(|s| [s.from, s.to]);
        let why = nodes.find_map(|n| slow_drive(&snap.nodes.iter().find(|x| x.id == n)?.name, self.known.get(&n)?.report.disk_ms))?;
        Some(format!("It waits for a drive that is slow now: {why}"))
    }

    /// Why what stands would not begin yet, for the page too.
    fn waits(&self, snap: &Snapshot, w: &Work, p: &Proposal) -> Option<String> {
        if let Some(e) = self.no(&settings(snap), w, p.steps.iter().map(|s| s.seconds).sum()) {
            return Some(e);
        }
        if let Some(e) = self.slow(snap, p) {
            return Some(e);
        }
        let quiet = if p.reason == Reason::Work { QUIET_WORK } else { QUIET };
        if self.since(self.stirred) < quiet {
            return Some(format!("Something has just changed. It waits {} more, until the figures are those of now", crate::judge::time(quiet - self.since(self.stirred))));
        }
        // What the nodes told before the last move ended does not count.
        let at = version(snap, WORK);
        if self.known.values().any(|k| self.is_fresh(k) && k.version < at) {
            return Some("Some node has not told how it is since the last move".into());
        }
        if !p.steps.iter().all(|s| s.checked) {
            return Some("Both nodes are being asked whether it can be done".into());
        }
        if self.ripe.as_ref().is_none_or(|(k, t)| *k != p.key || self.since(*t) < RIPE) {
            return Some("It has only been advised for a moment".into());
        }
        None
    }

    /// Whether the machine runs here, as this node told after the order was last written.
    fn here(&self, snap: &Snapshot, identity: &str) -> Option<bool> {
        let k = self.known.get(&snap.id).filter(|k| k.version > version(snap, WORK))?;
        match k.report.machines.get(identity) {
            Some(m) if m.moving => None,
            m => Some(m.is_some_and(|m| m.running)),
        }
    }

    fn there(&self, s: &Step) -> bool {
        self.known.get(&s.to).is_some_and(|k| self.is_fresh(k) && k.report.machines.get(&s.identity).is_some_and(|m| m.running))
    }

    /// Whether there may be anything to do.
    pub fn may_act(&self) -> bool {
        self.snap.as_ref().is_some_and(|s| settings(s).itself || work(s).is_ok_and(|w| w.order.is_some()))
    }

    /// The next thing to do, if it was thought with what was last read.
    pub fn act(&mut self) -> Act {
        let Some(snap) = &self.snap else { return Act::Nothing };
        let Ok(w) = work(snap) else { return Act::Nothing };
        if !snap.quorum || self.thought.applied != snap.applied {
            return Act::Nothing;
        }
        let (me, at) = (snap.id, version(snap, WORK));
        let write = |w: Work| Act::Write(Box::new(w), at);
        let Some(o) = &w.order else {
            self.doing = None;
            let Some(p) = &self.thought.auto else { return Act::Nothing };
            if p.steps.first().is_none_or(|s| s.from != me) || self.waits(snap, &w, p).is_some() {
                return Act::Nothing;
            }
            let count = w.count + 1;
            return write(Work { order: Some(Order { n: count, proposal: p.clone(), at: 0, began: None, made: vec![] }), count, log: w.log });
        };
        let Some(s) = o.proposal.steps.get(o.at).cloned() else { return write(w.end(self.wall, Some("It was not understood".into()))) };
        if s.from != me {
            let gone = self.known.get(&s.from).is_none_or(|k| !self.is_fresh(k)) && self.since(self.work_since) >= STALE;
            let name = snap.nodes.iter().find(|n| n.id == s.from).map_or_else(|| format!("Node {}", s.from), |n| n.name.clone());
            return if gone { write(w.end(self.wall, Some(format!("{name} stopped talking, and it is not known how it went")))) } else { Act::Nothing };
        }
        if self.doing.as_ref().is_some_and(|d| d.n != o.n || d.at != o.at) {
            self.doing = None;
        }
        if o.began.is_none() {
            let chosen = settings(snap);
            let no = self.no(&chosen, &w, 0).or_else(|| (s.protected && !chosen.protected).then(|| "The protected machines are no longer to be moved".into()));
            if o.at == 0 {
                // Nothing has been done yet: if it is not what is wanted any more, it is as if it had not been said.
                if no.is_some() || self.slow(snap, &o.proposal).is_some() || self.thought.auto.as_ref().is_none_or(|p| p.key != o.proposal.key) {
                    return write(Work { order: None, ..w });
                }
            } else if self.here(snap, &s.identity) != Some(true) || no.is_some() {
                let why = no.unwrap_or_else(|| format!("{} is no longer where it was", s.name));
                return if self.since(self.work_since) >= LOST || !chosen.itself { write(w.end(self.wall, Some(format!("It was left half done. {why}")))) } else { Act::Nothing };
            }
            let mut w = w.clone();
            if let Some(o) = &mut w.order {
                o.began = Some(self.wall);
            }
            return Act::Begin(Box::new(w), at, Box::new(s));
        }
        match self.doing.as_ref().map(|d| d.end.clone()) {
            Some(Some(Ok(went))) => write(w.step(self.wall, Some(went))),
            // It failed if the machine is still here. The answer may be what went wrong.
            Some(Some(Err(why))) => match self.here(snap, &s.identity) {
                Some(false) if self.there(&s) => write(w.step(self.wall, None)),
                None | Some(false) if self.since(self.work_since) < STALE => Act::Nothing,
                _ => write(w.end(self.wall, Some(why))),
            },
            Some(None) => Act::Nothing,
            // This service started again meanwhile, and the VM manager may have gone on.
            None => match self.here(snap, &s.identity) {
                Some(true) => write(w.end(self.wall, Some("The service that orders the moves started again meanwhile, and the machine is still where it was".into()))),
                Some(false) if self.there(&s) => write(w.step(self.wall, None)),
                _ if self.since(self.work_since) >= LOST => write(w.end(self.wall, Some("It is not known how it went".into()))),
                _ => Act::Nothing,
            },
        }
    }

    // ---- For the page ----

    pub fn verdict(&self) -> &Verdict {
        &self.thought.verdict
    }

    pub fn hold(&self) -> Option<&String> {
        self.thought.hold.as_ref()
    }

    pub fn view(&self, snap: &Snapshot) -> Value {
        let (s, w) = (settings(snap), work(snap));
        let broken = w.as_ref().err().cloned();
        let w = w.unwrap_or_default();
        let next = self.thought.auto.as_ref().filter(|_| w.order.is_none());
        json!({
            "itself": s.itself, "from": s.from, "to": s.to, "protected": s.protected, "pause": s.pause,
            "next": next.map(|p| &p.key), "title": next.map(|p| &p.title),
            "waits": broken.or_else(|| next.map_or_else(|| self.no(&s, &w, 0).or_else(|| self.thought.only_asked.clone()), |p| self.waits(snap, &w, p))),
            "order": w.order, "log": w.log,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_ha::shared::{Capacity, NodeView};

    /// A protected machine that is off is worse than a move that takes longer.
    #[test]
    fn a_slow_drive_does_not_keep_a_protected_machine_off() {
        let node = |id: u64| NodeView { id, name: format!("n{id}"), capacity: Capacity { cpus: 8, memory_mib: 16384 }, maintenance: false, voter: true };
        let itself = serde_json::to_string(&Settings { itself: true, ..Default::default() }).unwrap();
        let records = [(SETTINGS.to_string(), Record { value: itself, version: 1 })].into();
        let snap = Snapshot { id: 1, quorum: true, nodes: vec![node(1), node(2)], records, ..Default::default() };
        let step = Step { identity: "i".into(), id: 7, name: "m7".into(), protected: false, from: 1, to: 2, seconds: 20, least: None, pause: None, copy_mib: 0, checked: true };
        let of = |reason| Proposal { key: "k".into(), reason, title: String::new(), wrong: String::new(), gains: String::new(), costs: String::new(), steps: vec![step.clone()], changes: vec![] };
        for slow in [1, 2] {
            let mut m = Mind::default();
            for n in [1, 2] {
                m.known.insert(n, Known { report: Report { disk_ms: Some(if n == slow { 900 } else { 249 }), ..Default::default() }, version: 1, fresh: Some(0) });
            }
            for reason in [Reason::Rule, Reason::Work] {
                assert!(m.slow(&snap, &of(reason)).is_some_and(|e| e.contains(&format!("0.90 s on n{slow}"))));
            }
            assert_eq!(m.slow(&snap, &of(Reason::Start)), None);
            let waits = |reason| m.waits(&snap, &Work::default(), &of(reason)).unwrap();
            assert!(waits(Reason::Rule).contains("drive") && waits(Reason::Start).starts_with("Something has just changed"));
        }
    }
}
