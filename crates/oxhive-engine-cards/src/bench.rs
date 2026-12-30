// Own
//! A small machine with one card, for the tests of the cards: its registers, its memory, and a cable whose other end is the test.
use oxhive_engine_base::*;
use oxhive_engine_pci::{Bus, FunctionLines, regs as config};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Seen {
    pub asked: Vec<(Token, Request)>,
    pub pin: bool,
    /// Where each message went, and what it said.
    pub messages: Vec<(u64, u32)>,
}
#[derive(Clone, Default)]
pub struct End(pub Arc<Mutex<Seen>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().asked.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|(t, _)| *t != token);
    }
}
impl Sink for End {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().pin = high;
    }
}

pub struct Bench {
    pub machine: Arc<Machine>,
    pub door: Door,
    pub end: End,
    pub back: Back,
    /// What the card read more than once of the memory because of one thing.
    pub twice: Mutex<Vec<(u64, usize)>>,
}
/// Where its BARs are: each one so much after the one before.
pub const BARS: u64 = 0xe000_0000;
pub const BAR: u64 = 0x10_0000;

impl Bench {
    /// With 256 KiB of memory, the card in its place, and its BARs `memory` where [`BARS`] says.
    pub fn new(card: Made, memory: &[u8]) -> Bench {
        let all = Memory::new(vec![Part { start: 0, len: 0x40000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory: all, held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        let end = End::default();
        let seen = end.clone();
        machine.set_signals(Arc::new(move |at, data| seen.0.lock().unwrap().messages.push((at, data))));
        let slot = machine.add("card", card).unwrap();
        machine.join_sink(&slot, FunctionLines::of(slot.shape()).unwrap().out, Arc::new(end.clone()), 0);
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut b = Bench { door: machine.door(), machine, end, back: back.unwrap(), twice: Mutex::default() };
        for n in memory {
            b.configure(config::BARS + 4 * usize::from(*n), (BARS + BAR * u64::from(*n)) as u32);
        }
        b.configure(config::COMMAND, 6);
        b
    }
    /// The card is always in the slot 3.
    pub fn configure(&mut self, at: usize, value: u32) {
        self.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &value.to_le_bytes());
    }
    pub fn get(&mut self, at: u32) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, BARS + u64::from(at), &mut b);
        u32::from_le_bytes(b)
    }
    pub fn set(&mut self, at: u32, value: u32) {
        let twice = trial::read_twice(|| self.door.write(Space::MEMORY, BARS + u64::from(at), &value.to_le_bytes()));
        self.twice.lock().unwrap().extend(twice);
    }
    pub fn put(&self, at: u64, bytes: &[u8]) {
        self.machine.memory().write(at, bytes).unwrap();
    }
    pub fn take(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
    pub fn long(&self, at: u64) -> u32 {
        self.machine.memory().load_u32(at).unwrap()
    }
    pub fn wait(&self, ns: u64) {
        let twice = trial::read_twice(|| {
            self.machine.step(self.machine.clock.now().after(ns)).unwrap();
        });
        self.twice.lock().unwrap().extend(twice);
    }
    pub fn pin(&self) -> bool {
        self.end.0.lock().unwrap().pin
    }
    /// What each message said, since the last time.
    pub fn messages(&self) -> Vec<u32> {
        std::mem::take(&mut self.end.0.lock().unwrap().messages).into_iter().map(|m| m.1).collect()
    }
    pub fn answer(&self, which: impl Fn(&Request) -> bool, answer: Answer) -> Option<Request> {
        let (token, what) = {
            let mut s = self.end.0.lock().unwrap();
            let n = s.asked.iter().position(|(_, r)| which(r))?;
            s.asked.remove(n)
        };
        let twice = trial::read_twice(|| self.back.answer(token, answer));
        self.twice.lock().unwrap().extend(twice);
        Some(what)
    }
    /// The packet on its way, which then goes.
    pub fn sent(&self) -> Option<Packet> {
        match self.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done)? {
            Request::Transmit { bytes: Frame::Own(bytes), work } => Some(Packet { bytes, work }),
            _ => None,
        }
    }
    /// Whether it wanted them.
    pub fn come(&self, all: &[Vec<u8>]) -> bool {
        let all = all.iter().map(|p| Packet { bytes: p[..].into(), work: Work::default() }).collect();
        self.answer(|r| matches!(r, Request::Hear { .. }), Answer::Packets(all)).is_some()
    }
    pub fn link(&self, up: bool) {
        self.answer(|r| matches!(r, Request::Link { .. }), Answer::Link(up)).unwrap();
    }
}

/// One of no known kind.
pub fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = [&to[..], &[2, 0, 0, 0, 0, 9, 0x88, 0xb5]].concat();
    p.extend((14..len).map(|n| n as u8 ^ (n >> 8) as u8));
    p
}
/// One of TCP over IPv4, with its sums right.
pub fn tcp(to: [u8; 6], ports: [u16; 2], data: usize) -> Vec<u8> {
    use oxhive_engine_net::{heads::Heads, sum};
    let mut p = [&to[..], &[2, 0, 0, 0, 0, 9, 8, 0, 0x45, 0], &(40 + data as u16).to_be_bytes(), &[0, 5, 0, 0, 64, 6, 0, 0, 66, 9, 149, 187, 161, 142, 100, 80]].concat();
    p.extend(ports.iter().flat_map(|n| n.to_be_bytes()));
    p.extend([0, 0, 0, 1, 0, 0, 0, 1, 0x50, 0x18, 1, 0, 0, 0, 0, 0]);
    p.extend((0..data).map(|n| n as u8));
    let ip = Heads::of(&p).ip.unwrap();
    sum::put_v4(&mut p, &ip);
    sum::put_carried(&mut p, &ip);
    p
}
