// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Usart>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Usart>(&(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Cable {
    out: Vec<u8>,
    asked: Vec<(Token, Request)>,
    stuck: bool,
    raised: [u32; 3],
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
impl Sink for End {
    fn line(&self, line: u16, high: bool) {
        self.0.lock().unwrap().raised[usize::from(line)] += u32::from(high);
    }
}

struct Port {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    end: End,
    back: Back,
}
fn port() -> Port {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("usart0", KIND.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let end = End::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    for line in 0..3 {
        machine.join_sink(&slot, line, Arc::new(end.clone()), line);
    }
    machine.reset_all(Reset::On);
    Port { door: machine.door(), machine, slot, end, back: back.unwrap() }
}
impl Port {
    fn set(&mut self, at: u64, value: u8) {
        self.door.write(Space::MEMORY, at, &[value]);
    }
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    fn answer(&mut self, sent: bool, answer: Answer) -> bool {
        let found = {
            let mut c = self.end.0.lock().unwrap();
            c.asked.iter().position(|(_, r)| matches!(r, Request::Send(_)) == sent).map(|n| c.asked.remove(n).0)
        };
        found.map(|t| self.back.answer(t, answer)).is_some()
    }
    fn come(&mut self, letter: u8) -> bool {
        self.answer(false, Answer::Letters(Letters::of(&[letter])))
    }
    fn lines(&self) -> Vec<bool> {
        self.slot.holds().0
    }
    fn raised(&self) -> [u32; 3] {
        self.end.0.lock().unwrap().raised
    }
    fn out(&self) -> Vec<u8> {
        self.end.0.lock().unwrap().out.clone()
    }
}

#[test]
fn after_a_reset() {
    let mut p = port();
    let all: Vec<u8> = (0..7).map(|n| p.get(n)).collect();
    assert_eq!(all, [0x20, 0, 6, 0, 0, 0, 0]);
    p.set(5, 0xff);
    p.set(3, 0xff);
    p.set(0, 0xbf);
    p.set(1, 2);
    assert_eq!((p.get(5), p.get(3), p.get(0), p.get(1)), (0x0f, 0, 0x23, 0));
}

#[test]
fn it_sends() {
    let mut p = port();
    p.set(6, b'x');
    assert!(p.out().is_empty());
    p.set(1, 8);
    p.set(6, b'a');
    assert_eq!((p.out(), p.get(0)), (vec![b'a'], 0x60));
    p.set(0, 0x40);
    assert_eq!(p.get(0), 0x20);
    // Each letter with the interrupt asked for is another one, for who has taken the one before.
    p.set(1, 0x28);
    let before = p.raised()[1];
    p.set(6, b'b');
    p.set(6, b'c');
    assert_eq!((p.raised()[1] - before, p.lines()[1]), (2, true));
    p.set(1, 0x48);
    p.set(6, b'd');
    assert_eq!((p.lines(), p.get(0)), (vec![false, false, true], 0x20));
}

#[test]
fn one_waits_and_the_next_one_stays_outside() {
    let mut p = port();
    // Nobody takes it before it is told to.
    assert!(p.come(b'1') && !p.come(b'2'));
    assert_eq!(p.get(0), 0x20);
    p.set(1, 0x90);
    assert_eq!((p.get(0), p.lines()[0]), (0xa0, true));
    assert!(p.come(b'2') && !p.come(b'3'));
    assert_eq!(p.get(6), b'1');
    assert_eq!((p.get(0), p.lines()[0], p.raised()[0]), (0xa0, true, 2));
    assert_eq!(p.get(6), b'2');
    assert_eq!((p.get(0), p.lines()[0], p.get(6)), (0x20, false, 0));
}

#[test]
fn the_bits_of_a_letter() {
    let mut p = port();
    for (format, control, seen) in [(0, 0, 0x1f), (2, 0, 0x3f), (4, 0, 0x7f), (6, 0, 0xff), (0, 4, 0xff), (6, 4, 0xff)] {
        p.set(1, 0x10 | control);
        p.set(2, format);
        assert!(p.come(0xff));
        assert_eq!(p.get(6), seen, "{format} {control}");
    }
}

#[test]
fn whoever_does_not_take_them_stops_the_guest_and_loses_nothing() {
    let mut p = port();
    p.end.0.lock().unwrap().stuck = true;
    p.set(1, 0x28);
    let mut sent = Vec::new();
    // The guest looks each time whether there is room, as the data sheet says.
    while p.get(0) & 0x20 != 0 {
        assert!(sent.len() < 100, "it never says that it is full");
        p.set(6, sent.len() as u8);
        sent.push(sent.len() as u8);
    }
    assert!(!p.lines()[1]);
    p.end.0.lock().unwrap().stuck = false;
    let first = p.end.0.lock().unwrap().asked.iter().find_map(|(_, r)| if let Request::Send(l) = r { Some(l.as_slice().to_vec()) } else { None }).unwrap();
    assert!(p.answer(true, Answer::Done));
    assert_eq!((p.get(0) & 0x20, p.lines()[1]), (0x20, true));
    assert_eq!([first, p.out()].concat(), sent);
}

#[test]
fn turned_off_it_is_not_there() {
    let mut p = port();
    p.set(1, 0x90);
    assert!(p.come(7));
    p.machine.set_line(&p.slot, 0, true);
    p.set(1, 0xff);
    assert_eq!(((0..7).map(|n| p.get(n)).sum::<u8>(), p.lines()), (0, vec![false; 3]));
    p.machine.set_line(&p.slot, 0, false);
    assert_eq!((p.get(0), p.get(1), p.get(2)), (0x20, 0, 6));
}
