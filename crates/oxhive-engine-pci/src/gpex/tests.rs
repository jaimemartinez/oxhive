// Own
use super::*;
use crate::Bus;
use oxhive_engine_base::trial;

const SEAT: Seat = Seat::new(Bus::ROOT, 0, 0);

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Gpex>>(&(SEAT, ()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Gpex>>(&(SEAT, ()), &[include_str!("states/1.hex")]);
}
