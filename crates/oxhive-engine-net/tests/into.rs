// Own
//! Packets straight into the buffers of a guest: where each one goes, those that do not fit, and that nothing more is written once somebody has said so.
//!
//! **The `unsafe` of these tests is here**: the far end of trial writes where the memory is lent, as the kernel does.
#![allow(unsafe_code)]
use oxhive_engine_base::*;
use oxhive_engine_net::far::{Far, Got};
use oxhive_engine_net::{Cable, Net, Port, Turn};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HEAD: usize = 12;
const BEGIN: u64 = 0x10000;
/// Each buffer begins so far from the one before.
const STEP: u64 = 0x800;

state! { struct S: "card of trial", version 1 { next: Ask, hears: Option<Ask>, count: u16, len: u32 } }

/// It asks each time with the same buffers: how many are written in the lower half of its register, and how long each one is above.
struct Card(S, Arc<Mutex<Vec<Answer>>>);

impl Card {
    fn hear(&mut self, cx: &mut Cx) {
        if self.0.count > 0 && self.0.hears.is_none() {
            let a = self.0.next.take();
            self.0.hears = Some(a);
            let pieces: Vec<(u64, u32)> = (0..u64::from(self.0.count)).map(|n| (BEGIN + n * STEP, self.0.len)).collect();
            cx.ask(a, Request::Into { counts: vec![1; pieces.len()].into(), pieces: pieces.into(), head: HEAD as u16, takes: Takes::default() });
        }
    }
}
impl Device for Card {
    const NAME: &'static str = "card of trial";
    type Setup = Arc<Mutex<Vec<Answer>>>;
    type State = S;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(seen: Self::Setup) -> Result<Self, Refused> {
        Ok(Card(S { next: Ask(1), hears: None, count: 0, len: 0 }, seen))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], ..Shape::default() }
    }
    fn state(&mut self) -> &mut S {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0.count = 0;
        if let Some(a) = self.0.hears.take() {
            cx.forget(a);
        }
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        (self.0.count, self.0.len) = (value as u16, (value >> 32) as u32);
        self.hear(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        assert_eq!(self.0.hears.take(), Some(ask));
        self.1.lock().unwrap().push(answer.clone());
        self.hear(cx);
    }
}

/// A far end that puts what comes by a socket where it is told.
struct Pours(UnixDatagram);

impl Far for Pours {
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.0.as_fd())
    }
    fn send(&mut self, _: &[u8], _: &Work) -> io::Result<bool> {
        Ok(true)
    }
    fn receive(&mut self, _: Takes) -> io::Result<Option<Packet>> {
        let mut b = vec![0; 70_000];
        match self.0.recv(&mut b) {
            Ok(n) => Ok(Some(Packet { bytes: b[..n].into(), work: Work::default() })),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn receive_lent(&mut self, takes: Takes, to: &[Lent], mut skip: usize, over: &mut [u8]) -> Option<io::Result<Option<Got>>> {
        let p = match self.receive(takes) {
            Ok(Some(p)) => p,
            Ok(None) => return Some(Ok(None)),
            Err(e) => return Some(Err(e)),
        };
        let mut first = [0; APART];
        let (a, mut rest) = p.bytes.split_at(p.bytes.len().min(APART));
        first[..a.len()].copy_from_slice(a);
        for l in to {
            let from = skip.min(l.len());
            skip -= from;
            let (now, later) = rest.split_at(rest.len().min(l.len() - from));
            for (n, b) in now.iter().enumerate() {
                // SAFETY: inside of what is lent, which lives. Nobody has a reference to it.
                unsafe { l.address().add(from + n).write_volatile(*b) };
            }
            l.wrote(from, now.len());
            rest = later;
        }
        over[..rest.len()].copy_from_slice(rest);
        Some(Ok(Some(Got { first, len: p.bytes.len(), work: p.work })))
    }
}

struct Trial {
    machine: Arc<Machine>,
    card: Arc<Slot>,
    seen: Arc<Mutex<Vec<Answer>>>,
    memory: Memory,
    net: Arc<Net>,
    port: Port,
    there: UnixDatagram,
    _turn: Arc<Turn>,
}
impl Trial {
    fn new() -> Trial {
        let turn = Turn::new().unwrap();
        let net = Net::new(&turn);
        let memory = Memory::new(vec![Part { start: BEGIN, len: 0x20000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
        let seen = Arc::<Mutex<Vec<Answer>>>::default();
        let card = machine.add("card", Made::of::<Card>(seen.clone()).unwrap()).unwrap();
        machine.place(&card, 0, Some((Space::MEMORY, 0x1000)));
        let sees = Arc::new(Mutex::new(memory.clone()));
        let mut port = None;
        machine.set_outside(&card, |back| {
            let p = net.add_card(back);
            p.take_short();
            port = Some(p.clone());
            Box::new(Cable::new(vec![p], sees))
        });
        machine.reset(&card, Reset::On);
        let (ours, there) = UnixDatagram::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        net.add_far(Box::new(Pours(ours)));
        Trial { machine, card, seen, memory, net, port: port.unwrap(), there, _turn: turn }
    }
    fn hear(&self, count: u64, len: u64) {
        self.machine.door().write(Space::MEMORY, 0x1000, &(len << 32 | count).to_le_bytes());
    }
    fn answers(&self, n: usize) -> Vec<Answer> {
        until(|| self.seen.lock().unwrap().len() >= n);
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
    /// What there is in those buffers, one behind another.
    fn there(&self, from: usize, count: usize, len: usize) -> Vec<u8> {
        (from..from + count)
            .flat_map(|n| {
                let mut b = vec![0; len];
                self.memory.read(BEGIN + n as u64 * STEP, &mut b).unwrap();
                b
            })
            .collect()
    }
    fn whole(&self) -> Vec<u8> {
        let mut b = vec![0; 0x20000];
        self.memory.read(BEGIN, &mut b).unwrap();
        b
    }
}
#[track_caller]
fn until(mut what: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !what() {
        assert!(begun.elapsed() < Duration::from_secs(20), "it never happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn packet(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|n| seed ^ (n * 31) as u8 ^ (n >> 8) as u8 | 1).collect()
}
fn went(a: &Answer) -> Vec<Arrived> {
    let Answer::Went(all) = a else { panic!("{a:?}") };
    all.to_vec()
}

#[test]
fn each_one_goes_where_it_is_said() {
    let t = Trial::new();
    let all = [packet(1, 60), packet(2, 300), packet(3, 14), packet(4, 500)];
    // So that the thread finds them all there.
    t.net.hold(true);
    for p in &all {
        t.there.send(p).unwrap();
    }
    t.memory.log(true).unwrap();
    t.memory.changed();
    // Eight of 100 bytes: six are taken, and the last one does not fit in what is left.
    t.hear(8, 100);
    t.net.hold(false);
    let a = t.answers(2);
    let first = went(&a[0]);
    assert_eq!(first.iter().map(|p| (p.len, p.buffers)).collect::<Vec<_>>(), [(60, 1), (300, 4), (14, 1)]);
    let mut at = 0;
    for (p, sent) in first.iter().zip(&all) {
        let n = p.first.len().min(sent.len());
        assert_eq!((&p.first[..n], &p.first[n..]), (&sent[..n], &vec![0; APART - n][..]));
        let there = t.there(at, p.buffers.into(), 100);
        assert!(there[..HEAD + n].iter().all(|b| *b == 0), "what is left alone is as it was");
        assert!(there[HEAD + n..HEAD + sent.len()] == sent[n..]);
        at += usize::from(p.buffers);
    }
    // It is not cut: it comes by the other way.
    let Answer::Packets(p) = &a[1] else { panic!("{:?}", a[1]) };
    assert_eq!((p.len(), &p[0].bytes[..]), (1, &all[3][..]));
    // Each buffer is in a half of a page. The one of 14 bytes has nothing written in its own, and the last one was put in the two that were left before it was known.
    assert_eq!(t.memory.changed()[0].1[0], 0b1111);
}

#[test]
fn what_was_not_offered_is_copied() {
    let t = Trial::new();
    t.hear(16, 1000);
    // After a short one only a few are offered for the next.
    t.there.send(&packet(1, 60)).unwrap();
    assert_eq!(went(&t.answers(1)[0])[0].len, 60);
    let long = packet(9, 9000);
    t.there.send(&long).unwrap();
    let got = went(&t.answers(1)[0]);
    assert_eq!((got.len(), got[0].len, got[0].buffers), (1, 9000, 10));
    assert!(t.there(0, 10, 1000)[HEAD + APART..HEAD + 9000] == long[APART..]);
}

#[test]
fn what_is_no_memory_is_heard_as_before() {
    let t = Trial::new();
    // The last ones are beyond the end.
    t.hear(70, 100);
    t.there.send(&packet(1, 80)).unwrap();
    assert!(matches!(&t.answers(1)[0], Answer::Packets(p) if p[0].bytes[..] == packet(1, 80)));
}

/// Somebody that sends without rest while the net is stopped, or the card forgets what it asked for: from then on the memory does not change, and nobody waits for ever.
#[test]
fn nothing_is_written_after_the_stop_nor_after_forgetting() {
    let t = Trial::new();
    let ended = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            t.there.set_write_timeout(Some(Duration::from_millis(10))).unwrap();
            let mut n = 0u8;
            while !ended.load(Ordering::Relaxed) {
                n = n.wrapping_add(1);
                let _ = t.there.send(&packet(n, 200 + usize::from(n) * 20));
            }
        });
        let same = || {
            let a = t.whole();
            std::thread::sleep(Duration::from_micros(200));
            assert!(a == t.whole());
        };
        for round in 0..300 {
            t.hear(32, 1500);
            if round % 10 == 0 {
                until(|| !t.seen.lock().unwrap().is_empty());
            }
            if round % 2 == 0 {
                t.net.hold(true);
                same();
                t.net.hold(false);
            } else {
                t.machine.reset(&t.card, Reset::Machine);
                same();
            }
            t.port.memory_changed();
            t.seen.lock().unwrap().clear();
        }
        ended.store(true, Ordering::Relaxed);
    });
}
