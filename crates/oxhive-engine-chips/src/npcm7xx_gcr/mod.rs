// Spec: docs/engine-specs/arm-npcm.md
//! The global registers of an NPCM7xx: who it is, how it was joined to its board, and what its first programs leave there for each other.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Global>();

const REGISTERS: usize = 0x148 / 4;

const IDENTITY: usize = 0;
const STRAPS: usize = 0x04 / 4;
const READS_ZERO: usize = 0x40 / 4;
const REASON: usize = 0x6c / 4;
const ONLY_SETS: usize = 0x70 / 4;
const DISABLED: usize = 0x7c / 4;
const MEMORY: usize = 0x9c / 4;
const CLEARS: usize = 0xd4 / 4;

/// What there is after a reset, where it is not 0.
const NEW: [(usize, u32); 13] = [
    (0x00, 0x04a9_2750),
    (0x14, 0x0000_ffff),
    (0x38, 3),
    (0x3c, 0x0000_035e),
    (0x50, 0x4e),
    // The memory is ready.
    (0x60, 0x0008_0000),
    (0x6c, 0x8000_0000),
    (0x78, 0xc0),
    (0x98, 0x5a00_f3cf),
    (0x9c, 0x1002),
    // Where the second processor waits.
    (0x13c, 8),
    (0x140, 0x0347_30e4),
    (0x144, 0x0347_30e4),
];

state! {
    pub struct GlobalState: "npcm7xx-gcr", version 1 {
        registers: [u32; 82],
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// How the pins that are read at the start are joined.
    pub straps: u32,
    /// The devices that this chip has not.
    pub disabled: u32,
    /// How much memory the board has, in bytes: a power of two from 128 MiB to 2 GiB.
    pub memory: u64,
}
pub struct Global {
    setup: Setup,
    s: GlobalState,
}

impl Global {
    fn fresh(setup: &Setup) -> GlobalState {
        let mut registers = [0; REGISTERS];
        NEW.iter().for_each(|(at, value)| registers[at / 4] = *value);
        registers[STRAPS] = setup.straps;
        registers[DISABLED] = setup.disabled;
        registers[MEMORY] |= (setup.memory >> 27).trailing_zeros() << 8;
        GlobalState { registers }
    }
}

impl Device for Global {
    const NAME: &'static str = "npcm7xx-gcr";
    type Setup = Setup;
    type State = GlobalState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "power-on-straps", kind: "number", about: "how the pins that are read at the start are joined" },
        Opt { name: "disabled-modules", kind: "number", about: "the devices that this chip has not" },
        Opt { name: "dram-size", kind: "number", about: "how much memory the board has, in bytes" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup {
            straps: options.fitting("power-on-straps")?.unwrap_or(0),
            disabled: options.fitting("disabled-modules")?.unwrap_or(0),
            memory: options.number("dram-size")?.unwrap_or(512 << 20),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.memory > 2 << 30 {
            return Err(Refused::new("npcm7xx-gcr: NPCM7xx cannot address more than 2048 MiB of DRAM"));
        }
        if setup.memory < 128 << 20 || !setup.memory.is_power_of_two() {
            return Err(Refused::new(format!("npcm7xx-gcr: unsupported DRAM size {}\nDRAM size must be a power of two between 128 MiB and 2 GiB, inclusive.", setup.memory)));
        }
        Ok(Global { s: Global::fresh(&setup), setup })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("npcm-gcr", REGISTERS as u64 * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut GlobalState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s = Global::fresh(&self.setup);
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.s.registers.get(place.at as usize / 4).copied().unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, _cx: &mut Cx) {
        let (n, value) = (place.at as usize / 4, value as u32);
        let Some(r) = self.s.registers.get_mut(n) else { return };
        match n {
            IDENTITY | STRAPS | READS_ZERO => {}
            REASON | CLEARS => *r &= !value,
            ONLY_SETS | DISABLED => *r |= value,
            _ => *r = value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GSJ: Setup = Setup { straps: 0x1ff9, disabled: 0x0030_0395, memory: 512 << 20 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Global>(&GSJ);
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Global>(&GSJ, &[include_str!("states/1.hex")]);
    }

    fn get(door: &mut Door, at: u64) -> u32 {
        let mut b = [0xee; 4];
        door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }

    #[test]
    fn it_says_who_it_is_and_what_can_be_changed_changes() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("gcr", Made::of::<Global>(GSJ).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        assert_eq!([0, 4, 0x7c, 0x9c, 0x144, 0x148].map(|at| get(&mut door, at)), [0x04a9_2750, 0x1ff9, 0x0030_0395, 0x1202, 0x0347_30e4, 0]);
        // What is written, and what is left.
        let all = [(0, 1, 0x04a9_2750), (4, 1, 0x1ff9), (0x40, 1, 0), (0x6c, 0x8000_0001, 0), (0x70, 5, 5), (0x70, 2, 7), (0x7c, 0x40, 0x0030_03d5), (0xd4, 9, 0), (0x13c, 0x1234, 0x1234), (0x9c, 7, 7)];
        for (at, value, left) in all {
            door.write(Space::MEMORY, at, &u32::to_le_bytes(value));
            assert_eq!(get(&mut door, at), left, "{at:#x}");
        }
        machine.reset_all(Reset::Machine);
        assert_eq!(get(&mut door, 0x13c), 8);
    }

    #[test]
    fn a_memory_that_it_cannot_say_is_refused() {
        for (mib, n) in [(128, 0), (256, 1), (1024, 3), (2048, 4)] {
            assert_eq!(Global::new(Setup { memory: mib << 20, ..GSJ }).unwrap().s.registers[MEMORY], 0x1002 + (n << 8));
        }
        for mib in [0, 64, 192, 4096] {
            assert!(Global::new(Setup { memory: mib << 20, ..GSJ }).is_err());
        }
    }
}
