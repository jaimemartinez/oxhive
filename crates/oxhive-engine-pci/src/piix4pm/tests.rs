// Own
use super::*;
use crate::{Bus, Link};
use oxhive_engine_base::{Machine, Made, Memory, trial};

const NEW: Setup = Setup { smbus: 0xb100, smm: true, to_disk: 2, decodes: 1 };
const SEAT: Seat = Seat { bus: Bus::ROOT, devfn: 0x0b, multifunction: false, link: Link::Pci };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Piix4Pm>>(&(SEAT, NEW));
    trial::laws::<Pci<Piix4Pm>>(&(SEAT, Setup { smm: false, ..NEW }));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Piix4Pm>>(&(SEAT, NEW), &[include_str!("states/1.hex")]);
}

#[test]
fn its_registers() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("pm", Made::of::<Pci<Piix4Pm>>((SEAT, NEW)).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut d = machine.door();
    let mut b = [0; 2];
    d.read(Space::PORTS, 0x604, &mut b);
    assert_eq!(b, [0xff; 2]);
    d.write(Bus::ROOT.config(), 0x0b << 12 | 0x40, &[0, 6]);
    d.write(Bus::ROOT.config(), 0x0b << 12 | 0x80, &[1]);
    d.write(Space::PORTS, 0xb2, &[0xf1]);
    d.read(Space::PORTS, 0x604, &mut b);
    assert_eq!(b, [1, 0]);
    // The button, and then something plugged.
    let sci = || slot.holds().0.first() == Some(&true);
    d.write(Space::PORTS, 0x602, &[0, 1]);
    machine.set_line(&slot, BUTTON, true);
    assert!(sci());
    d.write(Space::PORTS, 0x600, &[0, 1]);
    assert!(!sci());
    machine.set_line(&slot, 1, true);
    d.write(Space::PORTS, 0xafe2, &[2]);
    assert!(sci());
    d.write(Space::PORTS, 0xafe0, &[2]);
    assert!(!sci());
    // The SMBus is where the board said.
    d.write(Space::PORTS, 0xb103, &[0x44]);
    d.read(Space::PORTS, 0xb103, &mut b[..1]);
    assert_eq!(b[0], 0x44);
}
