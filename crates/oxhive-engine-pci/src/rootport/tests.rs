// Own
use super::*;
use crate::Link;
use oxhive_engine_base::trial;

fn new() -> (Seat, Setup) {
    (Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 1, 0) }, Setup { behind: Bus::new(1).unwrap(), port: 2, slot: 5, ..Setup::default() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<RootPort>>(&new());
    let (seat, setup) = new();
    trial::laws::<Pci<RootPort>>(&(seat, Setup { plugs: false, power: false, ..setup }));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<RootPort>>(&new(), &[include_str!("states/1.hex")]);
}

#[test]
fn how_its_slot_is() {
    for (control, status, how) in [(0x07c0, 0, Slot::Off), (0x03c0, PRESENT, Slot::On), (0x02c0, PRESENT, Slot::Busy), (0x03c0, PRESENT | LOCKED, Slot::Locked)] {
        assert_eq!(slot(control | u32::from(status) << 16), how);
    }
}
