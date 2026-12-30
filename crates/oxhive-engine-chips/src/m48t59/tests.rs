// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for model in [Model::T02, Model::T59] {
        for follows in [Follows::Node, Follows::Machine] {
            trial::laws::<M48t59>(&Setup { model, follows, ..Setup::default() });
        }
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<M48t59>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// Thursday 29 February 2024, 23:59:58.
const START: i64 = 19_782 * DAY + 86_398;

struct Watch(Arc<Machine>, Arc<Slot>, Door);
fn watch(model: Model) -> Watch {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("clock", Made::of::<M48t59>(Setup { model, follows: Follows::Machine, start: Some(START), ..Setup::default() }).unwrap()).unwrap();
    machine.place(&slot, PORTS, Some((Space::PORTS, 0x74)));
    machine.place(&slot, WHOLE, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    machine.clock.start();
    let door = machine.door();
    Watch(machine, slot, door)
}
impl Watch {
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.2.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    fn set(&mut self, at: u64, value: u8) {
        self.2.write(Space::MEMORY, at, &[value]);
    }
    /// Year, month, day, day of the week, hour, minute and second.
    fn time(&mut self) -> [u8; 7] {
        [15, 14, 13, 12, 11, 10, 9].map(|n| self.get(0x1ff0 + n))
    }
    fn go(&self, ns: u64) {
        self.0.step(self.0.clock.now().after(ns)).unwrap();
    }
    fn irq(&self) -> bool {
        self.1.holds().0[0]
    }
}

#[test]
fn it_says_the_date_and_is_put_to_another_one() {
    let mut w = watch(Model::T59);
    assert_eq!(w.time(), [0x24, 2, 0x29, 4, 0x23, 0x59, 0x58]);
    w.go(2 * Ns::SECOND);
    assert_eq!(w.time(), [0x24, 3, 1, 5, 0, 0, 0]);
    // The years count from 0 if nobody says another one, and the day of the week goes by the date.
    for (n, value) in [(14, 0x12), (13, 0x31), (11, 0x13), (10, 0x05), (9, 0x07), (12, 0x43)] {
        w.set(0x1ff0 + n, value);
    }
    assert_eq!(w.time(), [0x24, 0x12, 0x31, 0x42, 0x13, 5, 7]);
    // What is no time changes nothing.
    for (n, value) in [(9, 0x60), (10, 0x7f), (11, 0x24), (13, 0), (14, 0), (14, 0x13)] {
        w.set(0x1ff0 + n, value);
    }
    assert_eq!(w.time(), [0x24, 0x12, 0x31, 0x42, 0x13, 5, 7]);
    // Stopped it stays, and goes on from there.
    w.set(0x1ff9, 0x80 | 0x07);
    w.go(100 * Ns::SECOND);
    assert_eq!(w.get(0x1ff9), 0x87);
    w.set(0x1ff9, 0x07);
    w.go(Ns::SECOND);
    assert_eq!(w.get(0x1ff9), 8);
    // The battery keeps it.
    w.set(5, 0x77);
    w.0.reset_all(Reset::Machine);
    assert_eq!((w.get(5), w.get(0x1ff9), w.get(0x1ffb)), (0x77, 8, 0x13));
}

#[test]
fn by_its_ports() {
    let mut w = watch(Model::T59);
    let mut out = |at: u64, value: u8| w.2.write(Space::PORTS, 0x74 + at, &[value]);
    for (low, high, value) in [(0x34, 0x12, 5), (0xff, 0x1f, 0x31)] {
        out(0, low);
        out(1, high);
        out(3, value);
    }
    out(0, 0x34);
    out(1, 0x12);
    let mut b = [0; 4];
    for n in 0..4 {
        w.2.read(Space::PORTS, 0x74 + n as u64, &mut b[n..=n]);
    }
    assert_eq!(b, [0xff, 0xff, 0xff, 5]);
    // After a write it is at 0, and out of the memory there is nothing.
    w.2.write(Space::PORTS, 0x77, &[1]);
    w.2.write(Space::PORTS, 0x77, &[9]);
    assert_eq!((w.get(0x1234), w.get(0), w.get(0x1fff)), (1, 9, 0x31));
    w.2.write(Space::PORTS, 0x75, &[0xff]);
    w.2.write(Space::PORTS, 0x77, &[1]);
    w.2.write(Space::PORTS, 0x75, &[0xff]);
    w.2.read(Space::PORTS, 0x77, &mut b[..1]);
    assert_eq!(b[0], 0xff);
}

#[test]
fn the_alarm_sounds_when_it_says_and_stays() {
    let mut w = watch(Model::T59);
    // Each day at one second past midnight.
    for (n, value) in [(5, 0x81), (4, 0), (3, 0), (2, 1), (6, 0x80)] {
        w.set(0x1ff0 + n, value);
    }
    w.go(3 * Ns::SECOND - 1);
    assert!(!w.irq());
    w.go(1);
    assert!(w.irq());
    w.go(Ns::SECOND);
    assert!(w.irq());
    assert_eq!((w.get(0x1ff0), w.get(0x1ff0), w.irq()), (0x40, 0, false));
    w.go(DAY as u64 * Ns::SECOND - Ns::SECOND);
    assert!(w.irq());
    w.get(0x1ff0);
    // The next 31st: that of March.
    w.set(0x1ff5, 0x31);
    w.go(27 * DAY as u64 * Ns::SECOND);
    assert!(!w.irq());
    w.go(3 * DAY as u64 * Ns::SECOND);
    assert!(w.irq());
    // Each second, without its interrupt.
    (2..6).for_each(|n| w.set(0x1ff0 + n, 0x81));
    w.set(0x1ff6, 0);
    w.get(0x1ff0);
    w.go(Ns::SECOND);
    assert_eq!((w.irq(), w.get(0x1ff0)), (false, 0x40));
    // A day that never comes wakes nobody.
    w.set(0x1ff5, 0x39);
    assert_eq!(w.1.holds().1[0], None);
}

#[test]
fn the_watchdog_waits_what_it_says() {
    let mut w = watch(Model::T59);
    let told = Arc::new(Mutex::new(Vec::new()));
    let to = told.clone();
    w.0.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
    // Three quarters of a second.
    w.set(0x1ff7, 3 << 2 | 1);
    w.go(Ns::SECOND / 2);
    // Reading it is looking after it.
    assert_eq!(w.get(0x1ff7), 3 << 2 | 1);
    w.go(Ns::SECOND * 3 / 4 - 1);
    assert!(!w.irq());
    w.go(1);
    assert!(w.irq());
    assert_eq!((w.get(0x1ff0), w.irq()), (0x80, false));
    // With the high bit the machine begins again.
    w.set(0x1ff7, 0x80 | 1 << 2 | 2);
    w.go(Ns::SECOND);
    assert_eq!((told.lock().unwrap().as_slice(), w.irq(), w.get(0x1ff7)), (&[Tell::Watchdog][..], false, 0));
}

#[test]
fn the_smaller_ones_have_only_the_clock() {
    let mut w = watch(Model::T02);
    for at in [0, 0x7f0, 0x7f7] {
        w.set(at, 0x5a);
        assert_eq!(w.get(at), 0x5a);
    }
    assert_eq!([0x7f9, 0x7fa, 0x7ff].map(|at| w.get(at)), [0x58, 0x59, 0x24]);
    assert_eq!(w.1.holds().1, [None, None]);
}
