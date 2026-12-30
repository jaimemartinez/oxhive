// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Serial>(&Setup::default());
    trial::laws::<Serial>(&Setup { baudbase: 1, wakeup: true });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Serial>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// What came out of the port, and what waits to be taken out.
#[derive(Default)]
struct Cable {
    out: Vec<u8>,
    asked: Vec<(Token, Request)>,
    /// Nobody takes what is sent.
    stuck: bool,
    line: Vec<bool>,
}
#[derive(Clone, Default)]
struct End(Arc<Mutex<Cable>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut c = self.0.lock().unwrap();
        match &what {
            Request::Send(letters) if !c.stuck => {
                c.out.extend(letters.as_slice());
                return Some(Answer::Done);
            }
            _ => c.asked.push((token, what)),
        }
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|a| a.0 != token);
    }
}
impl Sink for End {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().line.push(high);
    }
}

struct Port {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    end: End,
    back: Back,
}

const AT: u64 = 0x3f8;

fn port() -> Port {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("com1", KIND.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, AT)));
    let end = End::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    machine.join_sink(&slot, IRQ, Arc::new(end.clone()), 4);
    machine.reset(&slot, Reset::On);
    Port { door: machine.door(), machine, slot, end, back: back.unwrap() }
}

impl Port {
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, AT + at, &mut b);
        b[0]
    }
    fn set(&mut self, at: u64, value: u8) {
        self.door.write(Space::PORTS, AT + at, &[value]);
    }
    fn answer(&mut self, kind: fn(&Request) -> bool, answer: Answer) -> bool {
        let found = {
            let mut c = self.end.0.lock().unwrap();
            c.asked.iter().position(|(_, r)| kind(r)).map(|n| c.asked.remove(n).0)
        };
        found.map(|t| self.back.answer(t, answer)).is_some()
    }
    fn come(&mut self, letters: &[u8]) {
        assert!(self.answer(|r| matches!(r, Request::Listen { .. }), Answer::Letters(Letters::of(letters))), "it does not listen");
    }
    fn irq(&self) -> bool {
        self.slot.holds().0.first() == Some(&true)
    }
}

#[test]
fn after_a_reset() {
    let mut p = port();
    let all: Vec<u8> = (0..8).map(|n| p.get(n)).collect();
    assert_eq!(all, [0, 0, 1, 0, 8, 0x60, 0xb0, 0]);
    // Wider ones are as many of one byte.
    let mut four = [0; 4];
    p.door.read(Space::PORTS, AT + 4, &mut four);
    assert_eq!(four, [8, 0x60, 0xb0, 0]);
    let mut over = [0; 4];
    p.door.read(Space::PORTS, AT + 6, &mut over);
    assert_eq!(over, [0xb0, 0, 0xff, 0xff]);
}

#[test]
fn the_divisor_and_the_scratch() {
    let mut p = port();
    p.set(3, 0x83);
    p.set(0, 0x34);
    p.set(1, 0x12);
    p.set(7, 0x5a);
    assert_eq!((p.get(0), p.get(1), p.get(3), p.get(7)), (0x34, 0x12, 0x83, 0x5a));
    p.set(3, 3);
    assert_eq!(p.get(1), 0);
    assert!(p.end.0.lock().unwrap().out.is_empty());
}

#[test]
fn letters_go_out_in_order_and_the_guest_is_told() {
    let mut p = port();
    p.set(1, enable::ROOM);
    assert!(p.irq());
    assert_eq!((p.get(2), p.get(2)), (2, 1), "seeing it is enough");
    assert!(!p.irq());
    for l in b"hello" {
        p.set(0, *l);
        assert_eq!((p.get(5), p.get(2)), (0x60, 2));
    }
    assert_eq!(p.end.0.lock().unwrap().out, b"hello");
    // Asked for again, it is given again.
    p.set(1, 0);
    p.set(1, enable::ROOM);
    assert_eq!(p.get(2), 2);
    // Each letter lowers the line and raises it: a controller that looks at the change sees each one.
    p.end.0.lock().unwrap().line.clear();
    p.set(1, 0);
    p.set(1, enable::ROOM);
    p.set(0, b'x');
    assert_eq!(p.end.0.lock().unwrap().line, [true, false, true]);
}

#[test]
fn when_nobody_takes_them_they_wait() {
    let mut p = port();
    p.end.0.lock().unwrap().stuck = true;
    p.set(2, fifo::ON);
    assert_eq!(p.get(2) & 0xf0, 0xc0);
    p.set(0, 100);
    assert_eq!(p.get(5), 0x20, "one is going, and there is room");
    for l in 0..17 {
        p.set(0, l);
        assert_eq!(p.get(5), 0);
    }
    for l in [100].into_iter().chain(1..17) {
        assert_eq!(p.end.0.lock().unwrap().asked.last().unwrap().1, Request::Send(Letters::of(&[l])), "the oldest one is lost, and no other");
        assert!(p.answer(|r| matches!(r, Request::Send(_)), Answer::Done));
    }
    assert_eq!(p.get(5), 0x60);
}

#[test]
fn letters_come_in_up_to_the_level_and_the_wait_ends() {
    let mut p = port();
    p.set(3, 3);
    p.set(2, fifo::ON | 0x80);
    p.set(1, enable::RECEIVED);
    p.come(&[1, 2, 3]);
    assert!(!p.irq() && p.get(5) == 0x61);
    // Four letters of ten bits at 9600.
    let wait = 4 * (10 * Ns::SECOND * 12 / 115_200);
    assert_eq!(p.machine.next_due(), Some(Ns(wait)));
    p.machine.step(Ns(wait - 1)).unwrap();
    assert!(!p.irq());
    p.machine.step(Ns(wait)).unwrap();
    assert_eq!((p.irq(), p.get(2)), (true, 0xcc));
    assert_eq!((p.get(0), p.irq(), p.get(2)), (1, false, 0xc1));
    p.come(&(4..20).collect::<Vec<u8>>());
    assert_eq!(p.get(2), 0xc4);
    let got: Vec<u8> = std::iter::from_fn(|| (p.get(5) & 1 != 0).then(|| p.get(0))).collect();
    assert_eq!(got, (2..20).collect::<Vec<u8>>(), "none is lost although they were more than fit");
    assert_eq!((p.irq(), p.get(5)), (false, 0x60));
    assert_eq!(p.machine.next_due().map(|_| p.machine.step(Ns(Ns::SECOND)).unwrap()), Some(true));
    assert!(!p.irq(), "there was nothing left to be late");
}

#[test]
fn a_break_and_an_overrun() {
    let mut p = port();
    p.set(1, enable::LINE);
    assert!(p.answer(|r| matches!(r, Request::Listen { .. }), Answer::Break));
    assert_eq!((p.irq(), p.get(2), p.get(5), p.irq(), p.get(5)), (true, 6, 0x71, false, 0x61));
    assert_eq!((p.get(0), p.get(5)), (0, 0x60));
    // Joined to itself, two letters without reading the first one.
    p.set(4, modem::LOOP);
    p.set(0, 1);
    p.set(0, 2);
    assert_eq!((p.get(2), p.get(5), p.get(0), p.get(2)), (6, 0x63, 2, 1));
    assert!(p.end.0.lock().unwrap().out.is_empty());
}

#[test]
fn the_signals_of_a_modem() {
    let mut p = port();
    p.set(1, enable::MODEM);
    let is = |r: &Request| matches!(r, Request::Signals { .. });
    assert!(p.answer(is, Answer::Signals(signals::RING)));
    // All but the bell moved: it began to ring, and that is not told.
    assert_eq!((p.irq(), p.get(2), p.get(6), p.get(6), p.irq()), (true, 0, 0x4b, 0x40, false));
    assert!(p.answer(is, Answer::Signals(0)));
    assert_eq!((p.get(6), p.get(6)), (4, 0));
    // Joined to itself, what leaves is what enters.
    for (out, into) in [(1, 0x20), (2, 0x10), (4, 0x40), (8, 0x80), (0x0f, 0xf0)] {
        p.set(4, modem::LOOP | out);
        assert_eq!(p.get(6) & 0xf0, into);
    }
}

#[test]
fn what_makes_no_sense_is_refused() {
    let with = |n: &str, v: &str| KIND.make(&Options(vec![(n.into(), v.into())])).err().map(|e| e.0.into_owned());
    assert_eq!(with("baudbase", "9600"), None);
    for (n, v) in [("baudbase", "0"), ("baudbase", "4294967296"), ("wakeup", "3"), ("speed", "1")] {
        assert!(with(n, v).unwrap().contains(n), "{n}={v}");
    }
}
