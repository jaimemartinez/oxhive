// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Crb>(&());
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Crb>(&(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Far {
    asked: Vec<(Token, Request)>,
    hurried: Vec<Ask>,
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
        if let Tell::Hurry(ask) = what {
            self.0.lock().unwrap().hurried.push(ask);
        }
    }
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    end: End,
    back: Back,
}
/// Turned on, and with the answer to its beginning.
fn chip() -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("tpm", KIND.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    machine.place(&slot, 1, Some((Space::MEMORY, AT + BUFFER_AT)));
    let end = End::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    machine.reset(&slot, Reset::On);
    let mut c = Chip { door: machine.door(), machine, slot, end, back: back.unwrap() };
    let (token, what) = c.asked();
    assert_eq!(what, Request::Tpm(Tpm::Begin { most: 3968 }));
    c.back.answer(token, Answer::Began { measured: false });
    c
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn buffer(&mut self, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.door.read(Space::MEMORY, AT + BUFFER_AT, &mut b);
        b
    }
    fn asked(&mut self) -> (Token, Request) {
        self.end.0.lock().unwrap().asked.remove(0)
    }
    fn nothing_asked(&self) -> bool {
        self.end.0.lock().unwrap().asked.is_empty()
    }
    /// Writes an order that says that it is so long, and starts it.
    fn send(&mut self, says: u32) {
        self.door.write(Space::MEMORY, AT + BUFFER_AT, &[0x80, 1]);
        self.door.write(Space::MEMORY, AT + BUFFER_AT + 2, &says.to_be_bytes());
        self.set(at::START, 1);
    }
}
fn said(len: usize) -> Secret {
    let mut all = vec![0x80, 1];
    all.extend((len as u32).to_be_bytes());
    all.resize(len, 0x5a);
    Secret::of(&all)
}

#[test]
fn an_order_goes_and_its_answer_comes() {
    let mut c = chip();
    assert_eq!([c.get(0), c.get(0x0c), c.get(0x30), c.get(0x34), c.get(0x44), c.get(0x58), c.get(0x5c), c.get(0x68)], [0x81, 0, 0x25811, 0x1014, 2, 0xf80, 0xfed4_0080, 0xfed4_0080]);
    // Without the place nothing begins.
    c.send(12);
    assert!(c.nothing_asked() && c.get(at::START) == 0);
    c.set(at::ASK_PLACE, 1);
    assert_eq!((c.get(0), c.get(0x0c)), (0x83, 1));
    c.set(at::REQUEST, 1);
    assert_eq!(c.get(at::STATUS), 0);
    c.send(12);
    assert_eq!(c.get(at::START), 1);
    // A second one while the first one runs is none.
    c.set(at::START, 1);
    let (token, what) = c.asked();
    let Request::Tpm(Tpm::Order { place: 0, most: 3968, bytes }) = what else { panic!("{what:?}") };
    assert_eq!(bytes.as_slice(), [0x80, 1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0]);
    assert!(c.nothing_asked());
    c.set(at::CANCEL, 1);
    assert_eq!(c.end.0.lock().unwrap().hurried, [token.ask]);
    c.back.answer(token, Answer::Secret(said(3968)));
    assert_eq!((c.get(at::START), c.get(at::STATUS)), (0, 0));
    assert_eq!(c.buffer(3968), said(3968).as_slice());
    // Two bits are none, and neither is one in the middle of a register.
    c.set(at::ASK_PLACE, 3);
    c.door.write(Space::MEMORY, AT + at::ASK_PLACE + 1, &[2]);
    assert_eq!(c.get(0x0c), 1);
    c.set(at::ASK_PLACE, 2);
    assert_eq!((c.get(0), c.get(0x0c)), (0x81, 0));
}

/// Rules 7, 8 and 12: what the guest says of its order, and what comes back.
#[test]
fn lengths_that_make_no_sense() {
    let mut c = chip();
    c.set(at::ASK_PLACE, 1);
    for says in [0, 1, 9, 3969, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
        c.send(says);
        assert!(c.nothing_asked() && c.get(at::START) == 0);
        assert_eq!(c.buffer(10), FAILED, "{says}");
    }
    for wrong in [Answer::Secret(Secret::new(0)), Answer::Secret(Secret::new(9)), Answer::Secret(said(3969)), Answer::Secret(Secret::new(100)), Answer::Done] {
        c.send(10);
        let (token, _) = c.asked();
        c.back.answer(token, wrong);
        assert_eq!((c.buffer(10), c.get(at::START)), (FAILED.to_vec(), 0));
    }
    assert_eq!(c.get(at::STATUS) & FATAL, FATAL);
    c.machine.reset_all(Reset::Machine);
    assert_eq!(c.get(at::STATUS), IDLE);
}

/// Rule 3: reset, taken out and moved with an order that has no answer yet; then it answers.
#[test]
fn an_answer_that_comes_late_does_nothing() {
    for how in 0..4 {
        let mut c = chip();
        c.set(at::ASK_PLACE, 1);
        c.send(10);
        let (token, _) = c.asked();
        let state = c.machine.take();
        match how {
            0 => c.machine.reset_all(Reset::Machine),
            1 => c.machine.reset(&c.slot, Reset::Bus),
            2 => c.machine.remove(&c.slot),
            _ => c.machine.put(&state).unwrap(),
        }
        c.back.answer(token, Answer::Secret(said(20)));
        match how {
            0 | 1 => {
                assert_eq!((c.buffer(10), c.get(at::START), c.get(0x0c)), (vec![0; 10], 0, 0));
                assert!(matches!(c.asked().1, Request::Tpm(Tpm::Begin { .. })) && c.nothing_asked());
            }
            2 => assert_eq!(c.get(at::START), u32::MAX),
            // Nobody knows whether it was done, and it is not done again.
            _ => assert!(c.buffer(10) == FAILED && c.get(at::START) == 0 && c.nothing_asked()),
        }
    }
}

#[test]
fn a_tpm_that_is_not_there() {
    let mut c = chip();
    c.machine.reset_all(Reset::Machine);
    let (token, _) = c.asked();
    c.back.answer(token, Answer::Failed);
    assert_eq!(c.get(at::STATUS), FATAL | IDLE);
    c.machine.reset_all(Reset::Machine);
    let (token, _) = c.asked();
    c.back.answer(token, Answer::Began { measured: true });
    assert_eq!((c.get(at::STATUS), c.get(0)), (IDLE, 0x80));
    c.set(at::ASK_PLACE, 8);
    let (token, what) = c.asked();
    assert_eq!(what, Request::Tpm(Tpm::NotMeasured { place: 0 }));
    c.back.answer(token, Answer::Done);
    assert_eq!(c.get(0), 0x81);
}

/// A copy with instructions of any width, over the edges too.
#[test]
fn the_buffer_is_like_memory() {
    let mut c = chip();
    let all: Vec<u8> = (0..100).collect();
    for (at, len) in [(0u64, 100usize), (1, 8), (3, 31), (3967, 1), (3960, 8)] {
        c.door.write(Space::MEMORY, AT + BUFFER_AT + at, &all[..len]);
        let mut back = vec![0; len];
        c.door.read(Space::MEMORY, AT + BUFFER_AT + at, &mut back);
        assert_eq!(back, all[..len]);
    }
}
