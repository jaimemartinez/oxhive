// Own
use super::*;
use std::sync::{Arc, Mutex};

const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const RAM: u64 = 0x40000;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Gmac>(&MAC);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Gmac>(&MAC, &[include_str!("states/1.hex")]);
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
        let slot = machine.add("n", Made::of::<Gmac>(MAC).unwrap()).unwrap();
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
    fn line(&self) -> bool {
        self.slot.holds().0[0]
    }
    fn phy(&self, n: u32, value: Option<u32>) -> u32 {
        if let Some(v) = value {
            self.set(0x14, v);
        }
        self.set(0x10, n << 6 | u32::from(value.is_some()) << 1 | 1);
        assert_eq!(self.get(0x10) & 1, 0);
        self.get(0x14)
    }
}
fn packet(len: usize) -> Vec<u8> {
    (0..len).map(|n| (n * 7) as u8).collect()
}

#[test]
fn what_it_is_after_a_reset() {
    let b = Bench::new();
    let all: Vec<_> = (0..0x1060).step_by(4).map(|at| (at, b.get(at))).filter(|(_, v)| *v != 0).collect();
    let new: Vec<_> = NEW.iter().map(|(n, v)| (4 * *n as u64, *v)).collect();
    assert_eq!(all, new);
    for (n, v) in [(0, 0x1140), (1, 0x790d), (2, 0x362), (15, 0x3000), (31, 0)] {
        assert_eq!(b.phy(n, None), v);
    }
    // The cable goes, and comes back when the guest asks.
    b.answer(|r| matches!(r, Request::Link { .. }), Answer::Link(false)).unwrap();
    assert_eq!(b.phy(1, None), 0x7909);
    b.phy(0, Some(0x9340));
    assert_eq!((b.phy(0, None), b.phy(1, None), b.phy(5, None)), (0x1140, 0x7929, 0));
    b.set(0x20, 5);
    b.set(0x40, 5);
    b.set(0x1000, 1);
    assert_eq!((b.get(0x20), b.get(0x40), b.get(0x1000), b.phy(1, None)), (0x1032, 0x8000_ffff, 0x2_0100, 0x7929));
}

#[test]
fn it_sends_what_comes_in_pieces() {
    let b = Bench::new();
    let p = packet(100);
    b.machine.memory().write(0x2000, &p).unwrap();
    // Two buffers in the first one, that is not chained; then the end of the ring.
    b.put(0x1000, [OWNED, FIRST_PIECE | 20 << 11 | 40, 0x2000, 0x2000 + 40]);
    b.put(0x1010, [OWNED, TELLS | LAST_PIECE | END | 40, 0x2000 + 60, 0]);
    b.set(0x1010, 0x1000);
    b.set(0x101c, 1 << 16 | 1);
    b.set(0, 1 << 3);
    b.set(0x1018, SEND);
    assert_eq!(b.sent(), Some(p));
    assert_eq!((b.long(0x1000), b.long(0x1010), b.get(0x1048)), (0, 0, 0x1000));
    assert_eq!((b.get(0x1014), b.line()), (6 << 20 | 1 << 16 | 1 << 2 | 1, true));
    b.set(0x1014, 1 << 16 | 1);
    assert_eq!((b.get(0x1014), b.line()), (6 << 20 | 1 << 2, false));
    // One that is too long is lost, and what comes after it goes.
    for n in 0..9 {
        b.put(0x1000 + 16 * n, [OWNED, 0x7ff | if n == 0 { FIRST_PIECE } else if n == 8 { LAST_PIECE } else { 0 }, 0x2000, 0]);
    }
    b.put(0x1090, [OWNED, FIRST_PIECE | LAST_PIECE | 9, 0x2000, 0]);
    b.set(0x1004, 1);
    assert_eq!((b.sent(), b.sent()), (Some(packet(9)), None));
    assert_eq!(b.get(0x1014) & 1 << 5, 1 << 5);
}

#[test]
fn what_comes_is_cut_in_the_buffers_that_there_are() {
    let b = Bench::new();
    b.put(0x1000, [OWNED, CHAINED | 64, 0x2000, 0x1020]);
    b.put(0x1020, [OWNED, END | 16 << 11 | 24, 0x3000, 0x3018]);
    b.set(0x100c, 0x1000);
    b.set(0x101c, 1 << 16 | 1 << 6);
    b.set(0x1018, RECEIVE);
    let mut p = packet(100);
    (p[12], p[13]) = (8, 0);
    assert!(!b.come(&p));
    b.set(0, 1 << 2);
    assert!(b.come(&p));
    assert_eq!((b.long(0x1000), b.long(0x1020)), (64 << 16 | FIRST, 104 << 16 | LAST | KNOWN));
    assert_eq!((b.get(0x1014), b.line(), b.get(0x104c)), (3 << 17 | 1 << 16 | 1 << 6, true, 0x1000));
    let mut got = vec![0; 104];
    b.machine.memory().read(0x2000, &mut got[..64]).unwrap();
    b.machine.memory().read(0x3000, &mut got[64..]).unwrap();
    assert_eq!((&got[..100], &got[100..]), (&p[..], &(!crc(&p)).to_le_bytes()[..]));
    // With no place it waits; and one that begins and does not fit is told so.
    assert!(b.come(&p) && !b.come(&p));
    assert_eq!(b.get(0x1014) & (1 << 7 | 7 << 17), 1 << 7 | 4 << 17);
    b.put(0x1000, [OWNED, END | 64, 0x2000, 0]);
    b.set(0x1008, 1);
    assert_eq!(b.long(0x1000), 64 << 16 | FIRST | LAST | CUT);
}

/// Rules 7, 8 and 13: a list that never ends, one that gives no place, and one where there is no memory.
#[test]
fn a_list_of_the_guest_does_not_hold_the_machine() {
    let b = Bench::new();
    let many = RAM / 16;
    for n in 0..many {
        b.put(16 * n, [OWNED, CHAINED, 0, (16 * (n + 1) % RAM) as u32]);
    }
    b.set(0, 1 << 2);
    b.set(0x1018, SEND | RECEIVE);
    assert_eq!(b.get(0x1048), 16 * AT_ONCE as u32);
    assert!(b.come(&packet(64)));
    b.machine.step(b.machine.clock.now().after(REST * many)).unwrap();
    assert_eq!(b.get(0x1014) & 1 << 2, 1 << 2);
    for at in [RAM as u32, RAM as u32 - 4, 0xffff_fffc] {
        b.set(0x1014, u32::MAX);
        b.set(0x100c, at);
        b.set(0x1010, at);
        b.set(0x1018, SEND | RECEIVE);
        assert_eq!(b.get(0x1014) & 1 << 13, 1 << 13, "{at:#x}");
        // The one that waits for a place goes on waiting.
        b.set(0x1018, 0);
        b.set(0x1014, u32::MAX);
        b.set(0x1018, RECEIVE);
        assert_eq!(b.get(0x1014) & 1 << 13, 1 << 13, "{at:#x}");
    }
}
