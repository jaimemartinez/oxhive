// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Timers>(&Setup { cpus: 1 });
    trial::laws::<Timers>(&Setup { cpus: 4 });
    assert!([0, 5].iter().all(|cpus| Timers::new(Setup { cpus: *cpus }).is_err()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Timers>(&Setup { cpus: 1 }, &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    tick: u64,
}
fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("timer", Made::of::<Timers>(Setup { cpus: 2 }).unwrap()).unwrap();
    (0..3).for_each(|n| machine.place(&slot, n, Some((Space::MEMORY, 0x100 * u64::from(n)))));
    machine.reset_all(Reset::On);
    machine.clock.start();
    Chip { door: machine.door(), machine, slot, tick: 10 }
}
const LOAD: u64 = 0;
const COUNT: u64 = 4;
const CONTROL: u64 = 8;
const STATE: u64 = 0xc;
const ONCE: u32 = 1;
const PERIODIC: u32 = 3;
const INTERRUPTS: u32 = 4;

impl Chip {
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0xee; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn go(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    /// The count and the state after so many ticks, and it clears the state.
    fn after(&mut self, ticks: u64) -> (u32, u32) {
        self.go(ticks * self.tick);
        let seen = (self.get(COUNT), self.get(STATE));
        self.set(STATE, 1);
        seen
    }
}

#[test]
fn it_counts_once() {
    let mut c = chip();
    c.set(LOAD, 10);
    assert_eq!(c.after(3), (10, 0));
    c.set(CONTROL, ONCE);
    c.go(5);
    assert_eq!(c.get(COUNT), 10);
    c.go(6);
    assert_eq!(c.get(COUNT), 9);
    assert_eq!([8, 1, 1, 100].map(|t| c.after(t)), [(1, 0), (0, 1), (0, 0), (0, 0)]);
    // Any other number starts it again, but a 0.
    c.set(COUNT, 0);
    assert_eq!(c.after(5), (0, 0));
    c.set(COUNT, 2);
    assert_eq!([1, 1, 1].map(|t| c.after(t)), [(1, 0), (0, 1), (0, 0)]);
    // Off it stays where it was, and goes on from there.
    c.set(LOAD, 10);
    c.go(40);
    c.set(CONTROL, 0);
    assert_eq!(c.after(7), (6, 0));
    c.set(CONTROL, ONCE | INTERRUPTS);
    assert_eq!(c.after(2), (4, 0));
    // The same again changes nothing.
    c.go(5);
    c.set(CONTROL, ONCE | INTERRUPTS | 8);
    c.go(5);
    assert_eq!((c.get(COUNT), c.get(CONTROL)), (3, 13));
    assert!(!c.slot.holds().0[0]);
    c.go(30);
    assert!(c.slot.holds().0[0]);
    c.set(CONTROL, ONCE);
    assert!(!c.slot.holds().0[0]);
}

#[test]
fn it_counts_over_and_over() {
    let mut c = chip();
    c.set(LOAD, 3);
    c.set(CONTROL, PERIODIC);
    assert_eq!([1, 1, 1, 1, 1, 1, 1, 1].map(|t| c.after(t)), [(2, 0), (1, 0), (0, 1), (3, 0), (2, 0), (1, 0), (0, 1), (3, 0)]);
    // Many rounds of 4 ticks at once.
    assert_eq!([4001, 2].map(|t| c.after(t)), [(2, 1), (0, 1)]);
    // Cleared while it is at 0, it is not set again.
    c.go(5);
    assert_eq!((c.get(COUNT), c.get(STATE)), (0, 0));
    c.go(5);
    // The count is another one only for this round.
    c.set(COUNT, 5);
    assert_eq!([4, 1, 1, 3].map(|t| c.after(t)), [(1, 0), (0, 1), (3, 0), (0, 1)]);
    // Without a count it goes on from the load, and without a load it stops.
    c.set(COUNT, 0);
    assert_eq!([0, 3].map(|t| c.after(t)), [(3, 0), (0, 1)]);
    c.set(LOAD, 0);
    assert_eq!([0, 100].map(|t| c.after(t)), [(0, 0), (0, 0)]);
    c.set(COUNT, 2);
    assert_eq!([2, 100].map(|t| c.after(t)), [(0, 1), (0, 0)]);
}

#[test]
fn what_is_divided_holds_a_0_for_a_tick() {
    let mut c = chip();
    c.tick = 2560;
    c.set(CONTROL, 0xff00 | ONCE);
    assert_eq!([0, 1, 1].map(|t| c.after(t)), [(0, 0), (0, 1), (0, 0)]);
    // Once more, only for being told so.
    c.set(CONTROL, 0xff00 | ONCE);
    assert_eq!([1, 5].map(|t| c.after(t)), [(0, 1), (0, 0)]);
    c.set(LOAD, 0);
    assert_eq!([1, 5].map(|t| c.after(t)), [(0, 1), (0, 0)]);
    // Over and over, with nothing in the load, and then with something.
    c.set(CONTROL, 0xff00 | PERIODIC);
    assert_eq!([1, 1, 7].map(|t| c.after(t)), [(0, 1), (0, 1), (0, 1)]);
    c.set(CONTROL, 0);
    c.set(LOAD, 3);
    c.set(COUNT, 0);
    c.set(CONTROL, 0xff00 | PERIODIC);
    assert_eq!([0, 1, 1, 2, 1].map(|t| c.after(t)), [(0, 0), (3, 1), (2, 0), (0, 1), (3, 0)]);
    // Another divider goes on from the number that is read, with a whole tick.
    c.go(2560 + 100);
    c.set(CONTROL, 0x100 | PERIODIC);
    c.tick = 20;
    assert_eq!([0, 1, 1].map(|t| c.after(t)), [(2, 0), (1, 0), (0, 1)]);
}

#[test]
fn each_processor_has_its_own_and_who_is_none_sees_the_first() {
    let mut c = chip();
    c.set(0x200 + LOAD, 100);
    c.set(0x100 + LOAD, 7);
    c.set(0x200 + CONTROL, ONCE | INTERRUPTS);
    assert_eq!((c.get(LOAD), c.get(0x200)), (7, 100));
    assert_eq!(c.machine.next_due(), Some(Ns(1000)));
    c.go(1000);
    assert_eq!(c.slot.holds().0, [false, true]);
    // With nothing more to say it does not wake.
    c.set(0x200 + CONTROL, PERIODIC | INTERRUPTS);
    assert_eq!(c.machine.next_due(), None);
    c.go(100_000);
    c.set(0x200 + STATE, 1);
    assert_eq!(c.slot.holds().0, [false, false]);
    assert!(c.machine.next_due().is_some());
    assert_eq!((c.get(0x10), c.get(0x14)), (0, 0));
}
