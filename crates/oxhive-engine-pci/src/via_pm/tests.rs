// Own
use super::*;
use crate::{Bus, Link};
use std::sync::Arc;

const PLACE: u64 = 7 << 15 | 4 << 12;
fn setup() -> super::Setup {
    super::Setup { of_8231: true, memories: vec![(7, [0x5a; 256])] }
}
const fn seat() -> Seat {
    Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 7, 4) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<ViaPm>>(&(seat(), setup()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<ViaPm>>(&(seat(), setup()), &[include_str!("states/1.hex")]);
}

fn machine() -> Arc<Machine> {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0x11, nobody: 0 });
    machine.add("pm", Made::of::<Pci<ViaPm>>((seat(), setup())).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    machine
}
fn read(d: &mut Door, space: Space, at: u64) -> u16 {
    let mut b = [0; 2];
    d.read(space, at, &mut b);
    u16::from_le_bytes(b)
}

#[test]
fn its_ports_are_where_the_guest_says() {
    let machine = machine();
    let mut d = machine.door();
    let config = |at: u64| PLACE | at;
    // Closed, at 0.
    assert_eq!((read(&mut d, Bus::ROOT.config(), config(0x48)), read(&mut d, Bus::ROOT.config(), config(0x90))), (1, 1));
    d.write(Bus::ROOT.config(), config(0x48), &0x0f7fu16.to_le_bytes());
    assert_eq!((read(&mut d, Bus::ROOT.config(), config(0x48)), read(&mut d, Space::PORTS, 0xf00)), (0x0f01, 0x1111));
    d.write(Bus::ROOT.config(), config(0x41), &[0x80]);
    assert_eq!((read(&mut d, Space::PORTS, 0xf00), read(&mut d, Space::PORTS, 0xf20), read(&mut d, Space::PORTS, 0xf80)), (0, 0, 0x1111));
    d.write(Space::PORTS, 0xf02, &0x0100u16.to_le_bytes());
    assert_eq!(read(&mut d, Space::PORTS, 0xf02), 0x100);
    // It moves at once, with what it had.
    d.write(Bus::ROOT.config(), config(0x48), &0x0e81u16.to_le_bytes());
    assert_eq!((read(&mut d, Space::PORTS, 0xe82), read(&mut d, Space::PORTS, 0xf02)), (0x100, 0x1111));
    d.write(Bus::ROOT.config(), config(0x41), &[0]);
    assert_eq!(read(&mut d, Space::PORTS, 0xe82), 0x1111);
}

#[test]
fn the_smbus_has_its_own_ports() {
    let machine = machine();
    let mut d = machine.door();
    d.write(Bus::ROOT.config(), PLACE | 0x90, &0x0d00u16.to_le_bytes());
    assert_eq!(read(&mut d, Space::PORTS, 0xd00), 0x1111);
    d.write(Bus::ROOT.config(), PLACE | 0xd2, &[0xf1]);
    let mut b = [0];
    d.read(Bus::ROOT.config(), PLACE | 0xd2, &mut b);
    assert_eq!((b, read(&mut d, Space::PORTS, 0xd00) == 0x1111), ([1], false));
    machine.reset_all(Reset::Machine);
    assert_eq!(read(&mut d, Space::PORTS, 0xd00), 0x1111);
}

#[test]
fn what_is_only_kept() {
    let machine = machine();
    let mut d = machine.door();
    d.write(Space::PORTS, 0xb2, &[0xf1, 0x12]);
    assert_eq!(read(&mut d, Space::PORTS, 0xb2), 0x12f1);
}

#[test]
fn only_the_memories_that_there_are_answer() {
    let machine = machine();
    let mut d = machine.door();
    d.write(Bus::ROOT.config(), PLACE | 0x90, &0x0d00u16.to_le_bytes());
    d.write(Bus::ROOT.config(), PLACE | 0xd2, &[1]);
    for (who, state, value) in [(0x57u8, 2, 0x5a), (0x50, 4, 0x33)] {
        let mut b = [0];
        for (at, byte) in [(0, 0xff), (5, 0x33), (4, who << 1 | 1), (3, 8), (2, 0x48)] {
            d.write(Space::PORTS, 0xd00 + at, &[byte]);
        }
        // Busy once, and then how it went.
        d.read(Space::PORTS, 0xd00, &mut b);
        assert_eq!(b[0] & 1, 1);
        d.read(Space::PORTS, 0xd00, &mut b);
        assert_eq!(b[0] & 6, state, "{who:#x}");
        d.read(Space::PORTS, 0xd05, &mut b);
        assert_eq!(b[0], value);
        // It still says who was spoken to.
        d.read(Space::PORTS, 0xd04, &mut b);
        assert_eq!(b[0], who << 1 | 1);
    }
}
