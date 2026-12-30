// Own
use super::*;
use crate::{Link, Pci, Seat, sample};
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc440Pcix>(&Bus::ROOT);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc440Pcix>(&Bus::ROOT, &[include_str!("states/1.hex")]);
}

const CONFIG: u64 = 0xc_0ec0_0000;
const OWN: u64 = 0xc_0ec8_0000;

fn made() -> (Arc<Machine>, Arc<Slot>, Door) {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Ppc440Pcix>(Bus::ROOT).unwrap()).unwrap();
    for (area, at) in [(host::ADDRESS, CONFIG), (host::DATA, CONFIG + 4), (REGISTERS, OWN)] {
        machine.place(&slot, area, Some((Space::MEMORY, at)));
    }
    let seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 1, 0) };
    machine.add("card", Made::of::<Pci<sample::Sample>>((seat, sample::Setup { messages: 1 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, slot, door)
}
fn get(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}
fn put(d: &mut Door, at: u64, value: u32) {
    d.write(Space::MEMORY, at, &value.to_le_bytes());
}

#[test]
fn a_card_is_seen_through_it() {
    let (_machine, _slot, mut d) = made();
    // The highest bit is there whoever leaves it out, and the two lowest never.
    put(&mut d, CONFIG, 1 << 11 | 3);
    assert_eq!((get(&mut d, CONFIG), get(&mut d, CONFIG + 4)), (0x8000_0800, 0x10ff_1af4));
    // Only whole words are taken.
    d.write(Space::MEMORY, CONFIG, &[0x10]);
    assert_eq!(get(&mut d, CONFIG), 0x8000_0800);
    put(&mut d, CONFIG, 0);
    assert_eq!(get(&mut d, CONFIG + 4), u32::MAX);
    put(&mut d, CONFIG, 1 << 11 | 0x10);
    put(&mut d, CONFIG + 4, 0x9001_0000);
    put(&mut d, CONFIG, 1 << 11 | 4);
    put(&mut d, CONFIG + 4, 2);
    // 1 GiB of the bus from 0x8000_0000 on is seen at 0xd_8000_0000.
    for (at, value) in [(0x68, 0x8000_0000), (0x6c, 0xd), (0x74, 0x8000_0000), (0x70, 0xc000_0001)] {
        put(&mut d, OWN + at, value);
    }
    put(&mut d, 0xd_9001_0000, 77);
    assert_eq!(get(&mut d, 0xd_9001_0000), 77);
    put(&mut d, OWN + 0x70, 0xc000_0000);
    assert_eq!(get(&mut d, 0xd_9001_0000), 0);
}

#[test]
fn a_window_does_not_go_beyond_the_end() {
    let (_machine, _slot, mut d) = made();
    let mut out = |values: [u32; 5]| {
        let mut s = fresh();
        s.registers[OUT[0]..OUT[0] + 5].copy_from_slice(&values);
        for (at, value) in (0x68..).step_by(4).zip(values) {
            put(&mut d, OWN + at, value);
        }
        s.out(0)
    };
    assert_eq!(out([0, 1, 1, 0, 0]), Some((1 << 32, u64::from(u32::MAX), 0)));
    assert_eq!(out([0xffff_0000, u32::MAX, 0xfff0_0001, 0, 0]), None);
    assert_eq!(out([0, 0, 0xfff0_0001, 0xffff_0000, u32::MAX]), None);
}

#[test]
fn what_a_reset_leaves() {
    let (machine, slot, mut d) = made();
    for at in (0..0x100).step_by(4) {
        put(&mut d, OWN + at, 0x55);
    }
    let kept = |at: u64| at < 0x40 || (0x68..0x94).contains(&at) || (0x98..0xbc).contains(&at) || matches!(at, 0xe0 | 0xf8 | 0xfc);
    assert!((0..0x100).step_by(4).all(|at| get(&mut d, OWN + at) == if kept(at) { 0x55 } else { 0 }));
    machine.reset(&slot, Reset::Machine);
    assert!((0..0x100).step_by(4).all(|at| get(&mut d, OWN + at) == if at < 0x40 { 0x55 } else if at >= 0xf8 { u32::MAX } else { 0 }));
}

#[test]
fn all_the_pins_are_one_line() {
    let (machine, slot, _d) = made();
    machine.set_line(&slot, 4, true);
    machine.set_line(&slot, 127, true);
    machine.set_line(&slot, 4, false);
    assert!(slot.holds().0[0]);
    machine.set_line(&slot, 127, false);
    assert!(!slot.holds().0[0]);
}
