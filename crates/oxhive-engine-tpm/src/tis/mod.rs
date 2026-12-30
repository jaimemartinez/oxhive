// Spec: docs/engine-specs/tpm.md
// Public: TCG PC Client Platform TPM Profile Specification for TPM 2.0, version 1.05, 6.5.2 (FIFO interface); TCG PC Client Specific TPM Interface Specification 1.3
//! A TPM by its first set of registers (TIS, or FIFO): the order goes in byte after byte, and the answer comes out the same way. It has five places (localities), of which one has it at a time.
//!
//! **An order whose end nobody knows is not done again**: the guest is told that it failed.
use crate::words::{self, Version};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Tis>();

pub const AT: u64 = 0xfed4_0000;
/// How long an order or an answer can be.
pub const ROOM: usize = 4096;
const PLACES: usize = 5;
/// Only the hardware uses the last one.
const HARDWARE: u8 = 4;
pub const IRQ: u16 = 0;

choice! {
    /// What the place that has the TPM is doing.
    pub enum Phase {
        Idle = 0,
        Ready = 1,
        /// There is an answer.
        Finished = 2,
        Executing = 3,
        Receiving = 4,
    }
}
state! {
    /// One of the five places.
    #[derive(Copy)]
    pub struct PlaceState: "tpm-tis place", version 1 {
        /// It asked for the TPM, and waits.
        wants: bool,
        /// It was taken from it by force.
        seized: bool,
        enable: u32,
        causes: u32,
    }
}
state! {
    /// What a guest can notice of it.
    pub struct TisState: "tpm-tis", version 1 {
        places: [PlaceState; 5],
        active: Option<u8>,
        phase: Phase,
        /// How far the order has come in, or the answer has gone out, and how long the answer is.
        at: u16,
        len: u16,
        /// What the order that runs gives is not for anybody.
        cancelled: bool,
        /// When it ends, the TPM goes to this place, or to nobody.
        leaves: bool,
        next_place: Option<u8>,
        /// The interface cannot be chosen any more.
        locked: bool,
        measured: bool,
        next: Ask,
        beginning: Option<Ask>,
        running: Option<Ask>,
        /// And the place that asked for it.
        forgetting: Option<(Ask, u8)>,
        buffer: Secret,
    }
}

mod at {
    pub const ACCESS: u64 = 0x00;
    pub const ENABLE: u64 = 0x08;
    pub const VECTOR: u64 = 0x0c;
    pub const CAUSES: u64 = 0x10;
    pub const CAN: u64 = 0x14;
    pub const STATUS: u64 = 0x18;
    pub const DATA: u64 = 0x24;
    pub const INTERFACE: u64 = 0x30;
    pub const WIDE_DATA: u64 = 0x80;
    pub const WIDE_DATA_END: u64 = 0xc0;
    pub const MAKER: u64 = 0xf00;
    pub const REVISION: u64 = 0xf04;
}
mod access {
    pub const NOT_MEASURED: u32 = 0x01;
    pub const WANTS: u32 = 0x02;
    /// Another one waits.
    pub const PENDING: u32 = 0x04;
    pub const SEIZE: u32 = 0x08;
    pub const SEIZED: u32 = 0x10;
    pub const ACTIVE: u32 = 0x20;
    pub const VALID: u32 = 0x80;
}
mod cause {
    pub const DATA: u32 = 0x01;
    pub const VALID: u32 = 0x02;
    pub const PLACE: u32 = 0x04;
    pub const READY: u32 = 0x80;
    pub const ALL: u32 = 0x87;
    /// By which level or edge.
    pub const HOW: u32 = 0x18;
    pub const LOW: u32 = 0x08;
    pub const ON: u32 = 0x8000_0000;
}
mod status {
    pub const AGAIN: u32 = 0x02;
    pub const EXPECTS: u32 = 0x08;
    pub const DATA: u32 = 0x10;
    pub const GO: u32 = 0x20;
    pub const READY: u32 = 0x40;
    pub const VALID: u32 = 0x80;
    pub const CANCEL: u32 = 0x0100_0000;
    pub const FORGET: u32 = 0x0200_0000;
    pub const TWO: u32 = 0x0400_0000;
}
/// Pieces of 64 bytes, by level low, and the four causes. The version of the interface is 1.3 for a TPM 2.0.
const CAN_TWO: u32 = 0x3000_0697;
const CAN_OLD: u32 = 0x2000_0697;
const INTERFACE: u32 = 0x0000_2100;
const LOCK: u32 = 1 << 19;
const MAKER: u32 = 0x0001_1014;
const REVISION: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub version: Version,
    /// The number that it says of its interrupt.
    pub irq: u8,
}

pub struct Tis {
    setup: Setup,
    s: TisState,
}

fn new_state(next: Ask) -> TisState {
    TisState {
        places: [PlaceState { wants: false, seized: false, enable: cause::LOW, causes: 0 }; 5],
        active: None,
        phase: Phase::Idle,
        at: 0,
        len: 0,
        cancelled: false,
        leaves: false,
        next_place: None,
        locked: false,
        measured: false,
        next,
        beginning: None,
        running: None,
        forgetting: None,
        buffer: Secret::new(ROOM),
    }
}

fn begin() -> Request {
    Request::Tpm(Tpm::Begin { most: ROOM as u32 })
}

impl Tis {
    fn place(&mut self, n: u8) -> Option<&mut PlaceState> {
        self.s.places.get_mut(usize::from(n))
    }

    fn interrupt(&self, cx: &mut Cx) {
        cx.set(IRQ, self.s.places.iter().any(|p| p.causes != 0));
    }
    fn cause(&mut self, n: u8, what: u32, cx: &mut Cx) {
        if let Some(p) = self.place(n)
            && p.enable & cause::ON != 0
        {
            p.causes |= what & p.enable;
        }
        self.interrupt(cx);
    }
    /// Tells it to the place that has the TPM.
    fn tell(&mut self, what: u32, cx: &mut Cx) {
        if let Some(n) = self.s.active {
            self.cause(n, what, cx);
        }
    }

    /// Leaves the phase, and nothing of the order nor of the answer.
    fn phase(&mut self, phase: Phase) {
        self.s.phase = phase;
        (self.s.at, self.s.len) = (0, 0);
        self.s.buffer.wipe();
    }
    /// From now on the TPM is of this place, or of nobody.
    fn goes_to(&mut self, next: Option<u8>, cx: &mut Cx) {
        if self.s.running.is_some() {
            self.cancel(cx);
            (self.s.leaves, self.s.next_place) = (true, next);
            return;
        }
        (self.s.leaves, self.s.next_place) = (false, None);
        self.phase(Phase::Idle);
        self.s.active = next;
        if let Some(n) = next {
            if let Some(p) = self.place(n) {
                p.wants = false;
            }
            self.cause(n, cause::PLACE, cx);
        }
    }
    fn cancel(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.running
            && !self.s.cancelled
        {
            self.s.cancelled = true;
            cx.tell(Tell::Hurry(ask));
        }
    }

    fn access(&self, n: u8) -> u32 {
        let s = &self.s;
        let if_ = |on: bool, bits: u32| if on { bits } else { 0 };
        let me = s.places.get(usize::from(n));
        let others = s.places.iter().zip(0..).any(|(p, i)| p.wants && i != n);
        access::VALID
            | if_(!s.measured, access::NOT_MEASURED)
            | if_(me.is_some_and(|p| p.wants), access::WANTS)
            | if_(others, access::PENDING)
            | if_(me.is_some_and(|p| p.seized), access::SEIZED)
            | if_(s.active == Some(n), access::ACTIVE)
    }
    fn write_access(&mut self, n: u8, value: u32, cx: &mut Cx) {
        if n >= HARDWARE {
            return;
        }
        if value & access::SEIZED != 0
            && let Some(p) = self.place(n)
        {
            p.seized = false;
        }
        let active = self.s.active;
        if value & access::ACTIVE != 0 {
            if active == Some(n) {
                // The highest one that waits.
                let next = self.s.places.iter().rposition(|p| p.wants).map(|i| i as u8);
                self.goes_to(next, cx);
            } else if let Some(p) = self.place(n) {
                p.wants = false;
            }
        }
        if value & access::SEIZE != 0 && self.s.active.is_none_or(|a| a < n) && self.s.next_place.is_none_or(|a| a < n) {
            if let Some(p) = active.and_then(|a| self.place(a)) {
                p.seized = true;
            }
            self.goes_to(Some(n), cx);
        }
        if value & access::WANTS != 0 && self.s.active != Some(n) {
            if self.s.active.is_none() {
                self.goes_to(Some(n), cx);
            } else if let Some(p) = self.place(n) {
                p.wants = true;
            }
        }
    }

    /// Whether the order wants more bytes. How many is known from the sixth on.
    fn expects(&self) -> bool {
        let at = usize::from(self.s.at);
        let whole = match words::length(self.s.buffer.as_slice()) {
            Some(len) if at >= 6 => usize::try_from(len).unwrap_or(ROOM).clamp(6, ROOM),
            _ => ROOM,
        };
        self.s.phase == Phase::Receiving && at < whole
    }
    /// How many bytes can go in now, or come out.
    fn burst(&self) -> u16 {
        match self.s.phase {
            Phase::Finished => self.s.len.saturating_sub(self.s.at),
            Phase::Executing => 0,
            _ => (ROOM as u16).saturating_sub(self.s.at),
        }
    }
    fn status(&self) -> u32 {
        let how = match self.s.phase {
            Phase::Idle | Phase::Executing => 0,
            Phase::Ready => status::READY | status::VALID,
            Phase::Receiving => status::VALID | if self.expects() { status::EXPECTS } else { 0 },
            Phase::Finished => status::VALID | if self.burst() != 0 { status::DATA } else { 0 },
        };
        how | u32::from(self.burst()) << 8 | if self.setup.version == Version::Two { status::TWO } else { 0 }
    }
    fn write_status(&mut self, n: u8, value: u32, cx: &mut Cx) {
        if self.s.active != Some(n) {
            return;
        }
        if self.setup.version == Version::Two {
            if value & status::CANCEL != 0
                && let Some(ask) = self.s.running
            {
                // Its answer, whatever it is, is for the guest.
                cx.tell(Tell::Hurry(ask));
            }
            if value & status::FORGET != 0 && n >= 3 && self.s.forgetting.is_none() {
                let ask = self.s.next.take();
                self.s.forgetting = Some((ask, n));
                cx.ask(ask, Request::Tpm(Tpm::NotMeasured { place: n }));
            }
        }
        match value & (status::READY | status::GO | status::AGAIN) {
            status::READY => match self.s.phase {
                Phase::Ready => self.phase(Phase::Ready),
                Phase::Executing => self.cancel(cx),
                _ => {
                    self.phase(Phase::Ready);
                    self.tell(cause::READY, cx);
                }
            },
            status::GO if self.s.phase == Phase::Receiving && !self.expects() => self.start(n, cx),
            status::AGAIN if self.s.phase == Phase::Finished => self.s.at = 0,
            _ => {}
        }
    }

    fn start(&mut self, place: u8, cx: &mut Cx) {
        let come = self.s.buffer.as_slice().get(..usize::from(self.s.at));
        match come.and_then(words::order) {
            Some(bytes) => {
                self.phase(Phase::Executing);
                let ask = self.s.next.take();
                self.s.running = Some(ask);
                cx.ask(ask, Request::Tpm(Tpm::Order { place, most: ROOM as u32, bytes }));
            }
            None => self.finished(None, cx),
        }
    }
    fn finished(&mut self, answer: Option<&[u8]>, cx: &mut Cx) {
        self.phase(Phase::Finished);
        let answer = words::answer(answer, ROOM);
        if let Some(to) = self.s.buffer.piece(0, answer.len()) {
            to.copy_from_slice(answer);
            // It is ROOM at most.
            self.s.len = answer.len() as u16;
        }
        self.tell(cause::DATA | cause::VALID, cx);
    }

    fn put(&mut self, byte: u8, cx: &mut Cx) {
        if self.s.phase == Phase::Ready {
            self.phase(Phase::Receiving);
        }
        if !self.expects() {
            return;
        }
        if let Some(to) = self.s.buffer.piece(self.s.at.into(), 1) {
            to[0] = byte;
            self.s.at += 1;
        }
        if !self.expects() {
            self.tell(cause::VALID, cx);
        }
    }
    fn take(&mut self) -> u8 {
        if self.burst() == 0 || self.s.phase != Phase::Finished {
            return 0xff;
        }
        let byte = self.s.buffer.as_slice().get(usize::from(self.s.at)).copied();
        self.s.at += 1;
        byte.unwrap_or(0xff)
    }
}

/// How many bytes of an access to the data are of it: those after the last one of the register are of nobody.
fn of_data(at: u64, size: Size) -> Option<usize> {
    let end = match at {
        at::DATA..0x28 => 0x28,
        at::WIDE_DATA..at::WIDE_DATA_END => at::WIDE_DATA_END,
        _ => return None,
    };
    Some(size.bytes().min((end - at) as usize))
}

impl Device for Tis {
    const NAME: &'static str = "tpm-tis";
    type Setup = Setup;
    type State = TisState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "tpmdev", kind: "text", about: "which -tpmdev is behind it" },
        Opt { name: "irq", kind: "number", about: "the interrupt that it says that it has" },
        Opt { name: "ppi", kind: "yes", about: "the guest can ask its firmware for changes in it" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        options.yes("ppi")?;
        let irq = options.number("irq")?.unwrap_or(5);
        let irq = u8::try_from(irq).ok().filter(|n| *n < 16).ok_or_else(|| Refused::new(format!("IRQ {irq} is outside valid range of 0 to 15")))?;
        Ok(Setup { version: Version::Two, irq })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Tis { setup, s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("tpm-tis-mmio", 0x1000 * PLACES as u64)], lines_in: vec![], lines_out: vec![Lines { name: "irq", first: IRQ, count: 1 }] }
    }
    fn state(&mut self) -> &mut TisState {
        &mut self.s
    }

    fn check(&self, s: &TisState) -> Result<(), Refused> {
        let asks = [s.beginning, s.running, s.forgetting.map(|f| f.0)];
        let is_place = |n: Option<u8>| n.is_none_or(|n| usize::from(n) < PLACES);
        let good = s.buffer.len() == ROOM
            && usize::from(s.at) <= ROOM
            && usize::from(s.len) <= ROOM
            && is_place(s.active)
            && is_place(s.next_place)
            && s.forgetting.is_none_or(|(_, n)| usize::from(n) < PLACES)
            && (s.active.is_some() || s.phase == Phase::Idle)
            && (s.phase == Phase::Executing) == s.running.is_some()
            && (s.running.is_some() || !s.cancelled && !s.leaves)
            && (s.leaves || s.next_place.is_none())
            && asks.iter().flatten().all(|a| *a < s.next)
            && (0..3).all(|n| asks[n].is_none() || !asks[..n].contains(&asks[n]));
        if good { Ok(()) } else { Err(Refused::new("tpm-tis: its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.interrupt(cx);
        if let Some(ask) = self.s.beginning {
            cx.ask(ask, begin());
        }
        if let Some(ask) = self.s.running {
            cx.unsure(ask);
        }
        if let Some((ask, place)) = self.s.forgetting {
            cx.ask(ask, Request::Tpm(Tpm::NotMeasured { place }));
        }
    }

    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.beginning, self.s.running, self.s.forgetting.map(|f| f.0)].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        self.s.beginning = Some(self.s.next.take());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        let n = (place.at >> 12) as u8;
        let at = place.at & 0xfff;
        let has_it = self.s.active == Some(n);
        if let Some(len) = of_data(at, size) {
            let mut bytes = [0xff; 8];
            if has_it {
                bytes.iter_mut().take(len).for_each(|b| *b = self.take());
            }
            return Order::Little.number(&bytes[..size.bytes()]);
        }
        let me = self.s.places.get(usize::from(n)).copied();
        let register = match at & !3 {
            at::ACCESS => self.access(n),
            at::ENABLE => me.map_or(0, |p| p.enable),
            at::VECTOR => self.setup.irq.into(),
            at::CAUSES => me.map_or(0, |p| p.causes),
            at::CAN if self.setup.version == Version::Two => CAN_TWO,
            at::CAN => CAN_OLD,
            at::STATUS if has_it => {
                let s = self.status();
                // By bytes there is only one for how many go at once.
                if size == Size::One && s >> 8 & 0xffff > 0xff { s & !0xff_ff00 | 0xff00 } else { s }
            }
            at::INTERFACE if self.setup.version == Version::Two => INTERFACE | if self.s.locked { LOCK } else { 0 },
            at::MAKER => MAKER,
            at::REVISION => REVISION,
            _ => u32::MAX,
        };
        u64::from(register >> (8 * (at & 3)))
    }

    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let n = (place.at >> 12) as u8;
        let at = place.at & 0xfff;
        let has_it = self.s.active == Some(n);
        if let Some(len) = of_data(at, size) {
            if has_it && matches!(self.s.phase, Phase::Ready | Phase::Receiving) {
                (0..len).for_each(|i| self.put((value >> (8 * i)) as u8, cx));
            }
            return;
        }
        let shift = 8 * (at & 3);
        let value = ((value & size.mask()) << shift) as u32;
        let written = (size.mask() << shift) as u32;
        match at & !3 {
            at::ACCESS => self.write_access(n, value, cx),
            at::ENABLE if has_it => {
                if let Some(p) = self.place(n) {
                    p.enable = p.enable & !written | value & (cause::ON | cause::HOW | cause::ALL);
                }
            }
            at::CAUSES if has_it => {
                if let Some(p) = self.place(n) {
                    p.causes &= !value;
                }
                self.interrupt(cx);
            }
            at::STATUS => self.write_status(n, value, cx),
            at::INTERFACE if value & LOCK != 0 => self.s.locked = true,
            _ => {}
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        if ask == self.s.running {
            self.s.running = None;
            if std::mem::take(&mut self.s.cancelled) {
                if self.s.leaves {
                    self.goes_to(self.s.next_place, cx);
                } else {
                    self.phase(Phase::Ready);
                    self.tell(cause::READY, cx);
                }
                return;
            }
            match answer {
                Answer::Secret(bytes) => self.finished(Some(bytes.as_slice()), cx),
                _ => self.finished(None, cx),
            }
        } else if ask == self.s.beginning {
            self.s.beginning = None;
            match answer {
                Answer::Began { measured } => self.s.measured = *measured,
                _ => cx.tell(Tell::Said("the TPM does not answer: the machine goes on without it".into())),
            }
        } else if ask == self.s.forgetting.map(|f| f.0) {
            self.s.forgetting = None;
            self.s.measured &= *answer != Answer::Done;
        }
    }
}
