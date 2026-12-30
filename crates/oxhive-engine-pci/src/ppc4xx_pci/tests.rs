// Own
use super::*;
use crate::{Bus, Link, sample};
use std::sync::Arc;

const SEAT: Seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
const SETUP: super::Setup = super::Setup { config: 0xeec0_0000, registers: 0xef40_0000, ports: 0xe800_0000 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Ppc4xxPci>>(&(SEAT, SETUP));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Ppc4xxPci>>(&(SEAT, SETUP), &[include_str!("states/1.hex")]);
}

fn machine() -> (Arc<Machine>, Arc<Slot>) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Pci<Ppc4xxPci>>((SEAT, SETUP)).unwrap()).unwrap();
    (machine, slot)
}
fn read(door: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    door.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}
fn write(door: &mut Door, at: u64, value: u32) {
    door.write(Space::MEMORY, at, &value.to_le_bytes());
}

#[test]
fn what_is_seen_through_it() {
    let (machine, _slot) = machine();
    let seat = Seat { devfn: 3 << 3, ..SEAT };
    machine.add("card", Made::of::<Pci<sample::Sample>>((seat, sample::Setup { messages: 1 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let mut config = |at: u32, value: Option<u32>| {
        write(&mut d, SETUP.config, 1 << 31 | at);
        if let Some(v) = value {
            write(&mut d, SETUP.config + 4, v);
        }
        read(&mut d, SETUP.config + 4)
    };
    assert_eq!((config(0, None), config(8, None) >> 8, config(3 << 11, None), config(4 << 11, None)), (0x027f_1014, 0x06_80_00, 0x10ff_1af4, u32::MAX));
    config(3 << 11 | 0x10, Some(0x9001_0000));
    config(3 << 11 | 4, Some(2));
    // The memory of the bus is seen where it is.
    write(&mut d, 0x9001_0000, 77);
    assert_eq!((read(&mut d, 0x9001_0000), read(&mut d, 0x9002_0000)), (77, 0));
}

#[test]
fn its_windows_are_only_kept() {
    let (machine, slot) = machine();
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    for n in 0..16 {
        write(&mut d, SETUP.registers + n * 4, 0x1000 + n as u32);
    }
    assert!((0..16).all(|n| read(&mut d, SETUP.registers + n * 4) == 0x1000 + n as u32));
    machine.reset(&slot, Reset::Bus);
    assert!((0..16).all(|n| read(&mut d, SETUP.registers + n * 4) == 0));
}

#[test]
fn each_slot_has_a_line() {
    let (machine, slot) = machine();
    machine.reset_all(Reset::On);
    for (device, line) in [(1, 0), (2, 1), (4, 3), (5, 0)] {
        for pin in 0..4 {
            machine.set_line(&slot, device * 4 + pin, true);
            let high: Vec<usize> = (0..4).filter(|n| slot.holds().0[*n]).collect();
            assert_eq!(high, [line], "{device} {pin}");
            machine.set_line(&slot, device * 4 + pin, false);
        }
    }
}
