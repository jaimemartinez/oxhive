//! Single replicas, TCP transport, explained status and executable.

use oxhive_store::engine::{Block, Config as EngineConfig, Engine, Format};
use oxhive_store::proto::{Item, Lease, NodeId, Request, Response, Transport};
use oxhive_store::replica::Replica;
use oxhive_store::sim::{Chaos, NetConfig, SimDisk, SimEndpoint, SimNet};
use oxhive_store::tcp::{self, TcpTransport};
use oxhive_store::writer::{Config, Error, Health, Step, Writer};
use oxhive_store::{BLOCK, Key};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
        repair_rate: 1 << 30,
        scrub: 1 << 20,
    }
}

#[test]
fn replica_rejects_old_and_twin_writers() {
    let mut r = replica(1, Format::New);
    let lease = |epoch, nonce| Lease { vol: 1, epoch, nonce };
    let write = |epoch, joining| Request::Write { items: vec![Item { block: 0, key: Key { epoch, version: 1 }, data: Some(vec![1; BLOCK]) }], joining };
    let prepare = || Request::Prepare { blocks: 10 };
    assert_eq!(r.handle(lease(3, 7), write(3, true)), Response::NotReady, "no writing without a promise");
    assert!(matches!(r.handle(lease(3, 7), prepare()), Response::Ok(_)));
    assert!(matches!(r.handle(lease(3, 7), prepare()), Response::Ok(_)), "repeating is harmless");
    assert_eq!(r.handle(lease(3, 8), prepare()), Response::Fenced { epoch: 3 }, "same epoch, another writer");
    assert_eq!(r.handle(lease(3, 7), write(3, false)), Response::NotReady, "no confirming without a seal");
    assert!(matches!(r.handle(lease(3, 7), Request::Seal { suspicion: 0 }), Response::Ok(_)));
    assert_eq!(r.handle(lease(3, 7), write(3, false)), Response::Written);
    assert!(matches!(r.handle(lease(4, 9), prepare()), Response::Ok(_)));
    for req in [prepare(), write(3, false), write(3, true), Request::Beat, Request::Read { block: 0 }, Request::Seal { suspicion: 0 }] {
        assert_eq!(r.handle(lease(3, 7), req), Response::Fenced { epoch: 4 });
    }
    assert!(matches!(r.handle(lease(5, 1), Request::Prepare { blocks: 11 }), Response::Failed(_)), "the size is fixed");
    let outside = Request::Write { items: vec![Item { block: 10, key: Key { epoch: 4, version: 1 }, data: None }], joining: true };
    assert!(matches!(r.handle(lease(4, 9), outside), Response::Failed(_)));
}

#[test]
fn replacement_votes_only_after_rebuild() {
    let mut r = replica(2, Format::Replacement);
    let lease = Lease { vol: 1, epoch: 1, nonce: 1 };
    assert!(matches!(r.handle(lease, Request::Prepare { blocks: 10 }), Response::Ok(s) if !s.healthy && s.suspicion == 1));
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

#[test]
fn repair_respects_bandwidth() {
    simulated(3, &[(0, Chaos::Block(0, 3)), (1000, Chaos::Unblock)], |net, ids| {
        let rate = 256 << 10;
        let mut w = Writer::new(net, Config { timeout: ms(50), retry: ms(5), repair_rate: rate, scrub: 0, ..config(1, ids) });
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
        self.now += if next.is_some() { ms(1) } else { timeout };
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

#[test]
fn over_tcp() {
    let mut addrs = BTreeMap::new();
    let mut replicas = Vec::new();
    for n in 1..=3 {
        let r = Arc::new(Mutex::new(replica(n as u64, Format::New)));
        let l = tcp::listen("127.0.0.1:0".parse().unwrap()).unwrap();
        addrs.insert(n, l.local_addr().unwrap());
        replicas.push(r.clone());
        std::thread::spawn(move || tcp::serve(l, r));
    }
    let mut old = Writer::new(TcpTransport::new(addrs.clone()).unwrap(), config(1, &[1, 2, 3]));
    old.take().unwrap();
    for b in 0..40 {
        old.write(b, &[b as u8; BLOCK]).unwrap();
    }
    let mut new = Writer::new(TcpTransport::new(addrs).unwrap(), config(2, &[1, 2, 3]));
    new.take().unwrap();
    assert_eq!(old.write(0, &[99; BLOCK]), Err(Error::Fenced(2)));
    for b in 0..40 {
        assert_eq!(new.read(b).unwrap(), [b as u8; BLOCK]);
    }
    let end = Instant::now() + Duration::from_secs(10);
    while new.maintain().unwrap() != Step::Idle {
        assert!(Instant::now() < end, "{}", new.status().explanation);
    }
    for r in replicas {
        assert!(matches!(r.lock().unwrap().engine.read(1, 7).unwrap(), Block::Good(_, d) if d == [7; BLOCK]));
    }
}

#[test]
fn tcp_only_loopback() {
    assert!(tcp::listen("0.0.0.0:0".parse().unwrap()).is_err());
    assert!(TcpTransport::new([(1, "192.0.2.1:80".parse().unwrap())].into()).is_err());
}

fn get(addr: &str, path: &str, host: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn binary() {
    let exe = env!("CARGO_BIN_EXE_oxhive-store");
    let dir = std::env::temp_dir().join(format!("oxhive-store-bin-{}-{}", std::process::id(), oxhive_store::random().unwrap()));
    let serve = |expect: &str| {
        let mut child = Command::new(exe)
            .args(["--listen", "127.0.0.1:0", "--supervised", "--data"])
            .arg(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        let addr = line.trim().rsplit("//").next().unwrap().to_string();
        assert!(get(&addr, "/healthz", &addr).starts_with("HTTP/1.1 200"));
        let status = get(&addr, "/v1/status", &addr);
        assert!(status.starts_with("HTTP/1.1 200") && status.contains(expect), "{status}");
        assert!(get(&addr, "/v1/status", "evil.example").starts_with("HTTP/1.1 403"));
        assert!(get(&addr, "/other", &addr).starts_with("HTTP/1.1 404"));
        drop(child.stdin.take());
        let end = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > end {
                child.kill().unwrap();
                panic!("does not exit when standard input closes");
            }
            std::thread::sleep(ms(20));
        }
    };
    let run = |args: &[&str]| Command::new(exe).args(args).arg("--data").arg(&dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success();
    serve("is not formatted");
    assert!(run(&["--format", "new"]));
    assert!(!run(&["--format", "new", "--listen", "127.0.0.1:0"]), "must not format twice");
    serve("\"state\":\"ok\"");
    assert!(!run(&["--listen", "0.0.0.0:0"]), "must not listen outside loopback");
    std::fs::remove_dir_all(&dir).unwrap();
}
