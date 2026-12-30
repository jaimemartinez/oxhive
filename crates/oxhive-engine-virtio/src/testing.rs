// Own
//! A guest for the tests: a driver of both interfaces and both kinds of queues, a drive of memory that answers when it is told to, and [`Busy`], a device whose guest never leaves it alone.
use crate::agree::{Agreed, Common, Virtio, features};
use crate::mmio::{LEN, Mmio, Setup};
use crate::pci::{self, VirtioPci};
use oxhive_engine_base::*;
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

pub const AT: u64 = 0xfeb0_0000;
pub const MEMORY: u64 = 4 << 20;
/// Where the queues begin, each one with 64 KiB, and where the buffers do.
const RINGS: u64 = 0x10000;
pub const BUFFERS: u64 = 0x100000;

/// A drive in memory.
#[derive(Default)]
pub struct Drive {
    pub bytes: Vec<u8>,
    /// What a power cut would leave of it. Empty if nobody wants to know.
    pub safe: Vec<u8>,
    pub read_only: bool,
    /// It answers only with `Guest::answer`.
    pub slow: bool,
    pub waiting: VecDeque<(Token, Request)>,
    pub flushes: u32,
    /// What it was asked, in its order.
    pub asked: Vec<Request>,
    pub medium: Option<Token>,
    pub change: u64,
    pub fails: bool,
    /// Of a network card: what it hears of each pair, and its cable.
    pub hears: Vec<(Token, u8, packet::Takes)>,
    /// The buffers that are lent for one of those.
    pub lent: Vec<(Token, Pieces, Arc<[u16]>)>,
    pub link: Option<Token>,
    /// Of serial ports, the same: their cables, and those that wait for letters.
    pub links: BTreeMap<u8, Token>,
    pub receives: Vec<(Token, u8, Pieces)>,
    pub told: Vec<Tell>,
    /// Who waits for what a person does.
    pub inputs: Vec<(Token, u8)>,
}

#[derive(Clone)]
pub struct End {
    pub drive: Arc<Mutex<Drive>>,
    pub memory: Memory,
}

impl End {
    fn copy(memory: &Memory, pieces: &Pieces, bytes: &mut [u8], to_guest: bool) {
        let mut at = 0;
        for (p, len) in pieces.iter() {
            let piece = &mut bytes[at..at + *len as usize];
            if to_guest { memory.write(*p, piece).unwrap() } else { memory.read(*p, piece).unwrap() }
            at += piece.len();
        }
    }
    pub fn serve(&self, d: &mut Drive, what: &Request) -> Answer {
        if d.fails {
            return Answer::Failed;
        }
        match what {
            Request::Fill { at, to } => End::copy(&self.memory, to, &mut d.bytes[*at as usize..][..to.len_all() as usize], true),
            Request::Drain { at, from, safe } => {
                let there = *at as usize..*at as usize + from.len_all() as usize;
                End::copy(&self.memory, from, &mut d.bytes[there.clone()], false);
                if *safe && !d.safe.is_empty() {
                    let Drive { bytes, safe, .. } = d;
                    safe[there.clone()].copy_from_slice(&bytes[there]);
                }
            }
            Request::Zero { at, len, .. } | Request::GiveBack { at, len } => d.bytes[*at as usize..][..*len as usize].fill(0),
            Request::Flush => {
                d.flushes += 1;
                if !d.safe.is_empty() {
                    d.safe.copy_from_slice(&d.bytes);
                }
            }
            Request::Leave { .. } => {}
            Request::Lend { queues, .. } if queues.is_empty() => {}
            Request::Of { what, .. } if matches!(**what, Request::Transmit { .. } | Request::Drain { .. } | Request::Send(_)) => {}
            _ => return Answer::Failed,
        }
        Answer::Done
    }
    pub fn medium(d: &Drive) -> Answer {
        Answer::Medium { change: d.change + 1, bytes: Some(d.bytes.len() as u64), read_only: d.read_only }
    }
}

impl Outside for End {
    fn tell(&mut self, what: Tell) {
        self.drive.lock().unwrap().told.push(what);
    }
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut d = self.drive.lock().unwrap();
        if let Request::Medium { seen } = what {
            if seen == d.change + 1 {
                d.medium = Some(token);
                return None;
            }
            return Some(End::medium(&d));
        }
        match &what {
            Request::Input { with } => {
                d.inputs.push((token, *with));
                return None;
            }
            Request::Link { .. } => {
                d.link = Some(token);
                return None;
            }
            Request::Of { drive, what } => match &**what {
                Request::Hear { takes, .. } | Request::Into { takes, .. } => {
                    d.hears.push((token, *drive, *takes));
                    if let Request::Into { pieces, counts, .. } = &**what {
                        d.lent.push((token, pieces.clone(), counts.clone()));
                    }
                    return None;
                }
                Request::Receive { to } => {
                    d.receives.push((token, *drive, to.clone()));
                    return None;
                }
                Request::Link { .. } => {
                    d.links.insert(*drive, token);
                    return None;
                }
                _ => {}
            },
            _ => {}
        }
        d.asked.push(what.clone());
        if d.slow {
            d.waiting.push_back((token, what));
            return None;
        }
        Some(self.serve(&mut d, &what))
    }
    fn forget(&mut self, token: Token) {
        let mut d = self.drive.lock().unwrap();
        d.waiting.retain(|(t, _)| *t != token);
        d.hears.retain(|(t, ..)| *t != token);
        d.lent.retain(|(t, ..)| *t != token);
        d.receives.retain(|(t, ..)| *t != token);
        d.inputs.retain(|(t, _)| *t != token);
        d.links.retain(|_, t| *t != token);
    }
}

/// How a guest speaks with the device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Old,
    New,
    Packed,
    /// The same three in a PCI bus.
    OldPci,
    NewPci,
    PackedPci,
}
pub const WAYS: [Way; 6] = [Way::Old, Way::New, Way::Packed, Way::OldPci, Way::NewPci, Way::PackedPci];
pub const MMIO: [Way; 3] = [Way::Old, Way::New, Way::Packed];
impl Way {
    pub fn old(self) -> bool {
        matches!(self, Way::Old | Way::OldPci)
    }
    pub fn packed(self) -> bool {
        matches!(self, Way::Packed | Way::PackedPci)
    }
    pub fn pci(self) -> bool {
        matches!(self, Way::OldPci | Way::NewPci | Way::PackedPci)
    }
}

pub const SEAT: Seat = Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 3, 0) };
const PORTS: u64 = 0xc000;
/// Where it has its table of messages.
pub const MESSAGES: u64 = 0xfea0_0000;

/// What goes through the registers of the way by memory, as they are in the bus: the space, the address and how many bytes. `None` if there is nothing like it.
fn register(way: Way, at: u64, value: u32) -> Option<(Space, u64, usize)> {
    if way.old() {
        let (at, len) = match at {
            0x10 => (0, 4),
            0x20 => (4, 4),
            0x30 => (0xe, 2),
            0x34 => (0xc, 2),
            0x40 => (8, 4),
            0x50 => (0x10, 2),
            0x60 => (0x13, 1),
            0x70 => (0x12, 1),
            _ => return None,
        };
        return Some((Space::PORTS, PORTS + at, len));
    }
    let (at, len) = match at {
        0x10 => (4, 4),
        0x14 => (0, 4),
        0x20 => (0xc, 4),
        0x24 => (8, 4),
        0x30 => (0x16, 2),
        0x34 | 0x38 => (0x18, 2),
        0x44 => (0x1c, 2),
        0x50 => (0x3000 + 4 * u64::from(value), 2),
        0x60 => (0x1000, 1),
        0x70 => (0x14, 1),
        0x80 | 0x84 | 0x90 | 0x94 | 0xa0 | 0xa4 => (0x20 + (at >> 4 & 3) * 8 + (at & 4), 4),
        0xc0 => (0x3a, 2),
        0xfc => (0x15, 1),
        _ => return None,
    };
    Some((Bus::ROOT.memory(), AT + at, len))
}

/// Where a driver rings: the area, the place in it and how much it writes.
pub fn bell_of(way: Way, queue: u16) -> (&'static str, Place, Size) {
    let Some((_, at, len)) = register(way, 0x50, queue.into()).filter(|_| way.pci()) else { return ("virtio-mmio", Place { area: 0, at: 0x50 }, Size::Four) };
    let (name, from) = if way.old() { ("virtio-pci", PORTS) } else { ("virtio-pci-notify", AT + 0x3000) };
    assert_eq!(len, 2);
    (name, Place { area: 0, at: at - from }, Size::Two)
}

/// One queue, as its driver has it.
#[derive(Clone, Default)]
struct Ring {
    size: u16,
    table: u64,
    driver: u64,
    device: u64,
    free: Vec<u16>,
    /// The places of each buffer that is out, by its number.
    out: Vec<Vec<u16>>,
    next: u16,
    turn: bool,
    used: u16,
    used_turn: bool,
}

pub struct Guest {
    pub machine: Arc<Machine>,
    pub slot: Arc<Slot>,
    pub door: Door,
    pub memory: Memory,
    pub end: End,
    back: Back,
    way: Way,
    /// The guest says when it wants to be told, and how many times it was.
    pub events: bool,
    rings: Vec<Ring>,
    /// The device is told that one of the parts of its queues is there: the table, that of the driver, that of the device, or the tables apart.
    pub elsewhere: Option<(usize, u64)>,
    /// Buffers begin here.
    pub room: u64,
}

pub fn made<D: Virtio>(way: Way, device: D::Setup) -> Setup<D::Setup> {
    Setup { legacy: way.old(), common: Common { packed: way.packed(), ..Common::default() }, device }
}
pub fn made_pci<S>(way: Way, device: S) -> (Seat, pci::Setup<S>) {
    let common = Common { packed: way.packed(), ..Common::default() };
    (SEAT, pci::Setup { modern: true, old: Some(true), messages: None, page_per_queue: false, common, device })
}

impl Guest {
    pub fn new<D: Virtio>(way: Way, setup: D::Setup, drive: Drive) -> Guest {
        let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
        Guest::of::<D>(way, setup, Arc::new(Mutex::new(drive)), memory)
    }
    fn of<D: Virtio>(way: Way, setup: D::Setup, drive: Arc<Mutex<Drive>>, memory: Memory) -> Guest {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let device = if way.pci() { Made::of::<Pci<VirtioPci<D, 1>>>(made_pci(way, setup)) } else { Made::of::<Mmio<D>>(made::<D>(way, setup)) };
        let slot = machine.add("virtio", device.unwrap()).unwrap();
        if !way.pci() {
            machine.place(&slot, 0, Some((Space::MEMORY, AT)));
        }
        let end = End { drive, memory: memory.clone() };
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut g = Guest { door: machine.door(), machine, slot, memory, end, back: back.unwrap(), way, events: true, rings: Vec::new(), elsewhere: None, room: BUFFERS };
        g.place();
        g
    }
    /// In the bus, what the firmware does after a reset of the machine.
    pub fn place(&mut self) {
        if self.way.pci() {
            for (at, value) in [(0x10, PORTS as u32), (0x14, MESSAGES as u32), (0x20, AT as u32), (0x24, 0), (4, 7)] {
                self.set_seen(at, value);
            }
        }
    }
    /// The same guest goes on with another engine, that has only its memory and the state.
    pub fn moved<D: Virtio>(self, setup: D::Setup) -> Guest {
        let state = self.machine.take();
        {
            let mut d = self.end.drive.lock().unwrap();
            d.waiting.clear();
            d.hears.clear();
            d.lent.clear();
            d.receives.clear();
            d.inputs.clear();
            d.links.clear();
        }
        let new = Guest::of::<D>(self.way, setup, self.end.drive.clone(), self.memory.clone());
        new.machine.put(&state).unwrap();
        Guest { rings: self.rings, room: self.room, events: self.events, ..new }
    }

    /// What is seen of it in the bus, 4 bytes from there on.
    pub fn seen(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &mut b);
        u32::from_le_bytes(b)
    }
    pub fn set_seen(&mut self, at: u64, value: u32) {
        self.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &value.to_le_bytes());
    }
    /// A register, as they are called by memory.
    pub fn read(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        if self.way.pci() {
            return match at {
                0 => 0x7472_6976,
                4 => if self.way.old() { 1 } else { 2 },
                8 => self.seen(0x2c) >> 16,
                _ => {
                    let Some((space, to, len)) = register(self.way, at, 0) else { return 0 };
                    self.door.read(space, to, &mut b[..len]);
                    // The bit that nobody should take.
                    u32::from_le_bytes(b) & !if at == 0x10 && self.way.old() { 1 << 30 } else { 0 }
                }
            };
        }
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    pub fn write(&mut self, at: u64, value: u32) {
        if self.way.pci() {
            if let Some((space, to, len)) = register(self.way, at, value) {
                self.door.write(space, to, &value.to_le_bytes()[..len]);
            }
            return;
        }
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    pub fn config(&mut self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        let (space, from) = self.config_at();
        self.door.read(space, from + at, &mut b);
        b
    }
    pub fn set_config(&mut self, at: u64, bytes: &[u8]) {
        let (space, from) = self.config_at();
        self.door.write(space, from + at, bytes);
    }
    fn config_at(&self) -> (Space, u64) {
        match (self.way.pci(), self.way.old()) {
            (false, _) => (Space::MEMORY, AT + 0x100),
            (true, true) => (Space::PORTS, PORTS + 20),
            (true, false) => (Bus::ROOT.memory(), AT + 0x2000),
        }
    }
    pub fn offers(&mut self) -> u64 {
        // The old interface has only one half in a PCI bus.
        self.write(0x14, 1);
        let high = if self.way == Way::OldPci { 0 } else { self.read(0x10) };
        self.write(0x14, 0);
        u64::from(high) << 32 | u64::from(self.read(0x10))
    }

    /// Everything until the device works, without the features of `without`.
    pub fn start(&mut self, without: u64) -> Agreed {
        assert_eq!((self.read(0), self.read(4)), (0x7472_6976, if self.way.old() { 1 } else { 2 }));
        self.write(0x70, 0);
        self.write(0x70, 1);
        self.write(0x70, 3);
        let mut takes = self.offers() & !without;
        if !self.events {
            takes &= !features::EVENT;
        }
        // The old way of being told also with an empty queue would hide whether the rest is right.
        takes &= !features::NOTIFY_ON_EMPTY;
        for (which, half) in [(0, takes as u32), (1, (takes >> 32) as u32)] {
            if which == 0 || !self.way.old() {
                self.write(0x24, which);
                self.write(0x20, half);
            }
        }
        if !self.way.old() {
            self.write(0x70, 0xb);
            assert_eq!(self.read(0x70), 0xb, "it takes what it offered");
        } else {
            self.write(0x28, 4096);
        }
        self.rings.clear();
        for n in 0.. {
            self.write(0x30, n);
            let size = self.read(0x34) as u16;
            if size == 0 {
                break;
            }
            self.write(0x38, size.into());
            self.rings.push(Ring::default());
            self.open(n, size);
        }
        self.write(0x70, if self.way.old() { 7 } else { 0xf });
        Agreed(takes)
    }
    /// Gives a queue that is empty.
    pub fn open(&mut self, n: u32, size: u16) {
        let table = RINGS + u64::from(n) * 0x10000;
        let old = self.way.old();
        let driver = table + 16 * u64::from(size);
        let device = if old { (driver + 6 + 2 * u64::from(size)).next_multiple_of(4096) } else { table + 0x8000 };
        self.memory.write(table, &vec![0; 0x10000]).unwrap();
        self.rings[n as usize] =
            Ring { size, table, driver, device, free: (0..size).rev().collect(), out: vec![Vec::new(); size.into()], turn: true, used_turn: true, ..Ring::default() };
        self.write(0x30, n);
        self.write(0x38, size.into());
        if old {
            self.write(0x3c, 4096);
            let table = self.elsewhere.filter(|e| e.0 < 3).map_or(table, |e| e.1);
            self.write(0x40, (table / 4096) as u32);
        } else {
            for (which, (at, to)) in [(0x80, table), (0x90, driver), (0xa0, device)].into_iter().enumerate() {
                let to = self.elsewhere.filter(|e| e.0 == which).map_or(to, |e| e.1);
                self.write(at, to as u32);
                self.write(at + 4, (to >> 32) as u32);
            }
            self.write(0x44, 1);
            assert_eq!(self.read(0x44), 1);
        }
    }

    pub fn queues(&self) -> usize {
        self.rings.len()
    }
    /// Where the table of a queue is, and what each one writes.
    pub fn rings(&self, n: usize) -> [u64; 3] {
        let r = &self.rings[n];
        [r.table, r.driver, r.device]
    }
    /// Room of its own in the memory of the guest.
    pub fn room(&mut self, len: usize) -> u64 {
        let at = self.room;
        self.room += (len as u64).next_multiple_of(64) + 64;
        assert!(self.room < MEMORY);
        at
    }
    /// Puts a buffer in a queue without ringing, and says its number. With `apart`, its pieces are in a table of their own.
    pub fn put(&mut self, n: usize, pieces: &[(u64, u32, bool)], apart: bool) -> u16 {
        let packed = self.way.packed();
        let table = if apart { self.room(16 * pieces.len()) } else { 0 };
        let descriptor = |at: u64, len: u32, flags: u16, other: u16| {
            let [a, b] = if packed { [other, flags] } else { [flags, other] };
            (u128::from(at) | u128::from(len) << 64 | u128::from(a) << 96 | u128::from(b) << 112).to_le_bytes()
        };
        let list: Vec<(u64, u32, u16)> = if apart {
            for (i, (at, len, write)) in pieces.iter().enumerate() {
                let goes_on = i + 1 < pieces.len() && !packed;
                let d = descriptor(*at, *len, if *write { 2 } else { 0 } | u16::from(goes_on), if goes_on { i as u16 + 1 } else { 0 });
                self.memory.write(table + 16 * i as u64, &d).unwrap();
            }
            vec![(self.elsewhere.filter(|e| e.0 == 3).map_or(table, |e| e.1), 16 * pieces.len() as u32, 4)]
        } else {
            pieces.iter().map(|(at, len, write)| (*at, *len, if *write { 2 } else { 0 })).collect()
        };
        let r = &mut self.rings[n];
        assert!(list.len() <= r.free.len(), "the test puts more than there is room for");
        let places: Vec<u16> = list.iter().map(|_| r.free.pop().unwrap()).collect();
        let id = places[0];
        let last = list.len() - 1;
        if packed {
            let first = (r.next, r.turn);
            let mut head = 0;
            for (i, (at, len, flags)) in list.iter().enumerate() {
                let own = if r.turn { 1 << 7 } else { 1 << 15 };
                let flags = flags | own | u16::from(i < last);
                let d = descriptor(*at, *len, flags, id);
                let to = r.table + 16 * u64::from(r.next);
                self.memory.write(to, &d[..14]).unwrap();
                if i == 0 { head = flags } else { self.memory.store_u16(to + 14, flags).unwrap() }
                r.next += 1;
                if r.next == r.size {
                    (r.next, r.turn) = (0, !r.turn);
                }
            }
            self.memory.store_u16(r.table + 16 * u64::from(first.0) + 14, head).unwrap();
        } else {
            for (i, (at, len, flags)) in list.iter().enumerate() {
                let next = places.get(i + 1).copied();
                let d = descriptor(*at, *len, flags | u16::from(next.is_some()), next.unwrap_or(0));
                self.memory.write(r.table + 16 * u64::from(places[i]), &d).unwrap();
            }
            self.memory.store_u16(r.driver + 4 + 2 * u64::from(r.next % r.size), id).unwrap();
            r.next = r.next.wrapping_add(1);
            self.memory.store_u16(r.driver + 2, r.next).unwrap();
        }
        r.out[usize::from(id)] = places;
        id
    }
    pub fn ring(&mut self, n: usize) {
        self.write(0x50, n as u32);
    }
    /// Whether the device wants to be told of the next buffer.
    pub fn listens(&self, n: usize) -> bool {
        let r = &self.rings[n];
        let word = |at: u64| self.memory.load_u16(at).unwrap();
        match (self.way.packed(), self.events) {
            (true, _) => match word(r.device + 2) {
                0 => true,
                1 => false,
                _ => word(r.device) == r.next | u16::from(r.turn) << 15,
            },
            (false, true) => word(r.device + 4 + 8 * u64::from(r.size)) == r.next,
            (false, false) => word(r.device) & 1 == 0,
        }
    }
    /// Those that came back, with how many bytes were written. The guest wants to be told of the next one.
    pub fn back(&mut self, n: usize) -> Vec<(u16, u32)> {
        let mut out = Vec::new();
        let r = &mut self.rings[n];
        loop {
            let at = if self.way.packed() {
                let at = r.table + 16 * u64::from(r.used);
                let flags = self.memory.load_u16(at + 14).unwrap();
                if [flags & 1 << 7 != 0, flags & 1 << 15 != 0] != [r.used_turn; 2] {
                    break;
                }
                at + 8
            } else {
                if self.memory.load_u16(r.device + 2).unwrap() == r.used {
                    break;
                }
                r.device + 4 + 8 * u64::from(r.used % r.size)
            };
            let mut b = [0; 8];
            self.memory.read(at, &mut b).unwrap();
            let [x, y] = [0, 4].map(|n| u32::from_le_bytes(b[n..n + 4].try_into().unwrap()));
            let (id, len) = if self.way.packed() { (y as u16, x) } else { (x as u16, y) };
            let places = std::mem::take(&mut r.out[usize::from(id)]);
            assert!(!places.is_empty(), "{id} came back and was not out");
            if self.way.packed() {
                r.used += places.len() as u16;
                if r.used >= r.size {
                    (r.used, r.used_turn) = (r.used - r.size, !r.used_turn);
                }
            } else {
                r.used = r.used.wrapping_add(1);
            }
            r.free.extend(places);
            out.push((id, len));
        }
        if self.events {
            if self.way.packed() {
                self.memory.store_u16(r.driver, r.used | u16::from(r.used_turn) << 15).unwrap();
                self.memory.store_u16(r.driver + 2, 2).unwrap();
            } else {
                self.memory.store_u16(r.driver + 4 + 2 * u64::from(r.size), r.used).unwrap();
            }
        }
        out
    }
    /// Why it interrupts, and that it was seen.
    pub fn interrupted(&mut self) -> u32 {
        let line = self.slot.holds().0.first() == Some(&true);
        let why = self.read(0x60);
        assert_eq!(line, why != 0, "the line goes with the register");
        self.write(0x64, why);
        why
    }

    /// The drive does the `n`-th of what it was asked.
    pub fn answer(&mut self, n: usize) {
        let (token, answer) = {
            let mut d = self.end.drive.lock().unwrap();
            let (token, what) = d.waiting.remove(n).unwrap();
            (token, self.end.serve(&mut d, &what))
        };
        self.back.answer(token, answer);
    }
    pub fn waiting(&self) -> usize {
        self.end.drive.lock().unwrap().waiting.len()
    }
    /// What a network card asked is answered.
    pub fn tell(&mut self, token: Token, answer: Answer) {
        self.back.answer(token, answer);
    }
    /// What it said since the last time.
    pub fn told(&self) -> Vec<Tell> {
        std::mem::take(&mut self.end.drive.lock().unwrap().told)
    }
    /// Somebody of the engine says something to it.
    pub fn say(&mut self, line: u16, data: u64) {
        self.machine.message(&self.slot, line, 0, data);
    }
    /// The drive is another one now.
    pub fn changed(&mut self, bytes: usize) {
        let (token, answer) = {
            let mut d = self.end.drive.lock().unwrap();
            d.bytes.resize(bytes, 0);
            d.change += 1;
            (d.medium.take().unwrap(), End::medium(&d))
        };
        self.back.answer(token, answer);
    }
}

/// For the laws: a device whose queues are always given, and a guest that puts something in them each time that somebody rings, well made or not. What it puts comes from the two numbers of the message.
pub struct Busy<D: Virtio> {
    inside: Mmio<D>,
    way: Way,
}

const SIZE: u16 = 8;

impl<D: Virtio> Busy<D> {
    fn queues(&self) -> u16 {
        self.inside.core.queues()
    }
    fn table(n: u16) -> u64 {
        0x1000 + u64::from(n % 8) * 0x400
    }
    fn begin(&mut self, cx: &mut Cx<'_>) {
        let mut w = |at: u64, value: u32| self.inside.write(Place { area: 0, at }, Size::Four, value.into(), cx);
        w(0x70, 3);
        let offers = D::new_offers(self.way);
        w(0x24, 0);
        w(0x20, offers as u32);
        w(0x24, 1);
        w(0x20, (offers >> 32) as u32);
        w(0x70, 0xb);
        w(0x28, 1024);
        w(0x3c, 256);
        // As a driver does: nothing of before is in its queues.
        for n in 0..8 {
            let _ = cx.memory().write(Busy::<D>::table(n), &[0; 0x400]);
        }
        for n in 0..self.inside.core.queues() {
            let mut w = |at: u64, value: u32| self.inside.write(Place { area: 0, at }, Size::Four, value.into(), cx);
            w(0x30, n.into());
            w(0x38, SIZE.into());
            if self.way == Way::Old {
                w(0x40, (Busy::<D>::table(n) / 1024) as u32);
            } else {
                for (at, to) in [(0x80, 0), (0x90, 0x100), (0xa0, 0x200)] {
                    w(at, Busy::<D>::table(n) as u32 + to);
                }
                w(0x44, 1);
            }
        }
        self.inside.write(Place { area: 0, at: 0x70 }, Size::Four, 0xf, cx);
    }
    fn fill(&self, n: u16, a: u64, b: u64, cx: &mut Cx<'_>) {
        let Some(q) = self.inside.core.queue(n).filter(|q| q.ready) else { return };
        let (next, turn) = q.next();
        let m = cx.memory();
        let size = q.size.max(1);
        let count = 1 + a % 3;
        let odd = a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ b.wrapping_mul(0x5851_f42d_4c95_7f2d);
        for i in 0..count {
            let r = odd.rotate_left(i as u32 * 21);
            // One of every so many is made badly.
            let (at, len) = if r.is_multiple_of(61) { (r, r as u32) } else { (0x4000 + (r >> 8) % 0x8000, [16, 512, 1, 20, 17, 1024][(r >> 30) as usize % 6]) };
            let len = if i == 0 && !r.is_multiple_of(7) { 16 } else { len };
            let last = i + 1 == count;
            let write = if r.is_multiple_of(59) { r >> 40 & 1 == 1 } else { last || i > 0 && r >> 41 & 1 == 1 };
            let mut flags = if write { 2 } else { 0 } | u16::from(!last) | if r.is_multiple_of(53) { 4 } else { 0 };
            let place = (u64::from(next) + i) % u64::from(size);
            let to = q.table.wrapping_add(16 * place);
            if i == 0 {
                let head = u128::from((r >> 12) as u32 % 14) | u128::from((r >> 20) % 64) << 64;
                let _ = m.write(at, &head.to_le_bytes());
            }
            let _ = m.write(to, &at.to_le_bytes());
            let _ = m.write(to + 8, &len.to_le_bytes());
            if self.way == Way::Packed {
                let turn = turn != (u64::from(next) + i >= u64::from(size));
                flags |= if turn { 1 << 7 } else { 1 << 15 };
                let _ = m.write(to + 12, &(next % 8).to_le_bytes());
                let _ = m.write(to + 14, &flags.to_le_bytes());
            } else {
                let _ = m.write(to + 12, &flags.to_le_bytes());
                let _ = m.write(to + 14, &(((place + 1) % u64::from(size)) as u16).to_le_bytes());
            }
        }
        if self.way != Way::Packed {
            let _ = m.write(q.driver.wrapping_add(4 + 2 * u64::from(next % size)), &(next % size).to_le_bytes());
            let _ = m.write(q.driver.wrapping_add(2), &next.wrapping_add(1).to_le_bytes());
        }
    }
}

/// What a device offers when it is new, without the features that only some of the old drivers take.
trait NewOffers {
    fn new_offers(way: Way) -> u64;
}
impl<D: Virtio> NewOffers for D {
    fn new_offers(way: Way) -> u64 {
        let d = D::new(D::setup(&Options::default()).unwrap()).unwrap();
        let common = features::INDIRECT | features::EVENT;
        d.offers(!way.old()) | common | match way {
            Way::Old | Way::OldPci => features::NOTIFY_ON_EMPTY,
            Way::New | Way::NewPci => features::VERSION_1,
            Way::Packed | Way::PackedPci => features::VERSION_1 | features::PACKED,
        }
    }
}

impl<D: Virtio> Device for Busy<D> {
    const NAME: &'static str = D::NAME;
    type Setup = (Way, D::Setup);
    type State = <Mmio<D> as Device>::State;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        Ok((Way::New, D::setup(options)?))
    }
    fn new((way, setup): Self::Setup) -> Result<Self, Refused> {
        Ok(Busy { inside: Mmio::new(made::<D>(way, setup))?, way })
    }
    fn shape(&self) -> Shape {
        self.inside.shape()
    }
    fn state(&mut self) -> &mut Self::State {
        self.inside.state()
    }
    fn keep(&mut self, kept: &mut Self::State) {
        self.inside.keep(kept);
    }
    fn put(&mut self, state: Self::State) {
        self.inside.put(state);
    }
    fn check(&self, state: &Self::State) -> Result<(), Refused> {
        self.inside.check(state)
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.inside.resume(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_>) {
        self.inside.reset(why, cx);
        self.begin(cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_>) -> u64 {
        self.inside.read(place, size, cx)
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_>) {
        self.inside.write(place, size, value, cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_>) {
        if line < self.queues() {
            if self.inside.read(Place { area: 0, at: 0x70 }, Size::Four, cx) & 0x40 != 0 {
                // It broke: its guest begins again.
                self.inside.write(Place { area: 0, at: 0x70 }, Size::Four, 0, cx);
                self.begin(cx);
            }
            self.fill(line, at, data, cx);
        }
        self.inside.message(line, at, data, cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_>) {
        self.inside.due(timer, cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) {
        self.inside.answered(ask, answer, cx);
    }
}

const _: () = assert!(LEN == 0x200);
