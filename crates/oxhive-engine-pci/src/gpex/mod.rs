// Spec: docs/engine-specs/microvm.md
// Public: PCI Express Base Specification 5.0, chapter 7.2.2 (the configuration in the memory)
//! The bridge of a machine with PCI Express and no chipset: a function with nothing but its name. Its board shows the configuration in the memory, always in the same place, and there are no ports for it.
use crate::host;
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Kind, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Gpex>>();

state! {
    pub struct GpexState: "gpex-root", version 1 {
        /// It has nothing: always 0.
        nothing: u8,
    }
}

pub struct Gpex(GpexState);

impl Function for Gpex {
    const NAME: &'static str = "gpex-root";
    type Setup = ();
    type State = GpexState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Gpex(GpexState { nothing: 0 }))
    }
    fn about(&self, _: &Seat) -> About {
        About { vendor: 0x1b36, device: 0x0008, class: 0x06_00_00, areas: host::areas(), ..About::default() }
    }
    fn state(&mut self) -> &mut GpexState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        host::places_without_ports(cx.seat().bus, cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.resume(cx);
    }
    // Where there is no function.
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        u64::MAX
    }
}
