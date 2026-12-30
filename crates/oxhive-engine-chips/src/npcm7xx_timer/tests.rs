// Own
use super::*;
use std::sync::{Arc, Mutex};

const SETUP: Setup = Setup { frequency: 25_000_000 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Timers>(&SETUP);
    trial::laws::<Timers>(&Setup { frequency: 0 });
    trial::laws::<Timers>(&Setup { frequency: u32::MAX });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Timers>(&SETUP, &[include_str!("states/1.hex")]);
}

/// Hears each time that a line goes up.
struct Ups(Mutex<Vec<u16>>);
impl Sink for Ups {
    fn line(&self, line: u16, high: bool) {
        if high {
            self.0.lock().unwrap().push(line);
        }
    }
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    ups: Arc<Ups>,
}
fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("tim", Made::of::<Timers>(SETUP).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let ups = Arc::new(Ups(Mutex::new(Vec::new())));
    machine.watch_out(&slot, 0, RESET + 1, ups.clone());
    machine.reset_all(Reset::On);
    machine.clock.start();
    Chip { door: machine.door(), machine, slot, ups }
}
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
    fn high(&self) -> Vec<usize> {
        self.slot.holds().0.iter().enumerate().filter(|(_, l)| **l).map(|(n, _)| n).collect()
    }
    fn ups(&self) -> Vec<u16> {
        std::mem::take(&mut self.ups.0.lock().unwrap())
    }
}

/// Where the control, the start and the value of each one are.
const PLACES: [[u64; 3]; 5] = [[0, 8, 0x10], [4, 0xc, 0x14], [0x20, 0x28, 0x30], [0x24, 0x2c, 0x34], [0x40, 0x48, 0x50]];
const TICK: u64 = 40;

#[test]
fn each_one_arrives_when_it_has_to_and_stops() {
    let mut c = chip();
    for (n, [control, start, value]) in PLACES.into_iter().enumerate() {
        assert_eq!([c.get(control), c.get(start), c.get(value)], [5, 0, 0]);
        c.set(start, 1000);
        // By 6.
        c.set(control, 0x6000_0005);
        assert_eq!(c.get(control), 0x6200_0005);
        c.go(400 * 6 * TICK);
        assert_eq!((c.get(value), c.get(0x18)), (600, 0));
        c.go(600 * 6 * TICK - 1);
        assert_eq!((c.get(value), c.high()), (0, vec![]));
        c.go(1);
        assert_eq!((c.get(0x18), c.high(), c.get(control)), (1 << n, vec![n], 0x2000_0005));
        // It does not begin again.
        c.go(5000 * 6 * TICK);
        c.set(0x18, 1 << n);
        assert_eq!((c.get(0x18), c.high()), (0, vec![]));
        c.go(5000 * 6 * TICK);
        assert_eq!(c.get(0x18), 0);
    }
}

#[test]
fn a_periodic_one_goes_on_and_wakes_nobody_without_need() {
    let mut c = chip();
    c.set(8, 100);
    c.set(0, 0x6800_0000);
    c.go(250 * TICK);
    assert_eq!((c.get(0x18), c.get(0x10), c.get(0)), (1, 50, 0x6a00_0000));
    // As long as its bit is set there is nothing to be woken for.
    assert_eq!(c.machine.next_due(), None);
    c.set(0x18, 1);
    c.go(50 * TICK - 1);
    assert!(c.high().is_empty());
    c.go(1);
    assert_eq!(c.high(), [0]);
    // Without its interrupt the bit is set, and only when somebody looks.
    c.set(0, 0x4800_0000);
    c.set(0x18, 1);
    assert_eq!((c.machine.next_due(), c.high()), (None, vec![]));
    c.go(100 * TICK);
    assert_eq!((c.get(0x18), c.high()), (1, vec![]));
}

#[test]
fn it_stops_goes_on_and_begins_again() {
    let mut c = chip();
    c.set(8, 1000);
    c.set(0, 0x4000_0000);
    // In the middle of a tick, that is not lost. Only whole ones are read.
    c.go(300 * TICK + 10);
    c.set(0, 0);
    c.go(1_000_000);
    assert_eq!((c.get(0x10), c.get(0)), (699, 0));
    c.set(0, 0x4000_0000);
    c.go(30);
    assert_eq!(c.get(0x10), 699);
    c.go(1);
    assert_eq!(c.get(0x10), 698);
    // Another divider keeps the count.
    c.set(0, 0x4000_0009);
    c.go(98 * 10 * TICK);
    assert_eq!(c.get(0x10), 600);
    // To begin again goes before being on.
    c.set(0, 0x4400_0000);
    assert_eq!((c.get(0x10), c.get(0)), (1000, 0));
    c.set(0, 0x4000_0000);
    c.go(10 * TICK);
    c.set(8, 77);
    assert_eq!(c.get(0x10), 77);
    c.go(77 * TICK);
    assert_eq!(c.get(0x18), 1);
}

#[test]
fn a_time_of_nothing_does_not_keep_the_machine() {
    let mut c = chip();
    c.set(0, 0x6800_0000);
    assert_eq!((c.get(0x18), c.high()), (1, vec![0]));
    let before = c.slot.spent().calls.iter().sum::<u64>();
    c.go(Ns::SECOND);
    assert!(c.slot.spent().calls.iter().sum::<u64>() < before + 10);
    c.set(0x18, 1);
    assert_eq!(c.get(0x18), 1);
}

#[test]
fn it_follows_the_clock_that_it_is_given() {
    let mut c = chip();
    c.set(8, 1000);
    c.set(0, 0x6000_0000);
    c.go(500 * TICK);
    // Ten times slower, for what is left.
    c.machine.message(&c.slot, FREQUENCY, 0, 2_500_000);
    c.go(500 * 10 * TICK - 1);
    assert!(c.high().is_empty());
    c.go(1);
    assert_eq!(c.high(), [0]);
    c.set(0x18, 1);
    c.set(8, 10);
    c.set(0, 0x6000_0000);
    c.machine.message(&c.slot, FREQUENCY, 0, 0);
    c.go(1000 * Ns::SECOND);
    assert_eq!(c.get(0x10), 10);
}

#[test]
fn the_watchdog_warns_and_then_resets() {
    for (divider, by) in [1, 256, 2048, 65536].into_iter().enumerate() {
        for time in 0..4 {
            let mut c = chip();
            assert_eq!(c.get(0x1c), 0x400);
            let how = (divider as u32) << 10 | time << 4;
            c.set(0x1c, how | 0xc3);
            let ticks = 1_u64 << (14 + 2 * time);
            c.go(ticks * by * TICK - 1);
            assert_eq!((c.get(0x1c), c.ups()), (how | 0xc2, vec![]));
            c.go(1);
            assert_eq!((c.get(0x1c), c.ups()), (how | 0xca, vec![DOG]));
            c.go(1024 * by * TICK - 1);
            assert_eq!(c.ups(), []);
            c.go(1);
            assert_eq!((c.get(0x1c), c.ups()), (how | 0xce, vec![RESET]));
            // That it was the one stays after the reset, until it is cleared; and it does not reset by itself.
            c.machine.reset_all(Reset::Machine);
            assert_eq!(c.get(0x1c), 0x404);
            c.go(100 * Ns::SECOND);
            assert_eq!(c.ups(), []);
            c.set(0x1c, 0x404);
            assert_eq!(c.get(0x1c), 0x400);
        }
    }
}

#[test]
fn a_watchdog_that_is_looked_after_does_not_bite() {
    let mut c = chip();
    let time = (1 << 14) * TICK;
    c.set(0x1c, 0xc3);
    for _ in 0..5 {
        c.go(time - 1);
        c.set(0x1c, 0xc3);
    }
    assert_eq!(c.ups(), []);
    // Warned, and answered before the end of the grace.
    c.go(time);
    c.go(1000 * TICK);
    c.set(0x1c, 0xcb);
    c.go(time - 1);
    assert_eq!((c.get(0x1c), c.ups()), (0xc2, vec![DOG]));
    // Without leave to reset, only the warning. One that was warned of its reset before is not reset by the warning.
    c.set(0x1c, 0xc1);
    c.go(100 * time);
    assert_eq!((c.get(0x1c), c.ups()), (0xc8, vec![DOG]));
    // Cleared without beginning again: it warns once more, after the grace.
    c.set(0x1c, 0xc3);
    c.go(time);
    c.set(0x1c, 0xca);
    c.go(1024 * TICK - 1);
    assert_eq!((c.get(0x1c), c.ups()), (0xc2, vec![DOG]));
    c.go(1);
    assert_eq!((c.get(0x1c), c.ups()), (0xca, vec![DOG]));
    c.go(1024 * TICK);
    assert_eq!((c.get(0x1c), c.ups()), (0xce, vec![RESET]));
    // Another divider is for the next time that it begins.
    c.set(0x1c, 0xcf);
    c.set(0x1c, 0xcc2);
    c.go(time);
    assert_eq!(c.get(0x1c), 0xcca);
    // Stopped, it goes on from where it was.
    c.set(0x1c, 0xcb);
    c.go(time / 2);
    c.set(0x1c, 0x42);
    c.go(time * 10);
    c.set(0x1c, 0xc2);
    c.go(time / 2 - 1);
    assert_eq!(c.get(0x1c), 0xc2);
    c.go(1);
    assert_eq!(c.get(0x1c), 0xca);
}
