// Own
use super::*;
use crate::sample;
use crate::{Bus, Link, regs};
use oxhive_engine_base::{Door, Machine, Made, Memory, Part, Slot, trial};
use std::sync::Arc;

const NEW: Setup = Setup { below: 128 << 20, tseg: 16, smbase: true, smm: true };
const SEAT: Seat = Seat { link: Link::Root, bus: Bus::ROOT, devfn: 0, multifunction: false };

#[test]
fn it_keeps_the_laws() {
    for setup in [NEW, Setup { smm: false, ..NEW }, Setup { smbase: false, tseg: 0, below: 1 << 20, ..NEW }] {
        trial::laws::<Pci<Mch>>(&(SEAT, setup));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Mch>>(&(SEAT, NEW), &[include_str!("states/1.hex")]);
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}

/// A bridge with 128 MiB, and a sample at 02.0.
fn bench() -> Bench {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: 128 << 20, file: None, read_only: false }]).unwrap());
    let shows = |rank, len, space| Window { space: Space::MEMORY, at: 0, len, rank, shows: (space, 0), read_only: false, written: None };
    machine.window(0, Some(shows(host::MEMORY, 128 << 20, RAM)));
    machine.window(1, Some(shows(host::UNDER, u64::MAX, Bus::ROOT.memory())));
    let slot = machine.add("mch", Made::of::<Pci<Mch>>((SEAT, NEW)).unwrap()).unwrap();
    let other = machine.add("sample", sample::made(Seat::new(Bus::ROOT, 2, 0), 1).unwrap()).unwrap();
    for s in [&slot, &other] {
        machine.reset(s, Reset::On);
    }
    Bench { door: machine.door(), machine, slot }
}

impl Bench {
    fn get(&mut self, space: Space, at: u64, bytes: usize) -> u64 {
        let mut b = [0; 8];
        self.door.read(space, at, &mut b[..bytes]);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, space: Space, at: u64, bytes: usize, value: u64) {
        self.door.write(space, at, &value.to_le_bytes()[..bytes]);
    }
    fn choose(&mut self, device: u64, at: usize) {
        self.set(Space::PORTS, 0xcf8, 4, 1 << 31 | device << 11 | at as u64 & !3);
    }
    fn config(&mut self, device: u64, at: usize, bytes: usize) -> u64 {
        self.choose(device, at);
        self.get(Space::PORTS, 0xcfc + at as u64 % 4, bytes)
    }
    fn set_config(&mut self, device: u64, at: usize, bytes: usize, value: u64) {
        self.choose(device, at);
        self.set(Space::PORTS, 0xcfc + at as u64 % 4, bytes, value);
    }
}

#[test]
fn the_two_ports() {
    let mut b = bench();
    assert_eq!(b.get(Space::PORTS, 0xcfc, 4), 0xffff_ffff);
    assert_eq!(b.config(0, 0, 4), 0x29c0_8086);
    assert_eq!((b.config(2, 0, 4), b.config(2, 2, 2), b.config(2, 3, 1)), (0x10ff_1af4, 0x10ff, 0x10));
    // Where there is nobody, and in a bus that is not.
    assert_eq!((b.config(3, 0, 4), b.config(32, 0, 4)), (0xffff_ffff, 0xffff_ffff));
    b.set(Space::PORTS, 0xcf8, 4, 0xffff_ffff);
    assert_eq!((b.get(Space::PORTS, 0xcf8, 4), b.get(Space::PORTS, 0xcf8, 1)), (0xffff_ffff, 0xff));
    b.set(Space::PORTS, 0xcf8, 2, 0);
    assert_eq!(b.get(Space::PORTS, 0xcf8, 4), 0xffff_ffff);
}

#[test]
fn the_configuration_in_memory() {
    let mut b = bench();
    let base = 0xb000_0000;
    assert_eq!(b.get(Space::MEMORY, base, 4), 0);
    b.set_config(0, ECAM, 4, base | 1);
    assert_eq!(b.get(Space::MEMORY, base + (2 << 15), 4), 0x10ff_1af4);
    // It has only 256 bytes, and bus 1 is not.
    assert_eq!((b.get(Space::MEMORY, base + (2 << 15) + 0x100, 4), b.get(Space::MEMORY, base + (1 << 20), 4)), (0xffff_ffff, 0xffff_ffff));
    // A size that does not exist changes nothing.
    b.set_config(0, ECAM, 4, 0xc000_0007);
    assert_eq!(b.get(Space::MEMORY, base, 4), 0x29c0_8086);
    b.set_config(0, ECAM, 4, 0xc400_0005);
    assert_eq!((b.get(Space::MEMORY, 0xc400_0000, 4), b.get(Space::MEMORY, 0xc800_0000, 4), b.get(Space::MEMORY, base, 4)), (0x29c0_8086, 0, 0));
}

#[test]
fn a_piece_goes_to_the_memory_or_to_the_bus() {
    let mut b = bench();
    // The sample is under 0xC0000, in the bus.
    b.set_config(2, regs::BARS, 4, 0xc0000);
    b.set_config(2, regs::COMMAND, 2, 2);
    let at = 0xc0000;
    b.set(Space::MEMORY, at, 4, 5);
    b.set_config(0, PAM + 1, 1, 1);
    assert_eq!(b.get(Space::MEMORY, at, 4), 0);
    b.set(Space::MEMORY, at, 4, 6);
    b.set_config(0, PAM + 1, 1, 3);
    assert_eq!(b.get(Space::MEMORY, at, 4), 0);
    b.set(Space::MEMORY, at, 4, 7);
    b.set_config(0, PAM + 1, 1, 1);
    assert_eq!(b.get(Space::MEMORY, at, 4), 7);
    b.set_config(0, PAM + 1, 1, 0);
    assert_eq!(b.get(Space::MEMORY, at, 4), 5);
    // The one of 64 KiB goes by the high half of the first.
    b.set_config(0, PAM, 1, 0x30);
    b.set(Space::MEMORY, 0xffff0, 4, 8);
    b.set_config(0, PAM, 1, 0x10);
    b.set(Space::MEMORY, 0xffff0, 4, 9);
    assert_eq!(b.get(Space::MEMORY, 0xffff0, 4), 8);
}

#[test]
fn the_memory_of_smm() {
    let mut b = bench();
    assert_eq!((b.config(0, SMRAM, 1), b.config(0, ESMRAMC, 1)), (0x02, 0x38));
    b.set_config(0, SMRAM, 1, u64::from(OPEN));
    b.set(Space::MEMORY, 0xa0000, 4, 0x1234);
    b.set_config(0, SMRAM, 1, u64::from(LOCKED | ON | OPEN));
    assert_eq!(b.config(0, SMRAM, 1), u64::from(LOCKED | ON | 2));
    b.set_config(0, SMRAM, 1, u64::from(OPEN));
    assert_eq!(b.config(0, SMRAM, 1), u64::from(LOCKED | ON | 2));
    b.set(SMM, 0x100, 4, 0x77);
    assert_eq!((b.get(SMM, 0xa0000, 4), b.get(Space::MEMORY, 0x100, 4)), (0x1234, 0x77));
    b.set(SMM, 0xa0000, 4, 0x4321);
    b.set_config(0, ESMRAMC, 1, 0xff);
    assert_eq!(b.config(0, ESMRAMC, 1), 0x38);
    b.machine.reset(&b.slot, Reset::Machine);
    b.set_config(0, SMRAM, 1, u64::from(OPEN));
    assert_eq!(b.get(Space::MEMORY, 0xa0000, 4), 0x4321);
}

#[test]
fn tseg() {
    for (kind, mib) in [(0, 1), (1, 2), (2, 8), (3, 16)] {
        let mut b = bench();
        let at = (128 - mib) << 20;
        b.set(Space::MEMORY, at, 1, 0x55);
        b.set_config(0, ESMRAMC, 1, kind << 1 | 1);
        assert_eq!(b.get(Space::MEMORY, at, 1), 0x55);
        b.set_config(0, SMRAM, 1, ON.into());
        assert_eq!((b.get(Space::MEMORY, at - 1, 1), b.get(Space::MEMORY, at, 1), b.get(SMM, at, 1)), (0, 0xff, 0x55));
        assert_eq!((b.get(Space::MEMORY, (128 << 20) - 1, 1), b.get(Space::MEMORY, 128 << 20, 1)), (0xff, 0));
    }
    let mut b = bench();
    assert_eq!(b.config(0, TSEG_MIB, 2), 16);
    b.set_config(0, TSEG_MIB, 2, 0x1234);
    assert_eq!(b.config(0, TSEG_MIB, 2), 0x1234);
    b.set_config(0, TSEG_MIB, 2, 0xffff);
    assert_eq!(b.config(0, TSEG_MIB, 2), 16);
}

#[test]
fn where_smm_begins_can_be_closed() {
    let mut b = bench();
    b.set(Space::MEMORY, SMBASE_AT, 1, 0x66);
    assert_eq!(b.config(0, SMBASE, 1), 0);
    b.set_config(0, SMBASE, 1, 0xff);
    assert_eq!(b.config(0, SMBASE, 1), 1);
    b.set_config(0, SMBASE, 1, 2);
    b.set_config(0, SMBASE, 1, 0xff);
    assert_eq!(b.config(0, SMBASE, 1), 2);
    b.set(Space::MEMORY, SMBASE_AT, 1, 0);
    assert_eq!((b.get(Space::MEMORY, SMBASE_AT, 1), b.get(Space::MEMORY, SMBASE_AT + LOW_LEN, 1), b.get(SMM, SMBASE_AT, 1)), (0xff, 0, 0x66));
    b.machine.reset(&b.slot, Reset::Machine);
    assert_eq!((b.config(0, SMBASE, 1), b.get(Space::MEMORY, SMBASE_AT, 1)), (0, 0x66));
}
