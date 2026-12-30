// Own
use super::*;
use oxhive_engine_base::trial;

fn new() -> (Seat, Setup) {
    (Seat::new(Bus::ROOT, 3, 0), Setup { behind: Bus::new(1).unwrap(), chassis: 1, shpc: true, msi: true, quiet: false, reserve: None })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<PciBridge>>(&new());
    trial::laws::<Pci<PciBridge>>(&(new().0, Setup { shpc: false, ..new().1 }));
}

#[test]
fn states_of_before_are_read() {
    // The first version had no controller.
    trial::old_states::<Pci<PciBridge>>(&(new().0, Setup { shpc: false, ..new().1 }), &[include_str!("states/1.hex"), include_str!("states/2.hex")]);
}
