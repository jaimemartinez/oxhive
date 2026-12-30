// Spec: docs/engine-specs/arm-npcm.md
//! The controller of the memory of an NPCM7xx, as far as its first program looks at it: the memory is ready already.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Controller>();

/// What the guest reads to know that nothing has to be done.
const READY: u64 = 0x100;

state! {
    /// It remembers nothing.
    pub struct ControllerState: "npcm7xx-mc", version 1 {}
}
pub struct Controller(ControllerState);

impl Device for Controller {
    const NAME: &'static str = "npcm7xx-mc";
    type Setup = ();
    type State = ControllerState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Controller(ControllerState {}))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("regs", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut ControllerState {
        &mut self.0
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {}
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        if place.at == 0 { READY } else { 0 }
    }
    fn write(&mut self, _place: Place, _size: Size, _value: u64, _cx: &mut Cx) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Controller>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Controller>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn the_memory_is_ready() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("mc", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        door.write(Space::MEMORY, 0, &[0; 4]);
        for (at, is) in [(0, 0x100), (4, 0), (0xffc, 0)] {
            let mut b = [0xee; 4];
            door.read(Space::MEMORY, at, &mut b);
            assert_eq!(u32::from_le_bytes(b), is);
        }
    }
}
