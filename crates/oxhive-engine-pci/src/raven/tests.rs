// Own
use super::*;
use crate::{Bus, Link, sample};
use std::sync::Arc;

const SEAT: Seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Raven>>(&(SEAT, ()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Raven>>(&(SEAT, ()), &[include_str!("states/1.hex")]);
}

fn made() -> (Arc<Machine>, Arc<Slot>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Pci<Raven>>((SEAT, ())).unwrap()).unwrap();
    machine.add("card", Made::of::<Pci<sample::Sample>>((Seat { devfn: 1 << 3, ..SEAT }, sample::Setup { messages: 0 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, slot, door)
}
fn get(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}

#[test]
fn the_configuration_by_both_ways() {
    let (_machine, _, mut d) = made();
    d.write(Space::MEMORY, 0x8000_0cf8, &0x8000_0800u32.to_le_bytes());
    assert_eq!((get(&mut d, 0x8000_0cf8), get(&mut d, 0x8000_0cfc)), (0x8000_0800, 0x10ff_1af4));
    d.write(Space::MEMORY, 0x8000_0cf8, &0x800u32.to_le_bytes());
    assert_eq!(get(&mut d, 0x8000_0cfc), !0);
    // Its own has the line 11, and the first card the 12.
    assert_eq!([0x8080_0800, 0x8080_1000, 0x8080_2000, 0x8080_0000].map(|at| get(&mut d, at)), [0x4801_1057, 0x10ff_1af4, !0, !0]);
    assert_eq!(get(&mut d, 0x8080_080c) & 0xffff, 0x1000);
}

#[test]
fn the_ports_together_or_apart() {
    let (machine, slot, mut d) = made();
    for at in [0x8000_0cf8, 0x8001_0cf8, 0x807f_0cf8] {
        d.write(Space::MEMORY, at, &(at as u32).to_le_bytes());
        assert_eq!(get(&mut d, 0x8000_0cf8), at as u32);
    }
    machine.set_line(&slot, APART, true);
    // 0xcf8 is 0x18 in the page 0x67.
    assert_eq!(get(&mut d, 0x8000_0000 + 0x67_000 + 0x18), 0x807f_0cf8);
    assert_eq!(get(&mut d, 0x8000_0cf8), !0);
}

#[test]
fn one_interrupt_for_all() {
    let (machine, slot, _) = made();
    for line in [4, 45, 127] {
        machine.set_line(&slot, line, true);
        assert!(slot.holds().0[0]);
    }
    machine.set_line(&slot, 4, false);
    machine.set_line(&slot, 45, false);
    assert!(slot.holds().0[0]);
    machine.set_line(&slot, 127, false);
    assert!(!slot.holds().0[0]);
}
