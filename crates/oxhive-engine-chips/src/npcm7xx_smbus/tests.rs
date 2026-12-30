// Own
use super::*;
use crate::i2c::{eeprom::Eeprom, mux::Mux, tmp105::Tmp105};
use std::sync::Arc;

fn setup() -> Setup {
    let mut bus = Bus::new();
    bus.put(0x48, None, Tmp105::new()).unwrap();
    bus.put(0x50, None, Eeprom::new(8192, 2, true, &[]).unwrap()).unwrap();
    let mux = bus.put(0x75, None, Mux::new(8)).unwrap();
    bus.put(0x5c, Some((mux, 4)), Tmp105::new()).unwrap();
    Setup { bus }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Master>(&setup());
    trial::laws::<Master>(&Setup::default());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Master>(&Setup::default(), &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("smbus", Made::of::<Master>(setup()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.place(&slot, BY_NAME, Some((Space::MEMORY, 0x10_0000)));
    machine.reset_all(Reset::On);
    let mut c = Chip { door: machine.door(), machine, slot };
    c.set(CTL2, 1);
    c
}
const DATA: u64 = 0;
const STATUS: u64 = 2;
const CTL1: u64 = 6;
const CTL2: u64 = 0xa;
const CTL3: u64 = 0xe;
const CST3: u64 = 0x19;
const INTERRUPTS: u8 = 0x04;

impl Chip {
    fn set(&mut self, at: u64, value: u8) {
        self.door.write(Space::MEMORY, at, &[value]);
    }
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0xee];
        self.door.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    fn line(&self) -> bool {
        self.slot.holds().0.first().copied().unwrap_or(false)
    }
    /// The address, with a halt after it.
    fn begin(&mut self, byte: u8) {
        self.set(CTL1, INTERRUPTS | 0x81);
        assert_eq!(self.get(STATUS), 0x43);
        self.set(DATA, byte);
        assert_eq!(self.get(STATUS), 0x0a | !byte & 1);
        assert!(self.line());
        self.set(STATUS, 8);
        assert_eq!(self.get(STATUS), 0x42 | !byte & 1);
    }
    fn write(&mut self, address: u8, bytes: &[u8]) {
        self.begin(address << 1);
        for b in bytes {
            self.set(DATA, *b);
            assert_eq!(self.get(STATUS), 0x43);
        }
        self.set(CTL1, 2);
        self.is_free();
    }
    fn is_free(&mut self) {
        assert_eq!((self.get(STATUS), self.get(4), self.get(CST3)), (0, 0x10, 0x80));
        self.set(CST3, 0x80);
        assert_eq!((self.get(CST3), self.line()), (0, false));
    }
}

#[test]
fn what_there_is_after_a_reset() {
    let mut c = chip();
    c.set(CTL2, 0);
    let all: Vec<(u64, u8)> = (0..0x20).map(|at| (at, c.get(at))).filter(|(_, v)| *v != 0).collect();
    assert_eq!(all, [(4, 0x10), (0xe, 0xc0), (0x1a, 7), (0x1f, 0x81)]);
    c.set(CTL3, 0xe0);
    let all: Vec<(u64, u8)> = (0x10..0x1f).map(|at| (at, c.get(at))).filter(|(_, v)| *v != 0).collect();
    assert_eq!(all, [(0x14, 0x3f), (0x1e, 1)]);
}

#[test]
fn it_writes_and_reads_a_byte_at_a_time() {
    let mut c = chip();
    c.write(0x48, &[2, 0x12, 0x34]);
    c.write(0x48, &[2]);
    // Two bytes: the second one is refused, and it stops before the guest takes it.
    c.set(CTL1, INTERRUPTS | 0x81);
    c.set(DATA, 0x91);
    c.set(STATUS, 8);
    c.set(CTL1, INTERRUPTS | 0x90);
    assert_eq!(c.get(DATA), 0x12);
    c.set(CTL1, INTERRUPTS | 0x82);
    assert_eq!(c.get(STATUS), 0x42);
    assert_eq!(c.get(DATA), 0x30);
    c.is_free();
    // Nothing more is taken.
    assert_eq!((c.get(DATA), c.get(STATUS)), (0x30, 0));
}

#[test]
fn where_there_is_nobody_it_is_refused() {
    let mut c = chip();
    c.set(CTL1, INTERRUPTS | 0x81);
    c.set(DATA, 0x20);
    assert_eq!((c.get(STATUS), c.line(), c.get(0x18)), (0x13, true, 0x80));
    c.set(DATA, 1);
    c.set(STATUS, 0x10);
    c.set(CTL1, 2);
    c.is_free();
    // Turned off nothing begins.
    c.set(CTL2, 0);
    c.set(CTL1, INTERRUPTS | 0x81);
    assert_eq!((c.get(STATUS), c.line()), (0, false));
}

#[test]
fn it_reads_by_its_queue() {
    let mut c = chip();
    let bytes: Vec<u8> = (1..=30).collect();
    // The memory turns at 32.
    let mut all = vec![0, 0];
    all.extend(&bytes);
    c.write(0x50, &all);
    c.write(0x50, &[0, 0]);
    c.set(0x1d, QUEUE);
    c.set(CTL3, 0xe0);
    c.set(0x1e, 0x50);
    c.set(CTL1, INTERRUPTS | 0x81);
    c.set(DATA, 0xa1);
    c.set(STATUS, 8);
    assert_eq!((c.get(0x1c), c.line()), (0x50, true));
    let mut got: Vec<u8> = (0..16).map(|_| c.get(DATA)).collect();
    assert_eq!((c.get(0x1c), c.get(0x10)), (0x40, 2));
    // The rest, and the last one is refused.
    c.set(0x1e, 0x60 | 14);
    c.set(0x1c, 0x40);
    assert_eq!(c.get(0x1c), 0x40 | 14);
    c.set(CTL1, INTERRUPTS | 2);
    got.extend((0..14).map(|_| c.get(DATA)));
    assert_eq!(got, bytes);
    assert_eq!((c.get(STATUS), c.get(CST3)), (0, 0x80));
    // More than there is room for, and nothing.
    for (threshold, brings) in [(0x1f, 0x50), (0, 0)] {
        c.set(0x10, 0x40);
        c.set(0x1e, threshold);
        c.set(CTL1, 1);
        c.set(DATA, 0xa1);
        assert_eq!(c.get(0x1c), brings);
        c.set(CTL2, 0);
        c.set(CTL2, 1);
    }
}

#[test]
fn its_chips_are_asked_by_name_and_reached_behind_others() {
    let mut c = chip();
    // The last thermometer is hot.
    c.door.write(Space::MEMORY, 0x10_0300, &50_000_i64.to_le_bytes());
    let mut b = [0; 8];
    c.door.read(Space::MEMORY, 0x10_0300, &mut b);
    assert_eq!(i64::from_le_bytes(b), 50_000);
    c.write(0x75, &[0x10]);
    c.write(0x5c, &[0]);
    c.begin(0x5c << 1 | 1);
    assert_eq!(c.get(DATA), 50);
    // It stays as hot over a reset, and the way is closed.
    c.machine.reset_all(Reset::Machine);
    c.door.read(Space::MEMORY, 0x10_0300, &mut b);
    assert_eq!(i64::from_le_bytes(b), 50_000);
    c.set(CTL2, 1);
    c.set(CTL1, 0x81);
    c.set(DATA, 0x5c << 1);
    assert_eq!(c.get(STATUS), 0x13);
}
