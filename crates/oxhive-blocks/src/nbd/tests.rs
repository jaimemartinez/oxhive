// Own
//! Our client against our server, and the faults that are not to come back.

use super::client::{Client, Fault, Wish, list};
use super::export::{Export, Setup};
use super::proto::{Mode, STATE_HOLE, STATE_ZERO};
use super::server::{End, Limits, Listener, Server};
use super::stream::{Address, Socket, Stream, pair};
use super::testing::{Disk, Op};
use super::*;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::error::code;
use crate::door::Leave;
use crate::file::Access;
use crate::options::Flat;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODES: [Mode; 3] = [Mode::Simple, Mode::Structured, Mode::Extended];

fn server(limits: Limits, disk: &Arc<Disk>) -> Arc<Server> {
    let s = Server::new(limits, None, |_| ()).unwrap();
    s.add(Export::new(Setup { description: "a disk".into(), ..Setup::new("n", disk.clone()) }).unwrap()).unwrap();
    s
}

fn enter(s: &Arc<Server>) -> Socket {
    let (ours, theirs) = pair().unwrap();
    s.attend(theirs);
    ours
}

fn client(s: &Arc<Server>, most: Mode) -> Client {
    Client::new(enter(s), &Wish { export: "n", most, time: Some(Duration::from_secs(20)), ..Wish::default() }).unwrap()
}

fn said(r: std::result::Result<(), Fault>) -> i32 {
    match r {
        Err(Fault::Said(e)) => e.code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn all_that_can_be_asked_in_the_three_modes() {
    for mode in MODES {
        let disk = Disk::new(4 << 20);
        let s = server(Limits::default(), &disk);
        let c = client(&s, mode);
        assert_eq!((c.mode, c.info.size, c.has_status()), (mode, Some(4 << 20), mode > Mode::Simple));
        let data: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8 + 1).collect();
        c.write(65536, &data, 0).unwrap();
        c.write(3 << 20, &data[..512], super::proto::flag::FUA).unwrap();
        assert_eq!(disk.unflushed(), 0);
        let mut b = vec![9; 2 << 20];
        c.read(0, &mut b).unwrap();
        assert!(b[..65536].iter().all(|b| *b == 0) && b[65536..][..1 << 20] == data && b[65536 + (1 << 20)..].iter().all(|b| *b == 0));
        c.order(super::proto::cmd::ZEROES, 65536, 65536, 0).unwrap();
        c.order(super::proto::cmd::TRIM, 131072, 65536, 0).unwrap();
        c.order(super::proto::cmd::FLUSH, 0, 0, 0).unwrap();
        c.read(65536, &mut b[..65536]).unwrap();
        assert!(b[..65536].iter().all(|b| *b == 0));
        if mode > Mode::Simple {
            assert_eq!(c.status(0, 4096).unwrap(), (4096, STATE_HOLE | STATE_ZERO));
            assert_eq!(c.status(262144, 4096).unwrap(), (4096, 0));
        }
        // Outside, also where the sum does not fit in 64 bits.
        assert_eq!(said(c.write(4 << 20, &data[..512], 0)), code::ENOSPC);
        assert_eq!(said(c.write(u64::MAX - 100, &data[..512], 0)), code::ENOSPC);
        assert_eq!(said(c.read(u64::MAX - 100, &mut b[..512])), code::EINVAL);
        assert_eq!(said(c.order(super::proto::cmd::ZEROES, u64::MAX - 511, 512, 0)), code::ENOSPC);
        // And it goes on.
        c.read(0, &mut b).unwrap();
        c.leave();
        s.stop();
    }
}

#[test]
fn an_error_of_the_disk_does_not_close_the_connection() {
    for mode in MODES {
        let disk = Disk::new(8 << 20);
        // Where there are only zeros nothing is read.
        crate::node::Node::write(&*disk, 0, &vec![1; 8 << 20]).unwrap();
        disk.bad.store(5 << 20, std::sync::atomic::Ordering::SeqCst);
        let s = server(Limits::default(), &disk);
        let c = client(&s, mode);
        let mut b = vec![0; 8 << 20];
        std::thread::scope(|t| {
            let other = t.spawn(|| (0..50).for_each(|_| c.read(0, &mut [0; 65536]).unwrap()));
            assert_eq!(said(c.read(0, &mut b)), code::EIO);
            other.join().unwrap();
        });
        disk.fail(Op::Status, 1);
        if mode > Mode::Simple {
            assert!(matches!(c.status(0, 4096), Err(Fault::Said(_))));
        }
        disk.fail(Op::Write, 1);
        assert_eq!(said(c.write(0, &[1; 512], 0)), code::EIO);
        c.write(0, &[1; 512], 0).unwrap();
        s.stop();
    }
}

#[test]
fn a_flush_that_failed_is_not_forgotten() {
    let disk = Disk::new(1 << 20);
    let s = server(Limits::default(), &disk);
    let (a, b) = (client(&s, Mode::Extended), client(&s, Mode::Extended));
    a.write(0, &[1; 4096], 0).unwrap();
    disk.fail(Op::Flush, 1);
    let flush = |c: &Client| c.order(super::proto::cmd::FLUSH, 0, 0, 0);
    assert_eq!(said(flush(&b)), code::EIO);
    assert_eq!(said(flush(&a)), code::EIO);
    s.stop();
}

#[test]
fn many_threads_in_many_connections() {
    let disk = Disk::new(16 << 20);
    let s = server(Limits { memory: 1 << 20, ..Limits::default() }, &disk);
    let all: Vec<_> = (0..4).map(|_| client(&s, Mode::Extended)).collect();
    std::thread::scope(|t| {
        for n in 0..32u64 {
            let c = &all[n as usize % 4];
            t.spawn(move || {
                let mut b = vec![0; 65536];
                for i in 0..20u64 {
                    let at = (n * 8 + i % 8) * 65536 % (16 << 20);
                    let value = (n * 7 + i) as u8 | 1;
                    c.write(at, &[value; 65536], 0).unwrap();
                    c.read(at, &mut b).unwrap();
                    assert!(b.iter().all(|b| *b == value));
                }
                c.order(super::proto::cmd::FLUSH, 0, 0, 0).unwrap();
            });
        }
    });
    assert_eq!(disk.unflushed(), 0);
    s.stop();
}

/// Whoever reads the answers sends requests of others too. If the socket takes none of them it goes on reading, or both sides would wait for ever.
#[test]
fn a_full_socket_stops_nobody() {
    let disk = Disk::new(16 << 20);
    for mode in MODES {
        let s = server(Limits::default(), &disk);
        let (ours, theirs) = pair().unwrap();
        for socket in [&ours, &theirs] {
            let least: libc::c_int = 1;
            let (fd, len) = (std::os::fd::AsRawFd::as_raw_fd(socket), size_of_val(&least) as u32);
            // SAFETY: an integer that lives until the call ends, with its size.
            let set = unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDBUF, (&raw const least).cast(), len) };
            assert_eq!(set, 0);
        }
        s.attend(theirs);
        let c = Client::new(ours, &Wish { export: "n", most: mode, time: Some(Duration::from_secs(20)), ..Wish::default() }).unwrap();
        std::thread::scope(|t| {
            for n in 0..48u64 {
                let c = &c;
                t.spawn(move || {
                    let len = if n % 6 == 0 { 256 << 10 } else { 4096 };
                    let mut b = vec![0; len];
                    for i in 0..60 {
                        let value = (n * 5 + i) as u8 | 1;
                        c.write(n * (256 << 10), &vec![value; len], 0).unwrap();
                        c.read(n * (256 << 10), &mut b).unwrap();
                        assert!(b.iter().all(|b| *b == value));
                    }
                });
            }
        });
        s.stop();
    }
}

#[test]
fn who_says_nothing_does_not_take_the_place_of_another() {
    let disk = Disk::new(1 << 20);
    let s = server(Limits { clients: 1, ..Limits::default() }, &disk);
    let _quiet = enter(&s);
    client(&s, Mode::Extended).read(0, &mut [0; 512]).unwrap();
    s.stop();
}

#[test]
fn names_and_lists() {
    let disk = Disk::new(1 << 20);
    let s = server(Limits::default(), &disk);
    let (all, mode) = list(enter(&s), None).unwrap();
    assert_eq!((all.len(), mode), (1, Mode::Extended));
    assert_eq!((all[0].name.as_str(), all[0].description.as_str(), all[0].size), ("n", "a disk", Some(1 << 20)));
    assert_eq!(all[0].contexts, ["base:allocation"]);
    let e = Client::new(enter(&s), &Wish { export: "other", ..Wish::default() }).err().unwrap();
    assert_eq!(e.to_string(), "Requested export not available");
    s.stop();
}

/// A server for each connection: what it says of itself, and how it takes the third part of what a client writes.
fn several(name: &str, connections: &str, servers: Vec<Arc<Server>>) -> std::result::Result<(Remote, std::thread::JoinHandle<Vec<Socket>>), crate::Error> {
    let path = std::env::temp_dir().join(format!("oxhive-nbd-{}-{name}", std::process::id()));
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let running = std::thread::spawn(move || {
        let mut kept = Vec::new();
        for s in servers {
            let (one, _) = listener.accept().unwrap();
            kept.push(Socket::unix(one.try_clone().unwrap()));
            s.attend(Socket::unix(one));
        }
        kept
    });
    let mut o = Flat::new();
    o.set("connections", connections);
    let access = Access { write: true, ..Access::default() };
    let r = Remote::from_options(Some(&format!("nbd:unix:{}:exportname=n", path.display())), &mut o, access);
    std::fs::remove_file(&path).unwrap();
    r.map(|r| (r, running))
}

#[test]
fn several_connections_are_one_disk() {
    let disk = Disk::new(16 << 20);
    let s = server(Limits::default(), &disk);
    let (r, kept) = several("four", "4", vec![s.clone(); 4]).unwrap();
    let kept = kept.join().unwrap();
    // The writes are slow, so they go by all of them, and a flush by any is good for what was answered in the others.
    disk.delay(Op::Write, Duration::from_millis(5));
    std::thread::scope(|t| {
        for n in 0..8u64 {
            let r = &r;
            t.spawn(move || {
                for i in 0..4 {
                    r.write((n * 4 + i) * (512 << 10), &vec![n as u8 + 1; 512 << 10]).unwrap();
                }
            });
        }
    });
    r.sync().unwrap();
    assert_eq!(disk.unflushed(), 0);
    // One falls with requests on their way: each of them is an error or is done, and the rest go on.
    disk.delay(Op::Write, Duration::from_millis(50));
    let done: Vec<bool> = std::thread::scope(|t| {
        let all: Vec<_> = (0..8u64).map(|n| (n, &r)).map(|(n, r)| t.spawn(move || r.write(n << 20, &vec![99; 1 << 20]).is_ok())).collect();
        std::thread::sleep(Duration::from_millis(20));
        kept[2].hang();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(done.iter().any(|d| *d));
    r.sync().unwrap();
    let mut back = vec![0; 1 << 20];
    for (n, done) in done.iter().enumerate() {
        r.read((n as u64) << 20, &mut back).unwrap();
        assert!(!done || back.iter().all(|b| *b == 99), "a write that was lost was taken as done");
    }
    drop(r);
    s.stop();
}

#[test]
fn a_flush_does_not_wait_for_a_connection_that_has_answered_nothing() {
    let disk = Disk::new(4 << 20);
    let s = server(Limits::default(), &disk);
    let (r, kept) = several("late", "2", vec![s.clone(); 2]).unwrap();
    kept.join().unwrap();
    r.write(0, &[1; 4096]).unwrap();
    disk.delay(Op::Write, Duration::from_millis(400));
    std::thread::scope(|t| {
        let late = t.spawn(|| r.write(1 << 20, &[2; 4096]).unwrap());
        std::thread::sleep(Duration::from_millis(100));
        r.sync().unwrap();
        assert!(!late.is_finished());
        late.join().unwrap();
        // That one was not answered before the flush, so it still needs its own.
        assert_ne!(disk.unflushed(), 0);
    });
    r.sync().unwrap();
    assert_eq!(disk.unflushed(), 0);
    drop(r);
    s.stop();
}

#[test]
fn another_disk_in_another_connection_is_an_error() {
    let all = [4 << 20, 8 << 20].map(|len| server(Limits::default(), &Disk::new(len)));
    let e = several("other", "2", all.to_vec()).err().unwrap();
    assert_eq!(e.to_string(), "The server gives another disk in another connection");
    for (n, why) in [("0", "between"), ("17", "between")] {
        assert!(several(&format!("n{n}"), n, Vec::new()).err().unwrap().to_string().contains(why));
    }
    // A server that takes one alone does not promise anything of others.
    let alone = server(Limits { clients: 1, ..Limits::default() }, &Disk::new(4 << 20));
    let (r, kept) = several("alone", "4", vec![alone.clone()]).unwrap();
    kept.join().unwrap();
    r.write(0, &[1; 512]).unwrap();
    drop(r);
    alone.stop();
    all.iter().for_each(|s| s.stop());
}

/// The same as a tool does: by its name, over a socket with a name.
#[test]
fn a_disk_by_its_name() {
    let dir = std::env::temp_dir().join(format!("oxhive-nbd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s");
    let listener = [Listener::Unix(std::os::unix::net::UnixListener::bind(&path).unwrap())];
    let disk = Disk::new(4 << 20);
    let s = server(Limits::default(), &disk);
    let running = std::thread::spawn({
        let s = s.clone();
        move || s.run(&listener, None, true).unwrap()
    });
    let name = format!("nbd+unix:///n?socket={}", path.display());
    let access = Access { write: true, ..Access::default() };
    let r = Remote::from_options(Some(&name), &mut Flat::new(), access).unwrap();
    assert_eq!((r.len().unwrap(), Bytes::name(&r)), (4 << 20, name.as_str()));
    // Not whole blocks, and beyond the end.
    r.write(1000, &[7; 3000]).unwrap();
    let mut b = [9; 8000];
    r.read(500, &mut b).unwrap();
    assert!(b[..500].iter().all(|b| *b == 0) && b[500..3500].iter().all(|b| *b == 7) && b[3500..].iter().all(|b| *b == 0));
    r.read((4 << 20) - 4000, &mut b).unwrap();
    assert!(b.iter().all(|b| *b == 0));
    assert_eq!(r.stretch(1 << 20, 1 << 20).unwrap(), (Stretch::Hole, 1 << 20));
    r.zero(0, 1 << 20, Zeros { unmap: true, fast: false }).unwrap();
    assert_eq!(r.stretch(0, 4 << 20).unwrap(), (Stretch::Hole, 4 << 20));
    assert_eq!(r.set_len(1).unwrap_err().to_string(), "Cannot resize NBD nodes");
    assert_eq!(r.write(u64::MAX - 3, &[0; 512]).unwrap_err().code, code::ENOSPC);
    r.sync().unwrap();
    assert_eq!(disk.unflushed(), 0);
    drop(r);
    assert_eq!(running.join().unwrap(), End::Alone);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(Address::Unix(path).connect().is_err());
}

/// A computer with a server, that can go and come back.
struct Place {
    path: std::path::PathBuf,
    now: Arc<Mutex<Option<Arc<Server>>>>,
    over: Arc<AtomicBool>,
    door: Option<std::thread::JoinHandle<()>>,
}

impl Place {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("oxhive-nbd-{}-{name}", std::process::id()));
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (now, over) = (Arc::new(Mutex::new(None::<Arc<Server>>)), Arc::new(AtomicBool::new(false)));
        let door = std::thread::spawn({
            let (now, over) = (now.clone(), over.clone());
            move || {
                while let Ok((one, _)) = listener.accept()
                    && !over.load(SeqCst)
                {
                    if let Some(s) = &*now.lock().unwrap() {
                        s.attend(Socket::unix(one));
                    }
                }
            }
        });
        Self { path, now, over, door: Some(door) }
    }

    fn begin(&self, disk: &Arc<Disk>) {
        *self.now.lock().unwrap() = Some(server(Limits::default(), disk));
    }

    /// Every connection is cut. What was being done ends, and nobody hears of it.
    fn end(&self) {
        let s = self.now.lock().unwrap().take();
        s.unwrap().stop();
    }

    fn enter(&self, write: bool, options: &[(&str, &str)]) -> Remote {
        let mut o = Flat::new();
        options.iter().for_each(|(k, v)| o.set(k, *v));
        Remote::from_options(Some(&format!("nbd:unix:{}:exportname=n", self.path.display())), &mut o, Access { write, ..Access::default() }).unwrap()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.over.store(true, SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&self.path);
        let _ = self.door.take().unwrap().join();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn what_was_answered_is_there_though_the_server_loses_it() {
    const PART: u64 = 1 << 20;
    for connections in ["1", "4"] {
        let disk = Disk::that_falls(8 * PART);
        let place = Place::new(&format!("falls{connections}"));
        place.begin(&disk);
        let r = place.enter(true, &[("reconnect-delay", "60"), ("connections", connections)]);
        let over = AtomicBool::new(false);
        let should: Vec<Vec<u8>> = std::thread::scope(|t| {
            // Each one writes over what it wrote, in its own part, and remembers what has to be there.
            let all: Vec<_> = (0..8u64)
                .map(|n| {
                    let (r, over) = (&r, &over);
                    t.spawn(move || {
                        let (mut there, mut x) = (vec![0; PART as usize], n * 77 + 1);
                        while !over.load(SeqCst) {
                            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                            let (at, len) = ((x >> 40) % 200 * 512, ((x >> 20) % 16 + 1) * 512);
                            let part = &mut there[at as usize..][..len as usize];
                            if x >> 60 == 0 {
                                part.fill(0);
                                r.zero(n * PART + at, len, Zeros { unmap: x >> 59 & 1 == 0, fast: false }).unwrap();
                            } else {
                                part.fill((x >> 32) as u8);
                                r.write(n * PART + at, part).unwrap();
                            }
                            if x >> 54 == n {
                                r.sync().unwrap();
                            }
                        }
                        there
                    })
                })
                .collect();
            for falls in [true, false, true] {
                std::thread::sleep(Duration::from_millis(300));
                place.end();
                if falls {
                    disk.fall();
                }
                place.begin(&disk);
            }
            std::thread::sleep(Duration::from_millis(1500));
            over.store(true, SeqCst);
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        // The last time there is nobody writing, and nothing says that the connection went.
        place.end();
        disk.fall();
        place.begin(&disk);
        r.sync().unwrap();
        assert_eq!(r.kept(), 0);
        place.end();
        disk.fall();
        let mut b = vec![0; PART as usize];
        for (n, should) in should.iter().enumerate() {
            crate::node::Node::read(&*disk, n as u64 * PART, &mut b).unwrap();
            assert!(b == *should, "{connections} connections, part {n}");
        }
    }
}

#[test]
fn a_cut_while_all_is_written_again_begins_from_the_first() {
    let disk = Disk::that_falls(4 << 20);
    let place = Place::new("again");
    place.begin(&disk);
    let r = place.enter(true, &[("reconnect-delay", "60")]);
    for n in 0..100u64 {
        // Twice in the same place: the second is what has to be there.
        r.write(n / 2 * 4096, &[n as u8 + 1; 4096]).unwrap();
    }
    place.end();
    disk.fall();
    disk.delay(Op::Write, Duration::from_millis(100));
    let before = disk.count(Op::Write);
    place.begin(&disk);
    std::thread::scope(|t| {
        let last = t.spawn(|| r.sync());
        while disk.count(Op::Write) < before + 20 {
            std::thread::sleep(Duration::from_millis(5));
        }
        place.end();
        disk.fall();
        disk.delay(Op::Write, Duration::ZERO);
        place.begin(&disk);
        last.join().unwrap().unwrap();
    });
    place.end();
    disk.fall();
    let mut b = [0; 4096];
    for n in 0..50u64 {
        crate::node::Node::read(&*disk, n * 4096, &mut b).unwrap();
        assert!(b.iter().all(|b| *b == n as u8 * 2 + 2), "{n}");
    }
}

#[test]
fn what_cannot_be_written_again_is_told_for_ever() {
    let mut b = [0; 512];
    // Without time to come back nothing is kept: whoever comes next to the new connection still has to know.
    for (name, delay, fails) in [("told0", "0", 0), ("told1", "60", 1)] {
        let disk = Disk::that_falls(1 << 20);
        let place = Place::new(name);
        place.begin(&disk);
        let r = place.enter(true, &[("reconnect-delay", delay)]);
        r.write(0, &[1; 512]).unwrap();
        place.end();
        disk.fall();
        disk.fail(Op::Write, fails);
        place.begin(&disk);
        // It may be the first to see that the connection is gone.
        if r.read(0, &mut b).is_err() {
            r.read(0, &mut b).unwrap();
        }
        let e = r.sync().unwrap_err();
        assert_eq!(e.code, code::EIO);
        assert!(e.to_string().contains("could not be written again"), "{e}");
        r.write(0, &[2; 512]).unwrap();
        // Whoever missed the first one would believe this one.
        assert!(r.sync().is_err() && r.let_go(Leave::Go).is_err());
        // Who opens it again begins anew.
        let r = place.enter(true, &[("reconnect-delay", delay)]);
        r.write(0, &[2; 512]).unwrap();
        r.sync().unwrap();
        // All was flushed, so there is nothing to say.
        place.end();
        place.begin(&disk);
        if r.read(0, &mut b).is_err() {
            r.read(0, &mut b).unwrap();
        }
        r.sync().unwrap();
        assert_eq!(b, [2; 512]);
    }
}

#[test]
fn another_disk_that_comes_back_is_not_written() {
    let place = Place::new("another");
    place.begin(&Disk::new(1 << 20));
    let r = place.enter(true, &[("reconnect-delay", "2")]);
    r.write(0, &[1; 512]).unwrap();
    place.end();
    let other = Disk::new(2 << 20);
    place.begin(&other);
    let e = r.sync().unwrap_err();
    assert_eq!((e.code, e.to_string().as_str()), (code::EIO, "The server came back with another disk"));
    assert_eq!(other.count(Op::Write), 0);
}

#[test]
fn what_is_kept_has_a_limit_and_is_only_kept_if_it_may_be_needed() {
    let disk = Disk::new(64 << 20);
    let place = Place::new("limit");
    place.begin(&disk);
    let all = |r: &Remote| {
        std::thread::scope(|t| {
            for n in 0..8u64 {
                t.spawn(move || {
                    for i in 0..8 {
                        r.write((n * 8 + i) << 20, &[1; 1 << 20]).unwrap();
                        assert!(r.kept() <= super::kept::MOST);
                    }
                });
            }
        });
        r.write(0, &[1; 512]).unwrap();
    };
    let r = place.enter(true, &[("reconnect-delay", "5")]);
    all(&r);
    assert!(disk.count(Op::Flush) >= 1 && r.kept() > 0);
    r.sync().unwrap();
    assert_eq!(r.kept(), 0);
    // The server says for ever that its flush failed. One that begins anew does not know it, so what is said then is said by this side.
    let again = || {
        place.end();
        place.begin(&disk);
    };
    // A flush that fails to make room is told to whoever asks for one.
    disk.fail(Op::Flush, 1);
    all(&r);
    assert!(r.sync().is_err());
    again();
    for _ in 0..2 {
        let e = r.sync().unwrap_err().to_string();
        assert!(e.contains("could not be written again"), "{e}");
    }
    // And so is one that somebody asks for, with something to cover. With nothing, there is nothing lost.
    let r = place.enter(true, &[("reconnect-delay", "5")]);
    disk.fail(Op::Flush, 1);
    assert!(r.sync().is_err());
    again();
    r.sync().unwrap();
    r.write(0, &[1; 512]).unwrap();
    disk.fail(Op::Flush, 1);
    assert!(r.sync().is_err());
    again();
    assert!(r.sync().is_err() && r.sync().is_err());
    for options in [&[("reconnect-delay", "5"), ("safe-answers", "on")][..], &[]] {
        let (r, before) = (place.enter(true, options), disk.count(Op::Flush));
        all(&r);
        assert_eq!((r.kept(), disk.count(Op::Flush)), (0, before));
        r.sync().unwrap();
        assert_eq!(disk.count(Op::Flush), before + 1);
    }
}

#[test]
fn room_is_made_while_the_others_write_and_only_of_what_the_flush_covers() {
    const MB: usize = 1 << 20;
    for during in [false, true] {
        let disk = Disk::that_falls(64 << 20);
        let place = Place::new("early");
        place.begin(&disk);
        let r = place.enter(true, &[("reconnect-delay", "60")]);
        disk.delay(Op::Flush, Duration::from_millis(500));
        std::thread::scope(|t| {
            // The last of these is the one that passes the half.
            t.spawn(|| (0..8).for_each(|i| r.write(i << 20, &[1; MB]).unwrap()));
            while disk.count(Op::Flush) == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            r.write(8 << 20, &[2; MB]).unwrap();
            assert!(r.kept() > 9 * MB, "it had to wait for the flush");
            if during {
                place.end();
            }
        });
        if during {
            assert!(r.kept() > 9 * MB, "nobody was told that the flush ended");
        } else {
            // Its flush has ended, and it was asked for before this one was answered.
            assert!((MB..2 * MB).contains(&r.kept()), "{}", r.kept());
            place.end();
        }
        assert_eq!(disk.count(Op::Flush), 1);
        disk.fall();
        disk.delay(Op::Flush, Duration::ZERO);
        place.begin(&disk);
        r.sync().unwrap();
        disk.fall();
        let mut b = vec![0; 9 * MB];
        r.read(0, &mut b).unwrap();
        assert!(b[..8 * MB].iter().all(|b| *b == 1) && b[8 * MB..].iter().all(|b| *b == 2), "{during}");
        // One that somebody asks for makes room too, and none is asked for twice.
        let before = disk.count(Op::Flush);
        for i in 0..4 {
            (0..7).for_each(|n| r.write(n << 20, &[i; MB]).unwrap());
            r.sync().unwrap();
        }
        assert_eq!(disk.count(Op::Flush), before + 4);
    }
}

#[test]
fn a_disk_is_let_go_of_only_when_all_of_it_is_there() {
    let disk = Disk::that_falls(1 << 20);
    let place = Place::new("gone");
    place.begin(&disk);
    let r = place.enter(true, &[("reconnect-delay", "60")]);
    let fall = |fails| {
        place.end();
        disk.fall();
        disk.fail(Op::Write, fails);
        place.begin(&disk);
    };
    let mut b = [0; 512];
    r.write(0, &[1; 512]).unwrap();
    fall(1);
    // What was answered could not be written again, so it is still of this one.
    assert_eq!(r.let_go(Leave::Go).unwrap_err().code, code::EIO);
    let r = place.enter(true, &[("reconnect-delay", "60")]);
    r.write(0, &[2; 512]).unwrap();
    fall(0);
    r.let_go(Leave::Go).unwrap();
    disk.fall();
    crate::node::Node::read(&*disk, 0, &mut b).unwrap();
    assert_eq!(b, [2; 512]);
    // Another one has it: this one does not come back, and writes nothing.
    let (writes, came) = (disk.count(Op::Write), place.now.lock().unwrap().as_ref().unwrap().clients());
    assert!(r.write(0, &[3; 512]).is_err() && r.sync().is_err() && r.read(0, &mut b).is_err());
    // Also what would ask nothing of the server.
    assert!(r.write(0, &[]).is_err() && r.read(0, &mut []).is_err() && r.read(9 << 20, &mut b).is_err() && r.status(0, 512).is_err() && r.len().is_err());
    assert!(r.status(9 << 20, 1).is_err() && r.discard(1, 1).is_err() && r.set_len(1 << 20).is_err() && r.reserve(0, 1, true).is_err());
    assert_eq!(disk.count(Op::Write), writes);
    assert!(place.now.lock().unwrap().as_ref().unwrap().clients() <= came);
}

#[test]
fn who_was_in_the_middle_ends_before_it_is_let_go_of() {
    let disk = Disk::that_falls(8 << 20);
    let s = server(Limits::default(), &disk);
    let (r, kept) = several("middle", "4", vec![s.clone(); 4]).unwrap();
    kept.join().unwrap();
    disk.delay(Op::Write, Duration::from_millis(3));
    let done: Vec<u64> = std::thread::scope(|t| {
        let all: Vec<_> = (0..8u64)
            .map(|n| {
                let r = &r;
                t.spawn(move || (0..256).take_while(|i| r.write((n << 20) + i * 4096, &[n as u8 + 1; 4096]).is_ok()).count() as u64)
            })
            .collect();
        std::thread::sleep(Duration::from_millis(60));
        r.let_go(Leave::Go).unwrap();
        let writes = disk.count(Op::Write);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(disk.count(Op::Write), writes);
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    // What was said to be done is there though the current goes.
    disk.fall();
    let mut b = [0; 4096];
    for (n, done) in done.into_iter().enumerate() {
        assert!(done < 256);
        for i in 0..done {
            crate::node::Node::read(&*disk, ((n as u64) << 20) + i * 4096, &mut b).unwrap();
            assert!(b.iter().all(|b| *b == n as u8 + 1), "{n} {i}");
        }
    }
    s.stop();
}
