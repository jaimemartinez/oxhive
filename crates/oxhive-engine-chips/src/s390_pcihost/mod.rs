// Spec: docs/engine-specs/s390x-pci.md
//! The bridge of PCI of s390x. Its guest reaches the cards by instructions and by messages, and never by a pin: the pins end here, and nobody hears them.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Host>();

state! {
    /// It keeps nothing yet: what a guest sees of each card (`zpci`) is not done.
    pub struct HostState: "s390-pcihost", version 1 {
        nothing: bool,
    }
}

pub struct Host(HostState);

impl Device for Host {
    const NAME: &'static str = "s390-pcihost";
    type Setup = ();
    type State = HostState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Host(HostState { nothing: false }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "pins", first: 0, count: 128 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut HostState {
        &mut self.0
    }
    /// It has no area.
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.0.nothing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Host>(&());
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Host>(&(), &[include_str!("states/1.hex")]);
    }
}
