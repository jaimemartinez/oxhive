// Own
//! What comes from the other side is written by somebody who wants to do harm. Each round is the same every time: the numbers come from a seed.

use super::client::{Client, Wish};
use super::export::{Dirty, Export, Setup};
use super::proto::*;
use super::server::{Limits, Server};
use super::stream::{Input, Socket, Stream, pair};
use super::testing::{Disk, Op};
use crate::{Error, Result};
use std::io::IoSlice;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// xorshift: enough to go everywhere.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// The numbers where things break, more than the others.
    fn number(&mut self) -> u64 {
        const EDGES: [u64; 12] = [0, 1, 511, 512, 4096, 1 << 20, 32 << 20, (32 << 20) + 1, u32::MAX as u64, i64::MAX as u64, u64::MAX - 511, u64::MAX];
        match self.below(4) {
            0 => self.next(),
            1 => self.below(8 << 20),
            _ => EDGES[self.below(12) as usize],
        }
    }
    fn bytes(&mut self, most: u64) -> Vec<u8> {
        (0..self.below(most)).map(|_| self.next() as u8).collect()
    }
}

struct Broken;

impl Dirty for Broken {
    fn stretch(&self, _at: u64, _len: u64) -> Result<(bool, u64)> {
        Err(Error::code(crate::error::code::EIO))
    }
}

const SIZE: u64 = 4 << 20;

fn server(limits: Limits, disk: &Arc<Disk>) -> Arc<Server> {
    let s = Server::new(limits, None, |_| ()).unwrap();
    s.add(Export::new(Setup { depth: true, bitmaps: vec![("b".into(), Arc::new(Broken))], ..Setup::new("n", disk.clone()) }).unwrap()).unwrap();
    s
}

struct Raw {
    socket: Socket,
    input: Input,
}

impl Raw {
    fn new(s: &Arc<Server>) -> Self {
        let (socket, theirs) = pair().unwrap();
        s.attend(theirs);
        // Longer than anything here takes: whoever waits for ever fails.
        socket.limit(Some(Duration::from_secs(60))).unwrap();
        Self { socket, input: Input::default() }
    }
    /// False: the other side has cut it.
    fn send(&self, b: &[u8]) -> bool {
        self.socket.send(&mut [IoSlice::new(b)]).is_ok()
    }
    fn get(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        self.input.fill(&self.socket, &mut b, &mut || ()).unwrap();
        b
    }
    fn closed(&mut self) -> bool {
        // Whatever it still had to say.
        for _ in 0..1000 {
            match self.input.next(&self.socket, 1) {
                Ok(Some(_)) => {}
                Ok(None) => return true,
                Err(e) => return e.kind() != std::io::ErrorKind::TimedOut,
            }
        }
        false
    }
    fn greet(&mut self) {
        self.get(18);
        self.send(&(FIXED | NO_ZEROES).to_be_bytes());
    }
    fn option(&mut self, option: u32, data: &[u8]) -> Vec<(u32, Vec<u8>)> {
        self.send(&message(option, data.len() as u32, data));
        let mut all = Vec::new();
        loop {
            let h = self.get(20);
            assert_eq!((u64_at(&h, 0), u32_at(&h, 8)), (OPTION_REPLY, option));
            let kind = u32_at(&h, 12);
            let data = self.get(u32_at(&h, 16) as usize);
            all.push((kind, data));
            if kind == rep::ACK || kind & rep::ERROR != 0 {
                return all;
            }
        }
    }
    /// Agrees on extended headers and all the contexts, and enters.
    fn enter(s: &Arc<Server>) -> Self {
        let mut r = Self::new(s);
        r.greet();
        assert_eq!(r.option(opt::EXTENDED, &[])[0].0, rep::ACK);
        let mut ask = named("n");
        ask.extend(3u32.to_be_bytes());
        for c in [ALLOCATION, DEPTH, "qemu:dirty-bitmap:b"] {
            ask.extend(named(c));
        }
        assert_eq!(r.option(opt::SET_CONTEXTS, &ask).len(), 4);
        let go = [named("n"), vec![0, 0]].concat();
        assert_eq!(r.option(opt::GO, &go).last().unwrap().0, rep::ACK);
        r
    }
    fn ask(&self, kind: u16, flags: u16, cookie: u64, at: u64, len: u64) -> bool {
        let (b, n) = Request { flags, kind, cookie, at, len }.write(Mode::Extended);
        self.send(&b[..n])
    }
    /// Flags, kind, cookie and data of a part.
    fn part(&mut self) -> (u16, u16, u64, Vec<u8>) {
        let h = self.get(32);
        assert_eq!(u32_at(&h, 0), LONG_PART);
        let data = self.get(u64_at(&h, 24) as usize);
        (u16_at(&h, 4), u16_at(&h, 6), u64_at(&h, 8), data)
    }
}

fn named(t: &str) -> Vec<u8> {
    [&(t.len() as u32).to_be_bytes()[..], t.as_bytes()].concat()
}

fn message(option: u32, len: u32, data: &[u8]) -> Vec<u8> {
    [&OPTION.to_be_bytes()[..], &option.to_be_bytes(), &len.to_be_bytes(), data].concat()
}

/// Somebody else is still served.
fn lives(s: &Arc<Server>) {
    let mut r = Raw::enter(s);
    r.ask(cmd::READ, 0, 7, 0, 512);
    assert_eq!(r.part().2, 7);
}

#[test]
fn any_negotiation() {
    let s = server(Limits { greeting: Some(Duration::from_secs(5)), ..Limits::default() }, &Disk::new(SIZE));
    let mut d = Dice(0x9e37_79b9_7f4a_7c15);
    for _ in 0..3000 {
        let r = Raw::new(&s);
        let mut b = if d.below(8) == 0 { d.bytes(4) } else { (FIXED | NO_ZEROES).to_be_bytes().to_vec() };
        for _ in 0..d.below(6) {
            let mut data = match d.below(5) {
                0 => d.bytes(100),
                1 => named(["", "n", "other"][d.below(3) as usize]),
                2 => [named("n"), vec![0, d.below(3) as u8], d.bytes(8)].concat(),
                3 => [named("n"), (d.below(4) as u32).to_be_bytes().to_vec(), named([ALLOCATION, "qemu:", "base:", "x:y", ""][d.below(5) as usize])].concat(),
                _ => Vec::new(),
            };
            if !data.is_empty() && d.below(3) == 0 {
                let i = d.below(data.len() as u64) as usize;
                data[i] = d.next() as u8;
            }
            let len = if d.below(6) == 0 { d.number() as u32 } else { data.len() as u32 };
            b.extend(message(d.below(14) as u32, len, &data));
        }
        r.send(&b);
        r.socket.hang();
    }
    lives(&s);
    s.stop();
}

#[test]
fn any_request() {
    let disk = Disk::new(SIZE);
    let s = server(Limits { memory: 64 << 20, ..Limits::default() }, &disk);
    let mut d = Dice(0xdead_beef_0bad_cafe);
    for _ in 0..300 {
        let r = Raw::enter(&s);
        for cookie in 0..d.below(40) {
            let flags = if d.below(3) == 0 { d.next() as u16 } else { d.below(64) as u16 };
            let (kind, at, len) = (d.below(10) as u16, d.number(), d.number());
            let data = kind == cmd::WRITE || flags & flag::PAYLOAD != 0;
            if !r.ask(kind, flags, cookie, at, len) || (data && !r.send(&d.bytes(len.clamp(1, 70_000)))) {
                break;
            }
        }
        // Without having read any answer.
        r.socket.hang();
    }
    assert_eq!(crate::node::Node::len(&*disk), SIZE);
    lives(&s);
    s.stop();
}

#[test]
fn any_server() {
    let mut d = Dice(0x1234_5678_9abc_def1);
    for round in 0..1500u64 {
        let (ours, theirs) = pair().unwrap();
        let mut b = [GREETING.to_be_bytes(), OPTION.to_be_bytes()].concat();
        b.extend(((FIXED | NO_ZEROES) as u16).to_be_bytes());
        let mut reply = |option: u32, kind: u32, data: &[u8], d: &mut Dice| {
            let len = if d.below(20) == 0 { d.number() as u32 } else { data.len() as u32 };
            b.extend(OPTION_REPLY.to_be_bytes());
            for n in [option, kind, len] {
                b.extend(n.to_be_bytes());
            }
            b.extend(data);
        };
        reply(opt::EXTENDED, rep::ACK, &[], &mut d);
        reply(opt::SET_CONTEXTS, rep::CONTEXT, &[&5u32.to_be_bytes()[..], ALLOCATION.as_bytes()].concat(), &mut d);
        reply(opt::SET_CONTEXTS, rep::ACK, &[], &mut d);
        let size = if d.below(4) == 0 { d.number() } else { SIZE };
        reply(opt::GO, rep::INFO, &[&[0, 0][..], &size.to_be_bytes(), &0x5ffu16.to_be_bytes()].concat(), &mut d);
        if d.below(2) == 0 {
            let sizes: Vec<u8> = [1u32, 4096, 1 << 20].iter().flat_map(|n| if d.below(4) == 0 { d.number() as u32 } else { *n }.to_be_bytes()).collect();
            reply(opt::GO, rep::INFO, &[&[0, 3][..], &sizes].concat(), &mut d);
        }
        reply(opt::GO, rep::ACK, &[], &mut d);
        for _ in 0..d.below(5) {
            // The first request has this one.
            let cookie = if d.below(5) == 0 { d.next() } else { 1 << 8 };
            let data = match d.below(4) {
                0 => d.bytes(60),
                1 => [d.below(9000).to_be_bytes().to_vec(), d.bytes(600)].concat(),
                2 => [d.below(9000).to_be_bytes().to_vec(), (d.number() as u32).to_be_bytes().to_vec()].concat(),
                _ => [5u32.to_be_bytes().to_vec(), 1u32.to_be_bytes().to_vec(), d.number().to_be_bytes().to_vec(), d.below(4).to_be_bytes().to_vec()].concat(),
            };
            let kind = [part::NONE, part::DATA, part::HOLE, part::LONG_STATUS, part::ERROR, part::ERROR_AT, d.next() as u16][d.below(7) as usize];
            let len = if d.below(10) == 0 { d.number() } else { data.len() as u64 };
            b.extend(LONG_PART.to_be_bytes());
            b.extend((d.below(2) as u16).to_be_bytes());
            b.extend(kind.to_be_bytes());
            for n in [cookie, 0, len] {
                b.extend(n.to_be_bytes());
            }
            b.extend(data);
        }
        theirs.send(&mut [IoSlice::new(&b)]).unwrap();
        // It says no more, and what it has said can still be read.
        // SAFETY: a descriptor that is open.
        unsafe { libc::shutdown(std::os::fd::AsRawFd::as_raw_fd(&theirs), libc::SHUT_WR) };
        if let Ok(c) = Client::new(ours, &Wish { export: "n", time: Some(Duration::from_secs(20)), ..Wish::default() }) {
            let mut into = vec![0; 8192];
            // Any answer is good, if there is one.
            let _ = if round % 2 == 0 { c.read(0, &mut into).err() } else { c.status(0, 8192).err() };
            let _ = c.read(4096, &mut into[..512]);
        }
    }
}

#[test]
fn nothing_comes_after_the_last_part() {
    let disk = Disk::new(SIZE);
    let s = server(Limits::default(), &disk);
    let mut r = Raw::enter(&s);
    // The third context always fails. The first time the first one does too, and then the others must not come.
    disk.fail(Op::Status, 1);
    for cookie in [1, 2] {
        r.ask(cmd::STATUS, 0, cookie, 0, SIZE);
        loop {
            let (flags, kind, of, data) = r.part();
            assert_eq!(of, cookie);
            if flags & part::DONE != 0 {
                assert_eq!((kind & 1 << 15 != 0, u32_at(&data, 0)), (true, errno::EIO));
                break;
            }
        }
    }
    r.ask(cmd::FLUSH, 0, 3, 0, 0);
    assert_eq!(r.part(), (part::DONE, part::NONE, 3, vec![]));
    s.stop();
}

#[test]
fn what_is_refused_and_with_which_error() {
    let s = Server::new(Limits::default(), None, |_| ()).unwrap();
    s.add(Export::new(Setup { writable: false, ..Setup::new("n", Disk::new(SIZE)) }).unwrap()).unwrap();
    let mut r = Raw::new(&s);
    r.greet();
    let go = |name: &str| [named(name), vec![0, 0]].concat();
    assert_eq!(r.option(99, b"abc")[0].0, rep::UNSUP);
    assert_eq!(r.option(opt::EXTENDED, b"x")[0].0, rep::INVALID);
    assert_eq!(r.option(opt::GO, &go("no"))[0].0, rep::UNKNOWN);
    assert_eq!(r.option(opt::GO, &named("n"))[0].0, rep::INVALID);
    assert_eq!(r.option(opt::EXTENDED, &[])[0].0, rep::ACK);
    assert_eq!(r.option(opt::GO, &go("n")).last().unwrap().0, rep::ACK);
    let mut refused = |kind, flags, at, len: u64, data: &[u8]| {
        r.ask(kind, flags, 9, at, len);
        r.send(data);
        let (flags, kind, cookie, data) = r.part();
        assert_eq!((flags, kind & 1 << 15 != 0, cookie), (part::DONE, true, 9));
        (u32_at(&data, 0), String::from_utf8(data[6..6 + u16_at(&data, 4) as usize].to_vec()).unwrap())
    };
    let said = |code, text: &str| (code, text.to_string());
    assert_eq!(refused(cmd::WRITE, flag::PAYLOAD, 0, 512, &[0; 512]), said(errno::EPERM, "Export is read-only"));
    assert_eq!(refused(cmd::TRIM, 0, 0, 512, &[]), said(errno::EPERM, "Export is read-only"));
    assert_eq!(refused(cmd::READ, 0, SIZE, 1, &[]), said(errno::EINVAL, &format!("operation past EOF; From: {SIZE}, Len: 1, Size: {SIZE}")));
    assert_eq!(refused(cmd::READ, 0, 0, 33554433, &[]), said(errno::EINVAL, "len (33554433) is larger than max len (33554432)"));
    assert_eq!(refused(77, 0, 0, 0, &[]), said(errno::EINVAL, "invalid request type (77) received"));
    assert_eq!(refused(cmd::STATUS, 0, 0, 512, &[]), said(errno::EINVAL, "CMD_BLOCK_STATUS not negotiated"));
    // After a wrong number nobody knows where the next request begins.
    r.send(&[0xee; 64]);
    assert!(r.closed());
    s.stop();
}

/// Those who never read what they asked for do not keep the memory from the others.
#[test]
fn who_does_not_read_is_cut_when_others_need_the_memory() {
    let disk = Disk::new(64 << 20);
    crate::node::Node::write(&*disk, 0, &vec![1; 64 << 20]).unwrap();
    let s = server(Limits { memory: 64 << 20, patience: Duration::from_millis(300), ..Limits::default() }, &disk);
    let deaf: Vec<_> = (0..4)
        .map(|_| {
            let r = Raw::enter(&s);
            (0..17).for_each(|cookie| assert!(r.ask(cmd::READ, 0, cookie, 0, 32 << 20)));
            r
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let began = Instant::now();
    let mut r = Raw::enter(&s);
    r.ask(cmd::READ, flag::DF, 5, 0, 32 << 20);
    let (_, kind, cookie, data) = r.part();
    assert_eq!((kind, cookie, data.len()), (part::DATA, 5, (32 << 20) + 8));
    assert!(began.elapsed() < Duration::from_secs(20));
    drop(deaf);
    s.stop();
}

#[test]
fn requests_at_the_edges() {
    let s = server(Limits::default(), &Disk::new(SIZE));
    let mut r = Raw::enter(&s);
    let past = [(cmd::READ, u64::MAX, u64::MAX), (cmd::ZEROES, u64::MAX, 1), (cmd::TRIM, 1, u64::MAX), (cmd::STATUS, u64::MAX, u64::MAX)];
    let all = past.into_iter().chain([(cmd::STATUS, 0, 0), (cmd::CACHE, SIZE, 1)]);
    for (cookie, (kind, at, len)) in (0..).zip(all) {
        r.ask(kind, 0, cookie, at, len);
        let (flags, answer, of, _) = r.part();
        assert_eq!((flags, answer & 1 << 15 != 0, of), (part::DONE, true, cookie), "{kind} {at} {len}");
    }
    // To write past the end is that there is no room, and nothing of it is written.
    r.ask(cmd::WRITE, flag::PAYLOAD, 50, SIZE - 512, 1024);
    r.send(&[1; 1024]);
    let (_, _, of, data) = r.part();
    assert_eq!((of, u32_at(&data, 0)), (50, errno::ENOSPC));
    r.ask(cmd::READ, flag::DF, 51, SIZE - 512, 512);
    let (_, _, of, data) = r.part();
    assert!(of == 51 && data[8..].iter().all(|b| *b == 0));
    s.stop();
}
