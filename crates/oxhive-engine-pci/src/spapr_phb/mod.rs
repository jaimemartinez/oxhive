// Spec: docs/engine-specs/ppc64-first.md
// Public: Linux on Power Architecture Reference, "PCI Host Bridges"
//! The bridge of a `pseries` machine as its guest sees it: windows of memory and of ports, and four interrupts. It is in no place of its own bus, and its configuration is read by calls to the hypervisor, never in memory.
//!
//! The pins of its devices go round, as in [`crate::gpex`].
use crate::Bus;
use crate::gpex::Piece;
use crate::host::raised;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprPhb>();

state! {
    pub struct SpaprPhbState: "spapr_pci", version 1 {
        pins: [u32; 4],
    }
}

/// The greatest index: the windows of the next one would go over those of 64 bits of the first.
pub const MOST: u32 = 30;
/// Its inputs to the interrupt controller.
pub const LINES: u16 = 4;

const PORTS: u64 = 0x1_0000;
const MEMORY: u64 = 0x8000_0000;
const MEMORY_64: u64 = 1 << 40;
const WINDOWS: u64 = 0x2000_0000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    pub bus: Bus,
    pub index: u32,
}
impl Setup {
    /// Its number, by which the guest speaks of it.
    pub fn unit(&self) -> u64 {
        0x800_0000_2000_0000 + u64::from(self.index)
    }
    /// Its ports, its memory of 32 bits and that of 64.
    pub fn pieces(&self) -> [Piece; 3] {
        let n = u64::from(self.index);
        let high = WINDOWS + (n + 1) * MEMORY_64;
        [Piece { at: WINDOWS + n * PORTS, len: PORTS, shows: 0 }, Piece { at: WINDOWS + (n + 1) * MEMORY, len: MEMORY, shows: MEMORY }, Piece { at: high, len: MEMORY_64, shows: high }]
    }
}

pub struct SpaprPhb {
    setup: Setup,
    s: SpaprPhbState,
}

impl SpaprPhb {
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.s.pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
        (0..LINES).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
}

impl Device for SpaprPhb {
    const NAME: &'static str = "spapr-pci-host-bridge";
    type Setup = Setup;
    type State = SpaprPhbState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "index", kind: "number", about: "which one it is, 0 to 30: where its windows are and its interrupts" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let index = o.fitting("index")?.ok_or_else(|| Refused::new("\"index\" for PAPR PHB is mandatory"))?;
        Ok(Setup { bus: Bus::new(o.fitting("bus")?.unwrap_or(0))?, index })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.index > MOST {
            return Err(Refused::new(format!("\"index\" for PAPR PHB is too large (max {MOST})")));
        }
        Ok(SpaprPhb { setup, s: SpaprPhbState { pins: [0; 4] } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "pins", first: 0, count: 128 }], lines_out: vec![Lines { name: "lsi", first: 0, count: LINES }] }
    }
    fn state(&mut self) -> &mut SpaprPhbState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        let bus = self.setup.bus;
        for (n, (p, space)) in (0..).zip(self.setup.pieces().into_iter().zip([bus.ports(), bus.memory(), bus.memory()])) {
            cx.window(n, Some(Window { space: Space::MEMORY, at: p.at, len: p.len, rank: 0, shows: (space, p.shows), read_only: false, written: None }));
        }
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s.pins = [0; 4];
        self.resume(cx);
    }
    // It has no registers: the guest speaks to it with calls.
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.s.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        self.lines(cx);
    }
}
