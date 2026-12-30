// Spec: docs/engine-specs/arm-timer.md
// Public: ARM DDI 0407, Cortex-A9 MPCore Technical Reference Manual, chapter 4
//! The count of 64 bits that the processors of a Cortex-A9 share, and for each of them a number to compare it with.
//!
//! Its first area is that of whoever is no processor, that sees what processor 0 sees; then there is one for each processor, that its board puts where that one looks.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Count>();

/// How long a tick is, before it is divided.
const TICK: u64 = 10;

mod control {
    pub const ON: u32 = 1;
    /// Those of each processor.
    pub const COMPARES: u32 = 2;
    pub const INTERRUPTS: u32 = 4;
    pub const STEPS: u32 = 8;
    pub const OWN: u32 = COMPARES | INTERRUPTS | STEPS;
    pub const COMMON: u32 = 0xff01;
}

state! {
    pub struct Compare: "a9-global-timer-cpu", version 1 {
        control: u32,
        arrived: bool,
        compare: u64,
        step: u32,
    }
}
state! {
    pub struct CountState: "arm.cortex-a9-global-timer", version 1 {
        control: u32,
        /// It was so much at `since`, or it is, if it is off.
        count: u64,
        since: Ns,
        each: Vec<Compare>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub cpus: u8,
}
pub struct Count {
    setup: Setup,
    s: CountState,
}

fn new_state(cpus: u8) -> CountState {
    CountState { control: 0, count: 0, since: Ns(0), each: (0..cpus).map(|_| Compare { control: 0, arrived: false, compare: 0, step: 0 }).collect() }
}

impl CountState {
    fn tick(&self) -> u64 {
        TICK * (u64::from(self.control >> 8 & 0xff) + 1)
    }
    fn on(&self) -> bool {
        self.control & control::ON != 0
    }
    fn count(&self, now: Ns) -> u64 {
        if self.on() { self.count.wrapping_add(now.since(self.since) / self.tick()) } else { self.count }
    }
    /// It goes on from the number that is read now.
    fn begin(&mut self, now: Ns) {
        (self.count, self.since) = (self.count(now), now);
    }
}

impl Count {
    /// Brings the comparisons up to now, and says when the next one is.
    fn settle(&mut self, cx: &mut Cx) {
        let now = cx.now();
        let (on, count, tick) = (self.s.on(), self.s.count(now), self.s.tick());
        let (first, since) = (self.s.count, self.s.since);
        for (n, c) in (0..).zip(&mut self.s.each) {
            let looks = on && c.control & control::COMPARES != 0;
            if looks && count > c.compare {
                c.arrived = true;
                if c.control & control::STEPS != 0 && c.step != 0 {
                    // As many steps as it takes.
                    let steps = (count - c.compare).div_ceil(c.step.into());
                    c.compare = c.compare.saturating_add(steps.saturating_mul(c.step.into()));
                }
            }
            let interrupts = c.control & control::INTERRUPTS != 0;
            cx.set(n, c.arrived && interrupts);
            // Who does not interrupt is worked out when somebody looks.
            let wakes = looks && interrupts && !c.arrived;
            let ticks = (c.compare.wrapping_sub(first)).checked_add(1).filter(|_| wakes);
            cx.wake(n, ticks.and_then(|t| t.checked_mul(tick)).and_then(|ns| since.0.checked_add(ns)).map(Ns));
        }
    }
}

impl Device for Count {
    const NAME: &'static str = "arm.cortex-a9-global-timer";
    type Setup = Setup;
    type State = CountState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-cpu", kind: "number", about: "how many processors there are, from 1 to 4" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { cpus: options.fitting("num-cpu")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !(1..=4).contains(&setup.cpus) {
            return Err(Refused::new("a9_globaltimer: num-cpu must be between 1 and 4"));
        }
        Ok(Count { setup, s: new_state(setup.cpus) })
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, 0x20).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape { areas: (0..=self.setup.cpus).map(|n| area(if n == 0 { "a9gtimer shared" } else { "a9gtimer per cpu" })).collect(), lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: self.setup.cpus.into() }] }
    }
    fn state(&mut self) -> &mut CountState {
        &mut self.s
    }
    fn check(&self, s: &CountState) -> Result<(), Refused> {
        if s.each.len() == usize::from(self.setup.cpus) { Ok(()) } else { Err(Refused::new("it is not of so many processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.settle(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = new_state(self.setup.cpus);
        self.settle(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        self.settle(cx);
        let count = self.s.count(cx.now());
        let c = &self.s.each[usize::from(place.area.saturating_sub(1))];
        match place.at {
            0x00 => count & 0xffff_ffff,
            0x04 => count >> 32,
            0x08 => (self.s.control | c.control).into(),
            0x0c => c.arrived.into(),
            0x10 => c.compare & 0xffff_ffff,
            0x14 => c.compare >> 32,
            0x18 => c.step.into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.settle(cx);
        let now = cx.now();
        // One half of a number of 64 bits.
        let half = |old: u64| if place.at & 4 == 0 { old & !0xffff_ffff | value } else { old & 0xffff_ffff | value << 32 };
        let c = &mut self.s.each[usize::from(place.area.saturating_sub(1))];
        match place.at {
            0x00 | 0x04 if !self.s.on() => self.s.count = half(self.s.count),
            0x08 => {
                c.control = value as u32 & control::OWN;
                let common = value as u32 & control::COMMON;
                if common != self.s.control {
                    self.s.begin(now);
                    self.s.control = common;
                }
            }
            0x0c if value & 1 != 0 => c.arrived = false,
            0x10 | 0x14 => c.compare = half(c.compare),
            0x18 => c.step = value as u32,
            _ => {}
        }
        self.settle(cx);
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.settle(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Count>(&Setup { cpus: 1 });
        trial::laws::<Count>(&Setup { cpus: 4 });
        assert!([0, 5].iter().all(|cpus| Count::new(Setup { cpus: *cpus }).is_err()));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Count>(&Setup { cpus: 1 }, &[include_str!("states/1.hex")]);
    }

    struct Chip {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
        door: Door,
    }
    impl Chip {
        fn set(&mut self, cpu: u64, at: u64, value: u32) {
            self.door.write(Space::MEMORY, 0x100 * (cpu + 1) + at, &value.to_le_bytes());
        }
        fn get(&mut self, cpu: u64, at: u64) -> u32 {
            let mut b = [0xee; 4];
            self.door.read(Space::MEMORY, 0x100 * (cpu + 1) + at, &mut b);
            u32::from_le_bytes(b)
        }
        fn go(&self, ns: u64) {
            self.machine.step(self.machine.clock.now().after(ns)).unwrap();
        }
        fn line(&self, cpu: usize) -> bool {
            self.slot.holds().0.get(cpu).copied().unwrap_or(false)
        }
    }
    fn chip() -> Chip {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("timer", Made::of::<Count>(Setup { cpus: 2 }).unwrap()).unwrap();
        (0..3).for_each(|n| machine.place(&slot, n, Some((Space::MEMORY, 0x100 * u64::from(n)))));
        machine.reset_all(Reset::On);
        machine.clock.start();
        Chip { door: machine.door(), machine, slot }
    }

    #[test]
    fn it_counts_for_all_and_compares_for_each() {
        let mut c = chip();
        c.set(0, 0, 0xffff_fff0);
        c.set(1, 4, 1);
        // By 2, with the interrupt of the second one.
        c.set(1, 0x10, 4);
        c.set(1, 0x14, 2);
        c.set(1, 8, 0x107);
        assert_eq!((c.get(0, 8), c.get(1, 8)), (0x101, 0x107));
        c.go(16 * 20);
        assert_eq!((c.get(0, 0), c.get(0, 4)), (0, 2));
        // It is not written while it runs.
        c.set(0, 0, 77);
        c.go(4 * 20);
        assert_eq!((c.get(1, 0), c.get(1, 0xc), c.line(1)), (4, 0, false));
        c.go(20);
        assert_eq!((c.get(1, 0xc), c.line(1), c.get(0, 0xc), c.line(0)), (1, true, 0, false));
        // While it is beyond, it arrives again.
        c.set(1, 0xc, 1);
        assert_eq!(c.get(1, 0xc), 1);
        c.set(1, 8, 0x100);
        c.go(1000);
        assert_eq!((c.get(1, 0), c.line(1)), (5, false));
        c.set(1, 0xc, 1);
        assert_eq!((c.get(1, 0xc), c.machine.next_due()), (0, None));
    }

    #[test]
    fn it_goes_by_steps() {
        let mut c = chip();
        c.set(0, 0x10, 100);
        c.set(0, 0x18, 50);
        c.set(0, 8, 0xf);
        c.go(1010);
        assert_eq!((c.get(0, 0x10), c.line(0)), (150, true));
        // Several go by without anybody looking.
        c.go(10_000);
        c.set(0, 0xc, 1);
        assert_eq!((c.get(0, 0), c.get(0, 0x10), c.line(0)), (1101, 1150, false));
        assert_eq!(c.machine.next_due(), Some(Ns(11_510)));
        c.go(500);
        assert!(c.line(0));
    }
}
