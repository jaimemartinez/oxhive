// From: hw/intc/xics.c
// From: hw/intc/xics_spapr.c
// Public: Linux on Power Architecture Reference, "Platform Interrupt Controller"
// Spec: docs/engine-specs/pseries-calls.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition (aka sPAPR) hardware System Emulator
//
// PAPR Virtualized Interrupt System, aka ICS/ICP aka xics
//
// Copyright (c) 2010,2011 David Gibson, IBM Corporation.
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
//! XICS: the sources of interrupts, each with who gets it and how urgent it is, and for each processor the one that it has before it, its own urgency and the calls of the others.
//!
//! A processor sees its registers as those of the machines without a hypervisor have them ([`REGISTERS`] for each one), and whoever makes the calls of the hypervisor for a guest uses the same. The sources are set
//! by registers of our own ([`source`]), that no guest sees.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Xics>();

state! {
    /// What a processor has before it.
    pub struct Presented: "icp/server", version 1 {
        /// Its own urgency in the high 8 bits, and the interrupt that it is given in the others: 0 is none.
        xirr: u32,
        /// How urgent that one is.
        pending_priority: u8,
        /// The most urgent call of another processor.
        mfrr: u8,
    }
}
state! {
    pub struct XicsState: "xics", version 1 {
        icp: Vec<Presented>,
        /// Those of [`source`], one after another.
        irqs: Buffer,
        /// How each line that enters is.
        lines: Vec<u32>,
    }
}

/// The registers of a processor are so far from those of the next one.
pub const REGISTERS: u64 = 0x1000;
/// In the registers of a processor.
pub mod register {
    /// Reads what it is given, and nothing changes.
    pub const POLL: u64 = 0;
    /// Four bytes: read, it takes the interrupt; written, it has ended with it. One byte written: its urgency.
    pub const XIRR: u64 = 4;
    /// One byte: the call of another one.
    pub const MFRR: u64 = 12;
}
/// The registers of a source, 8 bytes each, as they are in the state and in this order: who gets it (32 bits), how urgent, how urgent it was before it was closed, how it is, and what it is.
pub mod source {
    pub const LEN: usize = 8;
    /// The high 32 bits, how urgent and how urgent before are taken; the rest is of `KIND`.
    pub const ROUTE: u64 = 0;
    pub const PRIORITY: usize = 4;
    pub const SAVED: usize = 5;
    pub const STATUS: usize = 6;
    /// One byte written: 0 lets it go, `LEVEL` and `MESSAGE` take it.
    pub const KIND: usize = 7;
    pub const LEVEL: u8 = 1;
    pub const MESSAGE: u8 = 2;

    pub const ASSERTED: u8 = 1;
    pub const SENT: u8 = 2;
    pub const REJECTED: u8 = 4;
    pub const MASKED_PENDING: u8 = 8;
}
/// This urgency is that of nothing.
pub const LEAST: u8 = 0xff;
/// The interrupt that is a call of another processor.
pub const CALL: u32 = 2;
/// The most sources that it may have, and processors.
pub const MOST_SOURCES: u16 = 0x8000;
pub const MOST_SERVERS: u16 = 4096;

pub const ICP: u16 = 0;
pub const ICS: u16 = 1;

#[derive(Clone, Debug)]
pub struct XicsSetup {
    /// The number of each processor for the guest, in their order: the line out of each one is its place in this list.
    pub servers: Vec<u32>,
    /// The number of the first source, and how many there are.
    pub first: u32,
    pub sources: u16,
    /// Those that are taken from the beginning, as (number, `source::LEVEL` or `source::MESSAGE`).
    pub taken: Vec<(u32, u8)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Source {
    server: u32,
    priority: u8,
    saved: u8,
    status: u8,
    kind: u8,
}
impl Source {
    fn of(b: &[u8]) -> Source {
        let &[a, b, c, d, priority, saved, status, kind] = b else { return Source { server: 0, priority: LEAST, saved: LEAST, status: 0, kind: 0 } };
        Source { server: u32::from_be_bytes([a, b, c, d]), priority, saved, status, kind }
    }
    fn bytes(self) -> [u8; source::LEN] {
        let [a, b, c, d] = self.server.to_be_bytes();
        [a, b, c, d, self.priority, self.saved, self.status, self.kind]
    }
    /// It has something to give, and nobody took it when it was given.
    fn waits(self) -> bool {
        match self.kind {
            source::LEVEL => self.priority != LEAST && self.status & (source::ASSERTED | source::SENT) == source::ASSERTED,
            _ => self.status & source::REJECTED != 0,
        }
    }
}

pub struct Xics {
    setup: XicsSetup,
    s: XicsState,
    /// Which sources wait ([`Source::waits`]), to find them without looking at all. It follows from the state.
    waiting: Vec<u64>,
    /// The place in the list of each number of processor, by their order.
    servers: Vec<(u32, u16)>,
}

impl Xics {
    fn get(&self, n: usize) -> Source {
        Source::of(self.s.irqs.as_slice().get(n * source::LEN..).and_then(|b| b.get(..source::LEN)).unwrap_or_default())
    }
    fn put(&mut self, n: usize, to: Source) {
        let Some(b) = self.s.irqs.piece(n * source::LEN, source::LEN) else { return };
        b.copy_from_slice(&to.bytes());
        if let Some(w) = self.waiting.get_mut(n / 64) {
            *w = *w & !(1 << (n % 64)) | u64::from(to.waits()) << (n % 64);
        }
    }
    fn number(&self, n: usize) -> u32 {
        self.setup.first + n as u32
    }
    /// The place of a source by its number.
    fn place_of(&self, number: u32) -> Option<usize> {
        number.checked_sub(self.setup.first).filter(|n| *n < self.setup.sources.into()).map(|n| n as usize)
    }
    /// The next one that waits, from that one on.
    fn next_waiting(&self, from: usize) -> Option<usize> {
        let first = self.waiting.get(from / 64)? >> (from % 64) << (from % 64);
        let rest = self.waiting.iter().enumerate().skip(from / 64 + 1).map(|(n, w)| (n, *w));
        std::iter::once((from / 64, first)).chain(rest).find(|(_, w)| *w != 0).map(|(n, w)| n * 64 + w.trailing_zeros() as usize)
    }

    /// Nobody took it: it is given again when a processor may take it.
    fn reject(&mut self, number: u32) {
        let Some(n) = self.place_of(number) else { return };
        let mut one = self.get(n);
        match one.kind {
            source::MESSAGE => one.status |= source::REJECTED,
            source::LEVEL => one.status &= !source::SENT,
            _ => {}
        }
        self.put(n, one);
    }
    /// Gives a source to its processor.
    fn give(&mut self, n: usize) {
        let (one, number) = (self.get(n), self.number(n));
        let p = self.servers.binary_search_by_key(&one.server, |s| s.0).ok().and_then(|at| self.s.icp.get_mut(usize::from(self.servers[at].1)));
        let Some(p) = p else { return self.reject(number) };
        let has = p.xirr & 0xff_ffff;
        if u32::from(one.priority) >= p.xirr >> 24 || has != 0 && p.pending_priority <= one.priority {
            return self.reject(number);
        }
        p.xirr = p.xirr & 0xff00_0000 | number & 0xff_ffff;
        p.pending_priority = one.priority;
        // The one that it had goes back, but a call of another processor: that one is in `mfrr`.
        self.reject(has);
    }
    /// What waits is given again.
    fn again(&mut self) {
        let mut from = 0;
        while let Some(n) = self.next_waiting(from) {
            let mut one = self.get(n);
            if one.kind == source::LEVEL {
                one.status |= source::SENT;
            } else {
                one.status &= !source::REJECTED;
            }
            self.put(n, one);
            if one.priority != LEAST {
                self.give(n);
            }
            from = n + 1;
        }
    }
    /// The calls of others, against what a processor has before it.
    fn calls(&mut self, p: usize) {
        let Some(icp) = self.s.icp.get_mut(p) else { return };
        let has = icp.xirr & 0xff_ffff;
        if u32::from(icp.mfrr) >= icp.xirr >> 24 || has != 0 && icp.pending_priority <= icp.mfrr {
            return;
        }
        icp.xirr = icp.xirr & 0xff00_0000 | CALL;
        icp.pending_priority = icp.mfrr;
        self.reject(has);
    }
    fn set_urgency(&mut self, p: usize, to: u8) {
        let Some(icp) = self.s.icp.get_mut(p) else { return };
        let (before, has) = ((icp.xirr >> 24) as u8, icp.xirr & 0xff_ffff);
        icp.xirr = u32::from(to) << 24 | has;
        if to < before {
            if has != 0 && to <= icp.pending_priority {
                icp.xirr &= 0xff00_0000;
                icp.pending_priority = LEAST;
                self.reject(has);
            }
        } else if has == 0 {
            self.calls(p);
            self.again();
        }
    }
    fn ends(&mut self, p: usize, xirr: u32) {
        let Some(icp) = self.s.icp.get_mut(p) else { return };
        icp.xirr = icp.xirr & 0xff_ffff | xirr & 0xff00_0000;
        let free = icp.xirr & 0xff_ffff == 0;
        if let Some(n) = self.place_of(xirr & 0xff_ffff) {
            let mut one = self.get(n);
            if one.kind == source::LEVEL {
                one.status &= !source::SENT;
                self.put(n, one);
            }
        }
        if free {
            self.calls(p);
            self.again();
        }
    }

    fn message_of(&mut self, n: usize) {
        let mut one = self.get(n);
        if one.kind != source::MESSAGE {
            return;
        }
        if one.priority == LEAST {
            one.status |= source::MASKED_PENDING;
            self.put(n, one);
        } else {
            self.give(n);
        }
    }
    fn level_of(&mut self, n: usize, high: bool) {
        let mut one = self.get(n);
        one.status = if high { one.status | source::ASSERTED } else { one.status & !source::ASSERTED };
        self.put(n, one);
        self.offer(n);
    }
    /// One of level that is up and that nobody has.
    fn offer(&mut self, n: usize) {
        let mut one = self.get(n);
        if one.kind == source::LEVEL && one.waits() {
            one.status |= source::SENT;
            self.put(n, one);
            self.give(n);
        }
    }
    fn route(&mut self, n: usize, server: u32, priority: u8, saved: u8) {
        let mut one = Source { server, priority, saved, ..self.get(n) };
        let pending = one.kind == source::MESSAGE && one.status & source::MASKED_PENDING != 0 && priority != LEAST;
        if pending {
            one.status &= !source::MASKED_PENDING;
        }
        self.put(n, one);
        if pending {
            self.give(n);
        }
        self.offer(n);
    }

    fn lines(&self, cx: &mut Cx) {
        (0u16..).zip(&self.s.icp).for_each(|(n, p)| cx.set(n, p.xirr & 0xff_ffff != 0));
    }
}

impl Device for Xics {
    const NAME: &'static str = "xics";
    type Setup = XicsSetup;
    type State = XicsState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "nr-irqs", kind: "number", about: "how many sources, from 0x1000 on" }, Opt { name: "nr-servers", kind: "number", about: "how many processors" }];
    fn setup(o: &Options) -> Result<XicsSetup, Refused> {
        let servers: u16 = o.fitting("nr-servers")?.unwrap_or(1);
        Ok(XicsSetup { servers: (0..servers.into()).collect(), first: 0x1000, sources: o.fitting("nr-irqs")?.unwrap_or(0x1000), taken: Vec::new() })
    }
    fn new(setup: XicsSetup) -> Result<Self, Refused> {
        if setup.sources == 0 || setup.sources > MOST_SOURCES || setup.servers.is_empty() || setup.servers.len() > MOST_SERVERS.into() {
            return Err(Refused::new(format!("XICS has 1 to {MOST_SOURCES} sources and 1 to {MOST_SERVERS} processors")));
        }
        // 0 to 15 are of the processors, and a number has 24 bits.
        if setup.first < 16 || setup.first > 0xff_0000 {
            return Err(Refused::new("the first source of XICS is not there"));
        }
        let mut servers: Vec<_> = setup.servers.iter().copied().zip(0u16..).collect();
        servers.sort_unstable();
        if servers.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(Refused::new("two processors have the same number"));
        }
        let n = usize::from(setup.sources);
        let none = Presented { xirr: 0, pending_priority: LEAST, mfrr: LEAST };
        let mut x = Xics {
            s: XicsState { icp: vec![none; setup.servers.len()], irqs: Buffer::new(n * source::LEN), lines: vec![0; n.div_ceil(32)] },
            waiting: vec![0; n.div_ceil(64)],
            servers,
            setup,
        };
        for (number, kind) in x.setup.taken.clone() {
            let n = x.place_of(number).filter(|_| matches!(kind, source::LEVEL | source::MESSAGE)).ok_or_else(|| Refused::new(format!("there is no source {number:#x} of that kind")))?;
            x.put(n, Source { server: 0, priority: LEAST, saved: LEAST, status: 0, kind });
        }
        Ok(x)
    }
    fn shape(&self) -> Shape {
        let icp = Area::new("icp", self.setup.servers.len() as u64 * REGISTERS).order(Order::Big);
        let ics = Area::new("ics", u64::from(self.setup.sources) * source::LEN as u64).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(Order::Big);
        Shape {
            areas: vec![icp, ics],
            // A message has the number of its source in `data`.
            lines_in: vec![Lines { name: "irq", first: 0, count: self.setup.sources }, Lines { name: "messages", first: self.setup.sources, count: 1 }],
            lines_out: vec![Lines { name: "processors", first: 0, count: self.setup.servers.len() as u16 }],
        }
    }
    fn state(&mut self) -> &mut XicsState {
        &mut self.s
    }
    fn check(&self, s: &XicsState) -> Result<(), Refused> {
        let kinds = s.irqs.as_slice().chunks(source::LEN).all(|c| Source::of(c).kind <= source::MESSAGE);
        if s.icp.len() != self.s.icp.len() || s.irqs.as_slice().len() != self.s.irqs.as_slice().len() || s.lines.len() != self.s.lines.len() || !kinds {
            return Err(Refused::new("it is of another XICS, with other processors or other sources"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        for n in 0..usize::from(self.setup.sources) {
            self.put(n, self.get(n));
        }
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        for n in 0..usize::from(self.setup.sources) {
            let one = self.get(n);
            // What each one is does not change; one of nobody has zeros.
            let least = if one.kind == 0 { 0 } else { LEAST };
            let new = Source { server: 0, priority: least, saved: least, status: 0, kind: one.kind };
            if one != new {
                self.put(n, new);
            }
        }
        self.waiting.fill(0);
        self.s.lines.fill(0);
        self.s.icp.fill(Presented { xirr: 0, pending_priority: LEAST, mfrr: LEAST });
        self.lines(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        if place.area == ICS {
            let (n, from) = ((place.at / source::LEN as u64) as usize, (place.at % source::LEN as u64) as usize);
            return self.get(n).bytes().get(from..from + size.bytes()).map_or(0, |b| Order::Big.number(b));
        }
        let p = (place.at / REGISTERS) as usize;
        let Some(icp) = self.s.icp.get_mut(p) else { return u64::MAX };
        match (place.at % REGISTERS, size) {
            (register::POLL, Size::Four) => icp.xirr.into(),
            (register::POLL | register::XIRR, Size::One) => (icp.xirr >> 24).into(),
            (register::XIRR, Size::Four) => {
                let took = icp.xirr;
                icp.xirr = u32::from(icp.pending_priority) << 24;
                icp.pending_priority = LEAST;
                self.lines(cx);
                took.into()
            }
            (register::MFRR, Size::One) => icp.mfrr.into(),
            _ => u64::MAX,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area == ICS {
            let (n, from) = ((place.at / source::LEN as u64) as usize, place.at % source::LEN as u64);
            match (from as usize, size) {
                (0, Size::Eight) => self.route(n, (value >> 32) as u32, (value >> 24) as u8, (value >> 16) as u8),
                (source::KIND, Size::One) => {
                    let kind = match value as u8 {
                        k @ (source::LEVEL | source::MESSAGE) => k,
                        _ => 0,
                    };
                    let least = if kind == 0 { 0 } else { LEAST };
                    self.put(n, Source { server: 0, priority: least, saved: least, status: 0, kind });
                    if self.s.lines.get(n / 32).is_some_and(|w| w >> (n % 32) & 1 != 0) && kind == source::LEVEL {
                        self.level_of(n, true);
                    }
                }
                _ => {}
            }
        } else {
            let p = (place.at / REGISTERS) as usize;
            match (place.at % REGISTERS, size) {
                (register::XIRR, Size::One) => self.set_urgency(p, value as u8),
                (register::XIRR, Size::Four) => self.ends(p, value as u32),
                (register::MFRR, Size::One) => {
                    if let Some(icp) = self.s.icp.get_mut(p) {
                        icp.mfrr = value as u8;
                    }
                    self.calls(p);
                }
                _ => {}
            }
        }
        self.lines(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let n = usize::from(line);
        let Some(w) = self.s.lines.get_mut(n / 32).filter(|_| line < self.setup.sources) else { return };
        if (*w >> (n % 32) & 1 != 0) == high {
            return;
        }
        *w ^= 1 << (n % 32);
        if self.get(n).kind == source::LEVEL {
            self.level_of(n, high);
        } else if high {
            // An edge.
            self.message_of(n);
        }
        self.lines(cx);
    }
    fn message(&mut self, _: u16, _: u64, data: u64, cx: &mut Cx) {
        if let Some(n) = u32::try_from(data).ok().and_then(|number| self.place_of(number)) {
            self.message_of(n);
            self.lines(cx);
        }
    }
}
