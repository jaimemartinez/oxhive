// Spec: docs/engine-specs/arm-timer.md
// Public: ARM DDI 0487, chapter D12, The Generic Timer
//! The timers that a processor of ARM has: seven, each one with a value and an interrupt from the moment in which its count gets there.
//!
//! Here is only what has to wait for a time. The count itself is read without rest by the guest, so its processor works it out, from the clock of the machine; and so does it with the values that are said as so much from now on (`TVAL`).
//! What each level may touch is also of the processor. docs/ARM-PROCESSOR.md says how it comes here.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Timer>();

state! {
    pub struct TimerState: "arm-generic-timer", version 1 {
        control: [u32; 7],
        value: [u64; 7],
        /// How far behind the physical count the virtual one is, and the one that a hypervisor shows as physical.
        behind: [u64; 2],
    }
}

/// Each one is a line out, by this number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Physical,
    Virtual,
    Hypervisor,
    Secure,
    HypervisorVirtual,
    SecureHypervisor,
    SecureHypervisorVirtual,
}
impl Which {
    pub const ALL: [Which; COUNT as usize] = [Which::Physical, Which::Virtual, Which::Hypervisor, Which::Secure, Which::HypervisorVirtual, Which::SecureHypervisor, Which::SecureHypervisorVirtual];
    /// The interrupt of the processor that it has in every machine that follows the Base System Architecture, with the 16 that processors send to each other.
    pub fn interrupt(self) -> u16 {
        match self {
            Which::Physical => 30,
            Which::Virtual => 27,
            Which::Hypervisor => 26,
            Which::Secure => 29,
            Which::HypervisorVirtual => 28,
            Which::SecureHypervisor => 20,
            Which::SecureHypervisorVirtual => 19,
        }
    }
}
pub const COUNT: u16 = 7;

/// Where an area goes among the registers of a processor, and how long each one is.
pub const AREAS: [u64; 3] = [at(3, 0, 0), at(4, 0, 0), at(7, 0, 0)];
const LEN: u64 = 0x400;
/// `op0` is 3 and `CRn` 14 in all of them.
const fn at(op1: u64, crm: u64, op2: u64) -> u64 {
    1 << 17 | op1 << 14 | 14 << 10 | crm << 6 | op2 << 3
}

mod control {
    pub const ON: u32 = 1;
    pub const MASKED: u32 = 2;
    /// Only read.
    pub const THERE: u32 = 4;
}

/// How many times it counts in a second.
#[derive(Clone, Copy, Debug)]
pub struct TimerSetup(pub u32);
impl Default for TimerSetup {
    fn default() -> Self {
        TimerSetup(1_000_000_000)
    }
}
impl TimerSetup {
    /// The physical count, as the processor has to work it out.
    pub fn count(self, now: Ns) -> u64 {
        // It fits: it counts once each nanosecond at most.
        (u128::from(now.0) * u128::from(self.0) / u128::from(Ns::SECOND)) as u64
    }
}

enum Register {
    Control(usize),
    Value(usize),
    Behind(usize),
}

fn register(place: Place) -> Option<Register> {
    let (crm, op2) = (place.at >> 6 & 15, place.at >> 3 & 7);
    let which = match (place.area, crm, op2) {
        (1, 0, 3) => return Some(Register::Behind(0)),
        (1, 0, 6) => return Some(Register::Behind(1)),
        (0, 2, _) => Which::Physical,
        (0, 3, _) => Which::Virtual,
        (1, 2, _) => Which::Hypervisor,
        (1, 3, _) => Which::HypervisorVirtual,
        (1, 4, _) => Which::SecureHypervisorVirtual,
        (1, 5, _) => Which::SecureHypervisor,
        (2, 2, _) => Which::Secure,
        _ => return None,
    } as usize;
    match op2 {
        1 => Some(Register::Control(which)),
        2 => Some(Register::Value(which)),
        _ => None,
    }
}

pub struct Timer {
    setup: TimerSetup,
    s: TimerState,
}

impl Timer {
    fn behind(&self, n: usize) -> u64 {
        match n {
            n if n == Which::Virtual as usize => self.s.behind[0],
            n if n == Which::Physical as usize => self.s.behind[1],
            _ => 0,
        }
    }
    /// How many are left until the count gets there, or, if it has, until it goes around and has not.
    fn left(&self, n: usize, count: u64) -> Result<u64, u64> {
        let seen = count.wrapping_sub(self.behind(n));
        match self.s.value[n].checked_sub(seen) {
            Some(left) if left > 0 => Err(left),
            _ => Ok(seen.wrapping_neg()),
        }
    }
    fn look(&self, n: usize, cx: &mut Cx) {
        let control = self.s.control[n];
        if control & control::ON == 0 {
            cx.set(n as u16, false);
            return cx.wake(n as u16, None);
        }
        let count = self.setup.count(cx.now());
        let left = self.left(n, count);
        cx.set(n as u16, left.is_ok() && control & control::MASKED == 0);
        let at = Some(left.unwrap_or_else(|left| left)).filter(|left| *left > 0).and_then(|left| {
            let nanos = (u128::from(count) + u128::from(left)) * u128::from(Ns::SECOND);
            u64::try_from(nanos.div_ceil(self.setup.0.into())).ok()
        });
        cx.wake(n as u16, at.map(Ns));
    }
    fn look_all(&self, cx: &mut Cx) {
        (0..COUNT.into()).for_each(|n| self.look(n, cx));
    }
}

fn new_state() -> TimerState {
    TimerState { control: [0; 7], value: [0; 7], behind: [0; 2] }
}

impl Device for Timer {
    const NAME: &'static str = "arm-generic-timer";
    type Setup = TimerSetup;
    type State = TimerState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "cntfrq", kind: "number", about: "how many times it counts in a second, 1000000000 at most" }];
    fn setup(options: &Options) -> Result<TimerSetup, Refused> {
        Ok(options.fitting("cntfrq")?.map_or_else(TimerSetup::default, TimerSetup))
    }
    fn new(setup: TimerSetup) -> Result<Self, Refused> {
        if setup.0 == 0 || u64::from(setup.0) > Ns::SECOND {
            return Err(Refused::new(format!("cntfrq is {}, and it has to be from 1 to 1000000000", setup.0)));
        }
        Ok(Timer { setup, s: new_state() })
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, LEN).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight);
        Shape { areas: vec![area("timers"), area("timers of the hypervisor"), area("secure timer")], lines_in: vec![], lines_out: vec![Lines { name: "timer", first: 0, count: COUNT }] }
    }
    fn state(&mut self) -> &mut TimerState {
        &mut self.s
    }
    fn check(&self, s: &TimerState) -> Result<(), Refused> {
        if s.control.iter().all(|c| c & !(control::ON | control::MASKED) == 0) { Ok(()) } else { Err(Refused::new("its control has bits that it does not have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look_all(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = new_state();
        self.look_all(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match register(place) {
            Some(Register::Control(n)) => {
                let on = self.s.control[n];
                let there = on & control::ON != 0 && self.left(n, self.setup.count(cx.now())).is_ok();
                u64::from(on | if there { control::THERE } else { 0 })
            }
            Some(Register::Value(n)) => self.s.value[n],
            Some(Register::Behind(n)) => self.s.behind[n],
            None => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match register(place) {
            Some(Register::Control(n)) => self.s.control[n] = value as u32 & (control::ON | control::MASKED),
            Some(Register::Value(n)) => self.s.value[n] = value,
            Some(Register::Behind(n)) => self.s.behind[n] = value,
            None => return,
        }
        self.look_all(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        if timer < COUNT {
            self.look(timer.into(), cx);
        }
    }
}
