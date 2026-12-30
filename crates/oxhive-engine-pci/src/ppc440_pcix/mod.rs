// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual", "PCI-X Interface"
//! The bridge to PCI-X of the 460EX. It is no card of its own bus: there is nobody at the slot 0. The guest says with two windows where the memory of the bus is seen.
//!
//! Those with which the cards see the memory of the machine are kept, and move nothing: a card reaches the memory at the same addresses.
use crate::Bus;
use crate::host::{self, CHIP, UNDER};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc440Pcix>();

/// Its areas.
pub const REGISTERS: u16 = 2;
const NOBODY: u16 = 3;
/// How many bytes of registers there are.
const LEN: u64 = 0x100;
/// What a reset does not touch.
const STAYS: usize = 0x40 / 4;
/// Of each window: where it is, its size, and from where in the bus.
const OUT: [usize; 2] = [0x68 / 4, 0x7c / 4];
/// The high halves of the sizes of two that enter.
const WIDE: [usize; 2] = [0xf8 / 4, 0xfc / 4];

/// Whether it is one of its registers.
fn is_kept(at: u64) -> bool {
    matches!(at & !3, 0x00..=0x3c | 0x68..=0x90 | 0x98..=0xb8 | 0xe0 | 0xf8 | 0xfc)
}

state! {
    pub struct Ppc440PcixState: "ppc440-pcix-host", version 1 {
        /// The address in the configuration.
        chosen: u32,
        /// Each one by its place.
        registers: [u32; 64],
        pins: [u32; 4],
    }
}
const fn fresh() -> Ppc440PcixState {
    let mut registers = [0; 64];
    registers[WIDE[0]] = u32::MAX;
    registers[WIDE[1]] = u32::MAX;
    Ppc440PcixState { chosen: 0, registers, pins: [0; 4] }
}

pub struct Ppc440Pcix {
    bus: Bus,
    s: Ppc440PcixState,
}

impl Ppc440PcixState {
    /// Where one that goes out is seen, how much, and from where.
    fn out(&self, n: usize) -> Option<(u64, u64, u64)> {
        let word = |at: usize| u64::from(self.registers[OUT[n] + at]);
        let size = self.registers[OUT[n] + 2];
        let len = match (size & !1).wrapping_neg() {
            0 => u64::from(u32::MAX),
            len => len.into(),
        };
        let (at, from) = (word(1) << 32 | word(0), word(4) << 32 | word(3));
        // The guest says where: none goes beyond the end.
        (size & 1 != 0 && at.checked_add(len).is_some() && from.checked_add(len).is_some()).then_some((at, len, from))
    }
}

impl Ppc440Pcix {
    fn show(&self, cx: &mut Cx) {
        for n in 0..OUT.len() {
            let seen = self.s.out(n).map(|(at, len, from)| Window { space: Space::MEMORY, at, len, rank: host::MEMORY + n as i32, shows: (self.bus.memory(), from), read_only: false, written: None });
            cx.window(n as u16, seen);
        }
    }
}

impl Device for Ppc440Pcix {
    const NAME: &'static str = "ppc440-pcix-host";
    /// The bus.
    type Setup = Bus;
    type State = Ppc440PcixState;

    fn setup(_: &Options) -> Result<Bus, Refused> {
        Ok(Bus::ROOT)
    }
    fn new(bus: Bus) -> Result<Self, Refused> {
        Ok(Ppc440Pcix { bus, s: fresh() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("pci-conf-idx", 4), Area::new("pci-conf-data", 4), Area::new("pci-reg", LEN).works(Size::Four, Size::Four), Area::new("pci-nobody", 256 << 20)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Ppc440PcixState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        for area in [host::ADDRESS, host::DATA, REGISTERS] {
            cx.rank(area, CHIP);
        }
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((self.bus.config(), 0)));
        self.show(cx);
        cx.set(0, self.s.pins != [0; 4]);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let was = std::mem::replace(&mut self.s, fresh());
        if why != Reset::On {
            self.s.registers[..STAYS].copy_from_slice(&was.registers[..STAYS]);
        }
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match place.area {
            REGISTERS if is_kept(place.at) => self.s.registers[place.at as usize / 4].into(),
            REGISTERS => 0,
            host::ADDRESS => self.s.chosen.into(),
            host::DATA if self.s.chosen >> 31 != 0 => {
                cx.pass(self.bus.config(), host::aimed(self.s.chosen, place.at));
                0
            }
            _ => u64::MAX,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match place.area {
            // There are guests that leave the highest bit out.
            host::ADDRESS if place.at == 0 && size == Size::Four => self.s.chosen = value as u32 & !3 | 1 << 31,
            host::DATA if self.s.chosen >> 31 != 0 => cx.pass(self.bus.config(), host::aimed(self.s.chosen, place.at)),
            REGISTERS if is_kept(place.at) => {
                self.s.registers[place.at as usize / 4] = value as u32;
                self.show(cx);
            }
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.s.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        // All of them are one.
        cx.set(0, self.s.pins != [0; 4]);
    }
}
