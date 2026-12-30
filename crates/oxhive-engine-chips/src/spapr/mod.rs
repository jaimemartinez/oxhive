// From: hw/ppc/spapr_events.c
// Spec: docs/engine-specs/pseries-calls.md
// Public: Linux on Power Architecture Reference, "Error and Event Notification"
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition (aka sPAPR) hardware System Emulator
//
// RTAS events handling
//
// Copyright (c) 2012 David Gibson, IBM Corporation.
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
//
//! What a partition has that is of none of its devices: what it is told of (that somebody pressed the button, that something was plugged) until its guest asks for it, and its way to turn itself off.
//!
//! The guest reaches it by the calls of the firmware, that are done by who has its registers.
use crate::spapr_drc::Sort;
use crate::spapr_rtc::date;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Spapr>();

state! {
    pub struct Event: "spapr-event", version 1 {
        summary: u32,
        /// What goes after the first eight bytes.
        log: Vec<u8>,
    }
}
state! {
    pub struct SpaprState: "spapr", version 1 {
        waits: Vec<Event>,
        /// The one that was taken, until all of it is read.
        taken: Vec<u8>,
        /// The number of the next one.
        number: u32,
        /// What is plugged has its own interrupt: the guest said that it knows it.
        apart: bool,
        /// How many nanoseconds the guest has put its clock ahead.
        ahead: u64,
    }
}

/// Its registers, big endian.
pub mod register {
    /// Written: what the machine does, of [`super::power`].
    pub const POWER: u64 = 0;
    /// Written: the guest is told again of what waits.
    pub const SCAN: u64 = 4;
    /// Written, a bit for each class: the first one that waits of any of them is taken.
    pub const TAKE: u64 = 8;
    /// How many bytes the one that was taken has, from [`TAKEN`] on. 0 if there was none.
    pub const LEN: u64 = 0xc;
    /// Written: 1 if what is plugged has its own interrupt.
    pub const APART: u64 = 0x10;
    /// Written, the number of a connector: that something was plugged in it.
    pub const PLUGGED: u64 = 0x14;
    /// And that it is asked to go.
    pub const ASKED: u64 = 0x18;
    /// Written: what waits of what is plugged is forgotten.
    pub const FORGET: u64 = 0x1c;
    /// 64 bits: how far ahead the clock of the guest is.
    pub const AHEAD: u64 = 0x20;
    pub const TAKEN: u64 = 0x100;
    pub const END: u64 = 0x200;
}
pub mod power {
    pub const OFF: u32 = 1;
    pub const RESTART: u32 = 2;
    pub const CRASHED: u32 = 3;
}
/// Which class each one is, in the masks of the calls.
pub mod class {
    pub const POWER: u32 = 1 << 30;
    pub const PLUGS: u32 = 1 << 28;
}
/// Its interrupts, by edge.
pub mod line {
    pub const POWER: u16 = 0;
    pub const PLUGS: u16 = 1;
    /// What enters it: somebody presses the button.
    pub const BUTTON: u16 = 0;
}

/// Version 6, an event, not recovered, and there is more after it.
const SUMMARY: u32 = 0x0600_0000 | 0x0020_0000 | 0x0010_0000 | 0x0004_0000;
const TYPE_POWER: u32 = 0x40;
/// Of plugging, and that is also who says it.
const TYPE_PLUGS: u32 = 0xe5 | 0x6000;
/// The first part, that goes with all of them: the heads of version 6.
const HEAD: usize = 16 + 48 + 24;
const LOG: usize = HEAD + 20;
/// As many as may wait: a guest that never asks does not take all the memory.
const MOST: usize = 1024;

/// A number of up to two digits, one in each half.
fn digits(n: u32) -> u8 {
    (n / 10 % 10 << 4 | n % 10) as u8
}

impl Spapr {
    /// The class that asks for an event now.
    fn class(&self, e: &Event) -> u32 {
        if e.summary & 0xff == TYPE_PLUGS & 0xff && self.s.apart { class::PLUGS } else { class::POWER }
    }
    fn pulse(cx: &mut Cx, class: u32) {
        let line = if class == class::PLUGS { line::PLUGS } else { line::POWER };
        cx.set(line, true);
        cx.set(line, false);
    }
    fn scan(&self, cx: &mut Cx) {
        for class in [class::POWER, class::PLUGS] {
            if self.s.waits.iter().any(|e| self.class(e) == class) {
                Spapr::pulse(cx, class);
            }
        }
    }
    /// `about`: the part of the system that it is of, and what happened to it. `last`: the last part, with its name and its version.
    fn add(&mut self, kind: u32, about: [u8; 2], last: ([u8; 2], u8, [u8; 12]), cx: &mut Cx) {
        if self.s.waits.len() >= MOST {
            return;
        }
        let mut log = Vec::with_capacity(LOG);
        // It is good and new, big endian; a log of the platform; of IBM.
        log.extend([0x80 | 0x04 | 0x02, 0, 0x80 | 0x0e]);
        log.extend([0; 9]);
        log.extend(*b"IBM\0");
        let part = |log: &mut Vec<u8>, name: [u8; 2], len: u16, version: u8| {
            log.extend(name);
            log.extend(len.to_be_bytes());
            log.extend([version, 0, 0, 0]);
        };
        part(&mut log, *b"PH", 48, 0);
        let [year, month, day, hour, minute, second] = date(cx.date().0.wrapping_add(self.s.ahead) / Ns::SECOND);
        log.extend([year / 100, year % 100, month, day, hour, minute, second, 0].map(digits));
        log.extend([0; 8]);
        // Who made it, the hypervisor, and how many parts there are.
        log.extend([b'H', 0, 0, 3]);
        log.extend([0; 12]);
        log.extend(self.s.number.to_be_bytes());
        log.extend([0; 4]);
        self.s.number = self.s.number.wrapping_add(1);
        part(&mut log, *b"UH", 24, 0);
        log.extend([about[0], 0, 0, about[1]]);
        log.extend([0; 12]);
        part(&mut log, last.0, 20, last.1);
        log.extend(last.2);
        let event = Event { summary: SUMMARY | kind, log };
        let class = self.class(&event);
        self.s.waits.push(event);
        Spapr::pulse(cx, class);
    }
    fn button(&mut self, cx: &mut Cx) {
        // Turn off, as is usual, and only this partition.
        self.add(TYPE_POWER, [0xa0, 0xd0], (*b"EP", 2, [3, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]), cx);
    }
    fn plugs(&mut self, connector: u32, comes: bool, cx: &mut Cx) {
        let kind = match Sort::of(connector) {
            Some(Sort::Core) => 1,
            Some(Sort::Memory) => 2,
            Some(Sort::Bridge) => 4,
            Some(Sort::Place) => 5,
            Some(Sort::KeptMemory) => 6,
            None => return,
        };
        let mut last = [0; 12];
        // It is said by its number.
        last[..3].copy_from_slice(&[kind, if comes { 1 } else { 2 }, 2]);
        last[4..8].copy_from_slice(&connector.to_be_bytes());
        self.add(TYPE_PLUGS, [0x80, 0], (*b"HP", 1, last), cx);
    }
    fn take(&mut self, mask: u32) {
        self.s.taken.clear();
        if let Some(n) = self.s.waits.iter().position(|e| self.class(e) & mask != 0) {
            let e = self.s.waits.remove(n);
            self.s.taken.extend(e.summary.to_be_bytes());
            self.s.taken.extend((e.log.len() as u32).to_be_bytes());
            self.s.taken.extend(e.log);
        }
    }
}

#[derive(Default)]
pub struct Spapr {
    s: SpaprState,
}
impl Default for SpaprState {
    fn default() -> SpaprState {
        SpaprState { waits: Vec::new(), taken: Vec::new(), number: 0, apart: false, ahead: 0 }
    }
}

impl Device for Spapr {
    const NAME: &'static str = "spapr";
    type Setup = ();
    type State = SpaprState;

    const OPTIONS: &'static [Opt] = &[];
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Spapr::default())
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("spapr", register::END).accepts(Size::One, Size::Eight).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![Lines { name: "button", first: line::BUTTON, count: 1 }],
            lines_out: vec![Lines { name: "events", first: line::POWER, count: 2 }],
        }
    }
    fn state(&mut self) -> &mut SpaprState {
        &mut self.s
    }
    fn check(&self, s: &SpaprState) -> Result<(), Refused> {
        let whole = |e: &Event| e.log.len() == LOG && matches!(e.summary & 0xff, 0x40 | 0xe5);
        if s.waits.len() > MOST || !s.waits.iter().all(whole) || !matches!(s.taken.len(), 0 | TAKEN) {
            return Err(Refused::new("events that no partition has"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    /// The clock and the numbers go on.
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = SpaprState { number: self.s.number, ahead: self.s.ahead, ..SpaprState::default() };
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match place.at {
            register::LEN => self.s.taken.len() as u64,
            register::AHEAD => self.s.ahead >> 32,
            at if at == register::AHEAD + 4 => self.s.ahead & 0xffff_ffff,
            at @ register::TAKEN.. => {
                let from = (at - register::TAKEN) as usize;
                let byte = |n| u64::from(self.s.taken.get(from + n).copied().unwrap_or(0));
                (0..4).fold(0, |all, n| all << 8 | byte(n))
            }
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let word = value as u32;
        match place.at {
            register::POWER => match word {
                power::OFF => cx.tell(Tell::PowerOff),
                power::RESTART => cx.tell(Tell::Restart),
                power::CRASHED => cx.tell(Tell::Crashed { loaded: false }),
                _ => {}
            },
            register::SCAN => self.scan(cx),
            register::TAKE => self.take(word),
            register::APART => self.s.apart = word & 1 != 0,
            register::PLUGGED => self.plugs(word, true, cx),
            register::ASKED => self.plugs(word, false, cx),
            register::FORGET => self.s.waits.retain(|e| e.summary & 0xff != TYPE_PLUGS & 0xff),
            register::AHEAD => self.s.ahead = self.s.ahead & 0xffff_ffff | u64::from(word) << 32,
            at if at == register::AHEAD + 4 => self.s.ahead = self.s.ahead >> 32 << 32 | u64::from(word),
            _ => {}
        }
    }
    fn line(&mut self, _: u16, high: bool, cx: &mut Cx) {
        if high {
            self.button(cx);
        }
    }
}
/// The whole of one, as the guest reads it.
const TAKEN: usize = 8 + LOG;
const _: () = assert!(TAKEN as u64 <= register::END - register::TAKEN);
