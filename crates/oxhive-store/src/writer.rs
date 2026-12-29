//! The single writer of a volume. Protocol and invariants R1 to R5 are in the README.
//!
//! What the guest asks for waits for its answers. Repairs never do: `tick` sends at most one request
//! to each replica and goes on when the answer comes, so a slow one holds up nobody.

use crate::proto::{Found, Item, Lease, NodeId, Request, Response, Standing, Transport};
use crate::replica::{ASIDE, ASIDE_END, HISTORY, MAX_ASIDE, MAX_EMPTY, MAX_ITEMS, REFUSED};
use crate::{BLOCK, Key};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Unanswered requests to remember, in case the answer arrives late.
const MAX_IN_FLIGHT: usize = 4096;
/// Blocks per repair step.
const SYNC_BATCH: usize = 16;
/// Missing blocks looked at in each repair step.
const SYNC_LOOK: usize = 512;
const _: () = assert!(SYNC_BATCH <= MAX_ITEMS && SYNC_LOOK <= MAX_EMPTY);
/// The low bits of an epoch are for the writer that holds it: with a witness, it moves on to the
/// next one to leave a replica behind. So whoever grants epochs has to do it in these steps.
pub const EPOCH_STEP: u64 = 1 << 16;
/// In the version of what is written once more than half of the replicas have sealed the epoch.
/// Whoever takes over later always meets one of those. If none of them knows of that epoch, one has
/// forgotten it. Older stores do not have it.
const SERVED: u64 = 1 << 62;
/// The same, once more than half have the history of the volume with this use in it: see `History`. If the
/// history of somebody who takes over later does not have it, they have forgotten that use.
const KNOWN: u64 = 1 << 61;

/// The uses that the volume has had, by their epoch without its low bits. It is kept in a block of its own, `HISTORY`, that
/// no guest reaches, and only grows: any version of it has all that an earlier one had.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct History {
    /// In this one every replica had everything, so nothing from before it says anything.
    start: u64,
    /// Those since then.
    uses: BTreeSet<u64>,
}

impl History {
    const MAGIC: u64 = u64::from_le_bytes(*b"oxhist-1");
    const MOST: usize = BLOCK / 8 - 3;

    fn has(&self, epoch: u64) -> bool {
        let n = epoch / EPOCH_STEP;
        n <= self.start || self.uses.contains(&n)
    }

    fn add(&mut self, epoch: u64) {
        self.uses.insert(epoch / EPOCH_STEP);
        while self.uses.len() > Self::MOST {
            // It sees less, but it never says that something known is not.
            self.start = self.start.max(self.uses.pop_first().expect("there are many"));
        }
    }

    fn to_block(&self) -> Vec<u8> {
        let mut out: Vec<u8> = [Self::MAGIC, self.start, self.uses.len() as u64].into_iter().chain(self.uses.iter().copied()).flat_map(u64::to_le_bytes).collect();
        out.resize(BLOCK, 0);
        out
    }

    fn from_block(d: &[u8]) -> Option<Self> {
        let n: Vec<u64> = d.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
        let [Self::MAGIC, start, count, uses @ ..] = &n[..] else { return None };
        Some(Self { start: *start, uses: uses.get(..usize::try_from(*count).ok()?)?.iter().copied().collect() })
    }
}

/// Data that a replica held of a block whose last version is lost. It is never written over before it is kept apart, in
/// `ASIDE`, and only a person discards it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Aside {
    pub block: u64,
    /// The version that it was.
    pub key: Key,
    /// The one that held it.
    pub node: NodeId,
    pub hash: [u8; 32],
}

impl Aside {
    const MAGIC: u64 = u64::from_be_bytes(*b"oxaside1");

    /// Where it is kept. Its data is in the next one.
    pub fn place(block: u64, key: Key) -> u64 {
        let mut h = blake3::Hasher::new();
        [block, key.epoch, key.version].iter().for_each(|n| _ = h.update(&n.to_le_bytes()));
        let n = u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().expect("8 bytes"));
        ASIDE + 2 * (n % ((ASIDE_END - ASIDE) / 2))
    }

    fn to_block(self) -> Vec<u8> {
        let n = [Self::MAGIC, self.block, self.key.epoch, self.key.version, self.node as u64];
        let mut out: Vec<u8> = n.into_iter().flat_map(u64::to_le_bytes).chain(self.hash).collect();
        out.resize(BLOCK, 0);
        out
    }

    fn from_block(d: &[u8]) -> Option<Self> {
        let n: Vec<u64> = d.get(..40)?.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
        let [Self::MAGIC, block, epoch, version, node] = n[..] else { return None };
        Some(Self { block, key: Key { epoch, version }, node: node.try_into().ok()?, hash: d.get(40..72)?.try_into().ok()? })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub vol: u64,
    /// Size in blocks. Fixed when the volume is created.
    pub blocks: u64,
    /// Granted by another module; it grows and is never reused.
    pub epoch: u64,
    /// Random on every start (`oxhive_store::random`).
    pub nonce: u64,
    /// Epoch of whoever decides where the machine runs, if anybody does.
    pub guard: Option<u64>,
    pub nodes: BTreeSet<NodeId>,
    /// One of `nodes` that votes but keeps no data.
    pub witness: Option<NodeId>,
    /// The one in this same computer, which is asked first.
    pub near: Option<NodeId>,
    /// Deadline of each operation.
    pub timeout: Duration,
    /// Time without an answer before a request is resent.
    pub retry: Duration,
    /// How often each replica is asked whether it is still with us, and scrubbed.
    pub beat: Duration,
    /// Limit for repairs and scrubs, which several volumes can share.
    pub repair: Arc<Throttle>,
    /// Bytes each replica scrubs per step; 0 disables it.
    pub scrub: u64,
    /// Somebody decided to go on without what was forgotten before this epoch.
    pub forgiven: u64,
    /// For a machine that has had it since this epoch: refused if another node has used it later.
    pub since: Option<u64>,
    /// The highest seal that somebody had when asked just before. Whoever has it has to be heard before deciding: more
    /// than half can answer sooner, all of them having forgotten it, and then the disk stops with what they lost at hand.
    pub seen: u64,
    /// Those that said just before something else than the rest: they are waited for, in case they remember what the rest forgot.
    pub hear: BTreeSet<NodeId>,
}

/// The node that an epoch was granted to.
pub fn granted_to(epoch: u64) -> NodeId {
    ((epoch / EPOCH_STEP) & 0xff) as NodeId
}

/// Whether a seal says that a node other than `me` has had the disk since `since`. Whoever has it has sealed
/// more than half of the replicas with an epoch above all that it found, so it does not depend on the clocks.
/// With fewer nothing has been confirmed to its machine, see `is_serving`, and nothing will be: those that
/// have promised to `me` accept no more seals of it. With one it may have had it, as not all are always seen.
pub fn another_had_it(sealed: u64, since: u64, me: NodeId) -> bool {
    sealed >= since && granted_to(sealed) != me
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Another writer holds a higher epoch. This one is of no further use.
    Fenced(u64),
    /// There is no majority. Nothing was done.
    NoQuorum(String),
    /// The write reached some replica but not enough: it may end up applied or not.
    Unconfirmed,
    /// The same, because there is no room for it.
    NoSpace,
    /// No reachable replica holds the latest version intact.
    Unreadable(u64),
    /// This replica holds what was confirmed, and those that have to know of it do not. Going on
    /// would lose it.
    Forgotten(NodeId),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Fenced(e) => write!(f, "another writer has taken the volume (epoch {e})"),
            Self::NoQuorum(e) => write!(f, "no majority of replicas: {e}"),
            Self::Unconfirmed => write!(f, "write not confirmed: it may end up applied or not"),
            Self::NoSpace => write!(f, "no space left in the replicas"),
            Self::Unreadable(b) => write!(f, "no reachable replica has valid data for block {b}"),
            Self::Forgotten(n) => write!(f, "replica {n} holds newer data that may have been confirmed, and the others have forgotten it"),
            Self::Invalid(e) => write!(f, "invalid request: {e}"),
        }
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Degraded,
    NoQuorum,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Status {
    pub health: Health,
    pub explanation: String,
    /// Replicas that can still fail without losing anything or stopping.
    pub spare: usize,
    /// Blocks whose data no replica at hand has.
    pub holes: usize,
    /// How many have something put aside, once it is known which were discarded: see `Aside`.
    pub aside: Option<usize>,
    pub replicas: BTreeMap<NodeId, Standby>,
    /// The replica that holds what the others have forgotten: see `Error::Forgotten`.
    pub forgotten: Option<NodeId>,
    /// Those whose version does not know `HISTORY`: with them the volume may not notice that a use was forgotten.
    pub old: BTreeSet<NodeId>,
    /// Something was written in this use, by whoever has it or to repair it.
    pub wrote: bool,
}

/// How a replica is doing.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Standby {
    /// It counts for confirming writes.
    pub current: bool,
    /// Blocks it still has to receive; none if it is not known.
    pub missing: Option<usize>,
    pub trouble: Option<String>,
}

enum State {
    Out,
    /// Telling what it holds: its standing, what it said so far and from where to go on.
    Listing(Standing, Inventory, u64),
    /// Catching up. If it has been asked to seal, it may have done it even if we do not know.
    Joining(Standing, bool),
    /// Has sealed the epoch: its confirmations count.
    In(Standing),
}

/// What a replica is doing for its own repair.
#[derive(Clone, Copy)]
enum Work {
    Prepare,
    List,
    /// Another one reads what this one is missing.
    Fetch,
    /// The same for what has to be covered.
    Cover,
    Fill,
    /// What it has of the blocks that it would be told are lost.
    Look,
    Seal,
    Beat,
    Scrub,
}

struct Job {
    id: u64,
    work: Work,
    /// Who has to answer.
    from: NodeId,
    req: Request,
    /// The last version when it was sent: the answer says nothing of the later ones.
    asked: Key,
    sent: Duration,
    resend: Duration,
}

struct Peer {
    state: State,
    /// Blocks whose latest version it is not known to hold, and whether it at least knows so.
    missing: BTreeMap<u64, bool>,
    /// Of those, the ones whose latest version was sent to it and it did not answer: it may hold them.
    unsure: BTreeSet<u64>,
    /// Blocks where it holds an unconfirmed write of an earlier epoch, newer than what was decided.
    cover: BTreeMap<u64, Key>,
    /// Of what it would be told is lost, where the other data that it has goes, or nothing if it has none.
    looked: BTreeMap<u64, Option<u64>>,
    /// It has data that has to be put aside, and there is nowhere to.
    held: bool,
    /// Why it is not being counted on right now.
    trouble: Option<String>,
    job: Option<Job>,
    /// Not to be bothered before.
    rest: Duration,
    /// When it was last given up.
    silent: Duration,
    /// When the last beat that it answered well was sent, and when to send another.
    beat: Duration,
    due: Duration,
    promised: Duration,
    /// Where to go on looking in `missing`, and whether nothing was found since the beginning.
    cursor: u64,
    barren: bool,
}

impl Peer {
    fn new() -> Self {
        let zero = Duration::ZERO;
        Self {
            state: State::Out,
            missing: BTreeMap::new(),
            unsure: BTreeSet::new(),
            cover: BTreeMap::new(),
            looked: BTreeMap::new(),
            held: false,
            trouble: Some("is not contacted yet".into()),
            job: None,
            rest: zero,
            silent: zero,
            beat: zero,
            due: zero,
            promised: zero,
            cursor: 0,
            barren: false,
        }
    }

    fn is_in(&self) -> bool {
        matches!(self.state, State::In(_))
    }

    /// Whether what it holds is known.
    fn known(&self) -> bool {
        matches!(self.state, State::In(_) | State::Joining(..))
    }

    /// Whether it may have sealed the epoch.
    fn may_be_in(&self) -> bool {
        matches!(self.state, State::In(_) | State::Joining(_, true))
    }
}

/// Outcome of a maintenance step.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Progress was made: there may be more to do.
    Progress,
    /// Nothing pending.
    Idle,
    /// Call again after this long.
    Wait(Duration),
}

/// Block, version and whether the data was sent.
type Sent = Vec<(u64, Key, bool)>;
type Inventory = BTreeMap<u64, (Key, bool)>;

pub struct Writer<T> {
    net: T,
    cfg: Config,
    /// Latest version of each written block. Absent ones are zeros.
    map: BTreeMap<u64, Key>,
    /// Data of versions not yet known to be safe.
    pending: BTreeMap<u64, Vec<u8>>,
    peers: BTreeMap<NodeId, Peer>,
    /// Requests sent: replica and versions they carried.
    in_flight: BTreeMap<u64, (NodeId, Sent)>,
    next_id: u64,
    version: u64,
    /// The version at two moments, the first one at least `retry` * 4 ago: what came later may still
    /// be on its way to the slowest replica.
    marks: [(Duration, u64); 2],
    fenced: Option<u64>,
    /// `map` is already the starting state of the epoch. It is never decided again.
    decided: bool,
    /// The epoch granted, and the seal on which the starting state was decided.
    base: u64,
    sealed: u64,
    forgotten: Option<NodeId>,
    /// The last use of the one that proves that something was forgotten, and the last one in which anybody has something written.
    proof: Option<u64>,
    latest: u64,
    /// The uses after this one count as if they had not been: see `back_to`.
    back: Option<u64>,
    /// Nothing if those at hand do not have it, or cannot read it: then it says nothing of anybody. It may be that the only
    /// one with the last seal is of an earlier version.
    history: Option<History>,
    /// This use is in it, and more than half have it.
    listed: bool,
    tried: bool,
    /// Those of a version that does not know `HISTORY`, and those that hold one. One that was put back to an earlier version
    /// holds one that can no longer be brought up to date, so it is not up to date.
    old: BTreeSet<NodeId>,
    holds: BTreeSet<NodeId>,
    /// Of what was put aside, what is known to have been discarded, and whether that is known of all.
    gone: BTreeSet<u64>,
    recalled: bool,
    /// With a witness, a replica that may have sealed this epoch was given up: nothing is confirmed
    /// until the others have moved on to another.
    outdated: bool,
    started: Duration,
    changes: u64,
}

impl<T: Transport> Writer<T> {
    pub fn new(net: T, cfg: Config) -> Self {
        Self {
            peers: cfg.nodes.iter().map(|n| (*n, Peer::new())).collect(),
            started: net.now(),
            base: cfg.epoch,
            sealed: 0,
            forgotten: None,
            proof: None,
            latest: 0,
            back: None,
            history: None,
            listed: false,
            tried: false,
            old: BTreeSet::new(),
            holds: BTreeSet::new(),
            gone: BTreeSet::new(),
            recalled: false,
            net,
            cfg,
            map: BTreeMap::new(),
            pending: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            next_id: 0,
            version: 0,
            marks: Default::default(),
            fenced: None,
            decided: false,
            outdated: false,
            changes: 0,
        }
    }

    pub fn net(&mut self) -> &mut T {
        &mut self.net
    }

    pub fn vol(&self) -> u64 {
        self.cfg.vol
    }

    /// The one in use, which may be higher than the one granted.
    pub fn epoch(&self) -> u64 {
        self.cfg.epoch
    }

    /// Volume, size and an epoch to give it back with. Nothing if somebody else has it.
    pub fn farewell(&self) -> Option<(u64, u64, u64)> {
        (self.fenced.is_none() && !(self.cfg.epoch + 1).is_multiple_of(EPOCH_STEP)).then_some((self.cfg.vol, self.cfg.blocks, self.cfg.epoch + 1))
    }

    fn majority(&self) -> usize {
        self.peers.len() / 2 + 1
    }

    fn keeps_data(&self, node: NodeId) -> bool {
        self.cfg.witness != Some(node)
    }

    fn inside(&self) -> usize {
        self.peers.values().filter(|p| p.is_in()).count()
    }

    /// Replicas with data that may have sealed this epoch.
    fn full(&self) -> impl Iterator<Item = (&NodeId, &Peer)> {
        self.peers.iter().filter(|(n, p)| self.keeps_data(**n) && p.may_be_in())
    }

    fn check_fence(&self) -> Result<()> {
        self.fenced.map_or(Ok(()), |e| Err(Error::Fenced(e)))?;
        self.forgotten.map_or(Ok(()), |n| Err(Error::Forgotten(n)))
    }

    /// Whether what a replica holds proves that another one has forgotten a seal.
    fn proves(&self, inv: &Inventory) -> bool {
        inv.values().any(|(k, _)| k.version & SERVED != 0 && k.epoch > self.sealed.max(self.cfg.forgiven) && k.epoch < self.base || self.unknown(k))
    }

    /// Whether it was written in a use that is not in the history.
    fn unknown(&self, k: &Key) -> bool {
        let mine = k.epoch / EPOCH_STEP == self.base / EPOCH_STEP;
        k.version & KNOWN != 0 && !mine && k.epoch > self.cfg.forgiven && self.history.as_ref().is_some_and(|h| !h.has(k.epoch))
    }

    /// Reads the history, of those that have the version that was decided.
    fn learn(&mut self, inventories: &[(NodeId, Standing, Inventory)]) -> Result<()> {
        self.history = None;
        let Some(key) = self.map.get(&HISTORY).copied() else { return Ok(()) };
        let mut has: Vec<NodeId> = inventories.iter().filter(|(_, _, inv)| inv.get(&HISTORY) == Some(&(key, true))).map(|i| i.0).collect();
        has.sort_by_key(|n| Some(*n) != self.cfg.near);
        for n in has {
            let got = self.round(vec![(n, Request::Read { blocks: vec![HISTORY] })], self.cfg.timeout, |_, _| false)?;
            let Some((_, Response::Blocks(found))) = got.into_iter().next() else { return Err(self.no_quorum()) };
            if let Some(Some(Found { key: k, data: Some(d) })) = found.into_iter().next()
                && k == key
                && let Some(h) = History::from_block(&d)
            {
                self.history = Some(h);
                break;
            }
        }
        Ok(())
    }

    /// Puts this use in the history before the first data is written, so that whoever has something of it can say so.
    fn list(&mut self) -> Result<()> {
        let mut h = self.history.clone().unwrap_or_default();
        h.start = h.start.max(self.cfg.forgiven / EPOCH_STEP);
        if self.history.is_none() {
            h.start = h.start.max(self.sealed / EPOCH_STEP);
        }
        if self.whole() {
            h = History { start: self.base / EPOCH_STEP, uses: BTreeSet::new() };
        } else {
            h.uses.retain(|n| *n > h.start);
            h.add(self.base);
        }
        self.supersede(HISTORY, Some(h.to_block()));
        self.history = Some(h);
        self.confirm(&[HISTORY])?;
        self.tried = true;
        self.check_listed();
        if self.peers.iter().all(|(n, p)| !self.keeps_data(*n) || !p.known() || self.old.contains(n)) {
            // Nobody has it, and it is not something that was lost.
            self.map.remove(&HISTORY);
        }
        Ok(())
    }

    fn check_listed(&mut self) {
        let have = self.peers.iter().filter(|(n, p)| self.keeps_data(**n) && p.is_in() && !self.old.contains(n) && !p.missing.contains_key(&HISTORY)).count();
        // With a witness every one that is up to date has to have it, as any of them and the witness are enough.
        let all = self.cfg.witness.is_some() && have > 0 && self.full().all(|(n, p)| !self.old.contains(n) && !p.missing.contains_key(&HISTORY));
        self.listed |= self.tried && self.is_serving() && (all || have >= self.majority());
    }

    fn no_quorum(&self) -> Error {
        Error::NoQuorum(self.status().explanation)
    }

    fn is_serving(&self) -> bool {
        self.decided && !self.outdated && self.forgotten.is_none() && self.inside() >= self.majority() && self.peers.iter().any(|(n, p)| self.keeps_data(*n) && p.is_in())
    }

    /// Whether a version survives what the volume promises to survive.
    fn settled(&self, block: u64) -> bool {
        if self.cfg.witness.is_some() {
            // Any of these and the witness make a majority, so all of them need to have it.
            return self.is_serving() && self.full().all(|(_, p)| !p.missing.contains_key(&block));
        }
        self.peers.values().filter(|p| p.is_in() && !p.missing.contains_key(&block)).count() >= self.majority()
    }

    // ---- Messages ----

    fn post(&mut self, node: NodeId, req: Request) -> u64 {
        self.next_id += 1;
        let items: Sent = match &req {
            Request::Write { items, .. } => items.iter().map(|i| (i.block, i.key, i.data.is_some())).collect(),
            _ => Sent::new(),
        };
        let p = self.peers.get_mut(&node).expect("node of the volume");
        p.unsure.extend(items.iter().filter(|i| i.2 && self.map.get(&i.0) == Some(&i.1)).map(|i| i.0));
        self.in_flight.insert(self.next_id, (node, items));
        while self.in_flight.len() > MAX_IN_FLIGHT {
            self.in_flight.pop_first();
        }
        self.send(node, self.next_id, req);
        self.next_id
    }

    fn send(&mut self, node: NodeId, id: u64, req: Request) {
        let lease = Lease { vol: self.cfg.vol, epoch: self.cfg.epoch, nonce: self.cfg.nonce };
        self.net.send(node, id, lease, req);
    }

    /// Sends and waits, resending what goes unanswered, until `enough` or the deadline.
    fn round(
        &mut self,
        reqs: Vec<(NodeId, Request)>,
        timeout: Duration,
        enough: impl Fn(&Self, &[(NodeId, Response)]) -> bool,
    ) -> Result<Vec<(NodeId, Response)>> {
        let mut waiting = BTreeMap::new();
        for (node, req) in reqs {
            if self.net.reachable(node) {
                waiting.insert(self.post(node, req.clone()), (node, req));
            } else {
                self.peer(node).trouble = Some("is not connected".into());
            }
        }
        let deadline = self.net.now() + timeout;
        let mut resend = self.net.now() + self.cfg.retry;
        let mut got = Vec::new();
        while !waiting.is_empty() && !enough(self, &got) {
            let now = self.net.now();
            if now >= deadline {
                for (node, _) in waiting.values() {
                    self.peer(*node).trouble = Some("is not responding".into());
                }
                break;
            }
            // One that goes away meanwhile will not answer.
            let gone: Vec<NodeId> = waiting.values().map(|(n, _)| *n).filter(|n| !self.net.reachable(*n)).collect();
            if !gone.is_empty() {
                waiting.retain(|_, (n, _)| !gone.contains(n));
                for n in gone {
                    self.peer(n).trouble = Some("is not connected".into());
                }
                continue;
            }
            if now >= resend {
                for (id, (node, req)) in &waiting {
                    self.send(*node, *id, req.clone());
                }
                resend = now + self.cfg.retry;
            }
            let Some((node, id, resp)) = self.pump(resend.min(deadline) - now)? else { continue };
            if waiting.remove(&id).is_some() {
                got.push((node, resp));
            }
        }
        Ok(got)
    }

    /// Waits for an answer and takes note of it. Drops repeated and foreign ones.
    fn pump(&mut self, timeout: Duration) -> Result<Option<(NodeId, u64, Response)>> {
        let Some((node, id, resp)) = self.net.recv(timeout) else { return Ok(None) };
        if self.in_flight.get(&id).is_none_or(|(n, _)| *n != node) {
            return Ok(None);
        }
        let (_, items) = self.in_flight.remove(&id).expect("just checked");
        self.absorb(node, items, &resp);
        self.check_fence()?;
        let whose = self.peers.iter().find(|(_, p)| p.job.as_ref().is_some_and(|j| j.id == id)).map(|(n, _)| *n);
        if let Some(n) = whose {
            self.go_on(n, &resp);
        }
        Ok(Some((node, id, resp)))
    }

    fn peer(&mut self, node: NodeId) -> &mut Peer {
        self.peers.get_mut(&node).expect("node of the volume")
    }

    fn absorb(&mut self, node: NodeId, items: Sent, resp: &Response) {
        let peer = self.peers.get_mut(&node).expect("node of the volume");
        peer.trouble = match resp {
            Response::NoSpace => Some("is out of space".into()),
            Response::Failed(e) => Some(e.clone()),
            _ => None,
        };
        match resp {
            Response::Fenced { epoch } | Response::Outdated { guard: epoch } => self.fenced = Some((*epoch).max(self.fenced.unwrap_or(0))),
            Response::NotReady => self.expel(node),
            Response::Written => {
                for (block, key, has_data) in items {
                    if self.map.get(&block) != Some(&key) {
                        continue; // There is a different version by now.
                    }
                    let peer = self.peers.get_mut(&node).expect("node of the volume");
                    peer.looked.remove(&block);
                    if has_data {
                        peer.missing.remove(&block);
                        peer.unsure.remove(&block);
                    } else if let Some(told) = peer.missing.get_mut(&block) {
                        *told = true;
                    }
                    if self.pending.contains_key(&block) && self.settled(block) {
                        self.pending.remove(&block);
                    }
                }
            }
            _ => {}
        }
    }

    /// Stops counting on a replica. To come back it goes through the whole process again.
    fn expel(&mut self, node: NodeId) {
        let sealed = self.peers[&node].may_be_in();
        let p = self.peer(node);
        *p = Peer { trouble: p.trouble.take(), rest: p.rest, unsure: std::mem::take(&mut p.unsure), ..Peer::new() };
        self.in_flight.retain(|_, (n, _)| *n != node);
        self.changes += 1;
        // Together with the witness it would be a majority, and it no longer gets the writes.
        self.outdated |= sealed && self.cfg.witness.is_some() && self.keeps_data(node);
    }

    // ---- Takeover ----

    /// Takes control of the volume. Can be retried if it fails for lack of a majority.
    pub fn take(&mut self) -> Result<()> {
        self.check_fence()?;
        let deadline = self.net.now() + self.cfg.timeout;
        self.choose()?;
        self.settle_in(deadline)
    }

    /// The first half of `take`: finds out what there is, and seals nothing yet.
    pub fn choose(&mut self) -> Result<()> {
        self.check_fence()?;
        if !self.decided {
            self.started = self.net.now();
            self.decide()?;
        }
        Ok(())
    }

    /// After `Error::Forgotten`, the use to go `back_to`, and the last one in which anybody at hand has something written.
    pub fn uses(&self) -> (Option<u64>, u64) {
        (self.proof, self.latest)
    }

    /// Chooses again, as if nobody had had the volume after that use. Those that forgot it and then only read, or only looked
    /// at what they had, have nothing to lose, and the one that remembers has. It refuses if anything was written later: what
    /// was confirmed then is always in one of those that are asked. All the volumes of a disk have to do it, or none.
    pub fn back_to(&mut self, last: u64) -> Result<()> {
        (self.back, self.decided) = (Some(last), false);
        self.choose()
    }

    /// Waits until there is a majority again.
    fn settle_in(&mut self, deadline: Duration) -> Result<()> {
        while !self.is_serving() {
            self.check_fence()?;
            let now = self.net.now();
            if now >= deadline {
                return Err(self.no_quorum());
            }
            if self.outdated {
                self.renew(deadline)?;
                continue;
            }
            self.start_jobs(true)?;
            self.pump((self.cfg.retry / 4).min(deadline - now))?;
        }
        Ok(())
    }

    /// Phases 1 and 2: promises from a majority and choice of the starting state.
    fn decide(&mut self) -> Result<()> {
        let need = self.majority();
        let votes = |got: &[(NodeId, Response)]| -> Vec<(NodeId, u64)> {
            got.iter().filter_map(|(n, r)| if let Response::Ok(s) = r { s.healthy.then_some((*n, s.sealed)) } else { None }).collect()
        };
        // The witness knows which epoch is the last one, but not what was written in it.
        let informed = |w: &Self, v: &[(NodeId, u64)]| {
            let last = v.iter().map(|v| v.1).max();
            v.iter().any(|(n, s)| w.keeps_data(*n) && Some(*s) == last)
        };
        let enough = |w: &Self, got: &[(NodeId, Response)]| {
            let v = votes(got);
            v.len() >= need && informed(w, &v) && v.iter().any(|v| v.1 >= w.cfg.seen) && w.cfg.hear.iter().all(|n| got.iter().any(|g| g.0 == *n))
        };
        let prepare = Request::Prepare { blocks: self.cfg.blocks, guard: self.cfg.guard };
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        let got = self.round(nodes.iter().map(|n| (*n, prepare.clone())).collect(), self.cfg.timeout, enough)?;
        let quorum = votes(&got);
        if quorum.len() < need {
            if got.iter().filter(|(_, r)| matches!(r, Response::Ok(_))).count() >= need {
                return Err(Error::NoQuorum("some replicas are suspect and cannot vote until rebuilt".into()));
            }
            return Err(self.no_quorum());
        }
        if !informed(self, &quorum) {
            return Err(Error::NoQuorum("the replicas with the latest data are away; those at hand are out of date".into()));
        }
        if quorum.iter().all(|v| v.1 < self.cfg.seen) {
            // Without having sealed anything. Whoever tries again asks again who is there.
            return Err(Error::NoQuorum("the replica with the latest data has just stopped answering".into()));
        }
        // Inventories are requested once all promises are in: each replica still accepting this
        // epoch proves that all of them held it at the same time.
        let now = self.net.now();
        let mut asked: BTreeMap<NodeId, (Option<Standing>, Inventory, Option<u64>)> = quorum.iter().map(|(n, _)| (*n, (None, Inventory::new(), Some(0)))).collect();
        loop {
            let reqs: Vec<_> = asked.iter().filter_map(|(n, a)| a.2.map(|from| (*n, Request::Inventory { from }))).collect();
            if reqs.is_empty() {
                break;
            }
            let count = reqs.len();
            let got = self.round(reqs, self.cfg.timeout, |_, _| false)?;
            if got.len() < count {
                return Err(self.no_quorum());
            }
            for (node, r) in got {
                let Response::Inventory { standing, blocks, next } = r else { return Err(self.no_quorum()) };
                let a = asked.get_mut(&node).expect("it was asked");
                if !standing.healthy || *a.0.get_or_insert(standing) != standing {
                    return Err(self.no_quorum());
                }
                a.1.extend(blocks.into_iter().map(|(b, k, ok)| (b, (k, ok))));
                a.2 = next;
            }
        }
        let inventories: Vec<_> = asked.into_iter().map(|(n, (s, inv, _))| (n, s.expect("it answered"), inv)).collect();
        let sealed = inventories.iter().map(|(_, s, _)| s.sealed).max().expect("there is a majority");
        self.sealed = sealed;
        // Before sealing anything: afterwards nobody could tell.
        if self.cfg.since.is_some_and(|s| another_had_it(sealed, s, granted_to(self.cfg.epoch))) {
            return Err(Error::Fenced(sealed));
        }
        self.latest = inventories.iter().flat_map(|i| i.2.values()).map(|(k, _)| k.epoch / EPOCH_STEP).max().unwrap_or(0);
        let sealed = match self.back {
            None => sealed,
            Some(last) => {
                // Those that still are where that use left them, and of them, those with data.
                let still: Vec<_> = inventories.iter().filter(|i| i.1.sealed / EPOCH_STEP <= last).map(|i| (i.1.sealed, self.keeps_data(i.0))).collect();
                match still.iter().max() {
                    _ if self.latest > last => return Err(Error::Forgotten(inventories[0].0)),
                    Some((sealed, true)) => *sealed,
                    // The witness alone knows of a use, and not what was written in it.
                    Some(_) if still.iter().any(|s| s.1) => return Err(Error::Forgotten(inventories[0].0)),
                    // The one that remembers has joined the rest already in this volume, as it had nothing here that they did not know.
                    _ => sealed,
                }
            }
        };
        self.map.clear();
        for (_, s, inv) in &inventories {
            // From replicas without that seal, only what that writer or a later one wrote counts;
            // anything older may have been discarded when that epoch was decided.
            for (block, (key, _)) in inv.iter().filter(|(_, (k, _))| s.sealed == sealed || k.epoch >= sealed) {
                let best = self.map.entry(*block).or_insert(*key);
                *best = (*best).max(*key);
            }
        }
        self.learn(&inventories)?;
        if let Some((n, s, _)) = inventories.iter().filter(|i| self.proves(&i.2)).max_by_key(|i| i.1.sealed) {
            self.proof = Some(s.sealed / EPOCH_STEP);
            return Err(Error::Forgotten(*n));
        }
        self.decided = true;
        for (node, standing, inv) in inventories {
            self.compare(node, standing, inv);
            self.peer(node).promised = now;
        }
        Ok(())
    }

    /// Works out what a replica is missing. Anything it holds beyond the decided state is an
    /// unconfirmed write of an earlier epoch: it is covered by rewriting the decided value.
    fn compare(&mut self, node: NodeId, standing: Standing, inv: Inventory) {
        let (mut missing, mut cover) = (BTreeMap::new(), BTreeMap::new());
        if self.keeps_data(node) {
            for (block, (key, ok)) in &inv {
                // What was put aside is not covered but taken, so it has to be there.
                if self.map.get(block).is_none_or(|k| k < key) && (*ok || *block < ASIDE) {
                    cover.insert(*block, *key);
                }
            }
            for (block, key) in &self.map {
                match inv.get(block) {
                    Some((k, true)) if k == key => {}
                    Some((k, false)) if k == key => _ = missing.insert(*block, true),
                    _ => _ = missing.insert(*block, false),
                }
            }
        }
        // Anything sent earlier must not affect this computation.
        self.in_flight.retain(|_, (n, _)| *n != node);
        if inv.contains_key(&HISTORY) {
            self.holds.insert(node);
            self.old.remove(&node);
        } else {
            self.holds.remove(&node);
        }
        if self.old.contains(&node) {
            missing.retain(|b, _| *b < HISTORY);
        }
        let p = self.peer(node);
        (p.looked, p.held) = (BTreeMap::new(), false);
        // What was sent may still be on its way.
        p.unsure.retain(|b| missing.contains_key(b));
        (p.missing, p.cover, p.cursor, p.barren, p.job) = (missing, cover, 0, false, None);
        p.state = State::Joining(standing, false);
        self.changes += 1;
    }

    /// Gives a block a new version. Without data, it is recorded as lost.
    fn supersede(&mut self, block: u64, data: Option<Vec<u8>>) {
        self.version += 1;
        if self.is_serving() {
            self.version |= if self.listed { SERVED | KNOWN } else { SERVED };
        }
        self.map.insert(block, Key { epoch: self.cfg.epoch, version: self.version });
        match data {
            Some(d) => self.pending.insert(block, d),
            None => self.pending.remove(&block),
        };
        self.peers.values_mut().for_each(|p| _ = p.unsure.remove(&block));
        // Of the others, what they are missing is worked out when they say what they hold.
        for (_, p) in self.peers.iter_mut().filter(|(n, p)| p.known() && self.cfg.witness != Some(**n) && !(block >= HISTORY && self.old.contains(n))) {
            p.missing.insert(block, false);
            p.barren = false;
        }
    }

    /// Moves on to the next epoch with the replicas that remain, so that the one given up, which
    /// has not received what comes next, can never pass for up to date.
    fn renew(&mut self, deadline: Duration) -> Result<()> {
        let before = self.cfg.epoch;
        if (before + 1).is_multiple_of(EPOCH_STEP) {
            return Err(Error::NoQuorum("too many interruptions: the disk has to be opened again".into()));
        }
        self.cfg.epoch += 1;
        self.version &= !(SERVED | KNOWN);
        self.marks.iter_mut().for_each(|m| m.1 &= !(SERVED | KNOWN));
        self.in_flight.clear();
        let mut was = BTreeMap::new();
        for (n, p) in &mut self.peers {
            p.job = None;
            match &p.state {
                State::In(s) => _ = was.insert(*n, (*s, true)),
                State::Joining(s, _) => _ = was.insert(*n, (*s, false)),
                State::Listing(..) => p.state = State::Out,
                State::Out => {}
            }
        }
        let now = self.net.now();
        let prepare = Request::Prepare { blocks: self.cfg.blocks, guard: self.cfg.guard };
        let limit = self.patience().min(deadline.saturating_sub(now));
        let got = self.round(was.keys().map(|n| (*n, prepare.clone())).collect(), limit, |_, _| false)?;
        for (n, (old, was_in)) in was {
            let new = got.iter().find_map(|(m, r)| if let Response::Ok(s) = r { (*m == n).then_some(*s) } else { None });
            // Nobody else wrote on it, so what it is missing is still known, unless it lost something. An empty
            // disk in its place would pass for complete: `an_empty_disk_does_not_pass_for_the_one_it_replaces`.
            match new.filter(|s| s.suspicion == old.suspicion && s.healthy == old.healthy && (!was_in || s.sealed == before)) {
                Some(s) => {
                    let p = self.peer(n);
                    (p.state, p.promised) = (State::Joining(s, false), now);
                }
                None => {
                    self.peer(n).state = State::Out;
                    self.expel(n);
                }
            }
        }
        self.changes += 1;
        self.outdated = false;
        Ok(())
    }

    /// How long a replica may take before it is given up.
    fn patience(&self) -> Duration {
        (self.cfg.retry * 5).min(self.cfg.timeout / 2)
    }

    // ---- Reading and writing ----

    fn serving(&mut self, blocks: impl Iterator<Item = u64>) -> Result<()> {
        self.check_fence()?;
        if let Some(b) = { blocks }.find(|b| *b >= self.cfg.blocks && !(ASIDE..ASIDE_END).contains(b)) {
            return Err(Error::Invalid(format!("block {b} is outside the volume")));
        }
        if self.outdated {
            self.settle_in(self.net.now() + self.cfg.timeout)?;
        }
        if self.is_serving() { Ok(()) } else { Err(self.no_quorum()) }
    }

    /// Writes a block. Returns `Ok` only once the data is on disk where it has to be.
    pub fn write(&mut self, block: u64, data: &[u8]) -> Result<()> {
        self.write_many(vec![(block, data.to_vec())])
    }

    /// Writes several different blocks, up to `MAX_ITEMS` with data. An empty one is all zeros.
    /// Each one is confirmed on its own: if it fails, any of them may end up applied.
    pub fn write_many(&mut self, mut blocks: Vec<(u64, Vec<u8>)>) -> Result<()> {
        if blocks.iter().any(|(_, d)| !d.is_empty() && d.len() != BLOCK) {
            return Err(Error::Invalid(format!("a block is {BLOCK} bytes long")));
        }
        self.serving(blocks.iter().map(|b| b.0))?;
        blocks.iter_mut().filter(|(_, d)| is_zero(d)).for_each(|(_, d)| d.clear());
        blocks.retain(|(b, d)| !d.is_empty() || self.map.contains_key(b));
        if blocks.len() > MAX_EMPTY || blocks.iter().filter(|b| !b.1.is_empty()).count() > MAX_ITEMS {
            return Err(Error::Invalid("too many blocks at once".into()));
        }
        if !self.tried && !blocks.is_empty() {
            match self.list() {
                // What only makes room cannot wait for it.
                Err(Error::NoSpace) if blocks.iter().all(|b| b.1.is_empty()) => {}
                r => r?,
            }
        }
        let list: Vec<u64> = blocks.iter().map(|b| b.0).collect();
        blocks.into_iter().for_each(|(b, d)| self.supersede(b, Some(d)));
        self.confirm(&list)
    }

    /// Of a range, the blocks that may not be zeros.
    pub fn written(&self, range: std::ops::Range<u64>) -> Vec<u64> {
        self.map.range(range).map(|(b, _)| *b).collect()
    }

    /// Waits until the last version of these blocks is safe.
    fn confirm(&mut self, blocks: &[u64]) -> Result<()> {
        let start = self.net.now();
        let deadline = start + self.cfg.timeout;
        let mut epoch = None;
        let mut sent: BTreeMap<u64, (NodeId, Request)> = BTreeMap::new();
        let mut next = start;
        loop {
            if self.outdated || !self.is_serving() {
                self.settle_in(deadline).map_err(|e| if matches!(e, Error::NoQuorum(_)) { Error::Unconfirmed } else { e })?;
            }
            let open: Vec<u64> = blocks.iter().copied().filter(|b| self.pending.contains_key(b) && !self.settled(*b)).collect();
            if open.is_empty() {
                blocks.iter().for_each(|b| _ = self.pending.remove(b));
                return Ok(());
            }
            let now = self.net.now();
            if now >= deadline {
                let full = self.peers.values().any(|p| p.trouble.as_deref() == Some("is out of space"));
                return Err(if full { Error::NoSpace } else { Error::Unconfirmed });
            }
            if epoch != Some(self.cfg.epoch) {
                // The first time, or everything again for those that moved on to another epoch.
                epoch = Some(self.cfg.epoch);
                sent.clear();
                next = now + self.cfg.retry;
                let nodes: Vec<NodeId> = self.peers.iter().filter(|(n, p)| p.known() && self.keeps_data(**n)).map(|(n, _)| *n).collect();
                for n in nodes {
                    let p = &self.peers[&n];
                    let items: Vec<Item> = open.iter().filter(|b| p.missing.contains_key(b)).map(|b| Item { block: *b, key: self.map[b], data: self.pending.get(b).cloned() }).collect();
                    let joining = !p.is_in();
                    if !self.net.reachable(n) {
                        self.give_up(n, "is not connected");
                    } else if !items.is_empty() {
                        let req = Request::Write { items, joining };
                        sent.insert(self.post(n, req.clone()), (n, req));
                    }
                }
                continue;
            }
            if now >= next {
                next = now + self.cfg.retry;
                for (id, (n, req)) in &sent {
                    self.send(*n, *id, req.clone());
                }
                let late = now >= start + self.patience();
                let mut silent: Vec<NodeId> = sent.values().map(|(n, _)| *n).filter(|n| late || !self.net.reachable(*n)).collect();
                // Only the last one is kept. If all are slow at once, that is the one here: its process works,
                // and of the others that is not known.
                silent.sort_by_key(|n| (self.net.reachable(*n), Some(*n) == self.cfg.near));
                for n in silent {
                    self.give_up(n, "is not responding");
                }
                continue;
            }
            if let Some((n, id, resp)) = self.pump(next.min(deadline) - now)?
                && sent.remove(&id).is_some()
                && matches!(resp, Response::NoSpace | Response::Failed(_))
            {
                if self.is_old(n, blocks, &resp) {
                    continue;
                }
                let alone = self.full().all(|(m, p)| *m == n || p.trouble.is_some());
                if alone && resp == Response::NoSpace {
                    return Err(Error::NoSpace);
                }
                let why = self.peers[&n].trouble.clone().unwrap_or_default();
                self.give_up(n, &why);
            }
            if sent.is_empty() && !self.outdated && blocks.iter().any(|b| self.pending.contains_key(b) && !self.settled(*b)) {
                // Everybody answered and it is not enough. Somebody may be on the way back.
                self.start_jobs(true)?;
                self.pump((self.cfg.retry / 4).min(deadline.saturating_sub(self.net.now())))?;
                if self.net.now() >= next {
                    epoch = None;
                }
            }
        }
    }

    /// A replica of an earlier version refuses the block of the history, which it does not know, and nothing else happens
    /// to it. It goes on without it.
    fn is_old(&mut self, node: NodeId, blocks: &[u64], resp: &Response) -> bool {
        if blocks.is_empty() || blocks.iter().any(|b| *b < HISTORY) || *resp != Response::Failed(REFUSED.into()) {
            return false;
        }
        if self.holds.contains(&node) {
            self.peer(node).trouble = Some("was put back to an earlier version, and its copy is completed when it is updated again".into());
            return false;
        }
        self.old.insert(node);
        let p = self.peer(node);
        p.missing.retain(|b, _| *b < HISTORY);
        p.trouble = None;
        self.changes += 1;
        true
    }

    /// Whether `asides` has to be asked to know how many there are, and can be.
    pub fn unread(&self) -> bool {
        !self.recalled && self.is_serving() && self.aside().next().is_some()
    }

    /// The version with which it was put aside.
    pub fn kept_at(&self, place: u64) -> Option<Key> {
        self.map.get(&place).copied()
    }

    /// What was put aside, by its place. Nothing instead of what it was, if it can no longer be read.
    pub fn asides(&mut self) -> Result<Vec<(u64, Option<Aside>)>> {
        self.serving(std::iter::empty())?;
        let mut out = Vec::new();
        for place in self.aside().collect::<Vec<_>>() {
            match self.read_many(&[place]) {
                Ok(d) if d[0].is_empty() => _ = self.gone.insert(place),
                Ok(d) => out.push((place, Aside::from_block(&d[0]))),
                Err(Error::Unreadable(_)) => out.push((place, None)),
                Err(e) => return Err(e),
            }
        }
        self.recalled = true;
        Ok(out)
    }

    /// One of them, with its data, which is as it was or is not given.
    pub fn put_aside(&mut self, place: u64) -> Result<(Aside, Vec<u8>)> {
        let note = self.read_many(&[place])?.pop().and_then(|d| Aside::from_block(&d)).ok_or(Error::Unreadable(place))?;
        let data = self.read_many(&[place + 1])?.pop().expect("one answer");
        if *blake3::hash(&data).as_bytes() != note.hash {
            return Err(Error::Unreadable(place));
        }
        Ok((note, data))
    }

    /// Only when a person says so.
    pub fn discard(&mut self, places: &[u64]) -> Result<()> {
        let there: BTreeSet<u64> = self.aside().collect();
        if !places.iter().all(|p| there.contains(p)) {
            return Err(Error::Invalid("there is nothing put aside there".into()));
        }
        // What it was goes last, so that half of it can be discarded again.
        self.write_many(places.iter().map(|p| (p + 1, Vec::new())).collect())?;
        self.write_many(places.iter().map(|p| (*p, Vec::new())).collect())?;
        self.gone.extend(places);
        Ok(())
    }

    /// Notes that a replica does not do its part. With a witness, the others go on without it,
    /// unless it is the only one with the data.
    fn give_up(&mut self, node: NodeId, why: &str) {
        (self.peer(node).trouble, self.peer(node).silent) = (Some(why.into()), self.net.now());
        if self.cfg.witness.is_some() && self.keeps_data(node) && self.peers[&node].may_be_in() && self.full().any(|(n, p)| *n != node && p.trouble.is_none()) {
            self.peer(node).rest = self.net.now() + self.cfg.retry * 4;
            self.expel(node);
        }
    }

    /// Reads a block. Never-written ones are zeros.
    pub fn read(&mut self, block: u64) -> Result<Vec<u8>> {
        let mut d = self.read_many(&[block])?.pop().expect("one answer");
        d.resize(BLOCK, 0);
        Ok(d)
    }

    /// Reads up to `MAX_ITEMS` blocks. An empty answer is all zeros.
    pub fn read_many(&mut self, blocks: &[u64]) -> Result<Vec<Vec<u8>>> {
        if blocks.len() > MAX_ITEMS {
            return Err(Error::Invalid("too many blocks at once".into()));
        }
        self.serving(blocks.iter().copied())?;
        let mut have: BTreeMap<u64, Vec<u8>> = blocks.iter().filter_map(|b| Some((*b, self.pending.get(b)?.clone()))).collect();
        if !have.is_empty() {
            // Once it has been read it cannot go away.
            self.confirm(&have.keys().copied().collect::<Vec<_>>())?;
        }
        have.extend(blocks.iter().filter(|b| !self.map.contains_key(b)).map(|b| (*b, Vec::new())));
        let start = self.net.now();
        let deadline = start + self.cfg.timeout;
        let epoch = self.cfg.epoch;
        // Even if we know the answer, there may already be a newer writer.
        let mut beats: BTreeMap<u64, NodeId> = BTreeMap::new();
        let mut asked: BTreeSet<NodeId> = self.peers.iter().filter(|(_, p)| p.is_in()).map(|(n, _)| *n).collect();
        for &n in &asked {
            if self.net.reachable(n) {
                beats.insert(self.post(n, Request::Beat), n);
            }
        }
        let mut with_us = BTreeSet::new();
        let mut reads: BTreeMap<u64, (NodeId, Vec<u64>, Duration, Key)> = BTreeMap::new();
        let mut resend = start + self.cfg.retry;
        loop {
            let now = self.net.now();
            let on_the_way: BTreeSet<u64> = reads.values().flat_map(|r| r.1.iter().copied()).collect();
            let mut by_node: BTreeMap<NodeId, Vec<u64>> = BTreeMap::new();
            if blocks.iter().any(|b| !have.contains_key(b) && self.pending.contains_key(b)) {
                // A repair has just given it a new version, with the same contents.
                return self.read_many(blocks);
            }
            let mut nobody = false;
            for b in blocks.iter().filter(|b| !have.contains_key(b) && !on_the_way.contains(b)) {
                match self.pick(*b, None) {
                    Some(from) => by_node.entry(from).or_default().push(*b),
                    None if self.peers.iter().all(|(n, p)| !self.keeps_data(*n) || p.known()) => return Err(Error::Unreadable(*b)),
                    None => nobody = true,
                }
            }
            if nobody {
                // Somebody who has not said yet what it holds may have it.
                self.start_jobs(true)?;
            } else if now >= start + self.cfg.retry && asked.len() < self.peers.len() {
                // One of those asked may never answer, and another one that was not in yet will do.
                self.start_jobs(false)?;
                let new: Vec<NodeId> = self.peers.iter().filter(|(n, p)| p.is_in() && !asked.contains(n)).map(|(n, _)| *n).collect();
                for n in new {
                    asked.insert(n);
                    beats.insert(self.post(n, Request::Beat), n);
                }
            }
            for (n, list) in by_node {
                let id = self.post(n, Request::Read { blocks: list.clone() });
                reads.insert(id, (n, list, now, self.latest()));
            }
            let all_full = self.cfg.witness.is_some() && self.full().all(|(n, _)| with_us.contains(n));
            if self.is_serving() && (all_full || with_us.len() >= self.majority()) && blocks.iter().all(|b| have.contains_key(b)) {
                // The same one may have been asked for twice.
                let once = have.len() == blocks.len();
                return Ok(blocks.iter().map(|b| if once { have.remove(b).expect("it is there") } else { have[b].clone() }).collect());
            }
            if now >= deadline || !self.is_serving() || self.cfg.epoch != epoch {
                return Err(self.no_quorum());
            }
            if now >= resend {
                resend = now + self.cfg.retry;
                for (id, n) in &beats {
                    self.send(*n, *id, Request::Beat);
                }
                let patience = self.cfg.retry * 2;
                let late: Vec<u64> = reads.iter().filter(|(_, r)| now >= r.2 + patience || !self.net.reachable(r.0)).map(|(id, _)| *id).collect();
                for id in late {
                    let (n, ..) = reads.remove(&id).expect("it is there");
                    (self.peer(n).trouble, self.peer(n).silent) = (Some("is not responding".into()), now);
                }
                for (id, (n, list, ..)) in &reads {
                    self.send(*n, *id, Request::Read { blocks: list.clone() });
                }
                continue;
            }
            let limit = if nobody { self.cfg.retry / 4 } else { deadline };
            let Some((n, id, resp)) = self.pump((resend.min(deadline) - now).min(limit))? else { continue };
            if beats.remove(&id).is_some() {
                match resp {
                    Response::Ok(s) if s.healthy && s.sealed == epoch => _ = with_us.insert(n),
                    Response::Ok(_) => self.expel(n),
                    _ => {}
                }
            } else if let Some((_, list, _, asked)) = reads.remove(&id)
                && let Response::Blocks(found) = resp
            {
                for (b, d) in self.accept(n, &list, found, asked) {
                    have.insert(b, d);
                }
            }
        }
    }

    /// Of what a replica answered to a read, what is the latest. The rest, it is missing, unless it was written after
    /// asking: the answer may be from before, and arrive after the replica has confirmed it.
    fn accept(&mut self, node: NodeId, blocks: &[u64], found: Vec<Option<Found>>, asked: Key) -> Vec<(u64, Vec<u8>)> {
        let mut out = Vec::new();
        for (b, f) in blocks.iter().zip(found.into_iter().chain(std::iter::repeat_with(|| None))) {
            let latest = self.map.get(b).copied();
            match f {
                Some(Found { key, data: Some(d) }) if Some(key) == latest && (d.is_empty() || d.len() == BLOCK) => out.push((*b, d)),
                _ if latest > Some(asked) => {}
                f => {
                    let told = f.is_some_and(|f| Some(f.key) == latest);
                    let p = self.peer(node);
                    p.unsure.remove(b);
                    if p.known() {
                        p.missing.entry(*b).and_modify(|t| *t |= told).or_insert(told);
                    }
                }
            }
        }
        out
    }

    /// Who to ask for the latest version of a block. If nobody is known to hold it, whoever was sent it and did not
    /// answer, also `except` itself: a block is not given up as lost while one that may hold it has not been asked.
    fn pick(&self, block: u64, except: Option<NodeId>) -> Option<NodeId> {
        let has = |(n, p): &(&NodeId, &Peer)| {
            let holds = if p.missing.contains_key(&block) { p.unsure.contains(&block) } else { Some(**n) != except };
            holds && self.keeps_data(**n) && p.known() && !p.cover.contains_key(&block) && !(block >= HISTORY && self.old.contains(n))
        };
        // Of those that do not answer, whoever was not asked last: only one of them may come back.
        let order = |(n, p): &(&NodeId, &Peer)| (!self.net.reachable(**n), p.trouble.is_some().then_some(p.silent), p.missing.contains_key(&block), Some(**n) != self.cfg.near, !p.is_in());
        self.peers.iter().filter(has).min_by_key(order).map(|(n, _)| *n)
    }

    // ---- Maintenance ----

    /// Goes on with whatever there is to repair or check, without waiting for anybody. Has to be
    /// called often. Returns whether there is something under way.
    pub fn tick(&mut self) -> Result<bool> {
        if self.forgotten.is_some() && self.fenced.is_none() && self.net.now() >= self.started {
            // Only to know whether another writer has taken the volume.
            self.started = self.net.now() + self.cfg.beat;
            for n in self.peers.keys().copied().collect::<Vec<_>>() {
                if self.net.reachable(n) {
                    self.post(n, Request::Beat);
                }
            }
        }
        while self.pump(Duration::ZERO)?.is_some() {}
        self.check_fence()?;
        if !self.decided {
            return Err(self.no_quorum());
        }
        if self.outdated {
            self.settle_in(self.net.now() + self.cfg.timeout)?;
        }
        self.start_jobs(false)
    }

    /// The same, waiting for the answers.
    pub fn maintain(&mut self) -> Result<Step> {
        let before = self.changes;
        self.tick()?;
        let deadline = self.net.now() + self.cfg.retry * 2;
        while self.peers.values().any(|p| p.job.is_some()) && self.net.now() < deadline {
            self.pump(deadline - self.net.now())?;
        }
        if self.changes != before {
            return Ok(Step::Progress);
        }
        if let Err(wait) = self.cfg.repair.ready(self.net.now()) {
            return Ok(Step::Wait(wait));
        }
        Ok(if self.whole() && self.pending.is_empty() { Step::Idle } else { Step::Wait(self.cfg.retry) })
    }

    /// Any version given until now is not later than this one.
    fn latest(&self) -> Key {
        Key { epoch: self.cfg.epoch, version: self.version }
    }

    fn start(&mut self, node: NodeId, from: NodeId, work: Work, req: Request) {
        let now = self.net.now();
        let id = self.post(from, req.clone());
        self.peer(node).job = Some(Job { id, work, from, req, asked: self.latest(), sent: now, resend: now + self.cfg.retry });
    }

    /// Gives something to do to each replica that has nothing. `urgent`: without a limit of speed.
    fn start_jobs(&mut self, urgent: bool) -> Result<bool> {
        let now = self.net.now();
        if now >= self.marks[1].0 + self.cfg.retry * 4 {
            self.marks = [self.marks[1], (now, self.version)];
        }
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        for &n in &nodes {
            if let Some(j) = &self.peers[&n].job {
                let from = j.from;
                if now >= j.sent + self.patience() || !self.net.reachable(from) {
                    self.peer(n).job = None;
                    self.peer(n).rest = now + self.cfg.retry * 2;
                    self.give_up(from, "is not responding");
                } else if now >= j.resend {
                    let (id, req) = (j.id, j.req.clone());
                    self.send(from, id, req);
                    self.peer(n).job.as_mut().expect("just seen").resend = now + self.cfg.retry;
                }
            }
        }
        for &n in &nodes {
            if self.outdated {
                return Ok(true);
            }
            if self.peers[&n].job.is_some() {
                continue;
            }
            if !self.net.reachable(n) {
                if self.old.remove(&n) {
                    // It may come back updated: with the next write it is asked again.
                    self.tried = false;
                }
                self.give_up(n, "is not connected");
                continue;
            }
            if self.peers[&n].rest > now {
                continue;
            }
            match &self.peers[&n].state {
                State::Out => self.start(n, n, Work::Prepare, Request::Prepare { blocks: self.cfg.blocks, guard: self.cfg.guard }),
                State::Listing(_, _, from) => {
                    let from = *from;
                    self.start(n, n, Work::List, Request::Inventory { from });
                }
                State::Joining(..) | State::In(_) => {
                    if !self.peers[&n].cover.is_empty() {
                        self.cover(n);
                    } else if !self.peers[&n].missing.is_empty() && (urgent || self.cfg.repair.ready(now).is_ok()) && self.fill(n) {
                        // It has something to do, or there is more to look at.
                    } else if let State::Joining(s, _) = self.peers[&n].state {
                        self.seal(n, s, now);
                    } else if self.peers[&n].due <= now {
                        self.start(n, n, Work::Beat, Request::Beat);
                    }
                }
            }
        }
        Ok(self.peers.values().any(|p| p.job.is_some()))
    }

    /// Covers what a replica holds beyond what was decided.
    fn cover(&mut self, node: NodeId) {
        let (mut fetch, mut from) = (Vec::new(), None);
        for (b, key) in self.peers[&node].cover.clone() {
            if self.map.get(&b).is_some_and(|k| *k > key) {
                self.peer(node).cover.remove(&b);
            } else if b >= ASIDE {
                // Somebody put it aside, or discarded it, and those at hand did not know. It is as good as theirs.
                self.map.insert(b, key);
                self.pending.remove(&b);
                self.peer(node).cover.remove(&b);
                self.recalled = false;
                let old = &self.old;
                for (_, p) in self.peers.iter_mut().filter(|(n, p)| **n != node && p.known() && self.cfg.witness != Some(**n) && !old.contains(n)) {
                    p.missing.insert(b, false);
                    p.barren = false;
                }
            } else if !self.map.contains_key(&b) {
                self.supersede(b, Some(Vec::new()));
                self.peer(node).cover.remove(&b);
            } else if let Some(source) = self.pick(b, Some(node)) {
                if fetch.len() < SYNC_BATCH && *from.get_or_insert(source) == source {
                    fetch.push(b);
                }
            } else if self.peers.iter().all(|(n, p)| !self.keeps_data(*n) || (p.known() && p.trouble.is_none())) {
                self.supersede(b, None);
                self.peer(node).cover.remove(&b);
            }
            // If not, somebody away may have it.
        }
        match from {
            Some(from) => self.start(node, from, Work::Cover, Request::Read { blocks: fetch }),
            None => self.changes += 1,
        }
    }

    /// Sends a replica some of what it is missing. False if there is nothing to send.
    fn fill(&mut self, node: NodeId) -> bool {
        let p = &self.peers[&node];
        let mut ready: Vec<(u64, Option<Vec<u8>>)> = Vec::new();
        let (mut fetch, mut from): (Vec<u64>, _) = (Vec::new(), None);
        // With a witness, a replica does not get to be up to date by giving up on data that
        // somebody away may have.
        let everybody = self.peers.iter().all(|(n, p)| !self.keeps_data(*n) || p.known());
        let joining = !p.is_in();
        let (mut seen, mut next, mut again) = (0, 0, false);
        let (mut look, mut held) = (Vec::new(), false);
        for (b, told) in p.missing.range(p.cursor..).take(SYNC_LOOK) {
            seen += 1;
            next = b + 1;
            if !joining && self.is_recent(*b) {
                continue;
            }
            // Not with the data of the disk, as one of an earlier version refuses it and all that goes with it.
            if *b >= HISTORY && ready.iter().map(|r| r.0).chain(fetch.iter().copied()).any(|b| b < HISTORY) {
                break;
            }
            if let Some(d) = self.pending.get(b) {
                ready.push((*b, Some(d.clone())));
            } else if let Some(source) = self.pick(*b, Some(node)) {
                if *from.get_or_insert(source) == source {
                    fetch.push(*b);
                }
            } else if *b == HISTORY && everybody {
                again = true;
            } else if !told && (self.cfg.witness.is_none() || everybody) {
                // The last data that there is of a block is not written over before it is kept elsewhere.
                match p.looked.get(b) {
                    _ if *b >= HISTORY => ready.push((*b, None)),
                    Some(None) => ready.push((*b, None)),
                    Some(Some(place)) if self.kept(*place, node) => ready.push((*b, None)),
                    Some(Some(place)) if self.map.contains_key(place) || !self.can_keep(node) => held = true,
                    _ if look.len() < SYNC_BATCH => look.push(*b),
                    _ => {}
                }
            }
            if ready.iter().filter(|r| r.1.is_some()).count() >= SYNC_BATCH || fetch.len() >= SYNC_BATCH {
                break;
            }
        }
        if again {
            // Nobody can read it any more. It is known by heart, or it begins here.
            let h = self.history.clone().unwrap_or(History { start: self.base / EPOCH_STEP, uses: BTreeSet::new() });
            self.supersede(HISTORY, Some(h.to_block()));
            self.changes += 1;
            return true;
        }
        let more = seen == SYNC_LOOK;
        if !ready.is_empty() {
            let items = ready.into_iter().map(|(b, data)| Item { block: b, key: self.map[&b], data }).collect();
            self.start(node, node, Work::Fill, Request::Write { items, joining });
        } else if let Some(from) = from {
            self.start(node, from, Work::Fetch, Request::Read { blocks: fetch });
        } else if !look.is_empty() {
            self.start(node, node, Work::Look, Request::Read { blocks: look });
        } else {
            // Nobody has them now. Later somebody may.
            let p = self.peer(node);
            p.barren = !held && (p.barren || p.cursor == 0);
            p.held = held || p.held && p.cursor != 0;
            p.cursor = if more { next } else { 0 };
            return more || !p.barren && !p.held;
        }
        self.peer(node).barren = false;
        true
    }

    /// Whether what was put aside is already in the one that held it and in another one.
    fn kept(&self, place: u64, node: NodeId) -> bool {
        let has = |n: &NodeId, p: &Peer| self.keeps_data(*n) && p.known() && !self.old.contains(n) && !p.missing.contains_key(&place) && !p.missing.contains_key(&(place + 1));
        self.map.contains_key(&place) && self.map.contains_key(&(place + 1)) && has(&node, &self.peers[&node]) && self.peers.iter().any(|(n, p)| *n != node && has(n, p))
    }

    fn can_keep(&self, node: NodeId) -> bool {
        let could = |n: &NodeId, p: &Peer| self.keeps_data(*n) && p.known() && !self.old.contains(n);
        could(&node, &self.peers[&node]) && self.peers.iter().any(|(n, p)| *n != node && could(n, p)) && self.aside().count() < MAX_ASIDE
    }

    /// What is put aside, by its place.
    fn aside(&self) -> impl Iterator<Item = u64> {
        self.map.range(ASIDE..).map(|(b, _)| *b).filter(|b| (b - ASIDE).is_multiple_of(2) && !self.gone.contains(b))
    }

    /// What a replica has of the blocks that it was going to be told are lost.
    fn look(&mut self, node: NodeId, blocks: &[u64], found: Vec<Option<Found>>, asked: Key) {
        for (b, f) in blocks.iter().zip(found.into_iter().chain(std::iter::repeat_with(|| None))) {
            let latest = self.map.get(b).copied();
            if latest > Some(asked) || !self.peers[&node].known() {
                continue;
            }
            let place = match f {
                Some(Found { key, data: Some(_) }) if Some(key) == latest => {
                    // It was there after all.
                    self.peer(node).missing.remove(b);
                    continue;
                }
                Some(Found { key, data: Some(d) }) => {
                    let place = Aside::place(*b, key);
                    if !self.map.contains_key(&place) && self.can_keep(node) {
                        let note = Aside { block: *b, key, node, hash: *blake3::hash(&d).as_bytes() };
                        self.supersede(place + 1, Some(d));
                        self.supersede(place, Some(note.to_block()));
                    }
                    Some(place)
                }
                _ => None,
            };
            self.peer(node).looked.insert(*b, place);
        }
    }

    fn seal(&mut self, node: NodeId, s: Standing, now: Duration) {
        // Sealing means having everything, except what nobody has.
        if !self.peers[&node].missing.is_empty() && !self.peers[&node].barren {
            return;
        }
        if self.cfg.witness.is_some() {
            if !self.peers[&node].missing.is_empty() && !self.peers.iter().all(|(n, p)| !self.keeps_data(*n) || p.known()) {
                return;
            }
            // The witness goes last: until then nothing is confirmed in this epoch, and those left
            // behind can still take over without us. If another one is about to be ready, it waits.
            let ready = self.peers.iter().filter(|(n, p)| self.keeps_data(**n) && p.is_in()).count();
            let coming = self.peers.iter().any(|(n, p)| self.keeps_data(*n) && !p.is_in() && p.trouble.is_none() && p.missing.len() < SYNC_LOOK);
            if !self.keeps_data(node) && (ready + 1 < self.majority() || (coming && now < self.started + self.cfg.retry * 4)) {
                return;
            }
        }
        if !s.healthy {
            // It may have forgotten a promise to another writer. A majority of the others still
            // being with us, asked after its promise, rules that out.
            let promised = self.peers[&node].promised;
            let fresh = self.peers.values().filter(|p| p.is_in() && p.beat > promised).count();
            if fresh < self.majority() {
                self.peers.values_mut().filter(|p| p.is_in() && p.beat <= promised).for_each(|p| p.due = now);
                return;
            }
        }
        self.peer(node).state = State::Joining(s, true);
        self.start(node, node, Work::Seal, Request::Seal { suspicion: s.suspicion });
    }

    /// An answer that the repair of a replica was waiting for.
    fn go_on(&mut self, node: NodeId, resp: &Response) {
        let now = self.net.now();
        let job = self.peer(node).job.take().expect("it was just found");
        if let (Work::Fill, Request::Write { items, .. }) = (job.work, &job.req)
            && self.is_old(node, &items.iter().map(|i| i.block).collect::<Vec<_>>(), resp)
        {
            return;
        }
        if let Response::NoSpace | Response::Failed(_) = resp {
            self.peer(node).rest = now + self.cfg.retry * 4;
            let why = self.peers[&job.from].trouble.clone().unwrap_or_default();
            return self.give_up(job.from, &why);
        }
        match (job.work, resp) {
            (Work::Prepare, Response::Ok(s)) => {
                let p = self.peer(node);
                (p.state, p.promised) = (State::Listing(*s, Inventory::new(), 0), now);
                self.changes += 1;
            }
            (Work::List, Response::Inventory { standing, blocks, next }) => {
                let State::Listing(s, inv, from) = &mut self.peer(node).state else { return };
                if s != standing {
                    return self.expel(node);
                }
                inv.extend(blocks.iter().map(|(b, k, ok)| (*b, (*k, *ok))));
                match next {
                    Some(n) => *from = *n,
                    None => {
                        let inv = std::mem::take(inv);
                        if self.proves(&inv) {
                            // Nothing of it is touched, nor used.
                            self.forgotten = Some(node);
                            self.peer(node).state = State::Out;
                        } else {
                            self.compare(node, *standing, inv);
                        }
                    }
                }
                self.changes += 1;
            }
            (Work::Fetch | Work::Cover, Response::Blocks(found)) => {
                let Request::Read { blocks } = &job.req else { return };
                let got = self.accept(job.from, blocks, found.clone(), job.asked);
                self.cfg.repair.spend((got.len() * BLOCK) as u64);
                self.changes += 1;
                if matches!(job.work, Work::Cover) {
                    got.into_iter().for_each(|(b, d)| self.supersede(b, Some(d)));
                } else if self.peers[&node].known() {
                    let items: Vec<Item> = got.into_iter().map(|(block, d)| Item { block, key: self.map[&block], data: Some(d) }).collect();
                    let joining = !self.peers[&node].is_in();
                    if !items.is_empty() {
                        self.start(node, node, Work::Fill, Request::Write { items, joining });
                    }
                }
            }
            (Work::Look, Response::Blocks(found)) => {
                let Request::Read { blocks } = &job.req else { return };
                self.look(node, blocks, found.clone(), job.asked);
                self.changes += 1;
            }
            (Work::Fill, Response::Written) => {
                self.changes += 1;
                self.check_listed();
            }
            (Work::Seal, Response::Ok(s)) if s.healthy && s.sealed == self.cfg.epoch => {
                self.peer(node).state = State::In(*s);
                self.changes += 1;
                let done: Vec<u64> = self.pending.keys().copied().filter(|b| self.settled(*b)).collect();
                done.iter().for_each(|b| _ = self.pending.remove(b));
            }
            (Work::Beat, Response::Ok(s)) if s.healthy && s.sealed == self.cfg.epoch => {
                let beat = self.cfg.beat;
                let p = self.peer(node);
                (p.beat, p.due) = (job.sent, now + beat);
                if self.cfg.scrub > 0 && self.keeps_data(node) && self.cfg.repair.ready(now).is_ok() {
                    self.start(node, node, Work::Scrub, Request::Scrub { bytes: self.cfg.scrub });
                }
            }
            (Work::Seal | Work::Beat, Response::Ok(_)) => self.expel(node),
            (Work::Scrub, Response::Scrubbed { read, lost }) => {
                self.cfg.repair.spend(*read);
                for b in lost.iter().filter(|b| self.map.get(b).is_some_and(|k| *k <= job.asked)).copied().collect::<Vec<_>>() {
                    if let std::collections::btree_map::Entry::Vacant(e) = self.peer(node).missing.entry(b) {
                        e.insert(false);
                        self.changes += 1;
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether a block was written so recently that the answers may still be on their way.
    fn is_recent(&self, block: u64) -> bool {
        self.map.get(&block).is_some_and(|k| k.epoch == self.cfg.epoch && k.version > self.marks[0].1)
    }

    /// What a replica is missing, apart from that.
    fn behind(&self, p: &Peer) -> usize {
        // If there are so many it does not matter.
        if p.missing.len() > MAX_EMPTY { p.missing.len() } else { p.missing.keys().filter(|b| !p.is_in() || !self.is_recent(**b)).count() }
    }

    /// Whether every replica has everything.
    pub fn whole(&self) -> bool {
        self.fenced.is_none() && self.decided && !self.outdated && self.peers.values().all(|p| p.is_in() && p.missing.is_empty() && p.trouble.is_none())
    }

    /// Blocks that no replica at hand has.
    fn holes(&self) -> usize {
        let least = self.peers.iter().filter(|(n, p)| self.keeps_data(**n) && p.known()).min_by_key(|(_, p)| p.missing.len());
        least.map_or(0, |(_, p)| p.missing.keys().filter(|b| **b < HISTORY && !self.pending.contains_key(b) && self.pick(**b, None).is_none()).count())
    }

    /// State of the volume as of the last contact with each replica.
    pub fn status(&self) -> Status {
        let (total, need) = (self.peers.len(), self.majority());
        let (mut ok, mut complete, mut whole) = (0, 0, 0);
        let mut details = Vec::new();
        let mut replicas = BTreeMap::new();
        for (node, p) in &self.peers {
            let name = if self.keeps_data(*node) { "replica" } else { "witness" };
            let held = p.held && !p.missing.is_empty() && !self.can_keep(*node);
            let trouble = p.trouble.clone().or_else(|| held.then(|| "has the last data of blocks that were lost, and it cannot be put aside: that takes another copy at hand, and that not too much is put aside already".into()));
            replicas.insert(*node, Standby { current: p.is_in() && p.trouble.is_none(), missing: p.known().then(|| self.behind(p)), trouble: trouble.clone() });
            if let Some(t) = &trouble {
                details.push(format!("{name} {node} {}", if t.starts_with("is ") || t.starts_with("has ") || t.starts_with("was ") { t.clone() } else { format!("reports: {t}") }));
            }
            // One that only holds what cannot be put aside may be serving as well as any other.
            if p.trouble.is_some() {
                continue;
            }
            match p.state {
                State::In(_) => {
                    ok += 1;
                    if self.behind(p) == 0 {
                        complete += 1;
                        whole += self.keeps_data(*node) as usize;
                    } else {
                        details.push(format!("{name} {node} is missing {} blocks", self.behind(p)));
                    }
                }
                State::Joining(..) => details.push(format!("{name} {node} is being rebuilt ({} blocks to go)", p.missing.len())),
                State::Listing(..) => details.push(format!("{name} {node} is saying what it has")),
                State::Out => details.push(format!("{name} {node} has not joined yet")),
            }
        }
        let holes = self.holes();
        if holes > 0 {
            details.push(format!("no replica at hand has the data of {holes} blocks"));
        }
        let aside = self.aside().count();
        let aside = (self.recalled || aside == 0).then_some(aside);
        let spare = usize::saturating_sub(complete, need).min(usize::saturating_sub(whole, 1));
        let why = details.join("; ");
        let (health, explanation) = if let Some(e) = self.fenced {
            (Health::NoQuorum, format!("No quorum for this writer: another one took the volume with epoch {e}."))
        } else if let Some(n) = self.forgotten {
            (Health::NoQuorum, format!("Stopped: {}. Nothing of what it holds has been touched.", Error::Forgotten(n)))
        } else if ok < need {
            (Health::NoQuorum, format!("No quorum: {ok} of {total} replicas available and {need} are needed. Reads and writes are refused so no data is lost. Reason: {why}."))
        } else if why.is_empty() {
            (Health::Healthy, format!("Healthy: all {total} replicas are up to date."))
        } else {
            (Health::Degraded, format!("Degraded: running on {ok} of {total} replicas and can safely lose {spare} more. Reason: {why}."))
        };
        Status { health, explanation, spare, holes, aside, replicas, forgotten: self.forgotten, old: self.old.clone(), wrote: self.version & !(SERVED | KNOWN) != 0 }
    }
}

/// Compares by words, which is much faster than by bytes.
fn is_zero(d: &[u8]) -> bool {
    d.chunks(64).all(|c| c.iter().fold(0, |a, b| a | b) == 0)
}

/// Bandwidth limiter: allows an overrun and makes up for it by waiting afterwards.
#[derive(Debug)]
pub struct Throttle(Mutex<Bucket>);

#[derive(Debug)]
struct Bucket {
    rate: u64,
    tokens: f64,
    last: Duration,
}

impl Throttle {
    /// In bytes per second.
    pub fn new(rate: u64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Bucket { rate: rate.max(1), tokens: 0.0, last: Duration::ZERO })))
    }

    pub fn set(&self, rate: u64) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).rate = rate.max(1);
    }

    fn ready(&self, now: Duration) -> std::result::Result<(), Duration> {
        let mut b = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let rate = b.rate as f64;
        // Unused allowance does not build up beyond a quarter of a second.
        b.tokens = (b.tokens + (now.saturating_sub(b.last)).as_secs_f64() * rate).min(rate / 4.0);
        b.last = b.last.max(now);
        if b.tokens >= 0.0 { Ok(()) } else { Err(Duration::from_secs_f64((-b.tokens / rate).min(60.0)).max(Duration::from_millis(1))) }
    }

    fn spend(&self, bytes: u64) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).tokens -= bytes as f64;
    }
}
