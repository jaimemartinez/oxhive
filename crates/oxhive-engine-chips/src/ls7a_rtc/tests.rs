// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ls7aRtc>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ls7aRtc>(&(), &[include_str!("states/1.hex")]);
}

const AT: u64 = 0x100d_0100;
/// The first of January of 2026, that was a Thursday.
const DATE: u64 = 1_767_225_600;
struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(control: u32) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.clock.set_dates(clock::Dates::Machine(Ns(DATE * Ns::SECOND)));
    let slot = machine.add("rtc", Made::of::<Ls7aRtc>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    machine.reset_all(Reset::On);
    let mut c = Chip { door: machine.door(), machine, slot };
    // They begin when they are turned on, and their alarms at 0 are already past.
    c.set(0x40, control);
    for at in [0x34, 0x38, 0x3c, 0x6c, 0x70, 0x74] {
        let far = if at < 0x40 { NEVER } else { c.get(0x68).wrapping_add(1 << 30) };
        c.set(at, far);
    }
    c
}
const ALL: u32 = 1 << 13 | 1 << 11 | 1 << 8;
/// The last of December of the last year of the 64.
const NEVER: u32 = 63 << 26 | 12 << 22 | 31 << 17;
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn high(&self) -> bool {
        self.slot.holds().0.first().copied().unwrap_or(false)
    }
    /// The nanosecond before does nothing.
    fn rings_after(&mut self, ns: u64) {
        self.machine.step(Ns(self.machine.clock.now().0 + ns - 1)).unwrap();
        assert!(!self.high());
        self.machine.step(Ns(self.machine.clock.now().0 + 1)).unwrap();
        assert!(self.high());
    }
}
fn date(month: u32, day: u32, hour: u32, minute: u32, second: u32) -> u32 {
    month << 26 | day << 21 | hour << 16 | minute << 10 | second << 4
}
fn alarm(year: u32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> u32 {
    (year - 1900 & 63) << 26 | month << 22 | day << 17 | hour << 12 | minute << 6 | second
}

#[test]
fn off_it_reads_nothing_and_takes_nothing() {
    for control in [0, 1 << 11 | 1 << 13, 1 << 8] {
        let mut c = chip(control);
        c.set(0x28, 80);
        c.set(0x64, 5);
        assert_eq!([c.get(0x2c), c.get(0x30), c.get(0x68), c.get(0x40)], [0, 0, 0, control]);
        c.set(0x40, ALL);
        assert_eq!((c.get(0x2c), c.get(0x30), c.get(0x68)), (date(1, 1, 0, 0, 0), 126, (DATE * 32_768) as u32));
    }
}

#[test]
fn the_time_is_put_and_goes_on() {
    let mut c = chip(ALL);
    c.set(0x24, date(2, 28, 23, 59, 58));
    c.set(0x28, 124);
    c.set(0x64, u32::MAX);
    assert_eq!([c.get(0x24), c.get(0x28), c.get(0x64), c.get(0x68)], [0, 0, 0, u32::MAX]);
    // Off, they go on.
    c.set(0x40, 0);
    c.machine.step(Ns(2 * Ns::SECOND)).unwrap();
    c.set(0x40, ALL);
    assert_eq!((c.get(0x2c), c.get(0x30), c.get(0x68)), (date(2, 29, 0, 0, 0), 124, 65_535));
    // A reset leaves the time.
    c.machine.reset_all(Reset::Machine);
    assert_eq!([c.get(0x2c), c.get(0x40), c.get(0x34)], [0; 3]);
    c.set(0x40, ALL);
    assert_eq!((c.get(0x2c), c.get(0x30)), (date(2, 29, 0, 0, 0), 124));
    // The highest that can be written ends nothing.
    for _ in 0..3 {
        c.set(0x28, u32::MAX);
        c.set(0x24, u32::MAX);
        c.set(0x34, u32::MAX);
        c.get(0x2c);
    }
}

#[test]
fn alarms_of_the_calendar() {
    let mut c = chip(ALL);
    assert!(!c.high());
    c.set(0x38, alarm(2026, 1, 1, 0, 0, 5));
    c.rings_after(5 * Ns::SECOND);
    // Another one that is written does not lower it.
    c.set(0x34, NEVER);
    assert!(c.high());
    c.set(0x38, alarm(2026, 1, 1, 1, 0, 0));
    assert!(!c.high());
    // In the past, at once; and only once.
    c.set(0x3c, alarm(2025, 12, 31, 23, 59, 59));
    assert!(c.high());
    c.set(0x3c, NEVER);
    // To put the time after one that waits sets it off.
    c.set(0x24, date(1, 1, 2, 0, 0));
    assert!(c.high());
    c.set(0x40, 1 << 8 | 1 << 13);
    assert!(!c.high());
}

#[test]
fn alarms_of_the_counter() {
    let mut c = chip(ALL);
    // It goes round.
    c.set(0x64, u32::MAX - 1);
    c.set(0x70, 2);
    c.rings_after(4 * Ns::SECOND / 32_768 + 1);
    let to = c.get(0x68).wrapping_sub(1);
    c.set(0x70, to);
    assert!(c.high());
    let to = c.get(0x68).wrapping_add(i32::MAX as u32);
    c.set(0x70, to);
    assert!(!c.high());
    // Turned on again all of them are looked at anew.
    c.set(0x74, 2);
    c.set(0x40, 0);
    assert!(!c.high());
    c.set(0x40, ALL);
    assert!(c.high());
}

#[test]
fn a_date_that_is_too_far_is_refused() {
    let mut c = Ls7aRtc::new(()).unwrap();
    c.state().calendar = i64::MIN;
    assert!(c.check(&c.s).is_err());
    c.state().calendar = 1 << 57;
    assert!(c.check(&c.s).is_ok());
}

/// Whatever the counter has, also when 0 is less than half a turn ahead.
#[test]
fn an_alarm_that_nobody_wrote_is_past() {
    for counter in [1, 0x4000_0000, 0xc000_0000, u32::MAX] {
        let mut c = chip(ALL);
        c.set(0x64, counter);
        c.machine.reset_all(Reset::Machine);
        assert!(!c.high());
        c.set(0x40, 1 << 8 | 1 << 13);
        assert!(c.high(), "{counter:#x}");
        c.set(0x40, 0);
        c.set(0x40, 1 << 8 | 1 << 11);
        assert!(c.high());
    }
}
