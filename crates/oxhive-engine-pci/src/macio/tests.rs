// Own
use super::*;
use crate::{Bus, Link};
use std::sync::Arc;

const fn seat() -> Seat {
    Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 16, 0) }
}

#[test]
fn it_keeps_the_laws() {
    for new in [false, true] {
        trial::laws::<Pci<Macio>>(&(seat(), super::Setup { new }));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Macio>>(&(seat(), super::Setup { new: true }), &[include_str!("states/1.hex")]);
}

fn machine(new: bool) -> Arc<Machine> {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.add("macio", Made::of::<Pci<Macio>>((seat(), super::Setup { new })).unwrap()).unwrap();
    // Somebody inside, that is only there to be found.
    let other = machine.add("inside", Made::of::<Pci<Macio>>((Seat::new(Bus::ROOT, 17, 0), super::Setup { new: true })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    machine.place(&other, 0, Some((INSIDE, at::DMA)));
    machine
}
fn config(d: &mut Door, at: u64, value: u32) {
    d.write(Bus::ROOT.config(), 16 << 15 | at, &value.to_le_bytes());
}
fn word(d: &mut Door, space: Space, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(space, at, &mut b);
    u32::from_le_bytes(b)
}

#[test]
fn which_one_it_is() {
    for (new, id) in [(false, 0x0010_106b), (true, 0x0022_106b)] {
        let machine = machine(new);
        let mut d = machine.door();
        assert_eq!(word(&mut d, Bus::ROOT.config(), 16 << 15), id);
        assert_eq!(word(&mut d, Bus::ROOT.config(), 16 << 15 | 8), 0xff00_0000);
    }
}

#[test]
fn the_area_shows_what_is_inside_and_only_where_it_is() {
    let machine = machine(true);
    let mut d = machine.door();
    machine.step(Ns(1_000_000_000)).unwrap();
    // It is nowhere until the guest says so.
    assert_eq!(word(&mut d, Space::MEMORY, 0x8000_0000 + at::TIMER + 0x38), 0);
    config(&mut d, 0x10, 0x8000_0000);
    config(&mut d, 4, 2);
    assert_eq!(word(&mut d, Space::MEMORY, 0x8000_0000 + at::TIMER + 0x38), 18_432_000);
    assert_eq!(word(&mut d, Space::MEMORY, 0x8000_0000 + at::DMA + 0x38), 18_432_000);
    assert_eq!(word(&mut d, Space::MEMORY, 0x8000_0000 + at::TIMER + 0x34), 0);
    config(&mut d, 0x10, 0x9000_0000);
    assert_eq!(word(&mut d, Space::MEMORY, 0x8000_0000 + at::TIMER + 0x38), 0);
    assert_eq!(word(&mut d, Space::MEMORY, 0x9000_0000 + at::TIMER + 0x38), 18_432_000);
    config(&mut d, 4, 0);
    assert_eq!(word(&mut d, Space::MEMORY, 0x9000_0000 + at::TIMER + 0x38), 0);
}

#[test]
fn the_timer_goes_over_32_bits() {
    let machine = machine(true);
    let mut d = machine.door();
    // 2^32 of its counts are 233.02 seconds.
    machine.step(Ns(234_000_000_000)).unwrap();
    let count = 234u64 * 18_432_000;
    assert_eq!(word(&mut d, INSIDE, at::TIMER + 0x38), count as u32);
    assert_eq!(word(&mut d, INSIDE, at::TIMER + 0x3c), (count >> 32) as u32);
}

#[test]
fn the_old_one_has_no_timer() {
    let machine = machine(false);
    machine.step(Ns(1_000_000_000)).unwrap();
    assert_eq!(word(&mut machine.door(), INSIDE, at::TIMER + 0x38), 0);
}
