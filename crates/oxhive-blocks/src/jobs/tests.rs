// Own
//! What has to hold of a work, tried over the disks of `sim` with errors, stops and power cuts at any point.

use super::sim::{Cell, Fault, Op, Open, Plant, Rng, SECTOR, World};
use super::*;
use crate::Error;
use crate::node::{Node, Zeros};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

type Told = std::result::Result<(), String>;

/// Stops after some pieces, and answers the errors in one way for a while.
struct Whim {
    begins: AtomicU64,
    stop_after: u64,
    answer: Answer,
    /// So many errors are answered so, and the next one with `Fail`.
    patience: AtomicU64,
    under_way: AtomicU64,
    passed: AtomicU64,
}

impl Control for Whim {
    fn begin(&self) -> bool {
        let go = self.begins.fetch_add(1, SeqCst) < self.stop_after;
        self.under_way.fetch_add(go as u64, SeqCst);
        go
    }
    fn end(&self) {
        self.under_way.fetch_sub(1, SeqCst);
    }
    fn passed(&self, bytes: u64, _written: bool) {
        self.passed.fetch_add(bytes, SeqCst);
    }
    fn failed(&self, _side: Side, _error: &Error) -> Answer {
        match self.patience.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)) {
            Ok(_) => self.answer,
            Err(_) => Answer::Fail,
        }
    }
}

struct Chain {
    world: Arc<World>,
    /// From the deepest up.
    nodes: Vec<Arc<dyn Node>>,
}

fn chain(rng: &mut Rng) -> Chain {
    let world = Arc::new(World::new());
    let mut nodes: Vec<Arc<dyn Node>> = Vec::new();
    for id in 0..2 + rng.below(3) as usize {
        let cluster = SECTOR << rng.below(4);
        // Whole clusters of any of them.
        let clusters = (1 + rng.below(8)) * 4096 / cluster;
        let kind = rng.below(4);
        let cells = (0..clusters).map(|n| match rng.below(4) + kind {
            0..=2 => Cell::Nothing,
            3 => Cell::Zeros,
            _ => Cell::Data((0..cluster).map(|b| (1 + id as u64 * 50 + (n * 7 + b / SECTOR) % 50) as u8).collect()),
        });
        world.add(cluster, cells.collect(), id.checked_sub(1));
        nodes.push(Open::node(&world, id, nodes.last().cloned()));
    }
    Chain { world, nodes }
}

fn same(what: &str, seen: &[u8], wanted: &[u8]) -> Told {
    if seen.len() < wanted.len() {
        return Err(format!("{what} is shorter: {} and not {}", seen.len(), wanted.len()));
    }
    match seen.iter().zip(wanted).position(|(a, b)| a != b) {
        Some(at) => Err(format!("{what} differs at {at}: {} and not {}", seen[at], wanted[at])),
        None => Ok(()),
    }
}

fn whim(rng: &mut Rng) -> Whim {
    Whim {
        begins: AtomicU64::new(0),
        stop_after: if rng.chance(20) { rng.below(12) } else { u64::MAX },
        answer: if rng.chance(50) { Answer::Again } else { Answer::Skip },
        patience: AtomicU64::new(rng.below(5)),
        under_way: AtomicU64::new(0),
        passed: AtomicU64::new(0),
    }
}

fn commit_once(seed: u64, plant: Option<Plant>) -> Told {
    let mut rng = Rng(seed);
    let Chain { world, nodes } = chain(&mut rng);
    let top = nodes.len() - 1;
    let base = rng.below(top as u64) as usize;
    let empty = base + 1 == top && rng.chance(70);
    let wanted = world.all(top);
    let before: Vec<_> = (0..=top).map(|id| world.own(id)).collect();

    let ops = [Op::Read, Op::Write, Op::Flush, Op::Status, Op::Resize, Op::Empty];
    let op = ops[rng.below(6) as usize];
    // There are few of the last ones.
    let from = if matches!(op, Op::Read | Op::Write | Op::Status) { rng.below(12) } else { 0 };
    let fault = rng.chance(50).then(|| Fault { op, from, times: 1 + rng.below(4) });
    let cut_at = rng.chance(40).then(|| rng.below(60));
    world.trouble(cut_at, fault, plant);
    let whim = whim(&mut rng);
    let what = Commit { top: &nodes[top], base: &nodes[base], workers: 1 + rng.below(4) as usize, empty };
    let end = commit(&what, &whim);

    if whim.under_way.load(SeqCst) != 0 {
        return Err("something was still under way at the end".into());
    }
    if whim.passed.load(SeqCst) > wanted.len() as u64 {
        return Err("it went through more than there is".into());
    }
    if world.is_off() && end == Ok(End::Done) {
        return Err("it ended well without power".into());
    }
    for (id, own) in before.iter().enumerate() {
        if id != base && !(empty && id == top) && world.own(id) != *own {
            return Err(format!("the disk {id} was changed, and it is not of this work"));
        }
    }
    same("the top", &world.all(top), &wanted)?;
    if end == Ok(End::Done) {
        if whim.passed.load(SeqCst) != wanted.len() as u64 {
            return Err("it did not go through all of it".into());
        }
        same("the base", &world.all(base), &wanted)?;
        if empty && world.own(top).iter().any(|c| *c != Cell::Nothing) {
            return Err("the top was not emptied".into());
        }
    }
    for n in 0..6 {
        let after = world.cut(seed.wrapping_mul(31).wrapping_add(n));
        same("the top after a power cut", &after.all(top), &wanted)?;
        if end == Ok(End::Done) {
            same("the base after a power cut", &after.all(base), &wanted)?;
        }
    }
    Ok(())
}

/// More of them with `JOBS_SEEDS`.
fn seeds() -> u64 {
    std::env::var("JOBS_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(10_000)
}

#[test]
fn commit_harms_nothing_and_says_the_truth() {
    let mut told = 0;
    for seed in 0..seeds() {
        if let Err(e) = commit_once(seed, None) {
            eprintln!("seed {seed}: {e}");
            told += 1;
            assert!(told < 5, "enough");
        }
    }
    assert_eq!(told, 0);
}

/// If one of these is not found, the test above looks at nothing.
#[test]
fn the_planted_faults_of_commit_are_found() {
    use Plant::*;
    for plant in [NoFlush, FlushErrorLost, WriteErrorLost, ZerosForgotten, GrowShowsBehind, ShortWrite] {
        let found = (0..20_000).find_map(|seed| commit_once(seed, Some(plant)).err().map(|e| (seed, e)));
        let (seed, e) = found.unwrap_or_else(|| panic!("{plant:?} was not found"));
        eprintln!("{plant:?}: seed {seed}: {e}");
    }
}

fn two(top: Vec<Cell>, base: Vec<Cell>) -> Chain {
    let world = Arc::new(World::new());
    world.add(4096, base, None);
    world.add(4096, top, Some(0));
    let base = Open::node(&world, 0, None);
    let top = Open::node(&world, 1, Some(base.clone()));
    Chain { world, nodes: vec![base, top] }
}

#[test]
fn what_was_left_out_is_never_a_success() {
    struct Skips;
    impl Control for Skips {
        fn failed(&self, _: Side, _: &Error) -> Answer {
            Answer::Skip
        }
    }
    let c = two(vec![Cell::Data(vec![1; 4096]), Cell::Data(vec![2; 4096])], vec![Cell::Nothing; 2]);
    c.world.trouble(None, Some(Fault { op: Op::Write, from: 0, times: 1 }), None);
    let end = commit(&Commit { top: &c.nodes[1], base: &c.nodes[0], workers: 1, empty: true }, &Skips);
    assert!(end.is_err());
    assert_eq!(c.world.own(1)[0], Cell::Data(vec![1; 4096]), "it was not emptied");
    assert_eq!(c.world.own(0)[1], Cell::Data(vec![2; 4096]), "it went on with the others");
}

#[test]
fn commit_refuses_what_cannot_be() {
    let c = two(vec![Cell::Nothing], vec![Cell::Nothing]);
    let [base, top] = &c.nodes[..] else { unreachable!() };
    let refused = |top, base| commit(&Commit { top, base, workers: 1, empty: false }, &Free).unwrap_err().to_string();
    assert_eq!(refused(top, top), "cannot commit an image into itself");
    assert_eq!(refused(base, top), "The base is not in the backing chain of the top");
    assert_eq!(c.world.calls(), 0);
}

#[test]
fn a_pause_leaves_the_disks_quiet_and_a_stop_ends_it() {
    let c = two(vec![Cell::Data(vec![3; 4096]); 400], vec![Cell::Nothing; 400]);
    let reins = Reins::new();
    std::thread::scope(|s| {
        // Paused before it begins, so that it cannot be over too soon.
        reins.pause();
        let work = s.spawn(|| commit(&Commit { top: &c.nodes[1], base: &c.nodes[0], workers: 4, empty: false }, &reins));
        for _ in 0..50 {
            reins.resume();
            std::thread::yield_now();
            reins.pause();
            let writes = c.world.own(0);
            std::thread::yield_now();
            assert_eq!(c.world.own(0), writes);
        }
        reins.stop();
        let end = work.join().expect("it does not panic").unwrap();
        assert!(end == End::Stopped || reins.progress().0 == 400 * 4096);
    });
    assert_eq!(c.world.all(1), vec![3; 400 * 4096]);
}

/// Writes in its disk whole sectors of one value each, and knows what may be in each one now, and after a power cut.
struct Guest {
    disk: Arc<dyn Node>,
    rng: Rng,
    now: Vec<Vec<u8>>,
    kept: Vec<Vec<u8>>,
}

impl Guest {
    fn new(disk: Arc<dyn Node>, seen: &[u8], seed: u64) -> Self {
        let now: Vec<_> = seen.chunks(SECTOR as usize).map(|s| vec![s[0]]).collect();
        Self { disk, rng: Rng(seed), kept: now.clone(), now }
    }

    /// `busy`: it would have to wait there for the one that is waiting for this.
    fn step(&mut self, busy: impl Fn(u64, u64) -> bool) {
        if self.rng.chance(15) {
            if self.disk.flush().is_ok() {
                self.kept = self.now.clone();
            }
            return;
        }
        let first = self.rng.below(self.now.len() as u64);
        let count = 1 + self.rng.below(12.min(self.now.len() as u64 - first));
        let (at, len) = (first * SECTOR, count * SECTOR);
        if busy(at, len) {
            return;
        }
        let zeros = self.rng.chance(25);
        let value = if zeros { 0 } else { 200 + self.rng.below(56) as u8 };
        let done = if zeros {
            self.disk.zero(at, len, Zeros { unmap: true, fast: false })
        } else {
            self.disk.write(at, &vec![value; len as usize])
        };
        for n in first as usize..(first + count) as usize {
            if done.is_ok() {
                self.now[n].clear();
            }
            self.now[n].push(value);
            self.kept[n].push(value);
        }
    }

    fn look(what: &str, seen: &[u8], may: &[Vec<u8>]) -> Told {
        if seen.len() != may.len() * SECTOR as usize {
            return Err(format!("{what} has another length: {}", seen.len()));
        }
        for (n, (sector, may)) in seen.chunks(SECTOR as usize).zip(may).enumerate() {
            if !may.iter().any(|v| sector.iter().all(|b| b == v)) {
                return Err(format!("{what} has {} in the sector {n}, and not one of {may:?}", sector[0]));
            }
        }
        Ok(())
    }
}

/// Without what keeps the writes of the guest out of the place that is being filled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StreamPlant {
    Disk(Plant),
    NobodyWaits,
}

fn stream_once(seed: u64, plant: Option<StreamPlant>) -> Told {
    let mut rng = Rng(seed);
    let Chain { world, nodes } = chain(&mut rng);
    let top = nodes.len() - 1;
    // One of them, or nothing.
    let base = rng.below(top as u64 + 1).checked_sub(1).map(|n| n as usize);
    let before: Vec<_> = (0..top).map(|id| world.own(id)).collect();
    let front = Front::new(nodes[top].clone());
    let guest = Arc::new(Mutex::new(Guest::new(front.clone(), &world.all(top), rng.draw())));

    let ops = [Op::Read, Op::Write, Op::Flush, Op::Status, Op::Link];
    let op = ops[rng.below(5) as usize];
    let from = if matches!(op, Op::Read | Op::Write | Op::Status) { rng.below(20) } else { rng.below(3) };
    let fault = rng.chance(40).then(|| Fault { op, from, times: 1 + rng.below(4) });
    let cut_at = rng.chance(50).then(|| rng.below(150));
    world.trouble(cut_at, fault, if let Some(StreamPlant::Disk(p)) = plant { Some(p) } else { None });
    if plant == Some(StreamPlant::NobodyWaits) {
        front.ranges.leave_open();
    }
    let (g, f, often) = (guest.clone(), front.clone(), rng.below(60));
    let mut dice = Rng(rng.draw());
    world.visited_by(move || {
        if dice.chance(often) {
            g.lock().unwrap().step(|at, len| f.would_wait(at, len));
        }
    });
    let whim = whim(&mut rng);
    let end = stream(&Stream { top: &front, base: base.map(|b| &nodes[b]), workers: 1 }, &whim);
    let linked = end == Ok(End::Done) && {
        let name = base.map(|b| b.to_string());
        relink(&*nodes[top], base.map(|b| nodes[b].clone()), name.as_deref(), None).is_ok()
    };
    world.alone_again();

    if whim.under_way.load(SeqCst) != 0 {
        return Err("something was still under way at the end".into());
    }
    if world.is_off() && linked {
        return Err("it ended well without power".into());
    }
    for (id, own) in before.iter().enumerate() {
        if world.own(id) != *own {
            return Err(format!("the disk {id} was changed, and it is not of this work"));
        }
    }
    let guest = guest.lock().unwrap();
    Guest::look("the disk", &world.all(top), &guest.now)?;
    for n in 0..6 {
        let after = world.cut(seed.wrapping_mul(31).wrapping_add(n));
        Guest::look("the disk after a power cut", &after.all(top), &guest.kept)?;
        if linked && after.behind(top) != base {
            return Err("the image does not say what is behind it".into());
        }
    }
    Ok(())
}

#[test]
fn stream_harms_nothing_and_says_the_truth() {
    let mut told = 0;
    for seed in 0..seeds() {
        if let Err(e) = stream_once(seed, None) {
            eprintln!("seed {seed}: {e}");
            told += 1;
            assert!(told < 5, "enough");
        }
    }
    assert_eq!(told, 0);
}

#[test]
fn the_planted_faults_of_stream_are_found() {
    use StreamPlant::*;
    let plants = [
        Disk(Plant::NoFlush),
        Disk(Plant::FlushErrorLost),
        Disk(Plant::WriteErrorLost),
        Disk(Plant::ZerosForgotten),
        Disk(Plant::ShortWrite),
        NobodyWaits,
    ];
    for plant in plants {
        let found = (0..20_000).find_map(|seed| stream_once(seed, Some(plant)).err().map(|e| (seed, e)));
        let (seed, e) = found.unwrap_or_else(|| panic!("{plant:?} was not found"));
        eprintln!("{plant:?}: seed {seed}: {e}");
    }
}

/// With threads, where the test above has one guest that never writes in the middle of another write.
#[test]
fn a_stream_with_many_at_once() {
    for seed in 0..40 {
        let mut rng = Rng(seed);
        let world = Arc::new(World::new());
        let cells = |value: u8| (0..256).map(|n| if n % 3 == value as u64 % 3 { Cell::Nothing } else { Cell::Data(vec![value; 4096]) }).collect();
        for id in 0..3 {
            world.add(4096, cells(id as u8 + 1), (id as usize).checked_sub(1));
        }
        let mut nodes: Vec<Arc<dyn Node>> = Vec::new();
        for id in 0..3 {
            nodes.push(Open::node(&world, id, nodes.last().cloned()));
        }
        let front = Front::new(nodes[2].clone());
        let seen = world.all(2);
        let guests: Vec<_> = std::thread::scope(|s| {
            let work = s.spawn(|| stream(&Stream { top: &front, base: None, workers: 4 }, &Free));
            // Each one in a quarter of its own, so that it knows what it has to read.
            let guests = [0usize, 1, 2, 3].map(|n| {
                let part = seen.len() / 4;
                let disk: Arc<dyn Node> = Arc::new(Part { disk: front.clone(), from: (n * part) as u64, len: part as u64 });
                let mut guest = Guest::new(disk, &seen[n * part..][..part], rng.draw());
                s.spawn(move || {
                    for _ in 0..200 {
                        guest.step(|_, _| false);
                    }
                    guest
                })
            });
            let guests = guests.map(|g| g.join().expect("a guest"));
            assert_eq!(work.join().expect("the work"), Ok(End::Done));
            guests.into()
        });
        relink(&*nodes[2], None, None, None).unwrap();
        for (n, guest) in guests.iter().enumerate() {
            let part = seen.len() / 4;
            Guest::look("the disk", &world.all(2)[n * part..][..part], &guest.now).unwrap();
        }
    }
}

struct Part {
    disk: Arc<dyn Node>,
    from: u64,
    len: u64,
}

impl Node for Part {
    fn format(&self) -> &'static str {
        "part"
    }
    fn len(&self) -> u64 {
        self.len
    }
    fn writable(&self) -> bool {
        true
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.disk.read(self.from + at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.disk.write(self.from + at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.disk.zero(self.from + at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.disk.discard(self.from + at, len)
    }
    fn flush(&self) -> Result<()> {
        self.disk.flush()
    }
    fn resize(&self, _: u64, _: crate::node::Preallocation) -> Result<()> {
        Err(Error::code(crate::error::code::ENOTSUP))
    }
    fn status(&self, at: u64, len: u64) -> Result<crate::node::Status> {
        self.disk.status(self.from + at, len)
    }
    fn file(&self) -> &Arc<dyn crate::bytes::Bytes> {
        self.disk.file()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BackupPlant {
    Disk(Plant),
    NobodyWaits,
    /// The guest writes without the shield knowing.
    NoShield,
    /// What the guest writes is not written down.
    NoMarks,
    /// The bitmap advances however the backup ended.
    AdvanceAnyway,
}

/// Some backups one after another, each over the last one that is worth it, while the guest writes.
fn series_once(seed: u64, plant: Option<BackupPlant>) -> Told {
    let mut rng = Rng(seed);
    let Chain { world, mut nodes } = chain(&mut rng);
    let source = nodes.len() - 1;
    let len = nodes[source].len();
    let track = Arc::new(Track::new(Bits::new(len, SECTOR << rng.below(5)).map_err(|e| e.to_string())?));
    let guest = Arc::new(Mutex::new(Guest::new(nodes[source].clone(), &world.all(source), rng.draw())));
    let wrong = Arc::new(Mutex::new(None));
    let always = rng.chance(50);
    let plant_disk = if let Some(BackupPlant::Disk(p)) = plant { Some(p) } else { None };
    // The disk over which the next one goes, once a series has begun.
    let mut last: Option<usize> = None;

    for _ in 0..1 + rng.below(4) {
        let moment = Arc::new(world.all(source));
        let whole = last.is_none();
        let top = whole && rng.chance(25);
        let behind = if top { Some(source - 1) } else { last };
        let cluster = SECTOR << rng.below(4);
        let old = whole && !top && rng.chance(50);
        let cell = if old { Cell::Data(vec![0xee; cluster as usize]) } else { Cell::Nothing };
        let target = world.add(cluster, vec![cell; (len / cluster) as usize], behind);
        nodes.push(Open::node(&world, target, behind.map(|b| nodes[b].clone())));

        let what = track.freeze().map_err(|e| e.to_string())?;
        let broken = if rng.chance(50) { Broken::Write } else { Broken::Copy };
        let unit = unit_for(&*nodes[target], 1);
        let shield = Shield::new(nodes[source].clone(), nodes[target].clone(), unit, (!whole).then_some(&what), broken).map_err(|e| e.to_string())?;
        let seen = Moment::new(shield.clone());
        let under: Arc<dyn Node> = if plant == Some(BackupPlant::NoShield) { nodes[source].clone() } else { shield.clone() };
        guest.lock().unwrap().disk = if plant == Some(BackupPlant::NoMarks) { under } else { Tracked::new(under, track.clone()) };
        if plant == Some(BackupPlant::NobodyWaits) {
            shield.ranges.leave_open();
        }

        let ops = [Op::Read, Op::Write, Op::Flush, Op::Status];
        let op = ops[rng.below(4) as usize];
        let from = if op == Op::Flush { rng.below(2) } else { rng.below(20) };
        let fault = rng.chance(35).then(|| Fault { op, from, times: 1 + rng.below(4) });
        world.trouble(rng.chance(15).then(|| rng.below(120)), fault, plant_disk);
        let (g, s, often, mut dice) = (guest.clone(), shield.clone(), rng.below(60), Rng(rng.draw()));
        let (then, bad) = (moment.clone(), wrong.clone());
        world.visited_by(move || {
            if dice.chance(often) {
                g.lock().unwrap().step(|at, len| s.would_wait(at, len));
            }
            let at = dice.below(then.len() as u64);
            let n = 1 + dice.below((then.len() as u64 - at).min(3000));
            if dice.chance(10) && !s.ranges.would_wait(at, n, unit) {
                let mut b = vec![0; n as usize];
                if seen.read(at, &mut b).is_ok() && b != then[at as usize..][..n as usize] {
                    bad.lock().unwrap().get_or_insert(format!("the moment is not what it was, from {at} on"));
                }
            }
        });
        let whim = whim(&mut rng);
        let end = backup(&Backup { shield: &shield, workers: 1, top }, &whim);
        let well = end == Ok(End::Done);
        world.alone_again();
        if whim.under_way.load(SeqCst) != 0 {
            return Err("something was still under way at the end".into());
        }

        let guest = guest.lock().unwrap();
        if well {
            same("the copy", &world.all(target), &moment)?;
        }
        if plant != Some(BackupPlant::NoShield) {
            Guest::look("the disk", &world.all(source), &guest.now)?;
        }
        for n in 0..4 {
            let after = world.cut(seed.wrapping_mul(31).wrapping_add(n));
            Guest::look("the disk after a power cut", &after.all(source), &guest.kept)?;
            if well {
                same("the copy after a power cut", &after.all(target), &moment)?;
            }
        }
        if let Some(e) = wrong.lock().unwrap().take() {
            return Err(e);
        }
        if world.is_off() {
            return Ok(());
        }
        let counts = Series { track: &track, always, never: false, whole }.end(&shield, well || plant == Some(BackupPlant::AdvanceAnyway));
        world.trouble(None, None, plant_disk);
        if counts {
            last = Some(target);
        }
    }
    Ok(())
}

#[test]
fn a_series_of_backups_never_misses_anything() {
    let mut told = 0;
    for seed in 0..seeds() {
        if let Err(e) = series_once(seed, None) {
            eprintln!("seed {seed}: {e}");
            told += 1;
            assert!(told < 5, "enough");
        }
    }
    assert_eq!(told, 0);
}

#[test]
fn the_planted_faults_of_backup_are_found() {
    use BackupPlant::*;
    let plants = [
        Disk(Plant::NoFlush),
        Disk(Plant::FlushErrorLost),
        Disk(Plant::WriteErrorLost),
        Disk(Plant::ShortWrite),
        NobodyWaits,
        NoShield,
        NoMarks,
        AdvanceAnyway,
    ];
    for plant in plants {
        let found = (0..20_000).find_map(|seed| series_once(seed, Some(plant)).err().map(|e| (seed, e)));
        let (seed, e) = found.unwrap_or_else(|| panic!("{plant:?} was not found"));
        eprintln!("{plant:?}: seed {seed}: {e}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MirrorPlant {
    Disk(Plant),
    NobodyWaits,
    /// The guest writes while it is looked whether both are equal.
    NoGate,
}

fn mirror_once(seed: u64, plant: Option<MirrorPlant>) -> Told {
    let mut rng = Rng(seed);
    let Chain { world, mut nodes } = chain(&mut rng);
    let source = nodes.len() - 1;
    let len = nodes[source].len();
    let kind = rng.below(3);
    let target = if kind == 0 {
        rng.below(source as u64) as usize
    } else {
        let cluster = SECTOR << rng.below(4);
        let behind = (kind == 1).then_some(source - 1);
        let old = if kind == 2 && rng.chance(50) { Cell::Data(vec![0xee; cluster as usize]) } else { Cell::Nothing };
        let id = world.add(cluster, vec![old; (len / cluster) as usize], behind);
        nodes.push(Open::node(&world, id, behind.map(|b| nodes[b].clone())));
        id
    };
    let from = match kind {
        0 => Start::Above(&nodes[target]),
        1 => Start::Top,
        _ => Start::All,
    };
    let unit = nodes[target].cluster_size().unwrap_or(1) << rng.below(3);
    let echo = Echo::new(nodes[source].clone(), nodes[target].clone(), unit, rng.chance(50)).map_err(|e| e.to_string())?;
    let guest = Arc::new(Mutex::new(Guest::new(echo.clone(), &world.all(source), rng.draw())));
    if plant == Some(MirrorPlant::NobodyWaits) {
        echo.ranges.leave_open();
    }

    let ops = [Op::Read, Op::Write, Op::Flush, Op::Status, Op::Resize];
    let op = ops[rng.below(5) as usize];
    let first = if matches!(op, Op::Flush | Op::Resize) { rng.below(3) } else { rng.below(30) };
    let fault = rng.chance(40).then(|| Fault { op, from: first, times: 1 + rng.below(4) });
    world.trouble(rng.chance(30).then(|| rng.below(200)), fault, if let Some(MirrorPlant::Disk(p)) = plant { Some(p) } else { None });
    let (g, e, often, mut dice) = (guest.clone(), echo.clone(), rng.below(60), Rng(rng.draw()));
    // One that never tired could write faster than it is copied.
    let mut left = rng.below(200);
    let disk = nodes[source].clone();
    world.visited_by(move || {
        if left > 0 && dice.chance(often) {
            left -= 1;
            let mut g = g.lock().unwrap();
            if plant == Some(MirrorPlant::NoGate) && e.is_closed() {
                let through = std::mem::replace(&mut g.disk, disk.clone());
                g.step(|_, _| false);
                g.disk = through;
            } else {
                g.step(|at, len| e.would_wait(at, len));
            }
            if dice.chance(5) {
                e.write_both();
            }
        }
    });
    let whim = whim(&mut rng);
    let (asked, patience) = (AtomicU64::new(0), rng.below(100));
    let enough = || asked.fetch_add(1, SeqCst) >= patience;
    let end = mirror(&Mirror { echo: &echo, from, workers: 1, enough: &enough }, &whim);
    world.alone_again();

    if whim.under_way.load(SeqCst) != 0 {
        return Err("something was still under way at the end".into());
    }
    let guest = guest.lock().unwrap();
    Guest::look("the disk", &world.all(source), &guest.now)?;
    if echo.is_closed() != (end == Ok(End::Done)) {
        return Err("the guest is stopped when it should not be, or the opposite".into());
    }
    let now = world.all(source);
    if end == Ok(End::Done) {
        same("the target", &world.all(target), &now)?;
    }
    for n in 0..6 {
        let after = world.cut(seed.wrapping_mul(31).wrapping_add(n));
        Guest::look("the disk after a power cut", &after.all(source), &guest.kept)?;
        if end == Ok(End::Done) {
            same("the target after a power cut", &after.all(target), &now)?;
        }
    }
    Ok(())
}

#[test]
fn a_mirror_is_equal_when_it_says_so() {
    let mut told = 0;
    for seed in 0..seeds() {
        if let Err(e) = mirror_once(seed, None) {
            eprintln!("seed {seed}: {e}");
            told += 1;
            assert!(told < 5, "enough");
        }
    }
    assert_eq!(told, 0);
}

#[test]
fn the_planted_faults_of_mirror_are_found() {
    use MirrorPlant::*;
    let plants =
        [Disk(Plant::NoFlush), Disk(Plant::FlushErrorLost), Disk(Plant::WriteErrorLost), Disk(Plant::ShortWrite), NobodyWaits, NoGate];
    for plant in plants {
        let found = (0..20_000).find_map(|seed| mirror_once(seed, Some(plant)).err().map(|e| (seed, e)));
        let (seed, e) = found.unwrap_or_else(|| panic!("{plant:?} was not found"));
        eprintln!("{plant:?}: seed {seed}: {e}");
    }
}

/// After each piece that is copied the guest has written in another place, so that there would always be something left.
struct Busy<'a> {
    echo: &'a Arc<Echo>,
    writes: AtomicU64,
    told: AtomicU64,
    ready: AtomicU64,
}
impl Control for Busy<'_> {
    fn passed(&self, _: u64, _: bool) {
        let n = self.writes.fetch_add(1, SeqCst);
        assert!(n < 1000, "they never become equal");
        self.echo.write(n * 40960 % (1 << 20), &[n as u8; 4096]).unwrap();
    }
    fn ready(&self) {
        self.ready.fetch_add(1, SeqCst);
    }
    fn note(&self, _: &str) {
        self.told.fetch_add(1, SeqCst);
    }
}

#[test]
fn a_guest_that_does_not_stop_is_followed() {
    // How many writes it takes depends on how the threads fall, but not that it ends nor what there is then.
    for turn in 0..100 {
        one_that_does_not_stop(turn);
    }
}
fn one_that_does_not_stop(turn: u32) {
    let world = Arc::new(World::new());
    let source = world.add(4096, vec![Cell::Data(vec![1; 4096]); 256], None);
    let target = world.add(4096, vec![Cell::Data(vec![9; 4096]); 256], None);
    let echo = Echo::new(Open::node(&world, source, None), Open::node(&world, target, None), 4096, false).unwrap();
    let busy = Busy { echo: &echo, writes: AtomicU64::new(0), told: AtomicU64::new(0), ready: AtomicU64::new(0) };
    let enough = || busy.ready.load(SeqCst) == 1;
    let end = mirror(&Mirror { echo: &echo, from: Start::All, workers: 2, enough: &enough }, &busy);
    assert_eq!((end, busy.told.load(SeqCst), busy.ready.load(SeqCst)), (Ok(End::Done), 1, 1));
    assert!(world.all(source) == world.all(target), "turn {turn}: they differ after {} writes", busy.writes.load(SeqCst));
}

/// Four guests at once, each in a part of its own, and four pieces at once.
#[test]
fn a_mirror_with_many_at_once() {
    for seed in 0..60 {
        let mut rng = Rng(seed);
        let world = Arc::new(World::new());
        let source = world.add(4096, vec![Cell::Data(vec![1; 4096]); 256], None);
        let target = world.add(1024, vec![Cell::Data(vec![9; 1024]); 1024], None);
        let (disk, copy) = (Open::node(&world, source, None), Open::node(&world, target, None));
        let echo = Echo::new(disk, copy, 4096, seed % 2 == 0).unwrap();
        let writing = AtomicU64::new(4);
        std::thread::scope(|s| {
            for n in 0..4 {
                let part: Arc<dyn Node> = Arc::new(Part { disk: echo.clone(), from: n << 18, len: 1 << 18 });
                let mut guest = Guest::new(part, &vec![1; 1 << 18], rng.draw());
                let writing = &writing;
                s.spawn(move || {
                    for _ in 0..300 {
                        guest.step(|_, _| false);
                    }
                    writing.fetch_sub(1, SeqCst);
                });
            }
            let enough = || writing.load(SeqCst) == 0;
            let end = mirror(&Mirror { echo: &echo, from: Start::All, workers: 4, enough: &enough }, &Free);
            assert_eq!(end, Ok(End::Done));
        });
        assert!(world.all(source) == world.all(target), "seed {seed}");
        assert!(world.cut(seed).all(target) == world.all(source), "seed {seed}, after a cut");
    }
}
