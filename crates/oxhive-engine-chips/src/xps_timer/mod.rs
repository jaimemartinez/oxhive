// From: hw/timer/xilinx_timer.c
// Public: Xilinx, DS573 "XPS Timer/Counter"
//
// Release 10.0.16 of QEMU.
//
// QEMU model of the Xilinx timer block.
//
// Copyright (c) 2009 Edgar E. Iglesias.
//
// DS573: https://docs.amd.com/v/u/en-US/xps_timer
// LogiCORE IP XPS Timer/Counter (v1.02a)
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
//! The two timers that Xilinx gives for its boards, with one interrupt for both. Each one counts up or down from a value that is written, and ends or begins again when it goes round.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<XpsTimer>();

state! {
    pub struct One: "xps-timer-one", version 1 {
        control: u32,
        load: u32,
        /// How much was left when it began, or now if it does not run.
        left: u32,
        /// When it began.
        from: Option<Ns>,
    }
}
state! {
    pub struct XpsTimerState: "xlnx.xps-timer", version 1 {
        timers: [One; 2],
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub order: Order,
    pub frequency: u32,
    /// How many there are: one or two.
    pub timers: u8,
}

pub struct XpsTimer {
    setup: Setup,
    s: XpsTimerState,
}

mod register {
    pub const CONTROL: u64 = 0;
    pub const LOAD: u64 = 1;
    pub const COUNT: u64 = 2;
}
mod control {
    pub const DOWN: u32 = 1 << 1;
    /// It begins again.
    pub const AGAIN: u32 = 1 << 4;
    pub const INTERRUPTS: u32 = 1 << 6;
    pub const RUNS: u32 = 1 << 7;
    /// It went round. Written, it is taken away.
    pub const ROUND: u32 = 1 << 8;
    pub const ALL: u32 = 0x7ff;
}
/// The least between two rounds, so that a guest cannot have the machine do nothing else.
const LEAST: u64 = 10_000;
const SECOND: u128 = 1_000_000_000;

const FRESH: One = One { control: 0, load: 0, left: 0, from: None };

impl XpsTimer {
    fn ends(&self, one: &One) -> Option<Ns> {
        let takes = (u128::from(one.left) * SECOND).div_ceil(self.setup.frequency.into()) as u64;
        one.from.map(|f| Ns(f.0.saturating_add(takes.max(LEAST))))
    }
    fn left(&self, one: &One, now: Ns) -> u32 {
        let Some(from) = one.from else { return one.left };
        let gone = u128::from(now.0.saturating_sub(from.0)) * u128::from(self.setup.frequency) / SECOND;
        one.left.saturating_sub(u32::try_from(gone).unwrap_or(u32::MAX))
    }
    fn begin(&mut self, n: usize, now: Ns) {
        let one = &mut self.s.timers[n];
        one.left = if one.control & control::DOWN != 0 { one.load } else { !one.load };
        one.from = Some(now);
    }
    fn tell(&self, cx: &mut Cx) {
        for (n, one) in (0..).zip(&self.s.timers) {
            cx.wake(n, self.ends(one));
        }
        let both = control::ROUND | control::INTERRUPTS;
        cx.set(0, self.s.timers.iter().any(|t| t.control & both == both));
    }
}

impl Device for XpsTimer {
    const NAME: &'static str = "xlnx.xps-timer";
    type Setup = Setup;
    type State = XpsTimerState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "endianness", kind: "text", about: "big or little" },
        Opt { name: "clock-frequency", kind: "number", about: "how many times it counts in a second" },
        Opt { name: "one-timer-only", kind: "number", about: "1: there is only one" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let order = match options.text("endianness") {
            None | Some("big") => Order::Big,
            Some("little") => Order::Little,
            Some(_) => return Err(Refused::new("xlnx.xps-timer property 'endianness' must be set to 'big' or 'little'")),
        };
        Ok(Setup { order, frequency: options.fitting("clock-frequency")?.unwrap_or(62_000_000), timers: if options.number("one-timer-only")?.unwrap_or(0) == 0 { 2 } else { 1 } })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.frequency == 0 || !(1..=2).contains(&setup.timers) {
            return Err(Refused::new("it has one timer or two, and they count"));
        }
        Ok(XpsTimer { setup, s: XpsTimerState { timers: [FRESH; 2] } })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("xlnx.xps-timer", 16 * u64::from(self.setup.timers)).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(self.setup.order)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut XpsTimerState {
        &mut self.s
    }
    fn check(&self, s: &XpsTimerState) -> Result<(), Refused> {
        let there = usize::from(self.setup.timers);
        if s.timers[there..].iter().all(|t| *t == FRESH) { Ok(()) } else { Err(Refused::new("there is no second timer")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s.timers = [FRESH; 2];
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let Some(one) = self.s.timers.get(place.at as usize / 16) else { return 0 };
        u64::from(match place.at / 4 % 4 {
            register::CONTROL => one.control,
            register::LOAD => one.load,
            register::COUNT => {
                let left = self.left(one, cx.now());
                if one.control & control::DOWN != 0 { left } else { !left }
            }
            _ => 0,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (n, value) = (place.at as usize / 16, value as u32);
        if n >= self.s.timers.len() {
            return;
        }
        match place.at / 4 % 4 {
            register::CONTROL => {
                let now = cx.now();
                // As the datasheet says, without that bit it stops where it is. In QEMU it goes on.
                let left = self.left(&self.s.timers[n], now);
                let one = &mut self.s.timers[n];
                let round = one.control & !value & control::ROUND;
                (one.control, one.left, one.from) = (value & control::ALL & !control::ROUND | round, left, None);
                if value & control::RUNS != 0 {
                    self.begin(n, now);
                }
            }
            register::LOAD => self.s.timers[n].load = value,
            _ => return,
        }
        self.tell(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let n = usize::from(timer);
        let now = cx.now();
        let Some(one) = self.s.timers.get_mut(n).filter(|t| t.from.is_some()) else { return };
        one.control |= control::ROUND;
        (one.left, one.from) = (0, None);
        if one.control & control::AGAIN != 0 {
            self.begin(n, now);
        }
        self.tell(cx);
    }
}
