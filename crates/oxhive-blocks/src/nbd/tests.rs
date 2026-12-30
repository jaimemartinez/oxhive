// Own
//! Our client against our server, and the faults that are not to come back.

use super::client::{Client, Fault, Wish, list};
use super::export::{Export, Setup};
use super::proto::{Mode, STATE_HOLE, STATE_ZERO};
use super::server::{End, Limits, Listener, Server};
use super::stream::{Address, Socket, pair};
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
