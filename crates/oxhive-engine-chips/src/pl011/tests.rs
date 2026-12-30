// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for luminary in [false, true] {
        trial::laws::<Pl011>(&Pl011Setup { luminary });
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pl011>(&Pl011Setup::default(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Cable {
    out: Vec<u8>,
    asked: Vec<(Token, Request)>,
    stuck: bool,
}
#[derive(Clone, Default)]
struct End(Arc<Mutex<Cable>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut c = self.0.lock().unwrap();
        if let (Request::Send(letters), false) = (&what, c.stuck) {
            let letters = letters.clone();
            c.out.extend(letters.as_slice());
            return Some(Answer::Done);
        }
        c.asked.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|a| a.0 != token);
    }
}

struct Port {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    end: End,
    back: Back,
}
fn port(setup: Pl011Setup) -> Port {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("uart", Made::of::<Pl011>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let end = End::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    machine.reset_all(Reset::On);
    Port { door: machine.door(), machine, slot, end, back: back.unwrap() }
}
impl Port {
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn answer(&mut self, sent: bool, answer: Answer) -> bool {
        let found = {
            let mut c = self.end.0.lock().unwrap();
            c.asked.iter().position(|(_, r)| matches!(r, Request::Send(_)) == sent).map(|n| c.asked.remove(n).0)
        };
        found.map(|t| self.back.answer(t, answer)).is_some()
    }
    fn come(&mut self, letters: &[u8]) -> bool {
        self.answer(false, Answer::Letters(Letters::of(letters)))
    }
    fn lines(&self) -> Vec<bool> {
        let mut all = self.slot.holds().0;
        all.resize(LINES.len(), false);
        all
    }
    fn out(&self) -> Vec<u8> {
        self.end.0.lock().unwrap().out.clone()
    }
}

#[test]
fn after_a_reset() {
    let mut p = port(Pl011Setup::default());
    let all = [reg::DATA, reg::ERRORS, reg::FLAGS, reg::LOW_POWER, reg::WHOLE, reg::FRACTION, reg::LINE, reg::CONTROL, reg::LEVELS, reg::MASK, reg::RAW, reg::SEEN, reg::CLEAR, reg::DMA, 0x500];
    assert_eq!(all.map(|at| p.get(at)), [0, 0, 0x90, 0, 0, 0, 0, 0x300, 0x12, 0, 0, 0, 0, 0, 0]);
    let id = |p: &mut Port| (0..8).map(|n| p.get(0xfe0 + 4 * n)).collect::<Vec<_>>();
    assert_eq!(id(&mut p), [0x11, 0x10, 0x14, 0, 0x0d, 0xf0, 5, 0xb1]);
    assert_eq!(id(&mut port(Pl011Setup { luminary: true })), [0x11, 0, 0x18, 1, 0x0d, 0xf0, 5, 0xb1]);
}

#[test]
fn it_sends_also_when_it_is_off() {
    let mut p = port(Pl011Setup::default());
    p.set(reg::CONTROL, 0);
    p.set(reg::MASK, 0x20);
    // By a byte, as many guests do.
    p.door.write(Space::MEMORY, reg::DATA, b"a");
    assert_eq!((p.out(), p.get(reg::FLAGS), p.get(reg::SEEN)), (b"a".to_vec(), 0x90, 0x20));
    assert_eq!(p.lines(), [true, false, true, false, false, false]);
    p.set(reg::CLEAR, 0x20);
    assert_eq!((p.get(reg::RAW), p.lines()), (0, vec![false; 6]));
}

#[test]
fn a_slow_end_stops_nobody() {
    let mut p = port(Pl011Setup::default());
    p.end.0.lock().unwrap().stuck = true;
    // The first one goes, and 32 wait.
    (0..33).for_each(|n| p.set(reg::DATA, n));
    assert_eq!(p.get(reg::FLAGS), u32::from(flag::EMPTY | flag::NO_ROOM | flag::BUSY));
    p.set(reg::CLEAR, 0x20);
    // This one is lost.
    p.set(reg::DATA, 0xff);
    assert_eq!(p.get(reg::RAW), 0);
    p.end.0.lock().unwrap().stuck = false;
    assert!(p.answer(true, Answer::Done));
    assert_eq!((p.out(), p.get(reg::FLAGS), p.get(reg::RAW)), ((1..33).collect(), 0x90, 0x20));
}

#[test]
fn it_receives() {
    let mut p = port(Pl011Setup::default());
    p.set(reg::MASK, 0x10);
    assert!(p.come(b"xyz"));
    // One place without the queue.
    assert_eq!((p.get(reg::FLAGS), p.lines()), (0xc0, vec![true, true, false, false, false, false]));
    assert_eq!([p.get(0), p.get(0)], [b'x', b'y'].map(u32::from));
    assert_eq!((p.lines()[0], p.get(0), p.get(reg::FLAGS), p.lines()[0]), (true, b'z'.into(), 0x90, false));
    // The last one again.
    assert_eq!(p.get(0), b'z'.into());
    p.set(reg::LINE, 0x10);
    assert!(p.come(&[1; 16]));
    assert_eq!(p.get(reg::FLAGS), 0xc0);
    // The next ones wait outside until it has taken these.
    assert!(p.come(&[2]));
    assert!(!p.come(&[3]));
    assert_eq!([p.get(0), p.get(reg::FLAGS)], [1, 0xc0]);
    assert!(p.come(&[3]));
    // To turn it off leaves nothing in it, but what waited comes.
    p.set(reg::LINE, 0);
    assert_eq!([p.get(0), p.get(reg::FLAGS)], [3, 0x90]);
}

#[test]
fn a_break_is_a_letter() {
    let mut p = port(Pl011Setup::default());
    assert!(p.answer(false, Answer::Break));
    assert_eq!([p.get(0), p.get(reg::ERRORS)], [0x400, 4]);
    p.set(reg::ERRORS, 0xff);
    assert_eq!(p.get(reg::ERRORS), 0);
}

#[test]
fn joined_to_itself() {
    let mut p = port(Pl011Setup::default());
    p.set(reg::MASK, 0x7ff);
    p.set(reg::CONTROL, 0x380 | 1 << 11 | 1 << 13);
    assert_eq!([p.get(reg::FLAGS) & 0x107, p.get(reg::RAW)], [0x101, 3]);
    assert!(p.lines()[4]);
    p.set(reg::CLEAR, 0x7ff);
    p.set(reg::LINE, 0x10);
    (0..17).for_each(|n| p.set(0, n));
    p.set(reg::LINE, 0x11);
    // What comes from outside is lost, and so are the two that had no place: the next one says it.
    assert!(p.come(b"no"));
    assert_eq!((p.out(), p.get(0)), (vec![], 0));
    p.set(0, 0x55);
    p.set(reg::LINE, 0x10);
    let all: Vec<u32> = (0..16).map(|_| p.get(0)).collect();
    assert_eq!(all, (1..16).chain([0x855]).collect::<Vec<_>>());
    assert_eq!((p.get(reg::ERRORS), p.get(reg::FLAGS) & 0x10), (8, 0x10));
    p.set(reg::LINE, 0x11);
    assert_eq!(p.get(0), 0x400);
    // Out of it there is no modem.
    p.set(reg::CONTROL, 0x300 | 1 << 11 | 1 << 13);
    assert_eq!([p.get(reg::FLAGS) & 0x107, p.get(reg::RAW) & 0xf], [0, 3]);
    p.machine.reset_all(Reset::Machine);
    assert_eq!((p.get(reg::CONTROL), p.lines()), (0x300, vec![false; 6]));
}
