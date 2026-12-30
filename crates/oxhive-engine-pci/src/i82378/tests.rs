// Own
use super::*;
use crate::{Bus, Link};

const SEAT: Seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 11, 0) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<I82378>>(&(SEAT, ()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<I82378>>(&(SEAT, ()), &[include_str!("states/1.hex")]);
}
