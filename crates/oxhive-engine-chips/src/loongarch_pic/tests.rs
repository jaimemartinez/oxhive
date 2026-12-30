// Own
use super::*;
use std::sync::Arc;

const ALL: PicSetup = PicSetup { inputs: 32 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pic>(&ALL);
    trial::laws::<Pic>(&PicSetup { inputs: 1 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pic>(&ALL, &[include_str!("states/1.hex")]);
}

const AT: u64 = 0x1000_0000;
struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(inputs: u16) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("pic", Made::of::<Pic>(PicSetup { inputs }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    machine.reset_all(Reset::On);
    let mut c = Chip { door: machine.door(), machine, slot };
    // Each one to the input of its own number.
    (0..64).for_each(|n| c.door.write(Space::MEMORY, AT + 0x200 + n, &[n as u8]));
    c
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn line(&self, input: u16, high: bool) {
        self.machine.set_line(&self.slot, input, high);
    }
    fn high(&self) -> Vec<usize> {
        self.slot.holds().0.iter().enumerate().filter(|(_, h)| **h).map(|(n, _)| n).collect()
    }
}

#[test]
fn after_a_reset() {
    let mut c = chip(32);
    assert_eq!([c.get(0), c.get(4), c.get(0x20), c.get(0x24), c.get(0x60), c.get(0x3a0)], [0x0700_0000, 31 << 16 | 1, u32::MAX, u32::MAX, 0, 0]);
    assert_eq!([c.get(0x100), c.get(0x13c), c.get(0x140), c.get(0x23c), c.get(0x240)], [0x0101_0101, 0x0101_0101, 0, 0x3f3e_3d3c, 0]);
    assert_eq!(chip(1).get(4), 1);
}

#[test]
fn by_level() {
    let mut c = chip(32);
    c.line(2, true);
    assert_eq!((c.high(), c.get(0x3a0)), (vec![], 0));
    c.set(0x20, !0b1100);
    assert_eq!((c.high(), c.get(0x3a0)), (vec![2], 4));
    // It is not of those that are cleared.
    c.set(0x80, 4);
    assert_eq!(c.high(), [2]);
    c.set(0x20, u32::MAX);
    assert_eq!(c.high(), []);
    c.set(0x20, 0);
    c.line(3, true);
    assert_eq!(c.high(), [2, 3]);
    c.line(2, false);
    assert_eq!((c.high(), c.get(0x3a0)), (vec![3], 8));
}

#[test]
fn by_edge() {
    let mut c = chip(32);
    c.set(0x60, 1 << 31);
    c.set(0x20, 0);
    c.line(31, true);
    c.line(31, false);
    assert_eq!((c.high(), c.get(0x3a0)), (vec![31], 1 << 31));
    c.set(0x80, 1 << 31);
    assert_eq!((c.high(), c.get(0x3a0)), (vec![], 0));
    // One that comes while it is masked waits, and all those that one write opens come.
    c.set(0x20, u32::MAX);
    c.line(31, true);
    c.line(1, true);
    assert_eq!(c.high(), []);
    c.set(0x20, 0);
    assert_eq!(c.high(), [1, 31]);
}

#[test]
fn where_each_one_goes() {
    let mut c = chip(32);
    c.set(0x20, 0);
    c.line(5, true);
    c.line(6, true);
    for (to, high) in [(0, vec![0, 6]), (6, vec![6]), (31, vec![6, 31]), (32, vec![6]), (255, vec![6])] {
        c.door.write(Space::MEMORY, AT + 0x205, &[to]);
        assert_eq!(c.high(), high, "{to}");
    }
    c.line(6, false);
    assert_eq!(c.high(), []);
}

#[test]
fn an_input_that_there_is_not() {
    let mut c = chip(4);
    c.set(0x20, 0);
    c.set(0x24, 0);
    for n in [4, 31, 63, 64, u16::MAX] {
        c.line(n, true);
    }
    assert_eq!((c.high(), c.get(0x3a0)), (vec![], 0));
    c.line(3, true);
    assert_eq!(c.high(), [3]);
    // By writing what is served nobody asks.
    c.set(0x3a0, u32::MAX);
    assert_eq!(c.get(0x3a0), 8);
    for bad in [0, 33] {
        assert!(Pic::new(PicSetup { inputs: bad }).is_err());
    }
}
