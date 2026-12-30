// Own
use super::*;
use std::sync::Arc;

const SETUP: Setup = Setup { frequency: 16_000_000 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Timer>(&SETUP);
    trial::laws::<Timer>(&Setup { frequency: 1 });
    trial::laws::<Timer>(&Setup { frequency: u64::MAX });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Timer>(&SETUP, &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("timer1", Made::of::<Timer>(SETUP).unwrap()).unwrap();
    for (area, at) in [(0, 0x80), (1, 0x6f), (2, 0x36)] {
        machine.place(&slot, area, Some((Space::MEMORY, at)));
    }
    machine.reset_all(Reset::On);
    machine.clock.start();
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn set(&mut self, at: u64, value: u8) {
        self.door.write(Space::MEMORY, at, &[value]);
    }
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    /// The high one first to write, and the low one to read.
    fn set_two(&mut self, at: u64, value: u16) {
        let [low, high] = value.to_le_bytes();
        self.set(at + 1, high);
        self.set(at, low);
    }
    fn count(&mut self) -> u16 {
        u16::from_le_bytes([self.get(0x84), self.get(0x85)])
    }
    fn go(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn lines(&self) -> Vec<usize> {
        self.slot.holds().0.iter().enumerate().filter(|(_, l)| **l).map(|(n, _)| n).collect()
    }
}

#[test]
fn it_counts_and_stands_still() {
    let mut c = chip();
    c.go(1000);
    assert_eq!(c.count(), 0);
    // By 8: 500 ns each.
    c.set(0x81, 2);
    c.go(499);
    assert_eq!(c.count(), 0);
    c.go(1);
    assert_eq!(c.count(), 1);
    c.go(500 * 0x1233);
    assert_eq!(c.count(), 0x1234);
    c.set(0x81, 0);
    c.go(100_000);
    assert_eq!(c.count(), 0x1234);
    c.set_two(0x84, 0xfffe);
    c.set(0x81, 1);
    c.go(62 * 3);
    // The last one is the first one of the next round.
    assert_eq!(c.count(), 2);
    // By a pin it does not go.
    c.set(0x81, 6);
    c.go(100_000);
    assert_eq!(c.count(), 2);
}

#[test]
fn it_interrupts_at_the_place_and_again_in_each_round() {
    let mut c = chip();
    c.set_two(0x88, 99);
    c.set_two(0x8a, 40);
    // The third is out of the way: at 0 it would be arrived at in each round too.
    c.set_two(0x8c, 0xffff);
    c.set(0x6f, 6);
    // Up to the first one to compare with, by 64: 4 us each.
    c.set(0x81, 0x0b);
    c.go(4000 * 40 - 1);
    assert!(c.lines().is_empty());
    c.go(1);
    assert_eq!((c.lines(), c.get(0x36)), (vec![2], 4));
    c.go(4000 * 59);
    assert_eq!((c.lines(), c.get(0x36), c.count()), (vec![1, 2], 6, 0));
    // A 1 clears what happened.
    c.set(0x36, 2);
    assert_eq!((c.lines(), c.get(0x36)), (vec![2], 4));
    c.go(4000 * 99);
    assert_eq!((c.lines(), c.get(0x36)), (vec![1, 2], 6));
    // It does not overflow in this way.
    c.go(4000 * 0x20000);
    assert_eq!(c.get(0x36), 6);
    c.set(0x6f, 0);
    assert!(c.lines().is_empty());
}

#[test]
fn what_happens_without_an_interrupt_wakes_nobody_and_is_noted() {
    let mut c = chip();
    c.set(0x81, 1);
    c.set_two(0x88, 10);
    assert_eq!(c.machine.next_due(), None);
    c.go(62 * 10);
    assert_eq!((c.get(0x36), c.lines()), (2, vec![]));
    c.set(0x36, 2);
    assert_eq!(c.get(0x36), 0);
    c.go(62 * 0xffff);
    assert_eq!(c.get(0x36) & 1, 1);
    // To ask for it now is not to have it.
    c.set(0x6f, 1);
    assert!(c.lines().is_empty());
    c.go(62 * 0xffff);
    assert_eq!(c.lines(), [4]);
}

#[test]
fn the_top_goes_only_in_its_way() {
    let mut c = chip();
    c.set_two(0x86, 0x1234);
    assert_eq!((c.get(0x86), c.get(0x87)), (0, 0));
    c.set(0x81, 0x18);
    c.set_two(0x86, 0x0102);
    assert_eq!((c.get(0x86), c.get(0x87)), (2, 1));
    c.set(0x6f, 0x20);
    c.set(0x81, 0x1a);
    c.go(500 * 0x102);
    assert_eq!((c.lines(), c.count()), (vec![0], 0));
}

#[test]
fn a_round_of_one_does_not_wake_it_without_rest() {
    let mut c = chip();
    c.set_two(0x88, 1);
    c.set(0x6f, 2);
    c.set(0x81, 9);
    let calls = |c: &Chip| c.slot.spent().calls.iter().sum::<u64>();
    let before = calls(&c);
    c.go(1_000_000);
    let calls = calls(&c) - before;
    assert!((400..=520).contains(&calls), "{calls} in a millisecond");
    assert_eq!(c.lines(), [1]);
}

#[test]
fn to_save_it_begins_again_and_goes_on() {
    let mut c = chip();
    c.set(0x81, 2);
    c.set_two(0x88, 5);
    c.set(0x6f, 2);
    c.go(500 * 7);
    assert_eq!(c.lines(), [1]);
    c.machine.set_line(&c.slot, 0, true);
    assert_eq!((c.lines(), c.count(), c.get(0x81)), (vec![], 0, 2));
    c.go(500 * 5);
    assert_eq!((c.lines(), c.count()), (vec![1], 5));
    c.machine.reset_all(Reset::Machine);
    assert_eq!((c.lines(), c.count(), c.get(0x81)), (vec![], 0, 0));
}
