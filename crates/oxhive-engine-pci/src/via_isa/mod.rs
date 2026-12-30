// Spec: docs/engine-specs/via-southbridge.md
// Public: VIA, "VT82C686B" and "VT8231" data sheets
//! The first function of the south bridges of VIA: to which interrupt each one goes, and the chip that says where the serial ports, the parallel one and the floppy are (super I/O).
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The four wires of PCI |
//! | `functions` | The interrupt of each function of the chip, by its number |
//! | `isa`, that leave | The 16 interrupts of the pair of controllers |
//!
//! The chips whose places move are put by the board in [`MOVED`], and seen in the ports where the guest says. The number of the interrupt of the other functions is in their configuration; that register is answered from here, as here is where it is needed.
use crate::host::byte;
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<ViaIsa>>();

/// Where the chips that move are, each one at its place of [`moved`].
pub const MOVED: Space = Space(7);
pub mod moved {
    pub const PARALLEL: u64 = 0;
    pub const SERIAL: [u64; 2] = [0x10, 0x20];
    pub const FLOPPY: u64 = 0x30;
}
/// The first of the lines of the functions.
pub const FUNCTIONS: u16 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Vt82c686b,
    Vt8231,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    pub which: Which,
}

state! {
    pub struct ViaIsaState: "via-isa", version 1 {
        /// The register that was chosen in the super I/O chip.
        chosen: u8,
        /// The registers of that chip, from 0xe0: before it there is nothing.
        own: [u8; 32],
        /// The numbers of the interrupts of the functions from 2 to 5.
        numbers: [u8; 4],
        /// The wires of PCI, and the functions.
        pins: u8,
        functions: u8,
    }
}

const FIRST: u8 = 0xe0;
const SUPER: u16 = 0;
/// The areas of the numbers of the functions from 2 on.
const NUMBERS: u16 = 1;

/// What differs between both, in the registers of the super I/O chip: which bits can be written of each one (0, only read), and what they begin with.
struct Super {
    begin: &'static [(u8, u8)],
    mask: &'static [(u8, u8)],
    fixed: &'static [(u8, u8)],
    /// The register that says what is on, that of the floppy, that of the parallel port and those of the serial ports.
    on: u8,
    floppy: u8,
    parallel: u8,
    serial: &'static [u8],
}
const VT82C686B: Super = Super {
    begin: &[(0xe0, 0x3c), (0xe2, 0x0f), (0xe3, 0xfc), (0xe6, 0xde), (0xe7, 0xfe), (0xe8, 0xbe)],
    mask: &[(0xe2, 0x1f), (0xe3, 0xfc), (0xe7, 0xfe), (0xe8, 0xfe)],
    fixed: &[(0xe4, 0xe5), (0xe9, 0xed), (0xf3, 0xf3), (0xf5, 0xf5), (0xf7, 0xf7), (0xf9, 0xfb), (0xfd, 0xff)],
    on: 0xe2,
    floppy: 0xe3,
    parallel: 0xe6,
    serial: &[0xe7, 0xe8],
};
const VT8231: Super = Super {
    begin: &[(0xf0, 0x3c), (0xf1, 1), (0xf2, 3), (0xf4, 0xfe), (0xf6, 0xde), (0xf7, 0xfc)],
    mask: &[(0xf2, 0x17), (0xf4, 0xfe), (0xf7, 0xfc)],
    fixed: &[(0xe7, 0xf1), (0xf5, 0xf5), (0xf8, 0xf8), (0xfd, 0xfd)],
    on: 0xf2,
    floppy: 0xf7,
    parallel: 0xf6,
    serial: &[0xf4],
};
impl Super {
    fn begins(&self) -> [u8; 32] {
        let mut all = [0; 32];
        for (n, value) in self.begin {
            if let Some(to) = all.get_mut(usize::from(n.wrapping_sub(FIRST))) {
                *to = *value;
            }
        }
        all
    }
    /// `None` if it is only read.
    fn mask(&self, n: u8) -> Option<u8> {
        if n < FIRST || self.fixed.iter().any(|(first, last)| (*first..=*last).contains(&n)) {
            return None;
        }
        Some(self.mask.iter().find(|(at, _)| *at == n).map_or(0xff, |m| m.1))
    }
}

pub struct ViaIsa {
    setup: Setup,
    s: ViaIsaState,
}

impl ViaIsa {
    fn chip(&self) -> &'static Super {
        match self.setup.which {
            Which::Vt82c686b => &VT82C686B,
            Which::Vt8231 => &VT8231,
        }
    }
    fn fresh(which: Which) -> ViaIsaState {
        let chip = if which == Which::Vt8231 { &VT8231 } else { &VT82C686B };
        ViaIsaState { chosen: 0, own: chip.begins(), numbers: [0; 4], pins: 0, functions: 0 }
    }
    fn own(&self, n: u8) -> u8 {
        self.s.own.get(usize::from(n.wrapping_sub(FIRST))).copied().unwrap_or(0)
    }
    /// Which interrupt each source goes to. The guest may have written anything: 0 and 2 are of nobody, and so is what is over the last one.
    fn lines(&self, cx: &mut Cx) {
        let (a, bc, d) = (byte(cx, 0x55), byte(cx, 0x56), byte(cx, 0x57));
        let wires = [a >> 4, bc & 0xf, bc >> 4, d >> 4];
        let wired = (0..4).filter(|n| self.s.pins >> n & 1 != 0).map(|n| wires[n]);
        let functions = (2..6u8).filter(|n| self.s.functions >> n & 1 != 0).map(|n| {
            let number = self.s.numbers[usize::from(n - 2)];
            // The last one is only for the power.
            if number == 15 && n != 4 { 0 } else { number }
        });
        let high = wired.chain(functions).filter(|n| *n != 0 && *n != 2 && *n < 16).fold(0u16, |all, n| all | 1 << n);
        (0..16).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
    /// Where the chips that move are seen, and the registers that say it.
    fn places(&self, cx: &mut Cx) {
        let chip = self.chip();
        let ports = cx.seat().bus.ports();
        let open = match self.setup.which {
            Which::Vt82c686b => byte(cx, 0x85) & 2 != 0,
            Which::Vt8231 => byte(cx, 0x50) & 4 != 0,
        };
        // Over the floppy, that is there too.
        cx.rank(SUPER, crate::host::CHIP);
        cx.place(SUPER, open.then_some((ports, 0x3f0)));
        let on = self.own(chip.on);
        let mut show = |n: u16, on: bool, register: u8, from: u64| {
            let window = Window { space: ports, at: u64::from(self.own(register)) * 4, len: 8, rank: 0, shows: (MOVED, from), read_only: false, written: None };
            cx.window(n, on.then_some(window));
        };
        show(0, on & 3 != 3, chip.parallel, moved::PARALLEL);
        show(1, on & 0x10 != 0, chip.floppy, moved::FLOPPY);
        for (n, register) in chip.serial.iter().enumerate() {
            show(2 + n as u16, on & 4 << n != 0, *register, moved::SERIAL[n]);
        }
    }
    /// The pin that each function says to have, from the one of number 2: the last wire, and the third for the sound.
    const PINS: [u8; 4] = [4, 4, 0, 3];
}

impl Function for ViaIsa {
    const NAME: &'static str = "via-isa";
    type Setup = Setup;
    type State = ViaIsaState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { which: Which::Vt82c686b })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(ViaIsa { setup, s: ViaIsa::fresh(setup.which) })
    }
    fn about(&self, _: &Seat) -> About {
        let (device, revision) = if self.setup.which == Which::Vt82c686b { (0x0686, 0x40) } else { (0x8231, 0x10) };
        let mut begin: Vec<(u16, Vec<u8>)> = vec![(0x04, vec![0x0f, 0, 0, 2]), (0x34, vec![0xc0])];
        begin.extend(match self.setup.which {
            Which::Vt82c686b => vec![(0x48, vec![1]), (0x4a, vec![4]), (0x4f, vec![3, 0x2d]), (0x59, vec![4, 4]), (0x5f, vec![4]), (0x77, vec![0x10])],
            Which::Vt8231 => vec![(0x4c, vec![4]), (0x58, vec![0x40]), (0x67, vec![8]), (0x6b, vec![1])],
        });
        let mut areas = vec![Area::new("via-superio", 2).works(Size::One, Size::One)];
        areas.extend((0..4).map(|_| Area::new("via-interrupt", 4).works(Size::One, Size::One)));
        About {
            vendor: 0x1106,
            device,
            revision,
            class: 0x06_01_00,
            areas,
            lines_in: vec![Lines { name: "wires", first: 0, count: 4 }, Lines { name: "functions", first: FUNCTIONS, count: 8 }],
            lines_out: vec![Lines { name: "isa", first: 0, count: 16 }],
            begin,
            // Of the first ones only the order and the state.
            mask: vec![(0x0c, vec![0; 0x34])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut ViaIsaState {
        &mut self.s
    }
    fn check(&self, s: &ViaIsaState) -> Result<(), Refused> {
        if s.pins >> 4 != 0 {
            return Err(Refused::new("it has more wires than there are"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        let seat = cx.seat();
        let (config, devfn) = (seat.bus.config(), seat.devfn & !7);
        for n in 0..4u16 {
            // Over what the function itself says there.
            cx.rank(NUMBERS + n, crate::host::CHIP);
            cx.place(NUMBERS + n, Some((config, (u64::from(devfn) + 2 + u64::from(n)) << 12 | 0x3c)));
        }
        self.places(cx);
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = ViaIsa::fresh(self.setup.which);
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.area == SUPER {
            // Where it is chosen nobody asks for it.
            return if place.at == 0 || self.s.chosen == 0 { 0 } else { self.own(self.s.chosen).into() };
        }
        let n = usize::from(place.area - NUMBERS) % 4;
        match place.at {
            0 => self.s.numbers[n].into(),
            1 => Self::PINS[n].into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        match (place.area, place.at) {
            (SUPER, 0) => self.s.chosen = value,
            (SUPER, _) => {
                let n = self.s.chosen;
                if let Some(mask) = self.chip().mask(n)
                    && let Some(to) = self.s.own.get_mut(usize::from(n.wrapping_sub(FIRST)))
                {
                    *to = value & mask;
                    self.places(cx);
                }
            }
            (n, 0) => {
                self.s.numbers[usize::from(n - NUMBERS) % 4] = value;
                self.lines(cx);
            }
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (word, bit) = if line < FUNCTIONS { (&mut self.s.pins, 1 << (line % 4)) } else { (&mut self.s.functions, 1 << (line % 8)) };
        *word = if high { *word | bit } else { *word & !bit };
        self.lines(cx);
    }
    fn configured(&mut self, _: usize, _: usize, cx: &mut Cx) {
        self.places(cx);
        self.lines(cx);
    }
}
