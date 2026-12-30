// Spec: docs/engine-specs/avr.md
// Public: ATmega640/1280/1281/2560/2561 data sheet, chapter 17, 16-bit Timer/Counter 1, 3, 4 and 5
//! One of the clocks of 16 bits of an ATmega. It counts and compares; the pins, the capture and the ways that make pulses (PWM) are not done.
//!
//! **It wakes only for what the guest has asked to be interrupted by.** All the rest is worked out when somebody looks.
//!
//! What happened (TIFR) is as in the chip: it is noted also when no interrupt was asked for, and a 1 clears it. The original notes only what was asked for and never clears it, so a program that waits
//! there without interrupts never ends. An interrupt comes when a place is arrived at, and not for one that was already noted when it is asked for: whoever takes it does not say so here.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Timer>();

state! {
    /// What a guest can notice of it.
    pub struct TimerState: "avr-timer16", version 1 {
        a: u8,
        b: u8,
        c: u8,
        /// Where the counter was at `since`. Without it, it is stopped there.
        count: u16,
        since: Option<Ns>,
        /// The high byte that waits for the low one, or the other way around.
        high: u8,
        top: u16,
        compare: [u16; 3],
        asked: u8,
        happened: u8,
        /// The lines, each one by its bit of `asked`.
        lines: u8,
        /// It is turned off to save.
        off: bool,
        wake: Option<Ns>,
    }
}

/// The bits of what is asked for and of what happened.
mod why {
    pub const OVERFLOW: u8 = 1;
    /// Of the first of the three to compare with; the others come after it.
    pub const COMPARE: u8 = 2;
    pub const CAPTURE: u8 = 0x20;
    pub const ALL: u8 = 0x2f;
}
/// Its lines, in the order of the interrupts of the chip.
const LINES: [u8; 5] = [why::CAPTURE, why::COMPARE, why::COMPARE << 1, why::COMPARE << 2, why::OVERFLOW];
const LAST: u16 = 0xffff;
/// It does not interrupt by itself more often than this, that is 32 instructions of the chip: a guest that asks for more would get nothing done.
const LEAST: u64 = 2_000;
const TICK: u16 = 0;
const OFF: u16 = 0;
/// Its areas.
const REGISTERS: u16 = 0;
const ASKED: u16 = 1;

#[derive(Clone, Debug)]
pub struct Setup {
    /// How fast the processor goes.
    pub frequency: u64,
}

pub struct Timer {
    setup: Setup,
    s: TimerState,
}

const NEW: TimerState = TimerState { a: 0, b: 0, c: 0, count: 0, since: None, high: 0, top: 0, compare: [0; 3], asked: 0, happened: 0, lines: 0, off: false, wake: None };

impl TimerState {
    /// Which of the sixteen ways of counting.
    fn way(&self) -> u8 {
        self.b >> 1 & 0x0c | self.a & 3
    }
    /// Where it begins again. `None`: a way that is not done, and nothing happens in it.
    fn end(&self) -> Option<u16> {
        match self.way() {
            0 => Some(LAST),
            4 => Some(self.compare[0]),
            12 => Some(self.top),
            _ => None,
        }
    }
}

/// How the counter goes from a place on: first to an end, and then round from 0.
struct Course {
    from: u64,
    /// How many counts to the first end, and where it is.
    first: u64,
    end: u64,
    /// How many in each round after it; the end is there.
    round: u64,
}

impl Course {
    fn new(from: u16, top: u16) -> Course {
        let end = if top > from { top } else { LAST };
        Course { from: from.into(), first: u64::from(end - from).max(1), end: end.into(), round: if top == 0 { LAST } else { top }.into() }
    }
    /// How many counts until it arrives there for the first time.
    fn to(&self, place: u64) -> Option<u64> {
        if place > self.from && place <= self.end {
            Some(place - self.from)
        } else {
            (place <= self.round).then_some(self.first + place)
        }
    }
    fn after(&self, counts: u64) -> u16 {
        let at = if counts < self.first { self.from + counts } else { (counts - self.first) % self.round };
        at as u16
    }
}

impl Timer {
    /// How long a count is. `None` if it is stopped, or goes by a pin.
    fn period(&self) -> Option<u64> {
        let by = [0, 1, 8, 64, 256, 1024, 0, 0][usize::from(self.s.b & 7)];
        let speed = self.setup.frequency.checked_div(by)?;
        Some(Ns::SECOND.checked_div(speed).unwrap_or(Ns::SECOND).max(1))
    }
    /// In how many counts each thing happens for the first time.
    fn next(&self, course: &Course) -> [(u8, Option<u64>); 5] {
        let s = &self.s;
        let compare = |n: usize| (why::COMPARE << n, course.to(s.compare[n].into()));
        let capture = if s.way() == 12 { course.to(s.top.into()) } else { None };
        // It overflows at the end of the numbers, and not of a round that ends before.
        let overflow = if course.end == u64::from(LAST) { Some(course.first) } else { course.to(LAST.into()) };
        [(why::CAPTURE, capture), compare(0), compare(1), compare(2), (why::OVERFLOW, overflow)]
    }

    /// Brings it up to now: where it is, and what happened meanwhile.
    fn settle(&mut self, cx: &mut Cx) {
        let (Some(since), Some(period)) = (self.s.since, self.period()) else { return };
        let counts = cx.now().since(since) / period;
        if counts == 0 {
            return;
        }
        self.s.since = Some(since.after(counts.saturating_mul(period)));
        let Some(end) = self.s.end() else {
            self.s.count = self.s.count.wrapping_add(counts as u16);
            return;
        };
        let course = Course::new(self.s.count, end);
        let happened = self.next(&course).iter().filter(|(_, at)| at.is_some_and(|at| at <= counts)).fold(0, |all, (why, _)| all | why);
        self.s.count = course.after(counts);
        self.s.happened |= happened;
        for (line, why) in (0..).zip(LINES) {
            if happened & self.s.asked & why != 0 {
                // Up again, also if it was: a processor that has already taken that interrupt takes another one.
                cx.set(line, false);
                cx.set(line, true);
                self.s.lines |= why;
            }
        }
    }
    /// Sets the timer for the next thing that was asked for, not before `least`. It is settled.
    fn wait(&mut self, least: Option<Ns>, cx: &mut Cx) {
        let next = || {
            let (since, period) = (self.s.since?, self.period()?);
            let course = Course::new(self.s.count, self.s.end()?);
            let counts = self.next(&course).iter().filter(|(why, _)| self.s.asked & why != 0).filter_map(|(_, at)| *at).min()?;
            Some(since.after(counts.saturating_mul(period)))
        };
        self.s.wake = next().map(|at| at.max(least.unwrap_or(at)));
        cx.wake(TICK, self.s.wake);
    }
    /// Those lines go down.
    fn lower(&mut self, which: u8, cx: &mut Cx) {
        self.s.lines &= !which;
        for (line, why) in (0..).zip(LINES) {
            cx.set(line, self.s.lines & why != 0);
        }
    }

    fn read_register(&mut self, at: u64) -> u8 {
        let s = &mut self.s;
        let mut low = |value: u16| {
            let [low, high] = value.to_le_bytes();
            s.high = high;
            low
        };
        match at {
            0 => s.a,
            1 => s.b,
            2 => s.c,
            4 => low(s.count),
            6 => low(s.top),
            5 | 7 => s.high,
            8..14 => s.compare[(at - 8) as usize / 2].to_le_bytes()[(at & 1) as usize],
            _ => 0,
        }
    }
    fn write_register(&mut self, at: u64, value: u8, now: Ns) {
        let s = &mut self.s;
        let whole = u16::from_le_bytes([value, s.high]);
        match at {
            0 => s.a = value,
            1 => {
                let same = (s.b ^ value) & 7 == 0;
                s.b = value;
                if !same {
                    // The part of a count that had gone by is lost.
                    self.s.since = self.period().map(|_| now);
                }
            }
            2 => s.c = value,
            4 => {
                s.count = whole;
                s.since = s.since.map(|_| now);
            }
            6 if s.way() == 12 => s.top = whole,
            5 | 7 => s.high = value,
            8..14 => {
                let place = &mut s.compare[(at - 8) as usize / 2];
                let mut bytes = place.to_le_bytes();
                bytes[(at & 1) as usize] = value;
                *place = u16::from_le_bytes(bytes);
            }
            _ => {}
        }
    }
}

impl Device for Timer {
    const NAME: &'static str = "avr-timer16";
    type Setup = Setup;
    type State = TimerState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "cpu-frequency-hz", kind: "number", about: "how fast the processor goes" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { frequency: options.number("cpu-frequency-hz")?.unwrap_or(16_000_000) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.frequency == 0 {
            return Err(Refused::new("AVR timer16: cpu-frequency-hz property must be set"));
        }
        Ok(Timer { setup, s: NEW })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One).unaligned();
        Shape {
            areas: vec![area("avr-timer16", 14), area("avr-timer16-intmask", 1), area("avr-timer16-intflag", 1)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: OFF, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES.len() as u16 }],
        }
    }
    fn state(&mut self) -> &mut TimerState {
        &mut self.s
    }

    fn check(&self, s: &TimerState) -> Result<(), Refused> {
        let runs = matches!(s.b & 7, 1..6);
        if (s.asked | s.happened | s.lines) & !why::ALL == 0 && runs == s.since.is_some() { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.lower(0, cx);
        cx.wake(TICK, self.s.wake);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = NEW;
        self.resume(cx);
    }

    fn line(&mut self, _line: u16, high: bool, cx: &mut Cx) {
        if std::mem::replace(&mut self.s.off, high) == high || !high {
            return;
        }
        // The counter begins again, and goes on.
        self.settle(cx);
        self.s.count = 0;
        let now = cx.now();
        self.s.since = self.s.since.map(|_| now);
        self.lower(why::ALL, cx);
        self.wait(None, cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        self.settle(cx);
        let value = match place.area {
            REGISTERS => self.read_register(place.at),
            ASKED => self.s.asked,
            _ => self.s.happened,
        };
        self.wait(None, cx);
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.settle(cx);
        let value = value as u8;
        match place.area {
            REGISTERS => {
                let now = cx.now();
                self.write_register(place.at, value, now);
            }
            ASKED => {
                self.s.asked = value & why::ALL;
                self.lower(!self.s.asked & why::ALL, cx);
            }
            _ => {
                self.s.happened &= !value;
                self.lower(value & why::ALL, cx);
            }
        }
        self.wait(None, cx);
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.settle(cx);
        let least = cx.now().after(LEAST);
        self.wait(Some(least), cx);
    }
}
