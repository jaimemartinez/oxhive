// Own
//! Groups with threads, over a clock that is moved by hand: nothing here depends on how busy the machine is, but the last one.

use super::*;
use crate::error::code::ENOTSUP;
use crate::limits::Limited;
use crate::memory::Memory;
use crate::node::{Node, Zeros};
use crate::raw::Raw;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, Scope};
use std::time::Instant;

fn config(set: &str) -> Config {
    let mut c = Config::default();
    set.split_whitespace().for_each(|s| s.split_once('=').map(|(k, v)| c.set(k, v.parse().unwrap()).unwrap()).unwrap());
    c.check().unwrap();
    c
}

struct Trial {
    clock: Clock,
    group: Arc<Group>,
    done: Sender<char>,
    seen: Receiver<char>,
}

impl Trial {
    fn new(set: &str) -> Self {
        let clock = Clock::by_hand();
        let group = Group::new("g", &config(set), &clock);
        let (done, seen) = channel();
        Self { clock, group, done, seen }
    }
    /// If something fails, whoever waits goes out: the test says it, and does not wait for them for ever.
    fn scope<'e>(&'e self, what: impl for<'s> FnOnce(&'s Scope<'s, 'e>)) {
        thread::scope(|s| {
            if let Err(e) = catch_unwind(AssertUnwindSafe(|| what(s))) {
                _ = self.group.change(|c| {
                    *c = Config::default();
                    Ok(())
                });
                resume_unwind(e);
            }
        });
    }
    fn disk(&self) -> Arc<Disk> {
        let d = Disk::new();
        d.join(&self.group);
        Arc::new(d)
    }
    /// One that has to wait, and says its name when it starts. It is in its line when this returns.
    fn asks<'s>(&self, scope: &'s Scope<'s, '_>, disk: &Arc<Disk>, name: char, bytes: u64) {
        let before = self.group.waiting();
        let (disk, done) = (disk.clone(), self.done.clone());
        scope.spawn(move || {
            if name.is_uppercase() { disk.write(bytes) } else { disk.read(bytes) }
            done.send(name).unwrap();
        });
        while self.group.waiting() == before {
            thread::yield_now();
        }
    }
    /// Moves the time to the next one that can start, and says which and after how many milliseconds.
    fn next(&self) -> (char, u128) {
        let wait = self.group.next().unwrap();
        self.clock.advance(wait);
        (self.seen.recv_timeout(Duration::from_secs(20)).expect("somebody was left asleep"), wait.as_millis())
    }
    fn all(&self, n: usize) -> String {
        (0..n).map(|_| self.next().0).collect()
    }
}

#[test]
fn one_large_and_one_small() {
    let t = Trial::new("bps-total=1048576");
    let d = t.disk();
    d.read(10 << 20);
    t.scope(|s| {
        t.asks(s, &d, 'a', 512);
        // Not before its time.
        t.clock.advance(Duration::from_millis(9899));
        assert!(t.seen.recv_timeout(Duration::from_millis(50)).is_err());
        assert_eq!(t.next(), ('a', 1));
    });
}

#[test]
fn turns() {
    let t = Trial::new("iops-read=10");
    let (a, b, c) = (t.disk(), t.disk(), t.disk());
    a.read(1);
    a.read(1);
    t.scope(|s| {
        for name in ['a', 'a', 'a', 'a', 'a', 'a'] {
            t.asks(s, &a, name, 1);
        }
        t.asks(s, &b, 'b', 1);
        t.asks(s, &c, 'c', 1);
        assert_eq!(t.all(8), "abcaaaaa");
    });
}

#[test]
fn reads_and_writes_by_turns() {
    // One limit for both: neither is left behind.
    let t = Trial::new("iops-total=10");
    let d = t.disk();
    d.read(1);
    d.read(1);
    t.scope(|s| {
        for (r, w) in [('a', 'A'), ('b', 'B'), ('c', 'C'), ('d', 'D')] {
            t.asks(s, &d, r, 1);
            t.asks(s, &d, w, 1);
        }
        let order = t.all(8);
        let reads = order.chars().take(4).filter(char::is_ascii_lowercase).count();
        assert_eq!(reads, 2, "{order}");
        assert_eq!(order.to_lowercase().chars().filter(|c| "abcd".contains(*c)).count(), 8);
    });
    // One that waits only for the reads does not stop the writes.
    let t = Trial::new("iops-read=1");
    let d = t.disk();
    d.read(1);
    t.scope(|s| {
        t.asks(s, &d, 'a', 1);
        d.write(1);
        assert_eq!(t.next(), ('a', 900));
    });
}

#[test]
fn whoever_leaves_goes_out_and_the_others_are_not_lost() {
    for how in 0..4 {
        let t = Trial::new("iops-total=1");
        let (a, b) = (t.disk(), t.disk());
        a.read(1);
        t.scope(|s| {
            for name in ['a', 'a', 'A'] {
                t.asks(s, &a, name, 1);
            }
            t.asks(s, &b, 'b', 1);
            t.asks(s, &b, 'B', 1);
            let elsewhere = Group::new("h", &config("iops-total=1"), &t.clock);
            let mut held = None;
            match how {
                0 => a.leave(),
                1 => a.join(&elsewhere),
                2 => drop(a.drain()),
                _ => held = Some(a.drain()),
            }
            let mut out: Vec<char> = (0..3).map(|_| t.seen.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
            out.sort_unstable();
            assert_eq!(out, ['A', 'a', 'a']);
            assert_eq!(t.group.waiting(), 2);
            if held.is_some() {
                // Without limits meanwhile, and charged.
                a.read(1);
            }
            // The first one, those three and the one while it was drained, less the tenth.
            let charged = if held.is_some() { 4900 } else { 3900 };
            assert_eq!(t.next().1, charged);
            assert_eq!(t.next().1, 1000);
            drop(held);
        });
        assert_eq!(t.group.next(), None);
    }
}

#[test]
fn a_change_of_limits() {
    let t = Trial::new("bps-total=1000");
    let d = t.disk();
    d.write(1_000_100);
    t.scope(|s| {
        t.asks(s, &d, 'a', 1);
        assert_eq!(t.group.next(), Some(Duration::from_secs(1000)));
        t.group.change(|c| c.set("bps-total", 100_000)).unwrap();
        // Less than ten seconds, with the new rate, and not at once.
        let wait = t.next().1;
        assert!((9_800..=10_000).contains(&wait), "{wait}");
        // Wrong: nothing changes.
        assert!(t.group.change(|c| c.set("bps-read", 1)).is_err());
        assert_eq!(t.group.config(), config("bps-total=100000"));
        // None: who waited goes out by itself.
        t.clock.advance(Duration::from_secs(1));
        d.write(1_000_000);
        t.asks(s, &d, 'b', 1);
        t.group.change(|c| c.set("bps-total", 0)).unwrap();
        assert_eq!(t.seen.recv_timeout(Duration::from_secs(20)), Ok('b'));
    });
}

#[test]
fn large_ones_count_as_several() {
    let t = Trial::new("iops-total=1 iops-size=4096");
    let d = t.disk();
    d.read(6144);
    assert_eq!(t.group.next(), None);
    t.scope(|s| {
        t.asks(s, &d, 'a', 4096);
        assert_eq!(t.next(), ('a', 1400));
        t.asks(s, &d, 'b', 1);
        assert_eq!(t.next(), ('b', 1000));
    });
}

#[test]
fn by_name() {
    let groups = Groups::new(Clock::by_hand());
    let said = |r: Result<()>| r.unwrap_err().to_string();
    assert_eq!(said(groups.get("a").map(drop)), "Throttle group 'a' does not exist");
    let d = Disk::new();
    d.join(&groups.named("a"));
    assert!(Arc::ptr_eq(&groups.named("a"), &d.group().unwrap()));
    assert_eq!(said(groups.create("a", &Config::default()).map(drop)), "A group with this name already exists");
    d.leave();
    assert!(groups.get("a").is_err());
    groups.create("a", &config("iops-total=1")).unwrap();
    d.join(&groups.get("a").unwrap());
    assert_eq!(said(groups.delete("a")), "object 'a' is in use, can not be deleted");
    drop(d);
    groups.delete("a").unwrap();
    assert_eq!(said(groups.delete("a")), "object 'a' not found");
}

#[test]
fn a_disk_above_another() {
    let clock = Clock::by_hand();
    let group = Group::new("g", &config("bps-total=1000"), &clock);
    let disk = Disk::new();
    disk.join(&group);
    let below: Arc<dyn Node> = Arc::new(Raw::new(Arc::new(Memory::from_vec(&[1; 8192])), true).unwrap());
    let slow = below.zero(0, 512, Zeros { fast: true, unmap: false }).is_err_and(|e| e.code == ENOTSUP);
    let top = Limited::new(below, disk);
    top.zero(0, 4096, Zeros::default()).unwrap();
    let mut into = [9; 4096];
    thread::scope(|s| {
        let read = s.spawn(|| top.read(0, &mut into));
        if slow {
            while group.waiting() == 0 {
                thread::yield_now();
            }
            assert_eq!(group.next(), Some(Duration::from_millis(3996)));
            clock.advance(Duration::from_millis(3996));
        }
        read.join().unwrap().unwrap();
    });
    assert_eq!(into, [0; 4096]);
    assert_eq!(top.status(0, 512).unwrap().at, None);
    assert_eq!((top.format(), top.len()), ("throttle", 8192));
    // It does not wait for anything.
    top.flush().unwrap();
    top.close().unwrap();
}

/// With the true clock: the sum is right, all have their part, and nobody is left asleep while others come and go.
#[test]
fn many_threads() {
    const RATE: u64 = 2000;
    let group = Group::new("g", &config(&format!("iops-total={RATE}")), &Clock::real());
    let counts: [AtomicU64; 4] = Default::default();
    let begun = Instant::now();
    let time = Duration::from_secs(3);
    thread::scope(|s| {
        for (i, count) in counts.iter().enumerate() {
            let group = &group;
            s.spawn(move || {
                let d = Disk::new();
                d.join(group);
                while begun.elapsed() < time {
                    if i % 2 == 0 { d.read(1) } else { d.write(1) }
                    count.fetch_add(1, SeqCst);
                }
            });
        }
        // One that comes and goes, with nothing of its own.
        s.spawn(|| {
            while begun.elapsed() < time {
                let d = Disk::new();
                d.join(&group);
                drop(d.drain());
                thread::sleep(Duration::from_millis(1));
            }
        });
    });
    let took = begun.elapsed().as_secs_f64();
    let all: Vec<u64> = counts.iter().map(|c| c.load(SeqCst)).collect();
    let sum = all.iter().sum::<u64>() as f64;
    let most = took * RATE as f64 + RATE as f64 / 10.0 + 4.0;
    assert!(sum <= most, "{sum} of {most}");
    // A busy machine can only make it slower.
    assert!(sum > most * 0.8, "{sum} of {most}");
    let (least, largest) = (*all.iter().min().unwrap() as f64, *all.iter().max().unwrap() as f64);
    assert!(least > largest * 0.8, "{all:?}");
}
