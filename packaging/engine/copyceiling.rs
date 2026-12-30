// Own
//! What a packet costs from the memory of one process to that of another, without machines: `rustc -O copyceiling.rs && ./copyceiling SECONDS`.
//!
//! Two forms. In `one copy`, a process apart takes it from the memory of the first and leaves it in that of the second. In `two copies`, the first one leaves it in a memory
//! of both and the second takes it from there. Each with nothing at the ends, and with what a guest does at each end: a copy from its program, and another to its program.
//! Who has nothing to do looks without rest (`looking`), or sleeps and is woken (`sleeping`). `near` goes over 4 MiB, that a cache has; `far` over 256 MiB.
use std::sync::atomic::{AtomicU64, Ordering::*, fence};
use std::time::Instant;

unsafe extern "C" {
    fn mmap(at: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(at: *mut u8, len: usize) -> i32;
    fn fork() -> i32;
    fn waitpid(pid: i32, status: *mut i32, how: i32) -> i32;
    fn _exit(code: i32) -> !;
    fn eventfd(first: u32, flags: i32) -> i32;
    fn read(fd: i32, to: *mut u8, len: usize) -> isize;
    fn write(fd: i32, from: *const u8, len: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn getrusage(who: i32, to: *mut [i64; 18]) -> i32;
}

/// How far one stage has got, each in lines of its own.
#[repr(align(256))]
struct Count {
    done: AtomicU64,
    sleeps: AtomicU64,
}

/// What the processes of one trial have in common.
#[repr(C)]
struct Common {
    counts: [Count; 5],
    over: AtomicU64,
    wakes: AtomicU64,
}

#[derive(Clone, Copy)]
struct Region(*mut u8, usize);

#[derive(Clone, Copy)]
enum Does {
    /// Only the first bytes are read.
    Looks(Region),
    Copies(Region, Region),
}

/// The buffers of the one who receives are of this size, as those that Linux gives to its card.
const PIECE: usize = 1536;

fn region(len: usize) -> Region {
    // Shared, without a file, for reading and writing.
    let at = unsafe { mmap(std::ptr::null_mut(), len, 3, 0x21, -1, 0) };
    assert!(at as isize != -1, "no memory");
    unsafe { std::ptr::write_bytes(at, 1, len) };
    Region(at, len)
}

fn place(r: Region, n: u64, len: usize) -> *mut u8 {
    let step = len.next_multiple_of(4096);
    unsafe { r.0.add((n as usize % (r.1 / step)) * step) }
}

fn spent() -> f64 {
    let mut u = [0i64; 18];
    unsafe { getrusage(-1, &mut u) };
    (u[0] + u[2]) as f64 + (u[1] + u[3]) as f64 / 1e6
}

struct Trial {
    len: usize,
    /// How many may be under way.
    room: u64,
    /// How many are told at once, at the most.
    turn: u64,
    sleeps: bool,
    seconds: f64,
}

impl Trial {
    /// Gives packets a second, seconds of processor for each second, and wakes for each packet.
    fn run(&self, stages: &[Does]) -> (f64, f64, f64) {
        let size = std::mem::size_of::<Common>();
        let shared = region(size.next_multiple_of(4096));
        unsafe { std::ptr::write_bytes(shared.0, 0, shared.1) };
        let common = unsafe { &*(shared.0 as *const Common) };
        let bells: Vec<i32> = stages.iter().map(|_| unsafe { eventfd(0, 0) }).collect();
        let (before, began) = (spent(), Instant::now());
        let children: Vec<i32> = (0..stages.len())
            .map(|n| match unsafe { fork() } {
                0 => {
                    self.stage(common, &bells, stages, n, began);
                    unsafe { _exit(0) }
                }
                pid => {
                    assert!(pid > 0, "no process");
                    pid
                }
            })
            .collect();
        for pid in children {
            let mut status = 0;
            assert!(unsafe { waitpid(pid, &mut status, 0) } == pid && status == 0, "a stage ended badly");
        }
        let (took, used) = (began.elapsed().as_secs_f64(), spent() - before);
        let all = common.counts[stages.len() - 1].done.load(Relaxed) as f64;
        let wakes = common.wakes.load(Relaxed) as f64;
        for b in bells {
            unsafe { close(b) };
        }
        unsafe { munmap(shared.0, shared.1) };
        (all / took, used / took, wakes / all.max(1.0))
    }

    fn stage(&self, c: &Common, bells: &[i32], stages: &[Does], me: usize, began: Instant) {
        let last = stages.len() - 1;
        let before = if me == 0 { last } else { me - 1 };
        // How far this one may go.
        let may = || c.counts[before].done.load(Acquire) + if me == 0 { self.room } else { 0 };
        let (mut done, mut seen, mut looks) = (0u64, 0u64, 0u64);
        let wake = |n: usize| {
            let one = 1u64;
            unsafe { write(bells[n], (&raw const one).cast(), 8) };
        };
        loop {
            if seen == done {
                seen = may();
            }
            if seen == done {
                if me != 0 && c.over.load(Acquire) == 1 && may() == done {
                    return;
                }
                if self.sleeps {
                    c.counts[me].sleeps.store(1, SeqCst);
                    fence(SeqCst);
                    if may() == done && (me == 0 || c.over.load(SeqCst) == 0) {
                        let mut got = 0u64;
                        unsafe { read(bells[me], (&raw mut got).cast(), 8) };
                    }
                    c.counts[me].sleeps.store(0, SeqCst);
                } else {
                    std::hint::spin_loop();
                }
                continue;
            }
            let until = seen.min(done + self.turn);
            for n in done..until {
                match stages[me] {
                    Does::Looks(r) => {
                        std::hint::black_box(unsafe { std::ptr::read_volatile(place(r, n, self.len) as *const [u64; 8]) });
                    }
                    Does::Copies(from, to) => {
                        let (from, to) = (place(from, n, self.len), place(to, n, self.len));
                        let mut at = 0;
                        while at < self.len {
                            let some = PIECE.min(self.len - at);
                            unsafe { std::ptr::copy_nonoverlapping(from.add(at), to.add(at), some) };
                            at += some;
                        }
                    }
                }
            }
            done = until;
            c.counts[me].done.store(done, Release);
            let next = if me == last { 0 } else { me + 1 };
            if self.sleeps {
                fence(SeqCst);
                if c.counts[next].sleeps.swap(0, SeqCst) == 1 {
                    c.wakes.fetch_add(1, Relaxed);
                    wake(next);
                }
            }
            looks += 1;
            if me == 0 && looks % 16 == 0 && began.elapsed().as_secs_f64() > self.seconds {
                c.over.store(1, SeqCst);
                (1..stages.len()).for_each(wake);
                return;
            }
        }
    }
}

fn main() {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    println!("| Size | Memory | Way | Ends | Waits | Thousands a second | Gbit/s | Processors | s for each GB | Wakes for each |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for (where_, size) in [("near", 4 << 20), ("far", 256 << 20)] {
        let (a, b, pool) = (region(size), region(size), region(4 << 20));
        let (from, to) = (region(1 << 20), region(1 << 20));
        for (len, turn) in [(65000, 1), (1514, 32), (64, 32)] {
            for (way, middle) in [("one copy", vec![Does::Copies(a, b)]), ("two copies", vec![Does::Copies(a, pool), Does::Copies(pool, b)])] {
                for ends in [false, true] {
                    let mut stages = middle.clone();
                    if ends {
                        stages.insert(0, Does::Copies(from, a));
                        stages.push(Does::Copies(b, to));
                    } else if way == "one copy" {
                        stages.insert(0, Does::Looks(a));
                        stages.push(Does::Looks(b));
                    }
                    for sleeps in [false, true] {
                        let t = Trial { len, room: 256, turn, sleeps, seconds };
                        let (rate, used, wakes) = t.run(&stages);
                        let gb = rate * len as f64 / 1e9;
                        println!(
                            "| {len} | {where_} | {way} | {} | {} | {:.1} | {:.1} | {used:.2} | {:.3} | {wakes:.3} |",
                            if ends { "as a guest" } else { "nothing" },
                            if sleeps { "sleeping" } else { "looking" },
                            rate / 1e3,
                            gb * 8.0,
                            used / gb
                        );
                    }
                }
            }
        }
        for r in [a, b, pool, from, to] {
            unsafe { munmap(r.0, r.1) };
        }
    }
    // One alone, that has to have gone the whole way before the next: what its wakes cost.
    let (a, b, pool) = (region(4 << 20), region(4 << 20), region(4 << 20));
    for (way, stages) in [("one copy", vec![Does::Looks(a), Does::Copies(a, b), Does::Looks(b)]), ("two copies", vec![Does::Copies(a, pool), Does::Copies(pool, b)])] {
        for sleeps in [false, true] {
            let (rate, used, _) = Trial { len: 64, room: 1, turn: 1, sleeps, seconds }.run(&stages);
            println!("one alone, {way}, {}: {:.2} us for each, {used:.2} processors", if sleeps { "sleeping" } else { "looking" }, 1e6 / rate);
        }
    }
}
