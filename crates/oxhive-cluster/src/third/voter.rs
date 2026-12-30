//! The third vote for the consensus: a task that has the end of this node, and what openraft asks of it.

use super::apart::{self, Note};
use super::place::{Chosen, Kind, is_third, read_places};
use super::{Appended, At, BEAT, Ballot, Compact, Entry, Log, Snap, Third, Trouble, Voted};
use crate::clock::now;
use crate::model::{Data, Peer, Secret, Types};
use crate::storage::{View, log_id};
use openraft::alias::{EntryOf, LogIdOf, SnapshotMetaOf, VoteOf};
use openraft::raft::{AppendEntriesRequest, AppendError, AppendResult, VoteRequest, VoteResponse};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

/// How often what was seen is written down on this node.
const NOTE: Duration = Duration::from_secs(30);

pub fn ballot(v: &VoteOf<Types>) -> Ballot {
    Ballot { term: v.leader_id.term, node: v.leader_id.node_id, committed: v.committed }
}

pub fn vote_of(b: Ballot) -> VoteOf<Types> {
    if b.committed { VoteOf::<Types>::new_committed(b.term, b.node) } else { VoteOf::<Types>::new(b.term, b.node) }
}

fn at(l: &LogIdOf<Types>) -> At {
    At { term: l.leader_id.term, node: l.leader_id.node_id, index: l.index }
}

pub fn log_of(a: At) -> LogIdOf<Types> {
    log_id(a.term, a.node, a.index)
}

/// What a snapshot of the third vote says.
#[derive(Serialize, Deserialize)]
pub struct State {
    pub meta: SnapshotMetaOf<Types>,
    pub data: Data,
}

impl State {
    pub fn snap(&self) -> Option<Snap> {
        Some(Snap { last: at(self.meta.last_log_id.as_ref()?), bytes: serde_json::to_vec(self).ok()? })
    }
}

pub fn entries_of(all: &[Entry]) -> Option<Vec<EntryOf<Types>>> {
    all.iter().map(|e| serde_json::from_slice(&e.bytes).ok()).collect()
}

enum Ask {
    Append(Ballot, Option<At>, Vec<Entry>, oneshot::Sender<Result<Appended, Trouble>>),
    Install(Ballot, Snap, oneshot::Sender<Result<Appended, Trouble>>),
    Vote(Ballot, Option<At>, bool, oneshot::Sender<Result<Voted, Trouble>>),
    Lead(u64, oneshot::Sender<Option<(Ballot, Log)>>),
}

/// How it is doing on this node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub answers: bool,
    /// Why it does not.
    pub why: Option<String>,
    pub spoilt: bool,
    /// The other node leaves its signs there.
    pub sees_other: bool,
    /// What its last answer took.
    pub took: Duration,
}

struct Voter {
    id: u64,
    ask: mpsc::Sender<Ask>,
    health: Arc<Mutex<Health>>,
    behind: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Voter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The third votes that this node can use, by their nonces. One, or none.
pub struct Thirds {
    me: u64,
    log: PathBuf,
    psk: Secret,
    private: Secret,
    all: Mutex<BTreeMap<[u8; 32], Arc<Voter>>>,
    /// The last term in which another node gave its vote to this one.
    given: AtomicU64,
}

impl Thirds {
    pub fn new(me: u64, log: &Path, psk: Secret, private: Secret) -> Self {
        Self { me, log: log.into(), psk, private, all: Default::default(), given: Default::default() }
    }

    pub fn note_vote_of_a_node(&self, term: u64) {
        self.given.fetch_max(term, Ordering::Relaxed);
    }

    pub fn has_vote_of_a_node(&self, term: u64) -> bool {
        self.given.load(Ordering::Relaxed) == term
    }

    /// The root of that location on this node.
    pub fn root(&self, kind: &Kind) -> Option<PathBuf> {
        match kind {
            Kind::Drive { mark } => read_places(&self.log).into_iter().find(|p| p.mark == *mark).map(|p| p.path),
            Kind::Witness { .. } => None,
        }
    }

    pub fn end(&self, c: &Chosen) -> Result<Third, String> {
        let half = c.half(self.me).ok_or("this node has no part in it")?;
        let shelf = apart::open(c, self.root(&c.kind).as_deref(), &self.private)?;
        let note = Note::new(&self.log, c.nonce.0);
        let high = note.read().map_err(|e| format!("what this node promised there cannot be read: {e}"))?;
        Ok(Third::new(shelf, Box::new(note), Box::new(now), &self.psk.0, &c.nonce.0, half, high))
    }

    /// Whether the file is there, is that one, and this node may write in it. It leaves it as it was.
    pub async fn try_one(&self, c: &Chosen) -> Result<(), String> {
        let half = c.half(self.me).ok_or("this node has no part in it")?;
        let mut shelf = apart::open(c, self.root(&c.kind).as_deref(), &self.private)?;
        let mut ops = super::first_blocks(&self.psk.0, &c.nonce.0);
        let mine = ops.swap_remove(half);
        let r = shelf.batch(vec![mine, super::heads(0), super::heads(1)]).await.map_err(|e| e.to_string())?;
        let seal = super::Seal::new(&self.psk.0, &c.nonce.0);
        for half in 0..2 {
            if seal.newest(half, r.get(half + 1).ok_or("it did not answer everything")?)? != super::Head::default() {
                return Err("it is in use already".into());
            }
        }
        Ok(())
    }

    /// Has the one that was agreed, and no other one.
    pub fn follow(&self, chosen: Option<&(u64, Chosen)>, view: &View) {
        let wanted = chosen.filter(|(_, c)| c.half(self.me).is_some());
        let mut all = self.all.lock().unwrap();
        all.retain(|nonce, _| wanted.is_some_and(|(_, c)| c.nonce.0 == *nonce));
        let Some((id, c)) = wanted else { return };
        if all.contains_key(&c.nonce.0) {
            return;
        }
        let (ask, asked) = mpsc::channel(16);
        let (health, behind) = (Arc::new(Mutex::new(Health::default())), Arc::new(AtomicBool::new(false)));
        let end = self.end(c);
        let view = view.clone();
        let compact: Compact = Box::new(move || view.state()?.snap());
        let task = match end {
            Ok(end) => tokio::spawn(work(*id, end, asked, compact, health.clone(), behind.clone())),
            Err(e) => {
                let mut h = health.lock().unwrap();
                if h.why.as_ref() != Some(&e) {
                    h.why = Some(e);
                }
                drop(h);
                // The location may be known later, so it is begun again in a while.
                tokio::spawn(async { tokio::time::sleep(Duration::from_secs(5)).await })
            }
        };
        all.insert(c.nonce.0, Arc::new(Voter { id: *id, ask, health, behind, task }));
    }

    /// One that could not begin is let go, so that it is tried again.
    pub fn prune(&self) {
        self.all.lock().unwrap().retain(|_, v| !v.task.is_finished());
    }

    /// Where the location is on this node has changed.
    pub fn forget(&self) {
        self.all.lock().unwrap().clear();
    }

    fn get(&self, nonce: &[u8; 32]) -> Option<Arc<Voter>> {
        self.all.lock().unwrap().get(nonce).cloned()
    }

    pub fn health(&self, c: &Chosen) -> Health {
        self.get(&c.nonce.0).map(|v| v.health.lock().unwrap().clone()).unwrap_or_default()
    }

    /// The number of one that knows something that this node lacks, and that would be needed to go on.
    pub fn is_behind(&self) -> Option<u64> {
        self.all.lock().unwrap().values().find(|v| v.behind.swap(false, Ordering::Relaxed)).map(|v| v.id)
    }

    pub async fn lead(&self, id: u64, above: u64, limit: Duration) -> Option<(Ballot, Log)> {
        let v = self.all.lock().unwrap().values().find(|v| v.id == id).cloned()?;
        let (tx, rx) = oneshot::channel();
        v.ask.send(Ask::Lead(above, tx)).await.ok()?;
        timeout(limit, rx).await.ok()?.ok()?
    }

    pub fn channel(self: &Arc<Self>, peer: &Peer) -> Option<ThirdChannel> {
        is_third(peer).then(|| ThirdChannel { thirds: self.clone(), nonce: peer.key.0 })
    }
}

async fn work(id: u64, mut t: Third, mut asked: mpsc::Receiver<Ask>, compact: Compact, health: Arc<Mutex<Health>>, behind: Arc<AtomicBool>) {
    let mut noted = now();
    let mut told: Option<String> = None;
    loop {
        let ask = tokio::select! {
            a = asked.recv() => match a {
                Some(a) => Some(a),
                None => return,
            },
            _ = tokio::time::sleep(BEAT) => None,
        };
        let began = now();
        let trouble = match ask {
            // Whoever asked does not wait any more, and what is done now would hold up the next one.
            Some(Ask::Append(_, _, _, ref tx) | Ask::Install(_, _, ref tx)) if tx.is_closed() => continue,
            Some(Ask::Vote(_, _, _, ref tx)) if tx.is_closed() => continue,
            None => t.beat().await.err(),
            Some(Ask::Append(vote, prev, entries, tx)) => said(t.append(vote, prev, entries, &compact).await, tx),
            Some(Ask::Install(vote, snap, tx)) => said(t.install(vote, snap).await, tx),
            Some(Ask::Vote(vote, last, only_ask, tx)) => {
                let r = t.vote(vote, last, only_ask).await;
                if r.as_ref().is_ok_and(|v| v.behind) {
                    behind.store(true, Ordering::Relaxed);
                }
                said(r, tx)
            }
            Some(Ask::Lead(above, tx)) => {
                let r = t.lead(id, above).await;
                let e = r.as_ref().err().cloned();
                let _ = tx.send(r.ok().flatten());
                e
            }
        };
        let took = began.until(now());
        let why = trouble.map(|e| e.to_string());
        if why != told {
            match &why {
                Some(e) => eprintln!("WARNING: the third vote does not answer this node: {e}"),
                None => eprintln!("The third vote answers this node again."),
            }
            told = why.clone();
        }
        *health.lock().unwrap() = Health { answers: why.is_none(), why, spoilt: t.spoilt().is_some(), sees_other: t.sees_other(), took };
        if noted.until(now()) > NOTE {
            noted = now();
            let _ = t.remember().await;
        }
    }
}

fn said<T>(r: Result<T, Trouble>, tx: oneshot::Sender<Result<T, Trouble>>) -> Option<Trouble> {
    let e = r.as_ref().err().cloned();
    let _ = tx.send(r);
    e
}

/// What openraft has instead of a connection to a node.
pub struct ThirdChannel {
    thirds: Arc<Thirds>,
    nonce: [u8; 32],
}

impl ThirdChannel {
    async fn ask<T>(&self, limit: Duration, f: impl FnOnce(oneshot::Sender<Result<T, Trouble>>) -> Ask) -> Result<T, String> {
        let v = self.thirds.get(&self.nonce).ok_or("this node cannot reach the third vote now")?;
        let (tx, rx) = oneshot::channel();
        let asked = async {
            v.ask.send(f(tx)).await.map_err(|_| "this node cannot reach the third vote now")?;
            rx.await.map_err(|_| "this node cannot reach the third vote now".to_string())?.map_err(|e| e.to_string())
        };
        timeout(limit, asked).await.unwrap_or_else(|_| Err("the third vote does not answer in time".into()))
    }

    pub async fn append(&self, r: AppendEntriesRequest<Types>, limit: Duration) -> Result<AppendResult<Types>, String> {
        let entries = r.entries.iter().map(|e| Ok(Entry { at: at(&e.log_id), bytes: serde_json::to_vec(e).map_err(|e| e.to_string())? })).collect::<Result<Vec<_>, String>>()?;
        let (vote, prev) = (ballot(&r.vote), r.prev_log_id.as_ref().map(at));
        Ok(match self.ask(limit, |tx| Ask::Append(vote, prev, entries, tx)).await? {
            Appended::Done(last) => Ok(last.map(log_of)),
            Appended::Conflict(p) => Err(AppendError::Conflict { log_id: log_of(p), hint: None }),
            Appended::Higher(v) => Err(AppendError::HigherVote(vote_of(v))),
        })
    }

    pub async fn vote(&self, r: VoteRequest<Types>, only_ask: bool, limit: Duration) -> Result<VoteResponse<Types>, String> {
        let (vote, last) = (ballot(&r.vote), r.last_log_id.as_ref().map(at));
        let v = self.ask(limit, |tx| Ask::Vote(vote, last, only_ask, tx)).await?;
        // Who leads in the hands of a node is not somebody to follow: only its number counts.
        let top = Ballot { committed: false, ..v.vote };
        Ok(VoteResponse::new(vote_of(top), v.last.map(log_of), v.granted))
    }

    /// The vote that it has after that.
    pub async fn install(&self, vote: VoteOf<Types>, meta: SnapshotMetaOf<Types>, data: Data, limit: Duration) -> Result<VoteOf<Types>, String> {
        let snap = State { meta, data }.snap().ok_or("a state of nothing")?;
        let b = ballot(&vote);
        Ok(match self.ask(limit, |tx| Ask::Install(b, snap, tx)).await? {
            Appended::Higher(v) => vote_of(v),
            _ => vote,
        })
    }
}

/// What the third vote had, for the consensus of this node. `applied`: up to where it has it.
pub struct Handed {
    pub state: Option<State>,
    pub prev: Option<LogIdOf<Types>>,
    pub entries: Vec<EntryOf<Types>>,
    pub last: Option<LogIdOf<Types>>,
}

pub fn handed(log: Log, applied: Option<LogIdOf<Types>>) -> Option<Handed> {
    let last = log.last().map(log_of);
    let from = applied.map_or(0, |a| a.index);
    let state = match &log.snap {
        Some(s) if s.last.index > from => Some(serde_json::from_slice::<State>(&s.bytes).ok()?),
        _ => None,
    };
    let prev = state.as_ref().and_then(|s| s.meta.last_log_id).or(applied);
    let entries = entries_of(&log.entries)?.into_iter().filter(|e| prev.is_none_or(|p| e.log_id.index > p.index)).collect();
    Some(Handed { state, prev, entries, last })
}
