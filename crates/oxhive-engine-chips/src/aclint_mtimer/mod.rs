// Spec: docs/engine-specs/riscv-virt.md
// Public: RISC-V Advanced Core Local Interruptor Specification 1.0-rc4, chapter 2
//! The timer of the processors of RISC-V: one count for all, and for each one a value with an interrupt while the count is not below it.
//!
//! Until the guest writes a value there is no interrupt: what it is before that, nobody says.
use crate::aclint_swi::harts;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mtimer>();

state! {
    pub struct MtimerState: "riscv.aclint.mtimer", version 1 {
        /// How much the guest has put the count ahead of the clock of the machine.
        ahead: u64,
        /// Those that were written.
        values: Vec<Option<u64>>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MtimerSetup {
    /// The number of its first processor.
    pub first: u32,
    pub harts: u16,
    /// Where the values and the count are.
    pub values: u32,
    pub count: u32,
    pub size: u32,
    /// How many times it counts in a second.
    pub frequency: u32,
}
impl MtimerSetup {
    /// As in a CLINT, after its software interrupts, or by itself.
    pub const CLINT: MtimerSetup = MtimerSetup { first: 0, harts: 1, values: 0, count: 0x7ff8, size: 0x8000, frequency: 10_000_000 };
    fn fits(&self) -> bool {
        let values = u64::from(self.values)..u64::from(self.values) + 8 * u64::from(self.harts);
        let count = u64::from(self.count)..u64::from(self.count) + 8;
        self.values.is_multiple_of(8) && self.count.is_multiple_of(8) && values.end.max(count.end) <= self.size.into() && (values.end <= count.start || count.end <= values.start)
    }
}

pub const MOST: u16 = 4095;

pub struct Mtimer {
    setup: MtimerSetup,
    s: MtimerState,
}

impl Mtimer {
    fn raw(&self, now: Ns) -> u64 {
        // It fits: less than 2^64 times 2^32, and what it is divided by leaves less than 2^67; what does not fit goes around, as in any count.
        (u128::from(now.0) * u128::from(self.setup.frequency) / u128::from(Ns::SECOND)) as u64
    }
    fn count(&self, cx: &mut Cx) -> u64 {
        self.raw(cx.now()).wrapping_add(self.s.ahead)
    }
    /// The interrupt of one, and when it will come.
    fn look(&self, n: u16, cx: &mut Cx) {
        let Some(value) = self.s.values.get(usize::from(n)).copied().flatten() else {
            cx.set(n, false);
            return cx.wake(n, None);
        };
        let now = cx.now();
        let count = self.count(cx);
        cx.set(n, count >= value);
        let at = value.checked_sub(count).filter(|left| *left > 0).and_then(|left| {
            let ticks = u128::from(now.0) * u128::from(self.setup.frequency) / u128::from(Ns::SECOND) + u128::from(left);
            u64::try_from((ticks * u128::from(Ns::SECOND)).div_ceil(self.setup.frequency.into())).ok()
        });
        cx.wake(n, at.map(Ns));
    }
    fn look_all(&self, cx: &mut Cx) {
        (0..self.setup.harts).for_each(|n| self.look(n, cx));
    }
    /// Which value is there.
    fn which(&self, at: u64) -> Option<u16> {
        let n = at.checked_sub(self.setup.values.into())? / 8;
        u16::try_from(n).ok().filter(|n| *n < self.setup.harts)
    }
}

/// `old` with what an access of that size writes in it.
fn put(old: u64, at: u64, size: Size, value: u64) -> u64 {
    let shift = 8 * (at & 7);
    old & !(size.mask() << shift) | (value & size.mask()) << shift
}

impl Device for Mtimer {
    const NAME: &'static str = "riscv.aclint.mtimer";
    type Setup = MtimerSetup;
    type State = MtimerState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "hartid-base", kind: "number", about: "the number of its first processor" },
        Opt { name: "num-harts", kind: "number", about: "how many processors it has" },
        Opt { name: "timecmp-base", kind: "number", about: "where the values begin" },
        Opt { name: "time-base", kind: "number", about: "where the count is" },
        Opt { name: "aperture-size", kind: "number", about: "how many bytes it takes" },
        Opt { name: "timebase-freq", kind: "number", about: "how many times it counts in a second" },
    ];
    fn setup(options: &Options) -> Result<MtimerSetup, Refused> {
        let usual = MtimerSetup::CLINT;
        Ok(MtimerSetup {
            first: options.fitting("hartid-base")?.unwrap_or(0),
            harts: harts(options, MOST)?,
            values: options.fitting("timecmp-base")?.unwrap_or(usual.values),
            count: options.fitting("time-base")?.unwrap_or(usual.count),
            size: options.fitting("aperture-size")?.unwrap_or(usual.size),
            frequency: options.fitting("timebase-freq")?.unwrap_or(usual.frequency),
        })
    }
    fn new(setup: MtimerSetup) -> Result<Self, Refused> {
        if !(1..=MOST).contains(&setup.harts) || !setup.fits() || setup.frequency == 0 {
            return Err(Refused::new("its values and its count do not fit in it"));
        }
        Ok(Mtimer { setup, s: MtimerState { ahead: 0, values: vec![None; setup.harts.into()] } })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("riscv.aclint.mtimer", self.setup.size.into()).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: self.setup.harts }] }
    }
    fn state(&mut self) -> &mut MtimerState {
        &mut self.s
    }
    fn check(&self, s: &MtimerState) -> Result<(), Refused> {
        if s.values.len() == usize::from(self.setup.harts) { Ok(()) } else { Err(Refused::new("it is not of so many processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look_all(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        self.s.values.fill(None);
        self.s.ahead = 0;
        if why != Reset::On {
            // The count begins again.
            self.s.ahead = self.raw(cx.now()).wrapping_neg();
        }
        self.look_all(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let whole = if place.at & !7 == u64::from(self.setup.count) {
            self.count(cx)
        } else {
            self.which(place.at).and_then(|n| self.s.values[usize::from(n)]).unwrap_or(0)
        };
        whole >> (8 * (place.at & 7)) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.at & !7 == u64::from(self.setup.count) {
            let count = self.count(cx);
            self.s.ahead = self.s.ahead.wrapping_add(put(count, place.at, size, value).wrapping_sub(count));
            self.look_all(cx);
        } else if let Some(n) = self.which(place.at) {
            let v = &mut self.s.values[usize::from(n)];
            *v = Some(put(v.unwrap_or(0), place.at, size, value));
            self.look(n, cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        self.look(timer, cx);
    }
}
