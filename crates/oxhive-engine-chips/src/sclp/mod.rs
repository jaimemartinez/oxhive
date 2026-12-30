// Spec: docs/engine-specs/s390x-machine.md
//! The service processor of s390x (SCLP): it says what the machine is, and its events are the consoles, the button that turns it off and the processors that are plugged.
//!
//! The instruction SERVC writes its order and the address of its block in `reg::CALL`, 8 bytes together, after its prefix in `reg::PREFIX`, and reads in `reg::ANSWER` what came of it: the condition (0, or 2 if the
//! one before has not ended), or `WRONG` and the code of a program interrupt. That the program may use it is seen by the instruction. Its line is high while there is an interrupt of service, and `reg::PARAMETER`
//! gives it, once.
use crate::sclpconsole::{self as console, says};
use oxhive_engine_base::*;

pub mod ebcdic;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Sclp>();

pub mod reg {
    pub const CALL: u64 = 0;
    pub const PREFIX: u64 = 8;
    pub const ANSWER: u64 = 12;
    pub const PARAMETER: u64 = 16;
}
/// With the code of the interrupt of the program below.
pub const WRONG: u16 = 0x100;
const PROTECTION: u16 = 4;
const ADDRESSING: u16 = 5;
const SPECIFICATION: u16 = 6;

/// Its lines in: those of its consoles, and one for the machine.
pub mod enters {
    pub const TERMINAL: u16 = 0;
    pub const LINES: u16 = 1;
    /// By message: `at` is one of `machine`.
    pub const MACHINE: u16 = 2;
}
pub mod machine {
    /// The guest is asked to turn itself off.
    pub const OFF: u64 = 1;
    /// The processor in `data` is there now.
    pub const PLUGGED: u64 = 2;
    /// What the guest chose to start with, in `data`, the first letter in the highest byte.
    pub const LOADPARM: u64 = 3;
}
/// Those out: to the consoles, in the same order, and that of the interrupt.
pub const SERVICE: u16 = 2;

/// The orders, without their third byte, that nobody looks at.
mod order {
    pub const INFORMATION: [u32; 2] = [0x0002_0001, 0x0012_0001];
    pub const PROCESSORS: u32 = 0x0001_0001;
    pub const ADAPTERS: [u32; 2] = [0x001a_0001, 0x001b_0001];
    pub const WRITE: u32 = 0x0076_0005;
    pub const READ: u32 = 0x0077_0005;
    pub const MASK: u32 = 0x0078_0005;
}
/// The answers.
mod says_it {
    pub const GOOD_READ: u16 = 0x0010;
    pub const GOOD: u16 = 0x0020;
    pub const PAGE: u16 = 0x0100;
    pub const UNKNOWN: u16 = 0x01f0;
    pub const SHORT: u16 = 0x0300;
    pub const FUNCTION: u16 = 0x40f0;
    pub const NOTHING: u16 = 0x60f0;
    pub const ADAPTER: u16 = 0x06f0;
    pub const NOT_TAKEN: u16 = 0x70f0;
    pub const LENGTHS: u16 = 0x72f0;
    pub const TOO_LONG: u16 = 0x73f0;
    pub const MASKS: u16 = 0x74f0;
}
/// The types of the events.
mod event {
    pub const COMMAND: u8 = 0x01;
    pub const MESSAGE: u8 = 0x02;
    pub const PROCESSORS: u8 = 0x04;
    pub const PRIORITY: u8 = 0x09;
    pub const LETTERS: u8 = 0x1a;
    pub const OFF: u8 = 0x1d;
}
/// In a mask of 64 bits.
const fn bit(event: u8) -> u64 {
    1 << (64 - event)
}
const HEAD: usize = 8;
const PAGE: usize = 4096;
/// Of an event.
const EVENT: usize = 6;
const ACCEPTED: u8 = 0x80;
/// In byte 5 of a block: its length may be changed.
const ANY_LENGTH: u8 = 0x80;
const CONTROL: usize = 5;
/// Two consoles.
const CONSOLES: usize = 2;

/// What is told of the model of the processors, as it goes in the block.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Model {
    /// The generations: the lowest and its own.
    pub generations: u32,
    /// The power of the highest address.
    pub addresses: u8,
    /// Its features, in the places of the block where they are told: from byte 80, 116 and 134 on, and those of each processor.
    pub at_80: [u8; 19],
    pub at_116: [u8; 4],
    pub at_134: u8,
    pub each: [u8; 6],
    /// Long lists (`els`), and the topology.
    pub long: bool,
    pub topology: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SclpSetup {
    /// In bytes, without what can be plugged.
    pub memory: u64,
    /// In what pieces it is told, in MiB.
    pub piece: u32,
    /// The processors that there may be, by their numbers, and which of them are there.
    pub processors: Vec<bool>,
    /// In EBCDIC.
    pub loadparm: [u8; 8],
    pub model: Model,
    /// Up to version 2.11 a mask had 4 bytes.
    pub short_masks: bool,
}

state! {
    pub struct SclpState: "sclp", version 1 {
        pub there: Vec<bool>,
        pub loadparm: [u8; 8],
        /// What the guest takes and gives, as bits from the highest on, and how many bytes it said that a mask has.
        takes: u64,
        gives: u64,
        mask: u16,
        /// Which consoles there are, and which are still printing what the last call gave them.
        consoles: u8,
        printing: u8,
        /// What was typed in the terminal, and the line, which waits only when it is ended.
        typed: Vec<u8>,
        line: Vec<u8>,
        ended: bool,
        off: bool,
        changed: bool,
        /// The parameter of the interrupt that waits.
        parameter: u32,
        prefix: u32,
        answer: u16,
    }
}

pub struct Sclp {
    setup: SclpSetup,
    s: SclpState,
}

fn two(b: &[u8], at: usize) -> usize {
    b.get(at..at + 2).map_or(0, |b| usize::from(u16::from_be_bytes([b[0], b[1]])))
}
fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(to) = b.get_mut(at..at + bytes.len()) {
        to.copy_from_slice(bytes);
    }
}

/// As it is before the guest says anything.
fn empty(there: Vec<bool>, loadparm: [u8; 8]) -> SclpState {
    SclpState {
        there,
        loadparm,
        takes: 0,
        gives: 0,
        mask: 4,
        consoles: 0,
        printing: 0,
        typed: Vec::new(),
        line: Vec::new(),
        ended: false,
        off: false,
        changed: false,
        parameter: 0,
        prefix: 0,
        answer: 0,
    }
}

impl Sclp {
    /// The events that wait and that the guest takes.
    fn waits(&self) -> u64 {
        let s = &self.s;
        let all = [(s.ended, event::COMMAND), (!s.typed.is_empty(), event::LETTERS), (s.changed, event::PROCESSORS), (s.off, event::OFF)];
        all.iter().filter(|(on, _)| *on).fold(0, |all, (_, e)| all | bit(*e)) & s.takes
    }
    /// Something came without being asked for.
    fn news(&mut self, cx: &mut Cx) {
        if self.waits() != 0 {
            self.s.parameter |= 1;
        }
        self.tell(cx);
    }
    fn tell(&self, cx: &mut Cx) {
        // Until the letters of a call are out, it has not ended.
        cx.set(SERVICE, self.s.parameter != 0 && self.s.printing == 0);
    }
    fn gives(&self) -> u64 {
        let of = |console: u16, bits: u64| if self.s.consoles >> console & 1 != 0 { bits } else { 0 };
        bit(event::PROCESSORS) | bit(event::OFF) | of(enters::TERMINAL, bit(event::LETTERS)) | of(enters::LINES, bit(event::COMMAND) | bit(event::PRIORITY))
    }
    fn takes(&self) -> u64 {
        let of = |console: u16, bits: u64| if self.s.consoles >> console & 1 != 0 { bits } else { 0 };
        of(enters::TERMINAL, bit(event::LETTERS)) | of(enters::LINES, bit(event::MESSAGE) | bit(event::PRIORITY))
    }

    /// A whole call: what the instruction says of it.
    fn call(&mut self, order: u32, at: u32, cx: &mut Cx) -> u16 {
        if self.s.printing != 0 {
            return 2;
        }
        let from = u64::from(at);
        let low = |begins: u32| (from..from + 8).any(|a| (u64::from(begins)..u64::from(begins) + 0x2000).contains(&a));
        let mut len = [0; 2];
        if cx.memory().read(from, &mut len).is_err() {
            return WRONG | ADDRESSING;
        }
        if low(0) || low(self.s.prefix) || at > i32::MAX as u32 || !at.is_multiple_of(8) {
            return WRONG | SPECIFICATION;
        }
        let len = u16::from_be_bytes(len);
        if len < HEAD as u16 {
            return WRONG | SPECIFICATION;
        }
        // It is looked at only in the copy: the guest may change what is in its memory.
        let mut b = vec![0; len.into()];
        if cx.memory().read(from, &mut b).is_err() {
            return WRONG | ADDRESSING;
        }
        if !cx.memory().inside(from, len.into(), true) {
            return WRONG | PROTECTION;
        }
        put(&mut b, 0, &len.to_be_bytes());
        let order = order & 0xffff_00ff;
        let informs = order::INFORMATION.contains(&order) || order == order::PROCESSORS;
        let over = at as usize % PAGE + usize::from(len) > PAGE;
        let answer = match order {
            _ if over && !(informs && self.setup.model.long) => says_it::PAGE,
            order::PROCESSORS => self.processors(&mut b),
            o if order::INFORMATION.contains(&o) => self.information(&mut b),
            // There is no bus of PCI that they go in, yet.
            o if order::ADAPTERS.contains(&o) => says_it::ADAPTER,
            order::READ => self.read_events(&mut b, cx),
            order::WRITE => self.write_events(&mut b, cx),
            order::MASK => self.masks(&mut b),
            _ => says_it::UNKNOWN,
        };
        put(&mut b, 6, &answer.to_be_bytes());
        // It was seen that there is memory for all of it.
        let _ = cx.memory().write(from, &b);
        self.s.parameter |= at | u32::from(self.waits() != 0);
        self.tell(cx);
        0
    }

    /// The list of processors from there on. False if the block is short, and then it says how long it has to be, if it may.
    fn list(&self, b: &mut [u8], from: usize) -> bool {
        let needs = from + 16 * self.s.there.len();
        if b.len() < needs {
            if b[CONTROL] & ANY_LENGTH != 0 && self.setup.model.long {
                put(b, 0, &(needs as u16).to_be_bytes());
            }
            return false;
        }
        for (n, (number, _)) in self.s.there.iter().enumerate().filter(|(_, there)| **there).enumerate() {
            let mut one = [0; 16];
            one[0] = number as u8;
            one[2..8].copy_from_slice(&self.setup.model.each);
            put(b, from + 16 * n, &one);
        }
        true
    }
    fn how_many(&self) -> u16 {
        self.s.there.iter().filter(|there| **there).count() as u16
    }

    fn processors(&self, b: &mut [u8]) -> u16 {
        const FROM: u16 = 24;
        if !self.list(b, FROM.into()) {
            return says_it::SHORT;
        }
        let many = self.how_many();
        for (at, n) in [(8, many), (10, FROM), (12, 0), (14, FROM + 16 * many)] {
            put(b, at, &n.to_be_bytes());
        }
        says_it::GOOD_READ
    }

    fn information(&self, b: &mut [u8]) -> u16 {
        let m = &self.setup.model;
        let from: u16 = if m.long { 144 } else { 128 };
        if !self.list(b, from.into()) {
            return says_it::SHORT;
        }
        let pieces = self.setup.memory / (u64::from(self.setup.piece) << 20);
        put(b, 8, &u16::try_from(pieces).unwrap_or(0).to_be_bytes());
        put(b, 104, &if pieces > u16::MAX.into() { pieces } else { 0 }.to_be_bytes());
        let small = u8::try_from(self.setup.piece).ok().filter(|n| *n <= 128);
        put(b, 10, &[small.unwrap_or(0)]);
        put(b, 100, &if small.is_some() { 0 } else { self.setup.piece }.to_be_bytes());
        put(b, 15, &[if m.topology { 4 } else { 0 }]);
        put(b, 16, &self.how_many().to_be_bytes());
        put(b, 18, &from.to_be_bytes());
        put(b, 24, &self.s.loadparm);
        put(b, 48, &0x0800_0000_4000_0000u64.to_be_bytes());
        put(b, 76, &m.generations.to_be_bytes());
        put(b, 80, &m.at_80);
        put(b, 99, &[m.addresses]);
        put(b, 116, &m.at_116);
        put(b, 120, &(self.s.there.len().saturating_sub(1) as u16).to_be_bytes());
        if m.long {
            put(b, 134, &[m.at_134]);
        }
        says_it::GOOD_READ
    }

    fn masks(&mut self, b: &mut [u8]) -> u16 {
        const FROM: usize = 12;
        let len = two(b, 10);
        if !(1..=1021).contains(&len) || self.setup.short_masks && len != 4 {
            return says_it::MASKS;
        }
        if b.len() < FROM + 4 * len {
            return says_it::SHORT;
        }
        let of = |b: &[u8], n: usize| {
            let some = &b[FROM + n * len..][..len.min(8)];
            some.iter().enumerate().fold(0, |all, (n, b)| all | u64::from(*b) << (56 - 8 * n))
        };
        let (takes, gives) = (of(b, 0), of(b, 1));
        (self.s.takes, self.s.gives, self.s.mask) = (takes, gives, len as u16);
        for (n, ours) in [(2, self.takes()), (3, self.gives())] {
            let to = &mut b[FROM + n * len..][..len];
            to.fill(0);
            for (to, from) in to.iter_mut().zip(ours.to_be_bytes()) {
                *to = from;
            }
        }
        says_it::GOOD
    }

    fn read_events(&mut self, b: &mut [u8], cx: &mut Cx) -> u16 {
        if b.len() != PAGE {
            return says_it::SHORT;
        }
        let wants = match b[2] {
            0 => self.s.takes,
            1 => {
                let len = usize::from(self.s.mask).min(8);
                b[HEAD..HEAD + len].iter().enumerate().fold(0, |all, (n, b)| all | u64::from(*b) << (56 - 8 * n))
            }
            _ => return says_it::FUNCTION,
        };
        if self.s.takes == 0 || wants & !self.s.takes != 0 {
            return says_it::NOT_TAKEN;
        }
        let wants = wants & self.waits();
        let mut to = HEAD;
        // One that does not fit in what is left stays where it is.
        let mut add = |kind: u8, body: &[u8]| {
            let len = EVENT + body.len();
            if len > b.len() - to {
                return false;
            }
            let [high, low] = (len as u16).to_be_bytes();
            put(b, to, &[high, low, kind, 0, 0, 0]);
            put(b, to + EVENT, body);
            to += len;
            true
        };
        if wants & bit(event::COMMAND) != 0 {
            let text: Vec<u8> = self.s.line.iter().map(|l| ebcdic::to(*l)).collect();
            let n = text.len();
            let head = [0, 16, 0x13, 0x10, 0, 12, 0x12, 0x12, 0, 8, 0x13, 0x20, 4, 0x31, (n + 2) as u8, 0x30];
            if add(event::COMMAND, &[&head[..], &text].concat()) {
                (self.s.line, self.s.ended) = (Vec::new(), false);
                cx.send(enters::LINES, console::at(says::TAKEN, 0), n as u64);
            }
        }
        if wants & bit(event::PROCESSORS) != 0 && add(event::PROCESSORS, &[0, 1]) {
            self.s.changed = false;
        }
        if wants & bit(event::OFF) != 0 && add(event::OFF, &[0; 3]) {
            self.s.off = false;
        }
        if wants & bit(event::LETTERS) != 0 {
            let room = (PAGE - HEAD).saturating_sub(EVENT + 1);
            let n = self.s.typed.len().min(room);
            // As many as there is room for, after the others.
            let n = (0..=n).rev().step_by(64).find(|n| *n > 0 && add(event::LETTERS, &[&[0][..], &self.s.typed[..*n]].concat())).unwrap_or(0);
            if n > 0 {
                self.s.typed.drain(..n);
                cx.send(enters::TERMINAL, console::at(says::TAKEN, 0), n as u64);
            }
        }
        if to == HEAD {
            return says_it::NOTHING;
        }
        if b[CONTROL] & ANY_LENGTH != 0 {
            b[CONTROL] &= !ANY_LENGTH;
            put(b, 0, &(to as u16).to_be_bytes());
        }
        says_it::GOOD
    }

    fn write_events(&mut self, b: &mut [u8], cx: &mut Cx) -> u16 {
        if b[2] != 0 {
            return says_it::FUNCTION;
        }
        // First they are all looked at.
        let mut at = HEAD;
        while at < b.len() {
            let len = two(b, at);
            if b.len() - at < EVENT || len < EVENT {
                return says_it::LENGTHS;
            }
            if len > b.len() - at {
                return says_it::TOO_LONG;
            }
            at += len;
        }
        if at == HEAD {
            return says_it::LENGTHS;
        }
        let takes = self.takes();
        at = HEAD;
        while at < b.len() {
            let len = two(b, at);
            let kind = b[at + 2];
            if !(1..=64).contains(&kind) || takes & bit(kind) == 0 {
                return says_it::FUNCTION;
            }
            let body = &b[at + EVENT..at + len];
            if kind == event::LETTERS {
                self.print(enters::TERMINAL, body, cx);
            } else {
                match text(body) {
                    Some(text) => self.print(enters::LINES, &text, cx),
                    None => return says_it::LENGTHS,
                }
            }
            b[at + 3] |= ACCEPTED;
            at += len;
        }
        says_it::GOOD
    }
    fn print(&mut self, console: u16, all: &[u8], cx: &mut Cx) {
        for (at, data) in console::letters(says::PRINT, all) {
            cx.send(console, at, data);
            self.s.printing |= 1 << console;
        }
    }
}

/// The letters of a message by lines, if its lengths agree.
fn text(body: &[u8]) -> Option<Vec<u8>> {
    const FIRST: usize = 12;
    const TEXT: usize = 4;
    const BEFORE: usize = 10;
    if body.len() < FIRST || two(body, 0) != body.len() {
        return None;
    }
    let mut out = Vec::new();
    let mut at = FIRST;
    while at < body.len() {
        let len = two(body, at);
        if len < 4 || len > body.len() - at {
            return None;
        }
        if two(body, at + 2) == TEXT {
            let letters = body[at..at + len].get(BEFORE..)?;
            out.push(b'\n');
            out.extend(letters.iter().map(|l| ebcdic::from(*l)));
        }
        at += len;
    }
    Some(out)
}

impl Device for Sclp {
    const NAME: &'static str = "sclp";
    type Setup = SclpSetup;
    type State = SclpState;

    /// The processors that were plugged, and what the guest chose to start with.
    const OUTLIVES_RESET: bool = true;
    fn setup(_: &Options) -> Result<SclpSetup, Refused> {
        // Its board says how it is. Alone it has a processor and 128 MiB.
        Ok(SclpSetup { memory: 128 << 20, piece: 1, processors: vec![true], loadparm: [ebcdic::to(b' '); 8], model: Model::default(), short_masks: false })
    }
    fn new(setup: SclpSetup) -> Result<Self, Refused> {
        if setup.processors.is_empty() || setup.processors.len() > 248 || setup.piece == 0 {
            return Err(Refused::new("sclp: there are 1 to 248 processors, and pieces of memory of 1 MiB or more"));
        }
        let s = empty(setup.processors.clone(), setup.loadparm);
        Ok(Sclp { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("sclp", 24).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight).order(Order::Big)],
            lines_in: vec![Lines { name: "consoles", first: 0, count: CONSOLES as u16 }, Lines { name: "machine", first: enters::MACHINE, count: 1 }],
            lines_out: vec![Lines { name: "to-consoles", first: 0, count: CONSOLES as u16 }, Lines { name: "service", first: SERVICE, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut SclpState {
        &mut self.s
    }
    fn check(&self, s: &SclpState) -> Result<(), Refused> {
        let good = s.there.len() == self.setup.processors.len() && s.typed.len() <= console::ROOM.into() && s.line.len() <= usize::from(console::LINE) + 1 && (1..=1021).contains(&s.mask) && (s.consoles | s.printing) >> CONSOLES == 0;
        if good { Ok(()) } else { Err(Refused::new("sclp: its processors or its letters cannot be those")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        // Its consoles say again that they are there.
        self.s = SclpState { consoles: self.s.consoles, ..empty(self.s.there.clone(), self.s.loadparm) };
        self.tell(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        match (place.at, size) {
            (reg::ANSWER, Size::Four) => self.s.answer.into(),
            (reg::PARAMETER, Size::Four) if self.s.printing == 0 => {
                let parameter = std::mem::take(&mut self.s.parameter);
                self.tell(cx);
                parameter.into()
            }
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match (place.at, size) {
            (reg::CALL, Size::Eight) => self.s.answer = self.call((value >> 32) as u32, value as u32, cx),
            (reg::PREFIX, Size::Four) => self.s.prefix = value as u32,
            _ => {}
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        if line == enters::MACHINE {
            match at {
                machine::OFF => self.s.off = true,
                machine::PLUGGED => {
                    if let Some(there) = usize::try_from(data).ok().and_then(|n| self.s.there.get_mut(n)) {
                        self.s.changed |= !std::mem::replace(there, true);
                    }
                }
                machine::LOADPARM => self.s.loadparm = data.to_be_bytes(),
                _ => {}
            }
            return self.news(cx);
        }
        let mine = 1 << line;
        match (at >> 8) as u8 {
            says::HERE => {
                self.s.consoles |= mine;
                self.s.printing &= !mine;
                if line == enters::LINES {
                    (self.s.line, self.s.ended) = (Vec::new(), false);
                } else {
                    self.s.typed.clear();
                }
            }
            says::OUT => self.s.printing &= !mine,
            says::TYPED => {
                let (some, n) = console::of_message(at, data);
                for l in &some[..n] {
                    if line == enters::TERMINAL {
                        if self.s.typed.len() < console::ROOM.into() {
                            self.s.typed.push(*l);
                        }
                    } else if matches!(l, b'\n' | b'\r') {
                        self.s.ended = true;
                    } else if !self.s.ended && self.s.line.len() < console::LINE.into() {
                        self.s.line.push(*l);
                    }
                }
            }
            _ => {}
        }
        self.news(cx);
    }
}
