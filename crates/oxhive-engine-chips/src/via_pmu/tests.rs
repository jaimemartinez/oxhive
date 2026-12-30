// Own
use super::*;
use crate::mos6522::register;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<ViaPmu>(&super::Setup { bus: true });
    trial::laws::<ViaPmu>(&super::Setup { bus: false });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<ViaPmu>(&super::Setup { bus: true }, &[include_str!("states/1.hex")]);
}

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
fn guest(bus: bool) -> Guest {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("pmu", Made::of::<ViaPmu>(super::Setup { bus }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(Person(seen.clone()))
    });
    machine.reset(&slot, Reset::On);
    let mut g = Guest { door: machine.door(), machine, slot, back: back.unwrap(), seen };
    g.put(register::B_OUT, wire::ASKS);
    g.put(register::ENABLED, 0x84);
    g
}
impl Guest {
    fn get(&mut self, register: u8) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, u64::from(register) << 9, &mut b);
        b[0]
    }
    fn put(&mut self, register: u8, value: u8) {
        self.door.write(Space::MEMORY, u64::from(register) << 9, &[value]);
    }
    fn wait(&mut self, ns: u64) {
        let to = self.machine.clock.now().after(ns);
        self.machine.step(to).unwrap();
    }
    fn pass(&mut self) -> u8 {
        self.put(register::B, 0);
        assert_eq!(self.get(register::B) & (wire::ASKS | wire::TAKEN), 0);
        assert!(self.slot.holds().0[0]);
        self.put(register::B, wire::ASKS);
        assert_eq!(self.get(register::B) & wire::TAKEN, wire::TAKEN);
        self.get(register::SHIFT)
    }
    fn says(&mut self, order: u8, with: &[u8]) -> Vec<u8> {
        let [sends, gets] = lengths(order);
        self.put(register::CONTROL, SHIFTS_OUT);
        let len = [with.len() as u8];
        for b in [order].iter().chain(if sends.is_none() { &len[..] } else { &[] }).chain(with) {
            self.put(register::SHIFT, *b);
            self.pass();
        }
        self.put(register::CONTROL, 0);
        let n = gets.unwrap_or_else(|| self.pass());
        (0..n).map(|_| self.pass()).collect()
    }
    fn asks(&self) -> bool {
        self.slot.holds().0[1]
    }
}

#[test]
fn its_orders() {
    let mut g = guest(true);
    assert_eq!((g.says(order::VERSION, &[]), g.says(order::DOWNLOAD, &[]), g.says(order::COVER, &[])), (vec![1], vec![0x62], vec![0]));
    assert_eq!(g.says(order::SET_TIME, &[0xc0, 0, 0, 5]), []);
    g.wait(2 * Ns::SECOND);
    assert_eq!(g.says(order::GET_TIME, &[]), [0xc0, 0, 0, 7]);
    assert_eq!((g.says(order::POWER_EVENTS, &[0]), g.says(order::POWER_EVENTS, &[1, 2, 3])), (vec![0, 0], vec![]));
    // Those that it does not know.
    assert_eq!((g.says(0x39, &[]), g.says(0x12, &[1, 2, 3]), g.says(0x1a, &[])), (vec![0; 20], vec![], vec![]));
    g.says(order::TURN_OFF, b"MATE");
    assert!(g.seen.lock().unwrap().told.is_empty());
    g.says(order::TURN_OFF, b"MATT");
    assert!(matches!(g.seen.lock().unwrap().told[..], [Tell::PowerOff]));
}

#[test]
fn each_second() {
    let mut g = guest(false);
    assert!(!g.asks());
    g.wait(Ns::SECOND);
    assert!(g.asks());
    assert_eq!((g.says(order::WHY, &[]), g.asks()), (vec![why::SECOND], false));
    g.says(order::MASK, &[why::BUS]);
    g.wait(Ns::SECOND);
    assert!(!g.asks());
    assert_eq!(g.says(order::WHY, &[]), [why::SECOND]);
}

#[test]
fn its_bus() {
    let mut g = guest(true);
    g.says(order::MASK, &[why::BUS]);
    assert_eq!(g.says(order::BUS, &[0x2f, 0, 0]), []);
    assert_eq!((g.asks(), g.says(order::WHY, &[]), g.asks()), (true, vec![why::BUS, 1, 2, 2, 1], false));
    // There is nobody there, and one that says that it brings more than it does.
    for bad in [[0x5f, 0, 0], [0x2f, 0, 1]] {
        g.says(order::BUS, &bad);
        assert_eq!(g.says(order::WHY, &[]), [why::BUS, 0]);
    }
    g.says(order::BUS, &[0, 0x86, 0xff, 0xff]);
    let token = g.seen.lock().unwrap().asked.iter().find(|a| a.1 == inputs::KEYS).unwrap().0;
    g.back.answer(token, Answer::Input([Input::Key { usage: 7 << 16 | 4, down: true }].into()));
    g.wait(20_000_000);
    assert!(g.asks());
    assert_eq!(g.says(order::WHY, &[]), [why::BUS | why::BY_ITSELF, 0x2c, 0, 0xff]);
    // Without a bus nobody says anything.
    let mut g = guest(false);
    g.says(order::BUS, &[0x2f, 0, 0]);
    assert_eq!((g.says(order::WHY, &[]), g.seen.lock().unwrap().asked.len()), (vec![0], 0));
}
