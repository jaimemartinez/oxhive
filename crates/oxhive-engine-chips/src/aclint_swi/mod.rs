// Spec: docs/engine-specs/riscv-virt.md
// Public: RISC-V Advanced Core Local Interruptor Specification 1.0-rc4, chapters 3 and 4
//! The interrupts that a processor of RISC-V sends to another one: a word for each processor, of which only bit 0 counts.
//!
//! Those of machine are a level that is read back. Those of supervisor read 0, and a write of 1 is a pulse: the processor that gets it keeps it until it takes it away itself.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Swi>();

state! {
    pub struct SwiState: "riscv.aclint.swi", version 1 {
        up: Vec<bool>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SwiSetup {
    /// The number of its first processor.
    pub first: u32,
    pub harts: u16,
    pub supervisor: bool,
}

/// How many of them one has, at most: its area is 16 KiB, and the last word is of nobody.
pub const MOST: u16 = 4095;

pub struct Swi {
    setup: SwiSetup,
    s: SwiState,
}

/// How many processors an option says, up to `most`.
pub(crate) fn harts(options: &Options, most: u16) -> Result<u16, Refused> {
    let n = options.fitting::<u16>("num-harts")?.unwrap_or(1);
    if (1..=most).contains(&n) { Ok(n) } else { Err(Refused::new(format!("num-harts={n}: it is from 1 to {most}"))) }
}

impl Device for Swi {
    const NAME: &'static str = "riscv.aclint.swi";
    type Setup = SwiSetup;
    type State = SwiState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "hartid-base", kind: "number", about: "the number of its first processor" },
        Opt { name: "num-harts", kind: "number", about: "how many processors it has" },
        Opt { name: "sswi", kind: "number", about: "1 for those of supervisor" },
    ];
    fn setup(options: &Options) -> Result<SwiSetup, Refused> {
        Ok(SwiSetup { first: options.fitting("hartid-base")?.unwrap_or(0), harts: harts(options, MOST)?, supervisor: options.number("sswi")?.unwrap_or(0) != 0 })
    }
    fn new(setup: SwiSetup) -> Result<Self, Refused> {
        if !(1..=MOST).contains(&setup.harts) {
            return Err(Refused::new("so many processors do not fit in it"));
        }
        Ok(Swi { setup, s: SwiState { up: vec![false; setup.harts.into()] } })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("riscv.aclint.swi", 0x4000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: self.setup.harts }] }
    }
    fn state(&mut self) -> &mut SwiState {
        &mut self.s
    }
    fn check(&self, s: &SwiState) -> Result<(), Refused> {
        if s.up.len() == usize::from(self.setup.harts) && !(self.setup.supervisor && s.up.contains(&true)) { Ok(()) } else { Err(Refused::new("it is not of so many processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for (n, up) in self.s.up.iter().enumerate() {
            cx.set(n as u16, *up);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.up.fill(false);
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.s.up.get((place.at / 4) as usize).copied().unwrap_or(false).into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let n = (place.at / 4) as u16;
        let Some(up) = self.s.up.get_mut(usize::from(n)) else { return };
        let on = value & 1 != 0;
        if !self.setup.supervisor {
            *up = on;
            cx.set(n, on);
        } else if on {
            cx.set(n, true);
            cx.set(n, false);
        }
    }
}
