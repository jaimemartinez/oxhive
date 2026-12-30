// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Timer>(&TimerSetup::default());
    trial::laws::<Timer>(&TimerSetup(62_500_000));
    trial::laws::<Timer>(&TimerSetup(3));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Timer>(&TimerSetup::default(), &[include_str!("states/1.hex")]);
}

struct Rig {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn rig(frequency: u32) -> Rig {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("timer", Made::of::<Timer>(TimerSetup(frequency)).unwrap()).unwrap();
    (0..).zip(AREAS).for_each(|(n, at)| machine.place(&slot, n, Some((Space::MEMORY, at))));
    machine.reset_all(Reset::On);
    Rig { door: machine.door(), machine, slot }
}
impl Rig {
    fn get(&mut self, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(Space::MEMORY, at, &mut b);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn high(&self) -> Vec<usize> {
        self.slot.holds().0.iter().enumerate().filter(|(_, h)| **h).map(|(n, _)| n).collect()
    }
    fn to(&self, at: u64) {
        self.machine.step(Ns(at)).unwrap();
    }
}
/// The control of each one, in the order of `Which`. Its value is 8 bytes after it.
const CONTROL: [u64; 7] = [at(3, 2, 1), at(3, 3, 1), at(4, 2, 1), at(7, 2, 1), at(4, 3, 1), at(4, 5, 1), at(4, 4, 1)];
const VIRTUAL_BEHIND: u64 = at(4, 0, 3);

#[test]
fn each_one_calls_at_its_time() {
    for (n, control) in CONTROL.into_iter().enumerate() {
        // Once each 16 ns.
        let mut r = rig(62_500_000);
        r.set(control + 8, 10);
        r.set(control, 1);
        assert_eq!((r.high(), r.get(control)), (vec![], 1));
        r.to(159);
        assert_eq!((r.high(), r.get(control)), (vec![], 1), "{n}");
        r.to(160);
        assert_eq!((r.high(), r.get(control)), (vec![n], 5), "{n}");
        // Masked it is seen and does not call; off nothing is seen.
        r.set(control, 3);
        assert_eq!((r.high(), r.get(control)), (vec![], 7));
        r.set(control, 2);
        assert_eq!((r.high(), r.get(control)), (vec![], 2));
        r.set(control, 1);
        assert_eq!(r.high(), [n]);
        r.set(control + 8, 11);
        assert_eq!((r.high(), r.get(control + 8)), (vec![], 11));
        r.machine.reset_all(Reset::Machine);
        r.to(1000);
        assert_eq!((r.high(), r.get(control), r.get(control + 8)), (vec![], 0, 0));
    }
    let mut all: Vec<u16> = Which::ALL.iter().map(|w| w.interrupt()).collect();
    all.sort_unstable();
    assert_eq!(all, [19, 20, 26, 27, 28, 29, 30]);
}

#[test]
fn a_guest_has_its_own_count() {
    let mut r = rig(1_000_000_000);
    r.to(100);
    r.set(VIRTUAL_BEHIND, 100);
    let [physical, own, ..] = CONTROL;
    for control in [physical, own] {
        r.set(control + 8, 50);
        r.set(control, 1);
    }
    assert_eq!(r.high(), [0]);
    r.to(149);
    assert_eq!(r.high(), [0]);
    r.to(150);
    assert_eq!(r.high(), [0, 1]);
    // A count that is behind the zero is a very high one, until it goes around.
    r.set(VIRTUAL_BEHIND, 170);
    assert_eq!(r.high(), [0, 1]);
    r.to(170);
    assert_eq!(r.high(), [0]);
    r.to(220);
    assert_eq!(r.high(), [0, 1]);
}

#[test]
fn one_that_never_comes_and_what_cannot_be() {
    let mut r = rig(3);
    r.set(CONTROL[0] + 8, u64::MAX);
    r.set(CONTROL[0], u64::MAX);
    assert_eq!((r.get(CONTROL[0]), r.slot.holds().1.first().copied().flatten()), (3, None));
    // A register that is of nobody.
    r.set(AREAS[2] + 0x3f8, u64::MAX);
    assert_eq!(r.get(AREAS[2] + 0x3f8), 0);
    assert!([0, 1_000_000_001].into_iter().all(|n| Timer::new(TimerSetup(n)).is_err()));
    assert_eq!(TimerSetup(1_000_000_000).count(Ns(u64::MAX)), u64::MAX);
}
