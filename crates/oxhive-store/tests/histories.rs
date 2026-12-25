//! Random histories with disk, network and writer failures, verified by `checker`.

mod checker;

use checker::{Op, Outcome, check};
use oxhive_store::BLOCK;
use oxhive_store::engine;
use oxhive_store::engine::{Engine, Format};
use oxhive_store::proto::NodeId;
use oxhive_store::sim::{Chaos, Fault, NetConfig, Rng, SimDisk, SimEndpoint, SimNet, Stats};
use oxhive_store::writer::{Config, EPOCH_STEP, Error, Health, Step, Throttle, Writer};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn content(value: u64) -> Vec<u8> {
    let mut r = Rng(value);
    let rest = (1..BLOCK / 8).flat_map(|_| r.draw().to_le_bytes());
    if value == 0 { vec![0; BLOCK] } else { value.to_le_bytes().into_iter().chain(rest).collect() }
}

/// Value of a block that was read; one nobody could have written if the contents are not exact.
fn value(data: &[u8]) -> u64 {
    let v = u64::from_le_bytes(data[..8].try_into().unwrap());
    if data == content(v) { v } else { u64::MAX }
}

#[derive(Default)]
struct Log {
    ops: Vec<Op>,
    takeovers: BTreeMap<u64, u64>,
    unreadable: u64,
}

struct Client<'a> {
    w: Writer<SimEndpoint>,
    epoch: u64,
    writes: u64,
    log: &'a Mutex<Log>,
}

impl Client<'_> {
    fn take(&mut self) -> Result<(), Error> {
        self.w.take()?;
        let t = self.w.net().stamp();
        self.log.lock().unwrap().takeovers.entry(self.epoch).or_insert(t);
        Ok(())
    }

    fn write(&mut self, block: u64) -> Result<(), Error> {
        self.writes += 1;
        let value = self.epoch << 32 | self.writes;
        let start = self.w.net().stamp();
        let r = self.w.write(block, &content(value));
        let outcome = match &r {
            Ok(()) => Outcome::Ok,
            Err(Error::NoQuorum(_) | Error::Invalid(_)) => Outcome::Failed,
            Err(_) => Outcome::Unknown,
        };
        self.record(Op { epoch: self.epoch, block, write: true, value, start, end: 0, outcome });
        r
    }

    fn read(&mut self, block: u64) -> Result<(), Error> {
        let start = self.w.net().stamp();
        let r = self.w.read(block);
        if let Ok(d) = &r {
            self.record(Op { epoch: self.epoch, block, write: false, value: value(d), start, end: 0, outcome: Outcome::Ok });
        }
        r.map(|_| ())
    }

    fn record(&mut self, mut op: Op) {
        op.end = self.w.net().stamp();
        self.log.lock().unwrap().ops.push(op);
    }
}

#[derive(Default)]
struct Totals {
    acked: u64,
    unknown: u64,
    reads: u64,
    fenced: u64,
    unreadable: u64,
}

fn run(seed: u64) -> Result<(Totals, Stats), String> {
    let mut rng = Rng(seed);
    let nodes: Vec<NodeId> = (1..=if rng.chance(20) { 5 } else { 3 }).collect();
    // Two with data and one that only votes.
    let witness = (nodes.len() == 3 && rng.chance(40)).then_some(3);
    let writers = 2 + rng.below(3) as usize;
    let blocks = 3 + rng.below(4);
    let span = 100 + rng.below(500);
    let mut disks = BTreeMap::new();
    for n in &nodes {
        let d = SimDisk::new(rng.draw());
        Engine::format(Box::new(d.clone()), Format::New).unwrap();
        disks.insert(*n, d);
    }
    let bad = |rng: &mut Rng, max| if rng.chance(60) { rng.below(max) } else { 0 };
    let net_cfg = NetConfig { delay: 200 + rng.below(1500), drop: bad(&mut rng, 20), duplicate: bad(&mut rng, 20), straggle: bad(&mut rng, 10) };
    let net = SimNet::new(rng.draw(), net_cfg, disks, engine::Config { segment: 30_000, capacity: 1 << 30 }, writers + 1);

    // With N replicas, silent damage is tolerated on a minority: here, always the same one.
    // With a witness there are only two copies, so it is the witness.
    let victim = witness.unwrap_or(nodes[rng.below(nodes.len() as u64) as usize]);
    for _ in 0..rng.below(9) {
        let at = ms(rng.below(span));
        let node = nodes[rng.below(nodes.len() as u64) as usize];
        let what = match rng.below(15) {
            0..=2 => Chaos::PowerCut(node),
            3 => Chaos::PowerCutAll,
            4 | 5 => Chaos::DiskFault(node, rng.below(20), [Fault::Cut, Fault::Error, Fault::Full][rng.below(3) as usize]),
            6 => Chaos::Replace(victim),
            7..=8 => {
                net.schedule(at + ms(1), Chaos::PowerCut(victim));
                if seed.is_multiple_of(4) {
                    net.schedule(at, Chaos::FlipEnd(victim));
                    Chaos::FlipEnd(victim)
                } else {
                    Chaos::Flip(victim)
                }
            }
            9 | 10 => {
                // Its service, with the writer that lives in it or without any.
                net.schedule(at + ms(rng.below(300)), Chaos::Wake(node));
                Chaos::Hang(node, rng.chance(60).then(|| rng.below(writers as u64) as usize))
            }
            _ => {
                for a in 0..writers {
                    nodes.iter().filter(|_| rng.chance(40)).for_each(|n| net.schedule(at, Chaos::Block(a, *n)));
                }
                net.schedule(at + ms(rng.below(150)), Chaos::Unblock);
                continue;
            }
        };
        net.schedule(at, what);
    }
    let end = ms(span + 1500);
    net.schedule(end, Chaos::Settle);

    let log = Mutex::new(Log::default());
    let fenced = AtomicU64::new(0);
    let mut seeds: Vec<Rng> = (0..=writers).map(|_| Rng(rng.draw())).collect();
    let result = std::thread::scope(|s| {
        let mut threads = Vec::new();
        for (actor, mut rng) in seeds.drain(..).enumerate() {
            let endpoint = net.endpoint(actor);
            let (nodes, log, fenced) = (&nodes, &log, &fenced);
            threads.push(s.spawn(move || {
                endpoint.start();
                let last = actor == writers;
                let epoch = actor as u64 + 1;
                endpoint.sleep(if last { end + ms(50) } else { ms(rng.below(1 + span * actor as u64 / writers as u64)) });
                let cfg = Config {
                    vol: 1,
                    blocks,
                    epoch: epoch * EPOCH_STEP,
                    nonce: rng.draw(),
                    nodes: nodes.iter().copied().collect(),
                    timeout: ms(40),
                    retry: ms(5),
                    guard: None,
                    witness,
                    near: None,
                    beat: ms(20),
                    repair: Throttle::new(50 << 20),
                    scrub: 20_000,
                };
                let mut c = Client { w: Writer::new(endpoint, cfg), epoch, writes: 0, log };
                if last { finish(&mut c, blocks) } else { disturb(&mut c, &mut rng, blocks, fenced) }
            }));
        }
        let mut result = Ok(());
        for t in threads {
            match t.join() {
                Ok(r) => result = result.and(r),
                Err(p) => {
                    let text = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
                    result = Err(format!("panic: {}", text.unwrap_or_default()));
                }
            }
        }
        result
    });
    result?;
    let (log, stats) = (log.into_inner().unwrap(), net.stats());
    check(&log.ops, &log.takeovers)?;
    let count = |write, outcome| log.ops.iter().filter(|o| o.write == write && o.outcome == outcome).count() as u64;
    if log.unreadable > 0 && (stats.flips + stats.replaced == 0 || count(true, Outcome::Unknown) == 0) {
        return Err("unreadable block with no damage or unconfirmed writes to explain it".into());
    }
    let totals = Totals {
        acked: count(true, Outcome::Ok),
        unknown: count(true, Outcome::Unknown),
        reads: count(false, Outcome::Ok),
        fenced: fenced.into_inner(),
        unreadable: log.unreadable,
    };
    Ok((totals, stats))
}

/// An ordinary writer, which keeps trying even after being replaced.
fn disturb(c: &mut Client, rng: &mut Rng, blocks: u64, fenced: &AtomicU64) -> Result<(), String> {
    for _ in 0..6 {
        match c.take() {
            Ok(()) => break,
            Err(Error::Fenced(_)) => break,
            Err(_) => c.w.net().sleep(ms(rng.below(30))),
        }
    }
    let mut after = 0;
    for _ in 0..12 + rng.below(20) {
        let block = rng.below(blocks);
        let r = match rng.below(100) {
            0..=44 => c.write(block),
            45..=79 => c.read(block),
            _ => c.w.maintain().map(|_| ()),
        };
        if let Err(Error::Fenced(_)) = r {
            fenced.fetch_add(1, Ordering::Relaxed);
            after += 1;
            if after > 3 {
                break;
            }
        }
        if rng.chance(50) {
            c.w.net().sleep(ms(rng.below(20)));
        }
    }
    Ok(())
}

/// With everything fixed, the volume must open, be readable and become healthy again.
fn finish(c: &mut Client, blocks: u64) -> Result<(), String> {
    let mut tries = 0;
    while let Err(e) = c.take() {
        tries += 1;
        if tries > 20 {
            return Err(format!("does not recover with everything fixed: {e}"));
        }
        c.w.net().sleep(ms(20));
    }
    for round in 0..2 {
        for b in 0..blocks {
            match c.read(b) {
                Ok(()) => {}
                Err(Error::Unreadable(_)) => {
                    c.log.lock().unwrap().unreadable += 1;
                    // Overwriting it must fix it.
                    c.write(b).map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(format!("block {b} cannot be read with everything fixed: {e}")),
            }
        }
        for _ in 0..300 * (1 - round) {
            match c.w.maintain().map_err(|e| e.to_string())? {
                Step::Idle => break,
                Step::Wait(d) => c.w.net().sleep(d),
                Step::Progress => {}
            }
        }
    }
    let s = c.w.status();
    if s.health == Health::Healthy { Ok(()) } else { Err(format!("does not become healthy again: {}", s.explanation)) }
}

/// Runs seeds in parallel until the time or the requested count runs out.
fn campaign(first: u64, max: u64, time: Duration) {
    let (start, next) = (Instant::now(), AtomicU64::new(first));
    println!("seeds from {first}");
    let sum: [AtomicU64; 14] = Default::default();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(12);
    let failure = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while start.elapsed() < time && failure.lock().unwrap().is_none() {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= first.saturating_add(max) {
                        break;
                    }
                    match run(seed) {
                        Err(e) => *failure.lock().unwrap() = Some(format!("seed {seed}: {e}")),
                        Ok((t, s)) => {
                            let all = [1, t.acked, t.unknown, t.reads, t.fenced, t.unreadable, s.power_cuts, s.disk_faults, s.flips, s.replaced, s.corrupt_opens, s.messages, s.dropped, s.hangs];
                            sum.iter().zip(all).for_each(|(a, b)| _ = a.fetch_add(b, Ordering::Relaxed));
                        }
                    }
                }
            });
        }
    });
    if let Some(f) = failure.into_inner().unwrap() {
        panic!("{f}");
    }
    let names = ["histories", "confirmed writes", "unconfirmed", "reads", "old writer rejections", "unreadable blocks", "power cuts", "disk faults", "flipped bits", "replaced disks", "opens with damage", "messages", "dropped", "hangs"];
    let text: Vec<String> = names.iter().zip(&sum).map(|(n, v)| format!("{} {n}", v.load(Ordering::Relaxed))).collect();
    println!("{} in {:.0?}", text.join(", "), start.elapsed());
}

#[test]
fn random_histories() {
    campaign(1, 3000, ms(40_000));
}

/// OXHIVE_SECONDS=300 cargo test ... long -- --ignored --nocapture
#[test]
#[ignore = "long: OXHIVE_SECONDS (180 by default)"]
fn long() {
    let var = |n: &str| std::env::var(n).ok().and_then(|v| v.parse().ok());
    let first = var("OXHIVE_SEED").unwrap_or_else(|| oxhive_store::random().unwrap() >> 16);
    campaign(first, u64::MAX, Duration::from_secs(var("OXHIVE_SECONDS").unwrap_or(180)));
}

#[test]
#[ignore = "replays seed OXHIVE_SEED"]
fn one_seed() {
    campaign(std::env::var("OXHIVE_SEED").unwrap().parse().unwrap(), 1, ms(60_000));
}

#[test]
fn same_seed_same_history() {
    for seed in 1000..1010 {
        assert_eq!(run(seed).unwrap().1.trace, run(seed).unwrap().1.trace, "seed {seed}");
    }
}

// ---- The checker rejects what it must ----

fn op(epoch: u64, write: bool, value: u64, start: u64, end: u64, outcome: Outcome) -> Op {
    Op { epoch, block: 0, write, value, start, end, outcome }
}

#[test]
fn checker_catches_violations() {
    use Outcome::*;
    let none = BTreeMap::new();
    let second = BTreeMap::from([(1, 0), (2, 25)]);
    let bad = [
        ("confirmed write lost", vec![op(1, true, 5, 1, 2, Ok), op(1, false, 0, 3, 4, Ok)], &none),
        ("an old value returns", vec![op(1, true, 5, 1, 2, Ok), op(1, true, 6, 3, 4, Ok), op(1, false, 5, 5, 6, Ok)], &none),
        ("data nobody wrote", vec![op(1, false, 9, 1, 2, Ok)], &none),
        ("a rejected write appears", vec![op(1, true, 5, 1, 2, Failed), op(1, false, 5, 3, 4, Ok)], &none),
        ("a read value disappears", vec![op(1, true, 5, 1, 2, Unknown), op(2, false, 5, 30, 31, Ok), op(2, false, 0, 32, 33, Ok)], &second),
        ("an unconfirmed write reappears", vec![op(1, true, 5, 1, 2, Unknown), op(2, false, 0, 30, 31, Ok), op(2, false, 5, 32, 33, Ok)], &second),
        ("unconfirmed write after the handover", vec![op(1, true, 5, 30, 31, Unknown), op(2, false, 5, 32, 33, Ok)], &second),
        ("an old writer confirms", vec![op(1, true, 5, 30, 31, Ok)], &second),
        ("an old writer reads", vec![op(1, false, 0, 30, 31, Ok)], &second),
    ];
    for (what, ops, takeovers) in bad {
        assert!(check(&ops, takeovers).is_err(), "not detected: {what}");
    }
    let good = [
        vec![op(1, true, 5, 1, 2, Unknown), op(2, false, 5, 30, 31, Ok), op(2, false, 5, 32, 33, Ok)],
        vec![op(1, true, 5, 1, 2, Unknown), op(2, false, 0, 30, 31, Ok), op(2, false, 0, 32, 33, Ok)],
        vec![op(1, true, 5, 1, 9, Ok), op(1, false, 0, 2, 3, Ok), op(1, false, 5, 4, 5, Ok)],
    ];
    for ops in good {
        check(&ops, &second).unwrap();
    }
}
