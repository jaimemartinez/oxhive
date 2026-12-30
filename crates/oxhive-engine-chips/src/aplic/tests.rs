// Own
use super::*;
use std::sync::{Arc, Mutex};

const WIRES: AplicSetup = AplicSetup { first: 0, harts: 2, sources: 96, priorities: 7, messages: false, machine: true, children: 1, size: 0x8000 };
const MESSAGES: AplicSetup = AplicSetup { messages: true, ..WIRES };
const BELOW: AplicSetup = AplicSetup { machine: false, children: 0, ..WIRES };

#[test]
fn it_keeps_the_laws() {
    for setup in [WIRES, MESSAGES, BELOW, AplicSetup { messages: true, ..BELOW }, AplicSetup { sources: 33, harts: 1, priorities: 255, children: 3, ..WIRES }] {
        trial::laws::<Aplic>(&setup);
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Aplic>(&AplicSetup { sources: 32, ..WIRES }, &[include_str!("states/1.hex")]);
}

const AT: u64 = 0xc00_0000;
const UNDER: u64 = 0xd00_0000;
struct Chips {
    machine: Arc<Machine>,
    top: Arc<Slot>,
    below: Arc<Slot>,
    door: Door,
    sent: Arc<Mutex<Vec<(u64, u32)>>>,
}
/// The two domains, one under the other.
fn chips(messages: bool) -> Chips {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let top = AplicSetup { messages, ..WIRES };
    let one = machine.add("m", Made::of::<Aplic>(top).unwrap()).unwrap();
    let two = machine.add("s", Made::of::<Aplic>(AplicSetup { messages, ..BELOW }).unwrap()).unwrap();
    machine.place(&one, 0, Some((Space::MEMORY, AT)));
    machine.place(&two, 0, Some((Space::MEMORY, UNDER)));
    (1..top.sources).for_each(|n| machine.join(&one, top.given(0, n), &two, n));
    machine.join(&one, top.addresses(0), &two, BELOW.told());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    machine.reset_all(Reset::On);
    Chips { door: machine.door(), machine, top: one, below: two, sent }
}
impl Chips {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.top, n, high);
    }
    fn high(&self, of: &Arc<Slot>, hart: usize) -> bool {
        of.holds().0.get(hart).copied().unwrap_or(false)
    }
    fn sent(&self) -> Vec<(u64, u32)> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}
const fn source(n: u64) -> u64 {
    4 * n
}
const fn target(n: u64) -> u64 {
    0x3000 + 4 * n
}
const fn hart(n: u64) -> u64 {
    0x4000 + 32 * n
}

#[test]
fn what_it_says_of_itself() {
    let mut c = chips(false);
    assert_eq!(c.get(AT), 0x8000_0000);
    c.set(AT, u32::MAX);
    assert_eq!(c.get(AT), 0x8000_0100);
    let mut c = chips(true);
    c.set(AT, u32::MAX);
    assert_eq!(c.get(AT), 0x8000_0104);
    // Reserved ways are none, and one is only given to a domain that is there.
    for (value, is) in [(1, 1), (2, 0), (3, 0), (4, 4), (7, 7), (0xffff_f806, 6), (0x400, 0x400), (0x401, 0), (0x7ff, 0)] {
        c.set(AT + source(95), value);
        assert_eq!(c.get(AT + source(95)), is, "{value:#x}");
    }
    // The last domain has none below.
    c.set(UNDER + source(3), 0x400);
    assert_eq!(c.get(UNDER + source(3)), 0);
    // Number 0 is of nobody, 96 is not there.
    for at in [source(96), 0xffc, target(96), 0x3ffc, 0x1c0c, 0x1e0c, 0x4000, 0x7ffc] {
        c.set(AT + at, u32::MAX);
        assert_eq!(c.get(AT + at), 0, "{at:#x}");
    }
}

#[test]
fn with_wires() {
    let mut c = chips(false);
    let top = c.top.clone();
    c.set(AT, 0x100);
    // Its target is 0 until it is of somebody.
    c.set(AT + target(5), 1 << 18 | 3);
    assert_eq!(c.get(AT + target(5)), 0);
    for (n, way, priority) in [(5, 6, 3), (6, 4, 2), (7, 5, 2), (8, 7, 0)] {
        c.set(AT + source(n), way);
        c.set(AT + target(n), 1 << 18 | priority);
        c.set(AT + 0x1edc, n as u32);
    }
    assert_eq!((c.get(AT + target(5)), c.get(AT + target(8)), c.get(AT + 0x1e00)), (1 << 18 | 3, 1 << 18 | 1, 0xf << 5));
    // The one of low level asks since it was said that it was one, and that of the edge that goes down too.
    assert_eq!((c.get(AT + 0x1c00), c.get(AT + 0x1d00), c.high(&top, 1)), (1 << 7 | 1 << 8, 1 << 7 | 1 << 8, false));
    c.set(AT + 0x1ddc, 7);
    assert_eq!(c.get(AT + 0x1c00), 1 << 8);
    c.set(AT + source(7), 5);
    assert_eq!(c.get(AT + 0x1c00), 1 << 7 | 1 << 8);
    c.set(AT + 0x1ddc, 7);
    // And nothing with the line on the other side.
    c.set(AT + source(7), 4);
    assert_eq!(c.get(AT + 0x1c00), 1 << 8);
    c.set(AT + source(7), 5);
    c.set(AT + 0x1ddc, 7);
    c.line(8, true);
    c.line(5, true);
    c.line(6, true);
    c.set(AT + hart(1), 1);
    assert_eq!((c.high(&top, 0), c.high(&top, 1), c.get(AT + hart(1) + 0x18)), (false, true, 6 << 16 | 2));
    // That of an edge is taken; that of a level goes on.
    assert_eq!([c.get(AT + hart(1) + 0x1c), c.get(AT + hart(1) + 0x1c), c.get(AT + hart(1) + 0x1c)], [6 << 16 | 2, 5 << 16 | 3, 5 << 16 | 3]);
    c.set(AT + 0x1d00, 1 << 5);
    assert_eq!(c.get(AT + 0x1c00), 1 << 5);
    c.set(AT + hart(1) + 8, 3);
    assert_eq!((c.high(&top, 1), c.get(AT + hart(1) + 0x1c)), (false, 0));
    c.set(AT + hart(1) + 8, 0);
    c.line(5, false);
    assert_eq!((c.high(&top, 1), c.get(AT + 0x1c00)), (false, 0));
    // The edge that goes down.
    c.line(7, true);
    assert_eq!(c.get(AT + 0x1c00), 0);
    c.line(7, false);
    assert_eq!(c.get(AT + hart(1) + 0x1c), 7 << 16 | 2);
    // By hand, and only of one that is on.
    c.set(AT + 0x1cdc, 7);
    assert!(c.high(&top, 1));
    c.set(AT + 0x1fdc, 7);
    assert!(!c.high(&top, 1));
    c.set(AT + 0x1ddc, 7);
    assert_eq!(c.get(AT + 0x1c00), 0);
    // The forced one, until there is nothing to take.
    c.set(AT + hart(0), 1);
    c.set(AT + hart(0) + 4, 1);
    assert!(c.high(&top, 0));
    assert_eq!((c.get(AT + hart(0) + 0x1c), c.high(&top, 0)), (0, false));
    // One that is of nobody again keeps nothing.
    c.set(AT + source(5), 0);
    assert_eq!((c.get(AT + target(5)), c.get(AT + 0x1e00) >> 5 & 1), (0, 0));
}

#[test]
fn the_domain_below_has_what_is_given_to_it() {
    let mut c = chips(false);
    let (top, below) = (c.top.clone(), c.below.clone());
    c.line(9, true);
    c.set(AT, 0x100);
    c.set(UNDER, 0x100);
    c.set(UNDER + source(9), 6);
    c.set(UNDER + target(9), 1);
    c.set(UNDER + 0x1edc, 9);
    c.set(UNDER + hart(0), 1);
    assert!(!c.high(&below, 0));
    c.set(AT + source(9), 0x400);
    assert_eq!((c.high(&below, 0), c.high(&top, 0), c.get(UNDER + hart(0) + 0x18)), (true, false, 9 << 16 | 1));
    c.line(9, false);
    assert!(!c.high(&below, 0));
    c.line(9, true);
    c.set(AT + source(9), 0);
    assert!(!c.high(&below, 0));
}

#[test]
fn with_messages() {
    let mut c = chips(true);
    // Groups of two processors, each one in 16 MiB; the IMSIC of supervisor of each processor takes 8 KiB.
    let machine = [0x2400_0000 >> 12, 1 << 16 | 1 << 12];
    c.set(AT + 0x1bc0, machine[0]);
    c.set(AT + 0x1bc4, machine[1]);
    c.set(AT + 0x1bc8, 0x2800_0000 >> 12);
    c.set(AT + 0x1bcc, 1 << 20);
    assert_eq!([c.get(AT + 0x1bc0), c.get(AT + 0x1bc4), c.get(AT + 0x1bcc), c.get(UNDER + 0x1bc0)], [machine[0], machine[1], 1 << 20, 0]);
    // The one below cannot change them.
    c.set(UNDER + 0x1bc8, 0);
    c.set(AT, 0x100);
    c.set(UNDER, 0x100);
    c.set(AT + source(1), 6);
    c.set(AT + target(1), 3 << 18 | 5 << 12 | 40);
    assert_eq!(c.get(AT + target(1)), 3 << 18 | 40);
    c.set(AT + 0x1edc, 1);
    c.line(1, true);
    assert_eq!((c.sent(), c.get(AT + 0x1c00)), (vec![(0x2500_1000, 40)], 0));
    // Still high: it goes again when the guest says so, and not if it has gone down.
    c.set(AT + 0x2000, 1);
    c.set(AT + 0x2004, 1u32.swap_bytes());
    c.set(AT + 0x1c00, 2);
    assert_eq!(c.sent(), [(0x2500_1000, 40); 3]);
    c.line(1, false);
    c.set(AT + 0x2000, 1);
    assert_eq!((c.sent(), c.get(AT + 0x1c00)), (vec![], 0));
    // It comes while it is off, and goes with its line.
    c.set(AT + 0x1fdc, 1);
    c.line(1, true);
    assert_eq!(c.get(AT + 0x1c00), 2);
    c.line(1, false);
    assert_eq!(c.get(AT + 0x1c00), 0);
    // Below, with a guest.
    c.set(AT + source(2), 0x400);
    c.set(UNDER + source(2), 4);
    c.set(UNDER + target(2), 1 << 18 | 1 << 12 | 9);
    c.set(UNDER + 0x1edc, 2);
    c.line(2, true);
    assert_eq!(c.sent(), [(0x2800_3000, 9)]);
    // One that nobody asked for.
    c.set(AT + 0x3000, 1 << 18 | 1 << 12 | 77);
    assert_eq!((c.sent(), c.get(AT + 0x3000)), (vec![(0x2400_1000, 77)], 1 << 18 | 77));
    // The lock.
    c.set(AT + 0x1bc4, 1 << 31);
    c.set(AT + 0x1bc0, 5);
    c.set(AT + 0x1bc4, 0);
    assert_eq!((c.get(AT + 0x1bc0), c.get(AT + 0x1bc4)), (machine[0], 1 << 31));
    c.machine.reset_all(Reset::Machine);
    assert_eq!((c.get(AT + 0x1bc0), c.get(AT + 0x1bc4), c.get(UNDER + source(2))), (0, 0, 0));
}

#[test]
fn off_it_keeps_what_comes() {
    let mut c = chips(true);
    c.set(AT + source(3), 4);
    c.set(AT + target(3), 6);
    c.set(AT + 0x1edc, 3);
    c.line(3, true);
    assert_eq!((c.sent(), c.get(AT + 0x1c00)), (vec![], 8));
    c.set(AT, 0x100);
    assert_eq!((c.sent(), c.get(AT + 0x1c00)), (vec![(0, 6)], 0));
}

#[test]
fn what_does_not_fit_is_refused() {
    let no = |s: AplicSetup| assert!(Aplic::new(s).is_err(), "{s:?}");
    assert!(Aplic::new(AplicSetup { harts: 512, ..WIRES }).is_ok() && Aplic::new(AplicSetup { sources: 1024, harts: HARTS, children: 8, ..MESSAGES }).is_ok());
    no(AplicSetup { harts: 513, ..WIRES });
    no(AplicSetup { harts: HARTS + 1, ..MESSAGES });
    no(AplicSetup { sources: 1025, ..WIRES });
    no(AplicSetup { sources: 0, ..WIRES });
    no(AplicSetup { priorities: 6, ..WIRES });
    no(AplicSetup { priorities: 0, ..WIRES });
    no(AplicSetup { size: 0x3fff, ..MESSAGES });
    no(AplicSetup { children: 9, ..WIRES });
}
