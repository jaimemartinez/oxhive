// Own
use super::*;
use crate::pcibridge::Setup;
use crate::{Bus, Link, Seat};
use oxhive_engine_base::trial;

fn new() -> (Seat, Setup) {
    (Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 3, 0) }, Setup { behind: Bus::new(1).unwrap(), chassis: 0, shpc: true, msi: true, quiet: false, reserve: None })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<PciBridge<FROM_EXPRESS>>>(&new());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<PciBridge<FROM_EXPRESS>>>(&new(), &[include_str!("states/2.hex")]);
}
