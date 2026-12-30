// Own
use super::*;
use std::sync::Arc;

fn setup() -> XicsSetup {
    XicsSetup { servers: vec![0, 8], first: 0x1000, sources: 100, taken: vec![(0x1000, source::MESSAGE), (0x1001, source::LEVEL), (0x1063, source::MESSAGE)] }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Xics>(&setup());
    trial::laws::<Xics>(&XicsSetup { servers: vec![3], first: 16, sources: 1, taken: Vec::new() });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Xics>(&setup(), &[include_str!("states/1.hex")]);
}

const OF: Space = Space(4);
const SOURCES: u64 = 1 << 32;

struct Has {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
impl Has {
    fn new() -> Has {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("xics", Made::of::<Xics>(setup()).unwrap()).unwrap();
        machine.place(&slot, ICP, Some((OF, 0)));
        machine.place(&slot, ICS, Some((OF, SOURCES)));
        machine.reset_all(Reset::On);
        Has { door: machine.door(), machine, slot }
    }
    fn get(&mut self, at: u64, len: usize) -> u64 {
        let mut b = [0; 8];
        self.door.read(OF, at, &mut b[..len]);
        Order::Big.number(&b[..len])
    }
    fn put(&mut self, at: u64, len: usize, value: u64) {
        let mut b = [0; 8];
        Order::Big.bytes(value, &mut b[..len]);
        self.door.write(OF, at, &b[..len]);
    }
    fn urgency(&mut self, p: u64, to: u8) {
        self.put(p * REGISTERS + register::XIRR, 1, to.into());
    }
    fn takes(&mut self, p: u64) -> u64 {
        self.get(p * REGISTERS + register::XIRR, 4)
    }
    fn ends(&mut self, p: u64, xirr: u64) {
        self.put(p * REGISTERS + register::XIRR, 4, xirr);
    }
    fn route(&mut self, n: u64, server: u64, priority: u8) {
        self.put(SOURCES + n * 8, 8, server << 32 | u64::from(priority) << 24 | u64::from(priority) << 16);
    }
    fn high(&self) -> [bool; 2] {
        let l = self.slot.holds().0;
        [0, 1].map(|n| l.get(n).copied().unwrap_or(false))
    }
}

#[test]
fn a_message_goes_to_its_processor() {
    let mut h = Has::new();
    h.route(0, 8, 5);
    let messages = 100;
    h.machine.message(&h.slot, messages, 0, 0x1000);
    // Its urgency is 0: nothing goes in until it lets it.
    assert_eq!(h.high(), [false; 2]);
    h.urgency(1, 5);
    assert_eq!(h.high(), [false; 2]);
    h.urgency(1, 0xff);
    assert_eq!((h.high(), h.get(REGISTERS, 4)), ([false, true], 0xff00_1000));
    assert_eq!((h.takes(1), h.high()), (0xff00_1000, [false; 2]));
    assert_eq!(h.takes(1), 0x0500_0000);
    h.ends(1, 0xff00_1000);
    assert_eq!((h.high(), h.get(REGISTERS, 4)), ([false; 2], 0xff00_0000));
    // Closed, it is not lost.
    h.route(0, 8, LEAST);
    h.machine.message(&h.slot, messages, 0, 0x1000);
    assert_eq!(h.high(), [false; 2]);
    h.route(0, 8, 6);
    assert_eq!(h.takes(1), 0xff00_1000);
}

#[test]
fn one_of_level_comes_back_while_it_is_up() {
    let mut h = Has::new();
    h.urgency(0, 0xff);
    h.route(1, 0, 4);
    h.machine.set_line(&h.slot, 1, true);
    assert_eq!(h.takes(0), 0xff00_1001);
    h.ends(0, 0xff00_1001);
    assert_eq!(h.takes(0), 0xff00_1001);
    h.machine.set_line(&h.slot, 1, false);
    h.ends(0, 0xff00_1001);
    assert_eq!((h.high(), h.takes(0)), ([false; 2], 0xff00_0000));
}

#[test]
fn the_more_urgent_one_goes_first() {
    let mut h = Has::new();
    h.urgency(0, 0xff);
    h.route(0, 0, 7);
    h.route(99, 0, 3);
    h.machine.set_line(&h.slot, 0, true);
    h.put(register::MFRR, 1, 5);
    assert_eq!(h.get(0, 4), 0xff00_0002);
    h.machine.set_line(&h.slot, 99, true);
    assert_eq!(h.takes(0), 0xff00_1063);
    h.put(register::MFRR, 1, 0xff);
    h.ends(0, 0xff00_1063);
    assert_eq!(h.takes(0), 0xff00_1000);
    // To a processor that is not there it waits.
    h.ends(0, 0xff00_1000);
    h.route(0, 1, 7);
    h.machine.set_line(&h.slot, 0, false);
    h.machine.set_line(&h.slot, 0, true);
    assert_eq!(h.high(), [false; 2]);
    h.route(0, 0, 7);
    h.urgency(0, 0xfe);
    h.urgency(0, 0xff);
    assert_eq!(h.takes(0), 0xff00_1000);
}

#[test]
fn what_is_past_the_last_one_changes_nothing() {
    let mut h = Has::new();
    let before = h.machine.take();
    h.route(100, 0, 1);
    h.put(2 * REGISTERS + register::XIRR, 1, 0xff);
    for data in [0, 0xfff, 0x1064, u64::from(u32::MAX), u64::MAX] {
        h.machine.message(&h.slot, 100, 0, data);
    }
    h.ends(0, 0x00ff_ffff);
    h.ends(1, 0x0000_1064);
    assert_eq!(before, h.machine.take());
    let no = |s: XicsSetup| assert!(Xics::new(s).is_err());
    no(XicsSetup { servers: vec![1, 1], ..setup() });
    no(XicsSetup { servers: Vec::new(), ..setup() });
    no(XicsSetup { sources: 0, ..setup() });
    no(XicsSetup { first: 0, ..setup() });
    no(XicsSetup { taken: vec![(0x1064, source::LEVEL)], ..setup() });
}
