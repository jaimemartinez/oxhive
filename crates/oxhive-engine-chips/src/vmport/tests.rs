// Own
use super::*;
use crate::keyboard;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for old in [false, true] {
        trial::laws::<VmPort>(&Setup { old, memory: 1 << 30, speeds: Some((3 << 32, 1_000_000)), ..Setup::default() });
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<VmPort>(&Setup::default(), &[include_str!("states/1.hex")]);
}

const PLACE: Space = Space(100);

/// Whoever moves the mouse.
#[derive(Clone, Default)]
struct Hand(Arc<Mutex<Vec<(Token, Request)>>>);
impl Outside for Hand {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().retain(|(t, _)| *t != token);
    }
}

struct Guest {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    keys: Arc<Slot>,
    door: Door,
    hand: Hand,
    back: Back,
}

fn guest(setup: Setup) -> Guest {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("vmport", Made::of::<VmPort>(setup).unwrap()).unwrap();
    let keys = machine.add("i8042", Made::of::<keyboard::Keyboard>(keyboard::Setup::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((PLACE, 0)));
    machine.place(&keys, 0, Some((Space::PORTS, 0x60)));
    machine.place(&keys, 1, Some((Space::PORTS, 0x64)));
    machine.join(&slot, MOUSE, &keys, keyboard::MOUSE_EVENT);
    let hand = Hand::default();
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(hand.clone())
    });
    machine.reset_all(Reset::On);
    Guest { door: machine.door(), machine, slot, keys, hand, back: back.unwrap() }
}

impl Guest {
    /// EAX to EDI after it.
    fn call(&mut self, order: u32, ebx: u32) -> [u32; 6] {
        self.call_with([MAGIC, ebx, order, PORT as u32, 7, 8])
    }
    fn call_with(&mut self, registers: [u32; 6]) -> [u32; 6] {
        for (n, r) in (0..).zip(registers) {
            self.door.write(PLACE, n * 4, &r.to_le_bytes());
        }
        self.door.write(PLACE, CALL, &[0; 4]);
        std::array::from_fn(|n| {
            let mut b = [0; 4];
            self.door.read(PLACE, n as u64 * 4, &mut b);
            u32::from_le_bytes(b)
        })
    }
    fn waiting(&mut self) -> u32 {
        self.call(40, 0)[0]
    }
    fn asked(&self) -> Option<Request> {
        self.hand.0.lock().unwrap().first().map(|(_, what)| what.clone())
    }
    fn does(&self, what: &[Input]) {
        let (token, _) = self.hand.0.lock().unwrap().remove(0);
        self.back.answer(token, Answer::Input(what.into()));
    }
    fn begins(&mut self, how: u32) {
        self.call(41, mouse::READ_ID);
        assert_eq!(self.waiting(), 1);
        assert_eq!(self.call(39, 1)[0], mouse::ID);
        self.call(41, how);
    }
}

#[test]
fn what_it_says_of_its_machine() {
    let uuid = std::array::from_fn(|n| n as u8);
    let mut g = guest(Setup { memory: 1 << 30, uuid, speeds: Some((3 << 32 | 5, 1_000_000_000)), x2apic: true, ..Setup::default() });
    assert_eq!(g.call(10, 0), [6, MAGIC, 2, PORT as u32, 7, 8]);
    assert_eq!(g.call(20, 0)[..2], [1 << 30, 0x1177]);
    assert_eq!(g.call(19, 0)[..4], [0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c]);
    assert_eq!(g.call(45, 0)[..3], [5, 3, 1_000_000_000]);
    assert_eq!(g.call(68, 0)[0], 8);
    // What there is not, and one that does not say the word.
    assert_eq!(g.call(1, 9), [u32::MAX, 9, 1, PORT as u32, 7, 8]);
    assert_eq!(g.call_with([1, 2, 10, 4, 5, 6]), [u32::MAX, 2, 10, 4, 5, 6]);
    let mut old = guest(Setup { old: true, ..Setup::default() });
    assert_eq!(old.call(10, 0)[..3], [6, MAGIC, 10]);
    assert_eq!((old.call(45, 1)[..2].to_vec(), old.call(68, 0)[0]), (vec![MAGIC, 1], MAGIC));
    assert_eq!(guest(Setup::default()).call(45, 0)[1], u32::MAX);
}

#[test]
fn its_mouse_says_where_it_is() {
    let mut g = guest(Setup::default());
    assert_eq!((g.waiting(), g.asked()), (0xffff_0000, None));
    g.begins(mouse::ABSOLUTE);
    assert_eq!(g.asked(), Some(Request::Input { with: inputs::PLACES }));
    // The other mouse is on, as its driver leaves it.
    g.door.write(Space::PORTS, 0x64, &[0xd4]);
    g.door.write(Space::PORTS, 0x60, &[0xf4]);
    let mut b = [0];
    g.door.read(Space::PORTS, 0x60, &mut b);
    assert_eq!((b[0], g.keys.holds().0[1]), (0xfa, false));

    g.does(&[Input::At { x: Input::EDGE, y: 0 }, Input::Button { button: 0, down: true }]);
    assert!(g.keys.holds().0[1], "it interrupts");
    assert_eq!(g.waiting(), 4);
    assert_eq!(g.call(39, 4)[..4], [mouse::LEFT, 0xffff, 0, 0]);
    g.does(&[Input::Wheel { away: 1, right: 0 }, Input::Button { button: 0, down: false }]);
    assert_eq!(g.call(39, 4)[..4], [0, 0xffff, 0, u32::MAX]);
    assert_eq!(g.waiting(), 0);
    // One that is away from the screen is at its edge.
    g.does(&[Input::At { x: 0xffff, y: 0x4000 }]);
    assert_eq!(g.call(39, 4)[..4], [0, 0xffff, 0x8000, 0]);
}

#[test]
fn its_mouse_says_how_much_it_moves() {
    let mut g = guest(Setup::default());
    g.begins(mouse::RELATIVE);
    assert_eq!(g.asked(), Some(Request::Input { with: inputs::MOVES }));
    g.does(&[Input::Move { right: 3, down: -2 }, Input::Move { right: 1, down: 0 }]);
    assert_eq!(g.call(39, 4)[..4], [mouse::MOVED, 4, -2i32 as u32, 0]);
    // To change how it says it forgets what was asked for.
    g.call(41, mouse::ABSOLUTE);
    assert_eq!((g.asked(), g.hand.0.lock().unwrap().len()), (Some(Request::Input { with: inputs::PLACES }), 1));
}

#[test]
fn one_that_nobody_reads_is_added_up() {
    let mut g = guest(Setup::default());
    g.begins(mouse::RELATIVE);
    let mut times = 0;
    while g.asked().is_some() {
        g.does(&[Input::Move { right: 1, down: 0 }]);
        times += 1;
        assert!(times < 100);
    }
    let mut right = 0;
    while g.waiting() & 0xffff != 0 {
        right += g.call(39, 4)[1];
    }
    assert_eq!((right, g.asked().is_some()), (times, true));
}

#[test]
fn it_is_not_asked_for_more_than_there_is() {
    for n in [0, 2, 7, u32::MAX] {
        let mut g = guest(Setup::default());
        g.call(41, mouse::READ_ID);
        g.call(39, n);
        assert_eq!((g.waiting(), g.asked()), (0xffff_0001, None), "{n}");
        g.machine.reset(&g.slot, Reset::Machine);
        assert_eq!(g.waiting(), 0xffff_0000);
    }
}
