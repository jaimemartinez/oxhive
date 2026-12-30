// Own
use super::*;
use std::sync::{Arc, Mutex};

const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const RAM: u64 = 0x40000;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Emc>(&MAC);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Emc>(&MAC, &[include_str!("states/1.hex")]);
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
    end: End,
    back: Back,
}
const AT: u64 = 0x8000_0000;

impl Bench {
    fn new() -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: RAM, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("n", Made::of::<Emc>(MAC).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, AT)));
        let end = End::default();
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset_all(Reset::On);
        Bench { machine, slot, end, back: back.unwrap() }
    }
    fn set(&self, at: u64, value: u32) {
        self.machine.door().write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn get(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.machine.door().read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn put(&self, at: u64, words: [u32; 4]) {
        (0..).step_by(4).zip(words).for_each(|(n, w)| self.machine.memory().store_u32(at + n, w).unwrap());
    }
    fn long(&self, at: u64) -> u32 {
        self.machine.memory().load_u32(at).unwrap()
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
    fn sent(&self) -> Option<Vec<u8>> {
        match self.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done)? {
            Request::Transmit { bytes: Frame::Own(bytes), .. } => Some(bytes.to_vec()),
            _ => None,
        }
    }
    fn come(&self, p: &[u8]) -> bool {
        let p = Packet { bytes: p.into(), work: Work::default() };
        self.answer(|r| matches!(r, Request::Hear { .. }), Answer::Packets(vec![p].into())).is_some()
    }
    fn lines(&self) -> (bool, bool) {
        (self.slot.holds().0[0], self.slot.holds().0[1])
    }
}
fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = to.to_vec();
    p.extend((6..len).map(|n| n as u8));
    p
}

#[test]
fn what_it_is_after_a_reset() {
    let b = Bench::new();
    let all: Vec<_> = (0..0x100).step_by(4).map(|at| (at, b.get(at))).filter(|(_, v)| *v != 0).collect();
    assert_eq!(all, [(8, 0x0200_0000), (0xc, 0x1_0000), (0x88, 0xffff_fffc), (0x8c, 0xffff_fffc), (0x98, 0x90_0000), (0x9c, 0x101), (0xa8, 0x800), (0xb8, 0x7fff)]);
    b.set(8, 5);
    b.set(0x98, u32::MAX);
    b.set(0x90, 1 << 24 | 3 << 20 | 1);
    assert_eq!((b.get(8), b.get(0x98), b.get(0x90)), (0x0200_0000, 0x90_0000, 3 << 20));
}

#[test]
fn two_packets_go_in_the_call_that_asks() {
    let b = Bench::new();
    b.machine.memory().write(0x2001, &packet([9; 6], 20)).unwrap();
    b.put(0x1000, [1 << 31 | 1, 0x2001, 20, 0x1010]);
    b.put(0x1010, [1 << 31 | 4, 0x2001, 20, 0x1023]);
    b.set(0x88, 0x1003);
    b.set(0xac, 1 << 23 | 1 << 18 | 1 << 16);
    b.set(0x90, 1 << 8);
    assert_eq!((b.get(0xcc), b.get(0xb0)), (0x1000, 0));
    b.set(0xa0, 1);
    assert_eq!((b.get(0xb0), b.get(0xcc), b.get(0xd0), b.lines()), (1 << 23 | 1 << 18 | 1 << 16, 0x1020, 0x2001, (true, false)));
    assert_eq!([0x1000, 0x1008, 0x1010, 0x1018].map(|at| b.long(at)), [1, 1 << 19 | 20, 4, 1 << 19 | 1 << 16 | 20]);
    // The first one filled, and the second one when that has gone.
    let mut first = packet([9; 6], 20);
    assert_eq!(b.end.0.lock().unwrap().iter().filter(|(_, r)| matches!(r, Request::Transmit { .. })).count(), 1);
    let whole = b.sent().unwrap();
    assert_eq!(b.sent(), Some(first.clone()));
    first.resize(64, 0);
    assert_eq!((whole, b.sent()), (first, None));
    // The sum comes back while there is a cause.
    b.set(0xb0, 1 << 16);
    assert!(b.lines().0);
    b.set(0xb0, 1 << 23 | 1 << 18);
    assert_eq!((b.get(0xb0), b.lines().0), (0, false));
    b.set(0x90, 0);
    assert_eq!(b.get(0xb4), 1 << 11);
}

#[test]
fn it_takes_what_its_filter_lets() {
    let b = Bench::new();
    for n in 0..8 {
        b.put(0x1000 + 16 * n, [2 << 30, 0x4000 + 0x1000 * n as u32, 0, 0x1010 + 16 * n as u32]);
    }
    b.set(0x8c, 0x1000);
    b.set(4, 1);
    b.set(0, 1 << 4);
    b.set(0xac, 1 << 4 | 1);
    assert!(!b.come(&packet(MAC, 100)));
    b.set(0x90, 1);
    assert!(b.come(&packet(MAC, 100)));
    assert_eq!((b.get(0xb0), b.lines(), b.get(0xd4), b.get(0xd8)), (1 << 9 | 1 << 4 | 1, (false, true), 0x1010, 0x4000));
    assert_eq!(b.long(0x1000), 1 << 20 | 1 << 16 | 104);
    let mut got = vec![0; 104];
    b.machine.memory().read(0x4000, &mut got).unwrap();
    assert_eq!((&got[..100], &got[100..]), (&packet(MAC, 100)[..], &(!crc(&packet(MAC, 100))).to_le_bytes()[..]));
    // Which ones it takes with each filter: ours, of another one, of several, of all.
    for (filter, lets) in [(0x10, [true, false, false, false]), (0, [false; 4]), (1, [true, true, false, false]), (2, [false, false, true, false]), (4, [false, false, false, true]), (0x18, [false, true, true, true])] {
        b.set(0, filter);
        for (to, lets) in [MAC, [2, 0, 0, 0, 0, 9], [1, 0, 0, 0, 0, 9], [0xff; 6]].into_iter().zip(lets) {
            b.put(0x1000, [2 << 30, 0x4000, 0, 0x1000]);
            b.set(0x90, 0);
            b.set(0x90, 1);
            b.set(0xb0, u32::MAX);
            assert!(b.come(&packet(to, 64)));
            assert_eq!(b.get(0xb0) & 1 << 4 != 0, lets, "{filter:#x} {to:?}");
        }
    }
    // Long ones.
    b.set(0, 1);
    for (mode, len, state, result) in [(1, 1515, 1 << 9 | 1 << 3, 0), (3, 1515, 1 << 9 | 1 << 4 | 1, 3 << 19 | 1 << 16 | 1519), (0x23, 1514, 1 << 9 | 1 << 4 | 1, 1 << 20 | 1 << 16 | 1514), (3, 2045, 1 << 9 | 1 << 8, 0)] {
        b.put(0x1000, [2 << 30, 0x4000, 0, 0x1000]);
        b.set(0x90, 0);
        b.set(0x90, mode);
        b.set(0xb0, u32::MAX);
        assert!(b.come(&packet(MAC, len)));
        assert_eq!((b.get(0xb0), b.long(0x1000)), (state, if result == 0 { 2 << 30 } else { result }), "{len}");
    }
    // Without a descriptor it stops, until it is asked.
    b.put(0x1000, [0; 4]);
    b.set(0xb0, u32::MAX);
    b.set(0x90, 0);
    b.set(0x90, 1);
    assert!(b.come(&packet(MAC, 64)));
    assert_eq!(b.get(0xb0), 1 << 9 | 1 << 10);
    assert!(!b.come(&packet(MAC, 64)));
    b.set(0xa4, 1);
    assert!(b.come(&packet(MAC, 64)));
}

/// Rules 7, 8 and 13: a list that never ends, one over itself, and one where there is no memory.
#[test]
fn a_list_of_the_guest_does_not_hold_the_machine() {
    let b = Bench::new();
    b.set(0x90, 1 << 8);
    // Each one is in the bytes that the one before it gives back.
    let many = RAM / 16;
    for n in 0..many {
        b.put(16 * n, [1 << 31, 0, 0, (16 * (n + 1) % RAM) as u32]);
    }
    b.set(0x90, 0);
    b.set(0x88, 0);
    b.set(0x90, 1 << 8);
    b.set(0xa0, 1);
    assert_eq!(b.get(0xcc), 16 * AT_ONCE as u32);
    b.machine.step(b.machine.clock.now().after(REST * many)).unwrap();
    assert_eq!((b.get(0xcc), b.get(0xb0)), (0, 1 << 23));
    for at in [RAM as u32, RAM as u32 - 4, 0xffff_fffc] {
        b.set(0xb0, u32::MAX);
        b.set(0x90, 0);
        b.set(0x88, at);
        b.set(0x8c, at);
        b.set(0x90, 1 << 8 | 1);
        b.set(0xa0, 1);
        assert_eq!(b.get(0xb0) & 0xff00_0000, 1 << 24, "{at:#x}");
        b.set(0, 1);
        b.come(&packet(MAC, 64));
        assert_eq!(b.get(0xb0) & 1 << 11, 1 << 11);
    }
}
