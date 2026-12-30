// Spec: docs/engine-specs/powernv-spi.md
// Public: OpenPOWER, "POWER10 Processor User's Manual"
//! One of the controllers of a serial bus of a POWER10. It has a sequence of eight orders of a byte, that move bytes between its two registers of data and the device that it has.
//!
//! **What the guest gives is not believed**: a sequence that goes round without waiting for anybody is stopped after [`STEPS`] orders, with the error that a wrong one has.
use crate::csm04::{LEN as MEMORY, Memory, SECTOR};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<PnvSpi>();

/// The board puts by it a memory in the bus: with 1 in its data, one that has a drive.
pub const PUTS: u16 = 0;
/// More than what the turns of both loops can ask for with something in them that is of use.
pub const STEPS: u32 = 1 << 16;
/// It is read from its drive in pieces of this.
const PIECE: usize = 64 << 10;

state! {
    pub struct PnvSpiState: "pnv-spi", version 1 {
        error: u64,
        counts: u64,
        config: u64,
        clock: u64,
        expected: u64,
        send: u64,
        received: u64,
        orders: u64,
        send_full: bool,
        send_over: bool,
        send_missing: bool,
        received_full: bool,
        received_over: bool,
        wrong: bool,
        sequence: u8,
        shifter: u16,
        index: u8,
        /// How many times each loop went back, and how many the comparison.
        turns: [u8; 2],
        tries: u8,
        /// There was a first part since the device was selected.
        first: bool,
        memory: Option<Memory>,
        /// It has a drive, and so many bytes of it came.
        drive: bool,
        loaded: u32,
        /// It begins when all of it has come.
        waits: bool,
        next: Ask,
        work: Option<Ask>,
        /// The sector that is being written, if it is not being read.
        writing: Option<u16>,
    }
}

mod register {
    pub const ERROR: u64 = 0;
    pub const COUNTS: u64 = 1;
    pub const CONFIG: u64 = 2;
    pub const CLOCK: u64 = 3;
    pub const EXPECTED: u64 = 4;
    pub const SEND: u64 = 5;
    pub const RECEIVED: u64 = 6;
    pub const ORDERS: u64 = 7;
    pub const STATE: u64 = 8;
}
mod sequence {
    pub const STOPPED: u8 = 1;
    pub const DOES: u8 = 4;
}
mod shifter {
    pub const STOPPED: u16 = 1;
    pub const BEGINS: u16 = 2;
    pub const FIRST: u16 = 4;
    pub const WAITS: u16 = 0x10;
    pub const SECOND: u16 = 0x20;
    pub const FINISHED: u16 = 0x100;
}
/// Bit `n` counted from the high one.
const fn bit(n: u32) -> u64 {
    1 << (63 - n)
}
const CLOCK: u64 = 0x0084_0000_0000_0000;
/// So many times what came may be another thing.
const TRIES: u8 = 16;

/// What one of the two parts of a transfer does.
#[derive(Clone, Copy, Default)]
struct Part {
    bytes: u8,
    sends: bool,
    receives: bool,
}

/// What to do after an order.
enum Then {
    Next,
    To(u8),
    /// It stays in that order until somebody writes or reads.
    Wait,
    Stop,
    Wrong,
}

impl PnvSpi {
    fn fresh(next: Ask) -> PnvSpiState {
        PnvSpiState {
            error: 0,
            counts: 0,
            config: 0,
            clock: CLOCK,
            expected: 0,
            send: 0,
            received: 0,
            orders: 0,
            send_full: false,
            send_over: false,
            send_missing: false,
            received_full: false,
            received_over: false,
            wrong: false,
            sequence: sequence::STOPPED,
            shifter: shifter::STOPPED,
            index: 0,
            turns: [0; 2],
            tries: 0,
            first: false,
            memory: None,
            drive: false,
            loaded: 0,
            waits: false,
            next,
            work: None,
            writing: None,
        }
    }
    fn has(&self, n: u32) -> bool {
        self.s.counts & bit(n) != 0
    }
    /// Each ninth byte is of correction.
    fn corrects(&self) -> bool {
        matches!(self.s.clock >> 33 & 3, 0 | 2)
    }
    fn order(&self, index: u8) -> u8 {
        // After the last one it is as if there was an order to stop.
        self.s.orders.to_be_bytes().get(usize::from(index)).copied().unwrap_or(0)
    }
    /// The part of an order, by the number in it; `first` says which of the two.
    fn part(&self, bytes: u8, first: bool) -> Part {
        let (count, forced) = if first { (self.s.counts >> 56, 49) } else { (self.s.counts >> 48, 53) };
        let most = if self.corrects() { 9 } else { 8 };
        let by_register = bytes == 0 || self.has(forced);
        Part {
            bytes: if bytes == 0 { (count as u8).div_ceil(8) } else { bytes }.min(most),
            sends: if by_register { self.has(forced + 1) } else { first },
            receives: if by_register { self.has(forced + 2) } else { !first },
        }
    }
    /// Moves the bytes of a part, from that one of those to send on. Which one is the next.
    fn moves(&mut self, part: Part, from: usize) -> usize {
        let out = self.s.send.to_be_bytes();
        for n in 0..usize::from(part.bytes) {
            let byte = if part.sends { out.get(from + n).copied().unwrap_or(0xff) } else { 0xff };
            let came = self.s.memory.as_mut().map_or(0xff, |m| m.exchange(byte));
            if part.receives && n < 8 {
                self.s.received = self.s.received << 8 | u64::from(came);
            }
        }
        if part.receives {
            self.s.received_over |= self.s.received_full;
            self.s.received_full = true;
        }
        from + if part.sends { usize::from(part.bytes) } else { 0 }
    }

    fn first(&mut self, bytes: u8) -> Then {
        if matches!(self.s.shifter, shifter::STOPPED | shifter::FINISHED) {
            return Then::Wrong;
        }
        let part = self.part(bytes, true);
        let after = self.order(self.s.index + 1);
        let second = (after >> 4 == 4).then(|| self.part(after & 0xf, false));
        let for_new = second.is_some() && self.has(52);
        let receives = part.receives || second.is_some_and(|s| s.receives && !for_new);
        if part.sends && !self.s.send_full || receives && self.s.received_full {
            self.s.shifter = shifter::WAITS;
            return Then::Wait;
        }
        self.s.shifter = shifter::FIRST;
        self.s.first = true;
        let from = self.moves(part, 0);
        let Some(second) = second else {
            self.s.send_full &= !part.sends;
            return Then::Next;
        };
        self.s.shifter = shifter::SECOND;
        if for_new {
            self.s.send_full = false;
            self.s.send_missing = true;
            self.s.index += 1;
            return Then::Wait;
        }
        self.both(part, second, from)
    }
    /// The second part, that goes with the first one if it is just after it.
    fn both(&mut self, first: Part, second: Part, from: usize) -> Then {
        // Both are one transfer: what came in the first one is not lost by what comes in the second.
        self.s.received_full &= !first.receives;
        self.moves(second, from);
        self.s.received_full |= first.receives;
        self.s.send_full &= !(first.sends || second.sends);
        Then::To(self.s.index + 2)
    }
    fn second(&mut self, bytes: u8) -> Then {
        if !self.s.first || matches!(self.s.shifter, shifter::STOPPED | shifter::FINISHED) {
            return Then::Wrong;
        }
        let part = self.part(bytes, false);
        if part.receives && self.s.received_full {
            self.s.shifter = shifter::WAITS;
            return Then::Wait;
        }
        self.s.shifter = shifter::SECOND;
        self.moves(part, 0);
        self.s.send_full &= !part.sends;
        Then::Next
    }
    fn does(&mut self, order: u8) -> Then {
        let to = order & 0xf;
        match order >> 4 {
            0 => Then::Stop,
            1 => {
                if to == 0 {
                    if let Some(m) = &mut self.s.memory {
                        m.let_go();
                    }
                    self.s.shifter = shifter::FINISHED;
                    return Then::Next;
                }
                if to != 1 {
                    return Then::Stop;
                }
                if let Some(m) = &mut self.s.memory {
                    m.select();
                }
                (self.s.shifter, self.s.first) = (shifter::BEGINS, false);
                Then::Next
            }
            3 => self.first(to),
            4 => self.second(to),
            6 => {
                if !self.s.received_full {
                    return Then::Wait;
                }
                self.s.received_full = false;
                let differs = (self.s.received ^ (self.s.expected >> 16)) & !self.s.expected & 0xffff;
                if differs == 0 {
                    self.s.tries = 0;
                    return Then::Next;
                }
                self.s.tries += 1;
                if self.s.tries >= TRIES { Then::Stop } else { Then::To(to) }
            }
            which @ (0xe | 0xf) => {
                let n = usize::from(which & 1);
                let most = (self.s.counts >> (32 - 8 * n)) as u8;
                if self.s.turns[n] < most {
                    self.s.turns[n] += 1;
                    Then::To(to)
                } else {
                    self.s.turns[n] = 0;
                    Then::Next
                }
            }
            _ => Then::Next,
        }
    }
    fn stops(&mut self) {
        (self.s.sequence, self.s.shifter) = (sequence::STOPPED, shifter::STOPPED);
        (self.s.turns, self.s.tries) = ([0; 2], 0);
    }
    /// The sequence goes on from where it was, or from the first order if it was stopped.
    fn goes(&mut self, cx: &mut Cx) {
        if self.s.drive && self.s.memory.is_some() && (self.s.loaded as usize) < MEMORY {
            self.s.waits = true;
            return;
        }
        if self.s.sequence == sequence::STOPPED {
            self.s.index = 0;
        }
        (self.s.sequence, self.s.wrong) = (sequence::DOES, false);
        for _ in 0..STEPS {
            match self.does(self.order(self.s.index)) {
                Then::Next => self.s.index += 1,
                // What is over the eighth one is as the end.
                Then::To(n) => self.s.index = n.min(8),
                Then::Wait => return self.works(cx),
                Then::Stop => {
                    self.stops();
                    return self.works(cx);
                }
                Then::Wrong => break,
            }
        }
        self.stops();
        self.s.wrong = true;
        self.works(cx);
    }

    /// Asks its drive for the next thing, if there is any: what it has, and then what changed.
    fn works(&mut self, cx: &mut Cx) {
        if !self.s.drive || self.s.work.is_some() {
            return;
        }
        if (self.s.loaded as usize) < MEMORY {
            self.s.writing = None;
        } else {
            let Some((sector, _)) = self.s.memory.as_mut().and_then(Memory::next_change) else { return };
            self.s.writing = Some(sector as u16);
        }
        self.s.work = Some(self.s.next.take());
        self.asks(cx);
    }
    /// The same once more does no harm.
    fn asks(&self, cx: &mut Cx) {
        let (Some(ask), Some(memory)) = (self.s.work, &self.s.memory) else { return };
        let what = match self.s.writing.map(usize::from) {
            None => Request::Read { at: self.s.loaded.into(), len: PIECE as u32 },
            Some(n) => {
                let Some(bytes) = memory.sector(n) else { return };
                Request::Write { at: (n * SECTOR) as u64, bytes }
            }
        };
        cx.ask(ask, what);
    }
}

pub struct PnvSpi {
    s: PnvSpiState,
}

impl Device for PnvSpi {
    const NAME: &'static str = "pnv-spi";
    type Setup = ();
    type State = PnvSpiState;
    /// What its memory has.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(PnvSpi { s: PnvSpi::fresh(Ask(0)) })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("xscom-spi", 0x100).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big)],
            lines_in: vec![Lines { name: "memory", first: PUTS, count: 1 }],
            lines_out: vec![],
        }
    }
    fn state(&mut self) -> &mut PnvSpiState {
        &mut self.s
    }
    fn check(&self, s: &PnvSpiState) -> Result<(), Refused> {
        if let Some(m) = &s.memory {
            m.check()?;
        }
        let loaded = s.loaded as usize;
        let work = s.work.is_none_or(|a| a < s.next) && (s.work.is_none() || s.drive && s.memory.is_some() && s.writing.is_some() == (loaded == MEMORY));
        let good = work && s.index <= 8 && s.tries < TRIES && loaded <= MEMORY && loaded.is_multiple_of(PIECE) && s.writing.is_none_or(|n| usize::from(n) < MEMORY / SECTOR);
        if good { Ok(()) } else { Err(Refused::new("where its sequence or its memory are does not agree")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        if self.s.work.is_some() { self.asks(cx) } else { self.works(cx) }
    }
    /// Its registers stay.
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        if let Some(ask) = self.s.work.take() {
            cx.forget(ask);
            // Nobody knows whether it was written.
            if let (Some(n), Some(m)) = (self.s.writing.take(), &mut self.s.memory) {
                m.changes(n.into());
            }
        }
        if let Some(m) = &mut self.s.memory {
            m.let_go();
        }
        (self.s.turns, self.s.tries, self.s.first, self.s.waits) = ([0; 2], 0, false, false);
        self.works(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let s = &mut self.s;
        match place.at >> 3 {
            register::ERROR => s.error,
            register::COUNTS => s.counts,
            register::CONFIG => s.config,
            register::CLOCK => s.clock,
            register::EXPECTED => s.expected,
            register::SEND => s.send,
            register::RECEIVED => {
                let value = s.received;
                s.received_full = false;
                // One that waits for new data does not go on by this.
                if s.sequence != sequence::STOPPED && !s.send_missing {
                    self.goes(cx);
                }
                value
            }
            register::ORDERS => s.orders,
            register::STATE => {
                let flags = [(0, s.received_full), (1, s.received_over), (4, s.send_full), (5, s.send_over), (6, s.send_missing), (35, s.wrong)];
                let flags = flags.iter().filter(|(_, on)| *on).fold(0, |all, (n, _)| all | bit(*n));
                flags | u64::from(s.sequence) << 48 | u64::from(s.shifter) << 36 | u64::from(s.index) << 32
            }
            _ => u64::MAX,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let s = &mut self.s;
        match place.at >> 3 {
            register::ERROR => s.error = value,
            register::COUNTS => s.counts = value,
            register::CONFIG => s.config = value,
            register::CLOCK => {
                if (s.clock >> 36 & 0xf, value >> 36 & 0xf) != (5, 10) {
                    s.clock = value;
                    return;
                }
                if let Some(m) = &mut s.memory {
                    m.let_go();
                }
                let mut fresh = PnvSpi::fresh(s.next);
                (fresh.memory, fresh.drive, fresh.loaded, fresh.work, fresh.writing) = (s.memory.take(), s.drive, s.loaded, s.work, s.writing);
                *s = fresh;
            }
            register::EXPECTED => s.expected = value,
            register::SEND => {
                s.send_over |= s.send_full;
                (s.send, s.send_full, s.send_missing) = (value, true, false);
                self.goes(cx);
            }
            register::RECEIVED => s.received = value,
            register::ORDERS => s.orders = value,
            register::STATE => (s.received_over, s.send_over) = (value & bit(1) != 0, value & bit(5) != 0),
            _ => {}
        }
    }
    fn message(&mut self, _: u16, _: u64, data: u64, cx: &mut Cx) {
        if self.s.memory.is_none() {
            (self.s.memory, self.s.drive) = (Some(Memory::default()), data & 1 != 0);
            self.works(cx);
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.work != Some(ask) {
            return;
        }
        self.s.work = None;
        if self.s.writing.take().is_none() {
            // A drive that is shorter has nothing there: it stays as an empty one.
            if let (Answer::Bytes(b), Some(m)) = (answer, &mut self.s.memory)
                && b.len() == PIECE
            {
                m.load(self.s.loaded as usize, b);
            }
            self.s.loaded += PIECE as u32;
            if std::mem::take(&mut self.s.waits) {
                self.goes(cx);
            }
        }
        self.works(cx);
    }
}
