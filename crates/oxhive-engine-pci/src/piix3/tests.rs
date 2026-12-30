// Own
use super::*;
use crate::Bus;
use oxhive_engine_base::{Machine, Made, Memory, Space, trial};

const SEAT: Seat = Seat { bus: Bus::ROOT, devfn: 1 << 3, multifunction: true, link: crate::Link::Pci };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Piix3>>(&(SEAT, ()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Piix3>>(&(SEAT, ()), &[include_str!("states/1.hex")]);
}

#[test]
fn to_which_interrupt_each_pin_goes() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("south", Made::of::<Pci<Piix3>>((SEAT, ())).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    let mut set = |at: u64, value: u8| door.write(Bus::ROOT.config(), 1 << 15 | at, &[value]);
    let high = || slot.holds().0.iter().take(16).enumerate().filter(|(_, h)| **h).map(|(n, _)| n).collect::<Vec<_>>();
    let pin = |device: u16, pin: u16, high| machine.set_line(&slot, device * 4 + pin, high);
    // Pin A of device 3 is PIRQ C.
    pin(3, 0, true);
    assert_eq!(high(), [0; 0]);
    set(0x62, 11);
    assert_eq!(high(), [11]);
    // Pin B of device 2 too, and a slow chip in the same interrupt.
    pin(2, 1, true);
    pin(3, 0, false);
    machine.set_line(&slot, ISA + 11, true);
    pin(2, 1, false);
    assert_eq!(high(), [11]);
    machine.set_line(&slot, ISA + 11, false);
    assert_eq!(high(), [0; 0]);
    pin(1, 0, true);
    set(0x60, 10);
    assert_eq!(high(), [10]);
    set(0x60, 0x8a);
    assert_eq!(high(), [0; 0]);
    let mut b = [0];
    machine.door().write(Space::PORTS, 0xcf9, &[0x0a]);
    machine.door().read(Space::PORTS, 0xcf9, &mut b);
    assert_eq!(b, [2]);
}
