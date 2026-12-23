//! The single writer of a volume. Protocol and invariants R1 to R4 are in the README.

use crate::proto::{Item, Lease, NodeId, Request, Response, Standing, Transport};
use crate::replica::MAX_ITEMS;
use crate::{BLOCK, Key};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

/// Unanswered requests to remember, in case the answer arrives late.
const MAX_IN_FLIGHT: usize = 4096;
/// Blocks per repair step.
const SYNC_BATCH: usize = 16;
const _: () = assert!(SYNC_BATCH <= MAX_ITEMS);

#[derive(Clone, Debug)]
pub struct Config {
    pub vol: u64,
    /// Size in blocks. Fixed when the volume is created.
    pub blocks: u64,
    /// Granted by another module; it grows and is never reused.
    pub epoch: u64,
    /// Random on every start (`oxhive_store::random`).
    pub nonce: u64,
    pub nodes: BTreeSet<NodeId>,
    /// Deadline of each operation.
    pub timeout: Duration,
    /// Time without an answer before a request is resent.
    pub retry: Duration,
    /// Repair and scrub limit, in bytes per second.
    pub repair_rate: u64,
    /// Bytes each replica scrubs per step; 0 disables it.
    pub scrub: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Another writer holds a higher epoch. This one is of no further use.
    Fenced(u64),
    /// There is no majority. Nothing was done.
    NoQuorum(String),
    /// The write reached some replica but not a majority: it may end up applied or not.
    Unconfirmed,
    /// No reachable replica holds the latest version intact.
    Unreadable(u64),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Fenced(e) => write!(f, "another writer has taken the volume (epoch {e})"),
            Self::NoQuorum(e) => write!(f, "no majority of replicas: {e}"),
            Self::Unconfirmed => write!(f, "write not confirmed: it may end up applied or not"),
            Self::Unreadable(b) => write!(f, "no reachable replica has valid data for block {b}"),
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
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Out,
    /// Catching up. Carries the standing it declared when promising.
    Joining(Standing),
    /// Has sealed the epoch: its confirmations count.
    In,
}

struct Peer {
    state: State,
    /// Blocks whose latest version it is not known to hold, and whether it at least knows so.
    missing: BTreeMap<u64, bool>,
    /// Why it is not being counted on right now.
    trouble: Option<String>,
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
    /// Data of versions not yet known to be on a majority.
    pending: BTreeMap<u64, Vec<u8>>,
    peers: BTreeMap<NodeId, Peer>,
    /// Requests sent: replica and versions they carried.
    in_flight: BTreeMap<u64, (NodeId, Sent)>,
    next_id: u64,
    version: u64,
    fenced: Option<u64>,
    /// `map` is already the starting state of the epoch. It is never decided again.
    decided: bool,
    bucket: Bucket,
    scrub_turn: usize,
    retry_marked: usize,
}

impl<T: Transport> Writer<T> {
    pub fn new(net: T, cfg: Config) -> Self {
        let peer = || Peer { state: State::Out, missing: BTreeMap::new(), trouble: Some("is not contacted yet".into()) };
        Self {
            peers: cfg.nodes.iter().map(|n| (*n, peer())).collect(),
            bucket: Bucket { rate: cfg.repair_rate.max(1), tokens: 0.0, last: net.now() },
            net,
            cfg,
            map: BTreeMap::new(),
            pending: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            next_id: 0,
            version: 0,
            fenced: None,
            decided: false,
            scrub_turn: 0,
            retry_marked: 0,
        }
    }

    pub fn net(&mut self) -> &mut T {
        &mut self.net
    }

    fn majority(&self) -> usize {
        self.peers.len() / 2 + 1
    }

    fn inside(&self) -> Vec<NodeId> {
        self.peers.iter().filter(|(_, p)| p.state == State::In).map(|(n, _)| *n).collect()
    }

    fn check_fence(&self) -> Result<()> {
        self.fenced.map_or(Ok(()), |e| Err(Error::Fenced(e)))
    }

    fn no_quorum(&self) -> Error {
        Error::NoQuorum(self.status().explanation)
    }

    // ---- Messages ----

    fn post(&mut self, node: NodeId, req: Request) -> u64 {
        self.next_id += 1;
        let items = match &req {
            Request::Write { items, .. } => items.iter().map(|i| (i.block, i.key, i.data.is_some())).collect(),
            _ => Vec::new(),
        };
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
            waiting.insert(self.post(node, req.clone()), (node, req));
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
            Response::Fenced { epoch } => self.fenced = Some((*epoch).max(self.fenced.unwrap_or(0))),
            Response::NotReady => self.expel(node),
            Response::Written => {
                for (block, key, has_data) in items {
                    if self.map.get(&block) != Some(&key) {
                        continue; // There is a different version by now.
                    }
                    if has_data {
                        peer.missing.remove(&block);
                    } else if let Some(told) = peer.missing.get_mut(&block) {
                        *told = true;
                    }
                }
            }
            _ => {}
        }
    }

    /// Stops counting on a replica. To come back it goes through the whole process again.
    fn expel(&mut self, node: NodeId) {
        self.peer(node).state = State::Out;
        self.in_flight.retain(|_, (n, _)| *n != node);
    }

    // ---- Takeover ----

    /// Takes control of the volume. Can be retried if it fails for lack of a majority.
    pub fn take(&mut self) -> Result<()> {
        self.check_fence()?;
        let deadline = self.net.now() + self.cfg.timeout;
        if !self.decided {
            self.decide()?;
        }
        while self.inside().len() < self.majority() {
            let joining: Vec<NodeId> = self.peers.iter().filter(|(_, p)| matches!(p.state, State::Joining(s) if s.healthy)).map(|(n, _)| *n).collect();
            for node in joining {
                self.advance(node)?;
            }
            if self.inside().len() >= self.majority() {
                break;
            }
            if self.net.now() >= deadline {
                return Err(self.no_quorum());
            }
            let out: Vec<NodeId> = self.peers.iter().filter(|(_, p)| p.state == State::Out).map(|(n, _)| *n).collect();
            for node in out {
                self.join(node)?;
            }
            self.pump(self.cfg.retry / 4)?;
        }
        Ok(())
    }

    /// Phases 1 and 2: promises from a majority and choice of the starting state.
    fn decide(&mut self) -> Result<()> {
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        let need = self.majority();
        let prepare = Request::Prepare { blocks: self.cfg.blocks };
        let votes = |got: &[(NodeId, Response)]| {
            got.iter().filter_map(|(n, r)| matches!(r, Response::Ok(s) if s.healthy).then_some(*n)).collect::<Vec<_>>()
        };
        let got = self.round(nodes.iter().map(|n| (*n, prepare.clone())).collect(), self.cfg.timeout, |_, got| votes(got).len() >= need)?;
        let quorum = votes(&got);
        if quorum.len() < need {
            if got.iter().filter(|(_, r)| matches!(r, Response::Ok(_))).count() >= need {
                return Err(Error::NoQuorum("some replicas are suspect and cannot vote until rebuilt".into()));
            }
            return Err(self.no_quorum());
        }
        // Inventories are requested once all promises are in: each replica still accepting this
        // epoch proves that all of them held it at the same time.
        let mut inventories = Vec::new();
        for node in quorum {
            match self.inventory(node)? {
                Some((s, inv)) if s.healthy => inventories.push((node, s, inv)),
                _ => return Err(self.no_quorum()),
            }
        }
        let sealed = inventories.iter().map(|(_, s, _)| s.sealed).max().expect("there is a majority");
        for (_, s, inv) in &inventories {
            // From replicas without that seal, only what that writer or a later one wrote counts;
            // anything older may have been discarded when that epoch was decided.
            for (block, (key, _)) in inv.iter().filter(|(_, (k, _))| s.sealed == sealed || k.epoch >= sealed) {
                let best = self.map.entry(*block).or_insert(*key);
                *best = (*best).max(*key);
            }
        }
        self.decided = true;
        for (node, standing, inv) in inventories {
            self.compare(node, standing, inv)?;
        }
        Ok(())
    }

    /// `None` if the replica does not answer or changes standing halfway.
    fn inventory(&mut self, node: NodeId) -> Result<Option<(Standing, Inventory)>> {
        let (mut inv, mut from, mut first) = (Inventory::new(), 0, None);
        loop {
            let got = self.round(vec![(node, Request::Inventory { from })], self.cfg.timeout, |_, _| false)?;
            let Some((_, Response::Inventory { standing, blocks, next })) = got.into_iter().next() else { return Ok(None) };
            if *first.get_or_insert(standing) != standing {
                return Ok(None);
            }
            inv.extend(blocks.into_iter().map(|(b, k, ok)| (b, (k, ok))));
            match next {
                Some(n) => from = n,
                None => return Ok(Some((standing, inv))),
            }
        }
    }

    /// Starts bringing a replica up to date.
    fn join(&mut self, node: NodeId) -> Result<()> {
        let got = self.round(vec![(node, Request::Prepare { blocks: self.cfg.blocks })], self.cfg.retry * 2, |_, _| false)?;
        let Some((_, Response::Ok(promised))) = got.first() else { return Ok(()) };
        let promised = *promised;
        match self.inventory(node)? {
            Some((s, inv)) if s == promised => self.compare(node, s, inv),
            _ => Ok(()),
        }
    }

    /// Works out what a replica is missing. Anything it holds beyond the decided state is an
    /// unconfirmed write of an earlier epoch: it is covered by rewriting the decided value.
    fn compare(&mut self, node: NodeId, standing: Standing, inv: Inventory) -> Result<()> {
        for (&block, (key, _)) in &inv {
            let ours = self.map.get(&block).copied();
            if ours.is_some_and(|k| k >= *key) {
                continue;
            }
            let data = match ours {
                None => Some(vec![0; BLOCK]),
                Some(_) => self.obtain(block)?,
            };
            if data.is_none() && self.peers.values().any(|p| p.trouble.is_some()) {
                return Ok(()); // The silent replica may have it: this will be retried.
            }
            self.supersede(block, data);
        }
        let mut missing = BTreeMap::new();
        for (block, key) in &self.map {
            match inv.get(block) {
                Some((k, true)) if k == key => {}
                Some((k, false)) if k == key => _ = missing.insert(*block, true),
                _ => _ = missing.insert(*block, false),
            }
        }
        // Anything sent earlier must not affect this computation.
        self.expel(node);
        let peer = self.peer(node);
        peer.missing = missing;
        peer.state = State::Joining(standing);
        Ok(())
    }

    /// Gives a block a new version. Without data, it is recorded as lost.
    fn supersede(&mut self, block: u64, data: Option<Vec<u8>>) {
        self.version += 1;
        self.map.insert(block, Key { epoch: self.cfg.epoch, version: self.version });
        match data {
            Some(d) => self.pending.insert(block, d),
            None => self.pending.remove(&block),
        };
        for p in self.peers.values_mut() {
            p.missing.insert(block, false);
        }
    }

    /// Sends a replica a batch of what it is missing or, if nothing is, seals it.
    /// Returns the data bytes sent.
    fn advance(&mut self, node: NodeId) -> Result<u64> {
        let peer = &self.peers[&node];
        let todo: Vec<u64> = peer.missing.iter().filter(|(_, told)| !**told).map(|(b, _)| *b).take(SYNC_BATCH).collect();
        let state = peer.state;
        if !todo.is_empty() {
            return self.push(node, &todo);
        }
        let State::Joining(standing) = state else { return Ok(0) };
        if !standing.healthy {
            // It may have forgotten a promise to another writer. A majority of the others still
            // being with us, asked after its promise, rules that out.
            let inside = self.inside();
            if self.confirmed_by(inside)? < self.majority() {
                return Ok(0);
            }
        }
        let got = self.round(vec![(node, Request::Seal { suspicion: standing.suspicion })], self.cfg.retry * 2, |_, _| false)?;
        if let Some((_, Response::Ok(s))) = got.first()
            && s.healthy
            && s.sealed == self.cfg.epoch
        {
            self.peer(node).state = State::In;
        }
        Ok(0)
    }

    fn push(&mut self, node: NodeId, blocks: &[u64]) -> Result<u64> {
        let mut items = Vec::new();
        for &block in blocks {
            let data = self.obtain(block)?;
            items.push(Item { block, key: self.map[&block], data });
        }
        let bytes = items.iter().filter(|i| i.data.is_some()).count() * BLOCK;
        let joining = self.peers[&node].state != State::In;
        self.round(vec![(node, Request::Write { items, joining })], self.cfg.retry * 2, |_, _| false)?;
        Ok(bytes as u64)
    }

    /// How many of these replicas are still sealed and healthy in this epoch, asked right now.
    fn confirmed_by(&mut self, nodes: Vec<NodeId>) -> Result<usize> {
        let (need, epoch) = (self.majority(), self.cfg.epoch);
        let count = move |got: &[(NodeId, Response)]| got.iter().filter(|(_, r)| matches!(r, Response::Ok(s) if s.healthy && s.sealed == epoch)).count();
        let reqs = nodes.into_iter().map(|n| (n, Request::Beat)).collect();
        let got = self.round(reqs, self.cfg.timeout, |_, got| count(got) >= need)?;
        Ok(count(&got))
    }

    // ---- Reading and writing ----

    fn serving(&self, block: u64) -> Result<()> {
        self.check_fence()?;
        if block >= self.cfg.blocks {
            return Err(Error::Invalid(format!("block {block} is outside the volume")));
        }
        if !self.decided || self.inside().len() < self.majority() {
            return Err(self.no_quorum());
        }
        Ok(())
    }

    /// Writes a block. Returns `Ok` only once the data is on disk on a majority.
    pub fn write(&mut self, block: u64, data: &[u8]) -> Result<()> {
        self.serving(block)?;
        if data.len() != BLOCK {
            return Err(Error::Invalid(format!("a block is {BLOCK} bytes long")));
        }
        self.supersede(block, Some(data.to_vec()));
        self.confirm(block)
    }

    fn holders(&self, block: u64) -> usize {
        self.peers.values().filter(|p| p.state == State::In && !p.missing.contains_key(&block)).count()
    }

    fn confirm(&mut self, block: u64) -> Result<()> {
        let need = self.majority();
        if let Some(data) = self.pending.get(&block).cloned() {
            let item = Item { block, key: self.map[&block], data: Some(data) };
            let to = self.inside().into_iter().filter(|n| self.peers[n].missing.contains_key(&block));
            let reqs = to.map(|n| (n, Request::Write { items: vec![item.clone()], joining: false })).collect();
            self.round(reqs, self.cfg.timeout, |w, _| w.holders(block) >= need)?;
            if self.holders(block) < need {
                return Err(Error::Unconfirmed);
            }
            self.pending.remove(&block);
        }
        Ok(())
    }

    /// Reads a block. Never-written ones are zeros.
    pub fn read(&mut self, block: u64) -> Result<Vec<u8>> {
        self.serving(block)?;
        let unconfirmed = self.pending.get(&block).cloned();
        self.confirm(block)?;
        // Even if we know the answer, there may already be a newer writer.
        let inside = self.inside();
        if self.confirmed_by(inside)? < self.majority() {
            return Err(self.no_quorum());
        }
        if !self.map.contains_key(&block) {
            return Ok(vec![0; BLOCK]);
        }
        let data = match unconfirmed {
            Some(d) => d,
            None => self.obtain(block)?.ok_or(Error::Unreadable(block))?,
        };
        // Repairs those found damaged, without waiting for them.
        let item = Item { block, key: self.map[&block], data: Some(data) };
        for node in self.inside() {
            if self.peers[&node].missing.get(&block) == Some(&true) {
                self.post(node, Request::Write { items: vec![item.clone()], joining: false });
            }
        }
        Ok(item.data.expect("just set"))
    }

    /// Latest version of a written block, from wherever it is held intact.
    fn obtain(&mut self, block: u64) -> Result<Option<Vec<u8>>> {
        if let Some(d) = self.pending.get(&block) {
            return Ok(Some(d.clone()));
        }
        let key = self.map[&block];
        let mut order: Vec<NodeId> = self.peers.keys().copied().collect();
        order.sort_by_key(|n| {
            let p = &self.peers[n];
            (p.trouble.is_some(), p.state != State::In, p.missing.contains_key(&block))
        });
        for node in order {
            let got = self.round(vec![(node, Request::Read { block })], self.cfg.retry * 2, |_, _| false)?;
            match got.into_iter().next() {
                Some((_, Response::Block(Some((k, Some(d)))))) if k == key && d.len() == BLOCK => return Ok(Some(d)),
                Some((_, Response::Block(b))) => {
                    let told = b.is_some_and(|(k, _)| k == key);
                    self.peer(node).missing.insert(block, told);
                }
                _ => {}
            }
        }
        Ok(None)
    }

    // ---- Maintenance ----

    /// One repair or scrub step. Must be called periodically, between operations.
    pub fn maintain(&mut self) -> Result<Step> {
        self.check_fence()?;
        if !self.decided {
            return Err(self.no_quorum());
        }
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        let beats = nodes.iter().filter(|n| self.peers[n].state != State::Out).map(|n| (*n, Request::Beat)).collect();
        for (node, resp) in self.round(beats, self.cfg.retry * 2, |_, _| false)? {
            if let Response::Ok(s) = resp
                && self.peers[&node].state == State::In
                && !(s.healthy && s.sealed == self.cfg.epoch)
            {
                self.expel(node);
            }
        }
        for &node in &nodes {
            if self.peers[&node].state == State::Out {
                self.join(node)?;
                if self.peers[&node].state != State::Out {
                    return Ok(Step::Progress);
                }
            }
        }
        if let Err(wait) = self.bucket.ready(self.net.now()) {
            return Ok(Step::Wait(wait));
        }
        for &node in &nodes {
            let p = &self.peers[&node];
            if p.trouble.is_none() && (matches!(p.state, State::Joining(_)) || p.missing.values().any(|told| !told)) {
                let before = (p.state, p.missing.len());
                let sent = self.advance(node)?;
                self.bucket.spend(sent);
                self.drop_confirmed();
                let p = &self.peers[&node];
                if sent > 0 || before != (p.state, p.missing.len()) {
                    return Ok(Step::Progress);
                }
            }
        }
        // Blocks nobody held: someone who has them may be back.
        self.retry_marked = self.retry_marked.wrapping_add(1);
        let node = nodes[self.retry_marked % nodes.len()];
        let marked: Vec<u64> = self.peers[&node].missing.keys().copied().take(SYNC_BATCH).collect();
        if !marked.is_empty() && self.peers[&node].state != State::Out {
            let sent = self.push(node, &marked)?;
            self.bucket.spend(sent);
            if sent > 0 {
                return Ok(Step::Progress);
            }
        }
        self.drop_confirmed();
        self.scrub_step()?;
        Ok(if self.status().health == Health::Healthy { Step::Idle } else { Step::Wait(self.cfg.retry) })
    }

    fn drop_confirmed(&mut self) {
        let done: Vec<u64> = self.pending.keys().copied().filter(|b| self.holders(*b) >= self.majority()).collect();
        for b in done {
            self.pending.remove(&b);
        }
    }

    fn scrub_step(&mut self) -> Result<()> {
        let inside = self.inside();
        if self.cfg.scrub == 0 || inside.is_empty() {
            return Ok(());
        }
        self.scrub_turn = self.scrub_turn.wrapping_add(1);
        let node = inside[self.scrub_turn % inside.len()];
        let got = self.round(vec![(node, Request::Scrub { bytes: self.cfg.scrub })], self.cfg.timeout, |_, _| false)?;
        if let Some((_, Response::Scrubbed { read, lost })) = got.into_iter().next() {
            self.bucket.spend(read);
            let known: Vec<u64> = lost.into_iter().filter(|b| self.map.contains_key(b)).collect();
            for b in known {
                self.peer(node).missing.entry(b).or_insert(false);
            }
        }
        Ok(())
    }

    /// State of the volume as of the last contact with each replica.
    pub fn status(&self) -> Status {
        let (total, need) = (self.peers.len(), self.majority());
        let (mut ok, mut complete) = (0, 0);
        let mut details = Vec::new();
        for (node, p) in &self.peers {
            if let Some(t) = &p.trouble {
                details.push(format!("replica {node} {}", if t.starts_with("is ") { t.clone() } else { format!("reports: {t}") }));
                continue;
            }
            match p.state {
                State::In => {
                    ok += 1;
                    if p.missing.is_empty() {
                        complete += 1;
                    } else {
                        details.push(format!("replica {node} is missing {} blocks", p.missing.len()));
                    }
                }
                State::Joining(_) => details.push(format!("replica {node} is being rebuilt ({} blocks to go)", p.missing.len())),
                State::Out => details.push(format!("replica {node} has not joined yet")),
            }
        }
        let why = details.join("; ");
        let (health, explanation) = if let Some(e) = self.fenced {
            (Health::NoQuorum, format!("No quorum for this writer: another one took the volume with epoch {e}."))
        } else if ok < need {
            (Health::NoQuorum, format!("No quorum: {ok} of {total} replicas available and {need} are needed. Reads and writes are refused so no data is lost. Reason: {why}."))
        } else if why.is_empty() {
            (Health::Healthy, format!("Healthy: all {total} replicas are up to date."))
        } else {
            (Health::Degraded, format!("Degraded: running on {ok} of {total} replicas and can safely lose {} more. Reason: {why}.", usize::saturating_sub(complete, need)))
        };
        Status { health, explanation }
    }
}

/// Bandwidth limiter: allows an overrun and makes up for it by waiting afterwards.
struct Bucket {
    rate: u64,
    tokens: f64,
    last: Duration,
}

impl Bucket {
    fn ready(&mut self, now: Duration) -> std::result::Result<(), Duration> {
        let rate = self.rate as f64;
        // Unused allowance does not build up beyond a quarter of a second.
        self.tokens = (self.tokens + (now.saturating_sub(self.last)).as_secs_f64() * rate).min(rate / 4.0);
        self.last = now;
        if self.tokens >= 0.0 { Ok(()) } else { Err(Duration::from_secs_f64((-self.tokens / rate).min(60.0)).max(Duration::from_millis(1))) }
    }

    fn spend(&mut self, bytes: u64) {
        self.tokens -= bytes as f64;
    }
}
