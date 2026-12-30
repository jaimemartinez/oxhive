//! Disk faults at every I/O point of the engine, and flipped bits.

use oxhive_store::disk::Disk;
use oxhive_store::engine::{Block, Config, Engine, Error, Format, Meta, Write};
use oxhive_store::sim::{Fault, Rng, SimDisk};
use oxhive_store::{BLOCK, Key};
use std::collections::BTreeMap;

const VOL: u64 = 7;
const BLOCKS: u64 = 5;
const CFG: Config = Config { segment: 14_000, capacity: 1 << 30 };

/// Some are all zeros, which are stored without data.
fn content(version: u64) -> Vec<u8> {
    if version.is_multiple_of(5) {
        return Vec::new();
    }
    let mut r = Rng(version);
    (0..BLOCK / 8).flat_map(|_| r.draw().to_le_bytes()).collect()
}

fn formatted(seed: u64) -> SimDisk {
    let disk = SimDisk::new(seed);
    Engine::format(Box::new(disk.clone()), Format::New).unwrap();
    disk
}

/// What the client knows: last confirmed and last attempted version of each block.
#[derive(Clone, Default)]
struct Model {
    acked: BTreeMap<u64, u64>,
    tried: BTreeMap<u64, u64>,
    acked_epoch: u64,
    tried_epoch: u64,
}

/// A fixed mix of batches, promises, scrubs and compactions. Stops at the first error.
fn workload(e: &mut Engine, m: &mut Model, seed: u64, steps: u64) -> Result<(), Error> {
    let mut rng = Rng(seed);
    let base = m.tried.values().max().copied().unwrap_or(0).max(m.tried_epoch);
    for step in base + 1..=base + steps {
        match rng.below(10) {
            0..=5 => {
                let blocks: Vec<u64> = (0..BLOCKS).filter(|_| rng.chance(40)).collect();
                let data = content(step);
                let writes: Vec<Write> = blocks.iter().map(|b| Write { block: *b, key: Key { epoch: 1, version: step }, data: Some(&data) }).collect();
                m.tried.extend(blocks.iter().map(|b| (*b, step)));
                e.write(VOL, &writes)?;
                m.acked.extend(blocks.iter().map(|b| (*b, step)));
            }
            6..=7 => {
                m.tried_epoch = step;
                e.set_meta(VOL, Meta { blocks: BLOCKS, promised: (step, step), ..Meta::default() })?;
                m.acked_epoch = step;
            }
            8 => _ = e.scrub(10_000)?,
            _ if step % 3 == 0 => e.compact()?,
            _ => _ = e.clean(6_000)?,
        }
    }
    Ok(())
}

type State = (Vec<Block>, Option<Meta>);

fn state(e: &mut Engine) -> State {
    let together = e.read_many(VOL, &(0..BLOCKS).collect::<Vec<_>>()).unwrap();
    assert_eq!(together, (0..BLOCKS).map(|b| e.read(VOL, b).unwrap()).collect::<Vec<_>>());
    (together, e.meta(VOL))
}

/// A power cut must never look like corruption nor lose confirmed data.
fn verify(e: &mut Engine, m: &Model, what: &str) -> State {
    assert!(e.report().corruption.is_empty() && e.suspicion() == 0, "{what}: false corruption {:?}", e.report());
    let s = state(e);
    for (b, block) in s.0.iter().enumerate() {
        let b = b as u64;
        let acked = m.acked.get(&b).copied().unwrap_or(0);
        match block {
            Block::Absent => assert_eq!(acked, 0, "{what}: block {b} disappeared"),
            Block::Good(k, d) => {
                assert!(k.version >= acked && k.version <= m.tried[&b], "{what}: block {b} at version {k:?}, confirmed {acked}");
                assert!(*d == content(k.version), "{what}: block {b} has different contents");
            }
            Block::Lost(k) => panic!("{what}: block {b} lost at {k:?}"),
        }
    }
    let promised = s.1.unwrap_or_default().promised.0;
    assert!(promised >= m.acked_epoch && promised <= m.tried_epoch, "{what}: promise {promised}, confirmed {}", m.acked_epoch);
    s
}

fn revive(disk: &SimDisk, power: bool) {
    if power || disk.dead() { disk.power_cut() } else { disk.restart() }
}

fn parallel(n: u64, f: impl Fn(u64) + Sync) {
    let next = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    f(i);
                }
            });
        }
    });
}

#[test]
fn every_io_point() {
    const STEPS: u64 = 26;
    let runs = std::sync::atomic::AtomicU64::new(0);
    let mut points = 0;
    for seed in [1, 2, 3] {
        let clean = formatted(seed);
        let mut e = Engine::open(Box::new(clean.clone()), CFG).unwrap();
        workload(&mut e, &mut Model::default(), seed, STEPS).unwrap();
        let total = clean.ops();
        points += total;
        parallel(total * 6, |i| {
            let (at, fault) = (i / 6, [Fault::Cut, Fault::Cut, Fault::Cut, Fault::Error, Fault::Error, Fault::Full][(i % 6) as usize]);
            let what = format!("seed {seed}, {fault:?} at operation {at}, variant {}", i % 6);
            let disk = SimDisk::new(seed);
            disk.reseed(seed * 1000 + i);
            disk.fail_in(at, fault);
            let mut m = Model::default();
            let ran = Engine::format(Box::new(disk.clone()), Format::New).and_then(|_| {
                let mut e = Engine::open(Box::new(disk.clone()), CFG)?;
                let r = workload(&mut e, &mut m, seed, STEPS);
                if r.is_err() {
                    // After a fault nothing else is accepted.
                    assert!(matches!(e.write(VOL, &[Write { block: 0, key: Key { epoch: 9, version: 9 }, data: None }]), Err(Error::Down(_))), "{what}");
                }
                r
            });
            assert!(disk.fired() || fault == Fault::Full || ran.is_ok(), "{what}: error without an injected fault");
            revive(&disk, i % 2 == 0);
            let mut e = match Engine::open(Box::new(disk.clone()), CFG) {
                Err(Error::NoFormat) if m.tried.is_empty() && m.tried_epoch == 0 => return,
                r => r.unwrap_or_else(|e| panic!("{what}: does not open: {e}")),
            };
            let seen = verify(&mut e, &m, &what);
            // What has been seen once must really be on disk.
            drop(e);
            disk.power_cut();
            let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap_or_else(|e| panic!("{what}: does not reopen: {e}"));
            assert!(verify(&mut e, &m, &what) == seen, "{what}: changed after another power cut");
            workload(&mut e, &mut m, i, 6).unwrap();
            verify(&mut e, &m, &what);
            runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
    }
    println!("{points} I/O points; {} faulty runs verified", runs.into_inner());
}

/// Another fault while recovering from the first, at every operation of the open.
#[test]
fn every_io_point_while_recovering() {
    recovering(9);
}

/// The same after every possible first fault, not one in nine.
#[test]
#[ignore = "long"]
fn every_io_point_while_recovering_long() {
    recovering(1);
}

fn recovering(stride: u64) {
    let (seed, steps) = (2, 26);
    let clean = formatted(seed);
    let first = clean.ops();
    let mut e = Engine::open(Box::new(clean.clone()), CFG).unwrap();
    workload(&mut e, &mut Model::default(), seed, steps).unwrap();
    let total = clean.ops() - first;
    let (points, runs) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
    parallel(total.div_ceil(stride), |i| {
        let at = i * stride;
        for (first_fault, power) in [(Fault::Cut, true), (Fault::Error, false)] {
            let disk = formatted(seed);
            disk.reseed(at);
            disk.fail_in(at, first_fault);
            let mut m = Model::default();
            let _ = Engine::open(Box::new(disk.clone()), CFG).and_then(|mut e| workload(&mut e, &mut m, seed, steps));
            revive(&disk, power);
            let probe = disk.snapshot();
            let before = probe.ops();
            let mut e = Engine::open(Box::new(probe.clone()), CFG).unwrap();
            let opening = probe.ops() - before;
            verify(&mut e, &m, "probe");
            points.fetch_add(opening, std::sync::atomic::Ordering::Relaxed);
            for inner in 0..opening {
                for (fault, power) in [(Fault::Cut, true), (Fault::Error, false), (Fault::Error, true)] {
                    let what = format!("{first_fault:?} at {at} and {fault:?} at {inner} while opening (power cut: {power})");
                    let disk = disk.snapshot();
                    disk.reseed(at * 1000 + inner);
                    disk.fail_in(inner, fault);
                    assert!(Engine::open(Box::new(disk.clone()), CFG).is_err() || disk.fired(), "{what}");
                    revive(&disk, power);
                    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap_or_else(|e| panic!("{what}: does not open: {e}"));
                    let seen = verify(&mut e, &m, &what);
                    drop(e);
                    disk.power_cut();
                    let mut e = Engine::open(Box::new(disk), CFG).unwrap_or_else(|e| panic!("{what}: does not reopen: {e}"));
                    assert!(verify(&mut e, &m, &what) == seen, "{what}: changed after another power cut");
                    runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    });
    println!("{} I/O points during recovery; {} runs", points.into_inner(), runs.into_inner());
}

/// Three faults in a row and no damage: while something is confirmed, and twice while opening. Nothing is
/// taken for damage, whatever was only in the cache.
#[test]
fn faults_in_a_row_are_never_damage() {
    let runs = std::sync::atomic::AtomicU64::new(0);
    // Whether the power goes as well, for each of them.
    let faults = [(Fault::Cut, true), (Fault::Error, false), (Fault::Error, true)];
    for what in 0..3 {
        const POINTS: u64 = 36;
        parallel(6 * POINTS * POINTS * 27, |i| {
            let (hows, first) = (i % 27, i / 27 % 6);
            let (second, third) = (i / 162 % POINTS, i / 162 / POINTS);
            let story = format!("{what} is being confirmed, faults at {first}, {second} and {third}, variant {hows}");
            let how = |n: u32| faults[(hows / 3u64.pow(n) % 3) as usize];
            let disk = formatted(13);
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
            e.set_meta(VOL, PROMISE).unwrap();
            confirm(&mut e, what).unwrap();
            disk.reseed(i);
            disk.fail_in(first, how(0).0);
            let _ = confirm(&mut e, (what + 1) % 3);
            drop(e);
            revive(&disk, how(0).1);
            for (at, how) in [(second, how(1)), (third, how(2))] {
                disk.fail_in(at, how.0);
                let _ = Engine::open(Box::new(disk.clone()), Config::default());
                revive(&disk, how.1);
            }
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
            assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
            remembers(&mut e, what, &story);
            runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
    }
    println!("{} runs", runs.into_inner());
}

/// The power goes with everything confirmed and leaves the last record of the log torn, which is no damage:
/// what says how much was confirmed is apart and whole. It goes again while opening, and once more in the
/// next opening. The end that is torn cannot be there while a copy of what was confirmed is written.
#[test]
fn a_torn_end_is_trimmed_before_vouching_for_the_rest() {
    let disk = formatted(18);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    (0..3).for_each(|what| confirm(&mut e, what).unwrap());
    drop(e);
    let (torn, cuts) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
    const POINTS: u64 = 26;
    parallel(POINTS * POINTS * 128, |i| {
        let (first, second, variant) = (i / 128 / POINTS, i / 128 % POINTS, i % 128);
        let story = format!("power cut at {first} of an opening and at {second} of the next, variant {variant}");
        let disk = disk.snapshot();
        // Every cut spoils something else.
        disk.reseed(3 * i);
        disk.power_cut();
        let look = Engine::open(Box::new(disk.snapshot()), Config::default()).unwrap();
        torn.fetch_add((look.report().torn_tail > 0) as u64, std::sync::atomic::Ordering::Relaxed);
        for (n, at) in [first, second].into_iter().enumerate() {
            disk.reseed(3 * i + 1 + n as u64);
            disk.fail_in(at, Fault::Cut);
            cuts.fetch_add(Engine::open(Box::new(disk.clone()), Config::default()).is_err() as u64, std::sync::atomic::Ordering::Relaxed);
            disk.power_cut();
        }
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
        (0..3).for_each(|what| remembers(&mut e, what, &story));
    });
    assert!(torn.into_inner() > 0 && cuts.into_inner() > 0, "nothing was torn or cut");
}

/// Several blocks written at once, of which some never reach the disk although the system believes so, and
/// a power cut while opening. The end that is trimmed can fall anywhere, and its place says nothing of what
/// precedes it.
#[test]
fn where_the_log_is_trimmed_says_nothing() {
    let disk = formatted(17);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    confirm(&mut e, 2).unwrap();
    drop(e);
    let probe = disk.snapshot();
    let start = probe.ops();
    drop(Engine::open(Box::new(probe.clone()), Config::default()).unwrap());
    let ops = probe.ops() - start + 6;
    let short = std::sync::atomic::AtomicU64::new(0);
    // An even and an odd number of blocks, a fault at each operation of confirming them.
    parallel(3 * 3 * ops * 64, |i| {
        let (blocks, at, cut) = (2 + i % 3, i / 3 % 3, i / 9 % ops);
        let story = format!("{blocks} blocks, error at {at}, power cut at {cut} of the opening, {i}");
        let disk = disk.snapshot();
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        disk.reseed(i);
        disk.fail_in(at, Fault::Error);
        let datas: Vec<_> = (0..blocks).map(|b| content(b + 6)).collect();
        let writes: Vec<_> = datas.iter().zip([0, 2, 3, 4]).map(|(d, block)| Write { block, key: Key { epoch: 3, version: 3 }, data: Some(d) }).collect();
        let _ = e.write(VOL, &writes);
        drop(e);
        disk.restart();
        disk.fail_in(cut, Fault::Cut);
        short.fetch_add(Engine::open(Box::new(disk.clone()), Config::default()).is_err() as u64, std::sync::atomic::Ordering::Relaxed);
        disk.power_cut();
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
        remembers(&mut e, 2, &story);
    });
    assert!(short.into_inner() > 0);
}

/// The fsync of the folder fails, and from then on the system believes that the name of a new file is on
/// disk: it never gets there. The power goes later, with everything else in order. What depended on that
/// file cannot be taken for damage: neither what says how much was confirmed nor a new segment.
#[test]
fn a_name_that_never_reaches_the_disk_is_not_damage() {
    let disk = formatted(16);
    let go = |disk: &SimDisk| Engine::open(Box::new(disk.clone()), Config::default());
    let mut e = go(&disk).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    (0..3).for_each(|what| confirm(&mut e, what).unwrap());
    drop(e);
    let probe = disk.snapshot();
    let start = probe.ops();
    go(&probe).unwrap();
    let (ops, lost) = (probe.ops() - start, std::sync::atomic::AtomicU64::new(0));
    parallel(ops * (ops + 1) * 16, |i| {
        let (at, cut) = (i / 16 % ops, i / 16 / ops);
        let story = format!("error at {at}, power cut at {cut}, variant {}", i % 16);
        let disk = disk.snapshot();
        disk.reseed(i);
        disk.fail_in(at, Fault::Error);
        let failed = go(&disk).err().expect("it did not fail").to_string();
        lost.fetch_add(failed.contains("directory fsync") as u64, std::sync::atomic::Ordering::Relaxed);
        disk.restart();
        // The last one is after having ended well.
        disk.fail_in(cut, Fault::Cut);
        let _ = go(&disk);
        disk.power_cut();
        let mut e = go(&disk).unwrap();
        assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
        (0..3).for_each(|what| remembers(&mut e, what, &story));
    });
    assert!(lost.into_inner() > 0, "that fsync never failed");
}

/// Everything is copied to a new segment and the old ones are deleted, but the fsync of the folder that
/// follows fails and the system forgets that they have to go. More is confirmed after the copy, and then the
/// power goes and the old ones are back, all of them. The copy is still a link of the log.
#[test]
fn what_was_deleted_and_comes_back_does_not_replace_its_copy() {
    let disk = formatted(19);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    confirm(&mut e, 2).unwrap();
    drop(e);
    let probe = disk.snapshot();
    let mut e = Engine::open(Box::new(probe.clone()), Config::default()).unwrap();
    let start = probe.ops();
    e.compact().unwrap();
    let ops = probe.ops() - start;
    parallel(ops * 3 * 64, |i| {
        let (at, kind) = (i / 192, i / 64 % 3);
        let (fault, power) = [(Fault::Error, false), (Fault::Error, true), (Fault::Cut, true)][kind as usize];
        let story = format!("{fault:?} at {at} of a compaction (power cut: {power}), variant {i}");
        let disk = disk.snapshot();
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        disk.reseed(i);
        disk.fail_in(at, fault);
        // A block that cannot be read is lost, which is another story.
        if e.compact().is_ok() {
            return;
        }
        drop(e);
        revive(&disk, power);
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        confirm(&mut e, 1).unwrap();
        drop(e);
        // The first opening decides what is kept, and the others find it.
        for n in 0..3 {
            disk.power_cut();
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
            assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}, opening {n}: {:?}", e.report());
            [1, 2].into_iter().for_each(|what| remembers(&mut e, what, &story));
        }
    });
}

/// A compaction is cut short, and so is the opening that follows, while it writes how much was confirmed. The
/// copy that was left halfway is not the end of the log, so its torn end says nothing.
#[test]
fn a_copy_left_halfway_is_not_the_end_of_the_log() {
    let disk = formatted(21);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    (1..3).for_each(|what| confirm(&mut e, what).unwrap());
    drop(e);
    let probe = disk.snapshot();
    let mut e = Engine::open(Box::new(probe.clone()), Config::default()).unwrap();
    let start = probe.ops();
    e.compact().unwrap();
    let ops = probe.ops() - start;
    const POINTS: u64 = 36;
    parallel(ops * POINTS * 64, |i| {
        let (first, second, variant) = (i / 64 / POINTS, i / 64 % POINTS, i % 64);
        let story = format!("power cut at {first} of a compaction and at {second} of the opening, variant {variant}");
        let disk = disk.snapshot();
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        disk.reseed(2 * i);
        disk.fail_in(first, Fault::Cut);
        let _ = e.compact();
        drop(e);
        disk.power_cut();
        disk.reseed(2 * i + 1);
        disk.fail_in(second, Fault::Cut);
        let _ = Engine::open(Box::new(disk.clone()), Config::default());
        disk.power_cut();
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
        (1..3).for_each(|what| remembers(&mut e, what, &story));
    });
}

/// The power goes while the log says that its oldest segment is not needed any more: that record reaches the
/// disk and the one before it does not. It is trimmed with the rest, so nothing can be deleted because of it.
#[test]
fn a_farewell_that_is_trimmed_deletes_nothing() {
    let disk = formatted(20);
    let mut m = Model::default();
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    workload(&mut e, &mut m, 1, 12).unwrap();
    let work = |e: &mut Engine| (0..12).try_for_each(|_| e.clean(6_000).map(drop));
    drop(e);
    let probe = disk.snapshot();
    let mut e = Engine::open(Box::new(probe.clone()), CFG).unwrap();
    let start = probe.ops();
    work(&mut e).unwrap();
    parallel((probe.ops() - start) * 128, |i| {
        let story = format!("power cut at {} of a cleaning, variant {}", i / 128, i % 128);
        let disk = disk.snapshot();
        let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
        disk.reseed(i);
        disk.fail_in(i / 128, Fault::Cut);
        let _ = work(&mut e);
        drop(e);
        for _ in 0..3 {
            disk.power_cut();
            verify(&mut Engine::open(Box::new(disk.clone()), CFG).unwrap(), &m, &story);
        }
    });
}

/// Every fault falls while a segment is created, copied, cleaned or deleted, while something is confirmed, or
/// while opening, which changes all of that too, and work goes on after each of them. OXHIVE_RUNS for more than a few, OXHIVE_SEED for one.
#[test]
fn faults_while_segments_change() {
    let var = |n: &str| std::env::var(n).ok().and_then(|v| v.parse::<u64>().ok());
    let (first, runs) = var("OXHIVE_SEED").map_or((0, var("OXHIVE_RUNS").unwrap_or(20_000)), |s| (s, var("OXHIVE_RUNS").unwrap_or(1)));
    let (faults, cuts) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
    parallel(runs, |i| {
        let seed = first + i;
        let mut rng = Rng(seed);
        let disk = formatted(rng.draw());
        let mut m = Model::default();
        let mut e = Some(Engine::open(Box::new(disk.clone()), CFG).unwrap());
        for round in 0..8 {
            let what = format!("seed {seed}, round {round}");
            if let Some(e) = &mut e {
                let steps = rng.below(5);
                workload(e, &mut m, rng.draw(), steps).unwrap();
            }
            // How long it takes, to fail anywhere in it.
            let (kind, work) = (rng.below(6), rng.draw());
            let change = |disk: &SimDisk, e: Option<Engine>, m: &mut Model| -> Result<Engine, Error> {
                let mut e = match e {
                    Some(e) if (1..5).contains(&kind) => e,
                    _ => Engine::open(Box::new(disk.clone()), CFG)?,
                };
                match kind {
                    1 | 2 => e.compact()?,
                    4 => workload(&mut e, m, work, 3)?,
                    3 => (0..6).try_for_each(|_| e.clean(6_000).map(drop))?,
                    // Only opening.
                    _ => {}
                }
                Ok(e)
            };
            let probe = disk.snapshot();
            let start = probe.ops();
            let again = e.is_some().then(|| Engine::open(Box::new(probe.clone()), CFG).unwrap());
            let opened = probe.ops();
            drop(change(&probe, again, &mut m.clone()).unwrap());
            let ops = probe.ops() - if !(1..5).contains(&kind) || e.is_none() { start } else { opened };
            let fault = [Fault::Cut, Fault::Cut, Fault::Error, Fault::Error, Fault::Full][rng.below(5) as usize];
            disk.fail_in(rng.below(ops.max(1)), fault);
            e = change(&disk, e.take(), &mut m).ok();
            faults.fetch_add(disk.fired() as u64, std::sync::atomic::Ordering::Relaxed);
            // A block that could not be read: that one is lost.
            if e.is_some() && disk.fired() && fault != Fault::Full {
                return;
            }
            if e.is_none() || rng.chance(30) {
                let power = disk.dead() || rng.chance(40);
                cuts.fetch_add(power as u64, std::sync::atomic::Ordering::Relaxed);
                revive(&disk, power);
                // Half of the times the next fault falls on what the last one left.
                e = None;
                if rng.chance(50) {
                    let mut now = Engine::open(Box::new(disk.clone()), CFG).unwrap_or_else(|e| panic!("{what}: does not open: {e}"));
                    verify(&mut now, &m, &what);
                    e = Some(now);
                }
            } else {
                disk.restart();
            }
        }
        drop(e);
        for _ in 0..2 {
            disk.power_cut();
            verify(&mut Engine::open(Box::new(disk.clone()), CFG).unwrap(), &m, &format!("seed {seed}, at the end"));
        }
    });
    println!("{runs} runs, {} faults and {} power cuts", faults.into_inner(), cuts.into_inner());
}

/// The fsync of the newest copy of what is confirmed fails and leaves it torn on disk, while what is read is
/// still good. The power goes while the next opening writes the other one: both are torn if this one was
/// not made good first, and that is what damage looks like.
#[test]
fn the_newest_copy_is_made_good_before_the_other_one() {
    let torn = std::sync::atomic::AtomicU64::new(0);
    // Up to the first of the two copies, which is where it goes.
    const POINTS: u64 = 24;
    parallel(1500, |i| {
        let disk = formatted(23);
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        e.set_meta(VOL, PROMISE).unwrap();
        confirm(&mut e, 2).unwrap();
        let marks = |d: &SimDisk| {
            let mut buf = vec![0; 3 * 4096];
            d.clone().read("marks", 0, &mut buf).unwrap();
            buf
        };
        let before = marks(&disk);
        disk.reseed(i);
        // The log is written and fsynced, and then this file is.
        disk.fail_in(3, Fault::Error);
        assert!(confirm(&mut e, 1).is_err());
        drop(e);
        disk.restart();
        let on_disk = disk.snapshot();
        on_disk.power_cut();
        let there = marks(&on_disk);
        if there == before || there == marks(&disk) {
            return;
        }
        torn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for n in 0..POINTS * 256 {
            let story = format!("variant {i}, power cut at {} of the opening, variant {}", n / 256, n % 256);
            let disk = disk.snapshot();
            disk.reseed(n);
            disk.fail_in(n / 256, Fault::Cut);
            let _ = Engine::open(Box::new(disk.clone()), Config::default());
            disk.power_cut();
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
            assert!(e.suspicion() == 0 && e.report().corruption.is_empty(), "{story}: {:?}", e.report());
            remembers(&mut e, 2, &story);
        }
    });
    assert!(torn.into_inner() > 0, "it never was torn");
}

/// Every flipped bit is harmless, reported on its block or makes the replica suspect.
#[test]
fn bit_flips() {
    let disk = formatted(5);
    let mut m = Model::default();
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    workload(&mut e, &mut m, 5, 22).unwrap();
    let expected = state(&mut e);
    drop(e);
    let mut spots = Vec::new();
    for (name, len) in disk.files() {
        // Every possible header in full and a sample of the data.
        spots.extend((0..len).filter(|b| b % 128 < 2 || b % 37 == 0 || b % (128 + BLOCK) < 128).map(|b| (name.clone(), b)));
    }
    let counts = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
    parallel(spots.len() as u64, |i| {
        let (name, byte) = &spots[i as usize];
        let what = format!("{name}, byte {byte}");
        let disk = disk.snapshot();
        disk.flip(name, *byte, (i % 8) as u8);
        let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap_or_else(|e| panic!("{what}: {e}"));
        let got = state(&mut e);
        let suspicious = e.suspicion() > 0;
        assert!(!suspicious || !e.report().corruption.is_empty(), "{what}: suspicion without explanation");
        for (b, (g, x)) in got.0.iter().zip(&expected.0).enumerate() {
            let known_loss = matches!((g, x), (Block::Lost(k), Block::Good(j, _)) if k == j);
            // Even from a suspect replica, whatever is returned must have been written as is.
            let genuine = match g {
                Block::Good(k, d) => *d == content(k.version),
                _ => true,
            };
            assert!(genuine && (g == x || known_loss || suspicious), "{what}: block {b}: stale or false data without notice");
        }
        assert!(got.1 == expected.1 || suspicious, "{what}: metadata lost without notice");
        let kind = if suspicious { 2 } else { (got != expected) as usize };
        counts[kind].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Suspicion is not forgotten on reopening.
        let level = e.suspicion();
        drop(e);
        disk.power_cut();
        assert_eq!(Engine::open(Box::new(disk), CFG).unwrap().suspicion(), level, "{what}");
    });
    let [harmless, block, replica] = counts.map(|c| c.into_inner());
    println!("{} bits: {harmless} harmless, {block} reported on their block, {replica} make the replica suspect", spots.len());
    assert!(harmless > 0 && block > 0 && replica > 0);
}

/// One bad sector can wipe out both the last confirmed batch and the mark that vouches for it.
#[test]
fn losing_the_last_batch_and_its_mark_is_noticed() {
    for blocks in 1..=3u64 {
        let disk = formatted(11);
        let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
        let data = content(1);
        let put = |e: &mut Engine, version| {
            let writes: Vec<Write> = (0..blocks).map(|block| Write { block, key: Key { epoch: 1, version }, data: Some(&data) }).collect();
            e.write(VOL, &writes).unwrap();
        };
        put(&mut e, 1);
        let (name, before) = disk.files().pop().unwrap();
        put(&mut e, 2);
        let (_, after) = disk.files().pop().unwrap();
        drop(e);
        // Damage every unit from each point of the batch to the end.
        for from in (before..after - 128).step_by(128) {
            let disk = disk.snapshot();
            (from..after).step_by(128).for_each(|unit| disk.flip(&name, unit, 0));
            let mut e = Engine::open(Box::new(disk), Config::default()).unwrap();
            let noticed = |b| e.suspicion() > 0 || e.lost(VOL).any(|x| x == b);
            assert!((0..blocks).any(noticed), "{blocks} blocks, damage from {from}: went unnoticed");
            assert!(e.suspicion() > 0 || !matches!(e.read(VOL, blocks - 1).unwrap(), Block::Good(k, _) if k.version == 1));
        }
    }
}

/// Whether everything confirmed is there, or it is known what is not.
fn admits(e: &mut Engine, expected: &State, what: &str) {
    if e.suspicion() > 0 {
        return;
    }
    let got = state(e);
    for (b, (g, x)) in got.0.iter().zip(&expected.0).enumerate() {
        assert!(g == x || matches!((g, x), (Block::Lost(k), Block::Good(j, _)) if k >= j), "{what}: block {b}: stale data without notice");
    }
    assert!(got.1 == expected.1, "{what}: {:?} forgotten without notice: {:?}", expected.1, got.1);
}

const PROMISE: Meta = Meta { blocks: BLOCKS, promised: (2, 2), sealed: 0, healthy: 0, guard: 0 };

/// The last thing confirmed is damaged together with its mark, and the first times that the replica
/// is opened something else fails halfway. What was seen then cannot be forgotten: a promise, a seal
/// or a write that is no longer there would pass for one that never was.
fn opens_halfway(kind: &str, put: impl Fn(&mut Engine)) {
    let runs = std::sync::atomic::AtomicU64::new(0);
    let disk = formatted(12);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    e.write(VOL, &[Write { block: 1, key: Key { epoch: 1, version: 1 }, data: Some(&content(1)) }]).unwrap();
    let (name, before) = disk.files().pop().unwrap();
    put(&mut e);
    let expected = state(&mut e);
    let after = disk.files().pop().unwrap().1;
    drop(e);
    // Its header or its contents, with the mark or without it.
    for (byte, mark) in [(before, true), (before, false), (after - 129, true), (after - 129, false)] {
        let disk = disk.snapshot();
        disk.flip(&name, byte, 0);
        if mark {
            disk.flip(&name, after - 128, 0);
        }
        let probe = disk.snapshot();
        let start = probe.ops();
        admits(&mut Engine::open(Box::new(probe.clone()), Config::default()).unwrap(), &expected, kind);
        let ops = probe.ops() - start + 2;
        parallel(ops * ops * 4, |i| {
            let (first, second, how) = (i / 4 / ops, i / 4 % ops, i % 4);
            let (fault, power) = ([Fault::Cut, Fault::Error][how as usize % 2], how >= 2);
            let what = format!("{kind}, damage at {byte} (mark: {mark}), {fault:?} at {first} and at {second} while opening (power cut: {power})");
            let disk = disk.snapshot();
            disk.reseed(i);
            for at in [first, second] {
                disk.fail_in(at, fault);
                if let Ok(mut e) = Engine::open(Box::new(disk.clone()), Config::default()) {
                    disk.restart();
                    admits(&mut e, &expected, &what);
                }
                revive(&disk, power);
            }
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap_or_else(|e| panic!("{what}: does not open: {e}"));
            admits(&mut e, &expected, &what);
            drop(e);
            disk.power_cut();
            admits(&mut Engine::open(Box::new(disk), Config::default()).unwrap(), &expected, &what);
            runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
    }
    println!("{} runs", runs.into_inner());
}

#[test]
fn a_damaged_seal_is_not_forgotten_if_opening_fails_halfway() {
    opens_halfway("a seal", |e| e.set_meta(VOL, Meta { sealed: 2, ..PROMISE }).unwrap());
}

#[test]
fn a_damaged_promise_is_not_forgotten_if_opening_fails_halfway() {
    opens_halfway("a promise", |e| e.set_meta(VOL, Meta { promised: (3, 3), ..PROMISE }).unwrap());
}

#[test]
fn a_damaged_write_is_not_forgotten_if_opening_fails_halfway() {
    opens_halfway("a write", |e| e.write(VOL, &[Write { block: 1, key: Key { epoch: 2, version: 2 }, data: Some(&content(1)) }]).unwrap());
}

/// The three things that a replica confirms, and that it cannot forget.
fn confirm(e: &mut Engine, what: usize) -> Result<(), Error> {
    match what {
        0 => e.set_meta(VOL, Meta { promised: (3, 3), ..PROMISE }),
        1 => e.set_meta(VOL, Meta { sealed: 2, ..PROMISE }),
        _ => e.write(VOL, &[Write { block: 1, key: Key { epoch: 2, version: 2 }, data: Some(&content(1)) }]),
    }
}

/// With where it is in the log: its file, and from where to where with its mark.
fn confirmed(what: usize) -> (SimDisk, Engine, String, usize, usize) {
    let disk = formatted(13);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    e.write(VOL, &[Write { block: 1, key: Key { epoch: 1, version: 1 }, data: Some(&content(1)) }]).unwrap();
    let (name, before) = disk.files().pop().unwrap();
    confirm(&mut e, what).unwrap();
    let after = disk.files().pop().unwrap().1;
    (disk, e, name, before, after)
}

/// Whether what was confirmed in `confirm` is there, or it is known that it may not be. Anything that
/// was only tried may be there too.
fn remembers(e: &mut Engine, what: usize, story: &str) {
    if e.suspicion() > 0 {
        return;
    }
    let meta = e.meta(VOL).unwrap_or_default();
    let there = match what {
        0 => meta.promised >= (3, 3),
        1 => meta.sealed >= 2,
        _ => matches!(e.read(VOL, 1).unwrap(), Block::Good(k, _) | Block::Lost(k) if k.epoch == 2),
    };
    assert!(there, "{story}: forgotten without notice");
}

/// The last thing confirmed is damaged together with its mark, and something else that was being written
/// after it is cut short. The end of the log no longer says that the first one was confirmed.
#[test]
fn a_later_write_cut_short_does_not_hide_damage() {
    let runs = std::sync::atomic::AtomicU64::new(0);
    type Later = fn(&mut Engine) -> Result<(), Error>;
    let later: [Later; 5] = [
        |e| e.set_meta(VOL, Meta { guard: 5, ..Meta::default() }),
        |e| e.write(VOL, &[Write { block: 2, key: Key { epoch: 1, version: 9 }, data: Some(&content(1)) }]),
        |e| e.write(VOL, &[2, 3].map(|block| Write { block, key: Key { epoch: 1, version: 9 }, data: Some(&[]) })),
        |e| e.compact(),
        |e| e.clean(6_000).map(drop),
    ];
    for what in 0..3 {
        let (.., name, before, after) = confirmed(what);
        for (byte, mark) in [(before, true), (before, false), (after - 129, true), (after - 129, false)] {
            parallel(later.len() as u64 * 8 * 16, |i| {
                let (then, at, how) = (i as usize % later.len(), i / 5 % 8, i / 40);
                let story = format!("{what} confirmed, damage at {byte} (mark: {mark}), then {then} fails at {at}, variant {how}");
                // The same engine goes on, as opening it again would begin another segment.
                let (disk, mut e, ..) = confirmed(what);
                disk.reseed(i);
                disk.fail_in(at, if how % 2 == 0 { Fault::Cut } else { Fault::Error });
                let _ = later[then](&mut e);
                drop(e);
                let (len, power) = (disk.files().iter().find(|f| f.0 == name).map_or(0, |f| f.1), how % 4 >= 2);
                // It may have been cleaned already.
                if len >= after {
                    disk.flip(&name, byte, 0);
                    if mark {
                        disk.flip(&name, after - 128, 0);
                    }
                }
                revive(&disk, power);
                remembers(&mut Engine::open(Box::new(disk.clone()), Config::default()).unwrap(), what, &story);
                disk.power_cut();
                remembers(&mut Engine::open(Box::new(disk), Config::default()).unwrap(), what, &story);
                runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        }
    }
    println!("{} runs", runs.into_inner());
}

/// Damage, an opening that fails after having sealed the log but not on disk, and more damage.
#[test]
fn damage_in_two_times_is_not_hidden_by_the_opening_between() {
    for what in 0..3 {
        let (disk, _, name, before, after) = confirmed(what);
        parallel(40 * 4 * 16, |i| {
            let (at, how) = (i / 4 % 40, i % 4);
            let story = format!("{what} confirmed, {i}: opening fails at {at}, variant {how}");
            let disk = disk.snapshot();
            disk.reseed(i);
            disk.flip(&name, after - 129, 0);
            disk.fail_in(at, if how < 2 { Fault::Cut } else { Fault::Error });
            let _ = Engine::open(Box::new(disk.clone()), Config::default());
            revive(&disk, how % 2 == 0);
            if disk.files().iter().any(|f| f.0 == name && f.1 >= after) {
                disk.flip(&name, after - 128, 0);
                disk.flip(&name, before, 1);
            }
            disk.power_cut();
            remembers(&mut Engine::open(Box::new(disk.clone()), Config::default()).unwrap(), what, &story);
            disk.power_cut();
            remembers(&mut Engine::open(Box::new(disk), Config::default()).unwrap(), what, &story);
        });
    }
}

/// Every segment as it was before `marks`: without the file, nor what says in each one that there is one.
fn as_before(disk: &SimDisk) {
    disk.delete("marks");
    let mut d = disk.clone();
    for (name, _) in disk.files() {
        let mut head = [0; 128];
        d.read(&name, 0, &mut head).unwrap();
        assert_eq!(head[48], 1);
        head[48] = 0;
        let sum = blake3::keyed_hash(&[0; 32], &head[..112]);
        head[112..].copy_from_slice(&sum.as_bytes()[..16]);
        d.write(&name, 0, &head).unwrap();
        d.sync(&name).unwrap();
    }
    d.sync_dir().unwrap();
}

fn bytes(disk: &SimDisk) -> Vec<(String, Vec<u8>)> {
    let mut d = disk.clone();
    disk.files().into_iter().map(|(n, len)| { let mut b = vec![0; len]; d.read(&n, 0, &mut b).unwrap(); (n, b) }).collect()
}

/// A folder from before `marks` is refused, both to open it and to make it again, and nothing changes in it.
#[test]
fn a_folder_from_before_the_marks_is_refused_and_left_alone() {
    for steps in [0, 1, 20] {
        let disk = formatted(20);
        if steps > 0 {
            workload(&mut Engine::open(Box::new(disk.clone()), CFG).unwrap(), &mut Model::default(), 20, steps).unwrap();
        }
        as_before(&disk);
        let was = bytes(&disk);
        for _ in 0..2 {
            let e = Engine::open(Box::new(disk.clone()), CFG).err().expect("it was opened").to_string();
            assert!(e.contains("experimental version") && e.contains("nothing in it has been changed"), "{e}");
            for mode in [Format::New, Format::Replacement] {
                assert!(matches!(Engine::format(Box::new(disk.clone()), mode), Err(Error::AlreadyFormatted)));
            }
            assert!(was == bytes(&disk), "it was changed");
            disk.power_cut();
        }
    }
}

/// What a later version wrote is neither read as if it were understood nor thrown away, whichever segment says so.
#[test]
fn a_folder_of_a_later_format_is_refused_and_left_alone() {
    for (last, old) in [(true, 0), (true, 1), (false, 1)] {
        let disk = formatted(25);
        workload(&mut Engine::open(Box::new(disk.clone()), CFG).unwrap(), &mut Model::default(), 25, 20).unwrap();
        let files: Vec<String> = disk.files().into_iter().map(|(n, _)| n).filter(|n| n != "marks").collect();
        assert!(files.len() > 1, "one segment says nothing of the rest");
        let name = if last { files.last() } else { files.first() }.unwrap();
        let (mut d, mut head) = (disk.clone(), [0; 128]);
        d.read(name, 0, &mut head).unwrap();
        assert_eq!((head[48], head[80]), (1, 0));
        // As the next format says it, and as one that also said that it has `marks` would.
        (head[48], head[80]) = (old, 2);
        let sum = blake3::keyed_hash(&[0; 32], &head[..112]);
        head[112..].copy_from_slice(&sum.as_bytes()[..16]);
        d.write(name, 0, &head).unwrap();
        // All of it on the drive, so that the cut itself changes nothing.
        disk.files().iter().for_each(|(n, _)| d.sync(n).unwrap());
        d.sync_dir().unwrap();
        let was = bytes(&disk);
        for _ in 0..2 {
            let e = Engine::open(Box::new(disk.clone()), CFG).err().expect("it was opened").to_string();
            assert!(e.contains("later version of Oxhive") && e.contains("nothing in it has been changed") && e.contains("update this node"), "{e}");
            for mode in [Format::New, Format::Replacement] {
                assert!(matches!(Engine::format(Box::new(disk.clone()), mode), Err(Error::AlreadyFormatted)));
            }
            assert!(was == bytes(&disk), "it was changed");
            disk.power_cut();
            assert!(was == bytes(&disk), "something was left without flushing");
        }
    }
}

/// Creating a folder is cut at any point, and so is making it again. It never looks like one that lost
/// something, nor like one from before, and in the end it can be used.
#[test]
fn a_folder_created_halfway_is_made_again() {
    for mode in [Format::New, Format::Replacement] {
        let level = (mode == Format::Replacement) as u64;
        let (halves, wholes) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
        const POINTS: u64 = 26;
        parallel(POINTS * POINTS * 64, |i| {
            let (first, second, how) = (i / 64 / POINTS, i / 64 % POINTS, i % 64);
            let story = format!("{mode:?}, fails at {first} and at {second}, variant {how}");
            let disk = SimDisk::new(i);
            for at in [first, second] {
                disk.fail_in(at, if how % 2 == 0 { Fault::Cut } else { Fault::Error });
                if let Err(e) = Engine::format(Box::new(disk.clone()), mode) {
                    assert!(matches!(e, Error::Down(_)), "{story}: {e}");
                }
                revive(&disk, how % 4 >= 2);
                match Engine::open(Box::new(disk.snapshot()), CFG) {
                    Ok(e) => { assert!(e.suspicion() == level && e.report().corruption.is_empty(), "{story}: {:?}", e.report()); wholes.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }
                    Err(Error::NoFormat) => halves.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    Err(e) => panic!("{story}: {e}"),
                };
            }
            Engine::format(Box::new(disk.clone()), mode).unwrap_or_else(|e| panic!("{story}: {e}"));
            disk.power_cut();
            let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
            assert!(e.suspicion() == level, "{story}");
            e.set_meta(VOL, PROMISE).unwrap();
            confirm(&mut e, 2).unwrap();
            drop(e);
            disk.power_cut();
            remembers(&mut Engine::open(Box::new(disk.clone()), Config::default()).unwrap(), 2, &story);
            assert!(matches!(Engine::format(Box::new(disk), mode), Err(Error::AlreadyFormatted)), "{story}: made again after using it");
        });
        assert!(halves.into_inner() > 0 && wholes.into_inner() > 0);
    }
}

/// One that was in use and has lost the file, or the log, or whose file is damaged, is not a new one.
#[test]
fn a_folder_that_lost_its_marks_is_not_new() {
    let disk = formatted(21);
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    workload(&mut e, &mut Model::default(), 21, 20).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    drop(e);
    let logs: Vec<String> = disk.files().into_iter().map(|f| f.0).filter(|n| n != "marks").collect();
    let without = |names: &[String]| { let d = disk.snapshot(); names.iter().for_each(|n| d.delete(n)); d };
    let damaged = disk.snapshot();
    [4096 + 40, 8192 + 40].into_iter().for_each(|at| damaged.flip("marks", at, 0));
    for (what, d) in [("without marks", without(&["marks".into()])), ("without the log", without(&logs)), ("with its marks damaged", damaged)] {
        for mode in [Format::New, Format::Replacement] {
            assert!(matches!(Engine::format(Box::new(d.clone()), mode), Err(Error::AlreadyFormatted)), "{what}: made again");
        }
        match Engine::open(Box::new(d), CFG) {
            Ok(e) => assert!(e.suspicion() > 0 && !e.healthy(VOL), "{what}: it votes"),
            Err(e) => assert!(matches!(e, Error::NoFormat) && what == "without the log", "{what}: {e}"),
        }
    }
}

/// The newest segment vanishes or gets shorter, or what says how much was confirmed does.
#[test]
fn a_log_that_ends_too_soon_is_noticed() {
    let disk = formatted(15);
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    workload(&mut e, &mut Model::default(), 15, 20).unwrap();
    e.set_meta(VOL, Meta { promised: (99, 1), ..PROMISE }).unwrap();
    drop(e);
    let (name, len) = disk.files().pop().unwrap();
    let noticed = |disk: SimDisk, what: &str| {
        let e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
        assert!(e.suspicion() > 0 && !e.healthy(VOL), "{what}: went unnoticed");
        let level = e.suspicion();
        drop(e);
        disk.power_cut();
        assert_eq!(Engine::open(Box::new(disk), CFG).unwrap().suspicion(), level, "{what}: once written down it is not found again");
    };
    for file in [&name[..], "marks"] {
        let disk = disk.snapshot();
        disk.delete(file);
        noticed(disk, &format!("without {file}"));
    }
    // The last one is the mark, which nobody misses.
    for to in (0..len - 128).step_by(64) {
        let mut disk = disk.snapshot();
        disk.truncate(&name, to as u64).unwrap();
        noticed(disk, &format!("cut at {to}"));
    }
    let mut disk = disk.snapshot();
    disk.truncate("marks", 100).unwrap();
    noticed(disk, "without anything in the marks");
}

/// Two flipped bits anywhere, power cuts and faults while opening, after any mix of work.
#[test]
fn damage_and_failed_openings() {
    damaged_openings(1, 4000);
}

/// OXHIVE_SEED and OXHIVE_RUNS
#[test]
#[ignore = "long"]
fn damage_and_failed_openings_long() {
    let var = |n: &str, d| std::env::var(n).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    damaged_openings(var("OXHIVE_SEED", 1_000_000), var("OXHIVE_RUNS", 1_000_000));
}

fn damaged_openings(from: u64, runs: u64) {
    let (noticed, whole) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0));
    parallel(runs, |i| {
        let seed = from + i;
        let what = format!("seed {seed}");
        let mut rng = Rng(seed);
        let disk = formatted(seed);
        let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
        workload(&mut e, &mut Model::default(), seed, 1 + rng.below(20)).unwrap();
        let expected = state(&mut e);
        // Something else that is never confirmed. It has the version that is there, or none.
        if rng.chance(50) {
            disk.fail_in(rng.below(3), if rng.chance(50) { Fault::Cut } else { Fault::Error });
            let _ = e.rehearse(VOL);
        }
        drop(e);
        revive(&disk, rng.chance(50));
        // Close to the end is where a torn batch and a damaged one look the same.
        let files: Vec<_> = disk.files().into_iter().filter(|f| f.1 > 0).collect();
        for _ in 0..1 + rng.below(2) {
            let (name, len) = &files[if rng.chance(75) { files.len() - 1 } else { rng.below(files.len() as u64) as usize }];
            let near = if rng.chance(70) { (*len).min(1024) } else { *len };
            // Of the marks, only where there is something.
            let at = if name == "marks" { 4096 * (1 + rng.below(2) as usize) + rng.below(128) as usize } else { len - 1 - rng.below(near as u64) as usize };
            disk.flip(name, at, rng.below(8) as u8);
        }
        for _ in 0..rng.below(4) {
            disk.fail_in(rng.below(40), if rng.chance(50) { Fault::Cut } else { Fault::Error });
            if let Ok(mut e) = Engine::open(Box::new(disk.clone()), CFG) {
                disk.restart();
                admits(&mut e, &expected, &what);
            }
            revive(&disk, rng.chance(50));
        }
        let mut e = match Engine::open(Box::new(disk.clone()), CFG) {
            // Without the header of its only segment it does not vote either.
            Err(Error::NoFormat) => return,
            r => r.unwrap_or_else(|e| panic!("{what}: does not open: {e}")),
        };
        admits(&mut e, &expected, &what);
        let hurt = e.suspicion() > 0 || state(&mut e) != expected;
        if hurt { &noticed } else { &whole }.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    println!("{} noticed, {} with everything", noticed.into_inner(), whole.into_inner());
}

#[test]
fn missing_segment_is_noticed() {
    let disk = formatted(6);
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    workload(&mut e, &mut Model::default(), 6, 20).unwrap();
    drop(e);
    let files = disk.files();
    assert!(files.len() > 2);
    for (name, _) in &files[..files.len() - 1] {
        let disk = disk.snapshot();
        disk.delete(name);
        let e = Engine::open(Box::new(disk), CFG).unwrap();
        assert!(e.suspicion() > 0 && !e.healthy(VOL), "missing {name} went unnoticed");
    }
}

#[test]
fn damage_in_blocks_read_together_is_only_that_of_the_damaged() {
    let disk = formatted(8);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    let data: Vec<_> = (0..6).map(content).collect();
    let writes: Vec<_> = (0..6).map(|b| Write { block: b, key: Key { epoch: 1, version: b + 1 }, data: (b != 3).then_some(&data[b as usize][..]).or(Some(&[])) }).collect();
    e.write(VOL, &writes).unwrap();
    let good = |b: u64| Block::Good(Key { epoch: 1, version: b + 1 }, if b == 3 { vec![] } else { content(b) });
    // Not in order, one of them twice and one that was never written.
    let asked = [4, 5, 0, 1, 2, 3, 4, 7, 5];
    let whole: Vec<_> = asked.iter().map(|b| if *b == 7 { Block::Absent } else { good(*b) }).collect();
    assert_eq!(e.read_many(VOL, &asked).unwrap(), whole);
    // The data of block 1, and the header of block 4. Those of zeros are only a header: 0, 3 and 5.
    let (name, _) = disk.files().pop().unwrap();
    disk.flip(&name, 2 * 128 + 128 + 200, 3);
    disk.flip(&name, 3 * 128 + 2 * (128 + BLOCK) + 40, 3);
    let lost = |b: u64| Block::Lost(Key { epoch: 1, version: b + 1 });
    let hurt: Vec<_> = asked.iter().map(|b| match b { 7 => Block::Absent, 1 | 4 => lost(*b), b => good(*b) }).collect();
    assert_eq!(e.read_many(VOL, &asked).unwrap(), hurt);
}

#[test]
fn scrub_finds_silent_damage_and_forgets_nothing() {
    let disk = formatted(8);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    for b in 0..BLOCKS {
        e.write(VOL, &[Write { block: b, key: Key { epoch: 1, version: b + 1 }, data: Some(&content(b + 1)) }]).unwrap();
    }
    // Block 2's record starts after the header and two data and mark pairs.
    let (name, _) = disk.files().pop().unwrap();
    disk.flip(&name, 128 + 2 * (BLOCK + 256) + 50, 3);
    while !e.scrub(4096).unwrap().wrapped {}
    assert_eq!(e.lost(VOL).collect::<Vec<_>>(), [2]);
    // The header was unreadable; compacting in time, the replica knows what is missing and trusts the rest.
    while e.untidy() {
        e.maintain(0).unwrap();
    }
    drop(e);
    let mut e = Engine::open(Box::new(disk), Config::default()).unwrap();
    assert_eq!(e.suspicion(), 0);
    let all: Vec<u64> = (0..BLOCKS).collect();
    let many = e.read_many(VOL, &all).unwrap();
    assert_eq!(many, all.iter().map(|b| e.read(VOL, *b).unwrap()).collect::<Vec<_>>());
    assert_eq!(e.read(VOL, 2).unwrap(), Block::Lost(Key { epoch: 1, version: 3 }));
    e.write(VOL, &[Write { block: 2, key: Key { epoch: 1, version: 3 }, data: Some(&content(3)) }]).unwrap();
    assert_eq!(e.read(VOL, 2).unwrap(), Block::Good(Key { epoch: 1, version: 3 }, content(3)));
}

#[test]
fn capacity_and_format() {
    let disk = SimDisk::new(9);
    assert!(matches!(Engine::open(Box::new(disk.clone()), CFG), Err(Error::NoFormat)));
    Engine::format(Box::new(disk.clone()), Format::Replacement).unwrap();
    let mut e = Engine::open(Box::new(disk.clone()), Config { segment: 14_000, capacity: 40_000 }).unwrap();
    assert!(!e.healthy(VOL), "a replacement disk must not vote");
    let data = content(1);
    let mut put = |b: u64, v: u64| e.write(VOL, &[Write { block: b, key: Key { epoch: 1, version: v }, data: Some(&data) }]);
    // Rewriting always fits, thanks to compaction; more blocks than space do not.
    (1..60).for_each(|v| put(v % 3, v).unwrap());
    let full = (3..20).find(|b| put(*b, 100).is_err()).expect("must fill up");
    assert!(matches!(put(full, 100), Err(Error::NoSpace)));
    assert!(matches!(e.read(VOL, 0).unwrap(), Block::Good(..)), "reads still work without space");
    drop(e);
    assert!(matches!(Engine::format(Box::new(disk), Format::New), Err(Error::AlreadyFormatted)));
}

/// The same engine on real files.
#[test]
fn real_files() {
    let dir = std::env::temp_dir().join(format!("oxhive-store-{}-{}", std::process::id(), oxhive_store::random().unwrap()));
    let open = || oxhive_store::disk::FileDisk::open(&dir);
    Engine::format(Box::new(open().unwrap()), Format::New).unwrap();
    let mut m = Model::default();
    for seed in 0..4 {
        let mut e = Engine::open(Box::new(open().unwrap()), CFG).unwrap();
        assert!(open().is_err(), "two processes cannot share a directory");
        verify(&mut e, &m, "real files");
        workload(&mut e, &mut m, seed, 25).unwrap();
        verify(&mut e, &m, "real files");
    }
    let mut d = open().unwrap();
    assert!(d.list().unwrap().len() > 1);
    drop(d);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// OXHIVE_DIR, in the drive to measure. Writes of 4 KiB confirmed one after another by one replica.
#[test]
#[ignore = "measures"]
fn speed() {
    let dir = std::path::PathBuf::from(std::env::var("OXHIVE_DIR").unwrap()).join("speed");
    let open = || Box::new(oxhive_store::disk::FileDisk::open(&dir).unwrap());
    Engine::format(open(), Format::New).unwrap();
    let mut e = Engine::open(open(), Config::default()).unwrap();
    e.set_meta(VOL, Meta { blocks: 1 << 20, ..Meta::default() }).unwrap();
    let (data, began, mut took) = (content(1), std::time::Instant::now(), Vec::new());
    while began.elapsed().as_secs() < 15 {
        let (t, n) = (std::time::Instant::now(), took.len() as u64);
        e.write(VOL, &[Write { block: n * 7919 % (1 << 20), key: Key { epoch: 1, version: n + 1 }, data: Some(&data) }]).unwrap();
        took.push(t.elapsed().as_micros());
    }
    let n = took.len();
    took.sort_unstable();
    println!("speed: {} writes per second; median {} us, 99% {} us, 99.9% {} us, worst {} us", n / 15, took[n / 2], took[n * 99 / 100], took[n * 999 / 1000], took[n - 1]);
    drop(e);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A machine that writes more than what is looked at: each look ends all the same, and finds what is damaged since long ago.
#[test]
fn a_look_at_everything_ends_while_more_is_written() {
    let disk = formatted(9);
    let mut e = Engine::open(Box::new(disk.clone()), CFG).unwrap();
    let write = |e: &mut Engine, blocks: std::ops::Range<u64>, version: u64| {
        let data = content(1);
        let writes: Vec<Write> = blocks.map(|b| Write { block: b, key: Key { epoch: 1, version }, data: Some(&data) }).collect();
        e.write(VOL, &writes).unwrap();
    };
    (0..60).for_each(|b| write(&mut e, b..b + 1, 1));
    let (name, _) = disk.files().into_iter().filter(|f| f.0.starts_with("seg-")).nth(2).unwrap();
    disk.flip(&name, 128 + 500, 3);
    let looks = (1..=400).find(|n| {
        let whole = e.scrub(4096).unwrap().wrapped;
        write(&mut e, 100..104, 1 + n);
        whole
    });
    assert!(looks.is_some(), "it runs after what is written, and never begins again");
    assert_eq!(e.lost(VOL).count(), 1);
    assert_eq!(e.looks(), (1, 1));
}
