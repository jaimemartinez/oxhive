// Own
use super::*;
use crate::file::{Access, Cache};
use crate::open::{Want, open};
use std::collections::HashMap;

/// A disk in a file without the memory of the system. None: the folder of this computer cannot do it.
fn disk(name: &str, format: &str, len: &str) -> Option<(Arc<dyn Node>, String)> {
    // The folder for what is temporary may be in memory, and there it cannot be tried.
    let path = std::env::current_dir().unwrap().join(format!("many-{}-{name}.{format}", std::process::id())).to_str().unwrap().to_string();
    let args: Vec<std::ffi::OsString> = ["img", "create", "-f", format, &path, len].map(Into::into).into();
    assert_eq!(crate::img::main(&args, &mut Vec::new(), &mut Vec::new()), 0);
    let node = again(&path, format);
    if node.is_none() {
        _ = std::fs::remove_file(&path);
        assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "here it has to be tried");
    }
    node.map(|n| (n, path))
}
fn again(path: &str, format: &str) -> Option<Arc<dyn Node>> {
    let want = Want { format: Some(format.into()), access: Access { write: true, cache: Cache::None, ..Access::default() }, backing: true, data: true, ..Want::default() };
    open(path, &want).ok().filter(|n| n.goes_straight())
}

fn asked(number: u64, what: What, at: u64, len: usize, with: u8) -> Asked {
    Asked { number, what, at, memory: Room::filled(len, with) }
}
const WRITE_IT: What = What::Write { through: false };

/// Submits all and collects all: by number.
fn all(q: &Queue, mut list: Vec<Asked>) -> HashMap<u64, End> {
    let (mut got, mut ends) = (HashMap::new(), Vec::new());
    let mut left = list.len();
    while left > 0 {
        q.submit(&mut list);
        q.collect(&mut ends, Wait::One);
        assert!(!ends.is_empty());
        for e in ends.drain(..) {
            left -= 1;
            assert!(got.insert(e.number, e).is_none(), "it ended twice");
        }
    }
    q.collect(&mut ends, Wait::One);
    assert!(ends.is_empty());
    got
}

#[test]
fn each_one_ends_once_with_its_own_data() {
    for format in ["raw", "qcow2"] {
        let Some((node, path)) = disk("ends", format, "16M") else { return };
        let q = Queue::new(&node, 32).unwrap();
        // New clusters, then written again in their place, then read. More than there is room for, and some that no drive takes as they are.
        for turn in 1..4u8 {
            let list = (0..200).map(|n| asked(n, WRITE_IT, n * 65536 + if n.is_multiple_of(7) { 512 } else { 0 }, if n.is_multiple_of(5) { 700 } else { 4096 }, n as u8 ^ turn)).collect();
            assert!(all(&q, list).values().all(|e| e.done.is_ok()));
        }
        let got = all(&q, (0..200).map(|n| asked(n, What::Read, n * 65536, 8192, 0xee)).collect());
        for (n, e) in &got {
            let (from, len) = (if n.is_multiple_of(7) { 512 } else { 0 }, if n.is_multiple_of(5) { 700 } else { 4096 });
            let right = |i: usize| if (from..from + len).contains(&i) { *n as u8 ^ 3 } else { 0 };
            assert!(e.done.is_ok() && e.memory.len() == 8192 && e.memory.iter().enumerate().all(|(i, &b)| b == right(i)), "{format} {n}");
        }
        // Each one has its own error, and the others go on.
        let bad = all(&q, vec![asked(1, What::Read, 0, 4096, 0), asked(2, WRITE_IT, (1 << 63) + 4096, 4096, 0), asked(3, What::Flush, 0, 0, 0), asked(4, What::Discard { len: 65536 }, 65536, 0, 0)]);
        assert!([1, 3, 4].iter().all(|n| bad[n].done.is_ok()));
        assert!(bad[&2].done.is_err(), "{format}");
        drop(q);
        node.close().unwrap();
        drop(node);
        std::fs::remove_file(path).unwrap();
    }
}

/// Parts of a block and whole blocks at the same time: nothing of the others is lost.
#[test]
fn a_part_of_a_block_and_the_whole_beside_it() {
    let Some((node, path)) = disk("parts", "raw", "1M") else { return };
    let q = Queue::new(&node, 32).unwrap();
    for turn in 0..200u32 {
        // Blocks of 4096: one that is written whole, and one with a part of 100 bytes in it, one after the other. No two on the same place.
        let with = turn as u8;
        let list = (0..32u64).map(|n| if n.is_multiple_of(2) { asked(n, WRITE_IT, n * 4096, 4096, with) } else { asked(n, WRITE_IT, n * 4096 + 1000, 100, with) }).collect();
        assert!(all(&q, list).values().all(|e| e.done.is_ok()));
        let mut b = vec![0; 32 * 4096];
        node.read(0, &mut b).unwrap();
        for (n, b) in b.chunks(4096).enumerate() {
            assert!(if n.is_multiple_of(2) { b.iter().all(|&b| b == with) } else { b[1000..1100].iter().all(|&b| b == with) && b[..1000].iter().all(|&b| b == 0) });
        }
    }
    drop(q);
    std::fs::remove_file(path).unwrap();
}

/// Whoever needs that nothing is under way gets it, also from the thread that would have to collect, and nothing that was written is lost.
#[test]
fn who_wants_to_be_alone_does_not_wait_for_who_collects() {
    let Some((node, path)) = disk("alone", "qcow2", "16M") else { return };
    let q = Queue::new(&node, 64).unwrap();
    assert!(all(&q, (0..64).map(|n| asked(n, WRITE_IT, n * 65536, 65536, 1)).collect()).values().all(|e| e.done.is_ok()));
    for turn in 2..12u8 {
        let mut list: Vec<_> = (0..64).map(|n| asked(n, WRITE_IT, n * 65536, 65536, turn)).collect();
        assert_eq!(q.submit(&mut list), 64);
        let image = node.qcow2().unwrap();
        image.snapshot_create("s", 0, 0).unwrap();
        let id = image.snapshots()[0].id.clone();
        let mut ends = Vec::new();
        while ends.len() < 64 {
            q.collect(&mut ends, Wait::One);
        }
        assert!(ends.iter().all(|e| e.done.is_ok()));
        let mut b = vec![0; 4 << 20];
        node.read(0, &mut b).unwrap();
        assert!(b.iter().all(|&b| b == turn));
        image.snapshot_delete(&id, "s").unwrap();
    }
    // The same to let go of it.
    let mut list: Vec<_> = (0..64).map(|n| asked(n, WRITE_IT, n * 65536, 65536, 99)).collect();
    q.submit(&mut list);
    let until = Instant::now() + Duration::from_secs(60);
    for how in [crate::node::Leave::Shut(until), crate::node::Leave::Wait(until), crate::node::Leave::Go] {
        node.let_go(how).unwrap();
    }
    let mut ends = Vec::new();
    while ends.len() < 64 {
        q.collect(&mut ends, Wait::One);
    }
    assert!(ends.iter().all(|e| e.done.is_ok()));
    // Now it is an error for each one.
    assert!(all(&q, vec![asked(1, What::Read, 0, 4096, 0), asked(2, WRITE_IT, 0, 4096, 0)]).values().all(|e| e.done.is_err()));
    drop(q);
    drop(node);
    let node = again(&path, "qcow2").unwrap();
    let mut b = vec![0; 4 << 20];
    node.read(0, &mut b).unwrap();
    assert!(b.iter().all(|&b| b == 99));
    drop(node);
    std::fs::remove_file(path).unwrap();
}

/// Not to wait gives what there is; until a moment comes back then; and to let go of a queue with requests under way waits for them.
#[test]
fn how_long_it_waits() {
    let Some((node, path)) = disk("waits", "raw", "4M") else { return };
    let q = Queue::new(&node, 4).unwrap();
    let mut ends = Vec::new();
    let begun = Instant::now();
    q.collect(&mut ends, Wait::One);
    q.collect(&mut ends, Wait::Until(Instant::now() + Duration::from_secs(60)));
    assert!(ends.is_empty() && begun.elapsed() < Duration::from_secs(10), "there was nothing to wait for");
    let mut list: Vec<_> = (0..6).map(|n| asked(n, WRITE_IT, n * 4096, 4096, 5)).collect();
    assert_eq!((q.submit(&mut list), list.len(), q.submit(&mut list)), (4, 2, 0));
    // Also one that is alone.
    while ends.len() < 4 {
        q.collect(&mut ends, Wait::No);
    }
    list.truncate(1);
    q.submit(&mut list);
    while ends.len() < 5 {
        q.collect(&mut ends, Wait::Until(Instant::now() + Duration::from_millis(5)));
    }
    let mut list: Vec<_> = (0..4).map(|n| asked(n, WRITE_IT, n * 4096 + if n == 3 { 1 } else { 0 }, 4096, 6)).collect();
    q.submit(&mut list);
    drop(q);
    let mut b = vec![0; 3 * 4096];
    node.read(0, &mut b).unwrap();
    assert!(b.iter().all(|&b| b == 6));
    drop(node);
    std::fs::remove_file(path).unwrap();
}

/// A drive or an image without anything to gain has no queue.
#[test]
fn who_has_none() {
    let m: Arc<dyn crate::bytes::Bytes> = Arc::new(crate::memory::Memory::from_vec(&[0; 4096]));
    let n: Arc<dyn Node> = Arc::new(crate::raw::Raw::new(m, true).unwrap());
    assert!(Queue::new(&n, 8).is_none());
}

/// Of a disk that keeps nothing each one ends at once, in the thread that asks. One that takes its time goes the usual way.
#[test]
fn what_never_waits_does_not_go_to_a_thread() {
    let open = |delay: &str| {
        let mut o = crate::options::Flat::new();
        for (k, v) in [("driver", "null-co"), ("size", "1M"), ("latency-ns", delay)] {
            o.set(k, v);
        }
        crate::open::from_options(o, &Want { access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() }).unwrap()
    };
    let node = open("0");
    assert!(matches!(node.straight(0, 4096, false), Way::Zeros) && matches!(node.straight(0, 4096, true), Way::Nothing));
    assert!(matches!(node.straight(1 << 20, 512, false), Way::Usual) && matches!(node.straight(1 << 20, 512, true), Way::Usual));
    let q = Queue::new(&node, 32).unwrap();
    let got = all(&q, (0..100).map(|n| asked(n, if n.is_multiple_of(2) { WRITE_IT } else { What::Read }, n * 4096, 4096, 9)).collect());
    assert!(got.iter().all(|(n, e)| e.done.is_ok() && e.memory.iter().all(|&b| b == if n.is_multiple_of(2) { 9 } else { 0 })));
    let mut ends = Vec::new();
    assert_eq!(q.submit(&mut vec![asked(1, WRITE_IT, 0, 4096, 9)]), 1);
    assert!(q.0.lock().jobs.is_empty());
    q.collect(&mut ends, Wait::No);
    assert!(ends.len() == 1 && ends[0].done.is_ok());
    // Nothing was left inside.
    node.let_go(crate::door::Leave::Shut(Instant::now() + Duration::from_secs(5))).unwrap();
    node.let_go(crate::door::Leave::Back).unwrap();
    assert_eq!(q.0.lock().helpers, 0);
    assert!(!open("1000").goes_straight());
}

/// What was submitted and nobody had begun, because it was alone or because the kernel did not take it, is done before the disk is let go of, also if who lets go is the one that would
/// collect. What comes after is not.
#[test]
fn what_was_taken_is_done_before_it_is_let_go() {
    use crate::node::Leave;
    for format in ["raw", "qcow2"] {
        for (count, wrong) in [(1, 0), (32, 1), (32, 2), (32, 3)] {
            let Some((node, path)) = disk("taken", format, "4M") else { return };
            let q = Queue::new(&node, 32).unwrap();
            assert!(all(&q, (0..32).map(|n| asked(n, WRITE_IT, n * 65536, 65536, 1)).collect()).values().all(|e| e.done.is_ok()));
            q.0.wrong.store(wrong, Release);
            assert_eq!(q.submit(&mut (0..count).map(|n| asked(n, WRITE_IT, n * 65536, 65536, 2)).collect()), count as usize);
            let until = Instant::now() + Duration::from_secs(60);
            for how in [Leave::Shut(until), Leave::Wait(until), Leave::Go] {
                node.let_go(how).unwrap();
            }
            let mut ends = Vec::new();
            while ends.len() < count as usize {
                q.collect(&mut ends, Wait::One);
            }
            assert!(ends.iter().all(|e| e.done.is_ok()), "{format}, {count}, {wrong}");
            assert!(all(&q, vec![asked(1, WRITE_IT, 0, 4096, 3)])[&1].done.is_err());
            drop(q);
            drop(node);
            let mut b = vec![0; 32 * 65536];
            again(&path, format).unwrap().read(0, &mut b).unwrap();
            assert!(b.chunks(65536).enumerate().all(|(n, b)| b.iter().all(|&b| b == if n < count as usize { 2 } else { 1 })), "{format}, {count}, {wrong}");
            std::fs::remove_file(path).unwrap();
        }
    }
}

/// The kernel takes nothing, or says that it failed, or that it did not do all: it is done the usual way, and whoever waits is told of it once.
#[test]
fn what_the_kernel_does_not_do_is_done_the_usual_way() {
    for format in ["raw", "qcow2"] {
        let Some((node, path)) = disk("wrong", format, "4M") else { return };
        let q = Queue::new(&node, 16).unwrap();
        for turn in 0..12u8 {
            q.0.wrong.store(turn % 4, Release);
            let list = (0..64).map(|n| asked(n, WRITE_IT, n * 65536, 65536, n as u8 ^ turn)).collect();
            assert!(all(&q, list).values().all(|e| e.done.is_ok()), "{format} {turn}");
            let got = all(&q, (0..64).map(|n| asked(n, What::Read, n * 65536, 65536, 0xee)).collect());
            assert!(got.iter().all(|(n, e)| e.done.is_ok() && e.memory.iter().all(|&b| b == *n as u8 ^ turn)), "{format} {turn}");
        }
        // What cannot be done at all is told of each one, and nothing stays under way.
        q.0.wrong.store(2, Release);
        node.reopen(Access { cache: Cache::None, ..Access::default() }).unwrap();
        assert!(all(&q, (0..16).map(|n| asked(n, WRITE_IT, n * 65536, 4096, 1)).collect()).values().all(|e| e.done.is_err()));
        drop(q);
        drop(node);
        std::fs::remove_file(path).unwrap();
    }
}

/// A flush that comes after the end of a write waits for the drive, though the file did not see that write.
#[test]
fn a_flush_after_an_end_goes_to_the_drive() {
    use crate::file::{Driver, FileBytes};
    let Some((node, path)) = disk("flush", "raw", "1M") else { return };
    drop(node);
    let file = Arc::new(FileBytes::open_unlocked(&path, Driver::File, Access { write: true, cache: Cache::None, ..Access::default() }).unwrap());
    let node: Arc<dyn Node> = Arc::new(crate::raw::Raw::new(file.clone(), true).unwrap());
    let q = Queue::new(&node, 8).unwrap();
    for _ in 0..3 {
        assert!(all(&q, (0..8).map(|n| asked(n, WRITE_IT, n * 4096, 4096, 1)).collect()).values().all(|e| e.done.is_ok()));
        assert!(!file.kept());
        assert!(all(&q, vec![asked(1, What::Flush, 0, 0, 0)])[&1].done.is_ok());
        assert!(file.kept());
    }
    assert!(all(&q, (0..8).map(|n| asked(n, What::Write { through: true }, n * 4096, 4096, 2)).collect()).values().all(|e| e.done.is_ok()));
    assert!(file.kept());
    drop((q, node, file));
    std::fs::remove_file(path).unwrap();
}

/// Somebody has the tables and waits for the drive: who asks where something is does not wait too.
#[test]
fn who_hears_the_ends_does_not_wait_for_the_tables() {
    let Some((node, path)) = disk("tables", "qcow2", "1M") else { return };
    node.write(0, &[1; 65536]).unwrap();
    assert!(matches!(node.straight(0, 4096, false), Way::File(_)));
    let image = node.qcow2().unwrap();
    std::thread::scope(|s| {
        let held = image.lock();
        // If it waited it would be for ever, and this says so.
        let one = s.spawn(|| matches!(node.straight(0, 4096, false), Way::Usual));
        let until = Instant::now() + Duration::from_secs(60);
        while !one.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        let soon = one.is_finished();
        drop(held);
        assert!(one.join().unwrap() && soon);
    });
    assert!(matches!(node.straight(0, 4096, true), Way::File(_)));
    drop(node);
    std::fs::remove_file(path).unwrap();
}

/// Others take from the kernel what has ended, as whoever wants to be alone does, and with it what would wake the one that waits for all of it.
#[test]
fn who_waits_is_woken_whoever_takes_the_ends() {
    let Some((node, path)) = disk("bell", "raw", "4M") else { return };
    let q = Queue::new(&node, 16).unwrap();
    let over = AtomicBool::new(false);
    let begun = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Acquire) && begun.elapsed() < Duration::from_secs(400) {
                advance();
            }
        });
        // Some go straight, and some by the threads, which ring.
        for _ in 0..300 {
            let list = (0..16).map(|n| asked(n, WRITE_IT, n * 65536, if n.is_multiple_of(4) { 100 } else { 4096 }, 1)).collect();
            assert!(all(&q, list).values().all(|e| e.done.is_ok()));
        }
        over.store(true, Release);
        assert!(begun.elapsed() < Duration::from_secs(200), "somebody was not woken");
    });
    drop(q);
    drop(node);
    std::fs::remove_file(path).unwrap();
}
