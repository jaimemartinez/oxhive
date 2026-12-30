// Spec: docs/engine-specs/mac.md
//! The chip that joins the devices of a Mac with PowerPC: a function of PCI with one area, in which all of them are. The board puts them in [`INSIDE`], and the area shows that; what is here is only the timer of the new ones.
use crate::{About, Bar, Cx, Function, Pci, Seat, Wide};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Macio>>();

/// Where the devices are, at their places of the area. These machines have none of the flashes that others keep there.
pub const INSIDE: Space = Space(7);
pub const LEN: u64 = 0x8_0000;
/// Where each one is.
pub mod at {
    pub const HEATHROW: u64 = 0;
    pub const PINS: u64 = 0x50;
    pub const DMA: u64 = 0x8000;
    pub const SERIAL_BEFORE: u64 = 0x1_2000;
    pub const SERIAL: u64 = 0x1_3000;
    pub const TIMER: u64 = 0x1_5000;
    /// Cuda, or the PMU.
    pub const VIA: u64 = 0x1_6000;
    pub const DISKS: [u64; 2] = [0x2_0000, 0x2_1000];
    pub const OPENPIC: u64 = 0x4_0000;
    pub const NVRAM: u64 = 0x6_0000;
}

state! {
    /// All that it has is of PCI, as in the original.
    pub struct MacioState: "macio", version 1 {}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    /// That of the machines with UniNorth, and not that of the ones with Grackle.
    pub new: bool,
}

const TIMER: u16 = 0;
const SHOWN: u16 = 0;
/// How fast the timer counts, from the beginning of the machine.
const HZ: u128 = 18_432_000;

pub struct Macio {
    setup: Setup,
    s: MacioState,
}

impl Function for Macio {
    const NAME: &'static str = "macio";
    type Setup = Setup;
    type State = MacioState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { new: false })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Macio { setup, s: MacioState {} })
    }
    fn about(&self, _: &Seat) -> About {
        let areas = if self.setup.new { vec![Area::new("timer", 0x1000)] } else { vec![] };
        About {
            vendor: 0x106b,
            device: if self.setup.new { 0x22 } else { 0x10 },
            class: 0xff_00_00,
            // Its interrupts go straight to the controller that is inside.
            // What is in it is a window.
            bars: vec![Bar { number: 0, wide: Wide::Memory, size: LEN, parts: vec![] }],
            areas,
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut MacioState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        if self.setup.new {
            cx.place(TIMER, Some((INSIDE, at::TIMER)));
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.resume(cx);
    }
    fn placed(&mut self, cx: &mut Cx) {
        let window = cx.bar(0).map(|(space, at)| Window { space, at, len: LEN, rank: 0, shows: (INSIDE, 0), read_only: false, written: None });
        cx.window(SHOWN, window);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        // 128 bits hold any time by this speed.
        let count = (u128::from(cx.now().0) * HZ / 1_000_000_000) as u64;
        match place.at {
            0x38 => count & 0xffff_ffff,
            0x3c => count >> 32,
            _ => 0,
        }
    }
}
