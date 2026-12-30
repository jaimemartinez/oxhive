// Own
//! One more VGA besides that with which the PC begins: it has nothing in the ports nor under 1 MiB, and only a program that knows it finds it.
use crate::card::PciVga;
use oxhive_engine_base::Kind;
use oxhive_engine_pci::Pci;

pub static KIND: Kind = Kind::of::<Pci<PciVga<false>>>();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::tests::how;
    use oxhive_engine_base::trial;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<PciVga<false>>>(&how::<false>());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<PciVga<false>>>(&how::<false>(), &[include_str!("states/1.hex")]);
    }
}
