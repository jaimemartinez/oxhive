// Own
use super::*;
use std::sync::{Arc, Mutex};

const SETUP: super::Setup = super::Setup { shift: 4, swapped: false, disabled: false, legacy: true };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Escc>(&SETUP);
    trial::laws::<Escc>(&super::Setup { shift: 0, swapped: true, disabled: true, legacy: false });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Escc>(&SETUP, &[include_str!("states/1.hex")]);
}

#[test]
fn what_it_is_made_with_is_looked_at() {
    let make = |o: &[(&str, &str)]| KIND.make(&Options(o.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()));
    assert!(make(&[("it_shift", "4"), ("frequency", "3686400"), ("chnAtype", "0")]).is_ok());
    for bad in [("it_shift", "29"), ("it_shift", "256"), ("chnAtype", "1"), ("chnBtype", "2")] {
        assert!(make(&[bad]).is_err(), "{bad:?}");
    }
}

/// What went out by A and by B, and what is asked of each one.
#[derive(Default)]
struct Cables {
    out: [Vec<u8>; 2],
    asked: Vec<(Token, u8, bool)>,
    stuck: bool,
}
struct End(Arc<Mutex<Cables>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Of { drive, what } = what else { panic!("{what:?}") };
        let mut c = self.0.lock().unwrap();
        if let Request::Send(letters) = &*what {
            c.out[usize::from(drive)].extend(letters.as_slice());
            if !c.stuck {
                return Some(Answer::Done);
            }
            c.asked.push((token, drive, true));
        } else {
            c.asked.push((token, drive, false));
        }
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|a| a.0 != token);
    }
}

struct Mac {
    slot: Arc<Slot>,
    door: Door,
    cables: Arc<Mutex<Cables>>,
    back: Back,
}
fn mac() -> Mac {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("escc", Made::of::<Escc>(SETUP).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.place(&slot, 1, Some((Space::MEMORY, 0x1000)));
    let cables = Arc::new(Mutex::new(Cables::default()));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(End(cables.clone()))
    });
    machine.reset_all(Reset::On);
    Mac { door: machine.door(), slot, cables, back: back.unwrap() }
}
impl Mac {
    fn put(&mut self, at: u64, value: u8) {
        self.door.write(Space::MEMORY, at, &[value]);
    }
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    /// A register of a port, by its number.
    fn set(&mut self, n: usize, register: u8, value: u8) {
        self.put(n as u64 * 0x20, register & 7 | register & 8);
        self.put(n as u64 * 0x20, value);
    }
    fn see(&mut self, n: usize, register: u8) -> u8 {
        self.put(n as u64 * 0x20, register);
        self.get(n as u64 * 0x20)
    }
    fn letter(&mut self, n: usize) -> u8 {
        self.get(n as u64 * 0x20 + 0x10)
    }
    fn say(&mut self, n: usize, letter: u8) {
        self.put(n as u64 * 0x20 + 0x10, letter);
    }
    fn answer(&mut self, n: usize, sent: bool, answer: Answer) {
        let token = {
            let mut c = self.cables.lock().unwrap();
            let at = c.asked.iter().position(|a| (a.1, a.2) == (outside(n), sent)).unwrap();
            c.asked.remove(at).0
        };
        self.back.answer(token, answer);
    }
    fn lines(&self) -> [bool; 2] {
        let holds = self.slot.holds();
        [holds.0[0], holds.0[1]]
    }
}

#[test]
fn it_sends() {
    let mut m = mac();
    assert_eq!((m.see(A, r::STATUS), m.see(B, r::STATUS)), (status::EMPTY, status::EMPTY));
    // Turned off, it says nothing.
    m.say(A, b'x');
    m.set(A, w::SENDS, SENDS_ON);
    m.set(A, w::INTERRUPTS, SENDS_INTERRUPT);
    m.say(A, b'a');
    assert_eq!((m.lines(), m.see(A, r::PENDING), m.see(B, r::VECTOR)), ([false, true], 0x10, 8));
    m.put(0x20, command::SENT_SEEN);
    assert_eq!((m.lines(), m.see(A, r::PENDING), m.see(B, r::VECTOR)), ([false, false], 0, NONE));
    m.set(B, w::SENDS, SENDS_ON);
    m.say(B, b'b');
    assert_eq!(m.cables.lock().unwrap().out, [vec![b'a'], vec![b'b']]);
}

#[test]
fn a_cable_that_is_stuck_makes_the_guest_wait() {
    let mut m = mac();
    m.cables.lock().unwrap().stuck = true;
    m.set(B, w::SENDS, SENDS_ON);
    for n in 0..33 {
        assert_eq!(m.see(B, r::STATUS), status::EMPTY);
        m.say(B, n);
    }
    assert_eq!(m.see(B, r::STATUS), 0);
    m.answer(B, true, Answer::Done);
    assert_eq!(m.see(B, r::STATUS), status::EMPTY);
    assert_eq!(m.cables.lock().unwrap().out[1], (0..33).collect::<Vec<u8>>());
}

#[test]
fn it_hears() {
    let mut m = mac();
    m.answer(A, false, Answer::Letters(Letters::of(b"hi")));
    // Nothing comes in until the guest wants it.
    assert_eq!(m.see(A, r::STATUS), status::EMPTY);
    m.set(A, w::INTERRUPTS, 0x10);
    m.set(A, w::RECEIVES, RECEIVES_ON);
    assert_eq!((m.lines(), m.see(A, r::STATUS), m.see(A, r::PENDING), m.see(B, r::VECTOR)), ([false, true], status::EMPTY | status::ARRIVED, 0x20, 0xc));
    assert_eq!((m.letter(A), m.lines()), (b'h', [false, true]));
    assert_eq!((m.letter(A), m.lines(), m.see(A, r::STATUS)), (b'i', [false, false], status::EMPTY));
    // The other one says it in its own line and in the registers of this one.
    m.set(B, w::INTERRUPTS, 0x10);
    m.set(B, w::RECEIVES, RECEIVES_ON);
    m.answer(B, false, Answer::Letters(Letters::of(b"b")));
    assert_eq!((m.lines(), m.see(A, r::PENDING), m.see(B, r::VECTOR)), ([true, false], 4, 4));
}

/// The original leaves the line of a port up for what the other one had, until something happens in it.
#[test]
fn a_line_says_only_what_its_port_has() {
    let mut m = mac();
    for n in [A, B] {
        m.set(n, w::INTERRUPTS, 0x12);
        m.set(n, w::RECEIVES, RECEIVES_ON);
        m.set(n, w::SENDS, SENDS_ON);
    }
    m.answer(B, false, Answer::Letters(Letters::of(b"b")));
    m.say(A, b'a');
    m.put(0x20, command::SENT_SEEN);
    assert_eq!(m.lines(), [true, false]);
    m.letter(B);
    assert_eq!(m.lines(), [false, false]);
}

/// The original never ends a break, and a guest that hears of it hangs in its interrupt.
#[test]
fn a_break_ends_when_it_is_seen() {
    let mut m = mac();
    m.set(A, w::EDGES, status::BREAK);
    m.answer(A, false, Answer::Break);
    assert_eq!((m.lines(), m.see(A, r::STATUS)), ([false, true], status::EMPTY | status::BREAK));
    m.put(0x20, command::STATUS_SEEN);
    assert_eq!((m.lines(), m.see(A, r::STATUS)), ([false, false], status::EMPTY));
}

#[test]
fn it_begins_again_by_itself() {
    let mut m = mac();
    m.set(A, w::SPEED_LOW, 0x12);
    m.set(A, w::SPEED_HIGH, 0x34);
    m.set(A, w::MASTER, 0xc0);
    assert_eq!((m.see(A, r::STATUS), m.see(A, r::SPECIAL), m.see(A, w::SPEED_LOW), m.see(A, w::SPEED_HIGH)), (0x44, EIGHT_BITS, 0x12, 0x34));
    // It hears itself after that.
    m.set(A, w::SENDS, SENDS_ON);
    m.say(A, 0x5a);
    assert_eq!(m.letter(A), 0x5a);
    assert!(m.cables.lock().unwrap().out[0].is_empty());
}

#[test]
fn it_has_an_older_order() {
    let mut m = mac();
    m.put(0x1002, w::SENDS);
    m.put(0x1002, SENDS_ON);
    m.put(0x1006, b'a');
    m.put(0x1000, w::SENDS);
    m.put(0x1000, SENDS_ON);
    m.put(0x1004, b'b');
    assert_eq!(m.cables.lock().unwrap().out, [vec![b'a'], vec![b'b']]);
    assert_eq!((m.get(0x1000), m.get(0x1002), m.get(0x1080)), (status::EMPTY, status::EMPTY, 0));
}
