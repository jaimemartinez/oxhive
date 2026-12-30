//! Full cluster with a real disk and a simulated network that can be cut at will.

use oxhive_cluster::storage;
use oxhive_cluster::identity::{Identity, generate_keys};
use oxhive_cluster::model::{Capacity, NodeSpec, Peer};
use oxhive_cluster::node::{Settings, Failure, Node};
use oxhive_cluster::transport::{Channel, TransportError, BoxFut, Proposal, Request, Transport, Response};
use oxhive_cluster::clock::{Moment, now};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const S: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

/// A slow computer loses its majority for a moment, and then it says that it does not know: ask again.
async fn certain<T, F: Future<Output = Result<T, Failure>>>(ask: impl Fn() -> F) -> Result<T, Failure> {
    let since = now();
    loop {
        match ask().await {
            Err(Failure::Uncertain | Failure::NoQuorum) if now() < since.plus(20 * S) => sleep(50 * MS).await,
            r => return r,
        }
    }
}

#[derive(Default)]
struct Links {
    nodes: Mutex<HashMap<u64, Weak<Node>>>,
    /// Cut directions (origin, target).
    cuts: Mutex<HashSet<(u64, u64)>>,
    /// Even when cut, lets key queries through.
    allow_queries: Mutex<bool>,
    /// How many renewals are lost from now on, without anybody saying so.
    lose: Mutex<u32>,
    /// Nodes of an earlier version, which do not know of removed nodes.
    old: Mutex<HashSet<u64>>,
}

impl Links {
    fn allows(&self, a: u64, b: u64, p: &Request) -> bool {
        !self.cuts.lock().unwrap().contains(&(a, b))
            || (*self.allow_queries.lock().unwrap() && matches!(p, Request::Knows(_)))
    }

    fn isolate(&self, n: u64) {
        let others: Vec<u64> = self.nodes.lock().unwrap().keys().copied().filter(|o| *o != n).collect();
        self.cuts.lock().unwrap().extend(others.iter().flat_map(|o| [(n, *o), (*o, n)]));
    }

    fn heal(&self) {
        self.cuts.lock().unwrap().clear();
    }
}

struct MemoryTransport(u64, Arc<Links>);

impl Transport for MemoryTransport {
    fn channel(&self, target: u64, _: &Peer) -> Box<dyn Channel> {
        Box::new(MemoryChannel { me: self.0, target, links: self.1.clone() })
    }
}

struct MemoryChannel {
    me: u64,
    target: u64,
    links: Arc<Links>,
}

impl Channel for MemoryChannel {
    fn call<'a>(&'a mut self, p: &'a Request, limit: Duration) -> BoxFut<'a, Result<Response, TransportError>> {
        Box::pin(async move {
            let target = self.links.nodes.lock().unwrap().get(&self.target).and_then(Weak::upgrade);
            let Some(target) = target.filter(|_| self.links.allows(self.me, self.target, p)) else {
                sleep(limit.min(20 * MS)).await;
                return Err(TransportError::Unreachable("cut".into()));
            };
            if self.links.old.lock().unwrap().contains(&self.target) && matches!(p, Request::Version | Request::Removal(_)) {
                return Err(TransportError::NoResponse("closed".into()));
            }
            let lost = matches!(p, Request::Proposal(Proposal::Renew { .. })) && {
                let mut left = self.links.lose.lock().unwrap();
                let lose = *left > 0;
                *left = left.saturating_sub(1);
                lose
            };
            if lost {
                sleep(limit).await;
                return Err(TransportError::NoResponse("lost".into()));
            }
            // Goes through JSON, like the real network, and is not cancelled if the caller gives up.
            let (me, copy) = (self.me, serde_json::from_slice(&serde_json::to_vec(p).unwrap()).unwrap());
            let r = timeout(limit, tokio::spawn(async move { target.handle(me, copy).await })).await;
            match r {
                Ok(Ok(r)) if self.links.allows(self.target, self.me, p) => Ok(r),
                _ => Err(TransportError::NoResponse("lost".into())),
            }
        })
    }
}

struct Cluster {
    dir: TempDir,
    links: Arc<Links>,
    settings: Settings,
    ids: BTreeMap<u64, Arc<Identity>>,
    nodes: BTreeMap<u64, Arc<Node>>,
}

fn data(n: usize) -> NodeSpec {
    NodeSpec {
        name: format!("n{n}"),
        address: format!("n{n}:7000"),
        domain: format!("rack{n}"),
        capacity: Capacity { cpus: 4, memory_mib: 1024 },
    }
}

async fn wait_until(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "not met in time: {what}");
        sleep(20 * MS).await;
    }
}

impl Cluster {
    async fn with(n: usize, snapshot_logs: u64) -> Self {
        let settings = Settings {
            heartbeat: 60 * MS,
            election: (400 * MS, 800 * MS),
            probe_interval: 100 * MS,
            limit: 1500 * MS,
            snapshot_logs,
            doubt: 1500 * MS,
        };
        Self::of(n, settings).await
    }

    async fn of(n: usize, settings: Settings) -> Self {
        let (dir, links) = (tempfile::tempdir().unwrap(), Arc::default());
        let mut b = Self { dir, links, settings, ids: BTreeMap::new(), nodes: BTreeMap::new() };
        b.ids.insert(1, Arc::new(Identity::founder(data(1))));
        storage::create(&b.dir.path().join("1")).unwrap();
        b.start(1).await;
        let one = b.nodes[&1].clone();
        wait_until("the founder registers itself", 10 * S, || one.has_quorum() && !one.status().nodes.is_empty()).await;
        for i in 2..=n {
            b.join(i, 1).await;
        }
        b
    }

    async fn join(&mut self, i: usize, via: u64) -> u64 {
        let (private, public) = generate_keys();
        let (id, seeds) = self.nodes[&via].admit(data(i), public).await.unwrap();
        let psk = self.ids[&1].psk.clone();
        self.ids.insert(id, Arc::new(Identity { id, data: data(i), private, public, psk, seeds }));
        storage::create(&self.dir.path().join(id.to_string())).unwrap();
        self.start(id).await;
        let (n, alive) = (self.nodes[&via].status().nodes.len(), self.nodes.clone());
        wait_until("the new node votes", 15 * S, || alive[&id].voters() == n && alive[&id].has_quorum()).await;
        id
    }

    async fn start(&mut self, id: u64) {
        let transport = Arc::new(MemoryTransport(id, self.links.clone()));
        let path = self.dir.path().join(id.to_string());
        let n = Node::open(self.ids[&id].clone(), &path, transport, self.settings.clone()).await.unwrap();
        self.links.nodes.lock().unwrap().insert(id, Arc::downgrade(&n));
        self.nodes.insert(id, n);
    }

    /// Stops the node and waits for it to let go of its file.
    async fn stop(&mut self, id: u64) {
        self.links.nodes.lock().unwrap().remove(&id);
        self.nodes.remove(&id).unwrap().close().await;
        let path = self.dir.path().join(id.to_string());
        wait_until("the log is released", 10 * S, || storage::open(&path).is_ok()).await;
    }

    fn all(&self) -> Vec<u64> {
        self.nodes.keys().copied().collect()
    }

    fn leader(&self) -> u64 {
        self.nodes.values().find_map(|n| n.status().leader).expect("no leader")
    }

    async fn await_quorum(&self, ids: &[u64]) {
        wait_until("there is quorum", 15 * S, || ids.iter().all(|i| self.nodes[i].has_quorum())).await;
    }
}

fn in_maintenance(n: &Node, id: u64) -> bool {
    n.view().with(|d| d.nodes.get(&id).is_some_and(|n| n.maintenance))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn election_replication_and_restart() {
    let mut b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let leader = b.leader();
    assert!(b.nodes.values().all(|n| n.status().leader == Some(leader)));
    let e = b.nodes[&1].status();
    assert_eq!((e.voters, e.failures_tolerated), (3, 1));
    assert!(e.warnings.is_empty(), "{:?}", e.warnings);

    // A follower writes and everyone sees it; the writer, right away.
    let follower = *ids.iter().find(|i| **i != leader).unwrap();
    b.nodes[&follower].set_maintenance(1, true).await.unwrap();
    assert!(in_maintenance(&b.nodes[&follower], 1));
    wait_until("it replicates", 5 * S, || b.nodes.values().all(|n| in_maintenance(n, 1))).await;
    // A single state: a node in maintenance gets no new leases.
    assert!(matches!(b.nodes[&1].acquire("vm", S).await, Err(Failure::Rejection(_))));
    b.nodes[&follower].set_maintenance(1, false).await.unwrap();
    assert!(matches!(b.nodes[&follower].set_maintenance(999, true).await, Err(Failure::Rejection(_))));

    // Stop everything and recover from disk.
    wait_until("the log has its name, which the leader gives it once", 5 * S, || b.nodes[&follower].view().data().records.contains_key("cluster-log")).await;
    let before = b.nodes[&follower].acquire("vm", 2 * S).await.unwrap();
    let saved = b.nodes[&follower].view().data();
    for i in &ids {
        b.stop(*i).await;
    }
    let restarted = now();
    for i in &ids {
        b.start(*i).await;
    }
    assert!(!b.nodes[&follower].view().data().nodes.is_empty(), "reads work before there is quorum");
    b.await_quorum(&ids).await;
    let t = Instant::now();
    while let Some((i, n)) = b.nodes.iter().find(|(_, n)| n.view().data() != saved) {
        assert!(t.elapsed() < 5 * S, "node {i} has another state: {:?}, and before it was {saved:?}. {:?}", n.view().data(), n.status());
        sleep(20 * MS).await;
    }

    // After a restart nobody knows how much was left: the full term must be waited out.
    let other = *ids.iter().find(|i| **i != follower).unwrap();
    let new_lease = loop {
        match b.nodes[&other].acquire("vm", S).await {
            Ok(p) => break p,
            Err(_) => sleep(50 * MS).await,
        }
        assert!(now().until(restarted.plus(20 * S)) > Duration::ZERO, "never handed over");
    };
    assert!(now() >= restarted.plus(2500 * MS), "handed over too early");
    assert!(new_lease.epoch > before.epoch);
    let renewed = certain(|| b.nodes[&follower].renew("vm", before.epoch)).await;
    assert!(matches!(renewed, Err(Failure::Rejection(_))), "{renewed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn minority_reads_but_neither_writes_nor_grants() {
    let b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    // The hard case: the isolated node is the leader.
    let alone = b.leader();
    let rest: Vec<u64> = ids.iter().copied().filter(|i| *i != alone).collect();
    let n = &b.nodes[&alone];
    let c = n.acquire("own", 2 * S).await.unwrap();
    b.links.isolate(alone);

    let t = Instant::now();
    assert!(n.set_maintenance(1, true).await.is_err());
    assert!(t.elapsed() < 3 * S, "must fail soon");
    wait_until("the loss of quorum is noticed", 5 * S, || !n.has_quorum()).await;
    sleep(1600 * MS).await;
    let t = Instant::now();
    assert_eq!(n.acquire("new", S).await.unwrap_err(), Failure::NoQuorum);
    assert!(n.renew("own", c.epoch).await.is_err());
    assert!(t.elapsed() < 200 * MS, "right away once quorum is known to be lost");
    let e = n.status();
    assert!(!e.quorum && e.leader.is_none() && e.nodes.len() == 3 && e.leases.len() == 1);

    b.await_quorum(&rest).await;
    b.nodes[&rest[0]].set_maintenance(rest[1], true).await.unwrap();
    assert!(!in_maintenance(n, rest[1]));
    b.links.heal();
    b.await_quorum(&ids).await;
    wait_until("it catches up", 5 * S, || in_maintenance(n, rest[1])).await;
    // What the minority attempted does not show up afterwards.
    assert!(n.view().with(|d| !d.leases.contains_key("new")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_voters_warn_and_tolerate_no_failures() {
    let b = Cluster::with(2, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let e = b.nodes[&1].status();
    assert_eq!(e.failures_tolerated, 0);
    assert!(e.warnings.iter().any(|a| a.contains("2 voters tolerate no failures")), "{:?}", e.warnings);
    b.links.isolate(1);
    wait_until("neither has quorum", 5 * S, || b.nodes.values().all(|n| !n.has_quorum())).await;
    assert!(b.nodes.values().all(|n| n.status().nodes.len() == 2));
}

/// One that burnt is taken out, the majority is that of the others, and it is told if it comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_node_is_removed_and_comes_back() {
    let mut b = Cluster::with(3, 1000).await;
    let ids = b.all();
    let (one, two, three) = (ids[0], ids[1], ids[2]);
    b.await_quorum(&ids).await;
    let of_three = format!("ha-node-{three}");
    certain(|| b.nodes[&three].put_record(&of_three, Some("x".into()), 0)).await.unwrap();
    let lease = certain(|| b.nodes[&three].acquire("ha-vm-1", 3 * S)).await.unwrap();
    // It has machines, so while it answers it has to be emptied.
    let refused = |r: Result<(), Failure>| match r {
        Err(Failure::Rejection(r)) => r.message,
        r => panic!("{r:?}"),
    };
    assert!(refused(b.nodes[&one].remove(three, "ana").await).contains("emptied"));
    let off = now();
    b.stop(three).await;
    b.await_quorum(&[one, two]).await;
    let r = certain(|| b.nodes[&two].removal(one)).await.unwrap();
    assert!(r.refused.unwrap().contains("not a majority") && r.off == ["n3"]);
    let r = certain(|| b.nodes[&two].removal(three)).await.unwrap();
    assert_eq!((r.votes, r.votes_after, r.answering, r.refused), (3, 2, 2, None));
    certain(|| b.nodes[&two].remove(three, "ana")).await.unwrap();
    certain(|| b.nodes[&one].remove(three, "ana")).await.expect("twice is the same");
    wait_until("it does not vote", 10 * S, || [one, two].iter().all(|n| b.nodes[n].voters() == 2)).await;
    let s = b.nodes[&one].status();
    assert_eq!((s.nodes.len(), s.gone.len(), s.gone[0].by.as_str()), (2, 1, "ana"));
    wait_until("what was written of it is gone", 10 * S, || b.nodes[&one].shared().records.keys().eq(["cluster-log", "cluster-removed"])).await;
    // Its machine waits for its lease as always.
    let taken = loop {
        match b.nodes[&one].acquire("ha-vm-1", 3 * S).await {
            Ok(l) => break l,
            Err(_) => sleep(50 * MS).await,
        }
    };
    assert!(taken.epoch > lease.epoch && off.until(now()) >= S, "{:?}", off.until(now()));

    b.start(three).await;
    wait_until("it learns it", 15 * S, || b.nodes[&three].status().removed.is_some()).await;
    assert!(!b.nodes[&three].has_quorum());
    assert!(refused(b.nodes[&three].acquire("ha-vm-2", 3 * S).await.map(|_| ())).contains("removed from the cluster by ana"));
    b.stop(three).await;
    b.start(three).await;
    assert!(b.nodes[&three].status().removed.is_some(), "also after a restart");
    // Again, as a new one with the same name.
    b.stop(three).await;
    let id = b.join(3, one).await;
    assert!(id > three && b.nodes[&one].voters() == 3);
    assert_eq!(b.nodes[&one].status().nodes.iter().filter(|n| n.info.data.name == "n3").count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_leader_removes_itself_but_not_with_an_old_one() {
    let b = Cluster::with(4, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let leader = b.leader();
    let another = *ids.iter().find(|n| **n != leader).unwrap();
    b.links.old.lock().unwrap().insert(another);
    let r = certain(|| b.nodes[&leader].removal(leader)).await.unwrap();
    assert!(r.refused.unwrap().contains("earlier version"));
    b.links.old.lock().unwrap().clear();
    certain(|| b.nodes[&leader].remove(leader, "ana")).await.unwrap();
    let left: Vec<u64> = ids.iter().copied().filter(|n| *n != leader).collect();
    wait_until("another one leads", 15 * S, || left.iter().all(|n| b.nodes[n].voters() == 3 && b.nodes[n].has_quorum() && b.nodes[n].status().leader != Some(leader))).await;
    wait_until("it knows", 15 * S, || b.nodes[&leader].status().removed.is_some()).await;
    // Two at once: whatever happens, one that votes and answers is left.
    let _ = tokio::join!(b.nodes[&left[0]].remove(left[0], "ana"), b.nodes[&left[1]].remove(left[1], "luis"));
    wait_until("the last one goes on", 20 * S, || b.nodes[&left[2]].has_quorum()).await;
}

/// Two of three burnt. The one that is left goes on, above any number of before, and the others learn it if they come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_goes_on_alone() {
    let mut b = Cluster::with(3, 1000).await;
    let ids = b.all();
    let (one, two, three) = (ids[0], ids[1], ids[2]);
    b.await_quorum(&ids).await;
    let old = certain(|| b.nodes[&two].acquire("ha-vm-1", 2 * S)).await.unwrap();
    certain(|| b.nodes[&two].put_record("ha-vm-1", Some("x".into()), 0)).await.unwrap();
    wait_until("it has it", 5 * S, || b.nodes[&three].shared().records.contains_key("ha-vm-1")).await;
    for n in ids {
        b.stop(n).await;
    }
    storage::go_on_alone(&b.dir.path().join(three.to_string()), three, b.ids[&three].peer(), old.epoch + 5_000_000_000, "n3", 7).unwrap();
    b.start(three).await;
    b.await_quorum(&[three]).await;
    let s = b.nodes[&three].status();
    assert_eq!((s.voters, s.nodes.len(), s.gone.len()), (1, 1, 2));
    assert_eq!(b.nodes[&three].shared().records["ha-vm-1"].value, "x");
    let new = loop {
        match b.nodes[&three].acquire("ha-vm-1", 2 * S).await {
            Ok(l) => break l,
            Err(_) => sleep(50 * MS).await,
        }
    };
    assert!(new.epoch > old.epoch + 5_000_000_000);
    // The two others were only off, and between them they have a majority of before.
    b.start(one).await;
    b.start(two).await;
    wait_until("they learn it", 20 * S, || [one, two].iter().all(|n| b.nodes[n].status().removed.is_some() && !b.nodes[n].has_quorum())).await;
    assert!(b.nodes[&three].has_quorum() && b.nodes[&three].status().removed.is_none());
    b.stop(one).await;
    let id = b.join(1, three).await;
    assert!(id > new.epoch && b.nodes[&id].shared().records["ha-vm-1"].value == "x");
}

/// What it stands is counted with the ones that answer, whoever is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn says_what_it_stands_now() {
    let mut b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let said = |n: &Node| {
        let s = n.status();
        (s.failures_tolerated, s.failures_tolerated_with_all, s.missing)
    };
    wait_until("all answer", 5 * S, || b.nodes.values().all(|n| said(n) == (1, 1, vec![]))).await;
    // A follower, so that the leader and the other follower are asked.
    let leader = b.leader();
    let off = *ids.iter().rfind(|i| **i != leader).unwrap();
    let name = b.ids[&off].data.name.clone();
    b.stop(off).await;
    wait_until("one is missing", 10 * S, || b.nodes.values().all(|n| said(n) == (0, 1, vec![name.clone()]))).await;
    assert!(b.nodes.values().all(|n| n.status().warnings.iter().any(|w| w.contains(&name) && w.contains("The next failure"))));
    b.start(off).await;
    wait_until("it is back", 10 * S, || b.nodes.values().all(|n| said(n) == (1, 1, vec![]) && n.status().warnings.is_empty())).await;
    b.links.isolate(off);
    wait_until("alone it stands nothing", 10 * S, || said(&b.nodes[&off]).0 == 0 && said(&b.nodes[&off]).2.len() == 2).await;
}

/// Period during which a node believed it was the owner.
#[derive(Debug)]
struct Span {
    epoch: u64,
    node: u64,
    since: Moment,
    until: Moment,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_two_owners_under_partitions() {
    let b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let spans = Arc::new(Mutex::new(Vec::<Span>::new()));
    let mut tasks = vec![];
    for (id, n) in b.nodes.clone() {
        let spans = spans.clone();
        tasks.push(tokio::spawn(async move {
            let mut mine: Option<u64> = None;
            loop {
                let r = match mine {
                    Some(e) => n.renew("vm", e).await,
                    // The leader does not compete: if it were the owner, isolating it would make the election
                    // outlast the lease and hide a premature handover.
                    None if n.status().leader == Some(id) => {
                        sleep(50 * MS).await;
                        continue;
                    }
                    None => n.acquire("vm", S).await,
                };
                let since = now();
                match r {
                    Ok(p) => {
                        mine = Some(p.epoch);
                        let until = since.plus(Duration::from_millis(p.valid_ms));
                        spans.lock().unwrap().push(Span { epoch: p.epoch, node: id, since, until });
                    }
                    Err(Failure::Rejection(_)) => mine = None,
                    Err(_) => {}
                }
                sleep(100 * MS).await;
            }
        }));
    }
    // Isolate the holder (for a long or short while) or the leader.
    for round in 0..5 {
        wait_until("someone holds it", 10 * S, || {
            spans.lock().unwrap().last().is_some_and(|t| t.until > now())
        })
        .await;
        let owner = spans.lock().unwrap().last().unwrap().node;
        b.links.isolate(if round == 4 { b.leader() } else { owner });
        sleep(if round % 2 == 0 { 2500 * MS } else { 700 * MS }).await;
        b.links.heal();
        sleep(500 * MS).await;
    }
    for t in &tasks {
        t.abort();
    }
    let mut spans = std::mem::take(&mut *spans.lock().unwrap());
    spans.sort_by_key(|t| (t.epoch, t.since));
    let mut changes = 0;
    for (i, t) in spans.iter().enumerate() {
        for u in spans[i + 1..].iter().filter(|u| u.node != t.node) {
            assert_ne!(t.epoch, u.epoch);
            assert!(u.since >= t.until, "two owners at once: {t:?} and {u:?}");
        }
        changes += usize::from(i > 0 && spans[i - 1].node != t.node);
    }
    assert!(changes >= 2, "the test caused no change of owner: {changes}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_renewal_does_not_hold_up_the_next() {
    let b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let leader = b.leader();
    let n = b.nodes[ids.iter().find(|i| **i != leader).unwrap()].clone();
    let lease = certain(|| n.acquire("vm", 60 * S)).await.unwrap();
    *b.links.lose.lock().unwrap() = 1;
    let since = Instant::now();
    let first = tokio::spawn({
        let n = n.clone();
        async move { n.renew("vm", lease.epoch).await }
    });
    wait_until("the first is lost", 5 * S, || *b.links.lose.lock().unwrap() == 0).await;
    certain(|| n.renew("vm", lease.epoch)).await.unwrap();
    assert!(!first.is_finished() || since.elapsed() > S, "it waited for the first");
    // Given back, it stays so.
    n.release("vm", lease.epoch).await.unwrap();
    assert!(first.await.unwrap().is_err() && n.view().with(|d| !d.leases.contains_key("vm")));
}

/// With the times of a real cluster. A disk that hangs gives no error, so nothing says that it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leader_whose_disk_hangs_gives_way() {
    for quiet in [0, 6] {
        let b = Cluster::of(3, Settings::default()).await;
        let ids = b.all();
        b.await_quorum(&ids).await;
        let old = b.leader();
        let others: Vec<_> = ids.iter().filter(|i| **i != old).map(|i| b.nodes[i].clone()).collect();
        let mut held = vec![];
        for (i, n) in others.iter().enumerate() {
            let vm = format!("vm{i}");
            let epoch = certain(|| n.acquire(&vm, 20 * S)).await.unwrap().epoch;
            held.push((n.clone(), vm, epoch));
        }
        let hung = b.nodes[&old].hang_disk().unwrap();
        // Nobody writes for a while, and then as always.
        sleep(quiet * S).await;
        let since = Instant::now();
        let renew = held.into_iter().map(|(n, vm, epoch)| {
            tokio::spawn(async move {
                let (mut last, mut longest) = (since, Duration::ZERO);
                while since.elapsed() < 25 * S {
                    if n.renew(&vm, epoch).await.is_ok() {
                        longest = longest.max(last.elapsed());
                        last = Instant::now();
                    }
                    sleep(500 * MS).await;
                }
                longest.max(last.elapsed())
            })
        });
        let mut longest = vec![];
        for r in renew.collect::<Vec<_>>() {
            longest.push(r.await.unwrap());
        }
        let new = others[0].metrics().current_leader;
        println!("quiet for {quiet} s: leader {old}, then {new:?}; the others did not renew for {longest:?}");
        assert!(new.is_some_and(|n| n != old), "{new:?}");
        // A machine is stopped 17 s after its last renewal.
        assert!(longest.iter().all(|l| *l < 12 * S), "{longest:?}");
        let written = others[0].view().at().0;
        drop(hung);
        wait_until("it catches up", 15 * S, || b.nodes[&old].view().at().0 >= written).await;
    }
}

/// What it asks for goes through the leader. What it reads is from before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_follower_whose_disk_hangs_renews_and_reads_nothing_new() {
    let b = Cluster::of(3, Settings::default()).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let leader = b.leader();
    let n = b.nodes[ids.iter().find(|i| **i != leader).unwrap()].clone();
    let epoch = certain(|| n.acquire("vm", 20 * S)).await.unwrap().epoch;
    let hung = n.hang_disk().unwrap();
    let (before, since) = (n.view().at().0, Instant::now());
    let (mut renewed, mut last) = (0, since);
    while since.elapsed() < 30 * S {
        if n.renew("vm", epoch).await.is_ok() {
            (renewed, last) = (renewed + 1, Instant::now());
        }
        sleep(500 * MS).await;
    }
    let (read, written) = (n.view().at().0, b.nodes[&leader].view().at().0);
    println!("{renewed} renewals, the last one after {:?}; it reads {read} and there are {written}", last - since);
    assert!(renewed > 5 && last - since > 20 * S && read == before && written > read);
    drop(hung);
    wait_until("it catches up", 15 * S, || n.view().at().0 >= written).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn release_hands_over_at_once_and_only_by_the_owner() {
    let b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let (x, y) = (&b.nodes[&ids[1]], &b.nodes[&ids[2]]);
    let a = x.acquire("vm", 60 * S).await.unwrap();
    assert!(a.valid_ms <= a.duration_ms && a.valid_ms > 50_000);
    let Err(Failure::Rejection(r)) = y.acquire("vm", S).await else { panic!("double lease") };
    assert!(r.message.contains("will be free"), "{}", r.message);
    assert!(y.release("vm", a.epoch).await.is_err());
    assert!(x.release("vm", a.epoch + 1).await.is_err());
    x.release("vm", a.epoch).await.unwrap();
    assert!(x.renew("vm", a.epoch).await.is_err());
    assert!(y.acquire("vm", S).await.unwrap().epoch > a.epoch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lagging_node_receives_a_snapshot() {
    let b = Cluster::with(3, 20).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let leader = b.leader();
    let lagging = *ids.iter().find(|i| **i != leader).unwrap();
    b.links.isolate(lagging);
    let last = b.nodes[&lagging].metrics().last_log_index.unwrap();
    for i in 0..60 {
        certain(|| b.nodes[&leader].set_maintenance(leader, i % 2 == 0)).await.unwrap();
    }
    b.nodes[&leader].set_maintenance(lagging, true).await.unwrap();
    let purged = || b.nodes[&leader].metrics().purged.map_or(0, |l| l.index);
    wait_until("the log it would need is purged", 10 * S, || purged() > last).await;
    b.links.heal();
    wait_until("it catches up", 10 * S, || in_maintenance(&b.nodes[&lagging], lagging)).await;
    assert_eq!(b.nodes[&lagging].view().data(), b.nodes[&leader].view().data());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recognizes_a_node_that_joined_in_its_absence() {
    let mut b = Cluster::with(3, 1000).await;
    let ids = b.all();
    b.await_quorum(&ids).await;
    let absent = ids[2];
    b.links.isolate(absent);
    b.await_quorum(&ids[..2]).await;
    let new_node = b.join(4, ids[0]).await;
    b.links.cuts.lock().unwrap().extend([(absent, new_node), (new_node, absent)]);
    let key = b.ids[&new_node].public;
    let n = &b.nodes[&absent];
    assert!(n.view().with(|d| !d.nodes.contains_key(&new_node)));
    assert_eq!(n.identify(key).await, None);
    *b.links.allow_queries.lock().unwrap() = true;
    assert_eq!(n.identify(key).await, Some(new_node));
    assert_eq!(n.identify(generate_keys().1).await, None);
}

// ---- Two nodes and a third vote ----

use oxhive_cluster::third::apart::PROGRAM;
use oxhive_cluster::third::choose::Wanted;
use oxhive_cluster::third::place::Place;
use std::sync::atomic::{AtomicUsize, Ordering};

impl Cluster {
    /// Two nodes that have the same folder, each one by its own path, as if it were a drive.
    async fn with_drive(snapshot_logs: u64) -> Self {
        let _ = PROGRAM.set(env!("CARGO_BIN_EXE_oxhive-cluster").into());
        let b = Self::with(2, snapshot_logs).await;
        std::fs::create_dir(b.drive()).unwrap();
        b.await_quorum(&b.all()).await;
        for id in b.all() {
            b.give_drive(id, None);
        }
        b
    }

    fn drive(&self) -> std::path::PathBuf {
        self.dir.path().join("drive")
    }

    fn give_drive(&self, id: u64, why_not: Option<&str>) {
        let p = Place { mark: "m1".into(), name: "nas".into(), path: self.drive(), why_not: why_not.map(Into::into) };
        self.nodes[&id].set_places(vec![p]).unwrap();
    }

    async fn choose(&self, via: u64) {
        certain(|| self.nodes[&via].choose_third(Wanted::Drive("m1".into()), "test")).await.unwrap();
        self.await_third().await;
    }

    async fn await_third(&self) {
        wait_until("the drive votes and answers everybody", 30 * S, || self.nodes.values().all(|n| n.status().third.is_some_and(|t| t.votes && t.answers && t.sees_other))).await;
    }

    fn votes_in_drive(&self) -> usize {
        std::fs::read_dir(self.drive().join("oxhive-votes")).map_or(0, |d| d.count())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_and_a_drive_stand_the_loss_of_either() {
    let mut b = Cluster::with_drive(1000).await;
    let ids = b.all();
    b.choose(ids[1]).await;
    assert_eq!(b.votes_in_drive(), 1);
    for round in 0..4 {
        // Whoever leads, and whoever does not.
        let leader = b.leader();
        let off = if round % 2 == 0 { leader } else { *ids.iter().find(|i| **i != leader).unwrap() };
        let on = *ids.iter().find(|i| **i != off).unwrap();
        b.stop(off).await;
        let since = Instant::now();
        wait_until("the one that is left goes on", 30 * S, || b.nodes[&on].has_quorum()).await;
        println!("round {round}: {} ms", since.elapsed().as_millis());
        let vm = format!("vm-{round}");
        let deadline = Instant::now() + 20 * S;
        let lease = loop {
            match b.nodes[&on].acquire(&vm, 2 * S).await {
                Ok(l) => break l,
                Err(e) => assert!(Instant::now() < deadline, "{e}"),
            }
            sleep(100 * MS).await;
        };
        certain(|| b.nodes[&on].renew(&vm, lease.epoch)).await.unwrap();
        b.start(off).await;
        b.await_quorum(&ids).await;
        wait_until("what was agreed meanwhile is on both", 20 * S, || b.nodes[&off].view().with(|d| d.leases.contains_key(&vm))).await;
        b.await_third().await;
    }
}

/// The cable between them is cut and the drive is there: one goes on, and only one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_the_cable_cut_only_one_goes_on() {
    let b = Cluster::with_drive(20).await;
    let ids = b.all();
    b.choose(ids[0]).await;
    for round in 0..4 {
        b.links.isolate(ids[0]);
        wait_until("one lost it", 20 * S, || ids.iter().filter(|i| b.nodes[i].has_quorum()).count() == 1).await;
        let (mut owner, mut why, mut after) = (None, BTreeMap::new(), 0);
        let since = Instant::now();
        // Whoever gets it, some time more for the other one. It is given nothing until the leases of the round before have ended.
        while after < 40 {
            for id in &ids {
                match b.nodes[id].acquire(&format!("vm-{round}"), 5 * S).await {
                    Ok(l) => {
                        let before = owner.replace((*id, l.epoch));
                        assert!(before.is_none_or(|(n, _)| n == *id), "two owners: {before:?} and {id}");
                    }
                    Err(e) => _ = why.insert(*id, e.to_string()),
                }
            }
            after += usize::from(owner.is_some());
            assert!(owner.is_some() || since.elapsed() < 20 * S, "nobody could go on: {why:?}");
            sleep(50 * MS).await;
        }
        b.links.heal();
        b.await_quorum(&ids).await;
        b.await_third().await;
    }
}

/// Without the drive, two nodes that hear each other go on, and they say what they lack.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_loss_of_the_drive_stops_nothing() {
    let b = Cluster::with_drive(1000).await;
    let ids = b.all();
    b.choose(ids[0]).await;
    let since = Instant::now();
    let lease = loop {
        match b.nodes[&ids[0]].acquire("vm", 5 * S).await {
            Ok(l) => break l,
            // One that has just begun to lead with the drive alone waits.
            Err(e) => assert!(since.elapsed() < 10 * S, "{e}"),
        }
        sleep(50 * MS).await;
    };
    std::fs::rename(b.drive(), b.dir.path().join("away")).unwrap();
    // A file that is open goes on being that one: a drive that is not there gives errors.
    let votes = b.dir.path().join("away/oxhive-votes");
    let file = std::fs::read_dir(&votes).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&file, b"").unwrap();
    let since = Instant::now();
    while since.elapsed() < 4 * S {
        certain(|| b.nodes[&ids[0]].renew("vm", lease.epoch)).await.unwrap();
        assert!(ids.iter().all(|i| b.nodes[i].has_quorum()));
        sleep(100 * MS).await;
    }
    wait_until("it is said", 30 * S, || ids.iter().all(|i| b.nodes[i].status().warnings.iter().any(|w| w.contains("nas") && w.contains("does not answer")))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn from_two_to_three_and_back_there_are_never_four_votes() {
    let mut b = Cluster::with_drive(1000).await;
    let ids = b.all();
    b.choose(ids[0]).await;
    let most = Arc::new(AtomicUsize::new(0));
    let (seen, n) = (most.clone(), b.nodes[&ids[0]].clone());
    let watch = tokio::spawn(async move {
        loop {
            let v = n.voters();
            seen.fetch_max(v, Ordering::Relaxed);
            sleep(5 * MS).await;
        }
    });
    let three = b.join(3, ids[0]).await;
    wait_until("the drive rests", 20 * S, || b.nodes.values().all(|n| n.status().third.is_some_and(|t| t.rests && !t.votes) && n.voters() == 3)).await;
    b.give_drive(three, None);
    // One of the two of before leaves: the pair is another one, and so is the file.
    b.stop(ids[1]).await;
    b.await_quorum(&[ids[0], three]).await;
    certain(|| b.nodes[&ids[0]].remove(ids[1], "test")).await.unwrap();
    b.await_third().await;
    assert_eq!(b.nodes[&ids[0]].status().third.unwrap().chosen.pair, [ids[0], three]);
    assert_eq!((b.votes_in_drive(), most.load(Ordering::Relaxed)), (1, 3));
    b.stop(three).await;
    wait_until("the one that is left goes on", 30 * S, || b.nodes[&ids[0]].has_quorum()).await;
    watch.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_third_vote_is_refused_with_its_reason() {
    let b = Cluster::with_drive(1000).await;
    let ids = b.all();
    let choose = |mark: &'static str| {
        let n = b.nodes[&ids[0]].clone();
        async move { n.choose_third(Wanted::Drive(mark.into()), "test").await.map_err(|e| e.to_string()) }
    };
    assert!(choose("m2").await.unwrap_err().contains("does not have that location"));
    b.give_drive(ids[1], Some("it is NFS 3"));
    assert!(choose("m1").await.unwrap_err().contains("n2: it is NFS 3"));
    b.give_drive(ids[1], None);
    b.links.old.lock().unwrap().insert(ids[1]);
    assert!(choose("m1").await.unwrap_err().contains("earlier version"));
    b.links.old.lock().unwrap().clear();
    // Two folders that say to be the same one.
    let other = b.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    b.nodes[&ids[1]].set_places(vec![Place { mark: "m1".into(), name: "nas".into(), path: other, why_not: None }]).unwrap();
    assert!(choose("m1").await.unwrap_err().contains("n2 cannot use it"));
    assert_eq!((b.votes_in_drive(), b.nodes[&ids[0]].status().third.is_none()), (0, true));
    b.give_drive(ids[1], None);
    b.choose(ids[0]).await;
    certain(|| b.nodes[&ids[1]].no_third()).await.unwrap();
    wait_until("two votes are left", 20 * S, || ids.iter().all(|i| b.nodes[i].voters() == 2 && b.nodes[i].status().third.is_none())).await;
    assert_eq!(b.votes_in_drive(), 0);
}
