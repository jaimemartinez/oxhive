// Spec: docs/engine-specs/e500.md
// Public: NXP, "MPC8544E PowerQUICC III Integrated Processor Reference Manual", chapter "PCI Bus Interface"
//! The bridge of PCI of the PowerQUICC. The processors see of its bus only what the guest opens with windows; the ports are at the beginning of the memory of the bus, under the cards.
//!
//! The windows of the cards to the memory are kept, and move nothing yet: a card sees the memory where it is.
use crate::host::{self, CHIP, UNDER, raised};
use crate::{About, Bar, Cx, Function, Pci, Seat, Wide};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<E500Pci>>();

state! {
    pub struct E500PciState: "ppce500_pci", version 1 {
        /// The address in the configuration.
        chosen: u32,
        /// Those that go out, of which the first one is not used, and those that come in: address, its high part, the other address, and how it is.
        out: [[u32; 4]; 5],
        into: [[u32; 4]; 3],
        kept: u32,
        pins: [u32; 4],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    /// Where its registers are.
    pub registers: u64,
    /// Those of the whole board, that the cards see in the first BAR, and how many bytes.
    pub board: (u64, u64),
}

const REGISTERS: u16 = 2;
const NOBODY: u16 = 3;
pub const LINES: u16 = 4;
/// Where the registers of the windows begin.
const WINDOWS: u64 = 0xc00;
const EACH: u64 = 0x20;

/// Its windows, by number: those that go out, the ports, and the registers of the board.
const PORTS: u16 = 5;
const BOARD: u16 = 6;
/// Under the memory of the machine and its chips.
const UNDER_ALL: i32 = -100;

/// Which register of the state is there: its window, those that go out first, and its word.
fn which(at: u64) -> Option<(usize, usize)> {
    match (at / EACH, at % EACH) {
        (n @ 1..=4, part @ (0 | 4 | 8 | 0x10)) => Some((n as usize, if part == 0x10 { 3 } else { part as usize / 4 })),
        // From the third one to the first. In these the high part is that of the address in the bus.
        (n @ 0xd..=0xf, part @ (0 | 8 | 0xc | 0x10)) => Some((5 + (0xf - n) as usize, [0, 0, 2, 1, 3][part as usize / 4])),
        _ => None,
    }
}

pub struct E500Pci {
    setup: Setup,
    s: E500PciState,
}

impl E500Pci {
    fn fresh() -> E500PciState {
        E500PciState { chosen: 0, out: [[0; 4]; 5], into: [[0; 4]; 3], kept: 0, pins: [0; 4] }
    }
    fn word(&mut self, (window, word): (usize, usize)) -> Option<&mut u32> {
        self.s.out.iter_mut().chain(&mut self.s.into).nth(window)?.get_mut(word)
    }
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.s.pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
        (0..LINES).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
    /// Opens those that go out.
    fn open(&self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        for (n, [shows, _, at, how]) in (0..).zip(self.s.out).skip(1) {
            let len = 1u64 << (how % 64 + 1).min(63);
            let on = how >> 31 != 0;
            let window = Window { space: Space::MEMORY, at: u64::from(at) << 12, len, rank: UNDER_ALL + i32::from(n), shows: (bus.memory(), u64::from(shows) << 12), read_only: false, written: None };
            cx.window(n, on.then_some(window));
        }
    }
}

impl Function for E500Pci {
    const NAME: &'static str = "e500-host-bridge";
    type Setup = Setup;
    type State = E500PciState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { registers: 0xe000_8000, board: (0xe000_0000, 1 << 20) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !setup.board.1.is_power_of_two() || setup.board.1 < 16 {
            return Err(Refused::new("the registers of the board have to be a power of two"));
        }
        Ok(E500Pci { setup, s: E500Pci::fresh() })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1957,
            device: 0x0030,
            class: 0x0b_20_00,
            // What is in it is a window.
            bars: vec![Bar { number: 0, wide: Wide::Memory, size: self.setup.board.1, parts: vec![] }],
            areas: vec![Area::new("pci-conf-idx", 4).order(Order::Big), Area::new("pci-conf-data", 4), Area::new("pci.reg", 0x400).works(Size::Four, Size::Four).order(Order::Big), Area::new("pci-nobody", 256 << 20)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut E500PciState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        let own = [(host::ADDRESS, 0), (host::DATA, 4), (REGISTERS, WINDOWS)];
        for (area, at) in own {
            cx.rank(area, CHIP);
            cx.place(area, Some((Space::MEMORY, self.setup.registers + at)));
        }
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((bus.config(), 0)));
        cx.window(PORTS, Some(Window { space: bus.memory(), at: 0, len: 0x1_0000, rank: UNDER, shows: (bus.ports(), 0), read_only: false, written: None }));
        self.open(cx);
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = E500Pci::fresh();
        self.resume(cx);
    }
    fn placed(&mut self, cx: &mut Cx) {
        let (from, len) = self.setup.board;
        let window = cx.bar(0).map(|(space, at)| Window { space, at, len, rank: 0, shows: (Space::MEMORY, from), read_only: false, written: None });
        cx.window(BOARD, window);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match place.area {
            REGISTERS if place.at == 0x220 => self.s.kept.into(),
            REGISTERS => which(place.at).and_then(|w| self.word(w).copied()).unwrap_or(0).into(),
            _ => host::read(self.s.chosen, cx.seat().bus, place, cx),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match place.area {
            REGISTERS if place.at == 0x220 => self.s.kept = value as u32,
            REGISTERS => {
                if let Some(word) = which(place.at).and_then(|w| self.word(w)) {
                    *word = value as u32;
                    self.open(cx);
                }
            }
            host::ADDRESS | host::DATA => host::write(&mut self.s.chosen, cx.seat().bus, place, size, value, cx),
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.s.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        self.lines(cx);
    }
}
