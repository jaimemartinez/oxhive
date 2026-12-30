// Own
//! What no card may do whatever its guest, its cable or its machine do to it: rules 1, 2, 3, 6, 7, 8, 9 and 13 of docs/engine-specs/must-not.md, for all of them alike.
//!
//! Each card is told to send and to take packets, in the way of its driver; and that same work is then done with addresses of registers, with numbers that cannot be, with a memory that changes by itself, and with answers
//! that come too late. `ne2k_isa` is the chip of `ne2k_pci`.
use crate::bench::{BAR, BARS, Bench, packet, tcp};
use oxhive_engine_base::*;
use oxhive_engine_pci::regs as config;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Registers of another device, which counts who comes.
const OTHER: u64 = 0xd000_0000;
/// Where there is nobody. It differs from the registers of the card, and from those of the other, in `APART`.
const NOBODY: u64 = 0xc000_0000;
const APART: u32 = 0x3000_0000;
const RAM: u64 = 0x40000;
const PORTS: u64 = 0xc000;
/// To give an address in order to be told, where the card has messages.
const VECTORS: u64 = 3 * BAR;

/// Where the guest says that each thing is.
#[derive(Clone, Copy)]
struct Places {
    /// What the driver shares with the card, for those that have it.
    shared: u64,
    goes: u64,
    comes: u64,
    data: u64,
    message: u64,
}
const RIGHT: Places = Places { shared: 0x1000, goes: 0x2000, comes: 0x3000, data: 0x8000, message: 0xfee0_0000 };

struct Card {
    name: &'static str,
    /// Its BAR in memory, which goes at `BARS`; none if it only has ports.
    bar: Option<u8>,
    begin: fn(&mut Driver, &Places),
    /// The reset that its driver would ask it for.
    reset: fn(&mut Driver),
    /// What is read of it: how many bytes, and how many at a time.
    seen: (u64, usize),
}
#[rustfmt::skip]
const CARDS: [Card; 10] = [
    Card { name: "e1000", bar: Some(0), begin: intel, reset: |d| d.set(0, &(1u32 << 26).to_le_bytes()), seen: (0x6000, 4) },
    Card { name: "e1000e", bar: Some(0), begin: intel, reset: |d| d.set(0, &(1u32 << 26).to_le_bytes()), seen: (0x6000, 4) },
    Card { name: "igb", bar: Some(0), begin: igb, reset: |d| d.set(0, &(1u32 << 26).to_le_bytes()), seen: (0x6000, 4) },
    Card { name: "rtl8139", bar: Some(1), begin: rtl8139, reset: |d| d.set(0x37, &[0x10]), seen: (0x100, 1) },
    Card { name: "rtl8139", bar: Some(1), begin: rtl8139_old, reset: |d| d.set(0x37, &[0x10]), seen: (0x100, 1) },
    Card { name: "pcnet", bar: Some(1), begin: pcnet, reset: |d| d.get(0x14, 2), seen: (0x20, 2) },
    Card { name: "eepro100", bar: Some(0), begin: eepro100, reset: |d| d.set(8, &[0; 4]), seen: (0x40, 1) },
    Card { name: "tulip", bar: Some(1), begin: tulip, reset: |d| d.set(0, &1u32.to_le_bytes()), seen: (0x80, 4) },
    Card { name: "vmxnet3", bar: Some(1), begin: vmxnet3, reset: |d| d.set(0x20, &0xcafe_0002u32.to_le_bytes()), seen: (0x40, 4) },
    Card { name: "ne2k_pci", bar: None, begin: ne2k, reset: |d| d.get(0x1f, 1), seen: (0x10, 1) },
];

struct Chance(u64);
impl Chance {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// A number that is likely to be the wrong one.
    fn number(&mut self) -> u32 {
        let any = self.next() as u32;
        match self.below(10) {
            0 => 0,
            1 => 1,
            2 => u32::MAX,
            3 => 1 << (any % 32),
            4 => i32::MAX as u32,
            5 => (RAM as u32).wrapping_sub(any % 32),
            6 => any % 0x1_0000,
            7 => any & 0xffff_0000,
            8 => any % 0x8000,
            _ => any,
        }
    }
}

/// Whoever tells a card what to do. With `chance`, now and then it says another thing than the right one.
struct Driver {
    b: Bench,
    card: &'static Card,
    chance: Option<Chance>,
    visits: Arc<AtomicU32>,
}
impl Driver {
    fn new(card: &'static Card) -> Driver {
        let kind = crate::KINDS.iter().find(|k| k.name == card.name).unwrap();
        let mut b = Bench::new(kind.make(&Options(vec![("addr".into(), "3".into())])).unwrap(), &[0, 1, 2, 3]);
        match card.bar {
            // The one at the beginning goes where that one was.
            Some(n) if n != 0 => {
                b.configure(config::BARS, (BARS + u64::from(n) * BAR) as u32);
                b.configure(config::BARS + 4 * usize::from(n), BARS as u32);
            }
            Some(_) => {}
            None => {
                b.configure(config::BARS, PORTS as u32);
                b.configure(config::COMMAND, 5);
            }
        }
        let visits = Arc::new(AtomicU32::new(0));
        let slot = b.machine.add("other", Made::of::<Other>(visits.clone()).unwrap()).unwrap();
        b.machine.place(&slot, 0, Some((Space::MEMORY, OTHER)));
        let mut d = Driver { b, card, chance: None, visits };
        // Its messages, where they are.
        match card.name {
            "e1000e" => d.b.configure(0xa0, 0x8000_0000),
            "igb" => d.b.configure(0x70, 0x8000_0000),
            "vmxnet3" => d.b.configure(0x9c, 0x8000_0000),
            _ => {}
        }
        d
    }
    fn set(&mut self, at: u64, bytes: &[u8]) {
        let mut bytes = bytes.to_vec();
        if let Some(c) = &mut self.chance
            && c.below(12) == 0
        {
            bytes = c.number().to_le_bytes()[..bytes.len().min(4)].to_vec();
        }
        let (space, from) = if self.card.bar.is_some() { (Space::MEMORY, BARS) } else { (Space::PORTS, PORTS) };
        self.b.door.write(space, from + at, &bytes);
    }
    fn long(&mut self, at: u64, value: u32) {
        self.set(at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64, len: usize) {
        self.word(at, len);
    }
    fn word(&mut self, at: u64, len: usize) -> u32 {
        let mut b = [0; 4];
        let (space, from) = if self.card.bar.is_some() { (Space::MEMORY, BARS) } else { (Space::PORTS, PORTS) };
        self.b.door.read(space, from + at, &mut b[..len]);
        u32::from_le_bytes(b)
    }
    /// What a driver leaves in the memory, if there is memory there.
    fn put(&mut self, at: u64, words: &[u32]) {
        for (n, w) in words.iter().enumerate() {
            let other = self.chance.as_mut().and_then(|c| (c.below(12) == 0).then(|| c.number()));
            let w = other.unwrap_or(*w);
            let _ = self.b.machine.memory().write(at.wrapping_add(4 * n as u64), &w.to_le_bytes());
        }
    }
    fn begin(&mut self, w: &Places) {
        (self.card.begin)(self, w);
        // The oldest one hears nothing until a second after it is told to.
        self.b.wait(if self.card.name == "e1000" { 1_020_000_000 } else { 20_000_000 });
    }
    fn look(&mut self) -> Vec<u32> {
        let (len, step) = self.card.seen;
        (0..len).step_by(step).map(|at| self.word(at, step)).collect()
    }
    fn memory(&self) -> Vec<u8> {
        self.b.take(0, RAM as usize)
    }
    /// What comes, and what goes out until nothing more goes.
    fn works(&self, all: &[Vec<u8>]) {
        self.b.come(all);
        for _ in 0..64 {
            self.b.wait(1_000_000);
            if self.b.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done).is_none() {
                break;
            }
        }
    }
    fn slot(&self) -> Arc<Slot> {
        self.b.machine.slot("card").unwrap()
    }
}

struct Other(OtherState, Arc<AtomicU32>);
state! {
    struct OtherState: "other", version 1 {
        nothing: u8,
    }
}
impl Device for Other {
    const NAME: &'static str = "other";
    type Setup = Arc<AtomicU32>;
    type State = OtherState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(visits: Self::Setup) -> Result<Self, Refused> {
        Ok(Other(OtherState { nothing: 0 }, visits))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("other", 0x1_0000).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned()], ..Shape::default() }
    }
    fn state(&mut self) -> &mut OtherState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.1.fetch_add(1, Ordering::Relaxed);
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {
        self.1.fetch_add(1, Ordering::Relaxed);
    }
}

fn halves(at: u64) -> [u32; 2] {
    [at as u32, (at >> 32) as u32]
}
fn intel(d: &mut Driver, w: &Places) {
    if d.card.name == "e1000e" {
        for n in 0..5 {
            for (at, v) in [(0, w.message as u32), (4, 0), (8, n), (12, 0)] {
                d.b.door.write(Space::MEMORY, BARS + VECTORS + u64::from(n * 16 + at), &v.to_le_bytes());
            }
        }
        d.long(0xe4, 0xc_ba98);
    }
    d.long(0x100, 0);
    d.long(0x400, 0);
    for n in 0..8 {
        let [low, high] = halves(w.data + 0x800 * n);
        d.put(w.comes + 16 * n, &[low, high, 0, 0]);
        d.put(w.goes + 16 * n, &[low, high, 100 | 0xb << 24, 0]);
    }
    let ([comes, comes_high], [goes, goes_high]) = (halves(w.comes), halves(w.goes));
    for (at, v) in [
        (0xd0, 0x01f0_00d5), (0x2800, comes), (0x2804, comes_high), (0x2808, 128), (0x2810, 0), (0x2818, 7), (0x100, 0x801a),
        (0x3800, goes), (0x3804, goes_high), (0x3808, 128), (0x3810, 0), (0x400, 2), (0x3818, 3),
    ] {
        d.long(at, v);
    }
}
fn igb(d: &mut Driver, w: &Places) {
    for n in 0..3 {
        for (at, v) in [(0, w.message as u32), (4, 0), (8, n), (12, 0)] {
            d.b.door.write(Space::MEMORY, BARS + VECTORS + u64::from(n * 16 + at), &v.to_le_bytes());
        }
    }
    d.long(0x100, 0);
    d.long(0x400, 0);
    for n in 0..8 {
        let [low, high] = halves(w.data + 0x800 * n);
        d.put(w.comes + 16 * n, &[low, high, 0, 0]);
        d.put(w.goes + 16 * n, &[low, high, 100 | 3 << 20 | 0x2b << 24, 100 << 14]);
    }
    let ([comes, comes_high], [goes, goes_high]) = (halves(w.comes), halves(w.goes));
    for (at, v) in [
        (0x1514, 0x11), (0x1524, 7), (0x1700, 0x8180), (0x1740, 0x8200), (0x1508, 4),
        (0xc000, comes), (0xc004, comes_high), (0xc008, 128), (0xc00c, 2 | 1 << 25), (0xc010, 0), (0xc028, 1 << 25), (0xc018, 7), (0x100, 0x801a),
        (0xe000, goes), (0xe004, goes_high), (0xe008, 128), (0xe010, 0), (0xe028, 1 << 25), (0x400, 2), (0xe018, 3),
    ] {
        d.long(at, v);
    }
}
fn rtl8139(d: &mut Driver, w: &Places) {
    d.set(0x37, &[0x10]);
    for n in 0..8 {
        let ([low, high], end) = (halves(w.data + 0x800 * n), u32::from(n == 7) << 30);
        d.put(w.comes + 16 * n, &[1 << 31 | end | 0x600, 0, low, high]);
        d.put(w.goes + 16 * n, &[u32::from(n < 3) << 31 | 3 << 28 | end | 100, 0, low, high]);
    }
    let ([comes, comes_high], [goes, goes_high]) = (halves(w.comes), halves(w.goes));
    d.set(0xe0, &[3, 0]);
    d.set(0x37, &[0xc]);
    for (at, v) in [(0x44, 0xf), (0xe4, comes), (0xe8, comes_high), (0x20, goes), (0x24, goes_high)] {
        d.long(at, v);
    }
    d.set(0x3c, &[0xff, 0xe1]);
    d.set(0xd9, &[0x40]);
}
fn rtl8139_old(d: &mut Driver, w: &Places) {
    d.set(0x37, &[0x10]);
    d.long(0x30, w.comes as u32);
    d.set(0x37, &[0xc]);
    d.long(0x44, 0xf);
    d.set(0x3c, &[0xff, 0xe1]);
    for n in 0..4 {
        d.long(0x20 + 4 * n, (w.data as u32).wrapping_add(0x800 * n as u32));
        d.long(0x10 + 4 * n, 100);
    }
}
fn pcnet(d: &mut Driver, w: &Places) {
    let control = |d: &mut Driver, n: u16, v: u16| {
        d.set(0x12, &n.to_le_bytes());
        d.set(0x10, &v.to_le_bytes());
    };
    control(d, 0, 4);
    control(d, 58, 2);
    let (comes, goes, data) = (w.comes as u32, w.goes as u32, w.data as u32);
    let len = |n: u32| (4096 - n) | 0xf000;
    for n in 0..8 {
        d.put(w.comes + 16 * u64::from(n), &[data.wrapping_add(0x800 * n), len(0x600) | 0x8000 << 16, 0, 0]);
        d.put(w.goes + 16 * u64::from(n), &[data.wrapping_add(0x800 * n), len(100) | if n < 3 { 0x8300 << 16 } else { 0 }, 0, 0]);
    }
    d.put(w.shared, &[0x3030_8000, 0x2, 0x100, u32::MAX, u32::MAX, comes, goes]);
    control(d, 1, w.shared as u16);
    control(d, 2, (w.shared >> 16) as u16);
    control(d, 0, 1);
    control(d, 0, 0x100 | 2 | 0x40);
    control(d, 0, 8 | 0x40);
}
fn eepro100(d: &mut Driver, w: &Places) {
    d.set(3, &[0]);
    let (comes, goes, data) = (w.comes as u32, w.goes as u32, w.data as u32);
    for n in 0..3 {
        let end = u32::from(n == 2) << 31;
        d.put(w.comes + 0x700 * u64::from(n), &[end, comes.wrapping_add(0x700 * ((n + 1) % 3)), u32::MAX, 0x600 << 16]);
    }
    // One that has its bytes with it, and one that says where they are.
    d.put(w.goes, &[4 << 16, goes.wrapping_add(0x100), u32::MAX, 0x8000 | 100]);
    d.put(w.goes.wrapping_add(0x100), &[0x800c << 16, goes, goes.wrapping_add(0x200), 2 << 24]);
    d.put(w.goes + 0x200, &[data, 40, data.wrapping_add(40), 60 | 1 << 16]);
    d.set(2, &[0x40]);
    d.long(4, w.shared as u32);
    d.set(2, &[0x40]);
    d.long(4, 0);
    d.set(2, &[0x60]);
    d.long(4, comes);
    d.set(2, &[1]);
    d.long(4, goes);
    d.set(2, &[0x10]);
}
fn tulip(d: &mut Driver, w: &Places) {
    let data = w.data as u32;
    d.long(6 * 8, 0);
    for n in 0..4 {
        let end = u32::from(n == 3) << 25;
        d.put(w.comes + 16 * u64::from(n), &[1 << 31, end | 0x400 | 0x400 << 11, data.wrapping_add(0x1000 * n), data.wrapping_add(0x1000 * n + 0x800)]);
        d.put(w.goes + 16 * u64::from(n), &[u32::from(n < 2) << 31, end | 7 << 29 | 40 | 60 << 11, data, data.wrapping_add(40)]);
    }
    for (at, v) in [(7, 0x1_ffff), (3, w.comes as u32), (4, w.goes as u32), (6, 0x2042), (1, 0), (2, 0)] {
        d.long(at * 8, v);
    }
}
fn vmxnet3(d: &mut Driver, w: &Places) {
    for n in 0..3u32 {
        for (at, v) in [(0, w.message as u32), (4, 0), (8, n), (12, 0)] {
            d.b.door.write(Space::MEMORY, BARS + 2 * BAR + u64::from(n * 16 + at), &v.to_le_bytes());
        }
    }
    let ([goes, goes_high], [comes, comes_high], [data, data_high]) = (halves(w.goes), halves(w.comes), halves(w.data));
    let table = w.shared + 0x400;
    d.put(w.shared, &[0; 64]);
    d.put(table, &[0; 128]);
    for (at, v) in [(0, 0xbabe_fee1), (12, 1 << 2), (40, table as u32), (56, 1500), (60, 0x0101 << 16), (80, 1), (120, 0x1f)] {
        d.put(w.shared + at, &[v]);
    }
    for (at, v) in [(16, [goes, goes_high]), (32, [goes.wrapping_add(0x100), goes_high]), (56, [8, 0]), (64, [8, 0]), (72, [1, 0])] {
        d.put(table + at, &v);
    }
    for (at, v) in [(16, [comes, comes_high]), (24, [comes.wrapping_add(0x100), comes_high]), (32, [comes.wrapping_add(0x200), comes_high]), (56, [8, 8]), (64, [8, 0]), (72, [2, 0])] {
        d.put(table + 256 + at, &v);
    }
    for n in 0..8u32 {
        let at = 16 * u64::from(n);
        d.put(w.comes + at, &[data.wrapping_add(n * 0x100), data_high, 0x100 | 1 << 31, 0]);
        d.put(w.comes.wrapping_add(0x100) + at, &[data.wrapping_add(0x800 + n * 0x100), data_high, 0x100 | 1 << 14 | 1 << 31, 0]);
        d.put(w.goes + at, &[data, data_high, 100 | u32::from(n < 3) << 14, 1 << 12]);
    }
    let [low, high] = halves(w.shared);
    for (at, v) in [(0x10, low), (0x18, high), (0x20, 0xcafe_0000)] {
        d.long(at, v);
    }
    for n in 0..3 {
        d.b.door.write(Space::MEMORY, BARS + BAR + n * 8, &[0; 4]);
    }
    d.b.door.write(Space::MEMORY, BARS + BAR + 0x600, &[0; 4]);
}
fn ne2k(d: &mut Driver, _: &Places) {
    let all = [
        (0, 0x21), (0xe, 0x49), (0xa, 0), (0xb, 0), (0xc, 0x1c), (0xd, 0), (1, 0x46), (3, 0x46), (2, 0x80), (7, 0xff), (0xf, 0x3f),
        (0, 0x61), (7, 0x47), (0, 0x22), (4, 0x40), (5, 100), (6, 0), (0, 0x26),
    ];
    for (at, v) in all {
        d.set(at, &[v]);
    }
}

fn packets() -> Vec<Vec<u8>> {
    vec![packet([0xff; 6], 100), tcp([0xff; 6], [1, 2], 700), packet([0xff; 6], 1514)]
}

/// What the rest of these tests stand on: with all in its place each one sends, and takes.
#[test]
fn each_one_works() {
    for card in &CARDS {
        let mut d = Driver::new(card);
        d.begin(&RIGHT);
        let before = d.memory();
        assert!(d.b.come(&packets()), "{}: it hears", card.name);
        assert!(d.b.sent().is_some(), "{}: it sends", card.name);
        d.b.wait(1_000_000);
        assert!(card.name == "ne2k_pci" || d.memory() != before, "{}: what comes arrives", card.name);
    }
}

/// Rules 1 and 2: what a device writes is for the memory. The registers of others see nothing, and its own are as those of one that was told of a place where there is nobody.
#[test]
fn registers_are_no_memory() {
    for card in &CARDS {
        for thing in 0..5 {
            let of = |to: u64| {
                let mut w = RIGHT;
                *[&mut w.shared, &mut w.goes, &mut w.comes, &mut w.data, &mut w.message][thing] = to;
                let mut d = Driver::new(card);
                d.begin(&w);
                d.works(&packets());
                let hears = d.b.come(&packets());
                d.b.wait(1_000_000);
                (d.look(), d.memory(), hears, d.visits.load(Ordering::Relaxed))
            };
            let nobody = of(NOBODY);
            for to in [OTHER, BARS] {
                let seen = of(to);
                assert_eq!(seen.3, 0, "{}, {thing}: registers of others", card.name);
                assert_eq!((seen.2, seen.0.len()), (nobody.2, nobody.0.len()));
                for (n, (a, b)) in seen.0.iter().zip(&nobody.0).enumerate() {
                    // A register that has the address itself is another one. One of bytes shows only its highest part.
                    let apart = if card.seen.1 == 1 { APART >> 24 } else if card.seen.1 == 2 { APART >> 16 } else { APART };
                    assert_eq!(a & !apart, b & !apart, "{}, {thing} at {to:x}: its register {:x}", card.name, n * card.seen.1);
                }
            }
            // At the edge: a piece of it is there, and the rest is not.
            for back in [1, 4, 8, 15, 16, 100] {
                of(RAM - back);
            }
            of(0);
            of(0xffff_fff0);
        }
    }
}

/// Rule 3: an answer to what was asked before a reset, before going to another machine, or by one that is no longer there, does nothing.
#[test]
fn answers_that_come_too_late() {
    for card in &CARDS {
        for how in 0..6 {
            let of = |late: bool| {
                let mut d = Driver::new(card);
                d.begin(&RIGHT);
                let asked: Vec<(Token, bool)> = d.b.end.0.lock().unwrap().asked.iter().map(|(t, r)| (*t, matches!(r, Request::Hear { .. }))).collect();
                assert!(asked.len() >= 2, "{}: it hears and it sends", card.name);
                let slot = d.slot();
                match how {
                    0 => d.b.machine.reset(&slot, Reset::Bus),
                    1 => d.b.machine.reset_all(Reset::Machine),
                    2 => (card.reset)(&mut d),
                    3 => {
                        let state = d.b.machine.take_one(&slot);
                        d.b.machine.put_one(&slot, &state).unwrap();
                    }
                    // Without leave to use the memory.
                    4 => d.b.configure(config::COMMAND, 3),
                    _ => d.b.machine.remove(&slot),
                }
                let now: Vec<Token> = d.b.end.0.lock().unwrap().asked.iter().map(|a| a.0).collect();
                assert!(how != 5 || now.is_empty(), "{}: it is not there, and still asks", card.name);
                for (token, hears) in asked.into_iter().filter(|(t, _)| late && !now.contains(t)) {
                    let answer = if hears { Answer::Packets(packets().iter().map(|p| Packet { bytes: p[..].into(), work: Work::default() }).collect()) } else { Answer::Done };
                    d.b.back.answer(token, answer);
                }
                d.b.wait(1_000_000);
                let seen = if how == 5 { Vec::new() } else { d.look() };
                (seen, d.memory())
            };
            assert!(of(true) == of(false), "{}, {how}: a late answer did something", card.name);
        }
    }
}

/// Rule 6: what a header says of the length is not believed, neither in what comes nor in what goes.
#[test]
fn headers_that_lie() {
    let mut all = Vec::new();
    for data in [0, 1, 700] {
        let whole = tcp([0xff; 6], [1, 2], data);
        // The length of the packet, of its first header, and of the second one.
        for says in [0, 1, 19, 20, 21, 39, 40, data + 39, data + 40, data + 41, 1500, 0x7fff, 0x8000, 0xffff] {
            let mut p = whole.clone();
            p[16..18].copy_from_slice(&(says as u16).to_be_bytes());
            all.push(p);
        }
        for n in 0..16 {
            let mut p = whole.clone();
            p[14] = 0x40 | n;
            all.push(p.clone());
            p[14] = 0x45;
            p[46] = n << 4;
            all.push(p.clone());
            // Fragments, of the first and of another.
            p[20..22].copy_from_slice(&(u16::from(n) << 12 | u16::from(n)).to_be_bytes());
            all.push(p);
        }
        all.extend((1..=whole.len().min(80)).map(|n| whole[..n].to_vec()));
        // The same as if it were of IPv6, with headers after headers.
        for next in [0, 6, 17, 43, 44, 50, 51, 60, 132, 135] {
            for says in [0, 1, 7, 8, 40, 0xffff] {
                let mut p = whole.clone();
                p[12..15].copy_from_slice(&[0x86, 0xdd, 0x60]);
                p[18..20].copy_from_slice(&(says as u16).to_be_bytes());
                p[20] = next;
                all.push(p);
            }
        }
    }
    for card in &CARDS {
        let mut d = Driver::new(card);
        // All the sums that it knows.
        for some in all.chunks(4) {
            d.begin(&RIGHT);
            if card.bar == Some(0) && card.name != "eepro100" {
                d.long(0x5000, 0x3b00);
            }
            for (n, p) in some.iter().enumerate() {
                d.b.put(RIGHT.data + 0x800 * n as u64, p);
            }
            d.works(some);
        }
    }
}

/// Rules 7 and 8: every number that the guest gives, in the memory and in the registers, is now and then one that cannot be.
#[test]
fn numbers_that_cannot_be() {
    for (n, card) in CARDS.iter().enumerate() {
        for seed in 1..=60 {
            let mut d = Driver::new(card);
            d.chance = Some(Chance((seed * 0x9e37_79b9u64) << 7 | (n as u64 + 1)));
            for _ in 0..3 {
                d.begin(&RIGHT);
                d.works(&packets());
            }
            d.look();
        }
    }
}

/// Rule 9: for one thing that it is told, or one packet, a card reads each byte of the memory once, and works with what it read.
#[test]
fn each_thing_is_read_once() {
    // These two look first at whose a descriptor is, then take a copy of it whole, and use only that; and one that waits for more is looked at again. Everything else that they read is counted.
    let looks_again = |card: &str, at: u64| match card {
        "pcnet" | "vmxnet3" => (RIGHT.goes..RIGHT.goes + 0x2000).contains(&at),
        _ => false,
    };
    let mut all = Vec::new();
    for card in &CARDS {
        let mut d = Driver::new(card);
        for _ in 0..4 {
            d.begin(&RIGHT);
            // Not all in one step, which is many things.
            d.b.come(&packets());
            for _ in 0..200 {
                d.b.wait(1_000);
                d.b.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done);
            }
        }
        all.extend(d.b.twice.lock().unwrap().iter().filter(|(at, _)| !looks_again(card.name, *at)).map(|(at, n)| format!("{}: {at:#x}, {n} times", card.name)));
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// The same: somebody else changes what the guest left, all the time.
#[test]
fn memory_that_changes_by_itself() {
    for (n, card) in CARDS.iter().enumerate() {
        let mut d = Driver::new(card);
        let (memory, ends) = (d.b.machine.memory(), AtomicBool::new(false));
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut c = Chance(77 + n as u64);
                while !ends.load(Ordering::Relaxed) {
                    let at = 0x1000 + 4 * c.below(0xa000 / 4);
                    let mut was = [0; 4];
                    memory.read(at, &mut was).unwrap();
                    memory.write(at, &c.number().to_le_bytes()).unwrap();
                    std::hint::spin_loop();
                    memory.write(at, &was).unwrap();
                }
            });
            // The other one ends also if this one breaks.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for _ in 0..150 {
                    d.begin(&RIGHT);
                    d.works(&packets());
                }
            }));
            ends.store(true, Ordering::Relaxed);
            assert!(r.is_ok(), "{}", card.name);
        });
    }
}

/// Rule 13: with a cable that never answers, asking more and more does not make anything grow.
#[test]
fn nothing_grows() {
    for card in &CARDS {
        let mut d = Driver::new(card);
        let slot = d.slot();
        let mut size = 0;
        for n in 0..500 {
            (card.begin)(&mut d, &RIGHT);
            if n == 20 {
                size = d.b.machine.take_one(&slot).len();
            }
        }
        d.b.wait(20_000_000);
        assert!(d.b.end.0.lock().unwrap().asked.len() <= 3, "{}: one that sends, one that hears, one for the cable", card.name);
        assert!(d.b.machine.take_one(&slot).len() <= size + 2 * 1514, "{}", card.name);
    }
}
