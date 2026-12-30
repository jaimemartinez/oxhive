// Own
use super::*;
use oxhive_engine_pci::{Bus, Link, regs as config};
use std::sync::Mutex;

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Rtl8139>>(&(SEAT, MAC));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Rtl8139>>(&(SEAT, MAC), &[include_str!("states/1.hex")]);
}

/// What was asked, and whether the pin is up.
type Seen = (Vec<(Token, Request)>, bool);
#[derive(Clone, Default)]
struct End(Arc<Mutex<Seen>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().0.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().0.retain(|(t, _)| *t != token);
    }
}
impl Sink for End {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().1 = high;
    }
}

struct Bench {
    machine: Arc<Machine>,
    door: Door,
    end: End,
    back: Back,
}
const AT: u64 = 0xe000_0000;
const RING: u64 = 0x10000;
/// The descriptors of the C+, and what they point to.
const COMES: u64 = 0x1000;
const GOES: u64 = 0x2000;
const DATA: u64 = 0x4000;
const HEARS: u32 = TO_EVERYONE | TO_ME;

impl Bench {
    fn new() -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: 0x40000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        let slot = machine.add("e", Made::of::<Pci<Rtl8139>>((SEAT, MAC)).unwrap()).unwrap();
        let end = End::default();
        machine.join_sink(&slot, oxhive_engine_pci::FunctionLines::of(slot.shape()).unwrap().out, Arc::new(end.clone()), 0);
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut b = Bench { door: machine.door(), machine, end, back: back.unwrap() };
        let mut set = |at: usize, v: u32| b.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &v.to_le_bytes());
        set(config::BARS + 4, AT as u32);
        set(config::COMMAND, 6);
        b.set(0x37, RESET);
        assert_eq!(b.get(0x37) as u8, EMPTY);
        b
    }
    fn old_way(receives: u32) -> Bench {
        let mut b = Bench::new();
        b.set(0x30, RING as u32);
        b.set(0x37, RECEIVES | SENDS);
        b.set(0x44, receives);
        b.set(0x3c, 0xe1ffu16);
        b
    }
    fn plus() -> Bench {
        let mut b = Bench::new();
        b.set(0xe0, PLUS_SENDS | PLUS_RECEIVES | TAKES_TAGS);
        b.set(0x37, RECEIVES | SENDS);
        b.set(0x44, HEARS);
        b.set(0xe4, COMES as u32);
        b.set(0x20, GOES as u32);
        b.set(0x3c, 0xe1ffu16);
        b
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        let n = 4 - (at & 3) as usize;
        let n = if n == 3 { 1 } else { n };
        self.door.read(Space::MEMORY, AT + at, &mut b[..n]);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: impl Word) {
        self.door.write(Space::MEMORY, AT + at, &value.bytes());
    }
    fn put(&self, at: u64, bytes: &[u8]) {
        self.machine.memory().write(at, bytes).unwrap();
    }
    fn data(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
    fn piece(&self, list: u64, n: u64, state: u32, tag: u32, to: u64) {
        self.put(list + n * 16, &[&state.to_le_bytes()[..], &tag.to_le_bytes(), &to.to_le_bytes()].concat());
    }
    fn seen(&self, list: u64, n: u64) -> (u32, u32) {
        let d = self.data(list + n * 16, 8);
        (u32::from_le_bytes([d[0], d[1], d[2], d[3]]), u32::from_le_bytes([d[4], d[5], d[6], d[7]]))
    }
    fn answer(&self, which: impl Fn(&Request) -> bool, answer: Answer) -> Option<Request> {
        let (token, what) = {
            let mut all = self.end.0.lock().unwrap();
            let n = all.0.iter().position(|(_, r)| which(r))?;
            all.0.remove(n)
        };
        self.back.answer(token, answer);
        Some(what)
    }
    fn come(&self, all: &[Vec<u8>]) -> bool {
        let all = all.iter().map(|p| Packet { bytes: p[..].into(), work: Work::default() }).collect();
        self.answer(|r| matches!(r, Request::Hear { .. }), Answer::Packets(all)).is_some()
    }
    fn sent(&self) -> Option<Packet> {
        match self.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done)? {
            Request::Transmit { bytes: Frame::Own(bytes), work } => Some(Packet { bytes, work }),
            _ => None,
        }
    }
    fn wait(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn pin(&self) -> bool {
        self.end.0.lock().unwrap().1
    }
}
trait Word {
    fn bytes(self) -> Vec<u8>;
}
macro_rules! words {
    ($($t:ty)*) => { $(impl Word for $t {
        fn bytes(self) -> Vec<u8> {
            self.to_le_bytes().to_vec()
        }
    })* };
}
words!(u8 u16 u32);

fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = [&to[..], &[2, 0, 0, 0, 0, 9, 0x88, 0xb5]].concat();
    p.extend((14..len).map(|n| n as u8 ^ (n >> 8) as u8));
    p
}
/// One of TCP over IPv4, with its sums still wrong.
fn tcp(data: usize) -> Vec<u8> {
    let mut p = [&[2, 0, 0, 0, 0, 7][..], &MAC, &[8, 0, 0x45, 0]].concat();
    p.extend((40 + data as u16).to_be_bytes());
    p.extend([0, 5, 0, 0, 64, 6, 0, 0, 10, 0, 0, 1, 10, 0, 0, 2, 0, 80, 0, 81, 0, 0, 0, 1, 0, 0, 0, 1, 0x50, 0x18, 1, 0, 0, 0, 0, 0]);
    p.extend((0..data).map(|n| n as u8));
    p
}

#[test]
fn what_a_driver_looks_for_first() {
    let mut b = Bench::new();
    assert_eq!((b.get(0), b.get(4)), (2, 0x0100));
    assert_eq!(b.get(0x40), 0x7480_0000);
    assert_eq!((b.get(0x64) & 4, b.get(0x58) as u8), (4, 0xd0));
    // A word of its memory, by its wires.
    let mut read = |n: u16| {
        let mut out = 0u16;
        b.set(0x50, 0x88u8);
        for bit in (0..9).rev() {
            let v = 0x88u8 | if (0b110 << 6 | n) >> bit & 1 == 1 { 2 } else { 0 };
            b.set(0x50, v);
            b.set(0x50, v | 4);
        }
        for _ in 0..16 {
            b.set(0x50, 0x88u8);
            b.set(0x50, 0x8cu8);
            out = out << 1 | (b.get(0x50) & 1) as u16;
        }
        b.set(0x50, 0u8);
        out
    };
    assert_eq!([read(0), read(1), read(7), read(9)], [0x8129, 0x10ec, 2, 0x0100]);
    // Its counter.
    b.set(0x3c, super::RING);
    b.set(0x48, 0u32);
    b.set(0x54, 1000u32);
    b.wait(29_000);
    assert!(!b.pin());
    b.wait(2_000);
    assert!(b.pin() && b.get(0x48) >= 1000);
    b.set(0x3e, super::RING);
    assert!(!b.pin());
    b.answer(|r| matches!(r, Request::Link { .. }), Answer::Link(false)).unwrap();
    assert_eq!((b.get(0x64) & 4, b.get(0x58) as u8, b.get(0x3e)), (0, 0xd4, CABLE.into()));
}

#[test]
fn the_four_that_go_out() {
    let mut b = Bench::old_way(HEARS);
    for n in 0..4u64 {
        b.put(DATA + n * 0x1000, &packet([0xff; 6], 60 + n as usize));
        b.set(0x20 + n * 4, (DATA + n * 0x1000) as u32);
        b.set(0x10 + n * 4, 60 + n as u32);
    }
    assert_eq!(b.get(0x60) as u16, 0, "none has gone");
    for n in 0..4 {
        assert_eq!(b.sent().unwrap().bytes[..], packet([0xff; 6], 60 + n));
        assert_eq!(b.get(0x10 + n as u64 * 4), DONE | GOOD | (60 + n as u32));
    }
    assert!(b.sent().is_none() && b.pin());
    assert_eq!(b.get(0x60) as u16, 0xf00f);
    b.set(0x3e, WENT);
    assert!(!b.pin());
    // And back.
    b.set(0x40, LOOP);
    b.set(0x10, 60u32);
    assert!(b.sent().is_none());
    assert_eq!(b.data(RING + 4, 60), packet([0xff; 6], 60));
}

/// They go around its ring several times, and the guest reads slower than they come.
#[test]
fn packets_that_come_around_the_ring() {
    for wrap in [0, NO_WRAP] {
        let mut b = Bench::old_way(HEARS | wrap);
        assert!(b.come(&[packet([2, 0, 0, 0, 0, 7], 90)]));
        assert_eq!(b.get(0x37) as u8 & EMPTY, EMPTY, "that one is for another card");
        let all: Vec<_> = (0..64).map(|n| packet(if n % 5 == 0 { [0xff; 6] } else { MAC }, 60 + n * 22)).collect();
        let (mut at, mut read) = (0usize, Vec::new());
        let mut given = all.chunks(32);
        let mut waited = false;
        while read.len() < all.len() {
            if let Some(some) = given.clone().next()
                && b.come(some)
            {
                given.next();
            }
            waited |= b.get(0x3e) as u16 & OVERFLOW != 0;
            assert_eq!(b.get(0x37) as u8 & EMPTY, 0);
            let mut ring = b.data(RING, 8192 + 2048);
            if wrap == 0 {
                ring.copy_within(..2048, 8192);
            }
            let p = &ring[at..];
            let (kind, len) = (u16::from_le_bytes([p[0], p[1]]), usize::from(u16::from_le_bytes([p[2], p[3]])));
            assert_eq!(kind, 1 | if read.len() % 5 == 0 { EVERYONE } else { MINE });
            read.push(p[4..len].to_vec());
            assert_eq!(p[len..len + 4], (!sum::crc(&p[4..len])).to_le_bytes());
            at = (at + len + 4).next_multiple_of(4) % 8192;
            b.set(0x38, (at as u16).wrapping_sub(16));
        }
        assert!(read == all && waited);
        assert_eq!(b.get(0x37) as u8 & EMPTY, EMPTY);
    }
}

#[test]
fn descriptors_that_come() {
    let mut b = Bench::plus();
    b.piece(COMES, 0, OWN | 100, 0, DATA);
    b.piece(COMES, 1, OWN | 1600, 0, DATA + 0x1000);
    let mut tagged = packet(MAC, 300);
    tagged.splice(12..12, [0x81, 0, 0x12, 0x34]);
    assert!(b.come(&[tagged, packet([0xff; 6], 60), packet(MAC, 200)]));
    // Without its tag, in two.
    assert_eq!([b.data(DATA, 100), b.data(DATA + 0x1000, 200)].concat(), packet(MAC, 300));
    assert_eq!(b.seen(COMES, 0), (BEGINS | 100, TAGGED | 0x3412));
    assert_eq!(b.seen(COMES, 1), (ENDS | 1 << 25 | 304, TAGGED | 0x3412));
    assert!(b.pin());
    // The others wait until there is room, and nobody has to say it.
    assert!(!b.come(&[]));
    b.piece(COMES, 2, OWN | 1600, 0, DATA + 0x2000);
    b.piece(COMES, 3, OWN | LAST | 1600, 0, DATA + 0x3000);
    b.wait(1_000_000);
    assert_eq!(b.seen(COMES, 2), (BEGINS | ENDS | 1 << 24 | 64, 0));
    assert_eq!(b.data(DATA + 0x2000, 60), packet([0xff; 6], 60));
    assert_eq!(b.seen(COMES, 3).0, LAST | BEGINS | ENDS | 1 << 25 | 204);
    b.piece(COMES, 0, OWN | 1600, 0, DATA);
    assert!(b.come(&[packet(MAC, 77)]));
    assert_eq!(b.data(DATA, 77), packet(MAC, 77));
    // The counters: two for it, and one for everyone.
    b.set(0x14, 0u32);
    b.set(0x10, 0x3000u32 | 8);
    let c = b.data(0x3000, 64);
    assert_eq!((c[8], c[40], c[48]), (4, 3, 1));
}

#[test]
fn descriptors_that_go() {
    let mut b = Bench::plus();
    let p = tcp(100);
    b.put(DATA, &p);
    b.piece(GOES, 1, OWN | ENDS | SUM_IP | SUM_TCP | (p.len() as u32 - 54), TAG_IT | 0x3412, DATA + 54);
    b.piece(GOES, 0, OWN | BEGINS | 54, 0, DATA);
    b.set(0xd9, 0x40u8);
    let sent = b.sent().unwrap();
    assert_eq!((sent.work, sent.bytes.len()), (Work::default(), p.len() + 4));
    assert_eq!(sent.bytes[12..16], [0x81, 0, 0x12, 0x34]);
    let heads = Heads::of(&sent.bytes);
    assert_eq!(sum::Right::of(&sent.bytes, &heads), sum::Right { ip: Some(true), carried: Some(true) });
    assert_eq!((b.seen(GOES, 0).0, b.seen(GOES, 1).0 & OWN), (BEGINS | 54, 0));

    // One that goes in three.
    let p = tcp(2500);
    b.put(DATA, &p);
    b.piece(GOES, 2, OWN | BEGINS | ENDS | CUT | LAST | 1000 << 16 | p.len() as u32, 0, DATA);
    b.set(0xd9, 0x40u8);
    let sent = b.sent().unwrap();
    assert_eq!(sent.work.cut.unwrap().size, 1000);
    let mut lens = Vec::new();
    assert!(cut::done(&sent.bytes, &sent.work, |p| lens.push(p.len())));
    assert_eq!(lens, [1054, 1054, 554]);

    // Half of one stays until the rest is there.
    b.piece(GOES, 0, OWN | BEGINS | 54, 0, DATA);
    b.set(0xd9, 0x40u8);
    assert!(b.sent().is_none() && b.seen(GOES, 0).0 & OWN != 0);
    b.piece(GOES, 1, OWN | ENDS | 100, 0, DATA + 54);
    b.set(0xd9, 0x40u8);
    assert_eq!(b.sent().unwrap().bytes[..], p[..154]);
}

/// Rings that never end, and places of nowhere.
#[test]
fn a_guest_that_does_harm() {
    let mut b = Bench::plus();
    for n in 0..64 {
        b.piece(GOES, n, OWN | 0xffff, 0, DATA);
        b.piece(COMES, n, OWN | LAST, 0, u64::MAX - 1);
    }
    b.set(0xd9, 0x40u8);
    assert!(b.sent().is_none());
    assert!(b.come(&[packet(MAC, 60), packet(MAC, 60_000)]));
    b.set(0xe8, u32::MAX);
    b.set(0x24, u32::MAX);
    b.set(0xd9, 0x40u8);
    b.wait(10_000_000);

    let mut b = Bench::old_way(ALL | 3 << 11);
    b.set(0x30, u32::MAX);
    b.set(0x20, u32::MAX);
    b.set(0x10, 0x1fffu32);
    assert!(b.sent().is_none());
    assert!(b.come(&[packet(MAC, 60), packet(MAC, 60_000), Vec::new()]));
    b.set(0x38, 0xffffu16);
    b.set(0x54, 1u32);
    b.wait(10_000_000);
}
