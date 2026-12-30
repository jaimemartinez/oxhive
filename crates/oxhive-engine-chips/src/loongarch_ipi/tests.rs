// Own
use super::*;
use std::sync::{Arc, Mutex};

fn setup() -> IpiSetup {
    IpiSetup(vec![0, 1, 5])
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ipi>(&setup());
    trial::laws::<Ipi>(&IpiSetup(vec![0]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ipi>(&setup(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Heard(Mutex<Vec<Other>>);
impl Sink for Heard {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap().push(Other::of(at, data));
        true
    }
}
struct Chip {
    slot: Arc<Slot>,
    door: Door,
    heard: Arc<Heard>,
}
fn chip() -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("ipi", Made::of::<Ipi>(setup()).unwrap()).unwrap();
    for (area, number) in (0..).zip(setup().0) {
        machine.place(&slot, area, Some((iocsr::SPACE, iocsr::at(number, BASE))));
    }
    let heard = Arc::new(Heard::default());
    machine.join_sink(&slot, 3, heard.clone(), 0);
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), slot, heard }
}
impl Chip {
    fn get(&mut self, number: u32, address: u32) -> u32 {
        let mut b = [0xee; 4];
        self.door.read(iocsr::SPACE, iocsr::at(number, address), &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, number: u32, address: u32, value: u32) {
        self.door.write(iocsr::SPACE, iocsr::at(number, address), &value.to_le_bytes());
    }
    fn set_wide(&mut self, number: u32, address: u32, value: u64) {
        self.door.write(iocsr::SPACE, iocsr::at(number, address), &value.to_le_bytes());
    }
    fn high(&self) -> [bool; 3] {
        let l = self.slot.holds().0;
        [0, 1, 2].map(|n| l.get(n).copied().unwrap_or(false))
    }
}

#[test]
fn one_interrupts_another() {
    let mut c = chip();
    c.set(5, 0x1004, 1 << 3);
    c.set(0, 0x1040, 5 << 16 | 3);
    assert_eq!((c.high(), c.get(5, 0x1000), c.get(0, 0x1000)), ([false, false, true], 8, 0));
    // Another bit, that is not on, waits until it is.
    c.set(0, 0x1040, 5 << 16 | 31);
    c.set(5, 0x100c, 8);
    assert_eq!((c.high(), c.get(5, 0x1000)), ([false; 3], 1 << 31));
    c.set(5, 0x1004, 1 << 31);
    assert_eq!(c.high(), [false, false, true]);
    c.set(5, 0x100c, u32::MAX);
    assert_eq!((c.high(), c.get(5, 0x1008), c.get(5, 0x100c)), ([false; 3], 0, 0));
}

/// The last number that there is, the one after it, and the highest that can be written.
#[test]
fn to_nobody_nothing_changes() {
    let mut c = chip();
    for n in [0, 1, 5] {
        c.set(n, 0x1004, u32::MAX);
    }
    for to in [2, 4, 6, 1023] {
        c.set(0, 0x1040, to << 16);
        c.set_wide(0, 0x1048, 0xffff_ffff_0000_0000 | u64::from(to) << 16);
        c.set_wide(0, 0x1158, 0xffff_ffff_0000_1008 | u64::from(to) << 16);
        c.set_wide(0, 0x1158, 0xffff_ffff_0000_1600 | u64::from(to) << 16);
    }
    assert_eq!((c.high(), c.heard.0.lock().unwrap().len()), ([false; 3], 0));
    for n in [0, 1, 5] {
        assert_eq!([c.get(n, 0x1000), c.get(n, 0x1020), c.get(n, 0x103c)], [0; 3]);
    }
}

#[test]
fn the_boxes() {
    let mut c = chip();
    c.set_wide(1, 0x1048, 0x1122_3344_0000_0000 | 5 << 16 | 7 << 2);
    c.set_wide(1, 0x1048, 0xaabb_ccdd_0000_0000 | 0b0101 << 27 | 5 << 16 | 7 << 2);
    assert_eq!((c.get(5, 0x103c), c.get(5, 0x1038), c.get(1, 0x103c)), (0xaa22_cc44, 0, 0));
    let mut b = [0; 8];
    c.door.read(iocsr::SPACE, iocsr::at(5, 0x1038), &mut b);
    assert_eq!(u64::from_le_bytes(b), 0xaa22_cc44_0000_0000);
    c.set_wide(5, 0x1020, 0x5566_7788_9900_1122);
    assert_eq!((c.get(5, 0x1020), c.get(5, 0x1024)), (0x9900_1122, 0x5566_7788));
    // Of 32 bits, neither of the two is there.
    c.set(1, 0x1048, 5 << 16 | 7 << 2);
    c.set(1, 0x1158, 5 << 16 | 0x103c);
    assert_eq!(c.get(5, 0x103c), 0xaa22_cc44);
}

#[test]
fn any_register_of_another() {
    let mut c = chip();
    c.set_wide(0, 0x1158, 1 << 34 | 1 << 16 | 0x1004);
    c.set_wide(0, 0x1158, 1 << 34 | 1 << 16 | 0x1008);
    assert_eq!((c.high(), c.get(1, 0x1000)), ([false, true, false], 4));
    c.set_wide(0, 0x1158, 0x1234_5678_0000_0000 | 0b1000 << 27 | 5 << 16 | 0x1c07);
    assert_eq!(*c.heard.0.lock().unwrap(), [Other { number: 5, address: 0x1c04, keeps: 0xff00_0000, value: 0x1234_5678 }]);
    // One that is told to send goes on to the one that it says, and there it ends.
    c.set(0, 0x1004, u32::MAX);
    c.set_wide(1, 0x1158, 7 << 32 | 5 << 16 | 0x1040);
    assert_eq!(c.get(0, 0x1000), 1 << 7);
}

#[test]
fn what_makes_no_sense_is_refused() {
    for bad in [vec![], vec![1, 0], vec![0, 0], vec![0, 1024]] {
        assert!(Ipi::new(IpiSetup(bad)).is_err());
    }
    assert!(Ipi::new(IpiSetup(vec![1023])).is_ok());
    let mut one = Ipi::new(IpiSetup(vec![0])).unwrap();
    let two = Ipi::new(IpiSetup(vec![0, 1])).unwrap();
    assert!(two.check(one.state()).is_err() && Ipi::new(IpiSetup(vec![7])).unwrap().check(one.state()).is_ok());
}
