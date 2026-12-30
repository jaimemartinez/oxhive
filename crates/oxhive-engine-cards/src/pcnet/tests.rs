// Own
use super::*;
use oxhive_engine_pci::{Bus, Link, regs as config};
use std::sync::{Arc, Mutex};

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Pcnet>>(&(SEAT, MAC));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Pcnet>>(&(SEAT, MAC), &[include_str!("states/1.hex")]);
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
    style: u16,
}
const AT: u64 = 0xe000_0000;
const BLOCK: u32 = 0x800;
const RX: u32 = 0x1000;
const TX: u32 = 0x2000;
const DATA: u32 = 0x4000;
/// Each buffer.
const SIZE: usize = 256;

impl Bench {
    /// It works with 8 descriptors each way, those that come already given.
    fn new(style: u16, mode: u16) -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: 0x40000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        let slot = machine.add("e", Made::of::<Pci<Pcnet>>((SEAT, MAC)).unwrap()).unwrap();
        let end = End::default();
        machine.join_sink(&slot, oxhive_engine_pci::FunctionLines::of(slot.shape()).unwrap().out, Arc::new(end.clone()), 0);
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut b = Bench { door: machine.door(), machine, end, back: back.unwrap(), style };
        let mut set = |at: usize, v: u32| b.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &v.to_le_bytes());
        set(config::BARS + 4, AT as u32);
        set(config::COMMAND, 6);
        b.control(58, style);
        for n in 0..8 {
            b.descriptor(RX, n, DATA + n * SIZE as u32, SIZE, OWN);
        }
        let (rx, tx) = (RX.to_le_bytes(), TX.to_le_bytes());
        let groups = [0xff; 8];
        let mode = mode.to_le_bytes();
        let block = if style == 0 {
            [&mode[..], &MAC, &groups, &rx[..3], &[3 << 5], &tx[..3], &[3 << 5]].concat()
        } else {
            [&mode[..], &[3 << 4, 3 << 4], &MAC, &[0, 0], &groups, &rx, &tx].concat()
        };
        b.machine.memory().write(BLOCK.into(), &block).unwrap();
        b.control(1, BLOCK as u16);
        b.control(2, 0);
        b.control(0, INIT);
        assert_eq!(b.first() & IDON, IDON);
        // What went out does not look by itself.
        b.control(4, 0x0915 | DPOLL);
        b.control(0, IDON | STRT | INEA);
        assert_eq!(b.first(), INIT | STRT | TXON | RXON | INEA);
        b
    }
    fn word(&mut self, at: u64) -> u16 {
        let mut b = [0; 2];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u16::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u16) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn control(&mut self, n: u16, value: u16) {
        self.set(0x12, n);
        self.set(0x10, value);
    }
    fn first(&mut self) -> u16 {
        self.set(0x12, 0);
        self.word(0x10)
    }
    fn descriptor(&mut self, list: u32, n: u32, to: u32, len: usize, state: u16) {
        let (len, state) = ((4096 - len) as u16 | 0xf000, state.to_le_bytes());
        let to = to.to_le_bytes();
        let (d, step) = match self.style {
            0 => ([&to[..3], &state[1..], &len.to_le_bytes(), &[0, 0]].concat(), 8),
            3 => ([&[0; 4][..], &len.to_le_bytes(), &state, &to, &[0; 4]].concat(), 16),
            _ => ([&to[..], &len.to_le_bytes(), &state, &[0; 8]].concat(), 16),
        };
        self.machine.memory().write(u64::from(list + n * step), &d).unwrap();
    }
    /// Its state and its other word.
    fn seen(&self, list: u32, n: u32) -> (u16, u32) {
        let step = if self.style == 0 { 8 } else { 16 };
        let mut d = [0; 12];
        self.machine.memory().read(u64::from(list + n * step), &mut d).unwrap();
        let long = |n: usize| u32::from_le_bytes([d[n], d[n + 1], d[n + 2], d[n + 3]]);
        match self.style {
            0 => (u16::from(d[3]) << 8, u16::from_le_bytes([d[6], d[7]]).into()),
            3 => (u16::from_le_bytes([d[6], d[7]]), long(0)),
            _ => (u16::from_le_bytes([d[6], d[7]]), long(8)),
        }
    }
    fn data(&self, at: u32, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at.into(), &mut b).unwrap();
        b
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
    fn sent(&self) -> Option<Vec<u8>> {
        match self.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done)? {
            Request::Transmit { bytes: Frame::Own(b), .. } => Some(b.to_vec()),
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
fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = [&to[..], &[2, 0, 0, 0, 0, 9, 0x88, 0xb5]].concat();
    p.extend((14..len).map(|n| n as u8 ^ (n >> 8) as u8));
    p
}

#[test]
fn what_a_driver_looks_for_first() {
    let mut b = Bench::new(0, 0);
    let prom: Vec<u8> = (0..8).flat_map(|n| b.word(n * 2).to_le_bytes()).collect();
    assert_eq!(prom, [2, 0, 0, 0, 0, 1, 0, 0, 0, 0x11, 0, 0, 0xc2, 0, 0x57, 0x57]);
    b.set(0x12, 4);
    assert_eq!(b.word(0x16), 0x80c0, "it has a cable");
    // The reset, and then the ports of 32 bits.
    b.word(0x14);
    assert_eq!(b.first(), STOP);
    b.door.write(Space::MEMORY, AT + 0x10, &[0; 4]);
    b.door.write(Space::MEMORY, AT + 0x14, &88u32.to_le_bytes());
    let mut id = [0; 4];
    b.door.read(Space::MEMORY, AT + 0x10, &mut id);
    assert_eq!(u32::from_le_bytes(id), 0x0262_1003);
}

#[test]
fn packets_that_go_in_each_style() {
    for style in [0, 1, 2, 3] {
        let mut b = Bench::new(style, 0);
        let p = packet([0xff; 6], 300);
        b.machine.memory().write(0x8000, &p[..100]).unwrap();
        b.machine.memory().write(0x9001, &p[100..]).unwrap();
        b.descriptor(TX, 1, 0x9001, 200, OWN | ENP);
        b.descriptor(TX, 0, 0x8000, 100, OWN | STP);
        b.descriptor(TX, 2, 0x8000, 100, OWN | STP | ENP);
        b.control(0, TDMD | INEA);
        assert_eq!(b.sent().unwrap(), p, "style {style}");
        assert_eq!(b.sent().unwrap(), p[..100]);
        assert_eq!(b.sent(), None);
        assert_eq!([b.seen(TX, 0).0, b.seen(TX, 1).0, b.seen(TX, 2).0], [STP, ENP, STP | ENP]);
        assert!(b.pin() && b.first() & TINT != 0);
        b.control(0, TINT | INEA);
        assert!(!b.pin());
        // One without its end.
        b.descriptor(TX, 3, 0x8000, 100, OWN | STP);
        b.control(0, TDMD | INEA);
        let (state, other) = b.seen(TX, 3);
        assert_eq!((state, other >> if style == 0 { 0 } else { 16 }), (D_ERR | STP, 0xc000));
        assert_eq!((b.first() & TXON, b.sent()), (0, None));
    }
}

#[test]
fn packets_that_come_in_each_style() {
    for style in [0, 1, 2, 3] {
        let mut b = Bench::new(style, 0);
        assert!(b.come(&[packet([2, 0, 0, 0, 0, 7], 90)]));
        assert_eq!(b.first() & RINT, 0, "that one is for another card");
        // One that is in two, and then as many as fill the others.
        let long = packet(MAC, 300);
        let mut all = vec![long.clone()];
        all.extend((0..8).map(|n| packet([0xff; 6], 60 + n)));
        assert!(b.come(&all));
        assert!(b.pin());
        assert_eq!([b.data(DATA, SIZE), b.data(DATA + SIZE as u32, 44)].concat(), long);
        let low = |s: u16| if style == 0 { 0 } else { s };
        assert_eq!(b.seen(RX, 0), (STP, 0));
        assert_eq!(b.seen(RX, 1), (ENP | low(PAM), 304));
        assert_eq!(b.seen(RX, 7), (STP | ENP | low(BAM), 69));
        // Two are left and wait, and no more are asked for.
        assert!(!b.come(&[]));
        assert_eq!(b.first() & MISS, 0);
        for n in 0..2 {
            b.descriptor(RX, n, DATA + n * SIZE as u32, SIZE, OWN);
        }
        // It looks by itself.
        b.wait(3_000_000);
        assert_eq!(b.data(DATA + SIZE as u32, 67), all[8]);
        assert!(b.come(&[]));
    }
}

#[test]
fn a_loop_and_a_card_without_a_cable() {
    let mut b = Bench::new(2, LOOP | INTL);
    let p = packet(MAC, 100);
    b.machine.memory().write(0x8000, &p).unwrap();
    b.descriptor(TX, 0, 0x8000, 100, OWN | STP | ENP);
    b.control(0, TDMD);
    assert_eq!(b.sent(), None);
    assert_eq!(b.seen(RX, 0), (STP | ENP | PAM, 104));
    assert_eq!(b.data(DATA, 104), [&p[..], &(!sum::crc(&p)).to_le_bytes()].concat());

    let mut b = Bench::new(2, 0);
    b.answer(|r| matches!(r, Request::Link { .. }), Answer::Link(false)).unwrap();
    b.descriptor(TX, 0, 0x8000, 100, OWN | STP | ENP);
    b.control(0, TDMD);
    assert_eq!(b.sent(), None);
    assert_eq!(b.seen(TX, 0), (STP | ENP | D_ERR, LCAR));
    assert_eq!(b.first() & (ERR | CERR), ERR | CERR);
    b.set(0x12, 4);
    assert_eq!(b.word(0x16), 0xc0);
}

/// Lists that never end, lengths that are too great and addresses of nowhere.
#[test]
fn a_guest_that_does_harm() {
    let mut b = Bench::new(2, PROM);
    for n in 0..8 {
        b.descriptor(TX, n, 0xffff_ff00, 4096, OWN);
        b.descriptor(RX, n, 0xffff_ff00, 4096, OWN);
    }
    b.descriptor(TX, 0, 0x8000, 4096, OWN | STP);
    b.control(0, TDMD);
    assert_eq!(b.sent(), None);
    assert!(b.come(&[packet(MAC, 60), packet(MAC, 60_000)]));
    for (n, v) in [(76, 0xffff), (78, 0xffff), (72, 0), (74, 0xffff), (30, 0xfff0), (31, 0xffff), (24, 0xfff0), (47, 0xffff)] {
        b.control(n, v);
    }
    b.control(0, TDMD);
    b.come(&[packet(MAC, 60)]);
    b.wait(10_000_000);
}
