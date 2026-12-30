// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    for follows in [Follows::Node, Follows::Machine] {
        for slew in [false, true] {
            trial::laws::<Rtc>(&Setup { follows, slew, ..Setup::default() });
        }
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Rtc>(&Setup::default(), &[include_str!("states/1.hex")]);
}

struct Watch {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}

/// Tuesday 29 December 2026, 23:59:50.
const START: i64 = 20_816 * date::DAY + 86_390;

fn watch(setup: Setup) -> Watch {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("rtc", Made::of::<Rtc>(Setup { follows: Follows::Machine, start: Some(START), base_year: 2000, ..setup }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x70)));
    machine.reset(&slot, Reset::On);
    Watch { door: machine.door(), machine, slot }
}

impl Watch {
    fn get(&mut self, n: usize) -> u8 {
        self.door.write(Space::PORTS, 0x70, &[n as u8]);
        let mut b = [0];
        self.door.read(Space::PORTS, 0x71, &mut b);
        b[0]
    }
    fn set(&mut self, n: usize, value: u8) {
        self.door.write(Space::PORTS, 0x70, &[n as u8]);
        self.door.write(Space::PORTS, 0x71, &[value]);
    }
    fn time(&mut self) -> [u8; 7] {
        [reg::CENTURY, reg::YEAR, reg::MONTH, reg::DAY, reg::HOURS, reg::MINUTES, reg::SECONDS].map(|n| self.get(n))
    }
    fn go(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn irq(&self) -> bool {
        self.slot.holds().0.first() == Some(&true)
    }
    fn woken(&self) -> u64 {
        self.slot.spent().calls[3]
    }
}

#[test]
fn it_tells_the_time_and_nobody_wakes_it() {
    let mut w = watch(Setup::default());
    assert_eq!((w.time(), w.get(reg::DAY_OF_WEEK)), ([0x20, 0x26, 0x12, 0x29, 0x23, 0x59, 0x50], 3));
    w.go(10 * Ns::SECOND);
    assert_eq!((w.time(), w.get(reg::DAY_OF_WEEK)), ([0x20, 0x26, 0x12, 0x30, 0, 0, 0], 4));
    w.go(2 * 86_400 * Ns::SECOND);
    assert_eq!(w.time(), [0x20, 0x27, 1, 1, 0, 0, 0]);
    assert_eq!(w.get(0x37), 0x20);
    assert_eq!((w.woken(), w.machine.next_due()), (0, None));
    assert_eq!(w.get(reg::C), c::SECOND | c::ALARM, "what happened is known when it is asked");
    assert_eq!(w.get(reg::C), 0);
}

#[test]
fn hours_of_twelve_and_plain_numbers() {
    let mut w = watch(Setup::default());
    w.set(reg::B, 0);
    assert_eq!(w.get(reg::HOURS), 0x91);
    w.go(10 * Ns::SECOND);
    assert_eq!(w.get(reg::HOURS), 0x12);
    w.go(12 * 3600 * Ns::SECOND);
    assert_eq!(w.get(reg::HOURS), 0x92);
    w.set(reg::B, b::BINARY | b::HOURS_24);
    assert_eq!(w.time(), [20, 26, 12, 30, 12, 0, 0]);
}

#[test]
fn it_is_set() {
    let mut w = watch(Setup::default());
    w.go(Ns::SECOND / 4);
    w.set(reg::B, b::SET | b::HOURS_24);
    for (n, v) in [(reg::CENTURY, 0x19), (reg::YEAR, 0x80), (reg::MONTH, 2), (reg::DAY, 0x28), (reg::HOURS, 0x23), (reg::MINUTES, 0x59), (reg::SECONDS, 0x59)] {
        w.set(n, v);
    }
    w.go(5 * Ns::SECOND);
    assert_eq!(w.get(reg::SECONDS), 0x59);
    w.set(reg::B, b::HOURS_24);
    w.go(Ns::SECOND * 3 / 4 - 1);
    assert_eq!((w.get(reg::SECONDS), w.get(reg::A)), (0x59, 0xa6));
    w.go(1);
    assert_eq!((w.time(), w.get(reg::A)), ([0x19, 0x80, 2, 0x29, 0, 0, 0], 0x26));
    // The first second after the divider is let go is a half.
    w.set(reg::A, 0x76);
    w.go(Ns::SECOND);
    w.set(reg::A, 0x26);
    w.go(Ns::SECOND / 2 - 1);
    assert_eq!(w.get(reg::SECONDS), 0);
    w.go(1);
    assert_eq!(w.get(reg::SECONDS), 1);
}

#[test]
fn alarms() {
    let cases = [([0, 0, 5], 15), ([0xff, 0, 5], 15), ([0xff, 0xff, 5], 15), ([0xff, 0xff, 0xff], 1), ([0x23, 0x59, 0x51], 1), ([0x23, 0x59, 0x50], 86_400), ([0x22, 0xff, 0xff], 79_210)];
    for (at, wait) in cases {
        let mut w = watch(Setup::default());
        for (n, v) in [reg::HOURS_ALARM, reg::MINUTES_ALARM, reg::SECONDS_ALARM].into_iter().zip(at) {
            w.set(n, v);
        }
        w.set(reg::B, b::HOURS_24 | b::ALARM);
        assert_eq!(w.machine.next_due(), Some(Ns(wait * Ns::SECOND)), "{at:x?}");
        w.go(wait * Ns::SECOND);
        assert!(w.irq(), "{at:x?}");
        assert_eq!(w.woken(), 1);
        assert_eq!(w.get(reg::C), c::INTERRUPT | c::ALARM | c::SECOND);
        assert!(!w.irq());
    }
    // One that never comes.
    let mut w = watch(Setup::default());
    w.set(reg::SECONDS_ALARM, 0x61);
    w.set(reg::B, b::HOURS_24 | b::ALARM);
    assert_eq!(w.machine.next_due(), None);
}

#[test]
fn a_second_that_ends() {
    let mut w = watch(Setup::default());
    w.set(reg::B, b::HOURS_24 | b::SECOND);
    for _ in 0..3 {
        w.go(Ns::SECOND);
        assert!(w.irq());
        assert_eq!(w.get(reg::C) & 0x90, 0x90);
    }
    // If the guest does not look, there is no more to say.
    let before = w.woken();
    w.go(1000 * Ns::SECOND);
    assert_eq!(w.woken() - before, 1);
}

#[test]
fn ten_minutes_of_periods_are_ten_minutes() {
    let mut w = watch(Setup::default());
    w.set(reg::B, b::HOURS_24 | b::PERIODIC);
    let mut seen = 0u64;
    let end = Ns(600 * Ns::SECOND);
    while let Some(at) = w.machine.next_due().filter(|at| *at <= end) {
        // The guest takes a while to look at each one.
        w.machine.step(at.after(1000)).unwrap();
        seen += u64::from(w.get(reg::C) & c::PERIODIC != 0);
    }
    assert_eq!((seen, w.woken()), (600 * 1024, 600 * 1024));
}

#[test]
fn those_that_were_lost_are_given_back() {
    for slew in [false, true] {
        let mut w = watch(Setup { slew, ..Setup::default() });
        w.set(reg::B, b::HOURS_24 | b::PERIODIC);
        // The guest does not look for a second.
        w.go(Ns::SECOND);
        let mut seen = 0;
        for _ in 0..100_000 {
            if w.irq() {
                assert_eq!(w.get(reg::C) & 0xc0, 0xc0);
                seen += 1;
            }
            w.go(Ns::SECOND / 100_000);
        }
        let all = 2 * 1024;
        assert!(if slew { (all - 1..=all).contains(&seen) } else { (1024..=1026).contains(&seen) }, "{seen}");
    }
}

#[test]
fn a_reset_does_not_lose_what_the_battery_keeps() {
    let mut w = watch(Setup::default());
    w.set(0x40, 0x5a);
    w.set(reg::SHUTDOWN, 9);
    w.set(reg::B, b::HOURS_24 | b::PERIODIC);
    w.go(Ns::SECOND);
    w.machine.reset(&w.slot, Reset::Machine);
    assert_eq!((w.irq(), w.get(0x40), w.get(reg::SHUTDOWN), w.get(reg::B), w.get(reg::SECONDS)), (false, 0x5a, 0, 2, 0x51));
}

#[test]
fn it_is_read_from_outside_without_being_noticed() {
    let mut w = watch(Setup::default());
    let time = |w: &Watch| time(&w.machine.take_one(&w.slot), &Setup { follows: Follows::Machine, base_year: 2000, ..Setup::default() }, &w.machine.clock).unwrap();
    assert_eq!(time(&w), [2026, 12, 29, 23, 59, 50]);
    w.go(10 * Ns::SECOND);
    let before = w.machine.take_one(&w.slot);
    assert_eq!(time(&w), [2026, 12, 30, 0, 0, 0]);
    assert_eq!(w.machine.take_one(&w.slot), before);
    // One that the guest holds stays, and this is one in the afternoon.
    w.set(reg::B, 0x80);
    w.set(reg::HOURS, 0x81);
    assert_eq!(time(&w)[3], 13);
    w.go(3 * Ns::SECOND);
    assert_eq!(time(&w)[5], 0);
    assert!(super::time(&[], &Setup::default(), &w.machine.clock).is_err());
}

#[test]
fn it_says_that_the_machine_wakes_up() {
    let mut w = watch(Setup::default());
    w.set(reg::SHUTDOWN, 5);
    w.machine.reset(&w.slot, Reset::Machine);
    assert_eq!(w.get(reg::SHUTDOWN), 0);
    // As QEMU: what the guest wrote there is lost, and of the interrupts only that of each second stays.
    w.set(reg::SHUTDOWN, 5);
    w.set(reg::B, 0x72);
    w.set(0x40, 0x55);
    w.machine.message(&w.slot, SUSPEND, 0, 0);
    assert_eq!((w.get(reg::SHUTDOWN), w.get(reg::B)), (0xfe, 0x72));
    w.machine.reset(&w.slot, Reset::Machine);
    assert_eq!([reg::SHUTDOWN, reg::B, 0x40].map(|at| w.get(at)), [0xfe, 0x12, 0x55]);
}
