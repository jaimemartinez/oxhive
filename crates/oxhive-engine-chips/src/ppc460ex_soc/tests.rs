// Own
use super::*;
use std::sync::Arc;

const SETUP: Setup = Setup { buses: [Some(Space(20)), Some(Space(23))] };
const CONTROL: Space = Space(5);

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc460exSoc>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc460exSoc>(&SETUP, &[include_str!("states/1.hex")]);
}

fn made() -> (Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("soc", Made::of::<Ppc460exSoc>(SETUP).unwrap()).unwrap();
    for (area, at) in PLACES {
        machine.place(&slot, area, Some((CONTROL, at * 4)));
    }
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}
fn put(d: &mut Door, at: u64, value: u32) {
    d.write(CONTROL, at * 4, &value.to_be_bytes());
}
fn get(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(CONTROL, at * 4, &mut b);
    u32::from_be_bytes(b)
}

#[test]
fn what_it_says_of_itself() {
    let (_machine, mut d) = made();
    for (index, at, value) in [(0x60, 0x0c, 0xb501_0900), (0x61, 0x0c, 0), (0x20, 0x0e, 0xb519), (0x343, 0x0e, 0x1000), (0x365, 0x0e, 1)] {
        put(&mut d, at, index);
        put(&mut d, at + 1, 5);
        assert_eq!((get(&mut d, at), get(&mut d, at + 1)), (index, value));
    }
    assert_eq!([0x20, 0x34, 0x35, 0x66, 0xba, 0x320].map(|at| get(&mut d, at)), [0, 0x8000_0000, 0, 0, 0, 0]);
    put(&mut d, 0xa5, 9);
    assert_eq!((get(&mut d, 0xa4), get(&mut d, 0xa5)), (0, 9));
}

/// A copy by the third channel, with its control but for the bit that begins it.
fn copy(d: &mut Door, control: u32, count: u32, from: u64, to: u64) {
    for (n, value) in [(1, count), (2, (from >> 32) as u32), (3, from as u32), (4, (to >> 32) as u32), (5, to as u32), (0, copy::GO | control)] {
        put(d, 0x210 + n, value);
    }
}

#[test]
fn it_copies_memory() {
    let (machine, mut d) = made();
    let memory = machine.memory();
    let see = |at: u64| {
        let mut b = [0; 8];
        memory.read(at, &mut b).unwrap();
        b
    };
    let both = copy::TO_GOES_ON | copy::FROM_GOES_ON;
    memory.write(0x1000, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    copy(&mut d, both | 1 << 25, 3, 0x1000, 0x2000);
    assert_eq!(see(0x2000), [1, 2, 3, 4, 5, 6, 0, 0]);
    // Over itself, as if all had been read before.
    copy(&mut d, both, 6, 0x2000, 0x2001);
    assert_eq!(see(0x2000), [1, 1, 2, 3, 4, 5, 6, 0]);
    // One piece in each place, and all in one place.
    copy(&mut d, copy::TO_GOES_ON | 1 << 25, 3, 0x1002, 0x3000);
    copy(&mut d, copy::FROM_GOES_ON | 1 << 25, 3, 0x1000, 0x3006);
    assert_eq!(see(0x3000), [3, 4, 3, 4, 3, 4, 5, 6]);
    // Down, from the last piece on.
    copy(&mut d, both | copy::DOWN, 4, 0x1007, 0x4007);
    assert_eq!(see(0x4000), [0, 0, 0, 0, 5, 6, 7, 8]);
    // Its registers stay, and nothing is told.
    assert_eq!((get(&mut d, 0x210), get(&mut d, 0x211), get(&mut d, 0x220)), (copy::GO | both | copy::DOWN, 4, 0));
}

/// The sizes and the places are of the guest: what is not whole is not begun.
#[test]
fn a_copy_that_does_not_fit_does_nothing() {
    let (machine, mut d) = made();
    let memory = machine.memory();
    let both = copy::TO_GOES_ON | copy::FROM_GOES_ON;
    memory.write((1 << 20) - 4, &[9; 4]).unwrap();
    for (control, count, from, to) in [
        (both, 0, 0, 0xf_fffc),
        (both | 3 << 25, u32::MAX, 0, 0xf_fffc),
        (both | 3 << 25, 0xffff, u64::MAX, 0xf_fffc),
        (both | copy::DOWN | 3 << 25, 0xffff, 0x100, 0xf_fffc),
        (both, 5, 0, 0xf_fffc),
        (both, 4, u64::MAX - 1, 0xf_fffc),
        (both, 8, 0, u64::MAX - 7),
    ] {
        copy(&mut d, control, count, from, to);
    }
    let mut b = [0; 4];
    memory.read((1 << 20) - 4, &mut b).unwrap();
    assert_eq!(b, [9; 4]);
}

#[test]
fn a_guest_finds_its_buses_empty() {
    let (_machine, mut d) = made();
    let mut see = |d: &mut Door, high: u32, low: u32, mask: u32| {
        for (n, value) in [(0, high), (1, low), (2, mask)] {
            put(d, 0x120 + n, value);
        }
        let mut b = [0; 4];
        d.read(Space::MEMORY, u64::from(high) << 32 | u64::from(low), &mut b);
        u32::from_le_bytes(b)
    };
    assert_eq!(see(&mut d, 0xd, 0x2000_0000, 0xf000_0001), u32::MAX);
    // 512 MiB are 256.
    assert_eq!(see(&mut d, 0xd, 0x2000_0000, 0xe000_0001), u32::MAX);
    // Closed, none, too small, no power of two, and beyond the end.
    for (high, low, mask) in [(0xd, 0, 0xf000_0000), (0xd, 0, 1), (0xd, 0, 0xffff_0001), (0xd, 0, 0xfd00_0001), (u32::MAX, 0xf800_0000, 0xf000_0001)] {
        assert_eq!(see(&mut d, high, low, mask), 0, "{mask:#x}");
        assert_eq!(get(&mut d, 0x122), mask);
    }
    assert_eq!(get(&mut d, 0x102), 0);
    put(&mut d, 0x116, 3);
    // There are 23 of each one.
    put(&mut d, 0x117, 3);
    assert_eq!((get(&mut d, 0x116), get(&mut d, 0x117)), (3, 0));
}
