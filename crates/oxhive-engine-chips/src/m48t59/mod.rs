// From: hw/rtc/m48t59.c
// From: hw/rtc/m48t59-isa.c
//
// Release 10.0.16 of QEMU.
//
// QEMU M48T59 and M48T08 NVRAM emulation for PPC PREP and Sparc platforms
//
// Copyright (c) 2003-2005, 2007, 2017 Jocelyn Mayer
// Copyright (c) 2013 Hervé Poussineau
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
// Public: STMicroelectronics, M48T59Y data sheet
//! M48T59 and its smaller sisters: a memory that lasts, with a clock in its last bytes. The largest one has an alarm and a watchdog too.
//!
//! It is seen by an address and a datum in four ports, or whole in memory. The line that leaves it is that of its interrupt.
//!
//! The alarm and the watchdog go by seconds, and their interrupt stays until the guest reads the flags, as the data sheet says: in QEMU 10.0.16 it comes and goes in the same moment, and the watchdog does not wait.
use crate::rtc::Follows;
use crate::rtc::date::{DAY, of_days, to_days};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<M48t59>();

/// Its areas.
pub const PORTS: u16 = 0;
pub const WHOLE: u16 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    T02,
    T08,
    T59,
}
impl Model {
    pub fn size(self) -> usize {
        if self == Model::T02 { 0x800 } else { 0x2000 }
    }
    /// Which of its last 16 bytes are not memory.
    fn first(self) -> usize {
        if self == Model::T59 { 0 } else { reg::CONTROL }
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub model: Model,
    pub follows: Follows,
    /// The date at the start, since 1970. `None`: that of the node.
    pub start: Option<i64>,
    /// Seconds more.
    pub offset: i64,
    pub base_year: i32,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { model: Model::T59, follows: Follows::Node, start: None, offset: 0, base_year: 0 }
    }
}

state! {
    pub struct M48t59State: "m48t59", version 1 {
        data: Buffer,
        /// The address of the ports.
        at: u16,
        /// Two pieces of 16 bytes that can be closed.
        lock: u8,
        /// How many seconds it goes ahead of the clock that it follows, or where it was stopped.
        ahead: i64,
        stopped: Option<i64>,
        /// On the clock of the machine.
        alarm: Option<Ns>,
        ends: Option<Ns>,
    }
}

/// The last 16 bytes.
mod reg {
    pub const FLAGS: usize = 0;
    pub const NOTHING: usize = 1;
    pub const ALARM_SECOND: usize = 2;
    pub const ALARM_MINUTE: usize = 3;
    pub const ALARM_HOUR: usize = 4;
    pub const ALARM_DAY: usize = 5;
    pub const INTERRUPTS: usize = 6;
    pub const WATCHDOG: usize = 7;
    pub const CONTROL: usize = 8;
    pub const SECOND: usize = 9;
    pub const MINUTE: usize = 10;
    pub const HOUR: usize = 11;
    pub const WEEKDAY: usize = 12;
    pub const DAY: usize = 13;
    pub const MONTH: usize = 14;
    pub const YEAR: usize = 15;
}
mod flag {
    pub const WATCHDOG: u8 = 0x80;
    pub const ALARM: u8 = 0x40;
}
/// In the alarm, any value does; in the interrupts, the alarm has one; in the seconds, the clock is stopped; in the watchdog, the machine begins again.
const HIGH: u8 = 0x80;
/// A signal at 512 Hz, in the day of the week.
const TEST: u8 = 0x40;
const ALARM: u16 = 0;
const WATCHDOG: u16 = 1;

fn from_bcd(b: u8) -> i64 {
    i64::from(b >> 4) * 10 + i64::from(b & 15)
}
fn to_bcd(n: i64) -> u8 {
    let n = n.rem_euclid(100) as u8;
    n / 10 * 16 + n % 10
}

pub struct M48t59 {
    setup: Setup,
    s: M48t59State,
}

impl M48t59 {
    fn first(&self) -> usize {
        self.setup.model.size() - 16
    }
    /// One of the last 16 bytes.
    fn byte(&self, n: usize) -> u8 {
        self.s.data.as_slice().get(self.first() + n).copied().unwrap_or(0)
    }
    fn keep(&mut self, n: usize, value: u8) {
        self.keep_at(self.first() + n, value);
    }
    fn keep_at(&mut self, at: usize, value: u8) {
        if let Some([to]) = self.s.data.piece(at, 1) {
            *to = value;
        }
    }
    fn clock(&self, cx: &mut Cx) -> Ns {
        match self.setup.follows {
            Follows::Node => cx.date(),
            Follows::Machine => cx.now(),
        }
    }
    fn date(&self, cx: &mut Cx) -> i64 {
        let clock = (self.clock(cx).0 / Ns::SECOND) as i64;
        self.s.stopped.unwrap_or_else(|| clock.saturating_add(self.s.ahead))
    }
    fn set_date(&mut self, date: i64, cx: &mut Cx) {
        if self.s.stopped.is_some() {
            self.s.stopped = Some(date);
        } else {
            self.s.ahead = date.saturating_sub((self.clock(cx).0 / Ns::SECOND) as i64);
        }
        self.plan(cx);
    }
    /// The next second, after this one, when the alarm sounds.
    fn next(&self, now: i64) -> Option<i64> {
        let wanted = |n: usize, mask: u8| {
            let b = self.byte(n);
            (b & HIGH == 0).then(|| from_bcd(b & mask))
        };
        let (day, hour) = (wanted(reg::ALARM_DAY, 0x3f), wanted(reg::ALARM_HOUR, 0x3f));
        let (minute, second) = (wanted(reg::ALARM_MINUTE, 0x7f), wanted(reg::ALARM_SECOND, 0x7f));
        let is = |wanted: Option<i64>, n: i64| wanted.is_none_or(|w| w == n);
        let after = now.checked_add(1)?;
        let today = after.div_euclid(DAY);
        // Between two days with the same number there are never more than 62.
        for date in (today..=today + 62).filter(|d| is(day, of_days(*d).2)) {
            let from = if date == today { after.rem_euclid(DAY) } else { 0 };
            for of_day in from / 60..DAY / 60 {
                if !is(hour, of_day / 60) || !is(minute, of_day % 60) {
                    continue;
                }
                let at = second.map_or(from.max(of_day * 60), |s| of_day * 60 + s);
                if at >= from && at < (of_day + 1) * 60 {
                    return date.checked_mul(DAY)?.checked_add(at);
                }
            }
        }
        None
    }
    /// When the alarm sounds, after something of it or the date changed.
    fn plan(&mut self, cx: &mut Cx) {
        let now = self.date(cx);
        self.s.alarm = None;
        if self.setup.model == Model::T59
            && self.s.stopped.is_none()
            && let Some(next) = self.next(now)
        {
            let part = self.clock(cx).0 % Ns::SECOND;
            let wait = u64::try_from(next.saturating_sub(now)).unwrap_or(0).saturating_mul(Ns::SECOND).saturating_sub(part);
            self.s.alarm = Some(cx.now().after(wait));
        }
        cx.wake(ALARM, self.s.alarm);
    }
    /// The watchdog begins to count again.
    fn look_after(&mut self, cx: &mut Cx) {
        self.keep(reg::FLAGS, self.byte(reg::FLAGS) & !flag::WATCHDOG);
        let how = self.byte(reg::WATCHDOG);
        // So many times 1/16, 1/4, 1 or 4 seconds.
        let sixteenths = u64::from(how >> 2 & 0x1f) << (2 * (how & 3));
        self.s.ends = (sixteenths != 0).then(|| cx.now().after(sixteenths * (Ns::SECOND / 16)));
        cx.wake(WATCHDOG, self.s.ends);
        self.irq(cx);
    }
    fn irq(&self, cx: &mut Cx) {
        let flags = self.byte(reg::FLAGS);
        let alarm = flags & flag::ALARM != 0 && self.byte(reg::INTERRUPTS) & HIGH != 0;
        cx.set(0, self.setup.model == Model::T59 && (alarm || flags & flag::WATCHDOG != 0));
    }
    /// Which of the last 16 is there, if it is not memory.
    fn register(&self, at: usize) -> Option<usize> {
        at.checked_sub(self.first() + self.setup.model.first()).map(|n| n + self.setup.model.first()).filter(|n| *n < 16)
    }
    fn is_closed(&self, at: usize) -> bool {
        matches!(at, 0x20..=0x2f if self.s.lock & 1 != 0) || matches!(at, 0x30..=0x3f if self.s.lock & 2 != 0)
    }

    fn get(&mut self, at: usize, cx: &mut Cx) -> u8 {
        let Some(n) = self.register(at) else {
            return if self.is_closed(at) { 0xff } else { self.s.data.as_slice().get(at).copied().unwrap_or(0xff) };
        };
        let kept = self.byte(n);
        if n < reg::SECOND {
            match n {
                reg::FLAGS => {
                    self.keep(n, 0);
                    self.irq(cx);
                }
                reg::WATCHDOG => self.look_after(cx),
                _ => {}
            }
            return if n == reg::NOTHING { 0 } else { kept };
        }
        let date = self.date(cx);
        let (days, second) = (date.div_euclid(DAY), date.rem_euclid(DAY));
        let (year, month, day) = of_days(days);
        match n {
            reg::SECOND => kept & HIGH | to_bcd(second % 60),
            reg::MINUTE => to_bcd(second / 60 % 60),
            reg::HOUR => to_bcd(second / 3600),
            // The first day of 1970 was a Thursday, and Sunday is 0.
            reg::WEEKDAY => kept & TEST | to_bcd((days + 4).rem_euclid(7)),
            reg::DAY => to_bcd(day),
            reg::MONTH => to_bcd(month),
            _ => to_bcd(year - i64::from(self.setup.base_year)),
        }
    }
    fn put(&mut self, at: usize, value: u8, cx: &mut Cx) {
        let Some(n) = self.register(at) else {
            if !self.is_closed(at) {
                self.keep_at(at, value);
            }
            return;
        };
        let least = |mask: u8, most: i64| Some(from_bcd(value & mask)).filter(|v| *v <= most);
        match n {
            reg::FLAGS | reg::NOTHING => {}
            reg::ALARM_SECOND | reg::ALARM_MINUTE | reg::ALARM_HOUR | reg::ALARM_DAY => {
                let is = match n {
                    reg::ALARM_HOUR => least(0x3f, 23).is_some(),
                    reg::ALARM_DAY => value & 0x3f != 0,
                    _ => least(0x7f, 59).is_some(),
                };
                if is {
                    self.keep(n, value);
                    self.plan(cx);
                }
            }
            reg::INTERRUPTS => {
                self.keep(n, value);
                self.irq(cx);
            }
            reg::WATCHDOG => {
                self.keep(n, value);
                self.look_after(cx);
            }
            reg::CONTROL => self.keep(n, value & !0xa0 | 0x90),
            _ => {
                let date = self.date(cx);
                let (days, second) = (date.div_euclid(DAY), date.rem_euclid(DAY));
                let (year, month, day) = of_days(days);
                let of = |year, month, day, second| to_days(year, month, day) * DAY + second;
                let new = match n {
                    reg::SECOND => least(0x7f, 59).map(|v| date - second % 60 + v),
                    reg::MINUTE => least(0x7f, 59).map(|v| date - (second / 60 % 60 - v) * 60),
                    reg::HOUR => least(0x3f, 23).map(|v| date - (second / 3600 - v) * 3600),
                    reg::DAY => least(0x3f, 39).filter(|v| *v != 0).map(|v| of(year, month, v, second)),
                    reg::MONTH => least(0x1f, 12).filter(|v| *v != 0).map(|v| of(year, v, day, second)),
                    reg::YEAR => least(0xff, 99).map(|v| of(i64::from(self.setup.base_year) + v, month, day, second)),
                    // The day of the week goes by the date.
                    _ => None,
                };
                if let Some(new) = new {
                    self.set_date(new, cx);
                }
                match n {
                    reg::SECOND => {
                        self.keep(n, value & HIGH);
                        let date = self.date(cx);
                        self.s.stopped = (value & HIGH != 0).then_some(date);
                        self.set_date(date, cx);
                    }
                    reg::WEEKDAY => self.keep(n, value & TEST),
                    _ => {}
                }
            }
        }
    }
}

impl Device for M48t59 {
    const NAME: &'static str = "m48t59";
    type Setup = Setup;
    type State = M48t59State;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let data = Buffer::new(setup.model.size());
        Ok(M48t59 { setup, s: M48t59State { data, at: 0, lock: 0, ahead: 0, stopped: None, alarm: None, ends: None } })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        Shape {
            areas: vec![area("m48t59", 4), area("m48t59.nvram", self.setup.model.size() as u64).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut M48t59State {
        &mut self.s
    }
    fn check(&self, s: &M48t59State) -> Result<(), Refused> {
        if s.data.as_slice().len() != self.setup.model.size() {
            return Err(Refused::new("it is of a memory of another size"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.wake(ALARM, self.s.alarm);
        cx.wake(WATCHDOG, self.s.ends);
        self.irq(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if why == Reset::On {
            let clock = (self.clock(cx).0 / Ns::SECOND) as i64;
            let start = self.setup.start.unwrap_or((cx.date().0 / Ns::SECOND) as i64);
            self.s.ahead = start.saturating_add(self.setup.offset).saturating_sub(clock);
        }
        // It has a battery: only what would interrupt a system that has not begun is taken away.
        (self.s.at, self.s.lock, self.s.ends) = (0, 0, None);
        self.keep(reg::FLAGS, 0);
        self.keep(reg::INTERRUPTS, 0);
        self.keep(reg::WATCHDOG, 0);
        self.plan(cx);
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (WHOLE, at) => self.get(at as usize, cx).into(),
            (_, 3) => self.get(self.s.at.into(), cx).into(),
            _ => 0xff,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        let [low, high] = self.s.at.to_le_bytes();
        match (place.area, place.at) {
            (WHOLE, at) => self.put(at as usize, value, cx),
            (_, 0) => self.s.at = u16::from_le_bytes([value, high]),
            (_, 1) => self.s.at = u16::from_le_bytes([low, value]),
            (_, 3) => {
                let at = std::mem::take(&mut self.s.at);
                self.put(at.into(), value, cx);
            }
            _ => {}
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        let now = cx.now();
        if self.s.alarm.is_some_and(|at| at <= now) {
            self.keep(reg::FLAGS, self.byte(reg::FLAGS) | flag::ALARM);
            self.plan(cx);
        }
        if self.s.ends.is_some_and(|at| at <= now) {
            self.s.ends = None;
            self.keep(reg::FLAGS, self.byte(reg::FLAGS) | flag::WATCHDOG);
            if self.byte(reg::WATCHDOG) & HIGH != 0 {
                self.keep(reg::WATCHDOG, 0);
                self.keep(reg::WEEKDAY, self.byte(reg::WEEKDAY) & !TEST);
                self.keep(reg::FLAGS, self.byte(reg::FLAGS) & !flag::WATCHDOG);
                cx.tell(Tell::Watchdog);
            }
        }
        self.resume(cx);
    }
}
