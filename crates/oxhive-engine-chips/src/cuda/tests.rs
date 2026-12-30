// Own
use super::*;
use std::sync::{Arc, Mutex};

const SETUP: super::Setup = super::Setup { timebase: 16_600_000 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Cuda>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Cuda>(&SETUP, &[include_str!("states/1.hex")]);
}

/// What it asked and what it told.
#[derive(Default)]
struct Seen {
    asked: Vec<(Token, u8)>,
    told: Vec<Tell>,
}
struct Person(Arc<Mutex<Seen>>);
impl Outside for Person {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Input { with } = what else { panic!("{what:?}") };
        self.0.lock().unwrap().asked.push((token, with));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|(t, _)| *t != token);
    }
    fn tell(&mut self, what: Tell) {
        self.0.lock().unwrap().told.push(what);
    }
}

struct Guest {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    back: Back,
    seen: Arc<Mutex<Seen>>,
}

fn guest() -> Guest {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("cuda", Made::of::<Cuda>(SETUP).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(Person(seen.clone()))
    });
    machine.reset(&slot, Reset::On);
    let mut g = Guest { door: machine.door(), machine, slot, back: back.unwrap(), seen };
    // Nothing goes, and both wires of the guest are let go.
    g.put(register::B_OUT, wire::TAKEN | wire::GOES);
    g.put(register::B, wire::TAKEN | wire::GOES);
    g.put(register::ENABLED, 0x84);
    g.told();
    g
}

impl Guest {
    fn get(&mut self, register: u8) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, at(register), &mut b);
        b[0]
    }
    fn put(&mut self, register: u8, value: u8) {
        self.door.write(Space::MEMORY, at(register), &[value]);
    }
    fn wait(&mut self, ns: u64) {
        let to = self.machine.clock.now().after(ns);
        self.machine.step(to).unwrap();
    }
    /// Waits for it to tell that the byte is there, and takes it.
    fn told(&mut self) -> u8 {
        self.wait(LATER);
        assert!(self.slot.holds().0[0]);
        let byte = self.get(register::SHIFT);
        assert!(!self.slot.holds().0[0]);
        byte
    }
    fn turn(&mut self) {
        let b = self.get(register::B);
        self.put(register::B, b ^ wire::TAKEN);
    }
    /// Says something and hears what it answers.
    fn says(&mut self, what: &[u8]) -> Vec<u8> {
        self.put(register::CONTROL, 0x1c);
        for (n, byte) in what.iter().enumerate() {
            self.put(register::SHIFT, *byte);
            if n == 0 { self.put(register::B, wire::TAKEN) } else { self.turn() }
            self.told();
        }
        self.put(register::CONTROL, 0xc);
        self.put(register::B, wire::TAKEN | wire::GOES);
        self.told();
        self.hears()
    }
    fn hears(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        while self.get(register::B) & wire::ASKS == 0 {
            if all.is_empty() { self.put(register::B, wire::TAKEN) } else { self.turn() }
            all.push(self.told());
        }
        self.put(register::B, wire::TAKEN | wire::GOES);
        self.told();
        all
    }
    fn does(&mut self, what: Input) {
        let with = if matches!(what, Input::Key { .. }) { inputs::KEYS } else { inputs::MOVES };
        let token = {
            let mut seen = self.seen.lock().unwrap();
            let n = seen.asked.iter().position(|(_, w)| *w == with).unwrap();
            seen.asked.remove(n).0
        };
        self.back.answer(token, Answer::Input([what].into()));
    }
}

#[test]
fn it_says_the_time() {
    let mut g = guest();
    assert_eq!(g.says(&[1, order::SET_TIME, 0xc0, 0, 0, 5]), [1, 0, order::SET_TIME]);
    g.wait(2 * Ns::SECOND);
    let time = g.says(&[1, order::GET_TIME]);
    assert_eq!((&time[..6], time[6]), (&[1, 0, order::GET_TIME, 0xc0, 0, 0][..], 7));
    assert_eq!(g.says(&[1, order::GET_TIME, 1]), [2, PARAMETERS, 1, order::GET_TIME]);
    assert_eq!(g.says(&[1, 0x77]), [2, UNKNOWN, 1, 0x77]);
    assert_eq!(g.says(&[1, order::RATE, 0]), [2, PARAMETERS, 1, order::RATE]);
    assert_eq!(g.says(&[1, order::TURN_OFF]), [1, 0, order::TURN_OFF]);
    assert!(g.seen.lock().unwrap().told.iter().any(|t| matches!(t, Tell::PowerOff)));
}

#[test]
fn its_bus() {
    let mut g = guest();
    assert_eq!((g.says(&[0, 0x2f]), g.says(&[0, 0x5f]), g.says(&[0, 0x2c])), (vec![0, 0, 2, 1], vec![0, 2, 0x5f], vec![0, 0, 0x2c]));
    g.does(Input::Key { usage: 7 << 16 | 4, down: true });
    // Nobody hears of it until the guest wants it to ask by itself.
    g.wait(100_000_000);
    assert_eq!(g.get(register::B) & wire::ASKS, wire::ASKS);
    assert_eq!(g.says(&[1, order::ASK, 1]), [1, 0, order::ASK]);
    g.wait(20_000_000);
    g.told();
    assert_eq!(g.hears(), [0, FOUND, 0x2c, 0, 0xff]);
}

/// Mac OS measures the clock of the processor with the first timer: so many turns in a second.
#[test]
fn its_timer_goes_with_the_processor() {
    let mut g = guest();
    g.put(register::T1_LOW, 0xff);
    g.put(register::T1_HIGH, 0xff);
    g.wait(10_000_000);
    let gone = 0xffff - (u16::from(g.get(register::T1_HIGH)) << 8 | u16::from(g.get(register::T1_LOW)));
    assert_eq!(gone, 7833);
}
