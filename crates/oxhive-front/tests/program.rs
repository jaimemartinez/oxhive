//! The program itself: the file that it follows, the socket where it tells how it goes, and what it costs.
#![cfg(target_os = "linux")]

use oxhive_front::*;
use rustix::process::{Pid, Signal, kill_process};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A program that is still open for writing cannot be started, and whoever another test starts meanwhile has it open too.
static WRITES: Mutex<()> = Mutex::new(());

struct Program {
    /// The first one. Another may have taken over from it.
    child: Child,
    dir: PathBuf,
}

impl Drop for Program {
    fn drop(&mut self) {
        let last = self.pid();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(p) = last.filter(|p| *p != self.child.id()) {
            let _ = kill_process(Pid::from_raw(p as i32).unwrap(), Signal::KILL);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Program {
    fn start(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxfront-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // As after a program that was killed.
        std::fs::write(dir.join("state.sock"), "").unwrap();
        let _alone = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        // Its own copy, to change it as an update does.
        std::fs::copy(env!("CARGO_BIN_EXE_oxhive-front"), dir.join("oxhive-front")).unwrap();
        let child = Command::new(dir.join("oxhive-front")).args(["--leave", "4"])
            .arg("--plan").arg(dir.join("plan.json")).arg("--socket").arg(dir.join("state.sock"))
            .spawn().expect("oxhive-front does not start");
        Self { child, dir }
    }

    /// Who tells how it goes.
    fn pid(&self) -> Option<u32> {
        let s = UnixStream::connect(self.dir.join("state.sock")).ok()?;
        Some(rustix::net::sockopt::socket_peercred(&s).ok()?.pid.as_raw_nonzero().get() as u32)
    }

    /// The installed program changes, and it is told.
    fn update(&self, with: &[u8]) {
        use std::os::unix::fs::PermissionsExt;
        let (new, own) = (self.dir.join("dpkg-new"), self.dir.join("oxhive-front"));
        let alone = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        std::fs::write(&new, with).unwrap();
        std::fs::set_permissions(&new, PermissionsExt::from_mode(0o755)).unwrap();
        drop(alone);
        std::fs::rename(new, own).unwrap();
        kill_process(Pid::from_raw(self.pid().unwrap() as i32).unwrap(), Signal::HUP).unwrap();
    }

    fn write(&self, text: &[u8]) {
        std::fs::write(self.dir.join("new"), text).unwrap();
        std::fs::rename(self.dir.join("new"), self.dir.join("plan.json")).unwrap();
    }

    fn until(&self, what: &str, ok: impl Fn(&Report) -> bool) -> Report {
        let end = Instant::now() + Duration::from_secs(30);
        let mut last = None;
        while Instant::now() < end {
            let mut text = String::new();
            if let Ok(mut s) = UnixStream::connect(self.dir.join("state.sock")) && s.read_to_string(&mut text).is_ok() {
                let r: Report = serde_json::from_str(&text).unwrap();
                if ok(&r) {
                    return r;
                }
                last = Some(r);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{what}: {last:#?}");
    }

    /// Seconds of processor that it has used.
    fn processor(&self) -> f64 {
        let s = std::fs::read_to_string(format!("/proc/{}/stat", self.child.id())).unwrap();
        let f: Vec<&str> = s[s.rfind(')').unwrap() + 2..].split(' ').collect();
        (f[11].parse::<f64>().unwrap() + f[12].parse::<f64>().unwrap()) / 100.0
    }
}

fn plan(at: SocketAddr, to: &[SocketAddr]) -> Vec<u8> {
    let to = to.iter().map(|at| Target { vm: at.to_string(), at: *at }).collect();
    serde_json::to_vec(&Plan { services: vec![Service { id: "lan/web".into(), at, from: "127.0.0.1".parse().unwrap(), to, proxy: false }] }).unwrap()
}

fn free() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
}

/// Each connection goes to a thread that swallows everything and answers with one byte.
fn sink() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut b = vec![0; 256 << 10];
                while s.read(&mut b).is_ok_and(|n| n > 0) {}
                let _ = s.write_all(b"k");
            });
        }
    });
    at
}

fn good(r: &Report) -> bool {
    r.services.len() == 1 && r.services[0].problem.is_none() && r.services[0].to.iter().all(|t| t.good == Some(true))
}

#[test]
fn it_follows_the_file_and_a_bad_one_changes_nothing() {
    let p = Program::start("follow");
    p.until("without a plan", |r| *r == Report::default());
    let (at, a) = (free(), sink());
    p.write(&plan(at, &[a]));
    p.until("it shares", good);
    let ask = || {
        let mut s = TcpStream::connect(at).unwrap();
        s.write_all(b"hello").unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut b = Vec::new();
        s.read_to_end(&mut b).unwrap();
        assert_eq!(b, b"k");
    };
    ask();
    for bad in [&b"{\"services\":[{"[..], b"", br#"{"services":[],"something new":1}"#] {
        p.write(bad);
        let r = p.until("it says it", |r| r.problem.is_some());
        assert_eq!(r.services.len(), 1);
        ask();
        p.write(&plan(at, &[a]));
        p.until("good again", |r| r.problem.is_none());
    }
    // Without the module that writes it.
    std::fs::remove_file(p.dir.join("plan.json")).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    ask();
    p.write(br#"{"services":[]}"#);
    p.until("no service", |r| r.services.is_empty());
    assert!(TcpStream::connect(at).is_err());
}

/// Says again what it is told.
fn echo() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || std::io::copy(&mut &s, &mut &s));
        }
    });
    at
}

fn alive(s: &mut TcpStream) -> bool {
    let mut b = [0; 4];
    s.write_all(b"ping").is_ok() && s.read_exact(&mut b).is_ok() && b == *b"ping"
}

#[test]
fn another_version_takes_over_and_nobody_notices() {
    let mut p = Program::start("update");
    let same = std::fs::read(env!("CARGO_BIN_EXE_oxhive-front")).unwrap();
    // One of its machines is not there, and the new one knows it from the beginning.
    let (at, a, dead) = (free(), echo(), free());
    p.write(&plan(at, &[a, dead]));
    p.until("one is out", |r| r.services.len() == 1 && r.services[0].to[0].good == Some(true) && r.services[0].to[1].good == Some(false));
    let open = |n: usize| (0..n).map(|_| TcpStream::connect(at).unwrap()).collect::<Vec<_>>();
    let mut first = open(3);
    assert!(first.iter_mut().all(alive));

    let end = Arc::new(AtomicBool::new(false));
    let callers: Vec<_> = (0..8).map(|_| {
        let end = end.clone();
        std::thread::spawn(move || {
            let (mut n, mut worst) = (0, Duration::ZERO);
            while !end.load(Relaxed) {
                let t = Instant::now();
                assert!(alive(&mut TcpStream::connect(at).unwrap()), "somebody was cut after {n}");
                (n, worst) = (n + 1, worst.max(t.elapsed()));
            }
            (n, worst)
        })
    }).collect();
    std::thread::sleep(Duration::from_millis(300));
    let one = p.pid();
    p.update(&same);
    let r = p.until("the second", |r| p.pid() != one && r.before.is_some_and(|b| b.open >= 3));
    assert_eq!(r.services[0].to[1].good, Some(false), "{r:#?}");
    assert!(r.services[0].total > 3 && r.before.unwrap().until > now());
    let mut second = open(2);
    assert!(first.iter_mut().chain(&mut second).all(alive));

    // Another one before the first has ended. All go on, and are counted.
    let two = p.pid();
    p.update(&same);
    p.until("the third", |r| p.pid() != two && r.before.is_some_and(|b| b.open >= 5));
    assert!(p.child.try_wait().unwrap().is_none());
    assert!(first.iter_mut().chain(&mut second).all(alive));
    let mut third = open(1);
    end.store(true, Relaxed);
    let said: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    println!("{} calls during two updates, and the longest took {:?}", said.iter().map(|s| s.0).sum::<u32>(), said.iter().map(|s| s.1).max().unwrap());

    // What does not end in its time is cut, and only that.
    p.until("those of before are over", |r| r.before.is_none());
    assert!(p.child.wait().unwrap().success());
    assert!(!first.iter_mut().chain(&mut second).any(alive));
    assert!(third.iter_mut().all(alive));

    // They do not pile up.
    for n in 1..=5 {
        let mut kept = open(1);
        let last = p.pid();
        p.update(&same);
        p.until("one more", |r| p.pid() != last && r.before.is_some());
        let r = p.until("the old ones are few", |r| r.before.is_none_or(|b| b.programs <= 3));
        println!("after {n} more: {:?}", r.before);
        assert!(alive(&mut kept[0]));
        std::mem::forget(kept);
    }

    // The plan is still followed, also when it changes at the same moment.
    let b = echo();
    let last = p.pid();
    p.update(&same);
    p.write(&plan(at, &[a, b]));
    p.until("the last plan", |r| p.pid() != last && r.services.len() == 1 && r.services[0].to[1].at == b);
    p.write(br#"{"services":[]}"#);
    p.until("no service", |r| r.services.is_empty());
    assert!(TcpStream::connect(at).is_err());
}

/// It ends, so that systemd starts what is installed, and the one that did not work does not stay.
#[test]
fn one_that_cannot_take_over_leaves_nobody() {
    for bad in [&b"#!/bin/sh\nexit 1\n"[..], b"not a program"] {
        let mut p = Program::start("bad");
        let (at, a) = (free(), echo());
        p.write(&plan(at, &[a]));
        p.until("it shares", good);
        p.update(bad);
        assert!(!p.child.wait().unwrap().success());
        assert!(TcpStream::connect(at).is_err());
    }
}

fn bytes(to: SocketAddr, streams: usize) -> f64 {
    let (end, all) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let began = Instant::now();
    let t: Vec<_> = (0..streams).map(|_| {
        let (end, all) = (end.clone(), all.clone());
        std::thread::spawn(move || {
            let (mut s, b) = (TcpStream::connect(to).unwrap(), vec![1; 128 << 10]);
            while !end.load(Relaxed) {
                s.write_all(&b).unwrap();
                all.fetch_add(b.len() as u64, Relaxed);
            }
        })
    }).collect();
    std::thread::sleep(Duration::from_secs(5));
    end.store(true, Relaxed);
    t.into_iter().for_each(|t| t.join().unwrap());
    all.load(Relaxed) as f64 * 8.0 / 1e9 / began.elapsed().as_secs_f64()
}

fn calls(to: SocketAddr, at_once: usize) -> (f64, Duration) {
    let end = Instant::now() + Duration::from_secs(5);
    let t: Vec<_> = (0..at_once).map(|_| {
        std::thread::spawn(move || {
            let mut took = Vec::new();
            while Instant::now() < end {
                let (t, mut b) = (Instant::now(), Vec::new());
                let mut s = TcpStream::connect(to).unwrap();
                s.write_all(b"hello").unwrap();
                s.shutdown(std::net::Shutdown::Write).unwrap();
                s.read_to_end(&mut b).unwrap();
                assert_eq!(b, b"k");
                took.push(t.elapsed());
            }
            took
        })
    }).collect();
    let mut all: Vec<_> = t.into_iter().flat_map(|t| t.join().unwrap()).collect();
    all.sort();
    (all.len() as f64 / 5.0, all[all.len() / 2])
}

/// Only measures, in the loopback, where the network costs nothing and so the balancer looks its worst.
#[test]
#[ignore = "it measures: --release, with the computer calm"]
fn what_it_costs() {
    let p = Program::start("cost");
    let (at, a, b) = (free(), sink(), sink());
    p.write(&plan(at, &[a, b]));
    p.until("it shares", good);
    for streams in [1, 4, 16] {
        let direct = bytes(a, streams);
        let before = p.processor();
        let through = bytes(at, streams);
        println!("{streams} streams: direct {direct:.1} Gbit/s, through it {through:.1} Gbit/s with {:.2} processors", (p.processor() - before) / 5.0);
    }
    for at_once in [1, 32] {
        let (direct, d) = calls(a, at_once);
        let before = p.processor();
        let (through, t) = calls(at, at_once);
        println!("{at_once} callers: direct {direct:.0}/s, median {d:?}; through it {through:.0}/s, median {t:?}, with {:.2} processors", (p.processor() - before) / 5.0);
    }
    let r = p.until("report", |r| r.services[0].open == 0);
    assert_eq!(r.services[0].lost, 0, "{r:#?}");
}
