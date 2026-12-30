// Own
use super::*;
use std::sync::Arc;

const TWO: MtimerSetup = MtimerSetup { harts: 2, ..MtimerSetup::CLINT };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Mtimer>(&TWO);
    trial::laws::<Mtimer>(&MtimerSetup { harts: 3, values: 8, count: 0, size: 32, frequency: u32::MAX, first: 5 });
    trial::laws::<Mtimer>(&MtimerSetup { frequency: 1, ..TWO });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mtimer>(&TWO, &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(setup: MtimerSetup) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("timer", Made::of::<Mtimer>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x200_4000)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(Space::MEMORY, 0x200_4000 + at, &mut b);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, 0x200_4000 + at, &value.to_le_bytes());
    }
    fn high(&self, n: usize) -> bool {
        self.slot.holds().0.get(n).copied().unwrap_or(false)
    }
}

#[test]
fn the_count_and_the_values() {
    let mut c = chip(TWO);
    assert_eq!((c.get(0x7ff8), c.get(0), c.high(0)), (0, 0, false));
    c.set(0, 5);
    c.set(8, u64::MAX);
    assert_eq!(c.machine.next_due(), Some(Ns(500)));
    c.machine.step(Ns(499)).unwrap();
    assert_eq!((c.get(0x7ff8), c.high(0)), (4, false));
    c.machine.step(Ns(500)).unwrap();
    assert_eq!((c.get(0x7ff8), c.high(0), c.high(1)), (5, true, false));
    // A later value takes it down; one that does not fit in the clock is never.
    c.set(0, u64::MAX);
    assert_eq!((c.high(0), c.machine.next_due()), (false, None));
    // By halves.
    c.door.write(Space::MEMORY, 0x200_4004, &0u32.to_le_bytes());
    assert_eq!(c.get(0), 0xffff_ffff);
    let mut b = [0; 4];
    c.door.read(Space::MEMORY, 0x200_4000, &mut b);
    assert_eq!(b, [0xff; 4]);
    // 0 is a value like any other, once it is written.
    c.set(0, 0);
    assert!(c.high(0));
    // Nobody is after the last one.
    c.set(16, 0);
    assert_eq!(c.get(16), 0);
}

#[test]
fn to_write_the_count_looks_at_all_again() {
    let mut c = chip(TWO);
    c.set(0, 1000);
    c.set(8, 2000);
    c.set(0x7ff8, 1000);
    assert_eq!((c.high(0), c.high(1), c.machine.next_due()), (true, false, Some(Ns(100_000))));
    c.set(0x7ff8, 0);
    assert_eq!((c.high(0), c.machine.next_due()), (false, Some(Ns(100_000))));
    c.machine.step(Ns(50_000)).unwrap();
    c.machine.reset_all(Reset::Machine);
    assert_eq!((c.get(0x7ff8), c.get(0), c.machine.next_due()), (0, 0, None));
    c.machine.step(Ns(50_100)).unwrap();
    assert_eq!(c.get(0x7ff8), 1);
}

#[test]
fn what_does_not_fit_is_refused() {
    let no = |s: MtimerSetup| assert!(Mtimer::new(s).is_err(), "{s:?}");
    assert!(Mtimer::new(MtimerSetup { harts: MOST, ..TWO }).is_ok());
    no(MtimerSetup { harts: 4096, ..TWO });
    no(MtimerSetup { harts: 0, ..TWO });
    no(MtimerSetup { frequency: 0, ..TWO });
    no(MtimerSetup { count: 8, ..TWO });
    no(MtimerSetup { size: 0x7fff, ..TWO });
    no(MtimerSetup { values: u32::MAX - 7, count: 0, ..TWO });
    no(MtimerSetup { values: 4, ..TWO });
}
