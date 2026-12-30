// Spec: docs/engine-specs/mac.md
//! The registers of UniNorth, the chip that joins the processor, the memory and the buses of the newer Macs. Only one of them says something: which version it is.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<UniNorth>();

state! {
    pub struct UniNorthState: "uni-north", version 1 {}
}

/// What the original answers.
const VERSION: u64 = 7;

pub struct UniNorth(UniNorthState);

impl Device for UniNorth {
    const NAME: &'static str = "uni-north";
    type Setup = ();
    type State = UniNorthState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(UniNorth(UniNorthState {}))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("unin", 0x1000).order(Order::Big)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut UniNorthState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.at == 0 { VERSION } else { 0 }
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<UniNorth>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<UniNorth>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_says_its_version_and_nothing_else() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("unin", Made::of::<UniNorth>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0xf800_0000)));
        let mut d = machine.door();
        let mut b = [0xff; 8];
        d.write(Space::MEMORY, 0xf800_0000, &[0x55; 4]);
        d.read(Space::MEMORY, 0xf800_0000, &mut b);
        assert_eq!(b, [0, 0, 0, 7, 0, 0, 0, 0]);
    }
}
