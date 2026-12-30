// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<GoldfishRtc>(&Order::Little);
    trial::laws::<GoldfishRtc>(&Order::Big);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<GoldfishRtc>(&Order::Little, &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip() -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("rtc", Made::of::<GoldfishRtc>(Order::Little).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x101000)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, 0x101000 + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, 0x101000 + at, &value.to_le_bytes());
    }
    fn time(&mut self) -> u64 {
        u64::from(self.get(0)) | u64::from(self.get(4)) << 32
    }
    fn put(&mut self, time: u64) {
        self.set(4, (time >> 32) as u32);
        self.set(0, time as u32);
    }
    fn alarm(&mut self, time: u64) {
        self.set(0xc, (time >> 32) as u32);
        self.set(8, time as u32);
    }
    fn high(&self) -> bool {
        self.slot.holds().0.first().copied().unwrap_or(false)
    }
}

#[test]
fn the_time_is_put_and_goes_on() {
    let mut c = chip();
    // What it had is the date, which moves: from here on it is what the guest wrote, or a little more.
    let time = 0x1234_5678_9abc_def0;
    c.put(time);
    let now = c.time();
    assert!((time..time + 60 * Ns::SECOND).contains(&now), "{now:#x}");
    // The high half is that of when the low one was read.
    c.put(0xffff_ffff);
    let (low, high) = (c.get(0), c.get(4));
    assert!(high == 0 && low == u32::MAX || high >= 1 && low < u32::MAX);
}

#[test]
fn its_alarm() {
    let mut c = chip();
    c.set(0x10, 1);
    let now = c.time();
    c.alarm(now + 3600 * Ns::SECOND);
    assert_eq!((c.get(0x18), c.high(), c.get(0x10)), (1, false, 1));
    assert_eq!(u64::from(c.get(8)) | u64::from(c.get(0xc)) << 32, now + 3600 * Ns::SECOND);
    // It is taken away.
    c.set(0x14, 0);
    assert_eq!((c.get(0x18), c.machine.next_due()), (0, None));
    // One of the past goes off at once.
    c.alarm(now);
    assert_eq!((c.get(0x18), c.high()), (0, true));
    // Without the interrupt on it is remembered.
    c.set(0x10, 0);
    assert!(!c.high());
    c.set(0x10, 1);
    assert!(c.high());
    c.set(0x1c, 0);
    assert!(!c.high());
    // To put the time after an alarm that waits sets it off.
    c.alarm(now + 3600 * Ns::SECOND);
    c.put(now + 3601 * Ns::SECOND);
    assert!(c.high());
}

#[test]
fn one_that_is_too_far_is_never() {
    let mut c = chip();
    c.set(0x10, 1);
    c.alarm(u64::MAX);
    assert_eq!((c.get(0x18), c.high()), (1, false));
    c.machine.step(Ns(1 << 40)).unwrap();
    assert!(!c.high());
}
