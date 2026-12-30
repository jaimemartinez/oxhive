// From: hw/rtc/mc146818rtc.c
// From: include/hw/rtc/mc146818rtc_regs.h
// Public: MC146818A Real-Time Clock plus RAM, Motorola, 1984
//
// Copyright (c) 2003-2004 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The clock with battery of a PC, and the 128 bytes that live with it.
//!
//! **It works only when it is asked.** What time it is, and what has happened since the last look (a second that ended, an alarm, a period), is worked out when the guest reads it. It wakes by itself only for
//! an interrupt that the guest let through and that it would notice: while one waits to be seen, the next ones of the same kind change nothing.
//!
//! **The periodic interrupt does not drift**: it is always at a whole number of beats of 32768 Hz of the clock that it follows. With `lost_tick_policy=slew` those that came while the guest had not seen the
//! last one are counted, and given back afterwards.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;
pub(crate) mod date;

pub static KIND: Kind = Kind::of::<Rtc>();

state! {
    /// What a guest can notice of it.
    pub struct RtcState: "mc146818rtc", version 1 {
        /// The 128 bytes. Those of the time are as they were at the last look.
        bytes: [u8; 128],
        index: u8,
        /// The date of the guest, in seconds since 1970, when the clock that it follows was at `at`; and the part of a second that had gone.
        date: i64,
        at: Ns,
        part: u32,
        /// When this second ends and when the alarm comes, on that clock, if they have not been seen to pass.
        second_ends: Option<Ns>,
        alarm: Option<Ns>,
        /// The next periodic interrupt, in beats of 32768 Hz of that clock.
        beat: Option<u64>,
        /// Those that the guest did not get, how many were given back in a row, and when another one will be.
        lost: u32,
        given_back: u8,
        give_back: Option<Ns>,
    }
}

/// Places of the bytes.
mod reg {
    pub const SECONDS: usize = 0;
    pub const SECONDS_ALARM: usize = 1;
    pub const MINUTES: usize = 2;
    pub const MINUTES_ALARM: usize = 3;
    pub const HOURS: usize = 4;
    pub const HOURS_ALARM: usize = 5;
    pub const DAY_OF_WEEK: usize = 6;
    pub const DAY: usize = 7;
    pub const MONTH: usize = 8;
    pub const YEAR: usize = 9;
    pub const A: usize = 10;
    pub const B: usize = 11;
    pub const C: usize = 12;
    pub const D: usize = 13;
    /// Why the machine starts: `WAKES`, or something of the guest.
    pub const SHUTDOWN: usize = 15;
    pub const CENTURY: usize = 0x32;
    /// Where the PS/2 had it.
    pub const CENTURY_TOO: u8 = 0x37;
}
/// Register A: the bit that says that the time is about to change, and the divider.
const CHANGING: u8 = 0x80;
const DIVIDER: u8 = 0x70;
/// Register B.
mod b {
    pub const SET: u8 = 0x80;
    pub const PERIODIC: u8 = 0x40;
    pub const ALARM: u8 = 0x20;
    pub const SECOND: u8 = 0x10;
    pub const SQUARE: u8 = 8;
    /// Numbers are written as such, and not in tens.
    pub const BINARY: u8 = 4;
    pub const HOURS_24: u8 = 2;
}
/// Register C: what happened, where B lets each one through.
mod c {
    pub const INTERRUPT: u8 = 0x80;
    pub const PERIODIC: u8 = 0x40;
    pub const ALARM: u8 = 0x20;
    pub const SECOND: u8 = 0x10;
}
const AFTERNOON: u8 = 0x80;
const WAKES: u8 = 0xfe;

const BEATS: u64 = 32768;
/// How long before the end of a second it says that the time is about to change.
const HOLD: u64 = 8 * Ns::SECOND / BEATS;
/// How many lost interrupts are given back as soon as the guest sees one.
const IN_A_ROW: u8 = 20;
const IRQ: u16 = 0;
/// A message in this line: the machine goes to sleep with its memory kept.
pub const SUSPEND: u16 = 0;
/// Of the timers.
const FLAGS: u16 = 0;
const GIVE_BACK: u16 = 1;

/// The clock that it follows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Follows {
    /// That of the node: it goes on while the machine is stopped.
    Node,
    Machine,
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub follows: Follows,
    /// The date at the start, since 1970. `None`: that of the node.
    pub start: Option<i64>,
    /// Seconds more, for a guest that wants the local time or that had changed its clock.
    pub offset: i64,
    pub base_year: i32,
    /// Give back the periodic interrupts that the guest did not get.
    pub slew: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { follows: Follows::Node, start: None, offset: 0, base_year: 1980, slew: false }
    }
}

pub struct Rtc {
    setup: Setup,
    s: RtcState,
}

fn beats(at: Ns) -> u64 {
    (u128::from(at.0) * u128::from(BEATS) / u128::from(Ns::SECOND)) as u64
}
/// The first instant of a beat.
fn beat_at(n: u64) -> Ns {
    Ns(u64::try_from((u128::from(n) * u128::from(Ns::SECOND)).div_ceil(BEATS.into())).unwrap_or(u64::MAX))
}

impl RtcState {
    fn runs(&self) -> bool {
        self.bytes[reg::B] & b::SET == 0 && self.bytes[reg::A] & DIVIDER <= 0x20
    }
    /// The divider is held, and then not even interrupts happen.
    fn is_held(&self) -> bool {
        self.bytes[reg::A] & 0x60 == 0x60
    }
    fn byte_of(&self, n: i64) -> u8 {
        let n = n.rem_euclid(100) as u8;
        if self.bytes[reg::B] & b::BINARY != 0 { n } else { n / 10 * 16 + n % 10 }
    }
    fn number_of(&self, byte: u8) -> i64 {
        i64::from(if self.bytes[reg::B] & b::BINARY != 0 { byte } else { (byte >> 4) * 10 + (byte & 15) })
    }
    fn hour_of(&self, byte: u8) -> i64 {
        if self.bytes[reg::B] & b::HOURS_24 != 0 {
            return self.number_of(byte);
        }
        self.number_of(byte & !AFTERNOON) % 12 + if byte & AFTERNOON != 0 { 12 } else { 0 }
    }
    /// Nanoseconds since the second `date` began.
    fn gone(&self, clock: Ns) -> u64 {
        clock.since(self.at).saturating_add(self.part.into())
    }
    fn date_now(&self, clock: Ns) -> i64 {
        self.date.saturating_add((self.gone(clock) / Ns::SECOND) as i64)
    }
    /// The bytes of the time, brought up to now.
    fn look(&mut self, clock: Ns, base_year: i64) {
        if self.bytes[reg::B] & b::SET != 0 {
            return;
        }
        let date = self.date_now(clock);
        let (days, second) = (date.div_euclid(date::DAY), date.rem_euclid(date::DAY));
        let (year, month, day) = date::of_days(days);
        let hour = second / 3600;
        self.bytes[reg::SECONDS] = self.byte_of(second % 60);
        self.bytes[reg::MINUTES] = self.byte_of(second / 60 % 60);
        self.bytes[reg::HOURS] = if self.bytes[reg::B] & b::HOURS_24 != 0 {
            self.byte_of(hour)
        } else {
            self.byte_of((hour + 11) % 12 + 1) | if hour >= 12 { AFTERNOON } else { 0 }
        };
        // 1 January 1970 was a Thursday, and the week begins on Sunday with 1.
        self.bytes[reg::DAY_OF_WEEK] = self.byte_of((days + 4).rem_euclid(7) + 1);
        self.bytes[reg::DAY] = self.byte_of(day);
        self.bytes[reg::MONTH] = self.byte_of(month);
        let year = year - base_year;
        self.bytes[reg::YEAR] = self.byte_of(year);
        self.bytes[reg::CENTURY] = self.byte_of(year.div_euclid(100));
    }
    /// The date begins to count from what the bytes say.
    fn begin(&mut self, clock: Ns, base_year: i64) {
        let n = |at: usize| self.number_of(self.bytes[at]);
        let year = n(reg::YEAR) + base_year + n(reg::CENTURY) * 100;
        let days = date::to_days(year, n(reg::MONTH), n(reg::DAY));
        self.date = days * date::DAY + self.hour_of(self.bytes[reg::HOURS]) * 3600 + n(reg::MINUTES) * 60 + n(reg::SECONDS);
        self.at = clock;
    }
    /// In how many seconds the alarm comes: from 1 to a whole day. `None` if it asks for a time that there is not.
    fn until_alarm(&self) -> Option<i64> {
        let any = |byte: u8| byte & 0xc0 == 0xc0;
        let part = |at: usize| (!any(self.bytes[at])).then(|| self.number_of(self.bytes[at]));
        let hour = (!any(self.bytes[reg::HOURS_ALARM])).then(|| self.hour_of(self.bytes[reg::HOURS_ALARM]));
        let (minute, second) = (part(reg::MINUTES_ALARM), part(reg::SECONDS_ALARM));
        if hour.is_some_and(|n| n >= 24) || minute.is_some_and(|n| n >= 60) || second.is_some_and(|n| n >= 60) {
            return None;
        }
        let now = (self.hour_of(self.bytes[reg::HOURS]), self.number_of(self.bytes[reg::MINUTES]), self.number_of(self.bytes[reg::SECONDS]));
        let after = |wanted: Option<i64>, now: i64, end: i64| wanted.map_or((now + 1 < end).then_some(now + 1), |n| (n > now).then_some(n));
        let first = |wanted: Option<i64>| wanted.unwrap_or(0);
        let is = |wanted: Option<i64>, now: i64| wanted.is_none_or(|n| n == now);
        let of = |h: i64, m: i64, s: i64| h * 3600 + m * 60 + s;
        let next = (|| {
            if is(hour, now.0) {
                if is(minute, now.1)
                    && let Some(s) = after(second, now.2, 60)
                {
                    return of(now.0, now.1, s);
                }
                if let Some(m) = after(minute, now.1, 60) {
                    return of(now.0, m, first(second));
                }
            }
            if let Some(h) = after(hour, now.0, 24) {
                return of(h, first(minute), first(second));
            }
            date::DAY + of(first(hour), first(minute), first(second))
        })();
        // The time may be one that the guest made up.
        Some((next - of(now.0, now.1, now.2)).clamp(1, date::DAY))
    }
    /// Every how many beats it interrupts; 0 if it does not.
    fn period(&self) -> u64 {
        match self.bytes[reg::A] & 15 {
            _ if self.bytes[reg::B] & b::PERIODIC == 0 => 0,
            0 => 0,
            n @ (1 | 2) => 1 << (n + 6),
            n => 1 << (n - 1),
        }
    }
}

impl Rtc {
    fn clock(&self, cx: &mut Cx) -> Ns {
        match self.setup.follows {
            Follows::Node => cx.date(),
            Follows::Machine => cx.now(),
        }
    }
    fn year(&self) -> i64 {
        // The machines that say 2000 want the century too.
        if self.setup.base_year == 2000 { 0 } else { self.setup.base_year.into() }
    }

    /// Notes what has happened until now.
    fn catch_up(&mut self, clock: Ns, cx: &mut Cx) {
        let s = &mut self.s;
        let mut new = 0;
        if s.second_ends.is_some_and(|at| at <= clock) {
            s.second_ends = None;
            new |= c::SECOND;
        }
        if s.alarm.is_some_and(|at| at <= clock) {
            s.alarm = None;
            new |= c::ALARM;
            if s.bytes[reg::B] & b::ALARM != 0 {
                cx.tell(Tell::WakeUp);
            }
        }
        let (period, now) = (s.period(), beats(clock));
        if let Some(beat) = s.beat.filter(|beat| *beat <= now)
            && period != 0
        {
            let came = (now - beat) / period + 1;
            s.beat = Some(beat + came * period);
            let seen = u64::from(s.bytes[reg::C] & c::PERIODIC == 0);
            if self.setup.slew {
                s.lost = s.lost.saturating_add(u32::try_from(came - seen).unwrap_or(u32::MAX));
                if s.given_back >= IN_A_ROW {
                    s.given_back = 0;
                }
            }
            new |= c::PERIODIC;
        }
        self.happens(new, cx);
    }
    fn happens(&mut self, what: u8, cx: &mut Cx) {
        let bytes = &mut self.s.bytes;
        let new = what & !bytes[reg::C];
        bytes[reg::C] |= new;
        if new & bytes[reg::B] != 0 {
            bytes[reg::C] |= c::INTERRUPT;
        }
        cx.set(IRQ, bytes[reg::C] & c::INTERRUPT != 0);
    }

    /// Works out what comes next, after something changed, and wakes for it only if the guest would notice.
    fn plan(&mut self, clock: Ns, cx: &mut Cx) {
        let year = self.year();
        let s = &mut self.s;
        if s.is_held() {
            (s.second_ends, s.alarm) = (None, None);
        } else {
            let ends = clock.after(Ns::SECOND - s.gone(clock) % Ns::SECOND);
            s.second_ends = (s.bytes[reg::C] & c::SECOND == 0).then_some(ends);
            s.alarm = None;
            if s.bytes[reg::C] & c::ALARM == 0 {
                s.look(clock, year);
                s.alarm = s.until_alarm().map(|n| ends.after((n - 1) as u64 * Ns::SECOND));
            }
        }
        self.wait(clock, cx);
    }
    fn wait(&mut self, clock: Ns, cx: &mut Cx) {
        let now = cx.now();
        let on_machine = |at: Ns| now.after(at.since(clock));
        let s = &self.s;
        let through = |what: u8| s.bytes[reg::B] & !s.bytes[reg::C] & what != 0;
        let next = [
            s.second_ends.filter(|_| through(c::SECOND)),
            s.alarm.filter(|_| through(c::ALARM)),
            s.beat.map(beat_at).filter(|_| through(c::PERIODIC)),
        ];
        cx.wake(FLAGS, next.into_iter().flatten().min().map(on_machine));
        cx.wake(GIVE_BACK, s.give_back.filter(|_| through(c::PERIODIC)).map(on_machine));
    }

    /// The period may have changed. `before`: how long it was.
    fn set_period(&mut self, before: u64, clock: Ns) {
        let slew = self.setup.slew;
        let s = &mut self.s;
        let period = s.period();
        if period == before {
            return;
        }
        s.give_back = None;
        if period == 0 {
            (s.beat, s.lost) = (None, 0);
            return;
        }
        let now = beats(clock);
        // What had gone of the old one counts for the new one.
        let mut gone = s.beat.filter(|_| before != 0).map_or(0, |next| (now + before).saturating_sub(next));
        if slew {
            gone += u64::from(s.lost) * before;
            s.lost = u32::try_from(gone / period).unwrap_or(u32::MAX);
            gone %= period;
            self.give_back_later(clock);
        } else {
            gone = gone.min(period);
        }
        self.s.beat = Some(now + period - gone);
    }
    /// The lost ones go between two of the others: up to seven in each period.
    fn give_back_later(&mut self, clock: Ns) {
        let s = &mut self.s;
        s.give_back = (s.lost > 0).then(|| clock.after(beat_at(s.period()).0 / u64::from(s.lost.min(7) + 1)));
    }

    fn write_byte(&mut self, value: u8, cx: &mut Cx) {
        if self.s.index == reg::CENTURY_TOO {
            self.s.index = reg::CENTURY as u8;
        }
        let n = usize::from(self.s.index);
        let year = self.year();
        match n {
            reg::C | reg::D => return,
            reg::SECONDS_ALARM | reg::MINUTES_ALARM | reg::HOURS_ALARM | reg::A | reg::B => {}
            reg::SECONDS..=reg::YEAR | reg::CENTURY => {
                if !self.s.runs() {
                    self.s.bytes[n] = value;
                    return;
                }
            }
            _ => {
                self.s.bytes[n] = value;
                return;
            }
        }
        let clock = self.clock(cx);
        self.catch_up(clock, cx);
        let s = &mut self.s;
        let before = s.period();
        let mut dated = false;
        match n {
            reg::A => {
                if value & 0x60 == 0x60 {
                    if s.runs() {
                        s.look(clock, year);
                    }
                } else if s.is_held() && value & DIVIDER <= 0x20 && s.bytes[reg::B] & b::SET == 0 {
                    // The first second after it is let go is half as long.
                    s.part = (Ns::SECOND / 2) as u32;
                    s.begin(clock, year);
                    dated = true;
                }
                s.bytes[reg::A] = value & !CHANGING;
                self.set_period(before, clock);
            }
            reg::B => {
                let mut value = value;
                if value & b::SET != 0 {
                    if s.runs() {
                        s.look(clock, year);
                    }
                    value &= !b::SECOND;
                } else if s.bytes[reg::B] & b::SET != 0 && s.bytes[reg::A] & DIVIDER <= 0x20 {
                    // The seconds go on ending when they did.
                    s.part = (s.gone(clock) % Ns::SECOND) as u32;
                    s.begin(clock, year);
                    dated = true;
                }
                s.bytes[reg::B] = value;
                // What had already happened interrupts now, if it is let through.
                let interrupts = value & s.bytes[reg::C] & (c::PERIODIC | c::ALARM | c::SECOND) != 0;
                s.bytes[reg::C] = s.bytes[reg::C] & !c::INTERRUPT | if interrupts { c::INTERRUPT } else { 0 };
                cx.set(IRQ, interrupts);
                self.set_period(before, clock);
            }
            _ => {
                // The rest of the time is that of now.
                if n != reg::SECONDS_ALARM && n != reg::MINUTES_ALARM && n != reg::HOURS_ALARM {
                    s.look(clock, year);
                    s.bytes[n] = value;
                    s.part = (s.gone(clock) % Ns::SECOND) as u32;
                    s.begin(clock, year);
                    dated = true;
                } else {
                    s.bytes[n] = value;
                }
            }
        }
        if dated {
            let host = (cx.date().0 / Ns::SECOND) as i64;
            cx.tell(Tell::Date { ahead: self.s.date - host });
        }
        self.plan(clock, cx);
    }

    fn read_byte(&mut self, cx: &mut Cx) -> u8 {
        if self.s.index == reg::CENTURY_TOO {
            self.s.index = reg::CENTURY as u8;
        }
        let n = usize::from(self.s.index);
        let year = self.year();
        match n {
            reg::SECONDS | reg::MINUTES | reg::HOURS | reg::DAY_OF_WEEK..=reg::YEAR | reg::CENTURY if self.s.runs() => {
                let clock = self.clock(cx);
                self.s.look(clock, year);
            }
            reg::A if self.s.runs() => {
                let gone = self.s.gone(self.clock(cx)) % Ns::SECOND;
                return self.s.bytes[n] | if gone >= Ns::SECOND - HOLD { CHANGING } else { 0 };
            }
            reg::C => {
                let clock = self.clock(cx);
                self.catch_up(clock, cx);
                let seen = std::mem::take(&mut self.s.bytes[reg::C]);
                cx.set(IRQ, false);
                self.s.give_back = None;
                if self.s.lost > 0 && self.s.period() != 0 {
                    if self.s.given_back < IN_A_ROW {
                        self.s.given_back += 1;
                        self.s.lost -= 1;
                        self.happens(c::PERIODIC, cx);
                    }
                    self.give_back_later(clock);
                }
                if seen & (c::SECOND | c::ALARM) != 0 {
                    self.plan(clock, cx);
                } else {
                    self.wait(clock, cx);
                }
                return seen;
            }
            _ => {}
        }
        self.s.bytes[n]
    }
}

/// What the guest sees in its clock, for whoever asks from outside: year, month, day, hour, minute and second. `state` is that of the device, and `clock` that of its machine. The guest does not notice it.
pub fn time(state: &[u8], setup: &Setup, clock: &clock::Clock) -> Result<[i64; 6], Refused> {
    let rtc = Rtc { setup: setup.clone(), s: RtcState::from_bytes(state)? };
    let (mut s, year) = (rtc.s.clone(), rtc.year());
    rtc.check(&s)?;
    if s.runs() {
        s.look(if setup.follows == Follows::Machine { clock.now() } else { clock.date() }, year);
    }
    let n = |at: usize| s.number_of(s.bytes[at]);
    Ok([n(reg::YEAR) + year + n(reg::CENTURY) * 100, n(reg::MONTH), n(reg::DAY), s.hour_of(s.bytes[reg::HOURS]), n(reg::MINUTES), n(reg::SECONDS)])
}

impl Device for Rtc {
    const NAME: &'static str = "mc146818rtc";
    type Setup = Setup;
    type State = RtcState;
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "base_year", kind: "number", about: "the year that is 0 in its bytes" },
        Opt { name: "lost_tick_policy", kind: "text", about: "discard, or slew to give back the periodic interrupts that the guest did not get" },
        Opt { name: "clock", kind: "text", about: "host, or vm for one that stops with the machine" },
        Opt { name: "start", kind: "number", about: "the date at the start, in seconds since 1970; without it, that of the node" },
        Opt { name: "offset", kind: "text", about: "seconds more, or less with a -" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let one_of = |name: &str, no: &str, yes: &str| match options.text(name) {
            None => Ok(false),
            Some(t) if t == no => Ok(false),
            Some(t) if t == yes => Ok(true),
            Some(t) => Err(Refused::new(format!("{name}={t}: it is {no} or {yes}"))),
        };
        let offset = options.text("offset").map(|t| t.parse().map_err(|_| Refused::new(format!("offset={t}: that is not a number")))).transpose()?;
        Ok(Setup {
            follows: if one_of("clock", "host", "vm")? { Follows::Machine } else { Follows::Node },
            start: options.fitting::<u32>("start")?.map(i64::from),
            offset: offset.unwrap_or(0),
            base_year: options.fitting::<u16>("base_year")?.map_or(own.base_year, i32::from),
            slew: one_of("lost_tick_policy", "discard", "slew")?,
        })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        // A date of four figures, whatever is added.
        if setup.offset.unsigned_abs() > 1 << 36 || setup.start.is_some_and(|s| !(0..1 << 37).contains(&s)) {
            return Err(Refused::new("the date at the start is too far"));
        }
        let mut bytes = [0; 128];
        bytes[reg::A] = 0x26;
        bytes[reg::B] = b::HOURS_24;
        bytes[reg::D] = 0x80;
        let s = RtcState { bytes, index: 0, date: 0, at: Ns(0), part: 0, second_ends: None, alarm: None, beat: None, lost: 0, given_back: 0, give_back: None };
        Ok(Rtc { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("rtc", 2).works(Size::One, Size::One)],
            lines_in: vec![Lines { name: "suspend", first: SUSPEND, count: 1 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: IRQ, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut RtcState {
        &mut self.s
    }

    fn check(&self, s: &RtcState) -> Result<(), Refused> {
        let c = s.bytes[reg::C];
        let good = s.index < 128
            && u64::from(s.part) < Ns::SECOND
            && s.date.unsigned_abs() < 1 << 42
            && s.bytes[reg::A] & CHANGING == 0
            && (c & c::INTERRUPT != 0) == (c & s.bytes[reg::B] & 0x70 != 0)
            && s.beat.is_some() == (s.period() != 0)
            && s.beat.is_none_or(|b| b < 1 << 50)
            && s.given_back <= IN_A_ROW;
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(IRQ, self.s.bytes[reg::C] & c::INTERRUPT != 0);
        let clock = self.clock(cx);
        self.wait(clock, cx);
    }
    /// The battery keeps it: only the interrupts are turned off.
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let clock = self.clock(cx);
        if why == Reset::On {
            let start = self.setup.start.unwrap_or_else(|| (cx.date().0 / Ns::SECOND) as i64);
            self.s.date = start + self.setup.offset;
            self.s.at = clock;
            self.s.look(clock, self.year());
        }
        let s = &mut self.s;
        if s.bytes[reg::SHUTDOWN] != WAKES {
            s.bytes[reg::SHUTDOWN] = 0;
        }
        s.bytes[reg::B] &= !(b::PERIODIC | b::ALARM | b::SQUARE);
        s.bytes[reg::C] = 0;
        (s.beat, s.lost, s.given_back, s.give_back) = (None, 0, 0, None);
        cx.set(IRQ, false);
        self.plan(clock, cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        if place.at == 0 { 0xff } else { self.read_byte(cx).into() }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.at == 0 { self.s.index = value as u8 & 0x7f } else { self.write_byte(value as u8, cx) }
    }

    /// The firmware will find why it starts.
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Cx) {
        self.s.bytes[reg::SHUTDOWN] = WAKES;
    }

    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let clock = self.clock(cx);
        self.catch_up(clock, cx);
        if timer == GIVE_BACK && self.s.give_back.is_some_and(|at| at <= clock) {
            self.s.give_back = None;
            if self.s.bytes[reg::C] & c::PERIODIC == 0 && self.s.lost > 0 {
                self.s.lost -= 1;
                self.happens(c::PERIODIC, cx);
            }
        }
        // That of the node may have been put back meanwhile: then it waits for what is left.
        self.wait(clock, cx);
    }
}
