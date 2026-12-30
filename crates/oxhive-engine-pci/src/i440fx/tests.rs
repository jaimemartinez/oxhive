// Own
use super::*;
use crate::Bus;
use oxhive_engine_base::{Machine, Made, Memory, Part, trial};

const NEW: Setup = Setup { memory: 128 << 20 };
const SEAT: Seat = Seat::new(Bus::ROOT, 0, 0);

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<I440fx>>(&(SEAT, NEW));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<I440fx>>(&(SEAT, NEW), &[include_str!("states/1.hex")]);
}

#[test]
fn what_it_shows() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: 16 << 20, file: None, read_only: false }]).unwrap());
    machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 16 << 20, rank: host::MEMORY, shows: (RAM, 0), read_only: false, written: None }));
    // The bus has memory of its own in all that it shows.
    machine.set_memory_of(Bus::ROOT.memory(), Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap());
    let slot = machine.add("north", Made::of::<Pci<I440fx>>((SEAT, NEW)).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    let mut b = [0; 4];
    door.write(Space::PORTS, 0xcf8, &0x8000_0000u32.to_le_bytes());
    door.read(Space::PORTS, 0xcfc, &mut b);
    assert_eq!(u32::from_le_bytes(b), 0x1237_8086);
    let mut set = |at: u32, value: u8| {
        door.write(Space::PORTS, 0xcf8, &(0x8000_0000 | at & 0xfc).to_le_bytes());
        door.write(Space::PORTS, 0xcfc + u64::from(at & 3), &[value]);
    };
    let mut see = machine.door();
    let mut get = |space, at| {
        let mut b = [0];
        see.read(space, at, &mut b);
        b[0]
    };
    let mut put = machine.door();
    // Each piece in its four ways: the bus, memory only to read, memory, memory.
    for n in 0..13u32 {
        let (register, half, at) = if n == 0 { (0x59, 4, 0xf0000) } else { (0x59 + n.div_ceil(2), if n % 2 == 0 { 4 } else { 0 }, 0xbc000 + u64::from(n) * 0x4000) };
        put.write(RAM, at, &[1]);
        put.write(Bus::ROOT.memory(), at, &[2]);
        for (how, seen, kept) in [(0, 2, 1), (1, 1, 1), (2, 1, 9), (3, 9, 9)] {
            set(register, how << half);
            assert_eq!(get(Space::MEMORY, at), seen, "{n} {how}");
            put.write(Space::MEMORY, at, &[9]);
            assert_eq!(get(RAM, at), kept, "{n} {how}");
            put.write(Bus::ROOT.memory(), at, &[2]);
        }
    }
    put.write(RAM, SMRAM_AT, &[5]);
    put.write(Bus::ROOT.memory(), SMRAM_AT, &[6]);
    assert_eq!((get(Space::MEMORY, SMRAM_AT), get(SMM, SMRAM_AT)), (6, 6));
    set(SMRAM as u32, ON);
    assert_eq!((get(Space::MEMORY, SMRAM_AT), get(SMM, SMRAM_AT)), (6, 5));
    set(SMRAM as u32, OPEN);
    assert_eq!(get(Space::MEMORY, SMRAM_AT), 5);
    // Locked it closes, and does not open any more.
    set(SMRAM as u32, OPEN | LOCKED | ON);
    set(SMRAM as u32, OPEN);
    assert_eq!((get(Space::MEMORY, SMRAM_AT), get(SMM, SMRAM_AT)), (6, 5));
}

#[test]
fn the_lock_of_the_memory_of_smm_holds_until_a_reset() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("north", Made::of::<Pci<I440fx>>((SEAT, NEW)).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    // Writes the register, and says what is read in it then.
    let mut set = |value: u8| {
        door.write(Space::PORTS, 0xcf8, &0x8000_0070u32.to_le_bytes());
        door.write(Space::PORTS, 0xcfe, &[value]);
        let mut b = [0];
        door.read(Space::PORTS, 0xcfe, &mut b);
        b[0]
    };
    for _ in 0..2 {
        assert_ne!(set(OPEN | ON) & OPEN, 0);
        assert_eq!(set(ON) & OPEN, 0);
        let locked = set(OPEN | LOCKED | ON);
        assert_eq!(locked & (OPEN | LOCKED | ON), LOCKED | ON);
        for value in [OPEN | ON, 0, 0xff] {
            assert_eq!(set(value), locked);
        }
        machine.reset(&slot, Reset::Machine);
    }
}
