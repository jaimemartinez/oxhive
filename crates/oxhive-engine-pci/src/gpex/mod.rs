// Spec: docs/engine-specs/riscv-virt.md
// Public: PCI Express Base Specification 5.0, PCI-SIG, 7.2.2; Devicetree binding `pci-host-ecam-generic`
//! The bridge of a machine that has nothing of a chipset: the whole configuration of its buses in a piece of memory, and up to three other pieces where its memory and its ports are seen. Its registers say who it is, and nothing else.
//!
//! The pins of its devices go round: pin A of device 1 is input 1, that of device 2, input 2.
use crate::host::{MEMORY, OVER, UNDER, raised};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Gpex>>();

state! {
    pub struct GpexState: "gpex-root", version 1 {
        pins: [u32; 4],
    }
}

/// A piece of the memory of the machine, and what is seen in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub at: u64,
    pub len: u64,
    /// Where it begins in the memory, or in the ports, of the bus.
    pub shows: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// Where the configuration is: 1 MiB for each bus.
    pub config: Option<(u64, u64)>,
    pub memory: Vec<Piece>,
    pub ports: Option<Piece>,
}

/// How many pieces of memory it can have: one below 4 GiB and one above, and one more.
const PIECES: usize = 3;
const NOBODY: u16 = 0;
const FIRST: u16 = 1;
/// Its inputs to the interrupt controller.
pub const LINES: u16 = 4;

pub struct Gpex {
    setup: Setup,
    s: GpexState,
}

impl Gpex {
    /// All the pieces, by number, with the space that is seen in each one.
    fn pieces<'a>(&'a self, seat: &Seat) -> impl Iterator<Item = (u16, Piece, Space)> + use<'a> {
        let (memory, ports) = (seat.bus.memory(), seat.bus.ports());
        let all = self.setup.memory.iter().map(move |p| (*p, memory)).chain(self.setup.ports.map(|p| (p, ports)));
        (0u16..).zip(all).map(|(n, (p, space))| (n, p, space))
    }
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.s.pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
        (0..LINES).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
}

impl Function for Gpex {
    const NAME: &'static str = "gpex-root";
    type Setup = Setup;
    type State = GpexState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.memory.len() > PIECES {
            return Err(Refused::new("a bridge does not have so many pieces of memory"));
        }
        let good = |at: u64, len: u64| len != 0 && at.checked_add(len).is_some();
        let pieces = setup.memory.iter().chain(&setup.ports).all(|p| good(p.at, p.len) && good(p.shows, p.len));
        if !pieces || setup.ports.is_some_and(|p| p.shows + p.len > 1 << 16) || setup.config.is_some_and(|(at, len)| !good(at, len) || len > 256 << 20) {
            return Err(Refused::new("a piece of memory of a bridge ends before it begins"));
        }
        Ok(Gpex { setup, s: GpexState { pins: [0; 4] } })
    }
    fn about(&self, _: &Seat) -> About {
        let whole = |name, len| Area::new(name, len).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned();
        // What there is where there is nobody: all ones, in the configuration and in each piece.
        let areas = std::iter::once(whole("pci-nobody", 256 << 20)).chain(self.setup.memory.iter().chain(&self.setup.ports).map(|p| whole("pci-empty", p.len)));
        About {
            vendor: 0x1b36,
            device: 0x0008,
            class: 0x06_00_00,
            areas: areas.collect(),
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut GpexState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        let seat = *cx.seat();
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((seat.bus.config(), 0)));
        let window = |at, len, shows| Window { space: Space::MEMORY, at, len, rank: OVER, shows, read_only: false, written: None };
        cx.window(0, self.setup.config.map(|(at, len)| window(at, len, (seat.bus.config(), 0))));
        for (n, p, space) in self.pieces(&seat) {
            cx.window(FIRST + n, Some(window(p.at, p.len, (space, p.shows))));
            cx.rank(FIRST + n, MEMORY);
            cx.place(FIRST + n, Some((Space::MEMORY, p.at)));
        }
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s.pins = [0; 4];
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        u64::MAX
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.s.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        self.lines(cx);
    }
}
