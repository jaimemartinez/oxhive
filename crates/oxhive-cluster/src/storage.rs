//! Vote, log and state machine in redb. Every write ends with an fsync before
//! answering (`Durability::Immediate`, redb's default).
//!
//! The state is only saved with the snapshot of the log, before the log is cut and when the node closes: what comes after is in the log,
//! which a majority has on disk before anybody is answered. After a crash it is worked out again up to the last entry that was known to be
//! agreed. An earlier version does the same with what it is told by the leader.

use crate::model::{Alone, Command, Data, LogName, Outcome, Peer, Types};
use crate::clock::{Moment, now};
use crate::pace::Pace;
use crate::truth::{self, Watch};
use futures_util::{Stream, StreamExt};
use openraft::alias::{EntryOf, LogIdOf, SnapshotMetaOf, SnapshotOf, StoredMembershipOf, VoteOf};
use openraft::storage::{EntryResponder, IOFlushed, RaftLogStorage, RaftStateMachine};
use openraft::vote::RaftLeaderId;
use openraft::{EntryPayload, LogState, OptionalSend, RaftLogReader, RaftSnapshotBuilder};
use redb::{Database, ReadTransaction, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Debug;
use std::io;
use std::ops::{Bound, RangeBounds};
use std::path::Path;
use std::sync::{Arc, Mutex};

const LOG: TableDefinition<u64, &[u8]> = TableDefinition::new("log");
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const VOTE: &str = "vote";
const PURGED: &str = "purged";
const MACHINE: &str = "machine";
/// The last entry known to be agreed when the log was last written.
const COMMITTED: &str = "committed";
const SNAPSHOT: &str = "snapshot";
/// More than the lost nodes agree in any time that they may be cut off.
const FAR: u64 = 1_000_000_000;

fn err(e: impl Into<redb::Error>) -> io::Error {
    io::Error::other(e.into())
}

fn read_meta<T: DeserializeOwned>(tx: &ReadTransaction, key: &str) -> io::Result<Option<T>> {
    let table = tx.open_table(META).map_err(err)?;
    let value = table.get(key).map_err(err)?;
    Ok(value.map(|v| serde_json::from_slice(v.value())).transpose()?)
}

fn write_meta<T: Serialize>(tx: &WriteTransaction, key: &str, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    tx.open_table(META).map_err(err)?.insert(key, bytes.as_slice()).map_err(err)?;
    Ok(())
}

/// In this order: what is written when the database is closed is also heard.
struct Watched {
    db: Database,
    watch: Watch,
}

impl std::ops::Deref for Watched {
    type Target = Database;

    fn deref(&self) -> &Database {
        &self.db
    }
}

#[derive(Clone)]
struct Disk {
    db: Arc<Watched>,
    pace: Arc<Pace>,
    view: View,
    marks: Arc<Mutex<Marks>>,
}

#[derive(Default)]
struct Marks {
    committed: Option<LogIdOf<Types>>,
    /// The last entry in the state that is saved.
    saved: Option<LogIdOf<Types>>,
    /// The last one of the log when it was opened. Whatever this node had ever said came from there.
    opened: Option<LogIdOf<Types>>,
    /// The suite of openraft cuts logs of which nothing was ever applied, which openraft itself does not do.
    #[cfg(test)]
    only_log: bool,
}

impl Disk {
    /// Saves the state unless a newer one is there already, which the log may count on.
    async fn save(&self, state: OnDisk, more: impl FnOnce(&WriteTransaction) -> io::Result<()> + Send + 'static) -> io::Result<()> {
        let (applied, marks) = (state.applied, self.marks.clone());
        write_tx(self, move |tx| {
            if applied > marks.lock().unwrap().saved {
                write_meta(tx, MACHINE, &state)?;
            }
            more(tx)
        })
        .await?;
        let mut m = self.marks.lock().unwrap();
        m.saved = m.saved.max(applied);
        Ok(())
    }
}

/// Writes on another thread (fsync blocks) and returns once the data is on disk.
async fn write_tx<F>(disk: &Disk, f: F) -> io::Result<()>
where
    F: FnOnce(&WriteTransaction) -> io::Result<()> + Send + 'static,
{
    let Disk { db, pace, .. } = disk.clone();
    tokio::task::spawn_blocking(move || {
        let id = pace.write_begins();
        let r = db.begin_write().map_err(err).and_then(|tx| {
            f(&tx)?;
            tx.commit().map_err(err)
        });
        pace.write_ends(id);
        if let Err(e) = &r && of_the_drive(e) {
            db.watch.failed(e);
        }
        r
    })
    .await
    .map_err(io::Error::other)?
}

fn of_the_drive(e: &io::Error) -> bool {
    matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(redb::Error::Io(_) | redb::Error::PreviousIo))
}

/// With the node off. It reads and writes with the same care as when it runs.
fn apart<T>(path: &Path, what: impl FnOnce(&Database) -> io::Result<T>) -> io::Result<T> {
    let watch = truth::check(path)?;
    let all = Watched { db: Database::open(path).map_err(err)?, watch };
    let done = what(&all);
    if let Err(e) = &done && of_the_drive(e) {
        all.watch.failed(e);
    }
    done
}

const DAMAGED: &str = "the cluster database of this node is damaged, and going back further would forget what this node has \
promised to the others. Machines without high availability go on running. Protected ones stop here and start on another node if the rest \
has a majority. If the cluster has other nodes, remove this one on the page of another, then move this folder somewhere else, and join \
again with an invite: it may have the same name and address. If the other nodes have no majority, see docs/MEMBERS.md. If this node is \
alone, only a copy of this folder brings back what the cluster knew. Do not put an old copy back if there are other nodes: it could split the cluster";

/// Creates the empty database; fails if it already exists.
pub fn create(path: &Path) -> io::Result<()> {
    if path.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "there is already a log in this directory"));
    }
    let db = Database::create(path).map_err(err)?;
    let tx = db.begin_write().map_err(err)?;
    tx.open_table(LOG).map_err(err)?;
    tx.open_table(META).map_err(err)?;
    tx.commit().map_err(err)
}

fn log_id(term: u64, node: u64, index: u64) -> LogIdOf<Types> {
    let v = VoteOf::<Types>::new(term, node);
    LogIdOf::<Types>::new(v.leader_id.to_committed(), index)
}

/// The state of a node that is the only member, as if it had received it from another: any version reads it. The log goes on from there.
fn only_member(tx: &WriteTransaction, last: LogIdOf<Types>, term: u64, id: u64, peer: Peer, data: Data) -> io::Result<()> {
    let membership = StoredMembershipOf::<Types>::new(Some(last), BTreeMap::from([(id, peer)]).into());
    let meta = SnapshotMetaOf::<Types> { last_log_id: Some(last), last_membership: membership.clone() };
    write_meta(tx, VOTE, &VoteOf::<Types>::new(term, id))?;
    write_meta(tx, PURGED, &last)?;
    write_meta(tx, SNAPSHOT, &Stored { meta, data: data.clone() })?;
    write_meta(tx, MACHINE, &OnDisk { applied: Some(last), membership, data })?;
    tx.open_table(LOG).map_err(err)?.retain(|_, _| false).map_err(err)
}

/// The log of a new cluster, whose first number is above `index`.
pub fn create_above(path: &Path, index: u64, id: u64, peer: Peer) -> io::Result<()> {
    create(path)?;
    apart(path, |db| {
        let tx = db.begin_write().map_err(err)?;
        only_member(&tx, log_id(1, id, index), 1, id, peer, Data::default())?;
        tx.commit().map_err(err)
    })
}

/// What a node that is off has, with what it does not know whether it was agreed: `applied` and the state.
pub fn last_known(path: &Path) -> io::Result<(u64, Data)> {
    let (_, m) = apart(path, |db| tail(&db.begin_read().map_err(err)?))?;
    Ok((m.applied.map_or(0, |l| l.index), m.data))
}

fn tail(tx: &ReadTransaction) -> io::Result<(u64, OnDisk)> {
    let mut m: OnDisk = read_meta(tx, MACHINE)?.unwrap_or_default();
    let vote: Option<VoteOf<Types>> = read_meta(tx, VOTE)?;
    let from = m.applied.map_or(0, |l| l.index + 1);
    for row in tx.open_table(LOG).map_err(err)?.range(from..).map_err(err)? {
        m.step(&serde_json::from_slice(row.map_err(err)?.1.value())?);
    }
    Ok((vote.map_or(0, |v| v.leader_id.term), m))
}

/// The node of this log is from now on the only member. The others count as removed, and the log goes on above `above` and above
/// anything they may have written.
pub fn go_on_alone(path: &Path, id: u64, peer: Peer, above: u64, by: &str, at: u64) -> io::Result<()> {
    apart(path, |db| {
        let (term, mut m) = tail(&db.begin_read().map_err(err)?)?;
        let index = above.max(m.applied.map_or(0, |l| l.index) + FAR);
        let lost: Vec<u64> = m.data.present().into_keys().filter(|n| *n != id).collect();
        let voters = BTreeSet::from([id]);
        if !lost.is_empty() {
            for node in &lost {
                m.data.apply(index, &Command::Maintenance { node: *node, active: true }, &voters);
            }
            let remove = m.data.remove_all(&lost, by, at).ok_or_else(|| io::Error::other("its list of nodes is damaged"))?;
            if let Outcome::Rejection(r) = m.data.apply(index, &remove, &voters) {
                return Err(io::Error::other(r.message));
            }
        }
        let name = m.data.name_log(&LogName::new(Some(Alone { by: by.into(), at })));
        if let Outcome::Rejection(r) = m.data.apply(index, &name, &voters) {
            return Err(io::Error::other(r.message));
        }
        let tx = db.begin_write().map_err(err)?;
        only_member(&tx, log_id(term + 1, id, index), term + 1, id, peer, m.data)?;
        tx.commit().map_err(err)
    })
}

/// Opens an existing database. Never creates it: a voter that forgets its vote can split the cluster.
pub fn open(path: &Path) -> io::Result<(LogStore, StateMachine)> {
    let watch = truth::check(path)?;
    // A damaged one may also make redb panic.
    let read = std::panic::catch_unwind(|| {
        let db = Database::open(path).map_err(err)?;
        let tx = db.begin_read().map_err(err)?;
        let machine: OnDisk = read_meta(&tx, MACHINE)?.unwrap_or_default();
        let last = tx.open_table(LOG).map_err(err)?.last().map_err(err)?.map(|(_, v)| serde_json::from_slice::<EntryOf<Types>>(v.value())).transpose()?;
        let opened = last.map(|e| e.log_id).max(machine.applied);
        Ok((db, machine, opened))
    });
    let (db, machine, opened) = match read {
        Ok(Ok(all)) => all,
        Ok(Err(e)) if of_the_drive(&e) || matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(redb::Error::DatabaseAlreadyOpen)) => return Err(e),
        Ok(Err(e)) => return Err(io::Error::other(format!("{DAMAGED} ({e})"))),
        Err(_) => return Err(io::Error::other(DAMAGED)),
    };
    let marks = Arc::new(Mutex::new(Marks {
        committed: None,
        saved: machine.applied,
        opened,
        #[cfg(test)]
        only_log: false,
    }));
    let mut inner = Inner { disk: machine, seen: HashMap::new() };
    inner.note_seen();
    let view = View(Arc::new(Mutex::new(inner)));
    let disk = Disk { db: Arc::new(Watched { db, watch }), pace: Default::default(), view: view.clone(), marks };
    Ok((LogStore { disk: disk.clone() }, StateMachine { disk, view }))
}

#[derive(Clone)]
pub struct LogStore {
    disk: Disk,
}

impl LogStore {
    pub fn pace(&self) -> Arc<Pace> {
        self.disk.pace.clone()
    }

    /// Whether this node knows at least all that it knew before it was opened. An entry of a later leader says so too: it comes after all
    /// that was agreed, although the last ones of this log were not.
    pub fn is_caught_up(&self) -> bool {
        let opened = self.disk.marks.lock().unwrap().opened;
        self.disk.view.0.lock().unwrap().disk.applied >= opened
    }

    /// Before it closes, so that it starts where it was, also with an earlier version.
    pub async fn keep_state(&self) -> io::Result<()> {
        let state = self.disk.view.0.lock().unwrap().disk.clone();
        if state.applied > self.disk.marks.lock().unwrap().saved { self.disk.save(state, |_| Ok(())).await } else { Ok(()) }
    }

    /// No other write ends until what it returns is dropped, as with a disk that hangs.
    pub(crate) fn hold(&self) -> io::Result<WriteTransaction> {
        self.disk.db.begin_write().map_err(err)
    }
}

impl RaftLogReader<Types> for LogStore {
    async fn try_get_log_entries<RB>(&mut self, range: RB) -> io::Result<Vec<EntryOf<Types>>>
    where
        RB: RangeBounds<u64> + Clone + Debug + OptionalSend,
    {
        let since = match range.start_bound() {
            Bound::Included(i) => *i,
            Bound::Excluded(i) => i + 1,
            Bound::Unbounded => 0,
        };
        let until = match range.end_bound() {
            Bound::Included(i) => i.saturating_add(1),
            Bound::Excluded(i) => *i,
            Bound::Unbounded => u64::MAX,
        };
        if since >= until {
            return Ok(vec![]);
        }
        let tx = self.disk.db.begin_read().map_err(err)?;
        let table = tx.open_table(LOG).map_err(err)?;
        let mut v = vec![];
        for row in table.range(since..until).map_err(err)? {
            v.push(serde_json::from_slice(row.map_err(err)?.1.value())?);
        }
        Ok(v)
    }

    async fn read_vote(&mut self) -> io::Result<Option<VoteOf<Types>>> {
        read_meta(&self.disk.db.begin_read().map_err(err)?, VOTE)
    }
}

impl RaftLogStorage<Types> for LogStore {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> io::Result<LogState<Types>> {
        let tx = self.disk.db.begin_read().map_err(err)?;
        let last_purged_log_id: Option<LogIdOf<Types>> = read_meta(&tx, PURGED)?;
        let table = tx.open_table(LOG).map_err(err)?;
        let last_entry = table.last().map_err(err)?;
        let last_entry: Option<EntryOf<Types>> = last_entry.map(|(_, v)| serde_json::from_slice(v.value())).transpose()?;
        Ok(LogState { last_purged_log_id, last_log_id: last_entry.map(|e| e.log_id).or(last_purged_log_id) })
    }

    async fn get_log_reader(&mut self) -> Self {
        self.clone()
    }

    /// It goes with the next entries: a write of its own would cost as much as they do.
    async fn save_committed(&mut self, committed: Option<LogIdOf<Types>>) -> io::Result<()> {
        self.disk.marks.lock().unwrap().committed = committed;
        Ok(())
    }

    async fn read_committed(&mut self) -> io::Result<Option<LogIdOf<Types>>> {
        let committed = read_meta(&self.disk.db.begin_read().map_err(err)?, COMMITTED)?;
        Ok(committed.min(self.get_log_state().await?.last_log_id))
    }

    async fn save_vote(&mut self, vote: &VoteOf<Types>) -> io::Result<()> {
        let vote = *vote;
        write_tx(&self.disk, move |tx| write_meta(tx, VOTE, &vote)).await?;
        // Consensus waits for this, so it cannot call another election before it is said.
        self.disk.pace.voted(vote.committed);
        Ok(())
    }

    async fn append<I>(&mut self, entries: I, notify: IOFlushed<Types>) -> io::Result<()>
    where
        I: IntoIterator<Item = EntryOf<Types>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let rows = entries
            .into_iter()
            .map(|e| Ok((e.log_id.index, serde_json::to_vec(&e)?)))
            .collect::<io::Result<Vec<_>>>()?;
        let committed = self.disk.marks.lock().unwrap().committed;
        write_tx(&self.disk, move |tx| {
            let mut table = tx.open_table(LOG).map_err(err)?;
            for (i, bytes) in &rows {
                table.insert(i, bytes.as_slice()).map_err(err)?;
            }
            committed.map_or(Ok(()), |c| write_meta(tx, COMMITTED, &c))
        })
        .await?;
        // RULE: it does not return before they are on the disk. Nothing is applied until then, so what was told is always in the log.
        notify.io_completed(Ok(()));
        Ok(())
    }

    async fn truncate_after(&mut self, last: Option<LogIdOf<Types>>) -> io::Result<()> {
        let since = last.map_or(0, |l| l.index + 1);
        write_tx(&self.disk, move |tx| {
            tx.open_table(LOG).map_err(err)?.retain_in(since.., |_, _| false).map_err(err)
        })
        .await
    }

    async fn purge(&mut self, until: LogIdOf<Types>) -> io::Result<()> {
        let cut = move |tx: &WriteTransaction| {
            write_meta(tx, PURGED, &until)?;
            tx.open_table(LOG).map_err(err)?.retain_in(..=until.index, |_, _| false).map_err(err)
        };
        let kept = self.disk.marks.lock().unwrap().saved >= Some(until);
        #[cfg(test)]
        let kept = kept || self.disk.marks.lock().unwrap().only_log;
        if kept {
            return write_tx(&self.disk, cut).await;
        }
        // RULE: the log is never cut beyond the state that is saved. Both at once, or none.
        let state = self.disk.view.0.lock().unwrap().disk.clone();
        if state.applied < Some(until) {
            return Err(io::Error::other("the log cannot be cut beyond what this node has applied"));
        }
        self.disk.save(state, cut).await
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct OnDisk {
    applied: Option<LogIdOf<Types>>,
    membership: StoredMembershipOf<Types>,
    data: Data,
}

impl OnDisk {
    fn step(&mut self, e: &EntryOf<Types>) -> Outcome {
        self.applied = Some(e.log_id);
        match &e.payload {
            EntryPayload::Blank => Outcome::Done,
            EntryPayload::Normal(command) => {
                let voters = self.membership.voter_ids().collect();
                self.data.apply(e.log_id.index, command, &voters)
            }
            EntryPayload::Membership(m) => {
                self.membership = StoredMembershipOf::<Types>::new(Some(e.log_id), m.clone());
                Outcome::Done
            }
        }
    }
}

struct Inner {
    disk: OnDisk,
    /// For each VM, its last renewal and when THIS node saw it. Not stored on disk: after a restart
    /// the count starts from zero, which can only lengthen the wait.
    seen: HashMap<String, (u64, Moment)>,
}

impl Inner {
    fn note_seen(&mut self) {
        let t = now();
        let leases = &self.disk.data.leases;
        self.seen.retain(|vm, (r, _)| leases.get(vm).is_some_and(|c| c.renewed == *r));
        for (vm, c) in leases {
            self.seen.entry(vm.clone()).or_insert((c.renewed, t));
        }
    }
}

/// Local read of the applied state. Works without quorum too.
#[derive(Clone)]
pub struct View(Arc<Mutex<Inner>>);

impl View {
    pub fn data(&self) -> Data {
        self.0.lock().unwrap().disk.data.clone()
    }

    /// The state and the index of the last log entry in it.
    pub fn at(&self) -> (u64, Data) {
        let i = self.0.lock().unwrap();
        (i.disk.applied.map_or(0, |l| l.index), i.disk.data.clone())
    }

    pub fn with<T>(&self, f: impl FnOnce(&Data) -> T) -> T {
        f(&self.0.lock().unwrap().disk.data)
    }

    /// Moment from which the lease may move to another node, and the renewal that proves it.
    pub fn expiry(&self, vm: &str) -> Option<(u64, Moment)> {
        let i = self.0.lock().unwrap();
        let c = i.disk.data.leases.get(vm)?;
        let (renewed, seen) = i.seen.get(vm)?;
        Some((*renewed, seen.plus(c.wait())))
    }

    #[cfg(test)]
    pub(crate) fn whole(&self) -> OnDisk {
        self.0.lock().unwrap().disk.clone()
    }

    pub(crate) fn publish(&self, disk: OnDisk) {
        let mut i = self.0.lock().unwrap();
        i.disk = disk;
        i.note_seen();
    }
}

pub struct StateMachine {
    disk: Disk,
    pub view: View,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    meta: SnapshotMetaOf<Types>,
    data: Data,
}

pub struct SnapshotMaker {
    disk: Disk,
    state: OnDisk,
}

impl RaftSnapshotBuilder<Types> for SnapshotMaker {
    type SnapshotData = Data;

    async fn build_snapshot(&mut self) -> io::Result<SnapshotOf<Types, Data>> {
        let meta = SnapshotMetaOf::<Types> {
            last_log_id: self.state.applied,
            last_membership: self.state.membership.clone(),
        };
        let g = Stored { meta: meta.clone(), data: self.state.data.clone() };
        self.disk.save(self.state.clone(), move |tx| write_meta(tx, SNAPSHOT, &g)).await?;
        Ok(SnapshotOf::<Types, Data> { meta, snapshot: self.state.data.clone() })
    }
}

impl RaftStateMachine<Types> for StateMachine {
    type SnapshotData = Data;
    type SnapshotBuilder = SnapshotMaker;

    async fn applied_state(&mut self) -> io::Result<(Option<LogIdOf<Types>>, StoredMembershipOf<Types>)> {
        let i = self.view.0.lock().unwrap();
        Ok((i.disk.applied, i.disk.membership.clone()))
    }

    async fn apply<S>(&mut self, mut entries: S) -> io::Result<()>
    where
        S: Stream<Item = io::Result<EntryResponder<Types>>> + Unpin + OptionalSend,
    {
        let mut new_state = self.view.0.lock().unwrap().disk.clone();
        let mut replies = vec![];
        while let Some(entry) = entries.next().await {
            let (e, responder) = entry?;
            let outcome = new_state.step(&e);
            replies.extend(responder.map(|r| (r, outcome)));
        }
        // Visible first, and only then answer. The log keeps it.
        self.view.publish(new_state);
        for (r, outcome) in replies {
            r.send(outcome);
        }
        Ok(())
    }

    async fn get_snapshot_builder(&mut self) -> SnapshotMaker {
        SnapshotMaker { disk: self.disk.clone(), state: self.view.0.lock().unwrap().disk.clone() }
    }

    async fn install_snapshot(&mut self, meta: &SnapshotMetaOf<Types>, data: Data) -> io::Result<()> {
        let new_state = OnDisk { applied: meta.last_log_id, membership: meta.last_membership.clone(), data };
        let (copy, g) = (new_state.clone(), Stored { meta: meta.clone(), data: new_state.data.clone() });
        // A single transaction: a crash cannot leave it half installed.
        write_tx(&self.disk, move |tx| {
            write_meta(tx, MACHINE, &copy)?;
            write_meta(tx, SNAPSHOT, &g)
        })
        .await?;
        let mut m = self.disk.marks.lock().unwrap();
        m.saved = new_state.applied;
        drop(m);
        self.view.publish(new_state);
        Ok(())
    }

    async fn get_current_snapshot(&mut self) -> io::Result<Option<SnapshotOf<Types, Data>>> {
        let g: Option<Stored> = read_meta(&self.disk.db.begin_read().map_err(err)?, SNAPSHOT)?;
        Ok(g.map(|g| SnapshotOf::<Types, Data> { meta: g.meta, snapshot: g.data }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Capacity, PublicKey, Lease, NodeSpec, NodeInfo};
    use openraft::StorageError;
    use openraft::storage::RaftLogStorageExt;
    use openraft::testing::log::{ApplicationStoreBuilder, ApplicationSuite, StoreBuilder, Suite};
    use openraft::type_config::TypeConfigExt;
    use tempfile::TempDir;

    struct Factory;

    impl StoreBuilder<Types, LogStore, StateMachine, TempDir> for Factory {
        async fn build(&self) -> Result<(TempDir, LogStore, StateMachine), StorageError<Types>> {
            let d = TempDir::new().unwrap();
            create(&d.path().join("r")).unwrap();
            let (r, m) = open(&d.path().join("r")).unwrap();
            r.disk.marks.lock().unwrap().only_log = true;
            Ok((d, r, m))
        }
    }

    fn entry(i: u64, command: Command) -> EntryOf<Types> {
        let blank: EntryOf<Types> = serde_json::from_value(serde_json::json!({
            "log_id": {"leader_id": {"term": 1, "node_id": 1}, "index": i}, "payload": "Blank"
        }))
        .unwrap();
        EntryOf::<Types> { payload: EntryPayload::Normal(command), ..blank }
    }

    fn node() -> NodeInfo {
        let data = NodeSpec {
            name: "a".into(),
            address: "a:1".into(),
            domain: "d".into(),
            capacity: Capacity { cpus: 1, memory_mib: 2 },
        };
        NodeInfo { id: 1, data, key: PublicKey([1; 32]), maintenance: false }
    }

    /// Puts back the pieces of the first copy in the second, except the first one, where it says which commits there are.
    fn undo(before: &[u8], after: &[u8]) -> Vec<u8> {
        let mut v = after.to_vec();
        for at in (4096..v.len()).step_by(4096) {
            match before.get(at..at + 4096) {
                Some(old) => v[at..at + 4096].copy_from_slice(old),
                None => v[at..].fill(0),
            }
        }
        v
    }

    #[test]
    fn it_goes_back_to_the_last_one_said_and_no_further() {
        let d = TempDir::new().unwrap();
        let (path, copy) = (d.path().join("r"), d.path().join("copy"));
        create(&path).unwrap();
        let (log, machine) = open(&path).unwrap();
        // As a power cut would leave it, with the database open.
        let mut cuts = vec![];
        for i in 0..6u64 {
            let tx = log.disk.db.begin_write().unwrap();
            write_meta(&tx, VOTE, &i).unwrap();
            tx.commit().unwrap();
            cuts.push(std::fs::read(&path).unwrap());
        }
        drop((log, machine));
        let vote = |bytes: &[u8]| {
            std::fs::write(&copy, bytes).unwrap();
            let (log, _) = open(&copy)?;
            read_meta::<u64>(&log.disk.db.begin_read().map_err(err)?, VOTE)
        };
        assert_eq!(vote(&cuts[5]).unwrap(), Some(5));
        // The last one did not reach the drive whole: it was never said.
        assert_eq!(vote(&undo(&cuts[4], &cuts[5])).unwrap(), Some(4));
        let e = vote(&undo(&cuts[3], &cuts[5])).unwrap_err().to_string();
        assert!(e.contains("is damaged") && e.contains("go on running"), "{e}");
        assert!(vote(&cuts[5][..4096]).is_err());
    }

    fn lease(renewed: u64) -> Lease {
        Lease { vm: "v".into(), node: 1, epoch: 2, renewed, duration_ms: 1000 }
    }

    impl ApplicationStoreBuilder<Types, LogStore, StateMachine, TempDir> for Factory {
        type State = Data;

        fn entries(&self) -> Vec<EntryOf<Types>> {
            let n = node();
            vec![
                entry(1, Command::Register { data: n.data, key: n.key }),
                entry(2, Command::Grant { vm: "v".into(), node: 1, duration_ms: 1000, expired: None }),
                entry(3, Command::Renew { vm: "v".into(), node: 1, epoch: 2 }),
                entry(4, Command::Maintenance { node: 1, active: true }),
            ]
        }

        fn expected_responses(&self) -> Vec<Outcome> {
            vec![
                Outcome::Node(1),
                Outcome::Lease(lease(2)),
                Outcome::Lease(lease(3)),
                Outcome::Done,
            ]
        }

        fn expected_state(&self) -> Data {
            Data {
                nodes: [(1, NodeInfo { maintenance: true, ..node() })].into(),
                leases: [("v".into(), lease(3))].into(),
                ..Default::default()
            }
        }

        async fn read_state(&self, m: &mut StateMachine) -> io::Result<Data> {
            Ok(m.view.data())
        }
    }

    #[test]
    fn openraft_storage_suite() {
        Types::run(async { Suite::test_all(Factory).await.unwrap() });
    }

    #[test]
    fn the_log_is_not_cut_beyond_the_state() {
        Types::run(async {
            let d = TempDir::new().unwrap();
            let path = d.path().join("r");
            create(&path).unwrap();
            let (mut log, mut machine) = open(&path).unwrap();
            let all = Factory.entries();
            let id = |n: usize| all[n].log_id;
            log.blocking_append(all.clone()).await.unwrap();
            machine.apply(futures_util::stream::iter(all[..2].iter().map(|e| Ok((e.clone(), None))))).await.unwrap();
            assert!(log.purge(id(2)).await.is_err());
            assert_eq!(log.get_log_state().await.unwrap().last_purged_log_id, None, "nothing was cut");
            // With the log goes the state that it was needed for.
            log.purge(id(1)).await.unwrap();
            let known = machine.view.data();
            drop((log, machine));
            let (mut log, machine) = open(&path).unwrap();
            assert_eq!(log.get_log_state().await.unwrap().last_purged_log_id, Some(id(1)));
            assert_eq!(machine.view.data(), known);
        });
    }

    /// RULE: a module that restarts never tells, as sure, something older than what it had already told. High availability would take
    /// a deadline away by it, and a machine could run twice. If the state were saved before it is told, it would not even tell it.
    #[test]
    fn after_a_crash_it_is_not_sure_until_it_knows_what_it_had_told() {
        Types::run(async {
            let all = Factory.entries();
            for told in 1..=all.len() {
                for closed in [false, true] {
                    let d = TempDir::new().unwrap();
                    let path = d.path().join("r");
                    create(&path).unwrap();
                    let (mut log, mut machine) = open(&path).unwrap();
                    log.blocking_append(all.clone()).await.unwrap();
                    machine.apply(futures_util::stream::iter(all[..told].iter().map(|e| Ok((e.clone(), None))))).await.unwrap();
                    let before = machine.view.at();
                    if closed {
                        log.keep_state().await.unwrap();
                    }
                    drop((log, machine));

                    let (log, mut machine) = open(&path).unwrap();
                    let first = machine.view.at().0;
                    assert_eq!(first, if closed { before.0 } else { 0 }, "only what was saved");
                    for e in &all[first as usize..] {
                        assert!(!log.is_caught_up() || machine.view.at().0 >= before.0, "it is sure of entry {}, and had told {}", machine.view.at().0, before.0);
                        machine.apply(futures_util::stream::iter([Ok((e.clone(), None))])).await.unwrap();
                    }
                    assert!(log.is_caught_up());
                    if told == all.len() {
                        assert_eq!(machine.view.at(), before);
                    }
                }
            }
        });
    }

    #[test]
    fn openraft_application_suite() {
        Types::run(async { ApplicationSuite::test_all(&Factory).await.unwrap() });
    }

    #[test]
    fn never_opens_missing_nor_overwrites_existing() {
        let d = TempDir::new().unwrap();
        let path = d.path().join("r");
        assert!(open(&path).is_err());
        assert!(!path.exists());
        create(&path).unwrap();
        assert!(create(&path).is_err());
    }
}
