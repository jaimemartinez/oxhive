// Own
//! The VGA with which a PC of PCI begins: `-vga std`, or `-device VGA`.
use crate::card::PciVga;
use oxhive_engine_base::Kind;
use oxhive_engine_pci::Pci;

pub static KIND: Kind = Kind::of::<Pci<PciVga<true>>>();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::tests::how;
    use oxhive_engine_base::trial;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<PciVga<true>>>(&how::<true>());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<PciVga<true>>>(&how::<true>(), &[include_str!("states/1.hex")]);
    }
}
