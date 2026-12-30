// Spec: docs/engine-specs/arm-timer.md
// Public: ARM DDI 0271, ARM Dual-Timer Module (SP804) Technical Reference Manual
//! Two clocks that count down, with one line for both.
//!
//! **A clock wakes only to interrupt**: one that has already arrived has nothing more to say until it is cleared, however short its time is.
use crate::pl011::identity;
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Timers>();

mod control {
    pub const ONCE: u32 = 1;
    /// Of 32 bits, and not of 16.
    pub const WIDE: u32 = 1 << 1;
    pub const DIVIDER: u32 = 3 << 2;
    pub const INTERRUPTS: u32 = 1 << 5;
    pub const PERIODIC: u32 = 1 << 6;
    pub const ON: u32 = 1 << 7;
}

state! {
    pub struct Clock: "arm_timer", version 1 {
        control: u32,
        load: u32,
        arrived: bool,
        /// It was so much at `since`, or it is, if it does not count.
        count: u64,
        since: Option<Ns>,
    }
}
state! {
    pub struct TimersState: "sp804", version 1 {
        clocks: [Clock; 2],
    }
}
const NEW: Clock = Clock { control: control::INTERRUPTS, load: 0, arrived: false, count: 0xffff_ffff, since: None };
const SECOND: u128 = 1_000_000_000;

impl Clock {
    fn divider(&self) -> u32 {
        // The last one is not defined.
        [1, 16, 256, 1][(self.control & control::DIVIDER) as usize >> 2]
    }
    fn ticks(&self, ns: u64, frequency: u32) -> u64 {
        (u128::from(ns) * u128::from(frequency) / (SECOND * u128::from(self.divider()))) as u64
    }
    /// How long so many take, and no less.
    fn long(&self, ticks: u64, frequency: u32) -> u64 {
        u64::try_from((u128::from(ticks) * SECOND * u128::from(self.divider())).div_ceil(frequency.into())).unwrap_or(u64::MAX)
    }
    fn mask(&self) -> u32 {
        if self.control & control::WIDE != 0 { u32::MAX } else { 0xffff }
    }
    /// How much it counts in each round after the first.
    fn round(&self) -> u64 {
        if self.control & control::PERIODIC != 0 { u64::from(self.load & self.mask()).max(1) } else { u64::from(self.mask()) + 1 }
    }
    /// Brings it up to now.
    fn settle(&mut self, now: Ns, frequency: u32) {
        let Some(since) = self.since else { return };
        let gone = self.ticks(now.since(since), frequency);
        if gone < self.count {
            return;
        }
        self.arrived = true;
        if self.control & control::ONCE != 0 {
            (self.count, self.since) = (0, None);
            return;
        }
        let round = self.round();
        self.count = round - (gone - self.count) % round;
        self.since = Some(since.after(self.long(gone, frequency)));
    }
    /// It has to be settled.
    fn value(&self, now: Ns, frequency: u32) -> u64 {
        self.since.map_or(self.count, |since| self.count.saturating_sub(self.ticks(now.since(since), frequency)))
    }
    fn next(&self, frequency: u32) -> Option<Ns> {
        if self.arrived || self.control & control::INTERRUPTS == 0 { None } else { Some(self.since?.after(self.long(self.count, frequency))) }
    }
    fn is_high(&self) -> bool {
        self.arrived && self.control & control::INTERRUPTS != 0
    }
    fn read(&self, at: u64, now: Ns, frequency: u32) -> u32 {
        match at {
            0 | 0x18 => self.load,
            4 => self.value(now, frequency) as u32 & self.mask(),
            8 => self.control,
            0x10 => self.arrived.into(),
            0x14 => self.is_high().into(),
            _ => 0,
        }
    }
    fn write(&mut self, at: u64, value: u32, now: Ns, frequency: u32) {
        match at {
            0 => {
                (self.load, self.count) = (value, (value & self.mask()).into());
                self.since = self.since.map(|_| now).or(self.goes().then_some(now));
            }
            8 => {
                let count = self.value(now, frequency);
                self.control = value & 0xff;
                // In the free mode the first round is a whole one.
                let begins = self.since.is_none() && self.goes() && value & (control::PERIODIC | control::ONCE) == 0;
                self.count = if begins { self.round() } else { count };
                self.since = self.goes().then_some(now);
            }
            0xc => self.arrived = false,
            // For the next round.
            0x18 => self.load = value,
            _ => {}
        }
    }
    fn goes(&self) -> bool {
        self.control & control::ON != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// In Hz.
    pub frequencies: [u32; 2],
}
impl Default for Setup {
    fn default() -> Self {
        Setup { frequencies: [1_000_000; 2] }
    }
}
pub struct Timers {
    setup: Setup,
    s: TimersState,
}

impl Timers {
    fn settle(&mut self, cx: &mut Cx) -> Ns {
        let now = cx.now();
        self.s.clocks.iter_mut().zip(self.setup.frequencies).for_each(|(c, f)| c.settle(now, f));
        now
    }
    fn hold(&self, cx: &mut Cx) {
        cx.set(0, self.s.clocks.iter().any(Clock::is_high));
        cx.wake(0, self.s.clocks.iter().zip(self.setup.frequencies).filter_map(|(c, f)| c.next(f)).min());
    }
}

impl Device for Timers {
    const NAME: &'static str = "sp804";
    type Setup = Setup;
    type State = TimersState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "freq0", kind: "number", about: "how quick the first one goes, in Hz; 1 MHz if nothing is said" }, Opt { name: "freq1", kind: "number", about: "the same of the second one" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let usual = Setup::default().frequencies;
        Ok(Setup { frequencies: [options.fitting("freq0")?.unwrap_or(usual[0]), options.fitting("freq1")?.unwrap_or(usual[1])] })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.frequencies.contains(&0) {
            return Err(Refused::new("sp804: a clock of 0 Hz does not go"));
        }
        Ok(Timers { setup, s: TimersState { clocks: [NEW; 2] } })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("sp804", 0x1000).works(Size::Four, Size::Four);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut TimersState {
        &mut self.s
    }
    fn check(&self, s: &TimersState) -> Result<(), Refused> {
        let good = |c: &Clock| c.count <= 1 << 32 && (c.since.is_none() || c.goes());
        if s.clocks.iter().all(good) { Ok(()) } else { Err(Refused::new("sp804: a clock counts more than it can")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.settle(cx);
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.clocks = [NEW; 2];
        self.hold(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.settle(cx);
        self.hold(cx);
    }
    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let now = self.settle(cx);
        self.hold(cx);
        match place.at {
            0..0x40 => {
                let n = (place.at / 0x20) as usize;
                self.s.clocks[n].read(place.at % 0x20, now, self.setup.frequencies[n]).into()
            }
            at => identity(at, [4, 0x18, 0x14, 0]),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let now = self.settle(cx);
        if place.at < 0x40 {
            let n = (place.at / 0x20) as usize;
            self.s.clocks[n].write(place.at % 0x20, value as u32, now, self.setup.frequencies[n]);
            // A 0 is there at once.
            self.settle(cx);
        }
        self.hold(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Timers>(&Setup::default());
        assert!(Timers::new(Setup { frequencies: [1, 0] }).is_err());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Timers>(&Setup::default(), &[include_str!("states/1.hex")]);
    }

    struct Bench(Arc<Machine>, Arc<Slot>);
    impl Bench {
        fn new() -> Bench {
            let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
            let slot = machine.add("t", Made::of::<Timers>(Setup::default()).unwrap()).unwrap();
            machine.place(&slot, 0, Some((Space::MEMORY, 0)));
            machine.reset_all(Reset::On);
            Bench(machine, slot)
        }
        fn set(&self, at: u64, value: u32) {
            self.0.door().write(Space::MEMORY, at, &value.to_le_bytes());
        }
        fn get(&self, at: u64) -> u32 {
            let mut b = [0; 4];
            self.0.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        }
        fn wait(&self, us: u64) {
            self.0.step(self.0.clock.now().after(1000 * us)).unwrap();
        }
        fn high(&self) -> bool {
            self.1.holds().0[0]
        }
    }

    #[test]
    fn each_way_of_counting() {
        let b = Bench::new();
        assert_eq!((b.get(4), b.get(8), b.get(0x28), b.get(0xfe0), b.get(0xff0)), (0xffff, 0x20, 0x20, 4, 0xd));
        // Again and again.
        b.set(0, 100);
        b.set(8, 0xe2);
        b.wait(99);
        assert_eq!((b.get(4), b.high()), (1, false));
        b.wait(1);
        assert_eq!((b.get(4), b.get(0x10), b.get(0x14), b.high()), (100, 1, 1, true));
        b.set(0xc, 0);
        assert!(!b.high());
        // What is asked for the next round.
        b.set(0x18, 50);
        b.wait(100);
        assert_eq!((b.get(0), b.get(4), b.high()), (50, 50, true));
        b.set(8, 0);
        // Once, the second one, by 16, and quietly.
        b.set(0x20, 3);
        b.set(0x28, 0x87);
        b.wait(47);
        assert_eq!((b.get(0x24), b.get(0x30)), (1, 0));
        b.wait(1000);
        assert_eq!((b.get(0x24), b.get(0x30), b.get(0x34)), (0, 1, 0));
        // Free, of 16 bits.
        b.set(0xc, 0);
        b.set(0, 5);
        b.set(8, 0xa0);
        b.wait(65535);
        assert_eq!((b.get(4), b.high()), (1, false));
        b.wait(1);
        assert_eq!((b.get(4), b.high()), (0, true));
    }

    /// Rule 13: a clock of nothing does not hold the machine, nor one that nobody has looked at for years.
    #[test]
    fn a_time_of_nothing_ends() {
        let b = Bench::new();
        b.set(8, 0xe2);
        b.set(0x28, 0xe3);
        b.set(0x20, 0);
        assert!(b.high());
        b.wait(1 << 40);
        b.set(0xc, 0);
        b.wait(1);
        assert_eq!((b.get(0x10), b.get(0x30)), (1, 1));
    }
}
