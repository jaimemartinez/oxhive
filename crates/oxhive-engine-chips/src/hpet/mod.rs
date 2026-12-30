// Spec: docs/engine-specs/hpet.md
// Public: IA-PC HPET (High Precision Event Timers) Specification, revision 1.0a, Intel, October 2004
//! The HPET: a counter of 100 MHz and some timers that look at it.
//!
//! **It does not drift**: when each timer goes off is worked out from its comparator and from when the counter began, and never from the time before.
//!
//! **It wakes only for an interrupt that the guest would notice.** What a timer without interrupts would have noted, and where its comparator is, is worked out when the guest looks.
//!
//! The lines of the 8254 and of the clock with battery go through it, because it may take their place. Then the line `replaces` is high, and the 8254 sleeps.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Hpet>();

state! {
    /// What a guest can notice of it.
    pub struct HpetState: "hpet", version 1 {
        on: bool,
        replaces: bool,
        /// Which timers of level went off and have not been seen.
        noted: u32,
        /// How much the counter had at `since`; now too, if it is off.
        count: u64,
        since: Ns,
        timers: Vec<TimerState>,
        /// How the lines of the 8254 and of the clock are.
        others: [bool; 2],
    }
}
state! {
    pub struct TimerState: "hpet timer", version 1 {
        config: u32,
        comparator: u64,
        period: u64,
        message: u64,
        /// One of 32 bits that goes off when the counter turns over, before its comparator.
        turns: bool,
        next: Option<Ns>,
    }
}

/// The configuration of a timer.
mod timer {
    pub const BY_LEVEL: u32 = 1 << 1;
    pub const INTERRUPTS: u32 = 1 << 2;
    pub const PERIODIC: u32 = 1 << 3;
    /// It can be periodic, and it has 64 bits.
    pub const CAN: u32 = 1 << 4 | 1 << 5;
    pub const SET: u32 = 1 << 6;
    pub const OF_32: u32 = 1 << 8;
    pub const LINE: u32 = 31 << 9;
    pub const MESSAGE: u32 = 1 << 14;
    pub const CAN_MESSAGE: u32 = 1 << 15;
}

/// Nanoseconds of each count.
const COUNT: u64 = 10;
/// A periodic one does not go off more often than this: a guest that asks for more would get nothing done.
const LEAST: u64 = 10_000;
/// Of the lines that leave: one for each interrupt, and the one that quietens the 8254.
const LINES: u16 = 24;
const REPLACES: u16 = LINES;
/// The lines of the others, that come in by 0 and 1.
const OTHERS: [u16; 2] = [0, 8];

pub struct Hpet {
    setup: Setup,
    s: HpetState,
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub timers: u8,
    pub messages: bool,
    /// Which lines a timer may take.
    pub lines: u32,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { timers: 3, messages: false, lines: 4 }
    }
}

fn merged(old: u64, high: bool, size: Size, value: u64) -> u64 {
    match (size, high) {
        (Size::Eight, _) => value,
        (_, false) => old & !0xffff_ffff | value & 0xffff_ffff,
        (_, true) => old & 0xffff_ffff | value << 32,
    }
}

impl TimerState {
    fn is(&self, what: u32) -> bool {
        self.config & what != 0
    }
    /// How far the counter is from it, or it from the counter, in as many bits as it has.
    fn cut(&self, n: u64) -> u64 {
        if self.is(timer::OF_32) { n & 0xffff_ffff } else { n }
    }
}

impl HpetState {
    fn counted(&self, now: Ns) -> u64 {
        if self.on { self.count.wrapping_add(now.since(self.since) / COUNT) } else { self.count }
    }
    /// When the counter has `more` than at `now`.
    fn when(&self, now: Ns, more: u64) -> Option<Ns> {
        let counts = u128::from(now.since(self.since) / COUNT) + u128::from(more);
        let ns = counts * u128::from(COUNT) + u128::from(self.since.0);
        // Later than the clock can say is never.
        u64::try_from(ns).ok().filter(|at| *at >> 62 == 0).map(Ns)
    }
    /// Works out when a timer goes off.
    fn aim(&mut self, n: usize, now: Ns) {
        if !self.on {
            return;
        }
        let count = self.counted(now);
        let t = &mut self.timers[n];
        t.turns = false;
        let more = if !t.is(timer::OF_32) {
            // More than half a turn ahead is behind: so it is also with one of all ones, as at the start.
            let ahead = t.comparator.wrapping_sub(count);
            if ahead >> 63 == 0 { ahead } else { 0 }
        } else if !t.is(timer::PERIODIC) && t.comparator < t.cut(count) {
            t.turns = true;
            t.cut(count.wrapping_neg())
        } else {
            t.cut(t.comparator.wrapping_sub(count))
        };
        self.timers[n].next = self.when(now, more);
    }
    /// A timer whose time has come goes on to the next one.
    fn go_on(&mut self, n: usize, now: Ns) {
        let count = self.counted(now);
        let t = &mut self.timers[n];
        t.next = None;
        if t.is(timer::PERIODIC) && t.period != 0 {
            let late = t.cut(count.wrapping_sub(t.comparator));
            let periods = late / t.period + 1;
            t.comparator = t.cut(t.comparator.wrapping_add(periods.wrapping_mul(t.period)));
            let more = t.cut(t.comparator.wrapping_sub(count));
            self.timers[n].next = self.when(now, more).map(|at| at.max(now.after(LEAST)));
        } else if t.turns {
            t.turns = false;
            // If the computer came late and it has got there too, both are one.
            if let Some(more) = t.comparator.checked_sub(t.cut(count)).filter(|more| *more > 0) {
                self.timers[n].next = self.when(now, more);
            }
        }
    }
    fn line_of(&self, n: usize) -> u16 {
        match OTHERS.get(n) {
            Some(line) if self.replaces => *line,
            _ => ((self.timers[n].config & timer::LINE) >> 9) as u16,
        }
    }
    /// Whether a line is high because of those that ask by level.
    fn level(&self, line: u16) -> bool {
        let other = OTHERS.iter().position(|l| *l == line).is_some_and(|n| !self.replaces && self.others[n]);
        other
            || self.on
                && self.noted != 0
                && self.timers.iter().enumerate().any(|(n, t)| self.noted & 1 << n != 0 && t.config & (timer::INTERRUPTS | timer::MESSAGE) == timer::INTERRUPTS && self.line_of(n) == line)
    }
}

impl Hpet {
    fn kept(&self) -> u32 {
        use timer::*;
        BY_LEVEL | INTERRUPTS | PERIODIC | SET | OF_32 | LINE | if self.setup.messages { MESSAGE } else { 0 }
    }
    fn tell(&self, cx: &mut Cx) {
        cx.set(REPLACES, self.s.replaces);
        for line in 0..LINES {
            cx.set(line, self.s.level(line));
        }
    }
    /// Each timer wakes only if what it does then can be seen.
    fn wait(&self, cx: &mut Cx) {
        for (n, t) in self.s.timers.iter().enumerate() {
            let seen = t.is(timer::INTERRUPTS) && !(t.is(timer::BY_LEVEL) && self.s.noted & 1 << n != 0);
            cx.wake(n as u16, t.next.filter(|_| seen));
        }
    }
    /// All that has happened until now.
    fn catch_up(&mut self, cx: &mut Cx) -> Ns {
        let now = cx.now();
        for n in 0..self.s.timers.len() {
            if self.s.timers[n].next.is_none_or(|at| at > now) {
                continue;
            }
            self.s.go_on(n, now);
            let t = &self.s.timers[n];
            let new = !t.is(timer::BY_LEVEL) || self.s.noted & 1 << n == 0;
            if t.is(timer::BY_LEVEL) {
                self.s.noted |= 1 << n;
            }
            if !t.is(timer::INTERRUPTS) || !new {
                continue;
            }
            if t.is(timer::MESSAGE) {
                let (at, data) = (t.message >> 32, t.message as u32);
                if at >> 20 == 0xfee {
                    cx.signal(at, data);
                } else {
                    // It is only a write of 4 bytes, and only the memory hears it: a register does not.
                    let _ = cx.memory().write(at, &data.to_le_bytes());
                }
                continue;
            }
            let line = self.s.line_of(n);
            if line < LINES {
                cx.set(line, true);
                cx.set(line, self.s.level(line));
            }
        }
        now
    }

    fn set_config(&mut self, value: u32, now: Ns) {
        self.s.replaces = value & 2 != 0;
        let on = value & 1 != 0;
        if on == self.s.on {
            return;
        }
        self.s.count = self.s.counted(now);
        (self.s.since, self.s.on) = (now, on);
        for n in 0..self.s.timers.len() {
            self.s.timers[n].next = None;
            self.s.aim(n, now);
        }
    }
    fn set_timer(&mut self, n: usize, value: u32, now: Ns) {
        let kept = self.kept();
        let t = &mut self.s.timers[n];
        t.config = value & kept;
        if !t.is(timer::BY_LEVEL) {
            self.s.noted &= !(1 << n);
        }
        (t.comparator, t.period) = (t.cut(t.comparator), t.cut(t.period));
        self.s.aim(n, now);
    }
    fn set_comparator(&mut self, n: usize, high: bool, size: Size, value: u64, now: Ns) {
        let t = &mut self.s.timers[n];
        if t.is(timer::OF_32) && high {
            return;
        }
        let periodic = t.is(timer::PERIODIC);
        if !periodic || t.is(timer::SET) {
            t.comparator = t.cut(merged(t.comparator, high, size, value));
        }
        if periodic {
            t.period = t.cut(merged(t.period, high, size, value));
        }
        // In two halves, it is for both.
        if size == Size::Eight || high || t.is(timer::OF_32) {
            t.config &= !timer::SET;
        }
        self.s.aim(n, now);
    }
}

impl Device for Hpet {
    const NAME: &'static str = "hpet";
    type Setup = Setup;
    type State = HpetState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "timers", kind: "number", about: "how many timers, from 3 to 32" },
        Opt { name: "msi", kind: "yes", about: "the timers can interrupt with a message" },
        Opt { name: "hpet-intcap", kind: "number", about: "which lines a timer may take, one bit for each" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup {
            timers: options.fitting("timers")?.unwrap_or(own.timers),
            messages: options.yes("msi")?.unwrap_or(false),
            lines: options.fitting("hpet-intcap")?.unwrap_or(own.lines),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let setup = Setup { timers: setup.timers.clamp(3, 32), ..setup };
        let new = TimerState { config: 0, comparator: u64::MAX, period: 0, message: 0, turns: false, next: None };
        let s = HpetState { on: false, replaces: false, noted: 0, count: 0, since: Ns(0), timers: vec![new; setup.timers.into()], others: [false; 2] };
        Ok(Hpet { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("hpet", 0x400).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 2 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES }, Lines { name: "replaces", first: REPLACES, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut HpetState {
        &mut self.s
    }

    fn check(&self, s: &HpetState) -> Result<(), Refused> {
        if s.timers.len() != self.s.timers.len() {
            return Err(Refused::new(format!("it has {} timers, and this one {}", s.timers.len(), self.s.timers.len())));
        }
        let good = |(n, t): (usize, &TimerState)| {
            t.config & !self.kept() == 0 && t.cut(t.comparator) == t.comparator && t.cut(t.period) == t.period && (s.on || t.next.is_none()) && (t.is(timer::BY_LEVEL) || s.noted & 1 << n == 0)
        };
        let good = s.timers.iter().enumerate().all(good) && u64::from(s.noted) >> s.timers.len() == 0;
        if good { Ok(()) } else { Err(Refused::new("a timer has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
        self.wait(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        if let Ok(new) = Hpet::new(self.setup.clone()) {
            *self = new;
        }
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        // The counter is what is read most, and it changes nothing.
        let whole = match place.at & !7 {
            0 => 0x8086_a001 | u64::from(self.setup.timers - 1) << 8 | (COUNT * 1_000_000) << 32,
            0x10 => u64::from(self.s.on) | u64::from(self.s.replaces) << 1,
            0x20 => {
                self.catch_up(cx);
                self.wait(cx);
                self.s.noted.into()
            }
            0xf0 => self.s.counted(cx.now()),
            at @ 0x100.. => {
                let n = (at as usize - 0x100) / 0x20;
                if n >= self.s.timers.len() {
                    return 0;
                }
                match at & 0x18 {
                    0 => {
                        let fixed = timer::CAN | if self.setup.messages { timer::CAN_MESSAGE } else { 0 };
                        u64::from(self.s.timers[n].config | fixed) | u64::from(self.setup.lines) << 32
                    }
                    8 => {
                        // One that is periodic moves by itself.
                        self.catch_up(cx);
                        self.wait(cx);
                        self.s.timers[n].comparator
                    }
                    0x10 => self.s.timers[n].message,
                    _ => 0,
                }
            }
            _ => 0,
        };
        if place.at & 4 != 0 { whole >> 32 } else { whole & size.mask() }
    }

    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let now = self.catch_up(cx);
        let high = place.at & 4 != 0;
        match place.at & !7 {
            0x10 if !high => self.set_config(value as u32, now),
            0x20 if !high => self.s.noted &= !(value as u32),
            // While it runs nobody may, and nothing happens.
            0xf0 if !self.s.on => self.s.count = merged(self.s.count, high, size, value),
            at @ 0x100.. => {
                let n = (at as usize - 0x100) / 0x20;
                if n < self.s.timers.len() {
                    match at & 0x18 {
                        0 if !high => self.set_timer(n, value as u32, now),
                        8 => self.set_comparator(n, high, size, value, now),
                        0x10 => self.s.timers[n].message = merged(self.s.timers[n].message, high, size, value),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.tell(cx);
        // One whose time has passed goes off at once with what was written.
        self.catch_up(cx);
        self.wait(cx);
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if let (Some(other), Some(out)) = (self.s.others.get_mut(usize::from(line)), OTHERS.get(usize::from(line))) {
            *other = high;
            cx.set(*out, self.s.level(*out));
        }
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.catch_up(cx);
        self.wait(cx);
    }
}
