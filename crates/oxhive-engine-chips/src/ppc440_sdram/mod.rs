// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual", "DDR SDRAM Controller"
//! The memory controller of the 460EX, with DDR2: one bank of memory from 0 on, that the guest can open and close, and that says how big it is.
//!
//! Its registers are of device control, four bytes for each one: an index with its value, and from 0x40 on those of the banks. The memory is in [`Setup::space`].
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc440Sdram>();

/// The least and the most that it can have. All are powers of two.
pub const LEAST: u64 = 64 << 20;
pub const MOST: u64 = 2 << 30;

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub memory: u64,
    /// Where the memory is, from 0.
    pub space: Space,
}

state! {
    pub struct Ppc440SdramState: "ppc4xx-sdram-ddr2", version 1 {
        index: u32,
        config: u32,
        open: bool,
    }
}

pub struct Ppc440Sdram {
    setup: Setup,
    s: Ppc440SdramState,
}

/// Its areas.
pub const INDEX: u16 = 0;
pub const BANKS: u16 = 1;

const CONFIG: u32 = 0x21;
const OPEN: u32 = 1 << 27;
const THERE: u32 = 1;
const NEW: Ppc440SdramState = Ppc440SdramState { index: 0, config: 0, open: true };

/// What says where the bank is and how big: it begins at 0.
fn bank(memory: u64) -> u32 {
    ((0x400 - (memory >> 23) as u32) & 0x3ff) << 6 | THERE
}

impl Ppc440Sdram {
    fn show(&self, cx: &mut Cx) {
        let seen = Window { space: Space::MEMORY, at: 0, len: self.setup.memory, rank: -1, shows: (self.setup.space, 0), read_only: false, written: None };
        cx.window(0, self.s.open.then_some(seen));
    }
}

impl Device for Ppc440Sdram {
    const NAME: &'static str = "ppc4xx-sdram-ddr2";
    type Setup = Setup;
    type State = Ppc440SdramState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "memory", kind: "number", about: "how much memory there is, in bytes" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { memory: options.number("memory")?.unwrap_or(512 << 20), space: Space(8) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !setup.memory.is_power_of_two() || !(LEAST..=MOST).contains(&setup.memory) {
            return Err(Refused::new("the memory is one bank of 64, 128, 256, 512, 1024 or 2048 MiB"));
        }
        Ok(Ppc440Sdram { setup, s: NEW })
    }
    fn shape(&self) -> Shape {
        let area = |name, len| Area::new(name, len).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big);
        Shape { areas: vec![area("sdram", 8), area("banks", 0x11 * 4)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Ppc440SdramState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.show(cx);
    }
    /// The memory stays as it is: nobody would open it again.
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        self.s = Ppc440SdramState { open: self.s.open || why == Reset::On, ..NEW };
        self.show(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (INDEX, 0) => self.s.index.into(),
            (INDEX, _) => match self.s.index {
                0x14 | 0x1f => 0x8000_0000,
                CONFIG => self.s.config.into(),
                0x40 => 0x8001,
                0x7a => 0x0200_0000,
                0xe1 => 0x2000_0000,
                _ => 0,
            },
            (_, 0) => bank(self.setup.memory).into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        match (place.area, place.at) {
            (INDEX, 0) => self.s.index = value,
            (INDEX, _) if self.s.index == CONFIG => {
                if (self.s.config ^ value) & OPEN != 0 {
                    self.s.open = value & OPEN != 0;
                }
                self.s.config = value & OPEN;
                self.show(cx);
            }
            _ => {}
        }
    }
}
