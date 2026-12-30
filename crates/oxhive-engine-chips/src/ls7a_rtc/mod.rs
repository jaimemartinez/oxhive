// Spec: docs/engine-specs/loongarch-virt.md, loongarch-virt-more.md
// Public: Loongson 7A1000 Bridge User Manual, chapter 18 (real time clock)
//! The clock of the bridge of a LoongArch: a calendar, a counter of 32,768 Hz, and three alarms of each one.
//!
//! What lowers its interrupt is said by no public document: here, to write the alarm that raised it, to turn its counter off, and a reset.
use crate::rtc::date::{DAY, of_days, to_days};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ls7aRtc>();

state! {
    pub struct Ls7aRtcState: "ls7a_rtc", version 1 {
        /// How much the guest has put them ahead of the date: in seconds, and in ticks.
        calendar: i64,
        counter: i64,
        control: u32,
        /// Those of the calendar and then those of the counter, as they were written.
        alarms: [u32; 6],
        /// They have not been reached since they were written, or since their counter is on.
        waits: [bool; 6],
        rings: [bool; 6],
    }
}

mod reg {
    pub const CALENDAR_PUT: u64 = 0x24;
    pub const YEAR_PUT: u64 = 0x28;
    pub const CALENDAR: u64 = 0x2c;
    pub const YEAR: u64 = 0x30;
    pub const CALENDAR_ALARMS: u64 = 0x34;
    pub const CONTROL: u64 = 0x40;
    pub const COUNTER_PUT: u64 = 0x64;
    pub const COUNTER: u64 = 0x68;
    pub const COUNTER_ALARMS: u64 = 0x6c;
}
mod control {
    pub const OSCILLATOR: u32 = 1 << 8;
    pub const CALENDAR: u32 = 1 << 11;
    pub const COUNTER: u32 = 1 << 13;
}
/// In seconds: a little more than the highest year that can be written.
const FARTHEST: i64 = 1 << 57;
const TICKS: u128 = 32_768;
const SECOND: u128 = Ns::SECOND as u128;

pub struct Ls7aRtc {
    s: Ls7aRtcState,
}

/// Seconds since 1970 of a date. A month or a day that there is not goes on into the next ones.
fn seconds(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    to_days(year, month, day) * DAY + hour * 3600 + minute * 60 + second
}
/// So many bits from one on.
fn bits(value: u32, from: u32, many: u32) -> i64 {
    i64::from(value >> from & ((1 << many) - 1))
}

impl Ls7aRtc {
    fn calendar_is_on(&self) -> bool {
        self.s.control & (control::OSCILLATOR | control::CALENDAR) == control::OSCILLATOR | control::CALENDAR
    }
    fn counter_is_on(&self) -> bool {
        self.s.control & (control::OSCILLATOR | control::COUNTER) == control::OSCILLATOR | control::COUNTER
    }
    /// What the calendar has, in seconds since 1970.
    fn time(&self, cx: &mut Cx) -> i64 {
        ((cx.date().0 / Ns::SECOND) as i64).wrapping_add(self.s.calendar)
    }
    /// The date in ticks, and what the counter has.
    fn ticks(&self, cx: &mut Cx) -> (u64, u32) {
        let date = (u128::from(cx.date().0) * TICKS / SECOND) as u64;
        (date, date.wrapping_add(self.s.counter as u64) as u32)
    }
    /// The date when an alarm is reached, in nanoseconds, or nothing if it has been already.
    fn alarm(&self, n: usize, cx: &mut Cx) -> Option<u128> {
        let alarm = self.s.alarms[n];
        if n < 3 {
            let time = self.time(cx);
            let (year, ..) = of_days(time.div_euclid(DAY));
            // Only six bits of its year are said.
            let year = ((year - 1900) & !63 | bits(alarm, 26, 6)) + 1900;
            let at = seconds(year, bits(alarm, 22, 4), bits(alarm, 17, 5), bits(alarm, 12, 5), bits(alarm, 6, 6), bits(alarm, 0, 6));
            if at <= time { None } else { u128::try_from(i128::from(at) - i128::from(self.s.calendar)).ok().map(|s| s * SECOND) }
        } else {
            let (date, now) = self.ticks(cx);
            // Up to half a turn behind, it is of the past.
            match alarm.wrapping_sub(now) {
                0 | 0x8000_0000.. => None,
                left => Some(((u128::from(date) + u128::from(left)) * SECOND).div_ceil(TICKS)),
            }
        }
    }
    /// Looks at which alarms are reached, and when to look again.
    fn look(&mut self, cx: &mut Cx) {
        let mut next: Option<u128> = None;
        for n in 0..6 {
            let on = if n < 3 { self.calendar_is_on() } else { self.counter_is_on() };
            if !on || !self.s.waits[n] {
                continue;
            }
            match self.alarm(n, cx) {
                Some(at) => next = Some(next.map_or(at, |next| next.min(at))),
                None => (self.s.waits[n], self.s.rings[n]) = (false, true),
            }
        }
        let wake = next.map(|at| {
            let left = at.saturating_sub(cx.date().0.into()).max(1);
            cx.now().after(u64::try_from(left).unwrap_or(u64::MAX))
        });
        cx.wake(0, wake);
        cx.set(0, self.s.rings.contains(&true));
    }
    /// The calendar has another time from now on.
    fn put(&mut self, time: i64, cx: &mut Cx) {
        self.s.calendar = time.clamp(-FARTHEST, FARTHEST).wrapping_sub((cx.date().0 / Ns::SECOND) as i64);
    }
}

impl Device for Ls7aRtc {
    const NAME: &'static str = "ls7a_rtc";
    const OUTLIVES_RESET: bool = true;
    type Setup = ();
    type State = Ls7aRtcState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Ls7aRtc { s: Ls7aRtcState { calendar: 0, counter: 0, control: 0, alarms: [0; 6], waits: [false; 6], rings: [false; 6] } })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("ls7a_rtc", 0x100).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Ls7aRtcState {
        &mut self.s
    }
    fn check(&self, s: &Ls7aRtcState) -> Result<(), Refused> {
        if s.calendar.unsigned_abs() <= 2 * FARTHEST as u64 { Ok(()) } else { Err(Refused::new("its date is too far away")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        // The time stays.
        self.s = Ls7aRtcState { control: 0, alarms: [0; 6], waits: [false; 6], rings: [false; 6], ..self.s };
        self.look(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        match place.at {
            reg::CALENDAR | reg::YEAR if self.calendar_is_on() => {
                let time = self.time(cx);
                let (year, month, day) = of_days(time.div_euclid(DAY));
                let rest = time.rem_euclid(DAY);
                if place.at == reg::YEAR { (year - 1900) as u32 as u64 } else { (month << 26 | day << 21 | (rest / 3600) << 16 | (rest / 60 % 60) << 10 | (rest % 60) << 4) as u64 }
            }
            reg::COUNTER if self.counter_is_on() => self.ticks(cx).1.into(),
            reg::CONTROL => self.s.control.into(),
            reg::CALENDAR_ALARMS..reg::CONTROL => self.s.alarms[(place.at - reg::CALENDAR_ALARMS) as usize / 4].into(),
            reg::COUNTER_ALARMS..0x78 => self.s.alarms[3 + (place.at - reg::COUNTER_ALARMS) as usize / 4].into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        match place.at {
            reg::CALENDAR_PUT | reg::YEAR_PUT if self.calendar_is_on() => {
                let time = self.time(cx);
                let (year, month, day) = of_days(time.div_euclid(DAY));
                let time = if place.at == reg::YEAR_PUT {
                    // The 29 of February of a year that has not got it is the first of March.
                    to_days(i64::from(value) + 1900, month, day) * DAY + time.rem_euclid(DAY)
                } else {
                    seconds(year, bits(value, 26, 6), bits(value, 21, 5), bits(value, 16, 5), bits(value, 10, 6), bits(value, 4, 6))
                };
                self.put(time, cx);
            }
            reg::COUNTER_PUT if self.counter_is_on() => {
                let (_, now) = self.ticks(cx);
                self.s.counter = self.s.counter.wrapping_add((value.wrapping_sub(now) as i32).into());
            }
            reg::CONTROL => {
                let before = [self.calendar_is_on(), self.counter_is_on()];
                self.s.control = value;
                for (n, (before, on)) in before.into_iter().zip([self.calendar_is_on(), self.counter_is_on()]).enumerate() {
                    let own = 3 * n..3 * n + 3;
                    if before != on {
                        self.s.waits[own.clone()].fill(on);
                        // One of 0 is that of nobody, and it is past whatever the counter has.
                        for n in own.clone().filter(|n| on && self.s.alarms[*n] == 0) {
                            (self.s.waits[n], self.s.rings[n]) = (false, true);
                        }
                    }
                    if !on {
                        self.s.rings[own].fill(false);
                    }
                }
            }
            reg::CALENDAR_ALARMS..reg::CONTROL | reg::COUNTER_ALARMS..0x78 => {
                let n = if place.at < reg::CONTROL { (place.at - reg::CALENDAR_ALARMS) as usize / 4 } else { 3 + (place.at - reg::COUNTER_ALARMS) as usize / 4 };
                (self.s.alarms[n], self.s.waits[n], self.s.rings[n]) = (value, true, false);
            }
            _ => return,
        }
        self.look(cx);
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        // The date may have been put back meanwhile: then it waits again.
        self.look(cx);
    }
}
