//! Random histories with disk, network and writer failures, verified by `checker`.

mod checker;

use checker::{Op, Outcome, check};
use oxhive_store::BLOCK;
use oxhive_store::engine;
use oxhive_store::engine::{Engine, Format};
use oxhive_store::proto::NodeId;
use oxhive_store::sim::{Chaos, Fault, Moment, NetConfig, Rng, SimDisk, SimEndpoint, SimNet, Stats};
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

/// Where the faults of a history fall.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    Anywhere,
    /// While another writer takes the volume.
    Change,
    /// In the replica that is given what it lacks, or in those that give it.
    Rebuild,
    /// The same, and it is a new disk.
    Replace,
    /// Disks without room, in any of those moments.
    Full,
    /// A replica finds out that it is damaged halfway through a change: it had promised, and had not sealed.
    Damage,
    /// Those at hand are not the ones of a moment ago: one that is behind takes part in a change with another one
    /// that does not get to the end of it, and what comes next finds it with the one that was away.
    Turns,
    /// Each writer sees different replicas, and the one that all of them see forgets what it promised.
    Apart,
    /// Drives that do not end what they were given to store, while their replicas go on answering the rest, and the writer
    /// that had the volume left alone with one of them.
    Stalled,
}

/// Each fault waits for its moment, and then for some operation of the disk: those of the files and those of
/// the folder. Most openings after it fail too, and the power goes once more.
fn aimed(aim: Aim, rng: &mut Rng, net: &SimNet, nodes: &[NodeId], victim: NodeId, span: u64, writers: usize) {
    net.schedule(ms(0), Chaos::Rough(60));
    for _ in 0..2 + rng.below(4) {
        let at = ms(rng.below(span));
        let node = nodes[rng.below(nodes.len() as u64) as usize];
        if aim == Aim::Damage {
            net.schedule(at, if rng.chance(50) { Chaos::Flip(victim) } else { Chaos::FlipEnd(victim) });
            let moment = [Moment::Take, Moment::Seal, Moment::Rebuild, Moment::Write][rng.below(4) as usize];
            net.schedule(at, Chaos::FaultAt(victim, moment, rng.below(14), Fault::Cut));
            continue;
        }
        if aim == Aim::Turns {
            let first = rng.below(nodes.len() as u64) as usize;
            let [a, b, c] = [0, 1, 2].map(|i| nodes[(first + i) % nodes.len()]);
            let away = |at, n| (0..writers).for_each(|w| net.schedule(at, Chaos::Block(w, n)));
            let (second, third) = (at + ms(20 + rng.below(80)), at + ms(110 + rng.below(80)));
            away(at, c);
            net.schedule(second, Chaos::Unblock);
            away(second, b);
            net.schedule(second, Chaos::FaultAt(a, Moment::Seal, rng.below(6), Fault::Cut));
            net.schedule(third, Chaos::Unblock);
            away(third, a);
            net.schedule(third + ms(50 + rng.below(100)), Chaos::Unblock);
            continue;
        }
        if aim == Aim::Apart {
            // The old writers do not reach the one that forgets until it has: before that, it would tell them that
            // there is a newer one.
            let others: Vec<NodeId> = nodes.iter().copied().filter(|n| *n != victim).collect();
            let forgets = at + ms(20 + rng.below(130));
            net.schedule(forgets, Chaos::Replace(victim));
            net.schedule(forgets, Chaos::Unblock);
            for w in 0..writers {
                let old = w < writers / 2;
                if old {
                    net.schedule(at, Chaos::Block(w, victim));
                }
                for n in others.iter().skip(old as usize).step_by(2) {
                    [at, forgets].into_iter().for_each(|t| net.schedule(t, Chaos::Block(w, *n)));
                }
            }
            net.schedule(forgets + ms(50 + rng.below(150)), Chaos::Unblock);
            continue;
        }
        if aim == Aim::Stalled {
            net.schedule(at, Chaos::Stall(node));
            net.schedule(at + ms(rng.below(200)), if rng.chance(70) { Chaos::Flow(node) } else { Chaos::PowerCut(node) });
            if rng.chance(50) {
                let w = rng.below(writers as u64) as usize;
                nodes.iter().filter(|n| **n != node).for_each(|n| net.schedule(at, Chaos::Block(w, *n)));
                net.schedule(at + ms(rng.below(200)), Chaos::Unblock);
            }
            // So that what is being read moves meanwhile.
            net.schedule(at, Chaos::FaultAt(nodes[rng.below(nodes.len() as u64) as usize], Moment::Write, rng.below(14), Fault::Cut));
            continue;
        }
        // The one that has to be brought up to date.
        let behind = if aim == Aim::Replace { victim } else { node };
        match aim {
            Aim::Replace => net.schedule(at, Chaos::Replace(victim)),
            Aim::Rebuild | Aim::Full => net.schedule(at, Chaos::PowerCut(behind)),
            _ => {}
        }
        let (moment, whose) = match (aim, rng.below(6)) {
            (Aim::Change, n) => ([Moment::Take, Moment::Seal][n as usize % 2], node),
            (Aim::Full, n) => ([Moment::Write, Moment::Take, Moment::Seal, Moment::Rebuild, Moment::Rebuild, Moment::Write][n as usize], behind),
            (_, 0..=2) => (Moment::Rebuild, behind),
            (_, 3) => (Moment::Seal, behind),
            // A block that one of them cannot read is lost there, so here only the power goes.
            _ => (Moment::Read, node),
        };
        let fault = match aim {
            Aim::Full => Fault::Full,
            _ if moment == Moment::Read => Fault::Cut,
            _ => [Fault::Cut, Fault::Error, Fault::Error][rng.below(3) as usize],
        };
        net.schedule(at, Chaos::FaultAt(whose, moment, rng.below(14), fault));
        if rng.chance(50) {
            net.schedule(at + ms(rng.below(250)), Chaos::PowerCut(whose));
        }
    }
}

/// The questions that do not wait for what is being stored are answered apart, most of them.
const READERS: u64 = 80;

fn run(seed: u64) -> Result<(Totals, Stats), String> {
    history(seed, Aim::Anywhere, READERS)
}

/// `readers`: see `SimNet::readers`. A seed is another history with it than without it.
fn history(seed: u64, aim: Aim, readers: u64) -> Result<(Totals, Stats), String> {
    let mut rng = Rng(seed);
    let nodes: Vec<NodeId> = (1..=if rng.chance(20) { 5 } else { 3 }).collect();
    // Two with data and one that only votes.
    let witness = (nodes.len() == 3 && rng.chance(40)).then_some(3);
    let writers = if matches!(aim, Aim::Turns | Aim::Apart) { 4 } else { 2 + rng.below(3) as usize };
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
    let net = SimNet::new(rng.draw(), net_cfg, disks, engine::Config { segment: if aim == Aim::Anywhere { 30_000 } else { 14_000 }, capacity: 1 << 30 }, writers + 1);
    net.witness(witness);
    net.readers(readers);

    // With N replicas, silent damage is tolerated on a minority: here, always the same one.
    // With a witness there are only two copies, so it is the witness.
    let victim = witness.unwrap_or(nodes[rng.below(nodes.len() as u64) as usize]);
    if aim != Aim::Anywhere {
        aimed(aim, &mut rng, &net, &nodes, victim, span, writers);
    }
    for _ in 0..if aim == Aim::Anywhere { rng.below(9) } else { 0 } {
        let at = ms(rng.below(span));
        let node = nodes[rng.below(nodes.len() as u64) as usize];
        if readers > 0 && rng.chance(20) {
            net.schedule(at, Chaos::Stall(node));
            net.schedule(at + ms(rng.below(200)), Chaos::Flow(node));
            continue;
        }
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
                    // Where an old writer would find what it had without asking anybody.
                    near: (readers > 0).then(|| nodes[actor % if witness.is_some() { 2 } else { nodes.len() }]),
                    beat: ms(20),
                    repair: Throttle::new(50 << 20),
                    scrub: 20_000,
                    forgiven: 0,
                    since: None,
                    seen: 0,
                    hear: Default::default(),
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
    // Several of these at once would stop a disk that has lost nothing.
    if let Some(w) = net.wronged() {
        return Err(format!("{w}{}", result.err().map_or(String::new(), |e| format!(" (and then: {e})"))));
    }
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
            // There is never enough damage in a history for this.
            Err(e @ Error::Forgotten(_)) => return Err(e.to_string()),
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
        if let Err(e @ Error::Forgotten(_)) = r {
            return Err(e.to_string());
        }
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
    // What was put aside is something that was written in that block, whole, and it is there until it is discarded.
    for (place, note) in c.w.asides().map_err(|e| e.to_string())? {
        let note = note.ok_or("what was put aside cannot be read")?;
        let (_, d) = c.w.put_aside(place).map_err(|e| format!("what was put aside of block {}: {e}", note.block))?;
        let v = if d.is_empty() { 0 } else { value(&d) };
        if v != 0 && !c.log.lock().unwrap().ops.iter().any(|o| o.write && o.block == note.block && o.value == v) {
            return Err(format!("nobody wrote in block {} what was put aside: {v:x}", note.block));
        }
        c.w.discard(&[place]).map_err(|e| e.to_string())?;
    }
    if !c.w.asides().map_err(|e| e.to_string())?.is_empty() {
        return Err("what was discarded is still there".into());
    }
    let s = c.w.status();
    if s.health == Health::Healthy { Ok(()) } else { Err(format!("does not become healthy again: {}", s.explanation)) }
}

/// Runs seeds in parallel until the time or the requested count runs out.
fn campaign(first: u64, max: u64, time: Duration) {
    aimed_campaign(Aim::Anywhere, READERS, first, max, time);
}

fn aimed_campaign(aim: Aim, readers: u64, first: u64, max: u64, time: Duration) {
    let (start, next) = (Instant::now(), AtomicU64::new(first));
    println!("{aim:?}, seeds from {first}, {readers}% answered apart");
    let sum: [AtomicU64; 20] = Default::default();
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
                    match history(seed, aim, readers) {
                        Err(e) => *failure.lock().unwrap() = Some(format!("{aim:?}, seed {seed}: {e}")),
                        Ok((t, s)) => {
                            let all = [1, t.acked, t.unknown, t.reads, t.fenced, t.unreadable, s.power_cuts, s.disk_faults, s.flips, s.replaced, s.corrupt_opens, s.messages, s.dropped, s.hangs, s.aside, s.late_seals, s.fronted, s.missed, s.stalls, s.past];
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
    let names = ["histories", "confirmed writes", "unconfirmed", "reads", "old writer rejections", "unreadable blocks", "power cuts", "disk faults", "flipped bits", "replaced disks", "opens with damage", "messages", "dropped", "hangs", "put aside", "late seals", "answered apart", "moved before being read", "drives stalled", "answered meanwhile"];
    let text: Vec<String> = names.iter().zip(&sum).map(|(n, v)| format!("{} {n}", v.load(Ordering::Relaxed))).collect();
    println!("{} in {:.0?}", text.join(", "), start.elapsed());
}

#[test]
fn random_histories() {
    campaign(1, 3000, ms(40_000));
}

/// The rare moments, each on its own. OXHIVE_SECONDS for each of them, OXHIVE_SEED to begin there.
#[test]
fn faults_in_the_rare_moments() {
    let var = |n: &str| std::env::var(n).ok().and_then(|v| v.parse().ok());
    let time = var("OXHIVE_SECONDS");
    for aim in [Aim::Change, Aim::Rebuild, Aim::Replace, Aim::Full, Aim::Damage, Aim::Turns, Aim::Apart, Aim::Stalled] {
        if std::env::var("OXHIVE_AIM").is_ok_and(|only| only != format!("{aim:?}")) {
            continue;
        }
        aimed_campaign(aim, READERS, var("OXHIVE_SEED").unwrap_or(1), if time.is_some() { u64::MAX } else { 1000 }, Duration::from_secs(time.unwrap_or(20)));
    }
}

/// Seen when an order to seal arrives, these seem to seal without data that another one has. It came late or again, or
/// the disk was dying and no longer read anything. All that was confirmed has to be there. In 100337308 and
/// 183302140966429 it was so: the other one had stored what it was sent, its answer was lost, and nobody asked it.
#[test]
fn a_late_seal_loses_nothing() {
    let aimed = [(Aim::Turns, 100_023_006), (Aim::Apart, 100_096_535), (Aim::Change, 100_212_148), (Aim::Replace, 100_337_308), (Aim::Damage, 100_000_379)];
    let anywhere = [163_648_766_242_598, 176_755_765_951_772, 183_302_140_966_429, 22_696_612_460_226].map(|s| (Aim::Anywhere, s));
    let mut wrong = Vec::new();
    for (aim, seed) in aimed.into_iter().chain(anywhere) {
        match history(seed, aim, 0) {
            Ok((t, s)) => println!("{aim:?}, seed {seed}: {} confirmed, {} reads, {} late seals", t.acked, t.reads, s.late_seals),
            Err(e) => wrong.push(format!("{aim:?}, seed {seed}: {e}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The power goes in the middle of a cleaning, and a replica with everything called itself damaged.
#[test]
fn a_cleaning_cut_short_is_not_damage() {
    aimed_campaign(Aim::Anywhere, 0, 273_537_686_598_507, 1, ms(60_000));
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
#[ignore = "replays seed OXHIVE_SEED, and those of before OXHIVE_READERS with 0"]
fn one_seed() {
    let readers = std::env::var("OXHIVE_READERS").map_or(READERS, |r| r.parse().unwrap());
    aimed_campaign(Aim::Anywhere, readers, std::env::var("OXHIVE_SEED").unwrap().parse().unwrap(), 1, ms(60_000));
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
