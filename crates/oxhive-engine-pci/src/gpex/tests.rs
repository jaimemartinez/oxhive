// Own
use super::*;
use crate::{Bus, Link, sample};
use std::sync::Arc;

const SEAT: Seat = Seat { bus: Bus::ROOT, devfn: 0, multifunction: false, link: Link::Root, zero: true };

fn setup() -> Setup {
    let piece = |at, len, shows| Piece { at, len, shows };
    Setup { config: Some((0x3000_0000, 0x1000_0000)), memory: vec![piece(0x4000_0000, 0x4000_0000, 0x4000_0000), piece(4 << 30, 4 << 30, 4 << 30)], ports: Some(piece(0x300_0000, 0x1_0000, 0)) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Gpex>>(&(SEAT, setup()));
    trial::laws::<Pci<Gpex>>(&(SEAT, Setup::default()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Gpex>>(&(SEAT, setup()), &[include_str!("states/1.hex")]);
}

fn machine() -> (Arc<Machine>, Arc<Slot>) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Pci<Gpex>>((SEAT, setup())).unwrap()).unwrap();
    (machine, slot)
}
fn read(door: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    door.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}

#[test]
fn what_is_seen_through_it() {
    let (machine, _slot) = machine();
    let seat = Seat { devfn: 3 << 3, ..SEAT };
    machine.add("card", Made::of::<Pci<sample::Sample>>((seat, sample::Setup { messages: 1 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let card = 0x3000_0000 + (3 << 15);
    assert_eq!((read(&mut d, 0x3000_0000), read(&mut d, 0x3000_0008), read(&mut d, card)), (0x0008_1b36, 0x0600_0000, 0x10ff_1af4));
    // Another device, another bus, and what is after the configuration of one that is not express.
    for at in [0x3000_8000, 0x3010_0000, 0x3000_0100, 0x3fff_fffc, 0x4000_0000, 0x7fff_fffc, 4 << 30, (8 << 30) - 4, 0x300_0000, 0x300_fffc] {
        assert_eq!(read(&mut d, at), u32::MAX, "{at:#x}");
    }
    // And out of it, nobody.
    assert_eq!((read(&mut d, 8 << 30), read(&mut d, 0x301_0000)), (0, 0));
    d.write(Space::MEMORY, card + 0x10, &0x4001_0000u32.to_le_bytes());
    d.write(Space::MEMORY, card + 4, &[2]);
    d.write(Space::MEMORY, 0x4001_0000, &77u32.to_le_bytes());
    assert_eq!((read(&mut d, 0x4001_0000), read(&mut d, 0x4001_1000)), (77, u32::MAX));
}

#[test]
fn its_pins_go_round() {
    let (machine, slot) = machine();
    machine.reset_all(Reset::On);
    let high = || slot.holds().0.iter().take(4).enumerate().filter(|(_, h)| **h).map(|(n, _)| n).collect::<Vec<_>>();
    let pin = |device: u16, pin: u16, high| machine.set_line(&slot, device * 4 + pin, high);
    pin(1, 0, true);
    assert_eq!(high(), [1]);
    pin(31, 3, true);
    assert_eq!(high(), [1, 2]);
    // Two in the same input: it is high until the last one goes.
    pin(5, 0, true);
    pin(1, 0, false);
    assert_eq!(high(), [1, 2]);
    pin(5, 0, false);
    pin(31, 3, false);
    assert_eq!(high(), [0; 0]);
}

#[test]
fn pieces_that_go_round_are_refused() {
    let piece = |at, len, shows| Piece { at, len, shows };
    let no = |s: Setup| assert!(Gpex::new(s).is_err());
    no(Setup { config: Some((0, 257 << 20)), ..Setup::default() });
    no(Setup { config: Some((u64::MAX, 1 << 20)), ..Setup::default() });
    no(Setup { memory: vec![piece(0, 0, 0)], ..Setup::default() });
    no(Setup { memory: vec![piece(1 << 63, 1 << 63, 0)], ..Setup::default() });
    no(Setup { memory: vec![piece(0, 16, 0); 4], ..Setup::default() });
    no(Setup { ports: Some(piece(0, 0x1_0000, 1)), ..Setup::default() });
}
