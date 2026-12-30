// Own
use super::*;
use oxhive_engine_base::trial;

fn new() -> (Seat, Setup) {
    (Seat::new(Bus::ROOT, 3, 0), Setup { behind: Bus::new(1).unwrap(), chassis: 1 })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<PciBridge>>(&new());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<PciBridge>>(&new(), &[include_str!("states/1.hex")]);
}
