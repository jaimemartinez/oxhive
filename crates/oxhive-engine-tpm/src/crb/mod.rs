// Spec: docs/engine-specs/tpm.md
// Public: TCG PC Client Platform TPM Profile Specification for TPM 2.0, version 1.05, 6.5.3 (Command Response Buffer interface)
//! A TPM 2.0 by its buffer of orders and answers (CRB), with its first place (locality) only, as the machines of today have it and Windows 11 wants it.
//!
//! The guest writes an order in the buffer, says that it begins, and looks until the bit goes out: then the answer is in the same buffer. There are no interrupts. The TPM is another program.
//!
//! **An order whose end nobody knows is not done again**: the guest is told that it failed.
use crate::words::{self, FAILED};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Crb>();

/// Where the guest looks for it.
pub const AT: u64 = 0xfed4_0000;
/// The registers, and after them the buffer.
const REGISTERS: u16 = 0;
const BUFFER: u16 = 1;
pub const BUFFER_AT: u64 = 0x80;
/// How long an order or an answer can be.
pub const ROOM: usize = 0x1000 - 0x80;

state! {
    /// What a guest can notice of it.
    pub struct CrbState: "tpm-crb", version 1 {
        /// The guest has asked for the place, and has not left it.
        granted: bool,
        idle: bool,
        /// It failed. It is so until the machine starts again.
        broken: bool,
        measured: bool,
        next: Ask,
        beginning: Option<Ask>,
        running: Option<Ask>,
        forgetting: Option<Ask>,
        buffer: Secret,
    }
}

mod at {
    /// How the place is, what is asked of it, and whether it was given.
    pub const PLACE: u64 = 0x00;
    pub const ASK_PLACE: u64 = 0x08;
    pub const GIVEN: u64 = 0x0c;
    pub const INTERFACE: u64 = 0x30;
    pub const MAKER: u64 = 0x34;
    pub const REQUEST: u64 = 0x40;
    pub const STATUS: u64 = 0x44;
    pub const CANCEL: u64 = 0x48;
    pub const START: u64 = 0x4c;
    pub const ORDER_SIZE: u64 = 0x58;
    pub const ORDER_AT: u64 = 0x5c;
    pub const ANSWER_SIZE: u64 = 0x64;
    pub const ANSWER_AT: u64 = 0x68;
}
/// Of the state of the place.
const NOT_MEASURED: u32 = 1;
const ASSIGNED: u32 = 2;
const VALID: u32 = 0x80;
/// What is written to ask for the place, to leave it, and to forget that the start was measured.
const TAKE: u64 = 1;
const LEAVE: u64 = 2;
const FORGET: u64 = 8;
/// Of the state of the TPM.
const FATAL: u32 = 1;
const IDLE: u32 = 2;
/// CRB and nothing else, the first place only, up to 64 bytes at once, and it goes idle by itself or not as the guest says.
const INTERFACE: u32 = 0x0002_5811;
const MAKER: u32 = 0x1014;

pub struct Crb {
    s: CrbState,
}

fn new_state(next: Ask) -> CrbState {
    CrbState { granted: false, idle: true, broken: false, measured: false, next, beginning: None, running: None, forgetting: None, buffer: Secret::new(ROOM) }
}

fn begin() -> Request {
    Request::Tpm(Tpm::Begin { most: ROOM as u32 })
}

impl Crb {
    fn register(&self, at: u64) -> u32 {
        let s = &self.s;
        let if_ = |on: bool, bits: u32| if on { bits } else { 0 };
        match at {
            at::PLACE => VALID | if_(!s.measured, NOT_MEASURED) | if_(s.granted, ASSIGNED),
            at::GIVEN => u32::from(s.granted),
            at::INTERFACE => INTERFACE,
            at::MAKER => MAKER,
            at::STATUS => if_(s.broken, FATAL) | if_(s.idle, IDLE),
            at::START => u32::from(s.running.is_some()),
            at::ORDER_SIZE | at::ANSWER_SIZE => ROOM as u32,
            at::ORDER_AT | at::ANSWER_AT => (AT + BUFFER_AT) as u32,
            _ => 0,
        }
    }

    fn start(&mut self, cx: &mut Cx) {
        if !self.s.granted || self.s.running.is_some() {
            return;
        }
        // From here on it is a copy: what the guest writes later in the buffer is not of this order.
        match words::order(self.s.buffer.as_slice()) {
            Some(bytes) => {
                let ask = self.s.next.take();
                self.s.running = Some(ask);
                cx.ask(ask, Request::Tpm(Tpm::Order { place: 0, most: ROOM as u32, bytes }));
            }
            None => self.give(&FAILED),
        }
    }
    fn give(&mut self, answer: &[u8]) {
        self.s.buffer.wipe();
        if let Some(to) = self.s.buffer.piece(0, answer.len()) {
            to.copy_from_slice(answer);
        }
    }
}

impl Device for Crb {
    const NAME: &'static str = "tpm-crb";
    type Setup = ();
    type State = CrbState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "tpmdev", kind: "text", about: "which -tpmdev is behind it" },
        Opt { name: "ppi", kind: "yes", about: "the guest can ask its firmware for changes in it" },
    ];
    fn setup(options: &Options) -> Result<(), Refused> {
        // Whoever joins it to the machine looks at both.
        options.yes("ppi").map(|_| ())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Crb { s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        let buffer = Area::new("tpm-crb-cmd", ROOM as u64).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned();
        Shape { areas: vec![Area::new("tpm-crb-mmio", BUFFER_AT), buffer], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut CrbState {
        &mut self.s
    }

    fn check(&self, s: &CrbState) -> Result<(), Refused> {
        let asks = [s.beginning, s.running, s.forgetting];
        let good = s.buffer.len() == ROOM && asks.iter().flatten().all(|a| *a < s.next) && (0..3).all(|n| asks[n].is_none() || !asks[..n].contains(&asks[n]));
        if good { Ok(()) } else { Err(Refused::new("tpm-crb: its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.beginning {
            cx.ask(ask, begin());
        }
        if let Some(ask) = self.s.running {
            cx.unsure(ask);
        }
        if let Some(ask) = self.s.forgetting {
            cx.ask(ask, Request::Tpm(Tpm::NotMeasured { place: 0 }));
        }
    }

    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.beginning, self.s.running, self.s.forgetting].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        self.s.beginning = Some(self.s.next.take());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        if place.area == BUFFER {
            let bytes = usize::try_from(place.at).ok().and_then(|at| self.s.buffer.as_slice().get(at..)?.get(..size.bytes()));
            return bytes.map_or(0, |b| Order::Little.number(b));
        }
        let register = self.register(place.at & !3);
        u64::from(register >> (8 * (place.at & 3)))
    }

    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area != REGISTERS {
            if let Some(to) = usize::try_from(place.at).ok().and_then(|at| self.s.buffer.piece(at, size.bytes())) {
                Order::Little.bytes(value, to);
            }
            return;
        }
        // One thing at a time: two bits together are none.
        match (place.at, value) {
            (at::ASK_PLACE, TAKE) => self.s.granted = true,
            (at::ASK_PLACE, LEAVE) => self.s.granted = false,
            // Only those of the hardware may do it: the TPM is asked, and says that it does not.
            (at::ASK_PLACE, FORGET) if self.s.forgetting.is_none() => {
                let ask = self.s.next.take();
                self.s.forgetting = Some(ask);
                cx.ask(ask, Request::Tpm(Tpm::NotMeasured { place: 0 }));
            }
            (at::REQUEST, 1) => self.s.idle = false,
            (at::REQUEST, 2) => self.s.idle = true,
            (at::CANCEL, 1) => {
                if let Some(ask) = self.s.running {
                    cx.tell(Tell::Hurry(ask));
                }
            }
            (at::START, 1) => self.start(cx),
            _ => {}
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        if ask == self.s.running {
            self.s.running = None;
            let bytes = match answer {
                Answer::Secret(bytes) => Some(bytes.as_slice()),
                _ => None,
            };
            self.s.broken |= bytes.is_none();
            self.give(words::answer(bytes, ROOM));
        } else if ask == self.s.beginning {
            self.s.beginning = None;
            match answer {
                Answer::Began { measured } => self.s.measured = *measured,
                _ => {
                    self.s.broken = true;
                    cx.tell(Tell::Said("the TPM does not answer: the machine goes on without it".into()));
                }
            }
        } else if ask == self.s.forgetting {
            self.s.forgetting = None;
            self.s.measured &= *answer != Answer::Done;
        }
    }
}
