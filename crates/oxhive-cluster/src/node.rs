//! A cluster member: consensus, own leases, invites and quorum monitoring.

use crate::pace::{Limit, Pace};
use crate::storage::{self, View};
use crate::identity::{self, INVITE_ID_LEN, Identity, Invite, random_bytes};
use crate::model::*;
use crate::transport::{Answer, TransportError, BoxFut, Request, Transport, RaftTransport, Response, Proposal};
use crate::clock::{Moment, now};
use anyhow::{Context, Result};
use futures_util::StreamExt;
use openraft::async_runtime::WatchReceiver;
use openraft::errors::{ClientWriteError, RaftError};
use openraft::{ChangeMembers, Config, Raft, RaftMetrics, ReadPolicy, ServerState, Snapshot, SnapshotPolicy};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::time::timeout;

/// Entries that a cluster adds by itself to go above a number of another one.
const RISE: u64 = 20_000;

#[derive(Clone, Debug)]
pub struct Settings {
    pub heartbeat: Duration,
    pub election: (Duration, Duration),
    /// How often quorum is checked and members are reviewed.
    pub probe_interval: Duration,
    /// Upper bound for a write. Leaves time to elect a new leader if the old one just died. It grows
    /// up to 8/5 of this while writes are slow: 8 s, which with a renewal every 5 s still fit in a
    /// lease of 20 s.
    pub limit: Duration,
    /// Log entries between snapshots.
    pub snapshot_logs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_millis(250),
            election: (Duration::from_millis(1000), Duration::from_millis(2000)),
            probe_interval: Duration::from_millis(500),
            limit: Duration::from_secs(5),
            snapshot_logs: 10_000,
        }
    }
}

const MAX_INVITES: usize = 16;

/// What this version knows of, for the others: 1, nodes that are removed; 2, renewals of a whole node at once.
const KNOWS: u32 = RENEWALS;
const RENEWALS: u32 = 2;
/// How long a node has to say its version, and then whether it is there at all.
const ANSWER: Duration = Duration::from_millis(1500);

/// From here on the disk is worth a warning: well below what is promised, which docs/HA.md says.
const SLOW_DISK: Duration = Duration::from_millis(250);
/// How long a change that was not saved is worth one, if nobody tries another.
const UNSAVED: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NoQuorum,
    /// It is unknown whether the write will be applied.
    Uncertain,
    Rejection(Rejection),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NoQuorum => f.write_str("no quorum: this node cannot reach a majority, so writes are not possible"),
            Self::Uncertain => f.write_str("not confirmed in time: the change may or may not be applied; check the status"),
            Self::Rejection(r) => f.write_str(&r.message),
        }
    }
}

impl std::error::Error for Failure {}

pub fn removed(g: &Gone) -> String {
    format!("this node was removed from the cluster by {}", g.by)
}

fn rejection(code: Code, message: impl Into<String>) -> Failure {
    Failure::Rejection(Rejection { code, message: message.into() })
}

/// A lease held by this node. `valid_ms` counts from BEFORE the request was sent.
#[derive(Clone, Debug, Serialize)]
pub struct OwnLease {
    pub epoch: u64,
    pub duration_ms: u64,
    pub valid_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct NodeStatus {
    #[serde(flatten)]
    pub info: NodeInfo,
    pub voter: bool,
}

#[derive(Debug, Serialize)]
pub struct LeaseStatus {
    #[serde(flatten)]
    pub lease: Lease,
    /// Only for this node's leases: time left according to its own clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub id: u64,
    pub quorum: bool,
    pub leader: Option<u64>,
    pub voters: usize,
    /// With the ones that answer now.
    pub failures_tolerated: usize,
    /// The same if all the ones that vote answered.
    pub failures_tolerated_with_all: usize,
    /// Names of those that vote and do not answer this node.
    pub missing: Vec<String>,
    pub consensus: Consensus,
    pub warnings: Vec<String>,
    /// This node was taken out, when and by whom.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<Gone>,
    /// The others that were.
    pub gone: Vec<Gone>,
    pub nodes: Vec<NodeStatus>,
    pub leases: Vec<LeaseStatus>,
}

/// What consensus says by itself, also without quorum: it tells whether nobody is elected, or
/// whoever is does not reach a majority in time.
#[derive(Debug, Serialize)]
pub struct Consensus {
    /// It grows with each vote that was asked for.
    pub term: u64,
    /// `leader`, `follower`, `candidate` or `learner`.
    pub state: String,
    pub leader: Option<u64>,
    /// What the disk of this node takes for each write.
    pub disk_ms: u64,
    /// There may be a majority that answers but does not save in time.
    pub saves: bool,
}

/// The status with everything shared, all from the same log entry.
#[derive(Debug, Serialize)]
pub struct Shared {
    #[serde(flatten)]
    pub status: Status,
    /// Index of that entry.
    pub applied: u64,
    pub records: BTreeMap<String, Record>,
}

struct Quorum {
    ok: bool,
    last: Moment,
}

pub struct Node {
    identity: Arc<Identity>,
    raft: Raft<Types, storage::StateMachine>,
    view: View,
    transport: Arc<dyn Transport>,
    settings: Settings,
    pace: Arc<Pace>,
    log: storage::LogStore,
    /// Limits for the question of who leads and for each write.
    probes: Limit,
    writes: Limit,
    /// When a write was last not confirmed in time, if none was since.
    unsaved: Mutex<Option<Moment>>,
    quorum: Mutex<Quorum>,
    /// Why the last change of members failed. Only the leader makes them.
    refused: Mutex<Option<String>>,
    /// Local deadline of each lease held by this node.
    own: Mutex<HashMap<String, (u64, Moment)>>,
    /// Operations on the same VM run one at a time, except its renewals: one that is lost does not hold up
    /// the next.
    turns: Mutex<HashMap<String, Arc<RwLock<()>>>>,
    invites: Mutex<HashMap<[u8; INVITE_ID_LEN], (Secret, Moment)>>,
    /// Keys another member vouched for before they reached our own state.
    confirmed: Mutex<HashMap<[u8; 32], u64>>,
    last_rejection: Mutex<Option<Moment>>,
    /// Once it knows that it was removed it takes no part, also after a restart.
    out: Arc<OnceLock<Gone>>,
    note: PathBuf,
    /// When each of the others last answered this node, and since when they are asked.
    answered: Mutex<HashMap<u64, Moment>>,
    began: Moment,
    rising: tokio::sync::Mutex<()>,
    /// The leader that is known to take the renewals of a node at once, and in which term.
    takes_all: Mutex<Option<(u64, u64)>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// What happens between looking at the majority and at the state, and whether the state goes first, as it must not.
    #[cfg(test)]
    between: Mutex<(bool, Box<dyn Fn() + Send>)>,
}

impl Node {
    pub async fn open(identity: Arc<Identity>, log: &Path, transport: Arc<dyn Transport>, a: Settings) -> Result<Arc<Self>> {
        let (note, out) = (identity::removed_path(log), Arc::new(OnceLock::new()));
        if let Some(g) = identity::removed(log)? {
            let _ = out.set(g);
        }
        let log = log.to_path_buf();
        // It may take long on a busy drive.
        let (log, machine) = tokio::task::spawn_blocking(move || storage::open(&log)).await?.context("cannot open the cluster log")?;
        let ms = |d: Duration| d.as_millis() as u64;
        let config = Config {
            cluster_name: "oxhive".into(),
            heartbeat_interval: ms(a.heartbeat),
            election_timeout_min: ms(a.election.0),
            election_timeout_max: ms(a.election.1),
            install_snapshot_timeout: 10_000,
            max_payload_entries: 200,
            snapshot_policy: SnapshotPolicy::LogsSinceLast(a.snapshot_logs),
            max_in_snapshot_log_to_keep: a.snapshot_logs / 5,
            enable_pre_vote: Some(true),
            ..Default::default()
        };
        let config = Arc::new(config.validate()?);
        let (view, pace, store) = (machine.view.clone(), log.pace(), log.clone());
        let (writes, probes) = (Limit::new(a.limit, a.limit * 8 / 5), Limit::new(a.election.0, a.election.0 * 3));
        let raft_transport = RaftTransport { id: identity.id, transport: transport.clone(), pace: pace.clone(), votes: writes.max() };
        let raft = Raft::new(identity.id, config, raft_transport, log, machine).await?;
        if identity.id == 1 && !raft.is_initialized().await? {
            raft.initialize(BTreeMap::from([(1, identity.peer())])).await?;
        }
        let node = Arc::new(Self {
            identity,
            raft,
            view,
            transport,
            settings: a,
            pace,
            log: store,
            probes,
            writes,
            unsaved: Default::default(),
            quorum: Mutex::new(Quorum { ok: false, last: now() }),
            refused: Default::default(),
            own: Default::default(),
            turns: Default::default(),
            invites: Default::default(),
            confirmed: Default::default(),
            last_rejection: Default::default(),
            out,
            note,
            answered: Default::default(),
            began: now(),
            rising: Default::default(),
            takes_all: Default::default(),
            tasks: Default::default(),
            #[cfg(test)]
            between: Mutex::new((false, Box::new(|| {}))),
        });
        let tasks = [
            Self::repeat(&node, |n| Box::pin(async move { n.watch_quorum().await })),
            Self::repeat(&node, |n| Box::pin(async move { n.maintain_members().await })),
        ];
        let greet = tokio::spawn(Self::greet(Arc::downgrade(&node), node.greeting()));
        let (raft, pace, out) = (node.raft.clone(), node.pace.clone(), node.out.clone());
        let elections = tokio::spawn(async move { pace.follow(Box::new(move |yes| raft.runtime_config().elect(yes && out.get().is_none()))).await });
        node.tasks.lock().unwrap().extend(tasks.into_iter().chain([elections, greet]));
        Ok(node)
    }

    fn repeat(node: &Arc<Self>, f: fn(Arc<Self>) -> BoxFut<'static, ()>) -> tokio::task::JoinHandle<()> {
        let (weak, wait): (Weak<Self>, _) = (Arc::downgrade(node), node.settings.probe_interval);
        tokio::spawn(async move {
            while let Some(n) = weak.upgrade() {
                f(n).await;
                tokio::time::sleep(wait).await;
            }
        })
    }

    fn greeting(&self) -> Duration {
        self.settings.probe_interval * 4
    }

    /// Asks each of the others something small. Only the leader hears from all of them, and any node is asked for the
    /// state of the cluster.
    async fn greet(node: Weak<Self>, wait: Duration) {
        let mut channels = HashMap::new();
        loop {
            let Some(n) = node.upgrade() else { return };
            let peers: BTreeMap<u64, Peer> = n.metrics().membership_config.nodes().filter(|(id, _)| **id != n.identity.id).map(|(id, p)| (*id, p.clone())).collect();
            channels.retain(|id, _| peers.contains_key(id));
            let mut asked = tokio::task::JoinSet::new();
            for (id, peer) in peers {
                let mut channel = channels.remove(&id).unwrap_or_else(|| n.transport.channel(id, &peer));
                let key = n.identity.public;
                asked.spawn(async move {
                    let r = channel.call(&Request::Knows(key), wait).await;
                    (id, channel, r)
                });
            }
            while let Some(r) = asked.join_next().await {
                let Ok((id, channel, r)) = r else { continue };
                if let Ok(Response::Removed { gone, applied }) = &r {
                    n.told(id, gone, *applied);
                }
                if r.is_ok() {
                    n.answered.lock().unwrap().insert(id, now());
                }
                channels.insert(id, channel);
            }
            drop(n);
            tokio::time::sleep(wait).await;
        }
    }

    /// Of one that has just started, nobody is said to be missing yet.
    fn answers(&self, id: u64) -> bool {
        let last = self.answered.lock().unwrap().get(&id).copied().unwrap_or(self.began);
        id == self.identity.id || last.until(now()) < self.greeting() * 3
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn metrics(&self) -> RaftMetrics<Types> {
        self.raft.metrics().borrow_watched().clone()
    }

    pub fn voters(&self) -> usize {
        self.metrics().membership_config.voter_ids().count()
    }

    pub fn has_quorum(&self) -> bool {
        self.out.get().is_none() && self.quorum.lock().unwrap().ok
    }

    /// For the tests: its disk hangs until what it returns is dropped.
    #[doc(hidden)]
    pub fn hang_disk(&self) -> std::io::Result<impl Send + use<>> {
        self.log.hold()
    }

    pub async fn close(&self) {
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
        let _ = self.raft.shutdown().await;
        if let Err(e) = self.log.keep_state().await {
            eprintln!("WARNING: the state was not saved, so it is worked out from the log at the next start: {e}");
        }
    }

    /// Resolves if consensus stops on an error it cannot recover from (the disk, for example).
    /// The right response is to restart this process, never the host.
    pub async fn fault(&self) -> String {
        let mut m = self.raft.metrics();
        loop {
            if let Err(e) = &m.borrow_watched().running_state {
                return e.to_string();
            }
            if m.changed().await.is_err() {
                return "consensus has stopped".into();
            }
        }
    }

    // ---- Quorum and members ----

    async fn watch_quorum(&self) {
        if self.out.get().is_none() && !self.votes(self.identity.id) {
            let me = self.view.with(|d| d.gone().into_iter().find(|g| g.id == self.identity.id));
            me.iter().for_each(|g| self.leave(g));
        }
        let asked = now();
        let mut ok = self.probe().await;
        let took = asked.until(now());
        if ok {
            self.probes.took(took);
        } else if took >= self.probes.get() {
            self.probes.late();
        }
        let changed = {
            let mut q = self.quorum.lock().unwrap();
            if ok {
                q.last = now();
            }
            // Before that it could say something older than what it said before it was restarted.
            ok &= self.log.is_caught_up();
            std::mem::replace(&mut q.ok, ok) != ok
        };
        if changed {
            eprintln!("{}", if ok { "Quorum reached." } else { "WARNING: no quorum. The VMs keep running." });
            for a in self.status().warnings {
                eprintln!("WARNING: {a}");
            }
        }
    }

    fn votes(&self, id: u64) -> bool {
        self.metrics().membership_config.voter_ids().any(|v| v == id)
    }

    /// Another node says that this one was removed. If this one knows that it was the other, there are two clusters: the newer one
    /// stays, and both see the same.
    fn told(&self, by: u64, gone: &Gone, applied: u64) {
        let (mine, data) = self.view.at();
        if gone.id == self.identity.id && (applied > mine || !data.gone().iter().any(|g| g.id == by)) {
            self.leave(gone);
        }
    }

    fn leave(&self, gone: &Gone) {
        if self.out.set(gone.clone()).is_err() {
            return;
        }
        self.raft.runtime_config().elect(false);
        self.quorum.lock().unwrap().ok = false;
        eprintln!("WARNING: {}. Its machines that nobody protects go on as they were.", removed(gone));
        let written = serde_json::to_vec_pretty(gone).map_err(Into::into).and_then(|b| identity::write_private(&self.note, &b));
        if let Err(e) = written {
            eprintln!("WARNING: that could not be written down, so it will be asked again after a restart: {e:#}");
        }
    }

    /// Is there a leader that a majority follows and that we can reach?
    async fn probe(&self) -> bool {
        let deadline = self.probes.get();
        let Some(leader) = self.metrics().current_leader else { return false };
        if leader == self.identity.id {
            return timeout(deadline, self.raft.ensure_linearizable(ReadPolicy::ReadIndex)).await.is_ok_and(|r| r.is_ok());
        }
        // A dead leader may not even refuse the connection: its answer is not awaited once there is another.
        let wait = self.raft.wait(None);
        let another = wait.metrics(|m| m.current_leader != Some(leader), "another leader");
        tokio::select! {
            r = self.ask(leader, &Request::Probe, deadline * 2) => matches!(r, Ok(Response::Probe(true))),
            _ = another => false,
        }
    }

    async fn ask(&self, target: u64, p: &Request, limit: Duration) -> Result<Response, TransportError> {
        let peer = self.known_peers().remove(&target).or_else(|| {
            self.metrics().membership_config.membership().get_node(&target).cloned()
        });
        let peer = peer.ok_or_else(|| TransportError::Unreachable("unknown node".into()))?;
        self.transport.channel(target, &peer).call(p, limit).await
    }

    /// The leader brings in registered nodes: at first they only receive the log, and they do not
    /// vote until caught up. So a node that joins and never starts does not reduce fault tolerance.
    async fn maintain_members(&self) {
        let m = self.metrics();
        if m.state != ServerState::Leader || !self.has_quorum() {
            return;
        }
        let deadline = self.writes.get();
        let data = self.view.data();
        let nodes = data.present();
        if data.nodes.is_empty() {
            let me = Command::Register { data: self.identity.data.clone(), key: self.identity.public };
            self.changed("this node could not be registered", timeout(deadline, self.raft.client_write(me)).await);
            return;
        }
        let members = m.membership_config.membership();
        let voters: Vec<u64> = members.voter_ids().collect();
        if let Some(n) = nodes.values().find(|n| members.get_node(&n.id).is_none()) {
            let r = timeout(deadline, self.raft.add_learner(n.id, n.peer(), false)).await;
            return self.changed(&format!("{} could not be added", n.data.name), r);
        }
        if let Some(g) = data.gone().into_iter().find(|g| voters.contains(&g.id)) {
            // It may be this one: then it stops leading.
            let r = timeout(deadline, self.raft.change_membership(ChangeMembers::RemoveVoters([g.id].into()), false)).await;
            return self.changed(&format!("the vote of {}, which was removed, could not be taken away", g.name), r);
        }
        if let Some((id, _)) = members.nodes().find(|(id, _)| !nodes.contains_key(*id) && !voters.contains(*id)) {
            let remove = ChangeMembers::RemoveNodes([*id].into());
            let r = timeout(deadline, self.raft.change_membership(remove, true)).await;
            return self.changed(&format!("node {id} could not be removed"), r);
        }
        let caught_up = |id: &u64| {
            let matched = m.replication.as_ref().and_then(|r| r.get(id)).and_then(|l| l.as_ref().map(|l| l.index));
            matched.is_some_and(|c| c + 5 >= m.last_log_index.unwrap_or(0))
        };
        if let Some(id) = nodes.keys().find(|id| !voters.contains(*id) && caught_up(id)) {
            let promote = ChangeMembers::AddVoterIds([*id].into());
            let r = timeout(deadline, self.raft.change_membership(promote, true)).await;
            return self.changed(&format!("{} could not be given its vote", nodes[id].data.name), r);
        }
        *self.refused.lock().unwrap() = None;
        // What other modules wrote about the ones that left.
        let of = |id: u64| ["ha-maint", "ha-node", "memory"].map(|k| format!("{k}-{id}"));
        if let Some((key, r)) = data.gone().iter().flat_map(|g| of(g.id)).find_map(|k| data.records.get_key_value(&k)) {
            let command = Command::Record { key: key.clone(), value: None, expect: r.version };
            let _ = timeout(deadline, self.raft.client_write(command)).await;
        } else if data.log().id.is_empty() {
            let _ = timeout(deadline, self.raft.client_write(data.name_log(&LogName::new(None)))).await;
        }
    }

    /// It is tried again by itself, but a failure that repeats must be seen.
    fn changed<T, E: fmt::Display>(&self, what: &str, r: Result<Result<T, E>, tokio::time::error::Elapsed>) {
        let e = match r {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(format!("{what}: {e}")),
            Err(_) => Some(format!("{what}: it was not agreed in {} s", self.writes.get().as_secs_f32())),
        };
        let before = std::mem::replace(&mut *self.refused.lock().unwrap(), e.clone());
        if let Some(e) = e.filter(|e| before.as_ref() != Some(e)) {
            eprintln!("WARNING: {e}. It will be tried again.");
        }
    }

    // ---- Local reads: no quorum needed ----

    pub fn status(&self) -> Status {
        let (quorum, (_, data)) = self.quorum_and_state();
        self.describe(data, quorum)
    }

    pub fn shared(&self) -> Shared {
        let (quorum, (applied, mut data)) = self.quorum_and_state();
        let records = std::mem::take(&mut data.records);
        Shared { status: self.describe(data, quorum), applied, records }
    }

    /// RULE: the majority is looked at before the state, and not after. After a restart there is none until the state is not older than
    /// what was told before: the other way round, an old one could be told as if it were the last.
    fn quorum_and_state(&self) -> (bool, (u64, Data)) {
        #[cfg(test)]
        if self.between.lock().unwrap().0 {
            let state = self.view.at();
            self.between.lock().unwrap().1();
            return (self.has_quorum(), state);
        }
        let quorum = self.has_quorum();
        #[cfg(test)]
        self.between.lock().unwrap().1();
        (quorum, self.view.at())
    }

    fn describe(&self, mut data: Data, quorum: bool) -> Status {
        let gone = data.gone();
        data.nodes = data.present();
        let m = self.metrics();
        let voting: Vec<u64> = m.membership_config.voter_ids().collect();
        let voters = voting.len();
        let missing: Vec<String> = voting.iter().filter(|id| !self.answers(**id)).map(|id| data.nodes.get(id).map_or(format!("node {id}"), |n| n.data.name.clone())).collect();
        let with_all = voters.saturating_sub(1) / 2;
        let tolerated = if quorum { (voters - missing.len()).saturating_sub(voters / 2 + 1) } else { 0 };
        let mut warnings = vec![];
        if quorum && !missing.is_empty() && with_all > 0 {
            let then = if tolerated == 0 { "The next failure leaves no majority, and the protected machines stop".into() } else { format!("{tolerated} more may fail") };
            let (planned, lost): (Vec<_>, Vec<_>) = missing.iter().cloned().partition(|name| data.nodes.values().any(|n| n.maintenance && n.data.name == *name));
            let those = [(lost, "Not answering"), (planned, "Off for maintenance")].into_iter().filter(|(l, _)| !l.is_empty());
            warnings.push(format!("{}{then}", those.map(|(l, what)| format!("{what}: {}. ", l.join(", "))).collect::<String>()));
        }
        if let Some(g) = self.out.get() {
            warnings.push(format!("{}. To come in again, it joins as a new one", removed(g)));
        } else if !quorum {
            warnings.push(
                "no quorum: writes are not possible and this data may be stale. The VMs keep running".into(),
            );
        }
        match voters {
            _ if self.out.get().is_some() => {}
            1 => warnings.push("a single voter: there is no fault tolerance".into()),
            2 => warnings.push(
                "2 voters tolerate no failures: if either one goes down, writes stop. It takes three that vote".into(),
            ),
            _ => {}
        }
        let disk = self.pace.disk_lately();
        let saves = self.unsaved.lock().unwrap().is_none_or(|t| t.until(now()) > UNSAVED);
        if quorum && !saves {
            warnings.push("there is a majority, but the last change was not saved in time: a disk or a node is too slow".into());
        }
        if disk >= SLOW_DISK {
            warnings.push(format!("the disk of this node takes {:.2} s for each write. Somewhere between 0.4 and 1 s, protected machines begin to be stopped when the leader of the cluster fails", disk.as_secs_f32()));
        }
        for n in data.nodes.values().filter(|n| !voting.contains(&n.id)) {
            warnings.push(format!("node {} does not vote yet: start it or wait for it to catch up", n.data.name));
        }
        if m.state == ServerState::Leader {
            warnings.extend(self.refused.lock().unwrap().iter().map(|e| format!("{e}. It is tried again by itself")));
        }
        let leases = data.leases.into_values();
        Status {
            id: self.identity.id,
            quorum,
            leader: if quorum { m.current_leader } else { None },
            voters,
            failures_tolerated: tolerated,
            failures_tolerated_with_all: with_all,
            missing,
            consensus: Consensus {
                term: m.current_term,
                state: format!("{:?}", m.state).to_lowercase(),
                leader: m.current_leader,
                disk_ms: disk.as_millis() as u64,
                saves,
            },
            warnings,
            removed: self.out.get().cloned(),
            gone,
            nodes: data.nodes.into_values().map(|i| NodeStatus { voter: voting.contains(&i.id), info: i }).collect(),
            leases: leases
                .map(|c| LeaseStatus {
                    valid_ms: (c.node == self.identity.id).then(|| self.remaining_ms(&c.vm, c.epoch)),
                    lease: c,
                })
                .collect(),
        }
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    fn remaining_ms(&self, vm: &str, epoch: u64) -> u64 {
        match self.own.lock().unwrap().get(vm) {
            Some((e, until)) if *e == epoch => now().until(*until).as_millis() as u64,
            _ => 0,
        }
    }

    // ---- Writes ----

    /// What taking a node out would do, as the leader sees it now.
    pub async fn removal(&self, node: u64) -> Result<Removal, Failure> {
        let leader = self.metrics().current_leader.filter(|_| self.has_quorum()).ok_or(Failure::NoQuorum)?;
        if leader == self.identity.id {
            return Ok(self.judged(node).await);
        }
        match self.ask(leader, &Request::Removal(node), self.writes.max()).await {
            Ok(Response::Removal(r)) => Ok(r),
            Ok(Response::Error(_)) | Err(TransportError::Unreachable(_)) => Err(Failure::NoQuorum),
            _ => Err(rejection(Code::Conflict, "the node that leads the cluster did not answer this: it may have an earlier version of Oxhive, which cannot remove nodes")),
        }
    }

    /// Takes a node out for ever. The rest is done by whoever leads, also after a restart.
    pub async fn remove(&self, node: u64, by: &str) -> Result<(), Failure> {
        if !self.view.with(|d| d.gone().iter().any(|g| g.id == node))
            && let Some(e) = self.removal(node).await?.refused
        {
            return Err(rejection(Code::Conflict, e));
        }
        self.submit(Proposal::Remove { node, by: by.into() }).await.map(|_| ())
    }

    /// Whether each of the others answers and, if it does, whether it knows this.
    async fn versions(&self, nodes: &BTreeMap<u64, NodeInfo>) -> BTreeMap<u64, Option<bool>> {
        let mut asked = tokio::task::JoinSet::new();
        for n in nodes.values().filter(|n| n.id != self.identity.id) {
            let (id, mut channel, mut again, key) = (n.id, self.transport.channel(n.id, &n.peer()), self.transport.channel(n.id, &n.peer()), self.identity.public);
            asked.spawn(async move {
                match channel.call(&Request::Version, ANSWER).await {
                    Ok(Response::Version(v)) => (id, Some(v >= 1)),
                    Ok(Response::Error(_)) | Err(TransportError::Unreachable(_)) => (id, None),
                    _ => (id, again.call(&Request::Knows(key), ANSWER).await.is_ok().then_some(false)),
                }
            });
        }
        let mut v = BTreeMap::from([(self.identity.id, Some(true))]);
        while let Some(r) = asked.join_next().await {
            v.extend(r.ok());
        }
        v
    }

    async fn judged(&self, node: u64) -> Removal {
        let versions = self.versions(&self.view.with(|d| d.present())).await;
        let data = self.view.data();
        let voters = self.metrics().membership_config.voter_ids().collect();
        let held = |l: &Lease| self.view.expiry(&l.vm).is_some_and(|(_, at)| !now().until(at).is_zero());
        let mut r = data.removal(node, &voters, |id| versions.get(&id).is_some_and(|v| v.is_some()), held);
        let old: Vec<_> = data.present().into_values().filter(|n| versions.get(&n.id) == Some(&Some(false))).map(|n| n.data.name).collect();
        if r.refused.is_none() && !old.is_empty() {
            r.refused = Some(format!("{} answers with an earlier version of Oxhive, which does not know about removed nodes: update it first", old.join(", ")));
        }
        r
    }

    /// The decision is the record. Nothing else is needed for another leader to go on.
    async fn take_out(&self, node: u64, by: &str) -> Answer {
        let decided = |outcome| Answer::Decided { outcome, index: None };
        // Another one may be removed meanwhile: then it is judged again with that.
        for _ in 0..3 {
            if self.view.with(|d| d.gone().iter().any(|g| g.id == node)) {
                return decided(Outcome::Done);
            }
            let before = self.view.data();
            if let Some(e) = self.judged(node).await.refused {
                return decided(Outcome::Rejection(Rejection { code: Code::Conflict, message: e }));
            }
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let Some(remove) = before.remove(node, by, at) else { return Answer::Uncertain };
            for command in [Command::Maintenance { node, active: true }, remove] {
                match self.write(command).await {
                    Answer::Decided { outcome: Outcome::Record(_), index } => return Answer::Decided { outcome: Outcome::Done, index },
                    Answer::Decided { .. } => {}
                    r => return r,
                }
            }
        }
        Answer::Uncertain
    }

    pub async fn set_maintenance(&self, node: u64, active: bool) -> Result<(), Failure> {
        self.submit(Proposal::Maintenance { node, active }).await.map(|_| ())
    }

    /// Returns the new version. The other modules agree on small documents through these.
    pub async fn put_record(&self, key: &str, value: Option<String>, expect: u64) -> Result<u64, Failure> {
        match self.submit(Proposal::Record { key: key.into(), value, expect }).await? {
            Outcome::Record(version) => Ok(version),
            _ => Err(Failure::Uncertain),
        }
    }

    /// Takes the log above a number that a machine was started with in another cluster, with entries that change nothing.
    pub async fn rise(&self, above: u64) -> Result<(), Failure> {
        let _alone = self.rising.lock().await;
        let at = || self.view.at().0;
        if above.saturating_sub(at()) > RISE {
            let e = format!("the number {above} is too far above the {} of this cluster to go up to it by itself. If it is right, switch the cluster off and run `oxhive-cluster go-on-alone --above {above}` on one of its nodes", at());
            return Err(rejection(Code::Conflict, e));
        }
        while at() <= above {
            // There is no such record, so nothing is deleted.
            futures_util::future::try_join_all((0..(above + 1 - at()).min(64)).map(|_| self.put_record("cluster-rise", None, 0))).await?;
        }
        Ok(())
    }

    /// Requests a VM's lease for this node. Repeating it yields a new epoch.
    pub async fn acquire(&self, vm: &str, duration: Duration) -> Result<OwnLease, Failure> {
        let duration_ms = duration.as_millis() as u64;
        if !valid_name(vm) || !valid_duration(duration_ms) {
            return Err(rejection(Code::Invalid, "invalid VM name or duration (duration: 1 s to 10 min)"));
        }
        let _alone = self.turn(vm).write_owned().await;
        self.obtain(vm, Proposal::Acquire { vm: vm.into(), duration_ms }).await
    }

    pub async fn renew(&self, vm: &str, epoch: u64) -> Result<OwnLease, Failure> {
        let _beside = self.turn(vm).read_owned().await;
        self.obtain(vm, Proposal::Renew { vm: vm.into(), epoch }).await
    }

    /// All those of this node, in one request and one write. What is said of each one is as if it had been asked alone.
    pub async fn renew_all(&self, leases: Vec<(String, u64)>) -> Vec<Result<OwnLease, Failure>> {
        // One that is being given back, or asked for again, does not hold up the rest.
        let beside: Vec<_> = leases.iter().map(|(vm, _)| self.turn(vm).try_read_owned().ok()).collect();
        let asked: Vec<_> = leases.iter().zip(&beside).filter(|(_, turn)| turn.is_some()).map(|(l, _)| l.clone()).collect();
        let started = now();
        let mut answers = self.submit_renewals(asked).await.into_iter();
        let each = leases.iter().zip(&beside).map(|((vm, _), turn)| match turn.as_ref().and_then(|_| answers.next()) {
            Some(Ok(Outcome::Lease(c))) => Ok(self.hold(vm, &c, started)),
            Some(Err(e)) => Err(e),
            _ => Err(Failure::Uncertain),
        });
        each.collect()
    }

    fn hold(&self, vm: &str, c: &Lease, started: Moment) -> OwnLease {
        {
            let mut p = self.own.lock().unwrap();
            p.retain(|_, (_, until)| !now().until(*until).is_zero());
            // Of two renewals, the answer of the first may come last.
            let new = (c.epoch, started.plus(c.duration()));
            let own = p.entry(vm.into()).or_insert(new);
            *own = (*own).max(new);
        }
        OwnLease { epoch: c.epoch, duration_ms: c.duration_ms, valid_ms: self.remaining_ms(vm, c.epoch) }
    }

    async fn obtain(&self, vm: &str, s: Proposal) -> Result<OwnLease, Failure> {
        // Our own deadline starts before asking; everyone else's, when they see it committed. That is
        // why the owner always considers itself expired before they do.
        let started = now();
        match self.submit(s).await? {
            Outcome::Lease(c) => Ok(self.hold(vm, &c, started)),
            _ => Err(Failure::Uncertain),
        }
    }

    /// Gives the lease back early. Only call it once the VM is stopped.
    pub async fn release(&self, vm: &str, epoch: u64) -> Result<(), Failure> {
        let _alone = self.turn(vm).write_owned().await;
        let current = self.view.with(|d| d.leases.get(vm).cloned());
        let c = match current {
            Some(c) if c.node == self.identity.id && c.epoch == epoch => c,
            _ => return Err(rejection(Code::Conflict, format!("this node does not hold the lease on {vm} with epoch {epoch}"))),
        };
        self.own.lock().unwrap().remove(vm);
        self.submit(Proposal::Release { vm: vm.into(), epoch, renewed: c.renewed }).await.map(|_| ())
    }

    fn turn(&self, vm: &str) -> Arc<RwLock<()>> {
        let mut t = self.turns.lock().unwrap();
        // The ones nobody is using are held only by the map.
        t.retain(|_, m| Arc::strong_count(m) > 1);
        t.entry(vm.into()).or_default().clone()
    }

    /// Takes the proposal to the leader. All of them are safe to repeat, so they are retried until
    /// the deadline; if quorum is already known to be lost, it fails right away.
    async fn submit(&self, s: Proposal) -> Result<Outcome, Failure> {
        if let Some(g) = self.out.get() {
            return Err(rejection(Code::Conflict, removed(g)));
        }
        // Each one is saved in the log and in the state, on two nodes, and waits for the one before.
        let limit = self.writes.get().max(self.pace.disk() * 6).min(self.writes.max());
        let me = self.identity.id;
        {
            let q = self.quorum.lock().unwrap();
            if !q.ok && now().until(q.last.plus(limit)).is_zero() {
                return Err(Failure::NoQuorum);
            }
        }
        let began = now();
        let end = began.plus(limit);
        let mut uncertain = false;
        loop {
            let remaining = now().until(end);
            if remaining.is_zero() {
                self.writes.late();
                *self.unsaved.lock().unwrap() = Some(now());
                return Err(if uncertain { Failure::Uncertain } else { Failure::NoQuorum });
            }
            let r = match self.metrics().current_leader {
                None => Answer::NotLeader,
                Some(l) if l == me => self.answer(me, s.clone(), remaining).await,
                Some(l) => match self.ask(l, &Request::Proposal(s.clone()), remaining).await {
                    Ok(Response::Proposal(c)) => c,
                    Ok(_) | Err(TransportError::NoResponse(_)) => Answer::Uncertain,
                    Err(TransportError::Unreachable(_)) => Answer::NotLeader,
                },
            };
            match r {
                Answer::Decided { outcome, index } => {
                    if let Some(i) = index {
                        self.writes.took(began.until(now()));
                        *self.unsaved.lock().unwrap() = None;
                        // So that the writer sees its own change when reading here.
                        let wait = self.raft.wait(Some(Duration::from_secs(1)));
                        let _ = wait.applied_index_at_least(Some(i), "own write").await;
                    }
                    return match outcome {
                        Outcome::Rejection(r) => Err(Failure::Rejection(r)),
                        r => Ok(r),
                    };
                }
                Answer::NotLeader => {}
                Answer::Uncertain => uncertain = true,
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The same for the renewals of this node. To a leader of an earlier version they go one by one.
    async fn submit_renewals(&self, leases: Vec<(String, u64)>) -> Vec<Result<Outcome, Failure>> {
        let one_by_one = |those: Vec<(String, u64)>| async move {
            futures_util::future::join_all(those.into_iter().map(|(vm, epoch)| self.submit(Proposal::Renew { vm, epoch }))).await
        };
        if leases.len() < 2 || self.out.get().is_some() {
            return one_by_one(leases).await;
        }
        let limit = self.writes.get().max(self.pace.disk() * 6).min(self.writes.max());
        let me = self.identity.id;
        {
            let q = self.quorum.lock().unwrap();
            if !q.ok && now().until(q.last.plus(limit)).is_zero() {
                return leases.iter().map(|_| Err(Failure::NoQuorum)).collect();
            }
        }
        let began = now();
        let end = began.plus(limit);
        let mut said: Vec<Option<Result<Outcome, Failure>>> = vec![None; leases.len()];
        let (mut uncertain, mut last) = (vec![false; leases.len()], None);
        loop {
            let left: Vec<usize> = (0..leases.len()).filter(|i| said[*i].is_none()).collect();
            let remaining = now().until(end);
            if left.is_empty() || remaining.is_zero() {
                break;
            }
            let those: Vec<_> = left.iter().map(|i| leases[*i].clone()).collect();
            let m = self.metrics();
            let answers = match m.current_leader {
                None => vec![],
                Some(l) if l == me => self.answer_renewals(me, those, remaining).await,
                Some(l) => {
                    if !self.takes_all(l, m.current_term).await {
                        for (i, r) in left.iter().zip(one_by_one(those).await) {
                            said[*i] = Some(r);
                        }
                        continue;
                    }
                    match self.ask(l, &Request::Renewals(those), remaining).await {
                        Ok(Response::Renewals(v)) => v,
                        Err(TransportError::Unreachable(_)) => vec![],
                        _ => {
                            // It may be another version since it was asked.
                            *self.takes_all.lock().unwrap() = None;
                            left.iter().for_each(|i| uncertain[*i] = true);
                            vec![]
                        }
                    }
                }
            };
            for (i, a) in left.iter().zip(answers) {
                match a {
                    Answer::Decided { outcome, index } => {
                        last = last.max(index);
                        said[*i] = Some(match outcome {
                            Outcome::Rejection(r) => Err(Failure::Rejection(r)),
                            r => Ok(r),
                        });
                    }
                    Answer::NotLeader => {}
                    Answer::Uncertain => uncertain[*i] = true,
                }
            }
            if said.iter().any(Option::is_none) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        if said.iter().any(Option::is_none) {
            self.writes.late();
            *self.unsaved.lock().unwrap() = Some(now());
        } else if last.is_some() {
            self.writes.took(began.until(now()));
            *self.unsaved.lock().unwrap() = None;
        }
        if let Some(i) = last {
            let _ = self.raft.wait(Some(Duration::from_secs(1))).applied_index_at_least(Some(i), "own write").await;
        }
        said.into_iter().zip(uncertain).map(|(r, u)| r.unwrap_or(Err(if u { Failure::Uncertain } else { Failure::NoQuorum }))).collect()
    }

    /// Asked once to each leader. One that is replaced by an earlier version stops leading before.
    async fn takes_all(&self, leader: u64, term: u64) -> bool {
        if *self.takes_all.lock().unwrap() == Some((leader, term)) {
            return true;
        }
        let yes = matches!(self.ask(leader, &Request::Version, ANSWER).await, Ok(Response::Version(v)) if v >= RENEWALS);
        if yes {
            *self.takes_all.lock().unwrap() = Some((leader, term));
        }
        yes
    }

    async fn answer_renewals(&self, origin: u64, leases: Vec<(String, u64)>, limit: Duration) -> Vec<Answer> {
        if !self.raft.is_leader() || !self.log.is_caught_up() {
            return vec![];
        }
        if self.view.with(|d| d.gone()).iter().any(|g| g.id == origin) {
            let r = Rejection { code: Code::Conflict, message: "that node was removed from the cluster".into() };
            return leases.iter().map(|_| Answer::Decided { outcome: Outcome::Rejection(r.clone()), index: None }).collect();
        }
        let mut answers = vec![Answer::Uncertain; leases.len()];
        let commands: Vec<_> = leases.into_iter().map(|(vm, epoch)| Command::Renew { vm, node: origin, epoch }).collect();
        // Entries that every version knows, all of them in one write.
        let _ = timeout(limit, async {
            let Ok(mut each) = self.raft.client_write_many(commands, Default::default()).await else { return };
            for a in &mut answers {
                *a = match each.next().await {
                    Some(Ok(Ok(r))) => Answer::Decided { index: Some(r.log_id.index), outcome: r.response },
                    Some(Ok(Err(ClientWriteError::ForwardToLeader(_)))) => Answer::NotLeader,
                    Some(Ok(Err(_))) => Answer::Uncertain,
                    Some(Err(_)) | None => return,
                };
            }
        })
        .await;
        answers
    }

    /// The leader's side. `origin` is the node that authenticated the channel.
    async fn answer(&self, origin: u64, s: Proposal, limit: Duration) -> Answer {
        if !self.raft.is_leader() || !self.log.is_caught_up() {
            return Answer::NotLeader;
        }
        let gone = self.view.with(|d| d.gone());
        if gone.iter().any(|g| g.id == origin || matches!(s, Proposal::Maintenance { node, .. } if node == g.id)) {
            let r = Rejection { code: Code::Conflict, message: "that node was removed from the cluster".into() };
            return Answer::Decided { outcome: Outcome::Rejection(r), index: None };
        }
        let command = match s {
            Proposal::Remove { node, by } => return timeout(limit, self.take_out(node, &by)).await.unwrap_or(Answer::Uncertain),
            Proposal::Record { key, .. } if [REMOVED, LOG].contains(&key.as_str()) => {
                let r = Rejection { code: Code::Invalid, message: "only the cluster itself writes that record".into() };
                return Answer::Decided { outcome: Outcome::Rejection(r), index: None };
            }
            Proposal::Register { data, key } => Command::Register { data, key },
            Proposal::Maintenance { node, active } => Command::Maintenance { node, active },
            Proposal::Renew { vm, epoch } => Command::Renew { vm, node: origin, epoch },
            Proposal::Release { vm, epoch, renewed } => Command::Release { vm, node: origin, epoch, renewed },
            Proposal::Record { key, value, expect } => Command::Record { key, value, expect },
            Proposal::Acquire { vm, duration_ms } => {
                let owner = self.view.with(|d| d.leases.get(&vm).map(|c| c.node));
                let expiry = self.view.expiry(&vm).filter(|_| owner.is_some_and(|d| d != origin));
                if let Some((_, at)) = expiry {
                    let left = now().until(at);
                    if !left.is_zero() {
                        let message = format!(
                            "the lease on {vm} is held by node {}; it will be free in {} ms at the earliest",
                            owner.unwrap_or_default(),
                            left.as_millis()
                        );
                        let r = Rejection { code: Code::Conflict, message };
                        return Answer::Decided { outcome: Outcome::Rejection(r), index: None };
                    }
                }
                Command::Grant { vm, node: origin, duration_ms, expired: expiry.map(|(r, _)| r) }
            }
        };
        timeout(limit, self.write(command)).await.unwrap_or(Answer::Uncertain)
    }

    async fn write(&self, command: Command) -> Answer {
        match self.raft.client_write(command).await {
            Ok(r) => Answer::Decided { outcome: r.data, index: Some(r.log_id.index) },
            Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_))) => Answer::NotLeader,
            _ => Answer::Uncertain,
        }
    }

    // ---- Requests from other nodes ----

    pub async fn handle(&self, origin: u64, p: Request) -> Response {
        // Without this it could still be made a voter by a leader that does not know of removed nodes.
        if let Some(g) = self.out.get() {
            return Response::Error(removed(g));
        }
        if !self.votes(origin) {
            let (applied, data) = self.view.at();
            if let Some(gone) = data.gone().into_iter().find(|g| g.id == origin) {
                return Response::Removed { gone, applied };
            }
        }
        let r = match p {
            Request::Append(r) => self.raft.append_entries(r).await.map(|x| Response::Append(x.map_err(Into::into))),
            Request::Vote(r) => self.raft.vote(r).await.map(Response::Vote),
            Request::PreVote(r) => self.raft.pre_vote(r).await.map(Response::Vote),
            Request::Snapshot { vote, meta, data } => {
                let r = self.raft.install_full_snapshot(vote, Snapshot { meta, snapshot: data }).await;
                r.map(Response::Snapshot).map_err(RaftError::Fatal)
            }
            Request::Transfer(r) => {
                self.raft.handle_transfer_leader(r).await.map(Response::Transfer).map_err(RaftError::Fatal)
            }
            Request::Proposal(s) => Ok(Response::Proposal(self.answer(origin, s, self.writes.max()).await)),
            Request::Renewals(l) if l.len() <= MAX_LEASES => Ok(Response::Renewals(self.answer_renewals(origin, l, self.writes.max()).await)),
            Request::Renewals(_) => Ok(Response::Error("too many leases".into())),
            // Only counts if we are the leader, so probes never chain from node to node.
            Request::Probe => Ok(Response::Probe(self.raft.is_leader() && self.probe().await)),
            Request::Knows(key) => Ok(Response::Knows(self.known_id(key))),
            Request::Version => Ok(Response::Version(KNOWS)),
            Request::Removal(node) if self.raft.is_leader() => Ok(Response::Removal(self.judged(node).await)),
            Request::Removal(_) => Ok(Response::Error("it does not lead".into())),
        };
        r.unwrap_or_else(|e| Response::Error(e.to_string()))
    }

    fn known_peers(&self) -> BTreeMap<u64, Peer> {
        let mut v = self.identity.seeds.clone();
        self.view.with(|d| v.extend(d.nodes.values().map(|n| (n.id, n.peer()))));
        v
    }

    fn known_id(&self, key: PublicKey) -> Option<u64> {
        let known = self.known_peers().into_iter().find(|(_, p)| p.key == key).map(|(id, _)| id);
        // Another one may have taken the name of one that was removed.
        known.or_else(|| self.view.with(|d| d.gone().into_iter().find(|g| g.key == key).map(|g| g.id)))
    }

    /// Which member has this key. If we have no record, ask the ones we do know: after a long
    /// absence, the leader may be a node that joined while we were away.
    pub async fn identify(&self, key: PublicKey) -> Option<u64> {
        let known = self.known_id(key).or_else(|| self.confirmed.lock().unwrap().get(&key.0).copied());
        if known.is_some() {
            return known;
        }
        let mut queries = tokio::task::JoinSet::new();
        for (id, peer) in self.known_peers().into_iter().filter(|(id, _)| *id != self.identity.id) {
            let mut channel = self.transport.channel(id, &peer);
            queries.spawn(async move { channel.call(&Request::Knows(key), Duration::from_secs(1)).await });
        }
        while let Some(r) = queries.join_next().await {
            if let Ok(Ok(Response::Knows(Some(id)))) = r {
                self.confirmed.lock().unwrap().insert(key.0, id);
                return Some(id);
            }
        }
        None
    }

    /// At most one warning every 10 s: someone probing the port must not fill the log.
    pub fn warn_rejected(&self, reason: &str) {
        let mut u = self.last_rejection.lock().unwrap();
        if u.is_none_or(|t| now().until(t.plus(Duration::from_secs(10))).is_zero()) {
            *u = Some(now());
            eprintln!("WARNING: connection rejected: {reason}");
        }
    }

    // ---- Invites ----

    /// They live only in memory: a restart voids them.
    pub fn create_invite(&self, validity: Duration) -> Result<Invite, Failure> {
        if !self.has_quorum() {
            return Err(Failure::NoQuorum);
        }
        if !self.view.with(|d| d.nodes.contains_key(&self.identity.id)) {
            return Err(rejection(Code::Conflict, "this node is still joining; try again in a few seconds"));
        }
        let mut v = self.invites.lock().unwrap();
        v.retain(|_, (_, end)| !now().until(*end).is_zero());
        if v.len() >= MAX_INVITES {
            return Err(rejection(Code::Conflict, "too many pending invites; wait for them to expire"));
        }
        let i = Invite { id: random_bytes(), secret: Secret(random_bytes()), peer: self.identity.peer() };
        v.insert(i.id, (i.secret.clone(), now().plus(validity)));
        Ok(i)
    }

    pub fn invite_secret(&self, id: &[u8; INVITE_ID_LEN]) -> Option<Secret> {
        let v = self.invites.lock().unwrap();
        v.get(id).filter(|(_, end)| !now().until(*end).is_zero()).map(|(s, _)| s.clone())
    }

    pub fn spend_invite(&self, id: &[u8; INVITE_ID_LEN]) -> bool {
        self.invites.lock().unwrap().remove(id).is_some_and(|(_, end)| !now().until(end).is_zero())
    }

    /// Registers an authenticated node and returns its id and the members it must know.
    pub async fn admit(&self, data: NodeSpec, key: PublicKey) -> Result<(u64, BTreeMap<u64, Peer>), Failure> {
        match self.submit(Proposal::Register { data, key }).await? {
            Outcome::Node(id) => {
                let mut nodes = self.known_peers();
                nodes.insert(self.identity.id, self.identity.peer());
                nodes.remove(&id);
                Ok((id, nodes))
            }
            _ => Err(Failure::Uncertain),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Channel;

    struct Alone;

    impl Transport for Alone {
        fn channel(&self, _: u64, _: &Peer) -> Box<dyn Channel> {
            Box::new(Alone)
        }
    }

    impl Channel for Alone {
        fn call<'a>(&'a mut self, _: &'a Request, _: Duration) -> BoxFut<'a, Result<Response, TransportError>> {
            Box::pin(async { Err(TransportError::Unreachable("there is nobody else".into())) })
        }
    }

    /// It catches up after a restart just between both looks.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_old_state_is_never_told_with_a_majority() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("r");
        storage::create(&path).unwrap();
        let data = NodeSpec { name: "n1".into(), address: "n1:7000".into(), domain: "a".into(), capacity: Capacity { cpus: 4, memory_mib: 1024 } };
        let n = Node::open(Arc::new(Identity::founder(data)), &path, Arc::new(Alone), Settings::default()).await.unwrap();
        for _ in 0..200 {
            if n.has_quorum() && !n.view.data().nodes.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        n.put_record("a", Some("1".into()), 0).await.unwrap();
        let old = n.view.whole();
        n.put_record("b", Some("1".into()), 0).await.unwrap();
        let new = n.view.whole();
        let told = n.view.at().0;
        // Nothing else looks for a majority from here on.
        let tasks: Vec<_> = n.tasks.lock().unwrap().drain(..).collect();
        for t in tasks {
            t.abort();
            let _ = t.await;
        }

        let look = |state_first: bool| {
            n.view.publish(old.clone());
            n.quorum.lock().unwrap().ok = false;
            let (weak, new) = (Arc::downgrade(&n), new.clone());
            let catches_up = move || {
                let n = weak.upgrade().unwrap();
                n.view.publish(new.clone());
                n.quorum.lock().unwrap().ok = true;
            };
            *n.between.lock().unwrap() = (state_first, Box::new(catches_up));
            let s = n.shared();
            (s.status.quorum, s.applied)
        };
        let (quorum, applied) = look(true);
        assert!(quorum && applied < told, "it proves nothing: {quorum} {applied}");
        let (quorum, applied) = look(false);
        assert!(!quorum || applied >= told, "it told {applied} as sure, and had told {told}");
        *n.between.lock().unwrap() = (false, Box::new(|| {}));
        let s = n.shared();
        assert!(s.status.quorum && s.applied == told);
    }
}
