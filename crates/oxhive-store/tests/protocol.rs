//! Single replicas, repairs and explained status.

use oxhive_store::engine::{Config as EngineConfig, Engine, Format};
use oxhive_store::proto::{Item, Lease, NodeId, Request, Response, Transport};
use oxhive_store::replica::Replica;
use oxhive_store::sim::{Chaos, NetConfig, Rng, SimDisk, SimEndpoint, SimNet};
use oxhive_store::writer::{Config, EPOCH_STEP, Error, Health, Step, Throttle, Writer};
use oxhive_store::{BLOCK, Key};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn replica(seed: u64, mode: Format) -> Replica {
    let disk = SimDisk::new(seed);
    Engine::format(Box::new(disk.clone()), mode).unwrap();
    Replica::new(Engine::open(Box::new(disk), EngineConfig::default()).unwrap())
}

fn config(epoch: u64, nodes: &[NodeId]) -> Config {
    Config {
        vol: 1,
        blocks: 100,
        epoch,
        nonce: epoch * 100,
        nodes: nodes.iter().copied().collect(),
        timeout: ms(2000),
        retry: ms(300),
        guard: None,
        witness: None,
        near: None,
        beat: ms(100),
        repair: Throttle::new(1 << 30),
        scrub: 1 << 20,
        forgiven: 0,
        since: None,
    }
}

#[test]
fn replica_rejects_old_and_twin_writers() {
    let mut r = replica(1, Format::New);
    let lease = |epoch, nonce| Lease { vol: 1, epoch, nonce };
    let write = |epoch, joining| Request::Write { items: vec![Item { block: 0, key: Key { epoch, version: 1 }, data: Some(vec![1; BLOCK]) }], joining };
    let prepare = || Request::Prepare { blocks: 10, guard: None };
    assert_eq!(r.handle(lease(3, 7), write(3, true)), Response::NotReady, "no writing without a promise");
    assert!(matches!(r.handle(lease(3, 7), prepare()), Response::Ok(_)));
    assert!(matches!(r.handle(lease(3, 7), prepare()), Response::Ok(_)), "repeating is harmless");
    assert_eq!(r.handle(lease(3, 8), prepare()), Response::Fenced { epoch: 3 }, "same epoch, another writer");
    assert_eq!(r.handle(lease(3, 7), write(3, false)), Response::NotReady, "no confirming without a seal");
    assert!(matches!(r.handle(lease(3, 7), Request::Seal { suspicion: 0 }), Response::Ok(_)));
    assert_eq!(r.handle(lease(3, 7), write(3, false)), Response::Written);
    assert!(matches!(r.handle(lease(4, 9), prepare()), Response::Ok(_)));
    for req in [prepare(), write(3, false), write(3, true), Request::Beat, Request::Read { blocks: vec![0] }, Request::Seal { suspicion: 0 }] {
        assert_eq!(r.handle(lease(3, 7), req), Response::Fenced { epoch: 4 });
    }
    assert!(matches!(r.handle(lease(5, 1), Request::Prepare { blocks: 11, guard: None }), Response::Failed(_)), "the size is fixed");
    let outside = Request::Write { items: vec![Item { block: 10, key: Key { epoch: 4, version: 1 }, data: None }], joining: true };
    assert!(matches!(r.handle(lease(4, 9), outside), Response::Failed(_)));
}

#[test]
fn replacement_votes_only_after_rebuild() {
    let mut r = replica(2, Format::Replacement);
    let lease = Lease { vol: 1, epoch: 1, nonce: 1 };
    assert!(matches!(r.handle(lease, Request::Prepare { blocks: 10, guard: None }), Response::Ok(s) if !s.healthy && s.suspicion == 1));
    assert_eq!(r.handle(lease, Request::Seal { suspicion: 0 }), Response::NotReady, "seal from before losing data");
    assert!(matches!(r.handle(lease, Request::Seal { suspicion: 1 }), Response::Ok(s) if s.healthy));
}

/// A single writer over the simulated network.
fn simulated(nodes: u32, chaos: &[(u64, Chaos)], f: impl FnOnce(SimEndpoint, &[NodeId])) {
    let ids: Vec<NodeId> = (1..=nodes).collect();
    let mut disks = BTreeMap::new();
    for n in &ids {
        let d = SimDisk::new(*n as u64);
        Engine::format(Box::new(d.clone()), Format::New).unwrap();
        disks.insert(*n, d);
    }
    let net = SimNet::new(1, NetConfig::PERFECT, disks, EngineConfig::default(), 1);
    chaos.iter().for_each(|(at, c)| net.schedule(ms(*at), c.clone()));
    let end = net.endpoint(0);
    end.start();
    f(end, &ids);
}

#[test]
fn status_is_explained() {
    let chaos = [(10_000, Chaos::Block(0, 3)), (20_000, Chaos::Block(0, 2)), (30_000, Chaos::Unblock)];
    simulated(3, &chaos, |net, ids| {
        let mut w = Writer::new(net, Config { timeout: ms(50), retry: ms(5), ..config(1, ids) });
        assert_eq!(w.status().health, Health::NoQuorum);
        assert!(matches!(w.write(0, &[1; BLOCK]), Err(Error::NoQuorum(_))));
        w.take().unwrap();
        w.write(0, &[1; BLOCK]).unwrap();
        let settle = |w: &mut Writer<SimEndpoint>| {
            for _ in 0..50 {
                match w.maintain().unwrap() {
                    Step::Idle => break,
                    Step::Wait(d) => w.net().sleep(d),
                    Step::Progress => {}
                }
            }
            w.status()
        };
        let s = settle(&mut w);
        assert_eq!(s.health, Health::Healthy, "{}", s.explanation);
        assert!(s.explanation.starts_with("Healthy"));

        w.net().sleep(ms(10_000));
        w.write(1, &[2; BLOCK]).unwrap();
        let s = settle(&mut w);
        assert_eq!(s.health, Health::Degraded);
        assert!(s.explanation.contains("replica 3 is not responding") && s.explanation.contains("2 of 3"), "{}", s.explanation);

        w.net().sleep(ms(10_000));
        assert_eq!(w.write(2, &[3; BLOCK]), Err(Error::Unconfirmed));
        assert!(matches!(w.read(0), Err(Error::NoQuorum(_))));
        let s = settle(&mut w);
        assert_eq!(s.health, Health::NoQuorum);
        assert!(s.explanation.starts_with("No quorum: 1 of 3"), "{}", s.explanation);

        w.net().sleep(ms(10_000));
        let s = settle(&mut w);
        assert_eq!(s.health, Health::Healthy, "{}", s.explanation);
        assert_eq!(w.read(2).unwrap(), [3; BLOCK], "the unconfirmed write was completed");
    });
}

/// The service that has the disk hangs in the middle of its work, with its copy. Another node takes the
/// disk, and the first one goes on where it was, with what was sent to it and its own requests.
#[test]
fn a_writer_that_wakes_up_is_not_the_owner() {
    for (seed, witness) in (0..200).flat_map(|s| [(s, None), (s, Some(3))]) {
        let ids: Vec<NodeId> = vec![1, 2, 3];
        let mut rng = Rng(seed);
        let disks = ids.iter().map(|n| {
            let d = SimDisk::new(*n as u64);
            Engine::format(Box::new(d.clone()), Format::New).unwrap();
            (*n, d)
        });
        let net = SimNet::new(seed, NetConfig { delay: 1500, ..NetConfig::PERFECT }, disks.collect(), EngineConfig::default(), 2);
        let hangs = 100_000 + rng.below(20_000);
        net.schedule(Duration::from_micros(hangs), Chaos::Hang(1, Some(0)));
        net.schedule(ms(3000), Chaos::Wake(1));
        let cfg = |epoch, near| Config { timeout: ms(1000), retry: ms(50), near: Some(near), witness, ..config(epoch * EPOCH_STEP, &ids) };
        // The last that was confirmed, and whether another one has written since.
        let shared = Mutex::new((0u8, false));
        std::thread::scope(|s| {
            let (first, second) = (net.endpoint(0), net.endpoint(1));
            s.spawn(|| {
                first.start();
                let mut w = Writer::new(first, cfg(1, 1));
                w.take().unwrap();
                for v in 1..=250 {
                    let late = shared.lock().unwrap().1;
                    let r = if v % 3 == 0 { w.read(0).map(|_| ()) } else { w.write(0, &[v; BLOCK]) };
                    match r {
                        Ok(()) => assert!(!late, "seed {seed}: the old one still has the disk"),
                        Err(Error::Fenced(_)) => return,
                        // Its time ran out while it was hung. Whoever uses it tries again.
                        Err(Error::Unconfirmed | Error::NoQuorum(_)) => continue,
                        Err(e) => panic!("seed {seed}: {e}"),
                    }
                    if v % 3 != 0 {
                        shared.lock().unwrap().0 = v;
                    }
                }
                panic!("seed {seed}: it never knew");
            });
            s.spawn(|| {
                second.start();
                second.sleep(ms(200));
                let mut w = Writer::new(second, cfg(2, 2));
                let start = w.net().now();
                w.take().unwrap();
                let took = w.net().now() - start;
                // What it costs to give up the one that does not answer, once.
                assert!(took < ms(500), "seed {seed}: {took:?}");
                let (last, got) = (shared.lock().unwrap().0, w.read(0).unwrap());
                let next = if (last + 1) % 3 == 0 { last + 2 } else { last + 1 };
                assert!(got == [last; BLOCK] || got == [next; BLOCK], "seed {seed}: a confirmed write was lost");
                w.write(0, &[255; BLOCK]).unwrap();
                shared.lock().unwrap().1 = true;
                for _ in 0..100 {
                    w.net().sleep(ms(40));
                    let _ = w.maintain().unwrap();
                    assert!(w.read(0).unwrap() == [255; BLOCK], "seed {seed}: the old one wrote over the new one");
                }
                assert_eq!(w.status().health, Health::Healthy, "seed {seed}: {}", w.status().explanation);
            });
        });
        assert_eq!(net.stats().hangs, 1);
    }
}

/// The drive here is slow for a moment just when the other copy hangs. The one that hangs is the one to give up.
#[test]
fn of_two_silent_copies_the_one_here_is_kept() {
    let chaos = [(1000, Chaos::Hang(2, None)), (1000, Chaos::Hang(1, None)), (1350, Chaos::Wake(1)), (60_000, Chaos::Wake(2))];
    simulated(3, &chaos, |net, ids| {
        let mut w = Writer::new(net, Config { timeout: ms(2000), retry: ms(50), near: Some(1), witness: Some(3), ..config(EPOCH_STEP, ids) });
        w.take().unwrap();
        w.write(0, &[1; BLOCK]).unwrap();
        w.net().sleep(ms(1001));
        let start = w.net().now();
        w.write(0, &[2; BLOCK]).unwrap();
        let took = w.net().now() - start;
        assert!(took < ms(500), "{took:?}");
        assert!(w.read(0).unwrap() == [2; BLOCK]);
    });
}

/// A connection that closes when that node is asked for what it holds.
struct Closes(SimEndpoint, NodeId, bool);

impl Transport for Closes {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        self.2 |= node == self.1 && matches!(req, Request::Inventory { .. });
        if node != self.1 || !self.2 {
            self.0.send(node, id, lease, req);
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.0.recv(timeout)
    }

    fn reachable(&self, node: NodeId) -> bool {
        node != self.1 || !self.2
    }

    fn now(&self) -> Duration {
        self.0.now()
    }
}

/// It dies while the disk is being taken: nobody waits for an answer that cannot come.
#[test]
fn one_that_goes_away_while_taking_is_not_waited_for() {
    simulated(3, &[], |net, ids| {
        let mut w = Writer::new(Closes(net, 2, false), Config { timeout: ms(5000), retry: ms(250), near: Some(1), witness: Some(3), ..config(EPOCH_STEP, ids) });
        let start = w.net().now();
        while let Err(e) = w.take() {
            assert!(matches!(e, Error::NoQuorum(_)), "{e}");
        }
        w.write(0, &[1; BLOCK]).unwrap();
        let took = w.net().now() - start;
        assert!(w.net().2 && took < ms(1500), "{took:?}");
        assert!(w.read(0).unwrap() == [1; BLOCK]);
    });
}

/// A read begins when only two are in, and one of them hangs: the third comes in meanwhile, and will do.
#[test]
fn a_read_lets_in_the_one_that_was_missing() {
    for witness in [None, Some(3)] {
        simulated(3, &[(0, Chaos::Block(0, 3)), (1000, Chaos::Unblock), (1000, Chaos::Hang(2, None))], |net, ids| {
            let mut w = Writer::new(net, Config { timeout: ms(5000), retry: ms(250), near: Some(1), witness, ..config(EPOCH_STEP, ids) });
            w.take().unwrap();
            w.write(0, &[1; BLOCK]).unwrap();
            let now = w.net().now();
            w.net().sleep(ms(1001) - now);
            let start = w.net().now();
            // Whoever uses it insists, as here.
            let got = loop {
                match w.read(0) {
                    Err(Error::NoQuorum(_)) => _ = w.maintain().unwrap(),
                    r => break r.unwrap(),
                }
            };
            assert!(got == [1; BLOCK]);
            let took = w.net().now() - start;
            assert!(took < ms(2500), "{witness:?}: {took:?}");
        });
    }
}

#[test]
fn repair_respects_bandwidth() {
    simulated(3, &[(0, Chaos::Block(0, 3)), (1000, Chaos::Unblock)], |net, ids| {
        let rate = 256 << 10;
        let mut w = Writer::new(net, Config { timeout: ms(50), retry: ms(5), repair: Throttle::new(rate), scrub: 0, ..config(1, ids) });
        w.take().unwrap();
        for b in 0..100 {
            w.write(b, &[b as u8 + 1; BLOCK]).unwrap();
        }
        w.net().sleep(ms(1500));
        let start = w.net().now();
        while w.status().health != Health::Healthy {
            match w.maintain().unwrap() {
                Step::Wait(d) => w.net().sleep(d),
                _ => assert!(w.read(5).is_ok(), "requests are served during repair"),
            }
        }
        // The last batch is sent without waiting afterwards; a quarter of a second of slack is allowed too.
        let (took, sent) = ((w.net().now() - start).as_secs_f64(), (100 * BLOCK) as f64);
        let least = (sent - (16 * BLOCK) as f64) / rate as f64 - 0.25;
        assert!(took >= least && took < least * 2.0, "{took} s for a minimum of {least} s");
    });
}

/// Delivers directly to replicas in memory; `cut` holds the unreachable ones.
struct Direct {
    replicas: Vec<Arc<Mutex<Replica>>>,
    cut: Arc<Mutex<Vec<NodeId>>>,
    inbox: VecDeque<(NodeId, u64, Response)>,
    now: Duration,
}

impl Transport for Direct {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        if !self.cut.lock().unwrap().contains(&node) {
            let resp = self.replicas[node as usize - 1].lock().unwrap().handle(lease, req);
            self.inbox.push_back((node, id, resp));
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        let next = self.inbox.pop_front();
        self.now += if next.is_some() { ms(1) } else { timeout.max(ms(1)) };
        next
    }

    fn now(&self) -> Duration {
        self.now
    }
}

/// A replica that lost its disk forgets that it promised a newer epoch. An old writer that
/// cannot see the others must not enlist it to reach a majority.
#[test]
fn old_writer_cannot_enlist_a_replica_that_forgot() {
    let replicas: Vec<_> = (1..=3).map(|n| Arc::new(Mutex::new(replica(n, Format::New)))).collect();
    let writer = |epoch, cut: &Arc<Mutex<Vec<NodeId>>>| {
        let net = Direct { replicas: replicas.clone(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        Writer::new(net, config(epoch, &[1, 2, 3]))
    };
    let (old_cut, new_cut) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![3])));
    let mut old = writer(1, &old_cut);
    old.take().unwrap();
    old.write(0, &[1; BLOCK]).unwrap();
    while old.maintain().unwrap() != Step::Idle {}
    // The new writer takes over with 1 and 2; the old one only reaches 1 and 3.
    old_cut.lock().unwrap().push(2);
    let mut new = writer(2, &new_cut);
    new.take().unwrap();
    new.write(0, &[2; BLOCK]).unwrap();
    *replicas[0].lock().unwrap() = replica(9, Format::Replacement);
    for _ in 0..5 {
        // Several steps in a row, so it has time to level the replica and try to seal it.
        for _ in 0..10 {
            let _ = old.maintain();
        }
        assert!(old.write(0, &[3; BLOCK]).is_err(), "the old writer confirmed a write");
        assert!(old.read(0).is_err(), "the old writer served a stale read");
    }
    new_cut.lock().unwrap().clear();
    while new.maintain().unwrap() != Step::Idle {}
    assert_eq!(new.read(0).unwrap(), [2; BLOCK]);
}

/// The disk of the first replica is changed for an empty one just before the next promise that is asked of it.
struct Swapped(Direct, bool);

impl Transport for Swapped {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        if node == 1 && matches!(req, Request::Prepare { .. }) && std::mem::take(&mut self.1) {
            *self.0.replicas[0].lock().unwrap() = replica(9, Format::Replacement);
        }
        self.0.send(node, id, lease, req);
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.0.recv(timeout)
    }

    fn now(&self) -> Duration {
        self.0.now
    }
}

/// With a witness, one copy stops answering, and while it is waited for the disk of the other one is changed for
/// an empty one. Moving on to another epoch, the writer cannot take it for the one that had everything: with
/// the witness it would be enough to open the disk, and to say that nothing was ever written.
#[test]
fn an_empty_disk_does_not_pass_for_the_one_it_replaces() {
    let replicas: Vec<_> = (1..=3).map(|n| Arc::new(Mutex::new(replica(n, Format::New)))).collect();
    let writer = |epoch, cut: &Arc<Mutex<Vec<NodeId>>>| {
        let net = Direct { replicas: replicas.clone(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        Writer::new(Swapped(net, false), Config { witness: Some(3), ..config(epoch * EPOCH_STEP, &[1, 2, 3]) })
    };
    let cut = Arc::new(Mutex::new(vec![]));
    let mut w = writer(1, &cut);
    w.take().unwrap();
    w.write(0, &[1; BLOCK]).unwrap();
    while w.maintain().unwrap() != Step::Idle {}
    cut.lock().unwrap().push(2);
    w.net().1 = true;
    assert!(w.write(1, &[2; BLOCK]).is_err(), "nobody at hand has the disk");
    assert!(!w.net().1, "it did not move on to another epoch");
    cut.lock().unwrap().clear();
    // As the service does, it waits for as long as it is told.
    for _ in 0..300 {
        match w.maintain().unwrap() {
            Step::Idle => break,
            Step::Wait(d) => w.net().0.now += d,
            Step::Progress => {}
        }
    }
    // Both are said to be complete, so either of them is enough. Nothing is read before: a read finds out what
    // is not there, and repairs it.
    assert_eq!(w.status().health, Health::Healthy, "{}", w.status().explanation);
    let mut next = writer(2, &Arc::new(Mutex::new(vec![2])));
    next.take().unwrap();
    assert_eq!(next.read(0).unwrap(), [1; BLOCK], "what was confirmed is forgotten");
}

/// Keeps to itself what the first replica answers to a read, and loses what is written to the second one.
struct Slow {
    net: Direct,
    slow: bool,
    kept: Vec<(NodeId, u64, Response)>,
}

impl Transport for Slow {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        if self.slow && node == 2 && matches!(req, Request::Write { .. }) {
            return;
        }
        let read = self.slow && node == 1 && matches!(req, Request::Read { .. });
        self.net.send(node, id, lease, req);
        if read {
            self.kept.extend(self.net.inbox.pop_back());
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.net.recv(timeout)
    }

    fn now(&self) -> Duration {
        self.net.now()
    }
}

/// A repair reads block 0 of the first one, and the answer comes after a 3 has been written there and confirmed, which
/// the second one did not get.
fn after_a_late_answer(replicas: &[Arc<Mutex<Replica>>], cut: &Arc<Mutex<Vec<NodeId>>>) -> Writer<Slow> {
    let net = Direct { replicas: replicas.to_vec(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
    let mut w = Writer::new(Slow { net, slow: false, kept: Vec::new() }, Config { witness: Some(3), ..config(EPOCH_STEP, &[1, 2, 3]) });
    w.take().unwrap();
    w.write(0, &[1; BLOCK]).unwrap();
    cut.lock().unwrap().push(2);
    w.write(0, &[2; BLOCK]).unwrap();
    cut.lock().unwrap().clear();
    w.net().slow = true;
    for _ in 0..2000 {
        w.tick().unwrap();
        if !w.net().kept.is_empty() {
            break;
        }
        w.net().net.now += ms(5);
    }
    assert!(!w.net().kept.is_empty(), "nobody asked the first one for what the second one lacks");
    w.write(0, &[3; BLOCK]).unwrap();
    let late = std::mem::take(&mut w.net().kept);
    w.net().net.inbox.extend(late);
    w.net().slow = false;
    w.tick().unwrap();
    w
}

/// It says nothing of the new version: the replica that answered has it, and it may be the only one.
#[test]
fn a_late_answer_does_not_hide_what_was_written_later() {
    let replicas: Vec<_> = (1..=3).map(|n| Arc::new(Mutex::new(replica(n, Format::New)))).collect();
    let mut w = after_a_late_answer(&replicas, &Arc::default());
    assert_eq!(w.read(0), Ok(vec![3; BLOCK]), "{}", w.status().explanation);
    for _ in 0..200 {
        match w.maintain().unwrap() {
            Step::Idle => break,
            Step::Wait(d) => w.net().net.now += d,
            Step::Progress => {}
        }
    }
    let s = w.status();
    assert_eq!((s.health, s.holes), (Health::Healthy, 0), "{}", s.explanation);
    assert_eq!(w.read(0), Ok(vec![3; BLOCK]));
}

/// Nor does the second one pass for up to date with a note that nobody has the data. If it did, a write cut short on the
/// first one would leave what was confirmed nowhere, and the next writer would cover the block with a hole.
#[test]
fn a_late_answer_does_not_lose_what_was_confirmed() {
    let replicas: Vec<_> = (1..=3).map(|n| Arc::new(Mutex::new(replica(n, Format::New)))).collect();
    let cut = Arc::default();
    let mut w = after_a_late_answer(&replicas, &cut);
    for _ in 0..200 {
        if w.status().replicas[&2].current {
            break;
        }
        if let Step::Wait(d) = w.maintain().unwrap() {
            w.net().net.now += d;
        }
    }
    assert!(w.status().replicas[&2].current, "{}", w.status().explanation);
    *cut.lock().unwrap() = vec![2, 3];
    assert_eq!(w.write(0, &[4; BLOCK]), Err(Error::Unconfirmed));

    *cut.lock().unwrap() = vec![1];
    let net = Direct { replicas, cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
    let mut w = Writer::new(net, Config { witness: Some(3), ..config(2 * EPOCH_STEP, &[1, 2, 3]) });
    w.take().unwrap();
    cut.lock().unwrap().clear();
    for _ in 0..200 {
        match w.maintain().unwrap() {
            Step::Idle => break,
            Step::Wait(d) => w.net().now += d,
            Step::Progress => {}
        }
    }
    let s = w.status();
    assert_eq!((w.read(0), s.holes), (Ok(vec![3; BLOCK]), 0), "{}", s.explanation);
}

/// A replica goes back to how it was before the last writer, without noticing: more than what is
/// promised. The one that still has what was confirmed gives it away, whether it comes late or not.
#[test]
fn what_was_forgotten_stops_the_disk() {
    let disk = SimDisk::new(2);
    Engine::format(Box::new(disk.clone()), Format::New).unwrap();
    let open = |d: &SimDisk| Replica::new(Engine::open(Box::new(d.clone()), EngineConfig::default()).unwrap());
    let replicas: Vec<_> = [replica(1, Format::New), open(&disk), replica(3, Format::New)].into_iter().map(|r| Arc::new(Mutex::new(r))).collect();
    let writer = |epoch: u64, forgiven, cut: &Arc<Mutex<Vec<NodeId>>>| {
        let net = Direct { replicas: replicas.clone(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        Writer::new(net, Config { forgiven, ..config(epoch * EPOCH_STEP, &[1, 2, 3]) })
    };
    let cut = |n: &[NodeId]| Arc::new(Mutex::new(n.to_vec()));
    let mut w = writer(1, 0, &cut(&[]));
    w.take().unwrap();
    w.write(0, &[1; BLOCK]).unwrap();
    while w.maintain().unwrap() != Step::Idle {}
    let old = disk.snapshot();
    let mut w = writer(2, 0, &cut(&[3]));
    w.take().unwrap();
    w.write(0, &[2; BLOCK]).unwrap();
    *replicas[1].lock().unwrap() = open(&old);

    let away = cut(&[1]);
    let mut w = writer(3, 0, &away);
    w.take().unwrap();
    assert_eq!(w.read(0).unwrap(), [1; BLOCK], "the only one that knows is away");
    away.lock().unwrap().clear();
    let e = (0..200).find_map(|_| w.maintain().err());
    assert_eq!(e, Some(Error::Forgotten(1)));
    assert_eq!((w.read(0), w.write(0, &[3; BLOCK])), (Err(Error::Forgotten(1)), Err(Error::Forgotten(1))));
    let s = w.status();
    assert_eq!((s.health, s.forgotten), (Health::NoQuorum, Some(1)), "{}", s.explanation);
    // It still notices that another one takes it.
    let mut next = writer(4, 4 * EPOCH_STEP, &cut(&[]));
    next.take().unwrap();
    assert!((0..200).any(|_| w.maintain() == Err(Error::Fenced(4 * EPOCH_STEP))));
    while next.maintain().unwrap() != Step::Idle {}
    assert_eq!(next.read(0).unwrap(), [1; BLOCK], "somebody chose to go on without it");
}


/// Whatever is asked together gets the same answers as one by one, in fewer writes.
#[test]
fn together_or_one_by_one() {
    for seed in 0..300 {
        let mut x = Rng(seed * 2 + 1);
        let (mut one, mut many) = (replica(1, Format::New), replica(1, Format::New));
        for _ in 0..12 {
            let reqs: Vec<_> = (0..x.below(24)).map(|_| {
                let lease = Lease { vol: x.below(3), epoch: 1 + x.below(3), nonce: 1 + x.below(2) };
                let key = Key { epoch: lease.epoch, version: 1 + x.below(9) };
                let block = x.below(4);
                let req = match x.below(9) {
                    0 | 1 => Request::Prepare { blocks: 10, guard: None },
                    2 | 3 => Request::Seal { suspicion: 0 },
                    4 => Request::Inventory { from: 0 },
                    5 => Request::Read { blocks: vec![0, 1, 2, 3] },
                    6 => Request::Peek,
                    7 => Request::Rehearse,
                    _ => Request::Write { items: vec![Item { block, key, data: Some(vec![(key.version * 8 + lease.epoch) as u8; BLOCK]) }], joining: x.chance(30) },
                };
                (lease, req)
            }).collect();
            let apart: Vec<_> = reqs.iter().map(|(l, r)| one.handle(*l, r.clone())).collect();
            assert_eq!(many.handle_many(&reqs), apart, "seed {seed}: {reqs:?}");
        }
    }
}

/// Eight parts at once, with their questions between their seals: it is what a busy drive notices.
#[test]
fn taking_a_disk_shares_the_fsyncs() {
    let disk = SimDisk::new(1);
    Engine::format(Box::new(disk.clone()), Format::New).unwrap();
    let mut r = Replica::new(Engine::open(Box::new(disk.clone()), oxhive_store::engine::Config::default()).unwrap());
    let lease = |vol| Lease { vol, epoch: 1, nonce: 1 };
    let begin = disk.ops();
    r.handle_many(&(0..8).map(|v| (lease(v), Request::Prepare { blocks: 10, guard: None })).collect::<Vec<_>>());
    let one = disk.ops() - begin;
    let mixed: Vec<_> = (0..8).flat_map(|v| [(lease(v), Request::Seal { suspicion: 0 }), (lease((v + 1) % 8), Request::Beat)]).collect();
    // The last question is about the first part, whose seal waits.
    r.handle_many(&mixed[..15]);
    assert_eq!(disk.ops() - begin, 2 * one, "one batch each");
    // Whoever had no answer in time asks again, and it is already done.
    r.handle_many(&mixed[..15]);
    assert!(matches!(r.handle(lease(0), Request::Prepare { blocks: 10, guard: None }), Response::Ok(s) if s.sealed == 1));
    assert_eq!(disk.ops() - begin, 2 * one, "nothing new to store");
}
