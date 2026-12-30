// Own
use super::*;
use crate::words::FAILED;
use std::sync::{Arc, Mutex};

const TWO: Setup = Setup { version: Version::Two, irq: 5 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Tis>(&TWO);
    trial::laws::<Tis>(&Setup { version: Version::Old, irq: 0 });
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Tis>(&TWO, &[include_str!("states/1.hex")]);
}
#[test]
fn its_options() {
    let of = |irq: &str| Tis::setup(&Options(vec![("irq".into(), irq.into())]));
    assert_eq!(of("16").unwrap_err().0, "IRQ 16 is outside valid range of 0 to 15");
    assert_eq!((of("15").unwrap().irq, Tis::setup(&Options::default()).unwrap().irq), (15, 5));
}

#[derive(Default)]
struct Far {
    asked: Vec<(Token, Request)>,
    hurried: usize,
    line: bool,
}
#[derive(Clone, Default)]
struct End(Arc<Mutex<Far>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().asked.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|a| a.0 != token);
    }
    fn tell(&mut self, what: Tell) {
        self.0.lock().unwrap().hurried += usize::from(matches!(what, Tell::Hurry(_)));
    }
}
impl Sink for End {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().line = high;
    }
}

struct Chip {
    machine: Arc<Machine>,
    door: Door,
    end: End,
    back: Back,
}
fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("tpm", KIND.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    let end = End::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    machine.join_sink(&slot, IRQ, Arc::new(end.clone()), 5);
    machine.reset(&slot, Reset::On);
    let mut c = Chip { door: machine.door(), machine, end, back: back.unwrap() };
    let (token, _) = c.asked();
    c.back.answer(token, Answer::Began { measured: false });
    c
}
impl Chip {
    fn get(&mut self, n: u64, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + n * 0x1000 + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn get1(&mut self, n: u64, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, AT + n * 0x1000 + at, &mut b);
        b[0]
    }
    fn set(&mut self, n: u64, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT + n * 0x1000 + at, &value.to_le_bytes());
    }
    fn set1(&mut self, n: u64, at: u64, value: u8) {
        self.door.write(Space::MEMORY, AT + n * 0x1000 + at, &[value]);
    }
    fn asked(&mut self) -> (Token, Request) {
        self.end.0.lock().unwrap().asked.remove(0)
    }
    fn order(&mut self, n: u64, bytes: &[u8]) {
        self.set1(n, 0x18, 0x40);
        for b in bytes {
            self.set1(n, 0x24, *b);
        }
        self.set1(n, 0x18, 0x20);
    }
}
const ORDER: [u8; 12] = [0x80, 1, 0, 0, 0, 12, 0, 0, 1, 0x44, 0, 0];

#[test]
fn an_order_goes_and_its_answer_comes() {
    let mut c = chip();
    assert_eq!((c.get1(0, 0), c.get(0, 0x14), c.get(0, 0x30), c.get(0, 0xf00), c.get1(0, 0xf04)), (0x81, 0x3000_0697, 0x2100, 0x1_1014, 1));
    // Nobody has it: the state and the data are of nobody.
    assert_eq!((c.get(0, 0x18), c.get(0, 0x24)), (u32::MAX, u32::MAX));
    c.set1(0, 0, 2);
    assert_eq!(c.get1(0, 0), 0xa1);
    c.set1(0, 0x18, 0x40);
    assert_eq!(c.get(0, 0x18), 0x0410_00c0);
    for (n, b) in ORDER.iter().enumerate() {
        c.set1(0, 0x24, *b);
        // Before it is whole it cannot go.
        c.set1(0, 0x18, 0x20);
        assert_eq!(c.get(0, 0x18) & 0xff, if n < 11 { 0x88 } else { 0 });
    }
    let (token, what) = c.asked();
    assert_eq!(what, Request::Tpm(Tpm::Order { place: 0, most: 4096, bytes: Secret::of(&ORDER) }));
    let answer: Vec<u8> = [0x80, 1, 0, 0, 0, 15, 0, 0, 0, 0, 1, 2, 3, 4, 5].into();
    c.back.answer(token, Answer::Secret(Secret::of(&answer)));
    for _ in 0..2 {
        assert_eq!(c.get(0, 0x18), 0x0400_0f90);
        let mut all = Vec::new();
        for _ in 0..3 {
            all.extend(c.get(0, 0x80).to_le_bytes());
        }
        all.extend([c.get1(0, 0x24), c.get1(0, 0x24), c.get1(0, 0x24)]);
        assert_eq!(all, answer);
        assert_eq!((c.get(0, 0x18), c.get1(0, 0x24)), (0x0400_0080, 0xff));
        // Once more.
        c.set1(0, 0x18, 2);
    }
}

#[test]
fn who_has_it() {
    let mut c = chip();
    c.set1(1, 0, 2);
    c.set1(0, 0, 2);
    c.set1(2, 0, 2);
    assert_eq!([0, 1, 2, 3, 4].map(|n| c.get1(n, 0)), [0x87, 0xa5, 0x87, 0x85, 0x85]);
    // The highest one that waits.
    c.set1(1, 0, 0x20);
    assert_eq!([0, 1, 2].map(|n| c.get1(n, 0)), [0x83, 0x85, 0xa5]);
    // By force, only from a lower one, and never the last one.
    c.set1(1, 0, 8);
    c.set1(4, 0, 8);
    assert_eq!(c.get1(2, 0), 0xa5);
    c.set1(3, 0, 8);
    assert_eq!((c.get1(2, 0), c.get1(3, 0)), (0x95, 0xa5));
    c.set1(2, 0, 0x10);
    assert_eq!(c.get1(2, 0), 0x85);
}

#[test]
fn what_is_cancelled_is_for_nobody() {
    for leaves in [false, true] {
        let mut c = chip();
        c.set1(0, 0, 2);
        c.order(0, &ORDER);
        let (token, _) = c.asked();
        if leaves {
            c.set1(2, 0, 8);
        } else {
            c.set1(0, 0x18, 0x40);
        }
        assert_eq!(c.end.0.lock().unwrap().hurried, 1);
        c.back.answer(token, Answer::Secret(Secret::of(&[0x80, 1, 0, 0, 0, 10, 0, 0, 0, 0])));
        if leaves {
            assert_eq!((c.get1(0, 0), c.get1(2, 0), c.get1(2, 0x24)), (0x91, 0xa1, 0xff));
        } else {
            assert_eq!(c.get(0, 0x18), 0x0410_00c0);
        }
    }
}

#[test]
fn it_interrupts() {
    let mut c = chip();
    let line = |c: &Chip| c.end.0.lock().unwrap().line;
    c.set1(0, 0, 2);
    c.set(0, 0x08, 0x8000_008f);
    assert_eq!((c.get(0, 0x08), c.get1(0, 0x0c)), (0x8000_008f, 5));
    c.order(0, &ORDER);
    assert!(line(&c));
    assert_eq!(c.get(0, 0x10), 0x82);
    c.set(0, 0x10, 0x82);
    assert!(!line(&c));
    let (token, _) = c.asked();
    c.back.answer(token, Answer::Failed);
    assert!(line(&c) && c.get(0, 0x10) == 3);
    assert_eq!((0..10).map(|_| c.get1(0, 0x24)).collect::<Vec<_>>(), FAILED);
    c.set(0, 0x10, 0xff);
    assert!(!line(&c));
}

/// Rules 7, 8 and 12.
#[test]
fn lengths_that_make_no_sense() {
    let mut c = chip();
    c.set1(0, 0, 2);
    // Less than a header: the answer is that it failed, and nobody was asked.
    for says in [0u32, 1, 9] {
        let len = says.to_be_bytes();
        c.order(0, &[0x80, 1, len[0], len[1], len[2], len[3], 0, 0, 0]);
        assert_eq!(c.get(0, 0x18), 0x0400_0a90, "{says}");
    }
    // More than there is room for: it is full, and what comes then is lost.
    for says in [4097, 0x8000_0000, u32::MAX] {
        let mut all = vec![0x80, 1];
        all.extend(u32::to_be_bytes(says));
        all.resize(5000, 1);
        c.order(0, &all);
        assert_eq!(c.get(0, 0x18), 0x0400_0a90, "{says}");
    }
    assert!(c.end.0.lock().unwrap().asked.is_empty());
    for wrong in [0, 9, 4097, 100] {
        c.order(0, &ORDER);
        let (token, _) = c.asked();
        c.back.answer(token, Answer::Secret(Secret::new(wrong)));
        assert_eq!(c.get(0, 0x18), 0x0400_0a90);
    }
}

/// Rule 3.
#[test]
fn an_answer_that_comes_late_does_nothing() {
    let mut c = chip();
    c.set1(0, 0, 2);
    c.order(0, &ORDER);
    let (token, _) = c.asked();
    let state = c.machine.take();
    c.machine.put(&state).unwrap();
    // It is told that nobody knows, and it is not asked again.
    assert_eq!(c.get(0, 0x18), 0x0400_0a90);
    assert!(c.end.0.lock().unwrap().asked.is_empty());
    c.machine.reset_all(Reset::Machine);
    c.back.answer(token, Answer::Secret(Secret::of(&[0x80, 1, 0, 0, 0, 10, 0, 0, 0, 0])));
    assert_eq!((c.get1(0, 0), c.get(0, 0x18)), (0x81, u32::MAX));
}
