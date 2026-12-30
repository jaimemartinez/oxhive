// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PowerPC 440EP Embedded Processor User's Manual", "PCI Bridge"
//! The bridge of PCI of the 440EP: the two registers of the configuration, and windows that are kept but move nothing, as in this machine the memory of the bus is seen where it is.
use crate::host::{self, CHIP, UNDER, raised};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Ppc4xxPci>>();

state! {
    pub struct Ppc4xxPciState: "ppc4xx-host-bridge", version 1 {
        /// The address in the configuration.
        chosen: u32,
        /// Three windows out, of four words each, and two in, of two.
        windows: [u32; 16],
        pins: [u32; 4],
    }
}

/// Where each thing is in the memory of the machine.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub config: u64,
    pub registers: u64,
    /// The 64 KiB of the ports.
    pub ports: u64,
}

const REGISTERS: u16 = 2;
const NOBODY: u16 = 3;
pub const LINES: u16 = 4;

pub struct Ppc4xxPci {
    setup: Setup,
    s: Ppc4xxPciState,
}

impl Ppc4xxPci {
    fn lines(&self, cx: &mut Cx) {
        // All the pins of a slot are one line, and the first slot is 1.
        let high = raised(&self.s.pins).fold(0u8, |all, (device, _)| all | 1 << ((device + 3) % 4));
        (0..LINES).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
}

impl Function for Ppc4xxPci {
    const NAME: &'static str = "ppc4xx-host-bridge";
    type Setup = Setup;
    type State = Ppc4xxPciState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { config: 0xeec0_0000, registers: 0xef40_0000, ports: 0xe800_0000 })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Ppc4xxPci { setup, s: Ppc4xxPciState { chosen: 0, windows: [0; 16], pins: [0; 4] } })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1014,
            device: 0x027f,
            class: 0x06_80_00,
            areas: vec![Area::new("pci-conf-idx", 4), Area::new("pci-conf-data", 4), Area::new("pci-regs", 0x40).works(Size::Four, Size::Four), Area::new("pci-nobody", 256 << 20)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Ppc4xxPciState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        let own = [(host::ADDRESS, self.setup.config), (host::DATA, self.setup.config + 4), (REGISTERS, self.setup.registers)];
        for (area, at) in own {
            cx.rank(area, CHIP);
            cx.place(area, Some((Space::MEMORY, at)));
        }
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((bus.config(), 0)));
        let window = |at, len, rank, shows| Window { space: Space::MEMORY, at, len, rank, shows, read_only: false, written: None };
        cx.window(0, Some(window(self.setup.ports, 0x1_0000, host::MEMORY, (bus.ports(), 0))));
        // Under the memory and the chips, wherever they are.
        cx.window(1, Some(window(0, 1 << 32, BUS, (bus.memory(), 0))));
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = Ppc4xxPciState { chosen: 0, windows: [0; 16], pins: [0; 4] };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match place.area {
            REGISTERS => self.s.windows.get(place.at as usize / 4).copied().unwrap_or(0).into(),
            _ => host::read(self.s.chosen, cx.seat().bus, place, cx),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match place.area {
            REGISTERS => {
                if let Some(w) = self.s.windows.get_mut(place.at as usize / 4) {
                    *w = value as u32;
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

/// Under the banks of the memory.
const BUS: i32 = -100;
