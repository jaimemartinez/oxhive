// Spec: docs/engine-specs/arm-npcm.md
//! Four outputs of pulses, that turn the fans of an NPCM7xx. Who listens to one is told which part of the time it is high.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pulses>();

const OUTPUTS: usize = 4;
/// The first of the interrupts, one for each output.
pub const INTERRUPTS: u16 = OUTPUTS as u16;
/// All of the time, in the numbers in which it is told.
pub const ALL: u32 = 1_000_000;
/// The area of what is asked for by name: how many times in a second each output goes up, and then how long each one is high. Eight bytes each.
pub const BY_NAME: u16 = 1;
/// How quick it counts is said here: `data`, in Hz.
pub const FREQUENCY: u16 = 0;

const DIVIDERS: u64 = 0x00;
const SECOND_DIVIDERS: u64 = 0x04;
const CONTROL: u64 = 0x08;
/// The period, the place to compare with and the count of the first output. The others follow.
const FIRST: u64 = 0x0c;
const AFTER: u64 = FIRST + 12 * OUTPUTS as u64;
const LAST: u64 = 0x54;

const ON: u32 = 1;
const INVERTED: u32 = 1 << 2;
const REPEATS: u32 = 1 << 3;

state! {
    pub struct PulsesState: "npcm7xx-pwm", version 1 {
        dividers: u32,
        second: u32,
        control: u32,
        periods: [u32; 4],
        compares: [u32; 4],
        /// Interrupts and captures, that are only kept.
        rest: [u32; 6],
        /// In Hz.
        frequency: u32,
        /// What has been said of each output.
        said: [u32; 4],
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// Until somebody says another one.
    pub frequency: u32,
}
pub struct Pulses(PulsesState);

fn new_state(frequency: u32) -> PulsesState {
    PulsesState { dividers: 0, second: 0, control: 0, periods: [0; OUTPUTS], compares: [0; OUTPUTS], rest: [0; 6], frequency, said: [0; OUTPUTS] }
}

impl Pulses {
    fn control(&self, n: usize) -> u32 {
        self.0.control >> [0, 8, 12, 16][n]
    }
    fn goes(&self, n: usize) -> bool {
        self.control(n) & (ON | REPEATS) == ON | REPEATS
    }
    fn times(&self, n: usize) -> u32 {
        if !self.goes(n) {
            return 0;
        }
        let first = (self.0.dividers >> (n / 2 * 8) & 0xff) + 1;
        // Those that there are not divide by nothing.
        let second = [2, 4, 8, 16, 1, 1, 1, 1][(self.0.second >> (n * 4) & 7) as usize];
        self.0.frequency / first / second / (self.0.periods[n].min(0xffff) + 1)
    }
    fn high(&self, n: usize) -> u32 {
        let (period, compare) = (self.0.periods[n].min(0xffff), self.0.compares[n].min(0xffff));
        let high = if !self.goes(n) || period == 0 {
            0
        } else if compare >= period {
            ALL
        } else {
            (u64::from(ALL) * u64::from(compare + 1) / u64::from(period + 1)) as u32
        };
        if self.control(n) & INVERTED != 0 { ALL - high } else { high }
    }
    fn say(&mut self, all: bool, cx: &mut Cx) {
        for n in 0..OUTPUTS {
            let high = self.high(n);
            if all || self.0.said[n] != high {
                self.0.said[n] = high;
                cx.send(n as u16, 0, high.into());
            }
        }
    }
}

/// Which output, and which of its three registers.
fn output(at: u64) -> (usize, u64) {
    let at = at.saturating_sub(FIRST);
    ((at / 12) as usize % OUTPUTS, at % 12 / 4)
}

impl Device for Pulses {
    const NAME: &'static str = "npcm7xx-pwm";
    type Setup = Setup;
    type State = PulsesState;
    /// How quick it counts.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[Opt { name: "frequency", kind: "number", about: "how quick it counts at the start, in Hz" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { frequency: options.fitting("frequency")?.unwrap_or(1_562_500) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Pulses(new_state(setup.frequency)))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![
                Area::new("npcm7xx-pwm", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
                Area::new("by-name", 8 * 2 * OUTPUTS as u64).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight),
            ],
            lines_in: vec![Lines { name: "clock", first: FREQUENCY, count: 1 }],
            // Nothing raises its interrupts.
            lines_out: vec![Lines { name: "duty-gpio-out", first: 0, count: OUTPUTS as u16 }, Lines { name: "sysbus-irq", first: INTERRUPTS, count: OUTPUTS as u16 }],
        }
    }
    fn state(&mut self) -> &mut PulsesState {
        &mut self.0
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0 = new_state(self.0.frequency);
        self.say(true, cx);
    }
    fn message(&mut self, _line: u16, _at: u64, hertz: u64, _cx: &mut Cx) {
        self.0.frequency = hertz.min(u32::MAX.into()) as u32;
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        if place.area == BY_NAME {
            let n = (place.at / 8) as usize;
            return if n < OUTPUTS { self.times(n) } else { self.high(n % OUTPUTS) }.into();
        }
        match place.at {
            DIVIDERS => self.0.dividers,
            SECOND_DIVIDERS => self.0.second,
            CONTROL => self.0.control,
            FIRST..AFTER => match output(place.at) {
                (n, 0) => self.0.periods[n],
                (n, 1) => self.0.compares[n],
                // The count, that nobody sees go by.
                _ => 0,
            },
            AFTER..LAST => self.0.rest[((place.at - AFTER) / 4) as usize],
            _ => 0,
        }
        .into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.area == BY_NAME {
            return;
        }
        let value = value as u32;
        match place.at {
            DIVIDERS => self.0.dividers = value,
            SECOND_DIVIDERS => self.0.second = value,
            CONTROL => self.0.control = value,
            FIRST..AFTER => match output(place.at) {
                (n, 0) => self.0.periods[n] = value,
                (n, 1) => self.0.compares[n] = value,
                _ => {}
            },
            AFTER..LAST => self.0.rest[((place.at - AFTER) / 4) as usize] = value,
            _ => {}
        }
        self.say(false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: Setup = Setup { frequency: 1_562_500 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pulses>(&SETUP);
        trial::laws::<Pulses>(&Setup { frequency: u32::MAX });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pulses>(&SETUP, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_says_how_often_and_how_long() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("pwm", Made::of::<Pulses>(SETUP).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.place(&slot, BY_NAME, Some((Space::MEMORY, 0x10000)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let mut try_one = |n: u64, sets: &[(u64, u32)]| {
            sets.iter().for_each(|(at, value)| door.write(Space::MEMORY, *at, &value.to_le_bytes()));
            [0x10000 + 8 * n, 0x10020 + 8 * n].map(|at| {
                let mut b = [0xee; 8];
                door.read(Space::MEMORY, at, &mut b);
                u64::from_le_bytes(b)
            })
        };
        // By 2 and by 2 and by 1000: the first is off.
        assert_eq!(try_one(0, &[(0, 0x0301), (0x0c, 999), (0x10, 249)]), [0, 0]);
        assert_eq!(try_one(0, &[(8, 9)]), [390, 250_000]);
        assert_eq!(try_one(0, &[(8, 0xd)]), [390, 750_000]);
        assert_eq!(try_one(0, &[(8, 0xc)]), [0, 1_000_000]);
        // The second divider of the third, that is by 1, and the first one by 4.
        assert_eq!(try_one(2, &[(4, 0x400), (8, 0x9000), (0x24, 99), (0x28, 99)]), [3906, 1_000_000]);
        assert_eq!(try_one(2, &[(0x24, 0)]), [390_625, 0]);
        // Beyond what it can count.
        assert_eq!(try_one(2, &[(0x24, 0x1_0000), (0x28, 0x7fff)]), [5, 500_000]);
        // It follows its clock at once.
        machine.message(&slot, FREQUENCY, 0, 65536 * 4 * 7);
        assert_eq!(try_one(2, &[]), [7, 500_000]);
    }
}
