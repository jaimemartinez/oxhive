// Own
use super::*;
use std::sync::Arc;

/// It counts one each microsecond.
const SETUP: Setup = Setup { order: Order::Big, frequency: 1_000_000, timers: 2 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<XpsTimer>(&SETUP);
    trial::laws::<XpsTimer>(&Setup { timers: 1, ..SETUP });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<XpsTimer>(&SETUP, &[include_str!("states/1.hex")]);
}

struct One {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
}
impl One {
    fn new() -> One {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("timer", Made::of::<XpsTimer>(SETUP).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        One { machine, slot }
    }
    fn put(&self, n: u64, value: u32) {
        self.machine.door().write(Space::MEMORY, n * 4, &value.to_be_bytes());
    }
    fn get(&self, n: u64) -> u32 {
        let mut b = [0; 4];
        self.machine.door().read(Space::MEMORY, n * 4, &mut b);
        u32::from_be_bytes(b)
    }
    fn at(&self, micros: u64) -> &One {
        self.machine.step(Ns(micros * 1000)).unwrap();
        self
    }
    fn high(&self) -> bool {
        self.slot.holds().0[0]
    }
}

#[test]
fn it_counts_down_and_begins_again() {
    let t = One::new();
    t.put(register::LOAD, 100);
    t.put(register::CONTROL, control::RUNS | control::DOWN | control::AGAIN | control::INTERRUPTS);
    assert_eq!((t.at(40).get(register::COUNT), t.high()), (60, false));
    t.at(100);
    assert!(t.high());
    // It is taken away by writing it, and it begins from the first.
    t.put(register::CONTROL, control::ROUND | control::RUNS | control::DOWN | control::AGAIN | control::INTERRUPTS);
    assert!(!t.high());
    assert_eq!((t.at(150).get(register::COUNT), t.at(200).high()), (50, true));
}

#[test]
fn it_counts_up_once_and_stops_where_it_is() {
    let t = One::new();
    // The second one.
    t.put(4 + register::LOAD, u32::MAX - 50);
    t.put(4, control::RUNS);
    assert_eq!(t.at(20).get(4 + register::COUNT), u32::MAX - 30);
    t.put(4, 0);
    assert_eq!(t.at(1000).get(4 + register::COUNT), u32::MAX - 30);
    t.put(4, control::RUNS);
    t.at(1050);
    // It went round, and nobody asked to be told.
    assert_eq!((t.get(4), t.high(), t.get(4 + register::COUNT)), (control::RUNS | control::ROUND, false, u32::MAX));
}

#[test]
fn one_that_ends_at_once_leaves_time_for_others() {
    let t = One::new();
    t.put(register::LOAD, 0);
    t.put(register::CONTROL, control::RUNS | control::DOWN | control::AGAIN);
    assert_eq!(t.slot.holds().1[0], Some(Ns(LEAST)));
}
