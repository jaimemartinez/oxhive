// Spec: docs/engine-specs/arm-npcm.md
//! Five clocks that count down and a watchdog, as the management controllers of Nuvoton have them three times.
//!
//! **A clock wakes only to interrupt.** Whether it has arrived is worked out when somebody looks, and one whose bit is already set has nothing more to say until it is cleared: a guest that asks for a very short
//! time over and over is not called more often than it answers.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Timers>();

const CLOCKS: usize = 5;
/// The timer of the watchdog, after those of the clocks. Its line too.
const DOG: u16 = CLOCKS as u16;
/// The line by which the watchdog asks for the reset.
pub const RESET: u16 = DOG + 1;
/// How quick they are is said here: `data`, in Hz.
pub const FREQUENCY: u16 = 0;

mod control {
    pub const ON: u32 = 1 << 30;
    pub const INTERRUPT: u32 = 1 << 29;
    pub const PERIODIC: u32 = 1 << 27;
    pub const AGAIN: u32 = 1 << 26;
    pub const COUNTS: u32 = 1 << 25;
    pub const DIVIDER: u32 = 0xff;
    /// Those that are kept as they are written.
    pub const KEPT: u32 = !(AGAIN | COUNTS | 0x01ff_ff00);
}
mod dog {
    pub const ON: u32 = 1 << 7;
    pub const INTERRUPT: u32 = 1 << 6;
    pub const ARRIVED: u32 = 1 << 3;
    pub const DID_RESET: u32 = 1 << 2;
    pub const MAY_RESET: u32 = 1 << 1;
    pub const AGAIN: u32 = 1;
    pub const KEPT: u32 = 0xef2;
    pub const NEW: u32 = 0x400;
    /// From the arrival to the reset.
    pub const GRACE: u64 = 1024;
}

state! {
    /// So much is left of a count, and since when it goes down.
    pub struct Count: "npcm7xx-count", version 1 {
        left: u64,
        /// How many ns had gone by since then, when it was last stopped.
        part: u64,
        since: Option<Ns>,
    }
}
state! {
    pub struct Counter: "npcm7xx-counter", version 1 {
        control: u32,
        start: u32,
        count: Count,
    }
}
state! {
    pub struct TimersState: "npcm7xx-timer", version 1 {
        clocks: [Counter; 5],
        /// Those that have arrived.
        arrived: u8,
        dog: u32,
        /// Until it arrives, and then until it resets.
        dog_count: Count,
        /// What the frequency is divided by in that count: what is chosen later is for the next one.
        dog_by: u32,
        /// It has arrived, and what is counted is what is left until the reset.
        grace: bool,
        /// In Hz. It is of the block of the clocks, and no reset of this one changes it.
        frequency: u32,
    }
}

/// How many ticks go by in a second: a frequency, and what it is divided by.
#[derive(Clone, Copy)]
struct Rate(u64, u64);
impl Rate {
    /// Those that have begun: only whole ones count as left.
    fn ticks(self, ns: u64) -> u64 {
        let all = (u128::from(ns) * u128::from(self.0)).div_ceil(u128::from(self.1) * u128::from(Ns::SECOND));
        all.min(u64::MAX.into()) as u64
    }
    /// After so many ns that many ticks have gone by, and not one before. `None`: never.
    fn ns(self, ticks: u64) -> Option<u64> {
        let all = (u128::from(ticks) * u128::from(self.1) * u128::from(Ns::SECOND)).checked_add(u128::from(self.0).checked_sub(1)?)?;
        Some((all / u128::from(self.0)).min(u64::MAX.into()) as u64)
    }
}

impl Count {
    fn of(ticks: u64) -> Count {
        Count { left: ticks, part: 0, since: None }
    }
    /// How many ns have gone by since `left` was so.
    fn gone(&self, now: Ns) -> u64 {
        self.part.saturating_add(self.since.map_or(0, |s| now.since(s)))
    }
    fn left(&self, rate: Rate, now: Ns) -> u64 {
        self.left.saturating_sub(rate.ticks(self.gone(now)))
    }
    /// When nothing will be left.
    fn end(&self, rate: Rate) -> Option<Ns> {
        let whole = rate.ns(self.left)?;
        Some(self.since?.after(whole.saturating_sub(self.part)))
    }
    fn stop(&mut self, now: Ns) {
        self.part = self.gone(now);
        self.since = None;
    }
    /// It goes on at another rate, from the number that is read now.
    fn change(&mut self, old: Rate, now: Ns) {
        *self = Count { left: self.left(old, now), part: 0, since: self.since.map(|_| now) };
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// Until somebody says another one.
    pub frequency: u32,
}

pub struct Timers {
    s: TimersState,
}

fn new_state(frequency: u32) -> TimersState {
    let clocks = std::array::from_fn(|_| Counter { control: 5, start: 0, count: Count::of(0) });
    let mut s = TimersState { clocks, arrived: 0, dog: dog::NEW, dog_count: Count::of(0), dog_by: 1, grace: false, frequency };
    s.load_dog(s.dog_time());
    s
}

impl TimersState {
    fn rate(&self, n: usize) -> Rate {
        Rate(self.frequency.into(), u64::from(self.clocks[n].control & control::DIVIDER) + 1)
    }
    fn dog_rate(&self) -> Rate {
        Rate(self.frequency.into(), self.dog_by.into())
    }
    fn load_dog(&mut self, ticks: u64) {
        self.dog_by = [1, 256, 2048, 65536][(self.dog >> 10 & 3) as usize];
        self.dog_count = Count::of(ticks);
    }
    fn dog_time(&self) -> u64 {
        1 << (14 + 2 * (self.dog >> 4 & 3))
    }
}

impl Timers {
    /// Brings a clock up to now.
    fn settle(&mut self, n: usize, now: Ns) {
        let rate = self.s.rate(n);
        let c = &mut self.s.clocks[n];
        let Some(end) = c.count.end(rate).filter(|end| *end <= now) else { return };
        self.s.arrived |= 1 << n;
        if c.control & control::PERIODIC == 0 {
            c.control &= !control::ON;
            c.count = Count::of(c.start.into());
            return;
        }
        // Many rounds may have gone by.
        let round = rate.ns(c.start.into()).unwrap_or(0);
        let past = now.since(end).checked_rem(round).unwrap_or(0);
        c.count = Count { left: c.start.into(), part: past, since: Some(now) };
    }
    /// Whether it asks for the reset now.
    fn settle_dog(&mut self, now: Ns) -> bool {
        // The time, the grace, and once more if it was cleared meanwhile.
        for _ in 0..3 {
            let Some(end) = self.s.dog_count.end(self.s.dog_rate()).filter(|end| *end <= now) else { break };
            if self.s.grace && self.s.dog & dog::ARRIVED != 0 {
                self.s.dog_count = Count::of(0);
                let resets = self.s.dog & dog::MAY_RESET != 0;
                self.s.dog |= if resets { dog::DID_RESET } else { 0 };
                return resets;
            }
            self.s.dog |= dog::ARRIVED;
            self.s.grace = true;
            self.s.load_dog(dog::GRACE);
            self.s.dog_count.since = Some(end);
        }
        false
    }
    /// The lines and the timers, as the registers say.
    fn hold(&mut self, cx: &mut Cx) {
        for n in 0..CLOCKS {
            let c = &self.s.clocks[n];
            let (asks, arrived) = (c.control & control::INTERRUPT != 0, self.s.arrived >> n & 1 != 0);
            cx.set(n as u16, asks && arrived);
            cx.wake(n as u16, if asks && !arrived { c.count.end(self.s.rate(n)) } else { None });
        }
        let d = self.s.dog;
        cx.set(DOG, d & dog::INTERRUPT != 0 && d & dog::ARRIVED != 0);
        cx.wake(DOG, self.s.dog_count.end(self.s.dog_rate()));
    }
    fn settle_all(&mut self, cx: &mut Cx) -> Ns {
        let now = cx.now();
        (0..CLOCKS).for_each(|n| self.settle(n, now));
        if self.settle_dog(now) {
            cx.set(RESET, true);
            cx.set(RESET, false);
        }
        now
    }

    fn set_control(&mut self, n: usize, value: u32, now: Ns) {
        let old = self.s.rate(n);
        let c = &mut self.s.clocks[n];
        c.control = value & control::KEPT;
        if value & control::AGAIN != 0 {
            c.control &= !control::ON;
            c.count = Count::of(c.start.into());
        }
        let on = c.control & control::ON != 0;
        let rate = self.s.rate(n);
        let count = &mut self.s.clocks[n].count;
        if old.1 != rate.1 {
            count.change(old, now);
        }
        match (on, count.since) {
            (true, None) => count.since = Some(now),
            (false, Some(_)) => count.stop(now),
            _ => {}
        }
    }
    fn set_dog(&mut self, value: u32, now: Ns) {
        let old = self.s.dog;
        let stays = old & (dog::ARRIVED | dog::DID_RESET) & !value;
        self.s.dog = value & dog::KEPT | stays;
        if value & dog::AGAIN != 0 {
            self.s.load_dog(self.s.dog_time());
            self.s.grace = false;
        }
        let runs = value & dog::ON != 0 && self.s.dog_count.left > 0;
        match (runs, self.s.dog_count.since) {
            (true, None) => self.s.dog_count.since = Some(now),
            (false, Some(_)) => self.s.dog_count.stop(now),
            _ => {}
        }
    }
}

enum Register {
    Control(usize),
    Start(usize),
    Value(usize),
    Arrived,
    Dog,
    Nobody,
}
fn register(at: u64) -> Register {
    use Register::*;
    match at {
        0x00 => Control(0),
        0x04 => Control(1),
        0x20 => Control(2),
        0x24 => Control(3),
        0x40 => Control(4),
        0x08 => Start(0),
        0x0c => Start(1),
        0x28 => Start(2),
        0x2c => Start(3),
        0x48 => Start(4),
        0x10 => Value(0),
        0x14 => Value(1),
        0x30 => Value(2),
        0x34 => Value(3),
        0x50 => Value(4),
        0x18 => Arrived,
        0x1c => Dog,
        _ => Nobody,
    }
}

impl Device for Timers {
    const NAME: &'static str = "npcm7xx-timer";
    type Setup = Setup;
    type State = TimersState;
    /// How quick it goes, and that it was its watchdog that did the reset.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[Opt { name: "frequency", kind: "number", about: "how quick its clocks are at the start, in Hz" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { frequency: options.fitting("frequency")?.unwrap_or(25_000_000) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Timers { s: new_state(setup.frequency) })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("npcm7xx-timer", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "clock", first: FREQUENCY, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: DOG + 1 }, Lines { name: "npcm7xx-clk-watchdog-reset-gpio-out", first: RESET, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut TimersState {
        &mut self.s
    }

    fn check(&self, s: &TimersState) -> Result<(), Refused> {
        let clocks = s.clocks.iter().all(|c| c.control & !control::KEPT == 0 && (c.control & control::ON != 0) == c.count.since.is_some() && c.count.left <= u32::MAX.into());
        let dog = s.dog & !(dog::KEPT | dog::ARRIVED | dog::DID_RESET) == 0 && s.dog_count.left <= 1 << 20 && [1, 256, 2048, 65536].contains(&s.dog_by);
        if clocks && dog && s.arrived >> CLOCKS == 0 { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let stays = if why == Reset::On { 0 } else { self.s.dog & dog::DID_RESET };
        self.s = new_state(self.s.frequency);
        self.s.dog |= stays;
        self.hold(cx);
    }

    fn message(&mut self, _line: u16, _at: u64, hertz: u64, cx: &mut Cx) {
        let now = self.settle_all(cx);
        let old: [Rate; CLOCKS] = std::array::from_fn(|n| self.s.rate(n));
        let old_dog = self.s.dog_rate();
        self.s.frequency = hertz.min(u32::MAX.into()) as u32;
        for (c, old) in self.s.clocks.iter_mut().zip(old) {
            c.count.change(old, now);
        }
        self.s.dog_count.change(old_dog, now);
        self.hold(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let now = self.settle_all(cx);
        self.hold(cx);
        let s = &self.s;
        let value = match register(place.at) {
            Register::Control(n) => {
                let c = s.clocks[n].control;
                c | if c & control::ON != 0 { control::COUNTS } else { 0 }
            }
            Register::Start(n) => s.clocks[n].start,
            Register::Value(n) => s.clocks[n].count.left(s.rate(n), now) as u32,
            Register::Arrived => s.arrived.into(),
            Register::Dog => s.dog,
            Register::Nobody => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let now = self.settle_all(cx);
        let value = value as u32;
        match register(place.at) {
            Register::Control(n) => self.set_control(n, value, now),
            Register::Start(n) => {
                let c = &mut self.s.clocks[n];
                c.start = value;
                c.count = Count { left: value.into(), part: 0, since: c.count.since.map(|_| now) };
            }
            Register::Arrived => self.s.arrived &= !(value as u8),
            Register::Dog => self.set_dog(value, now),
            Register::Value(_) | Register::Nobody => {}
        }
        // One that has nothing left has already arrived.
        self.settle_all(cx);
        self.hold(cx);
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.settle_all(cx);
        self.hold(cx);
    }
}
