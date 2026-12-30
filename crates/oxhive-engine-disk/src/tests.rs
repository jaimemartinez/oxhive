// Own
use super::{Setup, *};
use oxhive_blocks::bytes::Bytes as File;
use oxhive_blocks::memory::Memory as Bytes;
use oxhive_blocks::node::{Preallocation, Status};
use oxhive_blocks::raw::Raw;
use oxhive_blocks::Error;
use oxhive_engine_base::*;

state! {
    struct AskerState: "asker", version 1 { seen: u64 }
}
/// Asks what the test says, and writes in the memory of the guest how it went.
struct Asker(AskerState);
const FILL: u16 = 0;
const DRAIN: u16 = 1;
const SAFE: u16 = 2;
const ZERO: u16 = 3;
const FLUSH: u16 = 4;
const FORGET: u16 = 5;
/// In one turn: a hundred like FILL, from `n` on, and the last one is forgotten.
const MANY: u16 = 9;
const MEDIUM: u16 = 6;
const READ: u16 = 7;
const WRITE: u16 = 8;
/// So much more for the first of several drives, and twice for the second one.
const OF: u16 = 16;
const HOW: u64 = 0x100;

impl Device for Asker {
    const NAME: &'static str = "asker";
    type Setup = ();
    type State = AskerState;
    const OPTIONS: &'static [Opt] = &[];
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Asker(AskerState { seen: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "ask", first: 0, count: 4 * OF }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut AskerState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx<'_>) {}
    fn reset(&mut self, _: Reset, _: &mut Cx<'_>) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx<'_>) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx<'_>) {}
    /// Two sectors from the place `at`, with memory in two pieces of the page of its number.
    fn message(&mut self, line: u16, at: u64, n: u64, cx: &mut Cx<'_>) {
        let page = n * 4096;
        let pieces = || Pieces::from(vec![(page, 1000), (page + 1000, 24)]);
        let what = match line % OF {
            FILL => Request::Fill { at, to: pieces() },
            DRAIN | SAFE => Request::Drain { at, from: pieces(), safe: line % OF == SAFE },
            ZERO => Request::Zero { at, len: 1024, unmap: false },
            FLUSH => Request::Flush,
            MEDIUM => Request::Medium { seen: self.0.seen },
            MANY => {
                (n..n + 100).for_each(|n| cx.ask(Ask(n), Request::Fill { at: n % 60 * 1024, to: vec![(n * 4096, 1024)].into() }));
                return cx.forget(Ask(n + 99));
            }
            READ => Request::Read { at, len: 1024 },
            WRITE => {
                let mut bytes = vec![0; 1024];
                cx.memory().read(page, &mut bytes).unwrap();
                Request::Write { at, bytes: bytes.into() }
            }
            _ => return cx.forget(Ask(n)),
        };
        let what = match line / OF {
            0 => what,
            drive => Request::Of { drive: drive as u8 - 1, what: Box::new(what) },
        };
        cx.ask(Ask(n), what);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) {
        let how = match answer {
            Answer::Done => 1,
            Answer::Failed => 2,
            Answer::Bytes(all) => {
                cx.memory().write(ask.0 * 4096, all).unwrap();
                1
            }
            Answer::Medium { change, bytes, .. } => {
                self.0.seen = *change;
                (bytes.unwrap_or(0) >> 10) as u8
            }
            _ => 3,
        };
        let _ = cx.memory().write(HOW + ask.0, &[how]);
    }
}

/// A disk whose requests wait for the test.
struct Gate {
    node: Raw,
    open: Mutex<bool>,
    waiting: Mutex<usize>,
    bell: Condvar,
    wrong: Mutex<Option<i32>>,
    flushes: Mutex<u32>,
}
impl Gate {
    fn pass(&self) -> oxhive_blocks::Result<()> {
        *lock(&self.waiting) += 1;
        let mut open = lock(&self.open);
        while !*open {
            open = self.bell.wait(open).unwrap();
        }
        drop(open);
        *lock(&self.waiting) -= 1;
        lock(&self.wrong).map_or(Ok(()), |code| Err(Error::code(code)))
    }
    fn set(&self, open: bool) {
        *lock(&self.open) = open;
        self.bell.notify_all();
    }
}
impl Node for Gate {
    fn format(&self) -> &'static str {
        "gate"
    }
    fn len(&self) -> u64 {
        self.node.len()
    }
    fn writable(&self) -> bool {
        true
    }
    fn read(&self, at: u64, into: &mut [u8]) -> oxhive_blocks::Result<()> {
        self.pass()?;
        self.node.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> oxhive_blocks::Result<()> {
        self.pass()?;
        self.node.write(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> oxhive_blocks::Result<()> {
        self.pass()?;
        self.node.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> oxhive_blocks::Result<()> {
        self.node.discard(at, len)
    }
    fn flush(&self) -> oxhive_blocks::Result<()> {
        *lock(&self.flushes) += 1;
        self.node.flush()
    }
    fn resize(&self, len: u64, how: Preallocation) -> oxhive_blocks::Result<()> {
        self.node.resize(len, how)
    }
    fn status(&self, at: u64, len: u64) -> oxhive_blocks::Result<Status> {
        self.node.status(at, len)
    }
    fn file(&self) -> &Arc<dyn File> {
        self.node.file()
    }
}

struct All<N = Arc<Gate>> {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    memory: Memory,
    gate: N,
    disk: Disk,
    troubles: Arc<Mutex<Vec<Trouble>>>,
}
const SIZE: u64 = 64 << 10;

fn all(setup: Setup) -> All {
    let bytes: Vec<u8> = (0..SIZE).map(|n| (n / 512) as u8).collect();
    let node = Raw::new(Arc::new(Bytes::from_vec(&bytes)), true).unwrap();
    let gate = Arc::new(Gate { node, open: Mutex::new(true), waiting: Mutex::default(), bell: Condvar::new(), wrong: Mutex::default(), flushes: Mutex::default() });
    with(setup, gate)
}
fn with<N: Node + 'static>(setup: Setup, gate: Arc<N>) -> All<Arc<N>> {
    let memory = Memory::new(vec![Part { start: 0, len: 16 << 20, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("asker", Made::of::<Asker>(()).unwrap()).unwrap();
    let troubles = Arc::new(Mutex::new(Vec::new()));
    let t = troubles.clone();
    let disk = Disk::new(Some(gate.clone()), setup, Box::new(move |one| lock(&t).push(one.clone()))).unwrap();
    disk.join(&machine, &slot);
    All { machine, slot, memory, gate, disk, troubles }
}

fn until(what: &str, mut good: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !good() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl<N> All<N> {
    fn ask(&self, line: u16, at: u64, n: u64) {
        self.machine.message(&self.slot, line, at, n);
    }
    fn how(&self, n: u64) -> u8 {
        self.memory.load_u8(HOW + n).unwrap()
    }
    fn ends(&self, n: u64, how: u8) {
        until("it ends", || self.how(n) != 0);
        assert_eq!(self.how(n), how);
    }
    fn page(&self, n: u64) -> Vec<u8> {
        let mut b = vec![0; 1024];
        self.memory.read(n * 4096, &mut b).unwrap();
        b
    }
}
impl All {
    fn disk(&self, at: u64) -> Vec<u8> {
        let mut b = vec![0; 1024];
        self.gate.node.read(at, &mut b).unwrap();
        b
    }
}

#[test]
fn it_does_what_is_asked() {
    let a = all(Setup::default());
    a.ask(FILL, 2048, 1);
    a.ends(1, 1);
    assert_eq!(a.page(1), [[4; 512], [5; 512]].concat());
    a.memory.write(2 * 4096, &[0x77; 1024]).unwrap();
    a.ask(DRAIN, 0, 2);
    a.ends(2, 1);
    assert_eq!((a.disk(0), *lock(&a.gate.flushes)), (vec![0x77; 1024], 0));
    a.ask(SAFE, 1024, 3);
    a.ends(3, 1);
    assert_eq!((a.disk(1024), *lock(&a.gate.flushes)), (vec![0; 1024], 1));
    a.ask(ZERO, 0, 4);
    a.ends(4, 1);
    assert_eq!(a.disk(0), [0; 1024]);
    a.ask(FLUSH, 0, 5);
    a.ends(5, 1);
    assert_eq!(*lock(&a.gate.flushes), 2);
    // Outside of the disk, and of the memory of the guest.
    for (at, n) in [(SIZE, 6), (u64::MAX, 7), (0, 5000)] {
        a.ask(FILL, at, n);
        a.ends(n, 2);
    }
}

/// A file opened without cache, that nobody else sees.
fn direct() -> Option<Arc<Raw>> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("oxhive-disk-{}-{n}", std::process::id()));
    let bytes: Vec<u8> = (0..SIZE).map(|n| (n / 512) as u8).collect();
    std::fs::write(&path, bytes).unwrap();
    let access = oxhive_blocks::file::Access { write: true, cache: oxhive_blocks::file::Cache::parse("none").unwrap(), ..Default::default() };
    let file = oxhive_blocks::file::FileBytes::open(path.to_str().unwrap(), access);
    std::fs::remove_file(&path).unwrap();
    match file {
        Ok(file) => Some(Arc::new(Raw::new(Arc::new(file), true).unwrap())),
        Err(e) => {
            println!("NOT TRIED, there are no files without cache here: {e}");
            None
        }
    }
}

/// A device goes with its thread while the disk has something under way: it ends all the same, and what comes later too.
#[test]
fn who_heard_of_the_ends_goes_before() {
    let Some(node) = direct() else { return };
    for _ in 0..20 {
        let a = with(Setup::default(), node.clone());
        let hears = a.disk.hear().unwrap();
        for n in 1..60 {
            a.ask(FILL, n * 1024, n);
        }
        drop(hears);
        (1..60).for_each(|n| a.ends(n, 1));
        assert!(a.disk.hold(Duration::from_secs(5)), "nothing is under way");
        a.disk.go();
        a.memory.write(HOW, &[0; 256]).unwrap();
        for n in 1..60 {
            a.ask(FILL, n * 1024, n);
        }
        (1..60).for_each(|n| a.ends(n, 1));
        assert_eq!(a.disk.0.aio.as_ref().map_or(0, |aio| aio.len()), 0);
    }
}

/// One that is not of the disk hears of the ends, and ours does not.
#[test]
fn another_thread_hears_of_the_ends() {
    let Some(node) = direct() else { return };
    let a = with(Setup::default(), node.clone());
    let (mut file, does) = a.disk.hear().unwrap();
    assert!(a.disk.hear().is_none(), "only one does");
    a.ask(FILL, 0, 1);
    std::thread::sleep(Duration::from_millis(30));
    let by_threads = a.disk.ways().threads > 0;
    assert_eq!(a.how(1), u8::from(by_threads), "nobody else tells of it");
    if !by_threads {
        assert_eq!(std::io::Read::read(&mut file, &mut [0; 8]).unwrap(), 8, "the file says it");
    }
    does();
    a.ends(1, 1);
    let end = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !end.load(std::sync::atomic::Ordering::Relaxed) {
                does();
                std::thread::yield_now();
            }
        });
        for round in 0..20 {
            a.memory.write(HOW, &[0; 256]).unwrap();
            for n in 1..200 {
                a.ask(FILL, (n + round) % 60 * 1024, n);
            }
            for n in 1..200 {
                a.ends(n, 1);
                assert_eq!(a.page(n)[0], ((n + round) % 60 * 2) as u8);
            }
        }
        end.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    // It goes with some that ended and nobody heard.
    while std::io::Read::read(&mut file, &mut [0; 8]).is_ok() {}
    a.memory.write(HOW, &[0; 256]).unwrap();
    for n in 1..9 {
        a.ask(FILL, n * 1024, n);
    }
    let by_kernel = a.disk.0.aio.as_ref().is_some_and(|aio| aio.len() > 0);
    let shared = Arc::downgrade(&a.disk.0);
    drop(a);
    until("its threads end", || shared.strong_count() == 0);
    let told = std::io::Read::read(&mut file, &mut [0; 8]).is_ok();
    assert!(told || !by_kernel, "their ends are told");
    // Whoever waits for the file empties it by itself.
    assert!(!does(), "there is nothing more");
}

#[test]
fn the_short_way() {
    let Some(node) = direct() else { return };
    let a = with(Setup::default(), node.clone());
    assert!(lock(&a.disk.0.work).plain.is_some() && a.disk.0.aio.is_some(), "it has it");
    // Requests of 1024 bytes: with blocks of 4096 they go by the threads, and it has to be the same.
    for round in 0..50 {
        a.memory.write(HOW, &[0; 256]).unwrap();
        for n in 1..200 {
            a.ask(FILL, (n + round) % 60 * 1024, n);
        }
        for n in 1..200 {
            a.ends(n, 1);
            assert_eq!(a.page(n)[0], ((n + round) % 60 * 2) as u8);
        }
    }
    a.memory.write(HOW, &[0; 256]).unwrap();
    a.memory.write(4096, &[0x44; 1024]).unwrap();
    a.ask(DRAIN, 4096, 1);
    a.ends(1, 1);
    a.memory.write(2 * 4096, &[0x55; 1024]).unwrap();
    a.ask(SAFE, 5120, 2);
    a.ends(2, 1);
    a.ask(FILL, 4096, 3);
    a.ends(3, 1);
    a.ask(FILL, 5120, 4);
    a.ends(4, 1);
    assert_eq!((a.page(3), a.page(4)), (vec![0x44; 1024], vec![0x55; 1024]));
    // Memory that there is not, and a place that there is not.
    a.ask(FILL, 0, 5000);
    a.ends(5000, 2);
    a.ask(DRAIN, SIZE, 5);
    a.ends(5, 2);
    // All of a turn together.
    a.memory.write(HOW, &[0; 256]).unwrap();
    a.memory.write(119 * 4096, &[0xee; 1024]).unwrap();
    let before = a.disk.ways();
    a.ask(MANY, 0, 20);
    for n in 20..119 {
        a.ends(n, 1);
        assert_eq!(a.page(n)[1023], if n % 60 == 4 { 0x44 } else if n % 60 == 5 { 0x55 } else { (n % 60 * 2 + 1) as u8 });
    }
    let after = a.disk.ways();
    assert_eq!(after.short + after.threads - before.short - before.threads, 99, "the last one never began");
    assert!(a.disk.hold(Duration::from_secs(20)));
    assert_eq!((a.how(119), a.page(119)), (0, vec![0xee; 1024]));
    a.disk.go();
    // Many are forgotten, and then nothing writes in their memory.
    for n in 10..100 {
        a.ask(FILL, 1024, n);
        a.ask(FORGET, 0, n);
        a.memory.write(n * 4096, &[0xee; 1024]).unwrap();
    }
    assert!(a.disk.hold(Duration::from_secs(20)));
    for n in 10..100 {
        assert!(a.page(n) == [0xee; 1024], "{n}");
    }
    a.memory.write(HOW + 101, &[0]).unwrap();
    a.ask(FILL, 0, 101);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!((a.how(101), a.disk.under_way()), (0, 1), "nothing begins while it is held");
    a.disk.go();
    a.ends(101, 1);
    // Who hears of the ends goes with the disk.
    let shared = Arc::downgrade(&a.disk.0);
    drop(a);
    until("its threads end", || shared.strong_count() == 0);
}

#[test]
fn many_at_once_and_none_is_lost() {
    let a = all(Setup { threads: 8, ..Setup::default() });
    for round in 0..50 {
        a.memory.write(HOW, &[0; 256]).unwrap();
        for n in 1..200 {
            a.ask(FILL, (n + round) % 60 * 1024, n);
        }
        for n in 1..200 {
            a.ends(n, 1);
            assert_eq!(a.page(n)[0], ((n + round) % 60 * 2) as u8);
        }
    }
    assert_eq!(a.disk.under_way(), 0);
    assert!(lock(&a.disk.0.work).threads <= 8);
}

#[test]
fn a_drive_that_does_not_answer_makes_nobody_wait() {
    let a = all(Setup { threads: 4, ..Setup::default() });
    a.gate.set(false);
    for n in 1..100 {
        a.ask(FILL, 0, n);
    }
    until("four of them wait", || *lock(&a.gate.waiting) == 4);
    assert!(!a.disk.hold(Duration::from_millis(10)), "some are still under way");
    assert_eq!(a.disk.under_way(), 99);
    a.gate.set(true);
    assert!(a.disk.hold(Duration::from_secs(20)));
    assert_eq!(a.disk.under_way(), 95, "the rest does not begin");
    a.disk.go();
    (1..100).for_each(|n| a.ends(n, 1));
}

#[test]
fn what_is_forgotten_touches_nothing_and_goes_before() {
    let a = all(Setup::default());
    a.gate.set(false);
    a.ask(FILL, 4096, 1);
    a.memory.write(2 * 4096, &[0x22; 1024]).unwrap();
    a.ask(DRAIN, 0, 2);
    until("both wait", || *lock(&a.gate.waiting) == 2);
    a.ask(FORGET, 0, 1);
    a.ask(FORGET, 0, 2);
    a.memory.write(4096, &[0x11; 1024]).unwrap();
    a.memory.write(3 * 4096, &[0x33; 1024]).unwrap();
    a.ask(DRAIN, 0, 3);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(*lock(&a.gate.waiting), 2, "the new one waits for the old ones");
    a.gate.set(true);
    a.ends(3, 1);
    assert_eq!((a.disk(0), a.page(1)), (vec![0x33; 1024], vec![0x11; 1024]));
    assert_eq!((a.how(1), a.how(2)), (0, 0));
}

/// Stops at the mark of the first write in that page of the guest, until it may go on: 1 held, 2 it may.
fn held_at(memory: &Memory, page: u64) -> Arc<std::sync::atomic::AtomicU32> {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    let step = Arc::new(AtomicU32::new(0));
    let its = step.clone();
    memory.before_mark(Some(Arc::new(move |at| {
        if at as u64 / 4096 == page && its.compare_exchange(0, 1, SeqCst, SeqCst).is_ok() {
            until("nobody lets it go on", || its.load(SeqCst) == 2);
        }
    })));
    step
}
/// Who holds the disk has the last word: what a thread has written and not marked, and what the device writes when it is told, are in the last copy. Both by our threads and by the short way.
fn the_last_copy<N: Sync>(a: &All<N>, n: u64, page: u64) {
    use std::sync::atomic::Ordering::SeqCst;
    let is_told = |page: u64| a.memory.changed().iter().any(|(at, bits)| (page - at / 4096) / 64 < bits.len() as u64 && bits[((page - at / 4096) / 64) as usize] >> ((page - at / 4096) % 64) & 1 == 1);
    a.memory.log(true).unwrap();
    let step = held_at(&a.memory, page);
    std::thread::scope(|threads| {
        // By another thread: whoever asks may be the one that tells the device how it went, and then it is the one that is stopped at the mark.
        threads.spawn(|| a.ask(FILL, 2048, n));
        until("it does not write", || step.load(SeqCst) == 1);
        let early = is_told(page);
        let last = threads.spawn(|| {
            let held = a.disk.hold(Duration::from_secs(20));
            (held, a.machine.take_last().unwrap(), is_told(page), a.how(n))
        });
        let end = Instant::now() + Duration::from_millis(50);
        while !last.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        step.store(2, SeqCst);
        let (held, _, told, how) = last.join().unwrap();
        assert!(!early, "page {page}: it is written, and nobody says so yet");
        assert_eq!((held, told, how), (true, true, 1), "page {page}: held, told, and the device knows");
    });
    assert_eq!(a.page(n), [[4; 512], [5; 512]].concat());
    a.memory.before_mark(None);
    a.machine.goes_on();
    a.disk.go();
}
#[test]
fn the_last_copy_has_what_a_thread_wrote() {
    let a = all(Setup::default());
    // The page of its data, and that where the device writes how it went.
    (1..20).for_each(|n| the_last_copy(&a, n, n));
    (20..40).for_each(|n| the_last_copy(&a, n, 0));
}
/// A request that has ended, and of which the device does not know yet, is under way for whoever holds the disk: the state of the device would still wait for it.
#[test]
fn who_holds_waits_until_the_device_is_told() {
    let mut a = all(Setup::default());
    let (says, waits) = (Arc::new(Mutex::new(0)), Arc::new(Condvar::new()));
    let (its, bell) = (says.clone(), waits.clone());
    // It is called between the end of a request and its answer.
    let told = Box::new(move |_: &Trouble| {
        *lock(&its) = 1;
        bell.notify_all();
        drop(bell.wait_timeout_while(lock(&its), Duration::from_secs(20), |s| *s != 2));
    });
    a.disk = Disk::new(Some(a.gate.clone()), Setup::default(), told).unwrap();
    a.disk.join(&a.machine, &a.slot);
    *lock(&a.gate.wrong) = Some(EIO);
    a.ask(FILL, 0, 1);
    until("it does not end", || *lock(&says) == 1);
    let early = a.disk.hold(Duration::from_millis(50));
    *lock(&says) = 2;
    waits.notify_all();
    assert!(!early, "it is held, and the device does not know how its request went");
    assert!(a.disk.hold(Duration::from_secs(20)));
    a.machine.take_last().unwrap();
    assert_eq!(a.how(1), 2, "the last state has it");
}
#[test]
fn the_last_copy_has_what_came_by_the_short_way() {
    let Some(node) = direct() else { return };
    let a = with(Setup::default(), node);
    (1..20).for_each(|n| the_last_copy(&a, n, n));
    (20..40).for_each(|n| the_last_copy(&a, n, 0));
    println!("{:?}", a.disk.ways());
}

#[test]
fn errors_are_told_or_kept() {
    let a = all(Setup { read_error: On::Say, write_error: On::StopIfFull, ..Setup::default() });
    *lock(&a.gate.wrong) = Some(EIO);
    a.ask(FILL, 0, 1);
    a.ask(DRAIN, 0, 2);
    a.ends(1, 2);
    a.ends(2, 2);
    *lock(&a.gate.wrong) = Some(ENOSPC);
    a.ask(DRAIN, 0, 3);
    until("it is told", || lock(&a.troubles).len() == 3);
    let last = lock(&a.troubles)[2].clone();
    assert!(last.kept && last.full && last.writing, "{last:?}");
    assert_eq!((a.how(3), a.disk.under_way()), (0, 1));
    *lock(&a.gate.wrong) = None;
    a.disk.again();
    a.ends(3, 1);
}

#[test]
fn another_image() {
    let a = all(Setup::default());
    a.ask(MEDIUM, 0, 1);
    a.ends(1, 64);
    a.ask(MEDIUM, 0, 2);
    a.disk.replace(Some(Arc::new(Raw::new(Arc::new(Bytes::from_vec(&[0; 32 << 10])), true).unwrap())));
    a.ends(2, 32);
    a.disk.replace(None);
    a.ask(FILL, 0, 3);
    a.ends(3, 2);
}

#[test]
fn bytes_that_go_with_the_request() {
    let a = all(Setup::default());
    a.ask(READ, 2048, 1);
    a.ends(1, 1);
    assert_eq!(a.page(1), [[4; 512], [5; 512]].concat());
    a.memory.write(2 * 4096, &[0x77; 1024]).unwrap();
    a.ask(WRITE, 1024, 2);
    a.ends(2, 1);
    assert_eq!((a.disk(1024), a.disk(2048)), (vec![0x77; 1024], a.page(1)));
    for (line, at, n) in [(READ, SIZE - 512, 3), (WRITE, SIZE - 512, 4), (READ, u64::MAX, 5)] {
        a.ask(line, at, n);
        a.ends(n, 2);
    }
    assert!(!lock(&a.troubles)[0].writing && lock(&a.troubles)[1].writing);
    // An error that nobody has to know of: zeros, as many as were asked for.
    let a = all(Setup { read_error: On::Pass, ..Setup::default() });
    *lock(&a.gate.wrong) = Some(EIO);
    a.memory.write(4096, &[1; 1024]).unwrap();
    a.ask(READ, 0, 1);
    a.ends(1, 1);
    assert_eq!(a.page(1), [0; 1024]);
}

#[test]
fn a_device_with_several_drives() {
    let a = all(Setup::default());
    let other: Arc<dyn Node> = Arc::new(Raw::new(Arc::new(Bytes::from_vec(&[0x55; 32 << 10])), true).unwrap());
    let other = Disk::new(Some(other), Setup::default(), Box::new(|_| {})).unwrap();
    Disk::join_all([(0, &a.disk), (1, &other)], &a.machine, &a.slot);
    a.ask(OF + MEDIUM, 0, 1);
    a.ask(OF + FILL, 0, 2);
    a.ask(2 * OF + FILL, 0, 3);
    a.ends(1, 64);
    a.ends(2, 1);
    a.ends(3, 1);
    assert_eq!((a.page(2), a.page(3)), (a.disk(0), vec![0x55; 1024]));
    // Nobody is there, and one that is of no drive.
    a.ask(3 * OF + FILL, 0, 4);
    a.ends(4, 2);
    a.ask(FILL, 0, 5);
    a.ends(5, 2);
    // What one has under way is forgotten in that one.
    a.gate.set(false);
    a.ask(OF + FILL, 0, 6);
    until("it waits", || *lock(&a.gate.waiting) == 1);
    a.ask(FORGET, 0, 6);
    a.ask(2 * OF + FILL, 0, 7);
    a.ends(7, 1);
    a.gate.set(true);
    until("it ends", || a.disk.under_way() == 0);
    assert_eq!((a.how(6), a.page(6)), (0, vec![0; 1024]));
}
