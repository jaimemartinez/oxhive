// From: hw/intc/openpic.c
// Spec: mac.md
// Public: "Open PIC Multiprocessor Interrupt Controller Register Interface Specification" 1.2; NXP, "MPC8544E PowerQUICC III Integrated Processor Reference Manual", chapter 10
//
// Release 10.0.16 of QEMU.
//
// OpenPIC emulation
//
// Copyright (c) 2004 Jocelyn Mayer
//               2011 Alexander Graf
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
// Based on OpenPic implementations:
// - Motorola MPC8245 & MPC8540 user manuals.
// - Motorola Harrier programmer manual
//! OpenPIC, the interrupt controller of the boards of Freescale and of the new Macs: up to 256 sources, the messages between processors, four timers, and in those of Freescale the messages of PCI.
//!
//! What is up for each processor is not kept, but told from the sources each time, so that it cannot be wrong after a register changes. In QEMU a source that changes its processor stays up in the one that it had.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Openpic>();

state! {
    pub struct Source: "openpic-source", version 1 {
        /// Without the bit that says that it is active.
        vector: u32,
        to: u32,
        /// The processors that it goes to now: a message goes away from each one that takes it.
        targets: u32,
        output: u8,
        waits: bool,
    }
}
state! {
    pub struct Processor: "openpic-processor", version 1 {
        priority: u8,
        /// What it took and did not end yet, a bit for each source.
        serves: [u64; WORDS],
    }
}
state! {
    pub struct Timer: "openpic-timer", version 1 {
        /// What it has when it began, and the bit that changes in each round.
        count: u32,
        base: u32,
        from: Option<Ns>,
    }
}
state! {
    pub struct OpenpicState: "openpic", version 1 {
        global: u32,
        /// The processors that are held in reset.
        held: u32,
        spurious: u32,
        frequency: u32,
        sources: Vec<Source>,
        processors: Vec<Processor>,
        timers: [Timer; 4],
        messages: [u32; 8],
    }
}

/// Which one it is, by its number in the option `model`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    /// That of the MPC8544.
    Freescale20 = 1,
    /// That of the P4080 and of `ppce500`.
    Freescale42 = 2,
    /// That of the new Macs.
    KeyLargo = 3,
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub model: Model,
    pub processors: u8,
}

pub struct Openpic {
    setup: Setup,
    s: OpenpicState,
}

/// What enters each processor, in the order of its lines.
pub mod output {
    pub const ORDINARY: u8 = 0;
    pub const CRITICAL: u8 = 1;
    pub const MACHINE_CHECK: u8 = 2;
    pub const RESET: u8 = 4;
    pub const ALL: u8 = 5;
}
const MOST_PROCESSORS: u8 = 32;
/// Sets of 64 for all the sources that the largest has.
const WORDS: usize = 5;
/// The first of the eight sources of the messages of PCI.
pub const MESSAGES: u16 = 224;

const MASKED: u32 = 1 << 31;
const ACTIVE: u32 = 1 << 30;
const MODE: u32 = 1 << 29;
const POLARITY: u32 = 1 << 23;
const BY_LEVEL: u32 = 1 << 22;
const PRIORITY: u32 = 0xf << 16;
/// A timer that does not count; and in what it has, the bit that changes.
const STOPPED: u32 = 1 << 31;
/// 25 MHz.
const TICK: u64 = 40;
/// The least between two rounds of a timer, so that a guest cannot have the machine do nothing else.
const LEAST: u64 = 10_000;

mod area {
    pub const TIMERS: u64 = 0x10f0;
    pub const TIMERS_END: u64 = TIMERS + 0x220;
    pub const MESSAGES: u64 = 0x1600;
    pub const MESSAGES_END: u64 = MESSAGES + 0x200;
    pub const SOURCES: u64 = 0x1_0000;
    pub const SOURCES_END: u64 = SOURCES + 256 * 0x20;
    pub const PROCESSORS: u64 = 0x2_0000;
    /// All that each processor sees as its own, at the beginning of the first area.
    pub const OWN: u64 = 0x100;
}

const FRESH: Timer = Timer { count: 0, base: STOPPED, from: None };
/// What a register that is not there says.
const NOTHING: u32 = u32::MAX;

#[derive(PartialEq, Eq)]
enum Sort {
    Ordinary,
    /// Of inside the chip of Freescale: always by level.
    Inside,
    /// Timers and messages between processors: by edge.
    Special,
}

impl Model {
    fn freescale(self) -> bool {
        self != Model::KeyLargo
    }
    /// The sources from outside. After them come the four messages between processors, and the four timers if it has them.
    fn outside(self) -> u16 {
        if self.freescale() { 256 } else { 64 }
    }
    fn sources(self) -> u16 {
        self.outside() + if self.freescale() { 8 } else { 4 }
    }
    fn vectors(self) -> u32 {
        if self.freescale() { 0xffff } else { 0xff }
    }
    fn modes(self) -> u32 {
        match self {
            Model::Freescale42 => 3 << 29,
            _ => 1 << 29,
        }
    }
    fn sort(self, n: usize) -> Sort {
        match n {
            _ if !self.freescale() => Sort::Ordinary,
            256.. => Sort::Special,
            16.. => Sort::Inside,
            _ => Sort::Ordinary,
        }
    }
}

fn priority(s: &Source) -> u8 {
    (s.vector >> 16 & 0xf) as u8
}

impl Openpic {
    fn all(&self) -> u32 {
        u32::MAX >> (32 - u32::from(self.setup.processors))
    }
    /// Those of 2.0 can send a source to the critical input, and then it cannot be masked.
    fn critical(&self, s: &Source) -> bool {
        self.setup.model == Model::Freescale20 && s.output == output::CRITICAL
    }
    fn active(&self, s: &Source) -> bool {
        s.waits && (s.vector & MASKED == 0 || self.critical(s))
    }
    fn by_level(&self, n: usize) -> bool {
        match self.setup.model.sort(n) {
            Sort::Ordinary => self.s.sources[n].vector & BY_LEVEL != 0,
            Sort::Inside => true,
            Sort::Special => false,
        }
    }
    /// The best of the ordinary ones that are up for a processor, and its priority. If two are the same, the first.
    fn raised(&self, cpu: usize) -> Option<(usize, u8)> {
        let up = |s: &Source| s.output == output::ORDINARY && s.targets >> cpu & 1 != 0 && self.active(s);
        self.s.sources.iter().enumerate().filter(|(_, s)| up(s)).map(|(n, s)| (n, priority(s))).rev().max_by_key(|(_, p)| *p)
    }
    fn serves(&self, cpu: usize) -> Option<(usize, u8)> {
        let serves = &self.s.processors[cpu].serves;
        let one = |(n, s): (usize, &Source)| (serves[n / 64] >> (n % 64) & 1 != 0).then(|| (n, priority(s)));
        self.s.sources.iter().enumerate().filter_map(one).rev().max_by_key(|(_, p)| *p)
    }
    /// The one that a processor would take now.
    fn next(&self, cpu: usize) -> Option<usize> {
        let (n, p) = self.raised(cpu)?;
        (p > self.s.processors[cpu].priority && self.serves(cpu).is_none_or(|(_, s)| p > s)).then_some(n)
    }
    fn tell(&self, cx: &mut Cx) {
        for cpu in 0..usize::from(self.setup.processors) {
            let first = cpu as u16 * u16::from(output::ALL);
            let up = |o: u8| self.s.sources.iter().any(|s| s.output == o && s.targets >> cpu & 1 != 0 && self.active(s));
            cx.set(first, self.next(cpu).is_some());
            cx.set(first + u16::from(output::CRITICAL), up(output::CRITICAL));
            cx.set(first + u16::from(output::MACHINE_CHECK), up(output::MACHINE_CHECK));
            cx.set(first + u16::from(output::RESET), self.s.held >> cpu & 1 != 0);
        }
        for (n, t) in (0..).zip(&self.s.timers) {
            let ends = |f: Ns| f.after((u64::from(t.count & !STOPPED) * TICK).max(LEAST));
            cx.wake(n, t.from.map(ends));
        }
    }
    fn source(&mut self, n: usize, high: bool) {
        let by_level = self.by_level(n);
        let s = &mut self.s.sources[n];
        if by_level {
            s.waits = high;
        } else if high && s.output == output::ORDINARY {
            // One by edge that goes to another input would only be a moment there.
            s.waits = true;
        }
    }
    fn set_to(&mut self, n: usize, value: u32) {
        let (all, cpus) = (self.all(), u32::from(self.setup.processors));
        let twenty = self.setup.model == Model::Freescale20;
        // From bit 30 down, one for each processor, the first of them the highest.
        let critical = if twenty && cpus < 16 { all << (31 - cpus) & !all } else { 0 };
        let Some(s) = self.s.sources.get_mut(n) else { return };
        s.to = value & (all | critical | if twenty { MASKED } else { 0 });
        if s.to & critical != 0 {
            s.output = output::CRITICAL;
            s.targets = (0..cpus).filter(|c| s.to >> (30 - c) & 1 != 0).fold(0, |t, c| t | 1 << c);
        } else {
            if twenty {
                s.output = output::ORDINARY;
            }
            s.targets = s.to & all;
        }
    }
    fn set_vector(&mut self, n: usize, value: u32) {
        let model = self.setup.model;
        let Some(s) = self.s.sources.get_mut(n) else { return };
        let takes = match model.sort(n) {
            Sort::Ordinary => POLARITY | BY_LEVEL,
            Sort::Inside => POLARITY,
            Sort::Special => 0,
        };
        s.vector = value & (MASKED | PRIORITY | takes | model.vectors());
    }
    fn vector(&self, n: usize) -> u32 {
        self.s.sources.get(n).map_or(NOTHING, |s| s.vector | if self.active(s) { ACTIVE } else { 0 })
    }
    fn begin(&mut self) {
        let (model, cpus) = (self.setup.model, self.setup.processors.into());
        self.s = OpenpicState {
            global: 0,
            held: 0,
            spurious: model.vectors(),
            frequency: if model.freescale() { 0 } else { 4_160_000 },
            sources: (0..model.sources()).map(|_| Source { vector: 0, to: 0, targets: 0, output: output::ORDINARY, waits: false }).collect(),
            processors: (0..cpus).map(|_| Processor { priority: 15, serves: [0; WORDS] }).collect(),
            timers: [FRESH; 4],
            messages: [0; 8],
        };
        for n in 0..self.s.sources.len() {
            self.s.sources[n].vector = match model.sort(n) {
                _ if !model.freescale() => MASKED | MODE,
                Sort::Inside => MASKED | POLARITY,
                _ => MASKED,
            };
            // The messages between processors go to nobody.
            let nobody = !model.freescale() || (256..260).contains(&n);
            self.set_to(n, u32::from(!nobody));
        }
    }
    fn take(&mut self, cpu: usize) -> u32 {
        let Some(n) = self.next(cpu) else { return self.s.spurious };
        self.s.processors[cpu].serves[n / 64] |= 1 << (n % 64);
        let (outside, by_level) = (usize::from(self.setup.model.outside()), self.by_level(n));
        let s = &mut self.s.sources[n];
        if !by_level {
            // Messages and timers go to all, and each one takes its own.
            if n >= outside {
                s.targets &= !(1 << cpu);
            }
            s.waits = n >= outside && s.targets != 0;
        }
        s.vector & self.setup.model.vectors()
    }
    fn end(&mut self, cpu: usize) {
        if let Some((n, _)) = self.serves(cpu) {
            self.s.processors[cpu].serves[n / 64] &= !(1 << (n % 64));
        }
    }
    fn own_read(&mut self, cpu: usize, at: u64) -> u32 {
        if cpu >= self.s.processors.len() {
            return NOTHING;
        }
        match at {
            0x80 => self.s.processors[cpu].priority.into(),
            0x90 => cpu as u32,
            0xa0 => self.take(cpu),
            0xb0 => 0,
            _ => NOTHING,
        }
    }
    fn own_write(&mut self, cpu: usize, at: u64, value: u32) {
        if cpu >= self.s.processors.len() {
            return;
        }
        match at {
            0x40 | 0x50 | 0x60 | 0x70 => {
                let n = usize::from(self.setup.model.outside()) + (at as usize - 0x40) / 0x10;
                let all = self.all();
                let s = &mut self.s.sources[n];
                s.targets |= value & all;
                s.waits |= s.targets != 0;
            }
            0x80 => self.s.processors[cpu].priority = value as u8 & 0xf,
            0xb0 => self.end(cpu),
            _ => {}
        }
    }
    fn global_read(&self, at: u64) -> u32 {
        let model = self.setup.model;
        match at {
            0 => match model {
                Model::Freescale20 => 0x0040_0200,
                Model::Freescale42 => 0x0040_0402,
                Model::KeyLargo => NOTHING,
            },
            0x1000 => {
                let inputs = match model {
                    Model::Freescale20 => 80,
                    Model::Freescale42 => 196,
                    Model::KeyLargo => 64,
                };
                // It is of version 1.2.
                (inputs - 1) << 16 | u32::from(self.setup.processors - 1) << 8 | 2
            }
            0x1020 => self.s.global,
            0x1080 | 0x1090 => 0,
            0x10a0 | 0x10b0 | 0x10c0 | 0x10d0 => self.vector(usize::from(model.outside()) + (at as usize - 0x10a0) / 0x10),
            0x10e0 => self.s.spurious,
            _ => NOTHING,
        }
    }
    fn global_write(&mut self, at: u64, value: u32) {
        let model = self.setup.model;
        match at {
            0x1020 if value & MASKED != 0 => self.begin(),
            0x1020 => self.s.global = value & model.modes(),
            0x1090 => self.s.held = value & self.all(),
            0x10a0 | 0x10b0 | 0x10c0 | 0x10d0 => self.set_vector(usize::from(model.outside()) + (at as usize - 0x10a0) / 0x10, value),
            0x10e0 => self.s.spurious = value & model.vectors(),
            _ => {}
        }
    }
    /// Its timer, and which of its registers.
    fn timer(&self, at: u64) -> (usize, usize, u64) {
        let n = (at as usize - 0x10) / 0x40 % 4;
        (n, usize::from(self.setup.model.outside()) + 4 + n, (at - 0x10) & 0x30)
    }
    fn timer_read(&self, at: u64, now: Ns) -> u32 {
        if at == 0 {
            return self.s.frequency;
        }
        let (n, source, register) = self.timer(at);
        let t = &self.s.timers[n];
        match register {
            0 => {
                let gone = t.from.map_or(0, |f| now.since(f) / TICK);
                let left = u64::from(t.count & !STOPPED).saturating_sub(gone) as u32;
                t.count & STOPPED | left
            }
            0x10 => t.base,
            0x20 => self.vector(source),
            _ => self.s.sources.get(source).map_or(NOTHING, |s| s.to),
        }
    }
    fn timer_write(&mut self, at: u64, value: u32, now: Ns) {
        if at == 0 {
            self.s.frequency = value;
            return;
        }
        let (n, source, register) = self.timer(at);
        let t = &mut self.s.timers[n];
        match register {
            0x10 => {
                if (t.base ^ value) & STOPPED != 0 {
                    if value & STOPPED == 0 {
                        t.count = value;
                        // One of nothing does not count.
                        t.from = (value != 0).then_some(now);
                    } else {
                        (t.count, t.from) = (t.count & STOPPED, None);
                    }
                }
                t.base = value;
            }
            0x20 => self.set_vector(source, value),
            0x30 => self.set_to(source, value),
            _ => {}
        }
    }
    fn source_read(&self, at: u64) -> u32 {
        let n = at as usize / 0x20;
        let Some(s) = self.s.sources.get(n) else { return NOTHING };
        match at % 0x20 {
            0 => self.vector(n),
            0x10 => s.to,
            0x18 if self.setup.model == Model::Freescale42 => s.output.into(),
            _ => NOTHING,
        }
    }
    fn source_write(&mut self, at: u64, value: u32) {
        let n = at as usize / 0x20;
        match at % 0x20 {
            0 => self.set_vector(n, value),
            0x10 => self.set_to(n, value),
            0x18 if self.setup.model == Model::Freescale42 => {
                if let Some(s) = self.s.sources.get_mut(n) {
                    // Another one is taken as the ordinary.
                    s.output = Some(value as u8).filter(|o| *o <= output::MACHINE_CHECK).unwrap_or(output::ORDINARY);
                }
            }
            _ => {}
        }
    }
    fn message_read(&mut self, at: u64) -> u32 {
        match at {
            // It is taken by reading it.
            0..=0x70 => {
                let n = at as usize / 0x10;
                self.source(usize::from(MESSAGES) + n, false);
                std::mem::take(&mut self.s.messages[n])
            }
            0x120 => (0..).zip(&self.s.messages).fold(0, |all, (n, m)| all | u32::from(*m != 0) << n),
            _ => 0,
        }
    }
    fn message_write(&mut self, at: u64, value: u32) {
        if at == 0x140 {
            let n = (value >> 29) as usize;
            self.s.messages[n] |= 1 << (value >> 24 & 0x1f);
            self.source(usize::from(MESSAGES) + n, true);
        }
    }
}

impl Device for Openpic {
    const NAME: &'static str = "openpic";
    type Setup = Setup;
    type State = OpenpicState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "model", kind: "number", about: "1 and 2, those of Freescale; 3, that of the new Macs" }, Opt { name: "nb_cpus", kind: "number", about: "how many processors it has" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let model = match options.number("model")? {
            Some(2) => Model::Freescale42,
            Some(3) => Model::KeyLargo,
            // As in QEMU, any other is the first.
            _ => Model::Freescale20,
        };
        Ok(Setup { model, processors: options.fitting("nb_cpus")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        match (setup.model, setup.processors) {
            (_, 0) => Err(Refused::new("it has one processor at least")),
            (_, MOST_PROCESSORS..) if setup.processors > MOST_PROCESSORS => Err(Refused::new(format!("property 'nb_cpus' can be at most {MOST_PROCESSORS}"))),
            (Model::KeyLargo, 2..) => Err(Refused::new("Only UP supported today")),
            _ => {
                let empty = OpenpicState { global: 0, held: 0, spurious: 0, frequency: 0, sources: Vec::new(), processors: Vec::new(), timers: [FRESH; 4], messages: [0; 8] };
                let mut pic = Openpic { setup, s: empty };
                pic.begin();
                Ok(pic)
            }
        }
    }
    /// The first area is that of all; then there is one for each processor with its own registers, that only it sees at the beginning of the first one.
    fn shape(&self) -> Shape {
        let order = if self.setup.model.freescale() { Order::Big } else { Order::Little };
        let area = |name, len| Area::new(name, len).works(Size::Four, Size::Four).order(order);
        let own = (0..self.setup.processors).map(|_| area("own", area::OWN));
        Shape {
            areas: std::iter::once(area("openpic", 0x4_0000)).chain(own).collect(),
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: self.setup.model.sources() }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: u16::from(self.setup.processors) * u16::from(output::ALL) }],
        }
    }
    fn state(&mut self) -> &mut OpenpicState {
        &mut self.s
    }
    fn check(&self, s: &OpenpicState) -> Result<(), Refused> {
        let sources = s.sources.len();
        let there = |serves: &[u64; WORDS]| (0..WORDS * 64).all(|n| n < sources || serves[n / 64] >> (n % 64) & 1 == 0);
        let fine = sources == usize::from(self.setup.model.sources())
            && s.processors.len() == usize::from(self.setup.processors)
            && s.processors.iter().all(|p| p.priority < 16 && there(&p.serves))
            && s.sources.iter().all(|s| s.output <= output::MACHINE_CHECK && s.targets & !self.all() == 0 && s.vector & ACTIVE == 0)
            && s.held & !self.all() == 0;
        if fine { Ok(()) } else { Err(Refused::new("a controller that cannot be like that")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.begin();
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let at = place.at;
        if place.area > 0 {
            let value = self.own_read(usize::from(place.area) - 1, at);
            self.tell(cx);
            return value.into();
        }
        let freescale = self.setup.model.freescale();
        let value = match at {
            area::SOURCES..area::SOURCES_END => self.source_read(at - area::SOURCES),
            area::MESSAGES..area::MESSAGES_END if freescale => {
                if at.is_multiple_of(16) { self.message_read(at - area::MESSAGES) } else { NOTHING }
            }
            // The summary of what waits says nothing in QEMU either.
            area::TIMERS_END..area::SOURCES => 0,
            _ if !at.is_multiple_of(16) => NOTHING,
            0..area::TIMERS => self.global_read(at),
            area::TIMERS..area::TIMERS_END => self.timer_read(at - area::TIMERS, cx.now()),
            area::PROCESSORS.. => self.own_read((at - area::PROCESSORS) as usize >> 12, at & 0xff0),
            _ => 0,
        };
        self.tell(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (at, value) = (place.at, value as u32);
        if place.area > 0 {
            self.own_write(usize::from(place.area) - 1, at, value);
            return self.tell(cx);
        }
        match at {
            area::SOURCES..area::SOURCES_END => self.source_write(at - area::SOURCES, value),
            _ if !at.is_multiple_of(16) => {}
            0..area::TIMERS => self.global_write(at, value),
            area::TIMERS..area::TIMERS_END => self.timer_write(at - area::TIMERS, value, cx.now()),
            area::MESSAGES..area::MESSAGES_END if self.setup.model.freescale() => self.message_write(at - area::MESSAGES, value),
            area::PROCESSORS.. => self.own_write((at - area::PROCESSORS) as usize >> 12, at & 0xff0, value),
            _ => {}
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if usize::from(line) < self.s.sources.len() {
            self.source(line.into(), high);
            self.tell(cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let n = usize::from(timer);
        let now = cx.now();
        let Some(t) = self.s.timers.get_mut(n).filter(|t| t.from.is_some()) else { return };
        t.count = t.base & !STOPPED | (t.count ^ STOPPED) & STOPPED;
        t.from = (t.count & !STOPPED != 0).then_some(now);
        let source = usize::from(self.setup.model.outside()) + 4 + n;
        let all = self.all();
        if let Some(s) = self.s.sources.get_mut(source) {
            // To all that it is for, also those that took the one before.
            if s.output == output::ORDINARY {
                s.targets = s.to & all;
            }
            self.source(source, true);
        }
        self.tell(cx);
    }
}
