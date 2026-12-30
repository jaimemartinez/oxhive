// Spec: docs/engine-specs/ppc-amiga.md
//! Articia S of Mai Logic, the bridge of an AmigaOne: one bus of PCI, and some pins with which its firmware moves by hand the I2C bus of the memory modules.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is in the bus: device times 4 plus pin |
//! | `wires`, that leave | The four wires that they go to |
use crate::host::{self, CHIP, UNDER, byte, raised, touches};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;
use oxhive_engine_chips::i2c::eeprom::Eeprom;
use oxhive_engine_chips::i2c::wires::Wires;
use oxhive_engine_chips::i2c::{self, spd};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Articia>>();

state! {
    pub struct ArticiaState: "articia", version 1 {
        /// The address in the configuration.
        chosen: u32,
        pins: [u32; 4],
        /// Where its pins are, if the guest has said it.
        at: Option<u16>,
        /// What goes out by each one, which ones do, and a register that is only kept.
        out: u8,
        outputs: u8,
        kept: u8,
        /// How the data of the bus was after the last change.
        data: bool,
        wires: Wires,
        bus: i2c::Bus,
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Setup {
    /// The memory of the machine, that its modules say. 0 for the second function, which has only its configuration.
    pub memory: u64,
}
/// Where the registers of the configuration are in memory, and the first and the end of what answers all ones around them.
const CONFIG: [u64; 2] = [0xfec0_0cf8, 0xfee0_0cfc];
const AROUND: (u64, u64) = (0xfec0_0000, 0x40_0000);

const NOBODY: u16 = 2;
const PINS: u16 = 3;
const EMPTY: u16 = 4;
/// Where the guest says where the pins are, and where it says that it has.
const WHERE: usize = 0x40;
const MOVES: usize = 0x44;
/// The first of them after that.
const FIRST: u16 = 0x38;

/// What the modules say: up to 512 MiB in one, and in two if there is more. `None`: none can say so much.
pub fn modules(memory: u64) -> Option<Vec<[u8; 256]>> {
    let count = if memory > 512 << 20 { 2 } else { 1 };
    let mut one = spd::describe(spd::Kind::Sdr, memory / count)?;
    // The firmware reckons with the bits of the row: from how big a bank is, in its bytes, over how wide each chip is and how many banks each one has.
    let bank = (u64::from(one[31]) * 4) << 20;
    let words = bank / u64::from(one[13]).max(1) / u64::from(one[17]).max(1);
    one[3] = words.checked_ilog2()?.checked_sub(one[4].into())? as u8;
    one[63] = spd::sum(&one);
    Some(vec![one; count as usize])
}

pub struct Articia {
    setup: Setup,
    s: ArticiaState,
}

impl Articia {
    fn fresh(memory: u64) -> Result<ArticiaState, Refused> {
        let mut bus = i2c::Bus::new();
        if memory != 0 {
            let all = modules(memory).ok_or_else(|| Refused::new(format!("no module of memory says that it has {memory} bytes: it is a power of two, from 4 MiB on")))?;
            for (n, bytes) in (0..).zip(&all) {
                bus.chip(0x51 + n, None, Eeprom::new(256, 1, true, bytes)?)?;
            }
        }
        Ok(ArticiaState { chosen: 0, pins: [0; 4], at: None, out: 0, outputs: 0, kept: 0, data: true, wires: Wires::new(), bus })
    }
    fn is_first(&self) -> bool {
        self.setup.memory != 0
    }
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.s.pins).fold(0u8, |all, (device, pin)| {
            all | 1 << match device {
                6 => 3,
                // The south bridge has each of its pins in its own wire.
                7 => pin,
                _ => (device + pin) % 4,
            }
        });
        (0..4).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
    /// A pin that does not go out is let go, that is high.
    fn moved(&mut self) {
        let level = self.s.out | !self.s.outputs;
        self.s.wires.data(&mut self.s.bus, level & 1 != 0);
        self.s.data = self.s.wires.clock(&mut self.s.bus, level & 2 != 0);
    }
}

impl Function for Articia {
    const NAME: &'static str = "articia";
    type Setup = Setup;
    type State = ArticiaState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = Articia::fresh(setup.memory)?;
        Ok(Articia { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let has = if self.is_first() {
            About {
                areas: vec![
                    Area::new("pci-conf-idx", 4),
                    Area::new("pci-conf-data", 4),
                    Area::new("pci-nobody", 256 << 20),
                    Area::new("articia-gpio", 4).works(Size::One, Size::One),
                    Area::new("articia", AROUND.1),
                ],
                lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
                lines_out: vec![Lines { name: "wires", first: 0, count: 4 }],
                ..About::default()
            }
        } else {
            About::default()
        };
        About { vendor: 0x10cc, device: if self.is_first() { 0x660 } else { 0x661 }, class: 0x06_00_00, ..has }
    }
    fn state(&mut self) -> &mut ArticiaState {
        &mut self.s
    }
    fn check(&self, s: &ArticiaState) -> Result<(), Refused> {
        if !s.wires.check() {
            return Err(Refused::new("a byte of that bus has more bits than eight"));
        }
        s.bus.check(&self.s.bus)
    }
    fn resume(&mut self, cx: &mut Cx) {
        if !self.is_first() {
            return;
        }
        let bus = cx.seat().bus;
        for (area, at) in [(host::ADDRESS, CONFIG[0]), (host::DATA, CONFIG[1])] {
            cx.rank(area, CHIP);
            cx.place(area, Some((Space::MEMORY, at)));
        }
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((bus.config(), 0)));
        cx.rank(EMPTY, UNDER);
        cx.place(EMPTY, Some((Space::MEMORY, AROUND.0)));
        cx.rank(PINS, CHIP);
        cx.place(PINS, self.s.at.map(|at| (bus.ports(), at.into())));
        let window = |at, len, shows| Window { space: Space::MEMORY, at, len, rank: host::MEMORY, shows, read_only: false, written: None };
        cx.window(0, Some(window(0x8000_0000, 2000 << 20, (bus.memory(), 0x8000_0000))));
        cx.window(1, Some(window(0xfd00_0000, 0xe_0000, (bus.memory(), 0))));
        cx.window(2, Some(window(0xfe00_0000, 0xc0_0000, (bus.ports(), 0))));
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let mut bus = std::mem::take(&mut self.s.bus);
        bus.reset();
        self.s = ArticiaState { chosen: 0, pins: [0; 4], at: None, out: 0, outputs: 0, kept: 0, data: true, wires: Wires::new(), bus };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (PINS, 0) => self.s.data.into(),
            (PINS, 1) => self.s.out.into(),
            (PINS, 2) => self.s.outputs.into(),
            (PINS, _) => self.s.kept.into(),
            _ => host::read(self.s.chosen, cx.seat().bus, place, cx),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match (place.area, place.at) {
            (PINS, 1) => {
                self.s.out = value as u8;
                self.moved();
            }
            (PINS, 2) => {
                self.s.outputs = value as u8;
                self.moved();
            }
            (PINS, 3) => self.s.kept = value as u8,
            (host::ADDRESS | host::DATA, _) => host::write(&mut self.s.chosen, cx.seat().bus, place, size, value, cx),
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
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if self.is_first() && touches(at, len, MOVES, 1) && byte(cx, MOVES) == 0x11 {
            // The four of them, or none, are in the ports.
            let from = u16::from_le_bytes([byte(cx, WHERE), byte(cx, WHERE + 1)]);
            self.s.at = from.checked_add(FIRST).filter(|at| at.checked_add(3).is_some());
            cx.place(PINS, self.s.at.map(|at| (cx.seat().bus.ports(), at.into())));
        }
    }
}
