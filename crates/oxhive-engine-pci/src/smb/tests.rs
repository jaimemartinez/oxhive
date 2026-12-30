// Own
use super::*;
use crate::{Bus, Link};
use oxhive_engine_base::{Door, Machine, Made, Memory, Space, trial};

const SEAT: Seat = Seat { multifunction: true, link: Link::Root, ..Seat::new(Bus::ROOT, 0x1f, 3) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Smb>>(&(SEAT, ()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Smb>>(&(SEAT, ()), &[include_str!("states/1.hex")]);
}

fn set(d: &mut Door, port: u64, value: u8) {
    d.write(Space::PORTS, 0x700 + port, &[value]);
}
fn get(d: &mut Door, port: u64) -> u8 {
    let mut b = [0];
    d.read(Space::PORTS, 0x700 + port, &mut b);
    b[0]
}

#[test]
fn its_memories() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("smb", Made::of::<Pci<Smb>>((SEAT, ())).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let d = &mut machine.door();
    let config = |d: &mut Door, at: u64, value: u32| d.write(Bus::ROOT.config(), 0xfb << 12 | at, &value.to_le_bytes());
    config(d, 0x20, 0x700);
    config(d, 4, 1);
    // A word goes in at 0x10 of the second one, and comes out. Without the interrupt it is seen busy once.
    for (port, value) in [(3, 0x10), (4, 0x51 << 1), (5, 0xab), (6, 0xcd), (2, 3 << 2 | 0x40)] {
        set(d, port, value);
    }
    assert_eq!((get(d, 0), get(d, 0)), (BUSY, DONE));
    set(d, 0, DONE);
    for (port, value) in [(4, 0x51 << 1 | 1), (5, 0), (6, 0), (2, 3 << 2 | 0x41)] {
        set(d, port, value);
    }
    let pin = |slot: &oxhive_engine_base::Slot| slot.holds().0.contains(&true);
    assert_eq!((get(d, 0), get(d, 5), get(d, 6), pin(&slot)), (DONE, 0xab, 0xcd, true));
    set(d, 0, DONE);
    assert!(!pin(&slot));
    // Nobody at 0x58: an error, and nothing else is done while it is there.
    for (port, value) in [(4, 0x58 << 1), (2, 0x41)] {
        set(d, port, value);
    }
    assert_eq!(get(d, 0), ERROR);
    for (port, value) in [(4, 0x51 << 1), (2, 0x41)] {
        set(d, port, value);
    }
    assert_eq!(get(d, 0), ERROR);
    set(d, 0, ERROR);
    // Three bytes by the store, and then one by one.
    set(d, 0xd, 2);
    get(d, 2);
    for value in [2, 7, 8] {
        set(d, 7, value);
    }
    for (port, value) in [(3, 0x20), (5, 3), (2, 5 << 2 | 0x41)] {
        set(d, port, value);
    }
    assert_eq!(get(d, 0), DONE);
    set(d, 0, DONE);
    set(d, 0xd, 0);
    for (port, value) in [(4, 0x51 << 1 | 1), (2, 5 << 2 | 0x41)] {
        set(d, port, value);
    }
    assert_eq!((get(d, 0), get(d, 5), get(d, 7)), (BUSY | BYTE, 2, 7));
    set(d, 0, BYTE);
    assert_eq!((get(d, 0), get(d, 7)), (BUSY | BYTE, 8));
    set(d, 0, BYTE);
    assert_eq!(get(d, 0), DONE);
    // Off, its ports are of nobody.
    config(d, HOST as u64, 0);
    assert_eq!(get(d, 0), 0xff);
}
const BUSY: u8 = 1;
const DONE: u8 = 2;
const ERROR: u8 = 4;
const BYTE: u8 = 0x80;
