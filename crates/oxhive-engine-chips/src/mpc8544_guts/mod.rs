// Spec: docs/engine-specs/e500.md
// Public: NXP, "MPC8544E PowerQUICC III Integrated Processor Reference Manual", chapter "Global Utilities"
//! What a PowerQUICC says of itself, and the register that starts it again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Guts>();

state! {
    pub struct GutsState: "mpc8544-guts", version 1 {}
}

/// The versions of its processor and of the whole chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    pub processor: u32,
    pub chip: u32,
}

/// How the pins were when it started.
const PINS: u32 = 0x0606_180c;

pub struct Guts(Setup, GutsState);

impl Device for Guts {
    const NAME: &'static str = "mpc8544-guts";
    type Setup = Setup;
    type State = GutsState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "processor", kind: "number", about: "the version of its processor" }, Opt { name: "chip", kind: "number", about: "the version of the chip" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        Ok(Setup { processor: o.fitting("processor")?.unwrap_or(0), chip: o.fitting("chip")?.unwrap_or(0) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Guts(setup, GutsState {}))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("mpc8544.guts", 0x1000).works(Size::Four, Size::Four).order(Order::Big)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut GutsState {
        &mut self.1
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match place.at {
            0 => PINS,
            0xa0 => self.0.processor,
            0xa4 => self.0.chip,
            _ => 0,
        }
        .into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.at == 0xb0 && value & 2 != 0 {
            cx.tell(Tell::Restart);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const SETUP: Setup = Setup { processor: 0x8021_0030, chip: 7 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Guts>(&SETUP);
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Guts>(&SETUP, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_says_what_it_is_and_starts_again() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("guts", Made::of::<Guts>(SETUP).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = said.clone();
        machine.listen(Box::new(move |_, t| to.lock().unwrap().push(format!("{t:?}"))));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let all = [0, 0xa0, 0xa4, 0xb0].map(|at| {
            let mut b = [0; 4];
            door.read(Space::MEMORY, at, &mut b);
            u32::from_be_bytes(b)
        });
        assert_eq!(all, [PINS, 0x8021_0030, 7, 0]);
        door.write(Space::MEMORY, 0xb0, &1u32.to_be_bytes());
        assert!(said.lock().unwrap().is_empty());
        door.write(Space::MEMORY, 0xb0, &2u32.to_be_bytes());
        assert_eq!(*said.lock().unwrap(), ["Restart"]);
    }
}
