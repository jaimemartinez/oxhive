// Own
use super::*;
use crate::{Bus, Link, sample};
use std::sync::Arc;

const fn seat(which: Which) -> Seat {
    Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, which.devfn(), 0) }
}
const fn setup(which: Which) -> super::Setup {
    super::Setup { which, config: (0xf280_0000, 0xf2c0_0000), memory: Some((0x8000_0000, 0x1000_0000)), ports: Some((0xf200_0000, 0x80_0000)) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<MacPci>>(&(seat(Which::Cards), setup(Which::Cards)));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<MacPci>>(&(seat(Which::Cards), setup(Which::Cards)), &[include_str!("states/1.hex")]);
}

fn machine(which: Which) -> Arc<Machine> {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.add("bridge", Made::of::<Pci<MacPci>>((seat(which), setup(which))).unwrap()).unwrap();
    machine.add("card", Made::of::<Pci<sample::Sample>>((Seat { devfn: 13 << 3, ..seat(which) }, sample::Setup { messages: 1 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    machine
}
fn read(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}
fn write(d: &mut Door, at: u64, value: u32) {
    d.write(Space::MEMORY, at, &value.to_le_bytes());
}

#[test]
fn the_configuration_in_its_three_ways() {
    let machine = machine(Which::Cards);
    let mut d = machine.door();
    let mut get = |address: u32, more: u64| {
        write(&mut d, 0xf280_0000, address);
        read(&mut d, 0xf2c0_0000 + more)
    };
    // As a PC, with a bit for each device, and with the bus.
    assert_eq!([get(ENABLED | 13 << 11, 0), get(1 << 13, 0), get(13 << 11 | 1, 0)], [0x10ff_1af4; 3]);
    assert_eq!([get(1 << 11, 0), get(ENABLED | 11 << 11 | 0x48, 0), get(1 << 11 | 0x48, 0), get(1 << 11 | 8, 4)], [0x001f_106b, 0x0100_0000, 0x0100_0000, 0x1008]);
    assert_eq!([get(0, 0), get(1 << 12, 0)], [u32::MAX; 2]);
    write(&mut d, 0xf280_0004, 5);
    assert_eq!((read(&mut d, 0xf280_0000), read(&mut d, 0xf280_0004)), (1 << 12, 0));
}

#[test]
fn what_each_one_is() {
    for (which, id) in [(Which::Grackle, 0x0002_1057), (Which::Graphics, 0x0020_106b), (Which::Inside, 0x001e_106b), (Which::U3, 0x004b_106b)] {
        let machine = machine(which);
        let mut d = machine.door();
        write(&mut d, 0xf280_0000, ENABLED | u32::from(which.devfn()) << 8);
        assert_eq!(read(&mut d, 0xf2c0_0000), id);
        // The memory of the bus is seen.
        write(&mut d, 0xf280_0000, ENABLED | 13 << 11 | 0x10);
        write(&mut d, 0xf2c0_0000, 0x8001_0000);
        write(&mut d, 0xf280_0000, ENABLED | 13 << 11 | 4);
        write(&mut d, 0xf2c0_0000, 2);
        write(&mut d, 0x8001_0000, 77);
        assert_eq!((read(&mut d, 0x8001_0000), read(&mut d, 0x8002_0000)), (77, 0));
    }
}
