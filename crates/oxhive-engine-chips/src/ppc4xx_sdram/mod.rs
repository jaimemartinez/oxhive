// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PowerPC 440EP Embedded Processor User's Manual", "DDR SDRAM Controller"
//! The memory controller of the 440EP. The memory is in four banks at most, and each one is seen where the guest says, while it has the memory open.
//!
//! Its registers are of device control: a board puts them in a space of their own, four bytes for each one. The memory is in [`Setup::space`], a bank after another.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc4xxSdram>();

/// Of a bank, from the largest one.
pub const SIZES: [u64; 7] = [256 << 20, 128 << 20, 64 << 20, 32 << 20, 16 << 20, 8 << 20, 4 << 20];
pub const BANKS: usize = 4;

#[derive(Clone, Debug)]
pub struct Setup {
    /// How many bytes each bank has.
    pub banks: Vec<u64>,
    /// Where all the memory is, from 0.
    pub space: Space,
}

/// Cuts the memory in banks, from the largest size. `None`: it cannot be.
pub fn banks(memory: u64) -> Option<Vec<u64>> {
    let mut left = memory;
    let mut banks = Vec::new();
    while banks.len() < BANKS && left != 0 {
        let size = SIZES.into_iter().find(|s| *s <= left)?;
        banks.push(size);
        left -= size;
    }
    (left == 0 && memory != 0).then_some(banks)
}

state! {
    pub struct Ppc4xxSdramState: "ppc4xx-sdram-ddr", version 1 {
        index: u32,
        errors: [u32; 2],
        error_at: u32,
        config: u32,
        status: u32,
        refresh: u32,
        idle: u32,
        correction: u32,
        corrected: u32,
        banks: [u32; 4],
        open: bool,
    }
}

pub struct Ppc4xxSdram {
    setup: Setup,
    s: Ppc4xxSdramState,
}

mod index {
    pub const ERRORS: u32 = 0;
    pub const ERRORS_1: u32 = 8;
    pub const ERROR_AT: u32 = 0x10;
    pub const CONFIG: u32 = 0x20;
    pub const STATUS: u32 = 0x24;
    pub const REFRESH: u32 = 0x30;
    pub const IDLE: u32 = 0x34;
    pub const BANK_0: u32 = 0x40;
    pub const BANK_1: u32 = 0x44;
    pub const BANK_2: u32 = 0x48;
    pub const BANK_3: u32 = 0x4c;
    pub const CORRECTION: u32 = 0x94;
    pub const CORRECTED: u32 = 0x98;
}
const OPEN: u32 = 1 << 31;
const REFRESHES: u32 = 1 << 30;
const THERE: u32 = 1;
const IDLE: u32 = 0x07c0_0000;

/// Where a bank is seen, and how much of it. `None`: it is not there.
fn bank(register: u32) -> Option<(u64, u64)> {
    let size = register >> 17 & 7;
    (register & THERE != 0 && size < 7).then_some((u64::from(register & 0xff80_0000), 4 << 20 << size))
}

impl Ppc4xxSdram {
    fn first(setup: &Setup) -> Ppc4xxSdramState {
        let mut at = 0;
        let mut banks = [0; BANKS];
        for (register, len) in banks.iter_mut().zip(&setup.banks) {
            *register = at as u32 | (len >> 22).trailing_zeros() << 17 | THERE;
            at += len;
        }
        Ppc4xxSdramState { index: 0, errors: [0; 2], error_at: 0, config: 0x0080_0000, status: 0, refresh: 0x05f0_0000, idle: IDLE, correction: 0, corrected: 0, banks, open: true }
    }
    fn show(&self, cx: &mut Cx) {
        let mut from = 0;
        for (n, (register, there)) in self.s.banks.iter().zip(&self.setup.banks).enumerate() {
            let seen = bank(*register).filter(|_| self.s.open).map(|(at, len)| Window {
                space: Space::MEMORY,
                at,
                len: len.min(*there),
                // Two of them may be put in the same place.
                rank: -1 - n as i32,
                shows: (self.setup.space, from),
                read_only: false,
                written: None,
            });
            cx.window(n as u16, seen);
            from += there;
        }
        cx.set(0, self.s.corrected != 0);
    }
}

impl Device for Ppc4xxSdram {
    const NAME: &'static str = "ppc4xx-sdram-ddr";
    type Setup = Setup;
    type State = Ppc4xxSdramState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "memory", kind: "number", about: "how much memory there is, in bytes" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let memory = options.number("memory")?.unwrap_or(128 << 20);
        Ok(Setup { banks: banks(memory).ok_or_else(|| Refused::new(format!("{memory} bytes cannot be cut in {BANKS} banks")))?, space: Space(8) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.banks.is_empty() || setup.banks.len() > BANKS || setup.banks.iter().any(|b| !SIZES.contains(b)) {
            return Err(Refused::new(format!("the memory has between 1 and {BANKS} banks, of 4 to 256 MiB")));
        }
        Ok(Ppc4xxSdram { s: Ppc4xxSdram::first(&setup), setup })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("sdram", 8).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Ppc4xxSdramState {
        &mut self.s
    }
    fn check(&self, s: &Ppc4xxSdramState) -> Result<(), Refused> {
        if s.banks[self.setup.banks.len()..].iter().all(|b| *b == 0) { Ok(()) } else { Err(Refused::new("a bank without memory cannot be anywhere")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.show(cx);
    }
    /// The memory stays where it is: nobody would put it back.
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let first = Ppc4xxSdram::first(&self.setup);
        self.s = if why == Reset::On { first } else { Ppc4xxSdramState { banks: self.s.banks, open: self.s.open, ..first } };
        self.show(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let s = &self.s;
        if place.at == 0 {
            return s.index.into();
        }
        u64::from(match s.index {
            index::ERRORS => s.errors[0],
            index::ERRORS_1 => s.errors[1],
            index::ERROR_AT => s.error_at,
            index::CONFIG => s.config,
            index::STATUS => s.status,
            index::REFRESH => s.refresh,
            index::IDLE => s.idle,
            index::BANK_0 => s.banks[0],
            index::BANK_1 => s.banks[1],
            index::BANK_2 => s.banks[2],
            index::BANK_3 => s.banks[3],
            index::CORRECTION => s.correction,
            index::CORRECTED => s.corrected,
            _ => u32::MAX,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (s, value) = (&mut self.s, value as u32);
        if place.at == 0 {
            s.index = value;
            return;
        }
        match s.index {
            index::ERRORS => s.errors[0] &= !value,
            index::ERRORS_1 => s.errors[1] &= !value,
            index::ERROR_AT => s.error_at = value,
            index::CONFIG => {
                let value = value & 0xffe0_0000;
                if (s.config ^ value) & OPEN != 0 {
                    s.open = value & OPEN != 0;
                    s.status = s.status & !OPEN | if s.open { 0 } else { OPEN };
                }
                s.status = s.status & !REFRESHES | value & REFRESHES;
                s.config = value;
            }
            index::REFRESH => s.refresh = value & 0x3ff8_0000,
            index::IDLE => s.idle = value & 0xf800_0000 | IDLE,
            n @ (index::BANK_0 | index::BANK_1 | index::BANK_2 | index::BANK_3) => {
                let n = (n - index::BANK_0) as usize / 4;
                if n < self.setup.banks.len() {
                    s.banks[n] = value & 0xffde_e001;
                }
            }
            index::CORRECTION => s.correction = value & 0x00f0_0000,
            index::CORRECTED => s.corrected = value & 0xfff0_f000,
            _ => {}
        }
        self.show(cx);
    }
}
