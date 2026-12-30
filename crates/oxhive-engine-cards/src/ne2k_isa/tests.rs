// Own
use super::*;
use std::sync::{Arc, Mutex};

const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ne2kIsa>(&MAC);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ne2kIsa>(&MAC, &[include_str!("states/1.hex")]);
}

#[derive(Clone, Default)]
struct End(Arc<Mutex<Vec<(Token, Request)>>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().retain(|(t, _)| *t != token);
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    end: End,
    back: Back,
}
const AT: u64 = 0x300;

impl Bench {
    /// Ready to work, with its ring from 0x4600 to 0x8000 and what goes out at 0x4000.
    fn new() -> Bench {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("n", Made::of::<Ne2kIsa>(MAC).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::PORTS, AT)));
        let end = End::default();
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut b = Bench { door: machine.door(), machine, slot, end, back: back.unwrap() };
        for (at, v) in [(0, 0x21), (14, 0x49), (1, 0x46), (2, 0x80), (3, 0x46), (12, 0x04), (15, 0x3f), (7, 0x7f), (4, 0x40)] {
            b.set(at, v);
        }
        b.set(0, 0x61);
        for (n, v) in MAC.into_iter().enumerate() {
            b.set(1 + n as u64, v);
        }
        b.set(7, 0x46);
        b.set(0, 0x22);
        b
    }
    fn set(&mut self, at: u64, v: u8) {
        self.door.write(Space::PORTS, AT + at, &[v]);
    }
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, AT + at, &mut b);
        b[0]
    }
    fn way(&mut self, at: u16, len: u16, order: u8) {
        for (r, v) in [(8, at as u8), (9, (at >> 8) as u8), (10, len as u8), (11, (len >> 8) as u8), (0, order)] {
            self.set(r, v);
        }
    }
    fn put(&mut self, at: u16, bytes: &[u8]) {
        self.way(at, bytes.len() as u16, 0x12);
        for two in bytes.chunks(2) {
            self.door.write(Space::PORTS, AT + 0x10, two);
        }
    }
    fn take(&mut self, at: u16, len: u16) -> Vec<u8> {
        self.way(at, len, 0x0a);
        (0..len / 2)
            .flat_map(|_| {
                let mut b = [0; 2];
                self.door.read(Space::PORTS, AT + 0x10, &mut b);
                b
            })
            .collect()
    }
    fn answer(&self, which: impl Fn(&Request) -> bool, answer: Answer) -> Option<Request> {
        let (token, what) = {
            let mut all = self.end.0.lock().unwrap();
            let n = all.iter().position(|(_, r)| which(r))?;
            all.remove(n)
        };
        self.back.answer(token, answer);
        Some(what)
    }
    fn come(&self, all: &[Vec<u8>]) -> bool {
        let all = all.iter().map(|p| Packet { bytes: p[..].into(), work: Work::default() }).collect();
        self.answer(|r| matches!(r, Request::Hear { .. }), Answer::Packets(all)).is_some()
    }
}
fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = [&to[..], &[2, 0, 0, 0, 0, 9, 0x88, 0xb5]].concat();
    p.extend((14..len).map(|n| n as u8 ^ (n >> 8) as u8));
    p
}

#[test]
fn its_prom_and_a_packet_that_goes() {
    let mut b = Bench::new();
    let prom = b.take(0, 32);
    assert_eq!(prom.iter().step_by(2).copied().collect::<Vec<_>>(), [&MAC[..], &[0; 8], &[0x57; 2]].concat());
    assert_eq!(b.get(7), 0x40);
    b.set(7, 0x40);
    let p = packet([0xff; 6], 100);
    b.put(0x4000, &p);
    b.set(7, 0x40);
    for (at, v) in [(4, 0x40), (5, 100), (6, 0), (0, 0x26)] {
        b.set(at, v);
    }
    assert_eq!((b.get(0), b.get(7)), (0x26, 0), "it is on its way");
    let Some(Request::Transmit { bytes: Frame::Own(sent), .. }) = b.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done) else { panic!() };
    assert_eq!(sent[..], p[..]);
    assert_eq!((b.get(0), b.get(4), b.get(7)), (0x22, 1, 2));
    assert_eq!(b.slot.holds().0, [true]);
    b.set(7, 2);
    assert_eq!(b.slot.holds().0, [false]);
}

/// A guest that reads each one and then moves its boundary: they go around the ring several times, and none is lost.
#[test]
fn packets_that_come_around_the_ring() {
    let mut b = Bench::new();
    b.come(&[packet([2, 0, 0, 0, 0, 7], 90)]);
    assert_eq!(b.get(7), 0, "that one is for another card");
    let all: Vec<_> = (0..96).map(|n| packet(if n % 7 == 0 { [0xff; 6] } else { MAC }, 60 + n * 14)).collect();
    let (mut next, mut read) = (0x46u8, Vec::new());
    let mut given = all.chunks(8);
    loop {
        // It asks for more only when it has given all those of before.
        if let Some(some) = given.clone().next()
            && b.come(some)
        {
            given.next();
        }
        b.set(0, 0x62);
        let current = b.get(7);
        b.set(0, 0x22);
        if next == current {
            // It says that it has seen them, and then others may come.
            b.set(7, 1);
            b.set(0, 0x62);
            let more = b.get(7) != current;
            b.set(0, 0x22);
            if !more {
                break;
            }
            continue;
        }
        let head = b.take(u16::from(next) << 8, 4);
        assert_eq!(head[0] & 1, 1);
        let len = u16::from_le_bytes([head[2], head[3]]) - 4;
        // It goes around by itself.
        let whole = b.take((u16::from(next) << 8) + 4, len.next_multiple_of(2));
        read.push(whole[..usize::from(len)].to_vec());
        next = head[1];
        b.set(3, next);
    }
    assert!(read == all, "{} of {}", read.len(), all.len());
    drop(b.machine);
}

/// One that reads all that there is and then says so finds the next ones after that, with their own notice: none is left in the ring without one.
#[test]
fn none_is_left_without_a_notice() {
    let mut b = Bench::new();
    b.come(&(0..12).map(|n| packet(MAC, 60 + n)).collect::<Vec<_>>());
    let ring = |b: &mut Bench| {
        b.set(0, 0x62);
        let current = b.get(7);
        b.set(0, 0x22);
        current
    };
    assert_eq!((ring(&mut b), b.get(7)), (0x4e, 1));
    // It read them, and more did not come in between.
    b.set(3, 0x4e);
    assert_eq!((ring(&mut b), b.get(7)), (0x4e, 1));
    b.set(7, 1);
    assert_eq!((ring(&mut b), b.get(7)), (0x52, 1));
    // One that only looks at the ring has them too, a little later.
    b.come(&[packet(MAC, 60)]);
    b.set(3, 0x52);
    assert_eq!(ring(&mut b), 0x52);
    b.machine.step(b.machine.clock.now().after(1_000_000)).unwrap();
    assert_eq!(ring(&mut b), 0x53);
}
