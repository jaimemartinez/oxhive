// Own
use super::*;
use oxhive_engine_pci::{Bus, Link};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Ne2kPci>>(&(Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) }, [2, 0, 0, 0, 0, 1]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Ne2kPci>>(&(Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) }, [2, 0, 0, 0, 0, 1]), &[include_str!("states/1.hex")]);
}
