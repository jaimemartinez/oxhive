// Spec: docs/engine-specs/arm-timer.md
// Public: ARM DDI 0407, Cortex-A9 MPCore Technical Reference Manual, chapter 4
//! The clock that each processor of a Cortex-A9 or of an ARM11 MPCore has for itself, and also its watchdog, that is another one and never bites.
//!
//! Its first area is that of whoever is no processor, that sees what processor 0 sees; then there is one for each processor, that its board puts where that one looks.
//!
//! **A clock wakes only to interrupt**: one whose state is already set has nothing more to say until it is cleared, however short its time is.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Timers>();

/// How long a tick is, before it is divided.
const TICK: u64 = 10;

mod control {
    pub const ON: u32 = 1;
    pub const PERIODIC: u32 = 2;
    pub const INTERRUPTS: u32 = 4;
    pub const DIVIDER: u32 = 0xff00;
}

state! {
    pub struct Clock: "arm_mptimer_timerblock", version 1 {
        load: u32,
        control: u32,
        arrived: bool,
        /// It was so much at `since`, or it is, if it does not count.
        count: u32,
        since: Option<Ns>,
        /// It has arrived at 0, that lasts a tick before it begins again.
        held: bool,
    }
}
state! {
    pub struct TimersState: "arm_mptimer", version 1 {
        clocks: Vec<Clock>,
    }
}

const NEW: Clock = Clock { load: 0, control: 0, arrived: false, count: 0, since: None, held: false };

impl Clock {
    fn on(&self) -> bool {
        self.control & control::ON != 0
    }
    fn periodic(&self) -> bool {
        self.control & control::PERIODIC != 0
    }
    fn divided(&self) -> bool {
        self.control & control::DIVIDER != 0
    }
    fn tick(&self) -> u64 {
        TICK * (u64::from(self.control >> 8 & 0xff) + 1)
    }
    /// What is read. It has to be settled.
    fn count(&self, now: Ns) -> u32 {
        match self.since {
            _ if self.held => 0,
            // No more than it was, so it fits.
            Some(since) => u64::from(self.count).saturating_sub(now.since(since) / self.tick()) as u32,
            None => self.count,
        }
    }
    fn stop(&mut self, count: u32) {
        (self.count, self.since, self.held) = (count, None, false);
    }
    /// It counts from there on. A 0 is something only if it is divided: then it lasts a tick.
    fn start(&mut self, count: u32, now: Ns) {
        let count = if count == 0 && !self.divided() && self.periodic() { self.load } else { count };
        self.stop(count);
        if count != 0 || self.divided() {
            self.since = Some(now);
        }
    }
    /// How long after `since` it arrives. One that begins at 0 does so after a tick.
    fn arrives(&self) -> u64 {
        u64::from(self.count.max(1)) * self.tick()
    }
    /// Brings it up to now.
    fn settle(&mut self, now: Ns) {
        let Some(since) = self.since else { return };
        let (tick, gone, arrives) = (self.tick(), now.since(since), self.arrives());
        if gone < arrives {
            return;
        }
        self.arrived |= !self.held;
        if !self.periodic() {
            return self.stop(0);
        }
        if self.load == 0 {
            if !self.divided() {
                return self.stop(0);
            }
            // Once in each tick.
            (self.count, self.since, self.held) = (0, Some(since.after(arrives + (gone - arrives) / tick * tick)), false);
            return;
        }
        let again = if self.count == 0 { tick } else { arrives + tick };
        if gone < again {
            self.held = true;
            return;
        }
        // Many rounds may have gone by.
        let round = (u64::from(self.load) + 1) * tick;
        let rounds = (gone - again) / round;
        let begins = again + rounds * round;
        self.count = self.load;
        self.held = gone - begins >= self.arrives();
        self.arrived |= rounds > 0 || self.held;
        self.since = Some(since.after(begins));
    }
    /// When it will interrupt, if it will.
    fn next(&self) -> Option<Ns> {
        if self.arrived || self.control & control::INTERRUPTS == 0 {
            return None;
        }
        // While it is held, what comes is a whole round after the tick of the 0.
        let more = if self.held { (1 + u64::from(self.load)) * self.tick() } else { 0 };
        Some(self.since?.after(self.arrives() + more))
    }

    fn read(&self, at: u64, now: Ns) -> u32 {
        match at {
            0x0 => self.load,
            0x4 => self.count(now),
            0x8 => self.control,
            0xc => self.arrived.into(),
            _ => 0,
        }
    }
    fn write(&mut self, at: u64, value: u32, now: Ns) {
        match at {
            0x0 | 0x4 => {
                if at == 0 {
                    self.load = value;
                }
                if self.on() { self.start(value, now) } else { self.stop(value) }
            }
            0x8 => {
                let count = self.count(now);
                let changed = (self.control ^ value) & (control::ON | control::PERIODIC | control::DIVIDER) != 0;
                self.control = value;
                if !self.on() {
                    self.stop(count);
                } else if changed || self.since.is_none() {
                    self.start(count, now);
                }
            }
            0xc if value & 1 != 0 => self.arrived = false,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub cpus: u8,
}
pub struct Timers {
    setup: Setup,
    s: TimersState,
}

impl Timers {
    fn settle(&mut self, cx: &mut Cx) -> Ns {
        let now = cx.now();
        self.s.clocks.iter_mut().for_each(|c| c.settle(now));
        now
    }
    fn hold(&self, cx: &mut Cx) {
        for (n, c) in (0..).zip(&self.s.clocks) {
            cx.set(n, c.arrived && c.control & control::INTERRUPTS != 0);
            cx.wake(n, c.next());
        }
    }
}

impl Device for Timers {
    const NAME: &'static str = "arm_mptimer";
    type Setup = Setup;
    type State = TimersState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-cpu", kind: "number", about: "how many processors there are, from 1 to 4" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { cpus: options.fitting("num-cpu")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !(1..=4).contains(&setup.cpus) {
            return Err(Refused::new("num-cpu must be between 1 and 4"));
        }
        Ok(Timers { setup, s: TimersState { clocks: vec![NEW; setup.cpus.into()] } })
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, 0x20).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        let mut areas = vec![area("arm_mptimer_timer")];
        areas.extend((0..self.setup.cpus).map(|_| area("arm_mptimer_timerblock")));
        Shape { areas, lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: self.setup.cpus.into() }] }
    }
    fn state(&mut self) -> &mut TimersState {
        &mut self.s
    }
    fn check(&self, s: &TimersState) -> Result<(), Refused> {
        let good = |c: &Clock| !c.held || c.since.is_some() && c.periodic() && c.load != 0 && c.count != 0;
        if s.clocks.len() == usize::from(self.setup.cpus) && s.clocks.iter().all(good) { Ok(()) } else { Err(Refused::new("it is not of so many processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.settle(cx);
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.clocks.fill(NEW);
        self.hold(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let now = self.settle(cx);
        let value = self.s.clocks[usize::from(place.area.saturating_sub(1))].read(place.at, now);
        self.hold(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let now = self.settle(cx);
        self.s.clocks[usize::from(place.area.saturating_sub(1))].write(place.at, value as u32, now);
        self.hold(cx);
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.settle(cx);
        self.hold(cx);
    }
}
