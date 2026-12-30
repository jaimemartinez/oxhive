// Spec: docs/engine-specs/via-southbridge.md
//! The modem of the south bridges of VIA, of which there is only the configuration.
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pci<ViaModem>>();

state! {
    pub struct ViaModemState: "via-mc97", version 1 {}
}

pub struct ViaModem(ViaModemState);

impl Function for ViaModem {
    const NAME: &'static str = "via-mc97";
    type Setup = ();
    type State = ViaModemState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(ViaModem(ViaModemState {}))
    }
    fn about(&self, _: &Seat) -> About {
        About { vendor: 0x1106, device: 0x3068, revision: 0x30, class: 0x07_80_00, pin: Some(2), begin: vec![(4, vec![0x30, 0, 0, 2])], ..About::default() }
    }
    fn state(&mut self) -> &mut ViaModemState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bus;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<ViaModem>>(&(Seat::new(Bus::ROOT, 7, 6), ()));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<ViaModem>>(&(Seat::new(Bus::ROOT, 7, 6), ()), &[include_str!("states/1.hex")]);
    }
}
