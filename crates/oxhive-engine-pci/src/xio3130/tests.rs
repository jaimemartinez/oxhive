// Own
use super::*;
use crate::rootport::Setup;
use crate::{Bus, Link, Seat};
use oxhive_engine_base::trial;

fn new() -> (Seat, Setup) {
    (Seat { link: Link::Switch, ..Seat::new(Bus::ROOT, 0, 0) }, Setup { behind: Bus::new(1).unwrap(), acs: false, speed: 1, width: 1, ..Setup::default() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<RootPort<DOWN>>>(&new());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<RootPort<DOWN>>>(&new(), &[include_str!("states/1.hex")]);
}
