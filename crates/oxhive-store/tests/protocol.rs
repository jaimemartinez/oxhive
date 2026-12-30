//! Single replicas, repairs and explained status.

use oxhive_store::engine::{Block, Config as EngineConfig, Engine, Format};
use oxhive_store::proto::{Item, Lease, NodeId, Request, Response, Transport};
use oxhive_store::replica::{ASIDE, HISTORY, MAX_ASIDE, REFUSED, Front, Replica};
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
        seen: 0,
        hear: Default::default(),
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

/// One that may have forgotten something still has the promise and the seal, and must not say from another thread that all is well.
#[test]
fn one_that_may_have_forgotten_does_not_answer_apart() {
    let disk = SimDisk::new(5);
    Engine::format(Box::new(disk.clone()), Format::New).unwrap();
    let open = || Replica::new(Engine::open(Box::new(disk.clone()), EngineConfig::default()).unwrap());
    let lease = Lease { vol: 1, epoch: 1, nonce: 1 };
    let mut r = open();
    assert!(matches!(r.handle(lease, Request::Prepare { blocks: 10, guard: None }), Response::Ok(_)));
    assert!(matches!(r.handle(lease, Request::Seal { suspicion: 0 }), Response::Ok(_)));
    assert_eq!(Front::new(&r).beat(lease), Some(r.handle(lease, Request::Beat)));
    drop(r);
    // What says how much was confirmed.
    disk.delete("marks");
    let mut r = open();
    assert!(matches!(r.handle(lease, Request::Beat), Response::Ok(s) if !s.healthy && s.sealed == 1));
    assert_eq!(Front::new(&r).beat(lease), None);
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

/// A bit of the only thing written goes wrong, where it is noticed as lost data and not as a damaged replica.
fn spoiled(d: &SimDisk) -> Replica {
    let files: Vec<_> = d.files().into_iter().filter(|f| f.1 > BLOCK).collect();
    for (name, at) in files.iter().flat_map(|(n, len)| (0..*len).step_by(512).map(move |at| (n, at))) {
        let copy = d.snapshot();
        copy.flip(name, at, 0);
        let Ok(e) = Engine::open(Box::new(copy), EngineConfig::default()) else { continue };
        let mut r = Replica::new(e);
        if r.engine.suspicion() == 0 && matches!(r.engine.read(1, 0), Ok(Block::Lost(_))) && r.engine.meta(1).is_some_and(|m| m.sealed > 0) {
            return r;
        }
    }
    panic!("nothing loses only that block");
}

/// Nothing is known of what is written to the third one: it is stored and its answer is lost, or it does not arrive.
struct Mute {
    net: Direct,
    arrives: bool,
    mute: bool,
    writes: usize,
}

impl Transport for Mute {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        let write = self.mute && node == 3 && matches!(req, Request::Write { .. });
        self.writes += write as usize;
        if !write || self.arrives {
            self.net.send(node, id, lease, req);
        }
        if write && self.arrives {
            self.net.inbox.pop_back();
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.net.recv(timeout)
    }

    fn now(&self) -> Duration {
        self.net.now()
    }
}

/// A 2 was confirmed in two copies while the third one, which has a 1, was away. A repair sends it the 2, and nothing is
/// known of it. Then a copy loses that block, and the other one does too, or goes away.
#[test]
fn a_copy_that_did_not_answer_is_asked_before_giving_up() {
    for (arrives, away) in [(true, false), (true, true), (false, false), (false, true)] {
        let what = format!("arrives: {arrives}, the second one away: {away}");
        let disks: Vec<_> = (1..=3).map(SimDisk::new).collect();
        disks.iter().for_each(|d| Engine::format(Box::new(d.clone()), Format::New).unwrap());
        let replicas: Vec<_> = disks.iter().map(|d| Arc::new(Mutex::new(Replica::new(Engine::open(Box::new(d.clone()), EngineConfig::default()).unwrap())))).collect();
        let cut: Arc<Mutex<Vec<NodeId>>> = Arc::default();
        let writer = |epoch, mute| {
            let net = Direct { replicas: replicas.clone(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
            Writer::new(Mute { net, arrives, mute, writes: 0 }, config(epoch * EPOCH_STEP, &[1, 2, 3]))
        };
        let mend = |w: &mut Writer<Mute>| {
            for _ in 0..400 {
                match w.maintain().unwrap() {
                    Step::Idle => return,
                    Step::Wait(d) => w.net().net.now += d,
                    Step::Progress => {}
                }
            }
        };
        let mut w = writer(1, false);
        w.take().unwrap();
        w.write(0, &[1; BLOCK]).unwrap();
        mend(&mut w);
        *cut.lock().unwrap() = vec![3];
        w.write(0, &[2; BLOCK]).unwrap();
        cut.lock().unwrap().clear();

        let mut w = writer(2, true);
        w.take().unwrap();
        for _ in 0..2000 {
            if w.net().writes > 0 {
                break;
            }
            w.tick().unwrap();
            w.net().net.now += ms(5);
        }
        assert!(w.net().writes > 0, "nobody sent the third one what it lacks");
        *replicas[0].lock().unwrap() = spoiled(&disks[0]);
        if away {
            *cut.lock().unwrap() = vec![2];
        } else {
            *replicas[1].lock().unwrap() = spoiled(&disks[1]);
        }
        // Until it gives up waiting for that answer: before, it still has the 2 and sends it again.
        for _ in 0..50 {
            w.tick().unwrap();
            w.net().net.now += ms(100);
        }
        w.net().mute = false;
        let mut first = w.read(0);
        if away && matches!(first, Err(Error::NoQuorum(_))) {
            // It stops without answering until the third one has been asked again.
            for _ in 0..50 {
                w.tick().unwrap();
                w.net().net.now += ms(100);
            }
            first = w.read(0);
        }
        match (first, arrives, away) {
            (Ok(d), true, _) if d == [2; BLOCK] => {}
            (Err(Error::Unreadable(0)), false, false) | (Err(Error::NoQuorum(_)), false, true) => {}
            (r, ..) => panic!("{what}: {:?}, {}", r.map(|d| d[0]), w.status().explanation),
        }
        cut.lock().unwrap().clear();
        mend(&mut w);
        let after = if arrives || away { Ok(vec![2; BLOCK]) } else { Err(Error::Unreadable(0)) };
        assert_eq!(w.read(0), after, "{what}: {}", w.status().explanation);
        let mut w = writer(3, false);
        w.take().unwrap();
        mend(&mut w);
        assert_eq!(w.read(0), after, "{what}, with another writer: {}", w.status().explanation);
        for (n, r) in replicas.iter().enumerate().filter(|_| after.is_ok()) {
            assert!(matches!(r.lock().unwrap().engine.read(1, 0).unwrap(), Block::Good(_, d) if d == [2; BLOCK]), "{what}: replica {}", n + 1);
        }
    }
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


/// Three replicas that can go back to an earlier moment, and be of an earlier version, which refuses `HISTORY`.
struct Three {
    disks: Vec<SimDisk>,
    replicas: Vec<Arc<Mutex<Replica>>>,
    earlier: Arc<Mutex<Vec<NodeId>>>,
    away: Arc<Mutex<Vec<NodeId>>>,
}

struct Versions(Direct, Arc<Mutex<Vec<NodeId>>>);

impl Transport for Versions {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        let knows = |i: &Item| i.block != HISTORY;
        if self.1.lock().unwrap().contains(&node) && !self.0.cut.lock().unwrap().contains(&node) && matches!(&req, Request::Write { items, .. } if !items.iter().all(knows)) {
            return self.0.inbox.push_back((node, id, Response::Failed(REFUSED.into())));
        }
        self.0.send(node, id, lease, req);
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.0.recv(timeout)
    }

    fn reachable(&self, node: NodeId) -> bool {
        !self.0.cut.lock().unwrap().contains(&node)
    }

    fn now(&self) -> Duration {
        self.0.now
    }
}

impl Three {
    fn new() -> Self {
        let disks: Vec<SimDisk> = (1..=3).map(SimDisk::new).collect();
        disks.iter().for_each(|d| Engine::format(Box::new(d.clone()), Format::New).unwrap());
        let replicas = disks.iter().map(|d| Arc::new(Mutex::new(Self::open(d)))).collect();
        Self { disks, replicas, earlier: Default::default(), away: Default::default() }
    }

    fn open(d: &SimDisk) -> Replica {
        Replica::new(Engine::open(Box::new(d.clone()), EngineConfig::default()).unwrap())
    }

    fn moment(&self) -> Vec<SimDisk> {
        self.disks.iter().map(|d| d.snapshot()).collect()
    }

    fn go_back(&mut self, node: NodeId, then: &[SimDisk]) {
        let i = node as usize - 1;
        self.disks[i] = then[i].snapshot();
        *self.replicas[i].lock().unwrap() = Self::open(&self.disks[i]);
    }

    fn away(&self, nodes: &[NodeId]) {
        *self.away.lock().unwrap() = nodes.to_vec();
    }

    fn earlier(&self, nodes: &[NodeId]) {
        *self.earlier.lock().unwrap() = nodes.to_vec();
    }

    fn writer(&self, epoch: u64, cfg: Config) -> Writer<Versions> {
        let net = Direct { replicas: self.replicas.clone(), cut: self.away.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        // Nothing is damaged here, and reading it all again with each beat takes most of the time.
        Writer::new(Versions(net, self.earlier.clone()), Config { epoch: epoch * EPOCH_STEP, nonce: epoch, scrub: 0, ..cfg })
    }

    /// Opens the volume, writes in block 0 if there is something to write, and leaves it as complete as it can be.
    fn using(&self, epoch: u64, value: Option<u8>) -> Result<Writer<Versions>, Error> {
        let mut w = self.writer(epoch, config(1, &[1, 2, 3]));
        w.take()?;
        if let Some(v) = value {
            w.write(0, &[v; BLOCK])?;
        }
        settle(&mut w)?;
        Ok(w)
    }
}

fn settle(w: &mut Writer<Versions>) -> Result<(), Error> {
    for _ in 0..200 {
        match w.maintain()? {
            Step::Idle => break,
            Step::Wait(d) => w.net().0.now += d,
            Step::Progress => {}
        }
    }
    Ok(())
}

/// Two of three go back, and the volume is used without the one that remembers, and closed. It comes back when that
/// use is over, whether the ones that forgot wrote something meanwhile or only repaired.
#[test]
fn a_whole_use_that_was_forgotten_stops_the_disk() {
    for (uses, meanwhile) in [(1, Some(3)), (1, None), (4, Some(3))] {
        let mut t = Three::new();
        t.using(1, Some(1)).unwrap();
        let before = t.moment();
        t.using(2, Some(2)).unwrap();
        t.go_back(2, &before);
        t.go_back(3, &before);
        t.away(&[1]);
        for u in 0..uses {
            assert_eq!(t.using(3 + u, meanwhile).unwrap().read(0).unwrap(), [meanwhile.unwrap_or(1); BLOCK]);
        }
        t.away(&[]);
        // Whether it is there from the beginning or comes later.
        let what = format!("{uses} uses, {meanwhile:?}");
        t.away(&[3]);
        assert_eq!(t.using(10, None).err(), Some(Error::Forgotten(1)), "{what}: there from the beginning");
        t.away(&[1]);
        let mut w = t.using(11, None).unwrap();
        t.away(&[]);
        assert_eq!((0..200).find_map(|_| w.maintain().err()), Some(Error::Forgotten(1)), "{what}: it comes later");
        // Somebody chooses to go on without it.
        let mut w = t.writer(12, Config { forgiven: 11 * EPOCH_STEP, ..config(1, &[1, 2, 3]) });
        w.take().unwrap();
        w.write(1, &[7; BLOCK]).unwrap();
        settle(&mut w).unwrap();
        assert!(w.whole(), "{what}: {}", w.status().explanation);
        assert_eq!(t.using(13, Some(8)).unwrap().read(1).unwrap(), [7; BLOCK]);
    }
}

/// The same, but those that forgot wrote nothing: the use that they do not know can be taken back, with what it wrote. If they
/// did write, even once, it cannot.
#[test]
fn a_use_that_was_forgotten_can_be_taken_back_if_nobody_wrote() {
    for meanwhile in [None, Some(3)] {
        let mut t = Three::new();
        t.using(1, Some(1)).unwrap();
        let before = t.moment();
        t.using(2, Some(2)).unwrap();
        t.go_back(2, &before);
        t.go_back(3, &before);
        t.away(&[1]);
        t.using(3, meanwhile).unwrap();
        t.using(4, None).unwrap();
        for absent in [2, 3] {
            t.away(&[absent]);
            let mut w = t.writer(10, config(1, &[1, 2, 3]));
            assert_eq!(w.choose(), Err(Error::Forgotten(1)));
            assert_eq!(w.uses(), (Some(2), if meanwhile.is_some() { 3 } else { 2 }));
        }
        t.away(&[3]);
        let mut w = t.writer(11, config(1, &[1, 2, 3]));
        assert_eq!(w.choose(), Err(Error::Forgotten(1)));
        if meanwhile.is_some() {
            assert!(matches!(w.back_to(2), Err(Error::Forgotten(_))));
            continue;
        }
        w.back_to(2).unwrap();
        w.take().unwrap();
        assert_eq!(w.read(0).unwrap(), [2; BLOCK]);
        // The third one comes, and then it is as if nothing had happened, also without the one that remembered.
        t.away(&[]);
        settle(&mut w).unwrap();
        assert!(w.whole(), "{}", w.status().explanation);
        t.away(&[1]);
        assert_eq!(t.using(12, None).unwrap().read(0).unwrap(), [2; BLOCK]);
    }
}

/// By chance: uses with one away, and at some moment two go back to an earlier one. If the third has something from after
/// that moment, either everything is there or the disk stops because of it, and never if it has nothing.
#[test]
fn forgetting_by_chance_is_noticed() {
    let (mut noticed, mut kept, mut nothing) = (0, 0, 0);
    for seed in 0..1500 {
        let mut rng = Rng(seed);
        let mut t = Three::new();
        t.using(1, Some(1)).unwrap();
        let mut e = 1;
        // Uses with one away or nobody. What was last confirmed, and the last use in which each one received something.
        let some = |t: &Three, rng: &mut Rng, e: &mut u64, last: &mut u8, got: &mut [u64; 3], max: u64, only: Option<NodeId>| {
            for _ in 0..rng.below(max) {
                *e += 1;
                let away = only.unwrap_or(rng.below(4) as NodeId);
                t.away(&[away]);
                let value = rng.chance(70).then_some(*e as u8);
                t.using(*e, value).unwrap_or_else(|x| panic!("seed {seed}, use {e}: {x}", e = *e));
                if let Some(v) = value {
                    *last = v;
                    (1..=3).filter(|n| *n != away).for_each(|n| got[n as usize - 1] = *e);
                }
                // A use that only reads also brings up to date those that are there.
                let newest = (1..=3).filter(|n| *n != away).map(|n| got[n as usize - 1]).max().unwrap();
                (1..=3).filter(|n| *n != away).for_each(|n| got[n as usize - 1] = newest);
            }
        };
        let (mut last, mut got) = (1, [1; 3]);
        some(&t, &mut rng, &mut e, &mut last, &mut got, 8, None);
        let (before, then, was) = (t.moment(), e, last);
        some(&t, &mut rng, &mut e, &mut last, &mut got, 5, None);
        let holder = 1 + rng.below(3) as NodeId;
        (1..=3).filter(|n| *n != holder).for_each(|n| t.go_back(n, &before));
        let holds = got[holder as usize - 1] > then;
        // If something came after what it has, those that remembered it have gone back.
        let expected = (got[holder as usize - 1] == *got.iter().max().unwrap()).then_some(last);
        let first = e;
        // What those that forgot do on their own.
        last = was;
        some(&t, &mut rng, &mut e, &mut last, &mut [0; 3], 4, Some(holder));
        // The one that remembers comes back, with one of them or with both.
        let absent = [0, 1, 2, 3].into_iter().filter(|n| *n != holder).nth(rng.below(3) as usize).unwrap();
        t.away(&[absent]);
        let r = t.using(e + 1, None).map(|mut w| w.read(0).unwrap()[0]);
        let what = format!("seed {seed}: {holder} holds something: {holds}, {} uses without it, {absent} away", e - first);
        match r {
            Err(Error::Forgotten(n)) => {
                assert!(n == holder && holds, "{what}: a false alarm of {n}");
                noticed += 1;
            }
            Err(x) => panic!("{what}: {x}"),
            Ok(v) if holds => {
                // Nobody used the disk without it, so its seal is the last one and it brings the rest up to date.
                assert!(e == first && expected.is_none_or(|x| x == v), "{what}: what was confirmed is forgotten: {v}, {expected:?}");
                kept += 1;
            }
            Ok(_) => nothing += 1,
        }
    }
    println!("{noticed} noticed, {kept} where it was all there, {nothing} where the third one had nothing");
    assert!(noticed > 200 && kept > 50 && nothing > 50, "it proves little: {noticed}, {kept}, {nothing}");
}

/// Taking turns, with one away each time, nobody forgets anything and nobody is accused, not even with more uses than
/// fit in the history.
#[test]
fn turns_are_not_something_forgotten() {
    let t = Three::new();
    let mut rng = Rng(7);
    t.using(1, Some(1)).unwrap();
    for e in 2..1300u64 {
        t.away(&if e < 700 { vec![3] } else { vec![1 + rng.below(3) as NodeId] });
        let value = if rng.chance(70) { Some(e as u8) } else { None };
        t.using(e, value).unwrap_or_else(|x| panic!("use {e}: {x}"));
    }
    t.away(&[]);
    let mut w = t.using(1300, Some(9)).unwrap();
    assert!(w.whole() && w.read(0).unwrap() == [9; BLOCK]);
}

/// Mixed versions, in any order: nobody is accused, and it is said who has no memory. An earlier version that never
/// had the history works as always.
#[test]
fn earlier_versions_are_not_accused() {
    for witness in [None, Some(3)] {
        for seed in 0..60 {
            let t = Three::new();
            let mut rng = Rng(seed);
            let mut last = 0;
            // They are updated one by one, and never go back.
            let mut earlier: Vec<NodeId> = vec![1, 2, 3];
            for e in 1..40u64 {
                if rng.chance(8) && !earlier.is_empty() {
                    earlier.remove(rng.below(earlier.len() as u64) as usize);
                }
                t.earlier(&earlier);
                t.away(&if rng.chance(60) { vec![1 + rng.below(3) as NodeId] } else { vec![] });
                let mut w = t.writer(e, Config { witness, ..config(1, &[1, 2, 3]) });
                match w.take() {
                    Ok(()) => {}
                    Err(x @ Error::Forgotten(_)) => panic!("seed {seed}, use {e}, witness {witness:?}: {x}"),
                    // With a witness, the one with the latest data may be away.
                    Err(x) => {
                        assert!(witness.is_some(), "seed {seed}, use {e}: {x}");
                        continue;
                    }
                }
                assert_eq!(w.read(0).unwrap(), [last; BLOCK], "seed {seed}, use {e}, witness {witness:?}");
                if rng.chance(70) {
                    last = e as u8;
                    w.write(0, &[last; BLOCK]).unwrap();
                }
                if rng.chance(60) {
                    settle(&mut w).unwrap();
                }
                assert_eq!(w.status().holes, 0, "seed {seed}, use {e}, witness {witness:?}");
                assert!(w.status().old.iter().all(|n| earlier.contains(n)));
            }
            t.away(&[]);
            t.earlier(&[]);
            let mut w = t.writer(50, Config { witness, ..config(1, &[1, 2, 3]) });
            w.take().unwrap();
            w.write(1, &[1; BLOCK]).unwrap();
            settle(&mut w).unwrap();
            assert!(w.whole() && w.status().old.is_empty() && w.read(0).unwrap() == [last; BLOCK]);
        }
    }
}

/// One is put back to an earlier version when the history already exists. It says so, the others go on, and its copy is
/// completed by itself when it is updated again.
#[test]
fn one_put_back_to_an_earlier_version_is_completed_when_updated() {
    let t = Three::new();
    t.using(1, Some(1)).unwrap();
    t.earlier(&[3]);
    let mut w = t.using(2, Some(2)).unwrap();
    let s = w.status();
    assert!(!w.whole() && s.replicas[&3].trouble.as_ref().is_some_and(|x| x.contains("earlier version")), "{}", s.explanation);
    w.write(1, &[5; BLOCK]).unwrap();
    // In the same use, without opening it again.
    t.earlier(&[]);
    settle(&mut w).unwrap();
    assert!(w.whole(), "{}", w.status().explanation);
    // It really has everything: it is enough with it and another one, whichever.
    t.away(&[1]);
    let mut w = t.using(3, None).unwrap();
    assert_eq!((w.read(0).unwrap(), w.read(1).unwrap()), (vec![2; BLOCK], vec![5; BLOCK]));
}

/// One that never had the history is updated while the volume is in use: from the next write it has it.
#[test]
fn one_that_is_updated_gets_the_history() {
    let mut t = Three::new();
    t.earlier(&[2, 3]);
    let mut w = t.using(1, Some(1)).unwrap();
    assert_eq!(w.status().old, [2, 3].into());
    assert!(w.whole(), "it lacks nothing: {}", w.status().explanation);
    t.away(&[3]);
    settle(&mut w).unwrap();
    t.away(&[2]);
    settle(&mut w).unwrap();
    t.away(&[]);
    t.earlier(&[]);
    w.write(0, &[2; BLOCK]).unwrap();
    settle(&mut w).unwrap();
    assert!(w.whole() && w.status().old.is_empty(), "{}", w.status().explanation);
    let before = t.moment();
    t.using(2, Some(3)).unwrap();
    t.go_back(2, &before);
    t.go_back(3, &before);
    t.away(&[1]);
    t.using(3, Some(4)).unwrap();
    t.away(&[2]);
    assert_eq!(t.using(4, None).err(), Some(Error::Forgotten(1)));
}

/// Two of three have gone back and the one that remembers has just come: they answer sooner, and nothing is to be
/// decided without it. If it does not answer after all, nothing is sealed.
#[test]
fn whoever_has_a_newer_seal_is_heard_first() {
    let disks: Vec<_> = (1..=3).map(SimDisk::new).collect();
    disks.iter().for_each(|d| Engine::format(Box::new(d.clone()), Format::New).unwrap());
    let open = |d: &SimDisk| Replica::new(Engine::open(Box::new(d.clone()), EngineConfig::default()).unwrap());
    let replicas: Vec<_> = disks.iter().map(|d| Arc::new(Mutex::new(open(d)))).collect();
    let cut: Arc<Mutex<Vec<NodeId>>> = Arc::default();
    let writer = |epoch: u64, seen| {
        let net = Direct { replicas: replicas.clone(), cut: cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        Writer::new(net, Config { seen, ..config(epoch * EPOCH_STEP, &[1, 2, 3]) })
    };
    let used = |mut w: Writer<Direct>, n: u8| {
        w.take().unwrap();
        w.write(0, &[n; BLOCK]).unwrap();
        while w.maintain().unwrap() != Step::Idle {}
    };
    used(writer(1, 0), 1);
    let old: Vec<_> = disks[..2].iter().map(|d| d.snapshot()).collect();
    used(writer(2, 0), 2);
    old.iter().zip(&replicas).for_each(|(d, r)| *r.lock().unwrap() = open(d));

    cut.lock().unwrap().push(3);
    let mut w = writer(3, 2 * EPOCH_STEP);
    assert!(matches!(w.take(), Err(Error::NoQuorum(_))), "it has just gone");
    assert!(replicas[..2].iter().all(|r| r.lock().unwrap().engine.meta(1).unwrap().sealed == EPOCH_STEP), "nothing was sealed");
    cut.lock().unwrap().clear();
    let mut w = writer(4, 2 * EPOCH_STEP);
    w.take().unwrap();
    while w.maintain().unwrap() != Step::Idle {}
    assert_eq!((w.read(0), w.status().health), (Ok(vec![2; BLOCK]), Health::Healthy), "{}", w.status().explanation);
}

/// The second one has what was written, a 2 that was cut short, after what the others lose, a 1 that was confirmed. The
/// third one is another copy, or the witness.
struct Last {
    witness: Option<NodeId>,
    replicas: Vec<Arc<Mutex<Replica>>>,
    cut: Arc<Mutex<Vec<NodeId>>>,
}

impl Last {
    fn new(witness: Option<NodeId>) -> Self {
        let disks: Vec<_> = (1..=3).map(SimDisk::new).collect();
        disks.iter().for_each(|d| Engine::format(Box::new(d.clone()), Format::New).unwrap());
        let replicas = disks.iter().map(|d| Arc::new(Mutex::new(Replica::new(Engine::open(Box::new(d.clone()), EngineConfig::default()).unwrap())))).collect();
        let t = Self { witness, replicas, cut: Arc::default() };
        let mut w = t.writer(1);
        w.take().unwrap();
        w.write(0, &[1; BLOCK]).unwrap();
        mend(&mut w);
        t.away(&[1, 3]);
        assert_eq!(w.write(0, &[2; BLOCK]), Err(Error::Unconfirmed));
        for i in [0, 2].into_iter().filter(|i| witness != Some(*i as NodeId + 1)) {
            *t.replicas[i].lock().unwrap() = spoiled(&disks[i]);
        }
        t
    }

    fn away(&self, nodes: &[NodeId]) {
        *self.cut.lock().unwrap() = nodes.to_vec();
    }

    fn writer(&self, epoch: u64) -> Writer<Direct> {
        let net = Direct { replicas: self.replicas.clone(), cut: self.cut.clone(), inbox: VecDeque::new(), now: Duration::ZERO };
        Writer::new(net, Config { witness: self.witness, ..config(epoch * EPOCH_STEP, &[1, 2, 3]) })
    }

    fn holds(&self, node: usize) -> Block {
        self.replicas[node - 1].lock().unwrap().engine.read(1, 0).unwrap()
    }
}

fn mend(w: &mut Writer<Direct>) {
    for _ in 0..400 {
        match w.maintain().unwrap() {
            Step::Idle => return,
            Step::Wait(d) => w.net().now += d,
            Step::Progress => {}
        }
    }
}

/// Nobody has what was confirmed, and one has what was written after. The disk goes on with a hole, and that data is
/// as it was, in more than one, until somebody discards it.
#[test]
fn the_last_copy_is_put_aside() {
    let t = Last::new(None);
    t.away(&[2]);
    let mut w = t.writer(2);
    w.take().unwrap();
    t.away(&[]);
    mend(&mut w);
    assert_eq!(w.read(0), Err(Error::Unreadable(0)), "{}", w.status().explanation);
    assert!(matches!(t.holds(2), Block::Lost(_)), "it was put aside to be able to go on");
    for epoch in 3..6 {
        let all = w.asides().unwrap();
        let [(place, Some(note))] = all[..] else { panic!("{all:?}") };
        assert_eq!((note.block, note.node, note.key.epoch, w.status().aside), (0, 2, EPOCH_STEP, Some(1)));
        assert_eq!(w.put_aside(place).unwrap(), (note, vec![2; BLOCK]), "byte by byte");
        // Whichever is there has it.
        t.away(if epoch == 4 { &[1] } else { &[2] });
        w = t.writer(epoch);
        w.take().unwrap();
    }
    t.away(&[]);
    mend(&mut w);
    let place = w.asides().unwrap()[0].0;
    assert!(matches!(w.discard(&[place + 2]), Err(Error::Invalid(_))));
    w.discard(&[place]).unwrap();
    assert_eq!((w.asides().unwrap(), w.status().aside), (vec![], Some(0)));
    w.write(0, &[3; BLOCK]).unwrap();
    mend(&mut w);
    assert_eq!((w.read(0), w.status().health), (Ok(vec![3; BLOCK]), Health::Healthy), "{}", w.status().explanation);
    let mut w = t.writer(7);
    w.take().unwrap();
    assert_eq!(w.asides().unwrap(), vec![], "it does not come back");
}

/// All of them are at hand from the beginning, and there is no room to put anything aside.
#[test]
fn one_that_cannot_let_go_of_its_data_still_serves() {
    let t = Last::new(Some(3));
    t.away(&[]);
    let mut w = t.writer(2);
    w.take().unwrap();
    for n in 0..MAX_ASIDE as u64 {
        w.write(ASIDE + 2 * n, &[9; BLOCK]).unwrap();
    }
    mend(&mut w);
    let s = w.status();
    assert!(s.health != Health::NoQuorum, "{}", s.explanation);
    w.write(5, &[7; BLOCK]).unwrap();
    assert_eq!(w.read(5).unwrap(), vec![7; BLOCK]);
    let kept = w.asides().unwrap().iter().any(|(_, a)| a.is_some_and(|a| a.node == 2));
    // What it had is aside, where it was, or in use.
    assert!(kept || matches!(t.holds(2), Block::Good(_, d) if d == [2; BLOCK]) || w.read(0) == Ok(vec![2; BLOCK]), "{}", w.status().explanation);
}

/// With a witness, the only copy at hand does not go on without data that the other one may have. It waits for it.
#[test]
fn with_a_witness_the_one_away_is_waited_for() {
    let t = Last::new(Some(3));
    t.away(&[2]);
    let mut w = t.writer(2);
    assert!(matches!(w.take(), Err(Error::NoQuorum(_))));
    assert!(matches!(t.holds(2), Block::Good(_, d) if d == [2; BLOCK]));
    // The same one goes on when it is back: what was confirmed is still lost, and the other data is not given for it.
    t.away(&[]);
    w.take().unwrap();
    mend(&mut w);
    assert_eq!(w.read(0), Err(Error::Unreadable(0)), "{}", w.status().explanation);
    let all = w.asides().unwrap();
    assert!(matches!(all[..], [(_, Some(a))] if a.node == 2 && a.block == 0), "{all:?}");
    assert_eq!(w.put_aside(all[0].0).unwrap().1, vec![2; BLOCK]);
}

/// If there is no room to put it aside, whoever has it is left as it is, and it is said.
#[test]
fn what_cannot_be_put_aside_stays_where_it_is() {
    let t = Last::new(None);
    t.away(&[2]);
    let mut w = t.writer(2);
    w.take().unwrap();
    for n in 0..MAX_ASIDE as u64 {
        w.write(ASIDE + 2 * n, &[9; BLOCK]).unwrap();
    }
    t.away(&[]);
    mend(&mut w);
    let s = w.status();
    assert!(!s.replicas[&2].current && s.explanation.contains("cannot be put aside"), "{}", s.explanation);
    assert!(matches!(t.holds(2), Block::Good(_, d) if d == [2; BLOCK]), "it was written over");
    w.write(1, &[5; BLOCK]).unwrap();
    // Once there is room it goes on by itself.
    w.discard(&[ASIDE]).unwrap();
    mend(&mut w);
    assert!(w.status().replicas[&2].current, "{}", w.status().explanation);
    assert!(w.asides().unwrap().iter().any(|(_, a)| a.is_some_and(|a| a.node == 2)));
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

/// The one that had the disk is left alone with its own copy, which answers it at once and does not know of anybody else.
/// Another one takes the disk and writes. Nothing of what the first one has at hand can be given to its machine, whether the
/// others do not hear it or tell it that it is no longer the owner. If a read stops asking them, this fails.
#[test]
fn its_own_copy_is_not_enough_to_read() {
    for (seed, witness) in (0..100).flat_map(|s| [(s, None), (s, Some(3))]) {
        let ids: Vec<NodeId> = vec![1, 2, 3];
        let disks = ids.iter().map(|n| {
            let d = SimDisk::new(*n as u64);
            Engine::format(Box::new(d.clone()), Format::New).unwrap();
            (*n, d)
        });
        let net = SimNet::new(seed, NetConfig::PERFECT, disks.collect(), EngineConfig::default(), 2);
        net.readers(100);
        for (writer, node) in [(0, 2), (0, 3), (1, 1)] {
            net.schedule(ms(1000), Chaos::Block(writer, node));
        }
        // Its own copy never hears of the other one.
        net.schedule(ms(5000), Chaos::Unblock);
        net.schedule(ms(5000), Chaos::Block(1, 1));
        let cfg = |epoch, near| Config { timeout: ms(100), retry: ms(10), near: Some(near), witness, scrub: 0, ..config(epoch * EPOCH_STEP, &ids) };
        std::thread::scope(|s| {
            let (first, second) = (net.endpoint(0), net.endpoint(1));
            s.spawn(|| {
                first.start();
                let mut w = Writer::new(first, cfg(1, 1));
                w.take().unwrap();
                w.write(0, &[1; BLOCK]).unwrap();
                for _ in 0..20 {
                    assert_eq!(w.read(0).unwrap(), [1; BLOCK], "seed {seed}");
                    w.net().sleep(ms(10));
                }
                w.net().sleep(ms(2000));
                for i in 0..20 {
                    let r = w.read(0);
                    assert!(matches!(r, Err(Error::NoQuorum(_) | Error::Fenced(_))), "seed {seed}, read {i}: the disk is of another one, and this gave {:?}", r.map(|d| d[0]));
                }
                w.net().sleep(ms(4000));
                // The others are back, and tell it.
                for i in 0.. {
                    match w.read(0) {
                        Err(Error::Fenced(_)) => break,
                        Err(Error::NoQuorum(_)) if i < 50 => {
                            _ = w.maintain();
                            w.net().sleep(ms(20));
                        }
                        r => panic!("seed {seed}: {:?}", r.map(|d| d[0])),
                    }
                }
            });
            s.spawn(|| {
                second.start();
                second.sleep(ms(1500));
                let mut w = Writer::new(second, cfg(2, 2));
                w.take().unwrap();
                w.write(0, &[2; BLOCK]).unwrap();
                assert_eq!(w.read(0).unwrap(), [2; BLOCK], "seed {seed}");
            });
        });
        assert!(net.stats().fronted > 0);
    }
}

/// What is read apart from the thread that writes is what there was, or nothing: never something else, however much is
/// written, cleaned and deleted meanwhile.
#[test]
fn reading_while_it_is_written_and_cleaned() {
    let dir = std::env::temp_dir().join(format!("oxhive-view-{:x}", oxhive_store::random().unwrap()));
    let open = || Box::new(oxhive_store::disk::FileDisk::open(&dir).unwrap());
    Engine::format(open(), Format::New).unwrap();
    let mut e = Engine::open(open(), EngineConfig { segment: 1_000_000, capacity: 1 << 30 }).unwrap();
    let view = e.view();
    let blocks: Vec<u64> = (0..64).collect();
    let filled = |v: u64, b: u64| vec![(v * 31 + b) as u8 | 1; BLOCK];
    // The last version that is on disk.
    let (done, over) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicBool::new(false));
    use std::sync::atomic::Ordering::SeqCst;
    std::thread::scope(|s| {
        let readers: Vec<_> = (0..4).map(|r| {
            let (view, blocks, done, over) = (view.clone(), &blocks, &done, &over);
            s.spawn(move || {
                let (mut good, mut gone) = (0u64, 0u64);
                while !over.load(SeqCst) {
                    let least = done.load(SeqCst);
                    let Some((_, plan)) = view.look(1, blocks) else { continue };
                    // Long enough for its files to be deleted.
                    while r == 0 && done.load(SeqCst) < least + 30 && !over.load(SeqCst) {
                        std::thread::yield_now();
                    }
                    for (b, found) in plan.read(view.files(), true).unwrap().into_iter().enumerate() {
                        match found {
                            None => gone += 1,
                            Some(Block::Good(k, d)) => {
                                assert!(k.version >= least, "version {} of block {b}, and {least} was already confirmed", k.version);
                                assert!(d == filled(k.version, b as u64), "block {b} is not what was written");
                                good += 1;
                            }
                            Some(Block::Absent) => assert_eq!(least, 0),
                            Some(Block::Lost(k)) => panic!("block {b} is lost, version {k:?}"),
                        }
                    }
                }
                (good, gone)
            })
        }).collect();
        for v in 1..=400 {
            let data: Vec<_> = blocks.iter().map(|b| filled(v, *b)).collect();
            let writes: Vec<_> = blocks.iter().zip(&data).map(|(b, d)| oxhive_store::engine::Write { block: *b, key: Key { epoch: 1, version: v }, data: Some(d) }).collect();
            e.write(1, &writes).unwrap();
            done.store(v, SeqCst);
            for _ in 0..3 {
                e.maintain(1 << 20).unwrap();
            }
        }
        over.store(true, SeqCst);
        let all: Vec<_> = readers.into_iter().map(|r| r.join().unwrap()).collect();
        println!("good and gone: {all:?}, {} segments left", e.segments());
        assert!(all.iter().skip(1).all(|a| a.0 > 0), "{all:?}");
        assert!(all.iter().any(|a| a.1 > 0), "nothing was deleted while it was read, so this proved nothing");
    });
    drop(e);
    let _ = std::fs::remove_dir_all(dir);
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
