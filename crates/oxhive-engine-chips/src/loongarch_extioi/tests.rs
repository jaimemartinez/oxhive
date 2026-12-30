// Own
use super::*;
use std::sync::Arc;

fn setup(extension: bool) -> ExtioiSetup {
    ExtioiSetup { numbers: vec![0, 1, 2, 3, 9], extension, kernel: false }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Extioi>(&setup(true));
    trial::laws::<Extioi>(&setup(false));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Extioi>(&setup(true), &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(extension: bool) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("extioi", Made::of::<Extioi>(setup(extension)).unwrap()).unwrap();
    let numbers = setup(extension).numbers;
    for (kind, (from, _)) in areas::ALL.iter().take(if extension { 3 } else { 2 }).enumerate() {
        for (n, number) in numbers.iter().enumerate() {
            machine.place(&slot, (kind * numbers.len() + n) as u16, Some((iocsr::SPACE, iocsr::at(*number, *from))));
        }
    }
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, number: u32, address: u32) -> u32 {
        let mut b = [0xee; 4];
        self.door.read(iocsr::SPACE, iocsr::at(number, address), &mut b);
        u32::from_le_bytes(b)
    }
    fn wide(&mut self, number: u32, address: u32) -> u64 {
        let mut b = [0xee; 8];
        self.door.read(iocsr::SPACE, iocsr::at(number, address), &mut b);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, number: u32, address: u32, value: u32) {
        self.door.write(iocsr::SPACE, iocsr::at(number, address), &value.to_le_bytes());
    }
    fn line(&self, input: u16, high: bool) {
        self.machine.set_line(&self.slot, input, high);
    }
    /// The outputs that are high: the place of the processor in the list, and which one of its own.
    fn high(&self) -> Vec<(usize, usize)> {
        self.slot.holds().0.iter().enumerate().filter(|(_, h)| **h).map(|(n, _)| (n / 8, n % 8)).collect()
    }
}

#[test]
fn what_the_machine_is() {
    for extension in [true, false] {
        let mut c = chip(extension);
        assert_eq!([c.wide(9, 0), c.wide(0, 8), c.wide(1, 0x10), c.wide(1, 0x20)], [0x11, 0b11100, u64::from_le_bytes(*b"Loongson"), u64::from_le_bytes(*b"3A5000\0\0")]);
        // Without the extension it is always on.
        assert_eq!((c.wide(0, 0x420), c.get(0, 0x424)), if extension { (0, 0) } else { (1 << 48, 1 << 16) });
        c.set(0, 0x424, if extension { 0b11 << 16 } else { 0 });
        assert_eq!(c.wide(0, 0x420), 1 << 48);
        // An access of its low half does not turn it off.
        c.set(0, 0x420, 0);
        assert_eq!(c.wide(0, 0x420), 1 << 48);
    }
}

#[test]
fn an_input_goes_to_its_processor_by_its_output() {
    let mut c = chip(false);
    // Input 70: the third group, by output 2; processor 3, that is bit 3.
    c.set(0, 0x14c0, 0x0004_0000);
    c.set(0, 0x1c00 + 68, 0x0008_0000);
    c.line(70, true);
    assert_eq!((c.high(), c.get(3, 0x1808)), (vec![], 0));
    // One that is up when it is turned on asks.
    c.set(0, 0x1608, 1 << 6);
    assert_eq!((c.high(), c.get(3, 0x1808), c.get(0, 0x1808)), (vec![(3, 2)], 1 << 6, 0));
    // What waits goes with it to another processor.
    c.set(0, 0x1c00 + 68, 0x0002_0000);
    assert_eq!((c.high(), c.get(3, 0x1808), c.get(1, 0x1808)), (vec![(1, 2)], 0, 1 << 6));
    // A processor clears only its own.
    c.set(0, 0x1808, u32::MAX);
    assert_eq!(c.high(), [(1, 2)]);
    c.set(1, 0x1808, 1 << 6);
    assert_eq!(c.high(), []);
    c.line(70, false);
    c.line(70, true);
    c.line(70, false);
    // One that falls does not ask any more.
    assert_eq!((c.high(), c.get(1, 0x1808)), (vec![], 0));
    c.line(70, true);
    assert_eq!(c.high(), [(1, 2)]);
    c.set(0, 0x1608, 0);
    assert_eq!((c.high(), c.get(1, 0x1808)), (vec![], 0));
}

#[test]
fn a_message_asks_each_time() {
    let mut c = chip(false);
    c.set(0, 0x1604, 1);
    for _ in 0..2 {
        c.machine.message(&c.slot, MESSAGES, 0, 32);
        assert_eq!(c.high(), [(0, 0)]);
        c.set(0, 0x1804, 1);
        assert_eq!(c.high(), []);
    }
    // Off and on again, it does not come back; one that came while it was off does.
    c.set(0, 0x1604, 0);
    c.set(0, 0x1604, 1);
    assert_eq!(c.high(), []);
    c.set(0, 0x1604, 0);
    c.machine.message(&c.slot, MESSAGES, 0, 32);
    assert_eq!(c.high(), []);
    c.set(0, 0x1604, 1);
    assert_eq!(c.high(), [(0, 0)]);
    c.set(0, 0x1804, 1);
    for beyond in [256, u64::MAX] {
        c.machine.message(&c.slot, MESSAGES, 0, beyond);
    }
    assert_eq!(c.high(), []);
}

#[test]
fn more_than_four_processors() {
    let mut c = chip(true);
    assert_eq!((c.get(0, 0x4000_0000), c.get(0, 0x4000_0004)), (0b1011, 0));
    // Only what is in the features stays. Once it is on, it can only be put to 0.
    c.set(0, 0x4000_0004, u32::MAX);
    assert_eq!((c.get(0, 0x4000_0004), c.wide(0, 0x420)), (0b1011, 1 << 48));
    c.set(0, 0x4000_0004, 0b10);
    c.set(0, 0x4000_0000, 0);
    assert_eq!(c.wide(0, 0x4000_0000), 0b1011 << 32 | 0b1011);
    // Processor 9 is there; 8, 10 and 255 are not, and change nothing.
    c.set(0, 0x1600, u32::MAX);
    c.set(0, 0x1c00, 0x0909_0909);
    c.set(0, 0x1c00, 0x080a_ff02);
    assert_eq!(c.get(0, 0x1c00), 0x0909_0902);
    c.line(1, true);
    c.line(0, true);
    assert_eq!((c.high(), c.get(9, 0x1800), c.get(2, 0x1800)), (vec![(2, 0), (4, 0)], 2, 1));
    // Without the numbers, 9 is a bit for processor 0 and another one for 3.
    c.set(0, 0x4000_0004, 0);
    assert_eq!((c.high(), c.get(0, 0x1800), c.get(1, 0x1800)), (vec![(0, 0), (1, 0)], 2, 1));
}

#[test]
fn what_is_kept_and_what_is_not_there() {
    let mut c = chip(false);
    for (first, last) in [(0x14a0, 0x14bc), (0x1680, 0x169c)] {
        for at in [first, last] {
            c.set(0, at, 0x1234_5678);
            assert_eq!(c.get(9, at), 0x1234_5678);
        }
    }
    for at in [0x1400, 0x149c, 0x14c8, 0x15fc, 0x1620, 0x167c, 0x16a0, 0x17fc, 0x1820, 0x1bfc] {
        c.set(0, at, u32::MAX);
        assert_eq!(c.get(0, at), 0, "{at:#x}");
    }
    c.set(0, 0x1cfc, 0x0101_0101);
    assert_eq!((c.get(0, 0x1cfc), c.get(0, 0x1cf8)), (0x0101_0101, 0));
}

#[test]
fn another_processor_writes_here() {
    let mut c = chip(false);
    let say = |c: &Chip, number: u32, address: u32, keeps: u32, value: u32| c.machine.message(&c.slot, OTHERS, iocsr::at(number, address), u64::from(keeps) << 32 | u64::from(value));
    say(&c, 1, 0x1600, 0, 0xffff);
    say(&c, 1, 0x1600, 0xff, 0xff00_ff00);
    assert_eq!(c.get(0, 0x1600), 0xff00_ffff);
    c.line(1, true);
    say(&c, 0, 0x1800, 0xff, 0xff);
    assert_eq!(c.high(), [(0, 0)]);
    say(&c, 7, 0x1800, 0, 0xff);
    say(&c, 0, 0x1fff_f000, 0, 0xff);
    assert_eq!(c.high(), [(0, 0)]);
    say(&c, 0, 0x1800, 0, 0xff);
    assert_eq!(c.high(), []);
}
