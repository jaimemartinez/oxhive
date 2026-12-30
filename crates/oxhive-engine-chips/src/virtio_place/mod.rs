// Spec: docs/engine-specs/riscv-virt.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, 4.2.2, "MMIO Device Register Layout"
//! A place for a device of VirtIO in memory where nobody is: it says so with an identifier of 0, and a driver goes on. A device that is put there is over it.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Nobody>();

state! {
    /// It has nothing.
    pub struct PlaceState: "virtio-mmio", version 1 {
        none: u8,
    }
}

/// The old interface, if nothing else is said.
#[derive(Clone, Copy, Debug)]
pub struct PlaceSetup {
    pub legacy: bool,
}

pub const LEN: u64 = 0x200;
/// `virt`, and `QEMU`, with the lowest byte first.
const MAGIC: u64 = 0x7472_6976;
const VENDOR: u64 = 0x554d_4551;

pub struct Nobody {
    legacy: bool,
    s: PlaceState,
}

impl Device for Nobody {
    const NAME: &'static str = "virtio-mmio";
    type Setup = PlaceSetup;
    type State = PlaceState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "force-legacy", kind: "yes", about: "the old interface, version 1" }];
    fn setup(options: &Options) -> Result<PlaceSetup, Refused> {
        Ok(PlaceSetup { legacy: options.yes("force-legacy")?.unwrap_or(true) })
    }
    fn new(setup: PlaceSetup) -> Result<Self, Refused> {
        Ok(Nobody { legacy: setup.legacy, s: PlaceState { none: 0 } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("virtio-mmio", LEN).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight)], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut PlaceState {
        &mut self.s
    }
    fn check(&self, s: &PlaceState) -> Result<(), Refused> {
        if s.none == 0 { Ok(()) } else { Err(Refused::new("there is nobody to have a state")) }
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match place.at {
            0x00 => MAGIC,
            0x04 => if self.legacy { 1 } else { 2 },
            0x0c => VENDOR,
            _ => 0,
        }
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        for legacy in [false, true] {
            trial::laws::<Nobody>(&PlaceSetup { legacy });
        }
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Nobody>(&PlaceSetup { legacy: true }, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn nobody_is_there() {
        for (legacy, version) in [(true, 1), (false, 2)] {
            let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
            let slot = machine.add("place", Made::of::<Nobody>(PlaceSetup { legacy }).unwrap()).unwrap();
            machine.place(&slot, 0, Some((Space::MEMORY, 0x1000)));
            machine.reset_all(Reset::On);
            let mut door = machine.door();
            // Not even when a driver says that it is there.
            door.write(Space::MEMORY, 0x1070, &[1, 0, 0, 0]);
            let said = [0, 4, 8, 12, 0x70, 0x100, 0x1fc].map(|at| {
                let mut b = [0; 4];
                door.read(Space::MEMORY, 0x1000 + at, &mut b);
                u32::from_le_bytes(b)
            });
            assert_eq!(said, [0x7472_6976, version, 0, 0x554d_4551, 0, 0, 0]);
        }
    }
}
