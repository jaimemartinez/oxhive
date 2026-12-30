// Spec: docs/engine-specs/arm-mpcore.md
// Public: ARM DDI 0407, Cortex-A9 MPCore Technical Reference Manual, chapter 2
//! What keeps the caches of the processors of a Cortex-A9 the same. There are no caches: it says how many processors there are, and keeps two words.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Scu>();

state! {
    pub struct ScuState: "a9-scu", version 1 {
        on: bool,
        /// Whether each processor sleeps, as they say themselves.
        power: u32,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub cpus: u8,
}
pub struct Scu {
    setup: Setup,
    s: ScuState,
}

impl Device for Scu {
    const NAME: &'static str = "a9-scu";
    type Setup = Setup;
    type State = ScuState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-cpu", kind: "number", about: "how many processors there are, from 1 to 4" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { cpus: options.fitting("num-cpu")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !(1..=4).contains(&setup.cpus) {
            return Err(Refused::new(format!("Illegal CPU count: {}", setup.cpus)));
        }
        Ok(Scu { setup, s: ScuState { on: false, power: 0 } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("a9-scu", 0x100)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut ScuState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s = ScuState { on: false, power: 0 };
    }
    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        let word = match place.at & !3 {
            0 => self.s.on.into(),
            4 => u64::from(self.setup.cpus - 1) | ((1 << self.setup.cpus) - 1) << 4,
            8 => self.s.power.into(),
            _ => 0,
        };
        word >> (8 * (place.at & 3)) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, _cx: &mut Cx) {
        match place.at {
            0 => self.s.on = value & 1 != 0,
            // Each processor writes its own byte.
            8..0xc => {
                let shift = 8 * (place.at & 3);
                self.s.power = (u64::from(self.s.power) & !(size.mask() << shift) | (value & size.mask()) << shift) as u32;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Scu>(&Setup { cpus: 1 });
        trial::laws::<Scu>(&Setup { cpus: 4 });
        assert!([0, 5].iter().all(|cpus| Scu::new(Setup { cpus: *cpus }).is_err()));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Scu>(&Setup { cpus: 1 }, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_says_how_many_processors_there_are() {
        for (cpus, says) in [(1, 0x10_u32), (2, 0x31), (4, 0xf3)] {
            let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
            let slot = machine.add("scu", Made::of::<Scu>(Setup { cpus }).unwrap()).unwrap();
            machine.place(&slot, 0, Some((Space::MEMORY, 0)));
            machine.reset_all(Reset::On);
            let mut door = machine.door();
            for (at, writes, reads) in [(0, u32::MAX, 1), (4, u32::MAX, says), (8, 0x0302_0100, 0x0302_0100), (0x40, 1, 0)] {
                door.write(Space::MEMORY, at, &writes.to_le_bytes());
                let mut b = [0xee; 4];
                door.read(Space::MEMORY, at, &mut b);
                assert_eq!(u32::from_le_bytes(b), reads, "{at:#x}");
            }
            door.write(Space::MEMORY, 9, &[3]);
            let mut b = [0xee; 4];
            door.read(Space::MEMORY, 8, &mut b);
            assert_eq!(b, [0, 3, 2, 3]);
        }
    }
}
