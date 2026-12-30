// From: hw/timer/i8254.c
// From: hw/timer/i8254_common.c
// From: hw/audio/pcspk.c
// Public: 82C54 CHMOS Programmable Interval Timer, Intel, October 1994
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2006 Joachim Henke
// Copyright (c) 2012      Jan Kiszka, Siemens AG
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
//! The 8254 of a PC: three counters, and the port 0x61 that opens the third one and looks at it.
//!
//! **It does not drift.** When a counter interrupts is worked out each time from when it was loaded, and never from the time before. If the computer comes late to some of them, they are one.
//!
//! **It wakes once for each interrupt**, and not at all when nobody would notice it: whoever takes its line may say so by `deaf`. The line stays high from one interrupt to just before the next one,
//! where it goes down and up; between both only the counters know how it would really be.
//!
//! What the loudspeaker sounds like is said (`Tell::Tone`) each time that it changes: nobody is awake for it.
//!
//! Counting in tens (BCD) is remembered and not done, as in QEMU.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pit>();

state! {
    /// What a guest can notice of it.
    pub struct PitState: "isa-pit", version 1 {
        counters: [CounterState; 3],
        /// How the line of the first one was last left, and when it goes up again.
        high: bool,
        next: Option<Ns>,
        /// Who does not hear it.
        deaf: [bool; 2],
        /// The HPET has taken its place.
        replaced: bool,
        /// Of the port 0x61: whether the loudspeaker is joined, and the bit that changes at each look.
        sounds: bool,
        refresh: bool,
    }
}
state! {
    pub struct CounterState: "8254 counter", version 1 {
        /// From 1 to 0x10000.
        count: u32,
        /// From when it counts. It has not begun if there is none.
        since: Option<Ns>,
        /// It is stopped with so much already counted, in nanoseconds.
        stopped: Option<u64>,
        gate: bool,
        mode: u8,
        tens: bool,
        /// Which bytes are read and written: 1 the low one, 2 the high one, 3 both.
        access: u8,
        /// Of both, the second one is next.
        second_read: bool,
        second_write: bool,
        /// The low byte that waits for the high one.
        low: u8,
        latched: Fifo<2>,
        status: Option<u8>,
    }
}

/// How many times it counts in a second.
const SPEED: u64 = 1_193_182;
/// It does not interrupt more often than this: a guest that asks for more would get nothing done.
const LEAST: u64 = 20_000;
const TICK: u16 = 0;
/// Of the areas.
const PORT_B: u16 = 1;
/// Of the lines that enter; before it are those of who does not hear.
const REPLACED: u16 = 2;

pub struct Pit {
    setup: Setup,
    s: PitState,
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// How many take its line and say by `deaf` when they do not hear it. If there are none it always interrupts.
    pub listeners: u8,
}

const NEW: CounterState = CounterState {
    count: 0x10000,
    since: None,
    stopped: None,
    gate: true,
    mode: 3,
    tens: false,
    access: 3,
    second_read: false,
    second_write: false,
    low: 0,
    latched: Fifo::new(),
    status: None,
};

fn scaled(n: u64, by: u64, of: u64) -> u64 {
    u64::try_from(u128::from(n) * u128::from(by) / u128::from(of)).unwrap_or(u64::MAX)
}

impl CounterState {
    /// Modes 6 and 7 are 2 and 3.
    fn kind(&self) -> u8 {
        if self.mode > 5 { self.mode & 3 } else { self.mode }
    }
    /// How many times it has counted.
    fn counted(&self, now: Ns) -> Option<u64> {
        let since = self.since?;
        Some(scaled(self.stopped.unwrap_or(now.since(since)), SPEED, Ns::SECOND))
    }
    fn count_now(&self, now: Ns) -> u16 {
        let (count, done) = (u64::from(self.count), self.counted(now).unwrap_or(0));
        let left = match self.kind() {
            2 => count - done % count,
            // By twos, once for each half.
            3 => count - done % count * 2 % count,
            // After the end it goes on from the top.
            _ => count.wrapping_sub(done),
        };
        left as u16
    }
    fn output(&self, now: Ns) -> bool {
        let count = u64::from(self.count);
        let Some(done) = self.counted(now) else {
            // Only the mode 0 begins low.
            return self.kind() != 0;
        };
        match self.kind() {
            0 | 1 => done >= count,
            2 => !self.gate || done % count != count - 1,
            3 => !self.gate || done % count < count.div_ceil(2),
            _ => done != count,
        }
    }
    /// The first time after `now` that its output goes up.
    fn next_rise(&self, now: Ns) -> Option<Ns> {
        let (since, done) = (self.since?, self.counted(now)?);
        if self.stopped.is_some() {
            return None;
        }
        let count = u64::from(self.count);
        let at = |n: u64| since.after(u64::try_from((u128::from(n) * u128::from(Ns::SECOND)).div_ceil(SPEED.into())).unwrap_or(u64::MAX));
        match self.kind() {
            0 | 1 => (done < count).then(|| at(count)),
            4 | 5 => (done <= count).then(|| at(count + 1)),
            _ => {
                let next = at((done / count + 1) * count);
                if next.since(now) >= LEAST {
                    return Some(next);
                }
                let done = scaled(now.after(LEAST).since(since), SPEED, Ns::SECOND);
                Some(at((done / count + 1) * count))
            }
        }
    }
    fn load(&mut self, value: u16, now: Ns) {
        self.count = if value == 0 { 0x10000 } else { value.into() };
        // These two begin with the gate.
        if !matches!(self.kind(), 1 | 5) {
            self.since = Some(now);
            self.stopped = (!self.gate).then_some(0);
        }
    }
    fn set_gate(&mut self, open: bool, now: Ns) {
        if std::mem::replace(&mut self.gate, open) == open {
            return;
        }
        match (self.kind(), open) {
            (1 | 5, true) => self.since = Some(now),
            (1 | 5, false) => {}
            (2 | 3, true) => {
                // It begins again.
                if self.stopped.take().is_some() {
                    self.since = Some(now);
                }
            }
            (_, true) => {
                if let Some(done) = self.stopped.take() {
                    self.since = Some(Ns(now.0.saturating_sub(done)));
                }
            }
            (_, false) => self.stopped = self.since.map(|s| now.since(s)),
        }
    }
    fn latch(&mut self, now: Ns) {
        if self.latched.is_empty() {
            let [low, high] = self.count_now(now).to_le_bytes();
            if self.access & 1 != 0 {
                self.latched.push(low);
            }
            if self.access & 2 != 0 {
                self.latched.push(high);
            }
        }
    }
    fn latch_status(&mut self, now: Ns) {
        if self.status.is_none() {
            let waits = self.since.is_none();
            self.status = Some(u8::from(self.output(now)) << 7 | u8::from(waits) << 6 | self.access << 4 | self.mode << 1 | u8::from(self.tens));
        }
    }
    fn read(&mut self, now: Ns) -> u8 {
        if let Some(status) = self.status.take() {
            return status;
        }
        if let Some(byte) = self.latched.pop() {
            return byte;
        }
        let [low, high] = self.count_now(now).to_le_bytes();
        match self.access {
            1 => low,
            2 => high,
            _ => {
                self.second_read = !self.second_read;
                if self.second_read { low } else { high }
            }
        }
    }
    /// A byte of the count. True if with it the counter is loaded.
    fn write(&mut self, value: u8, now: Ns) -> bool {
        let count = match self.access {
            1 => value.into(),
            2 => u16::from(value) << 8,
            _ => {
                self.second_write = !self.second_write;
                if self.second_write {
                    self.low = value;
                    return false;
                }
                u16::from_le_bytes([self.low, value])
            }
        };
        self.load(count, now);
        true
    }
    fn control(&mut self, value: u8) {
        // It waits for its count.
        *self = CounterState { count: self.count, gate: self.gate, access: value >> 4 & 3, mode: value >> 1 & 7, tens: value & 1 != 0, ..NEW };
    }
}

impl Pit {
    /// What the loudspeaker does: it is moved by the third counter, while the guest leaves both open.
    fn tone(&self) -> Option<u16> {
        let third = &self.s.counters[2];
        (self.s.sounds && third.gate && third.kind() == 3).then_some(third.count as u16)
    }
    fn is_heard(&self) -> bool {
        let n = usize::from(self.setup.listeners);
        !self.s.replaced && (n == 0 || self.s.deaf[..n].contains(&false))
    }
    fn set(&mut self, high: bool, cx: &mut Cx) {
        self.s.high = high;
        cx.set(TICK, high);
    }
    fn rise(&mut self, cx: &mut Cx) {
        self.set(false, cx);
        self.set(true, cx);
    }
    fn wait_for_next(&mut self, now: Ns, cx: &mut Cx) {
        self.s.next = self.s.counters[0].next_rise(now);
        cx.wake(TICK, self.s.next);
    }
    /// Before something changes in the first counter: its line as it really is.
    fn settle(&mut self, now: Ns, cx: &mut Cx) {
        if self.is_heard() {
            if self.s.next.is_some_and(|at| at <= now) {
                self.rise(cx);
            }
            self.set(self.s.counters[0].output(now), cx);
        }
    }
    /// And after it.
    fn go_on(&mut self, now: Ns, cx: &mut Cx) {
        if self.is_heard() {
            self.set(self.s.counters[0].output(now), cx);
            self.wait_for_next(now, cx);
        }
    }
    /// Somebody hears it or not from now on.
    fn hear(&mut self, change: impl FnOnce(&mut PitState), cx: &mut Cx) {
        let before = self.is_heard();
        change(&mut self.s);
        let after = self.is_heard();
        if before == after {
            return;
        }
        let now = cx.now();
        if after {
            // If it went up meanwhile nobody was there to see it, and it is not told now: it waits for the next time.
            if !self.s.counters[0].output(now) {
                self.set(false, cx);
            }
            self.wait_for_next(now, cx);
        } else {
            if self.s.next.is_some_and(|at| at <= now) {
                self.rise(cx);
            }
            self.s.next = None;
            cx.wake(TICK, None);
        }
    }
    fn written(&mut self, place: Place, value: u8, cx: &mut Cx) {
        let now = cx.now();
        if place.area == PORT_B {
            self.s.sounds = value & 2 != 0;
            self.s.counters[2].set_gate(value & 1 != 0, now);
            return;
        }
        match (place.at, value >> 6) {
            (3, 3) => {
                for (_, c) in self.s.counters.iter_mut().enumerate().filter(|(n, _)| value & 2 << n != 0) {
                    if value & 0x20 == 0 {
                        c.latch(now);
                    }
                    if value & 0x10 == 0 {
                        c.latch_status(now);
                    }
                }
            }
            (3, n) if value & 0x30 == 0 => self.s.counters[usize::from(n)].latch(now),
            (3, 0) => {
                self.settle(now, cx);
                self.s.counters[0].control(value);
                self.go_on(now, cx);
            }
            (3, n) => self.s.counters[usize::from(n)].control(value),
            (0, _) => {
                // Only the byte that loads it moves its line.
                if self.s.counters[0].access != 3 || self.s.counters[0].second_write {
                    self.settle(now, cx);
                }
                if self.s.counters[0].write(value, now) {
                    self.go_on(now, cx);
                }
            }
            (n, _) => {
                self.s.counters[if n == 1 { 1 } else { 2 }].write(value, now);
            }
        }
    }
}

impl Device for Pit {
    const NAME: &'static str = "isa-pit";
    type Setup = Setup;
    type State = PitState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "listeners", kind: "number", about: "how many of those that take its line say when they do not hear it: 0 to 2" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { listeners: options.fitting("listeners")?.unwrap_or(0) })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.listeners > 2 {
            return Err(Refused::new(format!("listeners={}: no more than 2", setup.listeners)));
        }
        let s = PitState { counters: [NEW; 3], high: false, next: None, deaf: [false; 2], replaced: false, sounds: false, refresh: false };
        Ok(Pit { setup, s })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        Shape {
            areas: vec![area("pit", 4), area("pcspk", 1)],
            lines_in: vec![Lines { name: "deaf", first: 0, count: 2 }, Lines { name: "replaced", first: REPLACED, count: 1 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: TICK, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut PitState {
        &mut self.s
    }

    fn check(&self, s: &PitState) -> Result<(), Refused> {
        let good = s.counters.iter().all(|c| (1..=0x10000).contains(&c.count) && c.mode < 8 && (1..4).contains(&c.access) && (c.since.is_some() || c.stopped.is_none()));
        if good { Ok(()) } else { Err(Refused::new("a counter has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(TICK, self.s.high);
        cx.wake(TICK, self.s.next);
        cx.tell(Tell::Tone(self.tone()));
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        let now = cx.now();
        let new = CounterState { since: Some(now), ..NEW };
        let mut third = new.clone();
        third.set_gate(false, now);
        self.s = PitState { counters: [new.clone(), new, third], high: false, next: None, deaf: [false; 2], replaced: false, sounds: false, refresh: false };
        self.go_on(now, cx);
        cx.tell(Tell::Tone(None));
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        if place.area == PORT_B {
            let third = &self.s.counters[2];
            let output = third.output(cx.now());
            self.s.refresh = !self.s.refresh;
            return u64::from(third.gate) | u64::from(self.s.sounds) << 1 | u64::from(self.s.refresh) << 4 | u64::from(output) << 5;
        }
        match self.s.counters.get_mut(place.at as usize) {
            Some(c) => c.read(cx.now()).into(),
            // The control is only written.
            None => 0,
        }
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let before = self.tone();
        self.written(place, value as u8, cx);
        let tone = self.tone();
        if tone != before {
            cx.tell(Tell::Tone(tone));
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        self.hear(
            |s| match line {
                REPLACED => s.replaced = high,
                n => {
                    if let Some(d) = s.deaf.get_mut(usize::from(n)) {
                        *d = high;
                    }
                }
            },
            cx,
        );
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        let now = cx.now();
        self.rise(cx);
        self.wait_for_next(now, cx);
    }
}
