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
use crate::file::Access;
use crate::options::Flat;
use std::sync::Arc;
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

/// The same as a tool does: by its name, over a socket with a name.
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
