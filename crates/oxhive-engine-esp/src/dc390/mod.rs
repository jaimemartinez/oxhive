// Own
//! `dc390`: Tekram DC-390, the card of [`crate::am53c974`] with a small memory.
use crate::am53c974::Card;
use oxhive_engine_base::Kind;
use oxhive_engine_pci::Pci;

pub static KIND: Kind = Kind::of::<Pci<Card<true>>>();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::am53c974::knows;
    use oxhive_engine_base::trial;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<Card<true>>>(&(knows::SEAT, knows::setup()));
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<Card<true>>>(&(knows::SEAT, knows::setup()), &[include_str!("states/1.hex")]);
    }
}
