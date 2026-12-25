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
fn confirm(e: &mut Engine, what: usize) {
    match what {
        0 => e.set_meta(VOL, Meta { promised: (3, 3), ..PROMISE }).unwrap(),
        1 => e.set_meta(VOL, Meta { sealed: 2, ..PROMISE }).unwrap(),
        _ => e.write(VOL, &[Write { block: 1, key: Key { epoch: 2, version: 2 }, data: Some(&content(1)) }]).unwrap(),
    }
}

/// With where it is in the log: its file, and from where to where with its mark.
fn confirmed(what: usize) -> (SimDisk, Engine, String, usize, usize) {
    let disk = formatted(13);
    let mut e = Engine::open(Box::new(disk.clone()), Config::default()).unwrap();
    e.set_meta(VOL, PROMISE).unwrap();
    e.write(VOL, &[Write { block: 1, key: Key { epoch: 1, version: 1 }, data: Some(&content(1)) }]).unwrap();
    let (name, before) = disk.files().pop().unwrap();
    confirm(&mut e, what);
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
    let later: [fn(&mut Engine) -> Result<(), Error>; 5] = [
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
        let files = disk.files();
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
