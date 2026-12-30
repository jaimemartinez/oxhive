// Spec: docs/engine-specs/arm-npcm.md
//! It measures how quick the fans turn. **There are no fans**: each one turns as the part of the time says that its output of pulses is high, up to the most that somebody says from outside.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Meter>();

/// How many fans: the first two, or the other two if the guest chooses so.
const FANS: usize = 4;
/// The clock is after the fans.
pub const FREQUENCY: u16 = FANS as u16;
/// The area of what is written by name: how many turns in a minute each fan gives at most. Eight bytes each.
pub const BY_NAME: u16 = 1;
/// How many pulses a fan gives in each turn.
const PULSES: u64 = 2;
const FULL: u16 = 0xffff;
/// All of the time, as the outputs of pulses say it.
const ALL: u64 = 1_000_000;

/// The places of the registers of 8 bits.
const DIVIDER: usize = 0;
const CLOCKS: usize = 1;
const MODE: usize = 2;
const FLAGS: usize = 3;
const ALLOWED: usize = 5;
const STOPS: usize = 6;
const INPUTS: usize = 7;

mod flag {
    /// Of the first of the two inputs; that of the second is the next one.
    pub const CAPTURED: u8 = 1;
    pub const NEVER: u8 = 4;
    pub const STOPPED: u8 = 0x10;
}

state! {
    pub struct MeterState: "npcm7xx-mft", version 1 {
        counts: [u16; 2],
        captures: [u16; 2],
        compares: [u16; 2],
        /// Divider, clock, mode, flags, that of clearing, interrupts, how it stops, and the two choices of input.
        bytes: [u8; 9],
        /// How long the output of each fan is high.
        high: [u32; 4],
        most: [u32; 4],
        /// In Hz.
        frequency: u32,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// Until somebody says another one.
    pub frequency: u32,
}
pub struct Meter(MeterState);

enum Register {
    Count(usize),
    Capture(usize),
    Compare(usize),
    Byte(usize),
    Nobody,
}
fn register(at: u64, size: Size) -> Register {
    use Register::*;
    match (at, size) {
        (0x00, Size::Two) => Count(0),
        (0x02, Size::Two) => Capture(0),
        (0x04, Size::Two) => Capture(1),
        (0x06, Size::Two) => Count(1),
        (0x14, Size::Two) => Compare(0),
        (0x16, Size::Two) => Compare(1),
        (0x08 | 0x0a | 0x0c | 0x0e | 0x10 | 0x12, Size::One) => Byte((at as usize - 8) / 2),
        (0x18 | 0x1a | 0x1c, Size::One) => Byte((at as usize - 0x18) / 2 + STOPS),
        _ => Nobody,
    }
}

impl Meter {
    /// How many ticks pass in one pulse of that fan. `None` if it is still.
    fn ticks(&self, fan: usize) -> Option<u64> {
        let turns = u64::from(self.0.most[fan]) * u64::from(self.0.high[fan]) / ALL;
        let clock = u64::from(self.0.frequency) / (u64::from(self.0.bytes[DIVIDER]) + 1);
        (clock * 60).checked_div(turns * PULSES)
    }
    fn measure(&mut self, cx: &mut Cx) {
        let b = self.0.bytes;
        for n in 0..2 {
            let on = b[MODE] & 4 != 0 && b[MODE] & 0x20 << n != 0 && b[CLOCKS] & 1 << (3 * n) != 0;
            if !on {
                continue;
            }
            let fan = n + 2 * usize::from(b[INPUTS + n] & 1);
            // Where the count is when the pulse ends, if it comes to that.
            let pulse = self.ticks(fan).and_then(|t| u64::from(FULL).checked_sub(t)).map(|left| left as u16);
            // And where it would be stopped before.
            let (how, compare) = (b[STOPS] >> (4 * n), self.0.compares[n]);
            let stop = [(8, Some(FULL)), (4, Some(compare)), (2, compare.checked_sub(1))].iter().filter(|(bit, _)| how & bit != 0).filter_map(|(_, at)| *at).max();
            let (count, flag) = match (pulse, stop) {
                (Some(p), Some(s)) if s > p => (s, flag::STOPPED),
                (Some(p), _) => (p, flag::CAPTURED),
                (None, Some(s)) => (s, flag::STOPPED),
                (None, None) => (FULL, flag::NEVER),
            };
            if flag == flag::CAPTURED {
                self.0.captures[n] = count;
            }
            self.0.counts[n] = count;
            self.0.bytes[FLAGS] |= flag << n;
        }
        self.hold(cx);
    }
    fn hold(&mut self, cx: &mut Cx) {
        cx.set(0, self.0.bytes[FLAGS] & self.0.bytes[ALLOWED] != 0);
    }
}

impl Device for Meter {
    const NAME: &'static str = "npcm7xx-mft";
    type Setup = Setup;
    type State = MeterState;
    /// The counts, how quick the fans can be, and what it was told.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[Opt { name: "frequency", kind: "number", about: "how quick it counts at the start, in Hz" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { frequency: options.fitting("frequency")?.unwrap_or(1_562_500) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Meter(MeterState { counts: [0; 2], captures: [0; 2], compares: [0; 2], bytes: [0; 9], high: [0; FANS], most: [0; FANS], frequency: setup.frequency }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![
                Area::new("npcm7xx-mft", 0x1000).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
                Area::new("by-name", 8 * FANS as u64).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight),
            ],
            lines_in: vec![Lines { name: "duty", first: 0, count: FANS as u16 }, Lines { name: "clock", first: FREQUENCY, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut MeterState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0.compares = [0; 2];
        self.0.bytes = [0; 9];
        self.hold(cx);
    }
    fn message(&mut self, line: u16, _at: u64, data: u64, cx: &mut Cx) {
        let data = data.min(u32::MAX.into()) as u32;
        match self.0.high.get_mut(usize::from(line)) {
            Some(high) => *high = data,
            None => self.0.frequency = data,
        }
        self.measure(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        if place.area == BY_NAME {
            return self.0.most[(place.at / 8) as usize % FANS].into();
        }
        match register(place.at, size) {
            Register::Count(n) => self.0.counts[n].into(),
            Register::Capture(n) => self.0.captures[n].into(),
            Register::Compare(n) => self.0.compares[n].into(),
            Register::Byte(n) => self.0.bytes[n].into(),
            Register::Nobody => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area == BY_NAME {
            self.0.most[(place.at / 8) as usize % FANS] = value.min(u32::MAX.into()) as u32;
            return self.measure(cx);
        }
        match register(place.at, size) {
            Register::Count(n) => self.0.counts[n] = value as u16,
            Register::Capture(n) => self.0.captures[n] = value as u16,
            Register::Compare(n) => self.0.compares[n] = value as u16,
            // It clears flags, and measures nothing.
            Register::Byte(4) => {
                self.0.bytes[FLAGS] &= !(value as u8);
                return self.hold(cx);
            }
            Register::Byte(n) => self.0.bytes[n] = value as u8,
            Register::Nobody => return,
        }
        self.measure(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SETUP: Setup = Setup { frequency: 1_562_500 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Meter>(&SETUP);
        trial::laws::<Meter>(&Setup { frequency: u32::MAX });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Meter>(&SETUP, &[include_str!("states/1.hex")]);
    }

    struct Chip {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
        door: Door,
    }
    fn chip() -> Chip {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("mft", Made::of::<Meter>(SETUP).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.place(&slot, BY_NAME, Some((Space::MEMORY, 0x10000)));
        machine.reset_all(Reset::On);
        Chip { door: machine.door(), machine, slot }
    }
    impl Chip {
        fn set(&mut self, at: u64, value: u8) {
            self.door.write(Space::MEMORY, at, &[value]);
        }
        fn set_two(&mut self, at: u64, value: u16) {
            self.door.write(Space::MEMORY, at, &value.to_le_bytes());
        }
        fn get(&mut self, at: u64) -> u8 {
            let mut b = [0xee];
            self.door.read(Space::MEMORY, at, &mut b);
            b[0]
        }
        fn get_two(&mut self, at: u64) -> u16 {
            let mut b = [0xee; 2];
            self.door.read(Space::MEMORY, at, &mut b);
            u16::from_le_bytes(b)
        }
        fn most(&mut self, fan: u64, turns: u64) {
            self.door.write(Space::MEMORY, 0x10000 + 8 * fan, &turns.to_le_bytes());
        }
        fn interrupts(&self) -> bool {
            self.slot.holds().0.first().copied().unwrap_or(false)
        }
    }

    #[test]
    fn it_measures_a_fan() {
        let mut c = chip();
        c.most(0, 10_000);
        c.most(1, 10_000);
        c.machine.message(&c.slot, 0, 0, 500_000);
        assert_eq!(c.get(0x0e), 0);
        // By 128, 12207 in a second: 73 of them in each of the 10000 pulses of a minute.
        c.set(0x08, 127);
        c.set(0x12, 1);
        c.set(0x0a, 9);
        c.set(0x0c, 0x65);
        assert_eq!((c.get_two(0x02), c.get_two(0x00), c.get(0x0e), c.interrupts()), (65535 - 73, 65535 - 73, 1 | 8, true));
        // The second, that was still, begins to turn.
        c.set(0x10, 9);
        assert_eq!((c.get(0x0e), c.interrupts()), (0, false));
        c.machine.message(&c.slot, 1, 0, 1_000_000);
        assert_eq!((c.get_two(0x04), c.get(0x0e)), (65535 - 36, 3));
        // The third in the place of the first is still.
        c.set(0x10, 0xff);
        c.set(0x1a, 1);
        assert_eq!((c.get(0x0e), c.get(0x1a)), (4 | 2, 1));
    }

    #[test]
    fn it_can_be_stopped_before() {
        let mut c = chip();
        c.most(0, 10_000);
        c.machine.message(&c.slot, 0, 0, 500_000);
        c.set(0x08, 127);
        c.set(0x0a, 1);
        c.set_two(0x14, 65500);
        c.set(0x0c, 0x24);
        for (how, count, flags) in [(8, 65535, 0x10), (4, 65500, 0x10), (2, 65499, 0x10), (0, 65462, 1)] {
            c.set(0x18, how);
            c.set(0x10, 0xff);
            c.set(0x1c, 0);
            assert_eq!((c.get_two(0), c.get(0x0e)), (count, flags), "{how}");
        }
        c.set_two(0x14, 100);
        c.set(0x10, 0xff);
        c.set(0x18, 4);
        assert_eq!(c.get(0x0e), 1);
        // Of the size that is not theirs nobody answers.
        assert_eq!((c.get(0x00), c.get_two(0x0c)), (0, 0));
    }
}
