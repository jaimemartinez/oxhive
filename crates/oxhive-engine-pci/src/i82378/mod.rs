// Public: Intel, 82378ZB System I/O data sheet
// Spec: docs/engine-specs/alpha.md
//! 82378, the bridge of a PReP machine to its slow chips. The chips are in the board: here is only what is seen in the bus.
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pci<I82378>>();

state! {
    pub struct I82378State: "i82378", version 1 {}
}

pub struct I82378(I82378State);

impl Function for I82378 {
    const NAME: &'static str = "i82378";
    type Setup = ();
    type State = I82378State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(I82378(I82378State {}))
    }
    fn about(&self, _: &Seat) -> About {
        About { vendor: 0x8086, device: 0x0484, revision: 3, class: 0x06_01_00, pin: Some(0), begin: vec![(0x07, vec![2])], ..About::default() }
    }
    fn state(&mut self) -> &mut I82378State {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
}

#[cfg(test)]
mod tests;
