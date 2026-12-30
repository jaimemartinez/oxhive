// From: hw/scsi/esp.c
// Public: NCR, 53C94, 53C95, 53C96 Advanced SCSI Controller Data Sheet
// Public: AMD, Am53C974 PCscsi Technical Manual
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2005-2006 Fabrice Bellard
// Copyright (c) 2012 Herve Poussineau
// Copyright (c) 2023 Mark Cave-Ayland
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
//! The chip that the controllers of this crate have inside. The guest gives it orders and bytes by its registers; it takes a SCSI bus from one phase to the next one, and what the units do is of [`Bus`].
//!
//! The bytes of a command go through it in chunks: those that it has come from a unit, or go to it when they are whole.
use oxhive_engine_base::{Answer, Ask, Buffer, Refused, choice, state};
use oxhive_engine_drives::around::{Around, Writes};
use oxhive_engine_drives::scsi::bus::{Bus, BusState, News, Phase, Who, who};
use oxhive_engine_drives::scsi::{Place, Setup};

/// Who has the chip: how it reaches memory, and its two lines.
pub(crate) trait Side {
    type Cx: Around;
    /// It reaches the memory of the guest by itself. If not, somebody brings the bytes to its second area.
    const DIRECT: bool;
    fn cx(&mut self) -> &mut Self::Cx;
    /// Only when it changes.
    fn irq(&mut self, high: bool);
    fn drq(&mut self, high: bool);
    /// What it cannot read stays at 0.
    fn take(&mut self, _bytes: &mut [u8]) {}
    fn give(&mut self, _bytes: &[u8]) {}
}

choice! {
    /// An order that waits until it may use the memory.
    pub enum Later { Nothing = 0, Atn = 1, NoAtn = 2, Stop = 3, Go = 4 }
}
state! {
    pub struct EspState: "esp", version 1 {
        /// What the guest reads, and what it wrote.
        r: [u8; 16],
        w: [u8; 16],
        /// The guest wrote the high part of the count: until then it says which chip this is.
        counted: bool,
        /// Bytes that the command still has for the guest, or those that it had from it.
        left: i32,
        status: u8,
        dma: bool,
        enabled: bool,
        later: Later,
        fifo: Vec<u8>,
        /// The message and the command, as they come, and how many bytes of it are message.
        command: Vec<u8>,
        message: u8,
        drq: bool,
        target: Option<u8>,
        unit: u8,
        /// It has a command; this is one that has not begun, since the one before is still leaving.
        busy: bool,
        waits: Option<[u8; 16]>,
        /// The first chunk has come.
        ready: bool,
        /// It wants the next chunk, or to know that there is none.
        wants: bool,
        chunk: Buffer,
        len: u32,
        at: u32,
        bus: BusState,
    }
}

const FIFO: usize = 16;
const COMMAND: usize = 32;
const CHUNK: usize = 1 << 16;
const SLOTS: usize = 1;

// The registers: those that are read, and with W_ those that are written in the same place.
const TC_LOW: usize = 0;
const TC_MIDDLE: usize = 1;
const DATA: usize = 2;
const ORDER: usize = 3;
const STATUS: usize = 4;
const W_TARGET: usize = 4;
const WHY: usize = 5;
const STEP: usize = 6;
const FLAGS: usize = 7;
const HOW: usize = 8;
const TC_HIGH: usize = 14;

const DMA: u8 = 0x80;
const TI: u8 = 0x10;
const TI_DMA: u8 = TI | DMA;
const ICCS: u8 = 0x11;
const ICCS_DMA: u8 = ICCS | DMA;
const PAD_DMA: u8 = 0x18 | DMA;
const SEL: u8 = 0x41;
const SEL_DMA: u8 = SEL | DMA;
const SEL_ATN: u8 = 0x42;
const SEL_ATN_DMA: u8 = SEL_ATN | DMA;
const SEL_STOP: u8 = 0x43;
const SEL_STOP_DMA: u8 = SEL_STOP | DMA;

// The phases of the bus.
const TO_UNIT: u8 = 0;
const TO_GUEST: u8 = 1;
const COMMANDS: u8 = 2;
const ENDS: u8 = 3;
const MESSAGE_OUT: u8 = 6;
const MESSAGE_IN: u8 = 7;
// And the rest of the status.
const COUNTED: u8 = 0x10;
const INT: u8 = 0x80;

// Why it interrupts.
const DONE: u8 = 0x08;
const SERVICE: u8 = 0x10;
const GONE: u8 = 0x20;
const RESET: u8 = 0x80;

const STEP_MESSAGE: u8 = 1;
const STEP_COMMAND: u8 = 4;

impl EspState {
    pub(crate) fn new(set: &[(Place, Setup)]) -> EspState {
        let mut r = [0; 16];
        r[HOW] = 7;
        EspState {
            r,
            w: [0; 16],
            counted: false,
            left: 0,
            status: 0,
            dma: false,
            enabled: false,
            later: Later::Nothing,
            fifo: Vec::new(),
            command: Vec::new(),
            message: 0,
            drq: false,
            target: None,
            unit: 0,
            busy: false,
            waits: None,
            ready: false,
            wants: false,
            chunk: Buffer::new(CHUNK),
            len: 0,
            at: 0,
            bus: BusState::new(set, SLOTS),
        }
    }
    pub(crate) fn check(&self, set: &[(Place, Setup)]) -> Result<(), Refused> {
        self.bus.check(set, SLOTS)?;
        let good = self.fifo.len() <= FIFO
            && self.command.len() <= COMMAND
            && usize::from(self.message) <= COMMAND
            && self.target.is_none_or(|t| t < 8)
            && self.unit < 8
            && self.chunk.as_slice().len() == CHUNK
            && self.at <= self.len
            && self.len as usize <= CHUNK
            && (!self.busy || self.target.is_some())
            && (self.busy || self.waits.is_none() && !self.wants && self.len == 0);
        if good { Ok(()) } else { Err(Refused::new("the SCSI controller has under way what it cannot have")) }
    }
    pub(crate) fn irq(&self) -> bool {
        self.r[STATUS] & INT != 0
    }
    pub(crate) fn drq(&self) -> bool {
        self.drq
    }
}

/// How many bytes a command has, by its first one, if that says it.
fn long(first: u8) -> Option<usize> {
    match first >> 5 {
        0 => Some(6),
        1 | 2 => Some(10),
        4 => Some(16),
        5 => Some(12),
        _ => None,
    }
}

/// The chip while it does something.
pub(crate) struct Chip<'a, S> {
    pub s: &'a mut EspState,
    pub set: &'a [(Place, Setup)],
    /// What its high count says until the guest writes there.
    pub id: u8,
    pub side: &'a mut S,
}

impl<S: Side> Chip<'_, S> {
    fn raise(&mut self) {
        if !self.s.irq() {
            self.s.r[STATUS] |= INT;
            self.side.irq(true);
        }
    }
    fn lower(&mut self) {
        if self.s.irq() {
            self.s.r[STATUS] &= !INT;
            self.side.irq(false);
        }
    }
    fn says(&mut self, why: u8) {
        self.s.r[WHY] |= why;
        self.raise();
    }
    fn set_drq(&mut self, high: bool) {
        if self.s.drq != high {
            self.s.drq = high;
            self.side.drq(high);
        }
    }
    fn phase(&self) -> u8 {
        self.s.r[STATUS] & 7
    }
    fn go(&mut self, phase: u8) {
        self.s.r[STATUS] = self.s.r[STATUS] & !7 | phase;
    }
    /// It asks for bytes while it has room for two, or gives them while it has two.
    fn ask(&mut self) {
        let has = match self.phase() {
            MESSAGE_OUT | COMMANDS | TO_UNIT => FIFO - self.s.fifo.len(),
            TO_GUEST | ENDS | MESSAGE_IN => self.s.fifo.len(),
            _ => return,
        };
        self.set_drq(self.s.dma && has >= 2);
    }
    /// What does not fit is lost.
    fn push(&mut self, bytes: &[u8]) {
        let room = FIFO - self.s.fifo.len();
        self.s.fifo.extend(&bytes[..bytes.len().min(room)]);
        self.ask();
    }
    fn pop(&mut self) -> u8 {
        self.pops(1).first().copied().unwrap_or(0)
    }
    fn pops(&mut self, most: usize) -> Vec<u8> {
        let n = most.min(self.s.fifo.len());
        let all = self.s.fifo.drain(..n).collect();
        self.ask();
        all
    }
    fn count(&self) -> u32 {
        u32::from_le_bytes([self.s.r[TC_LOW], self.s.r[TC_MIDDLE], self.s.r[TC_HIGH], 0])
    }
    fn set_count(&mut self, to: u32) {
        let was = self.count();
        [self.s.r[TC_LOW], self.s.r[TC_MIDDLE], self.s.r[TC_HIGH], _] = to.to_le_bytes();
        if was != 0 && to == 0 {
            self.s.r[STATUS] |= COUNTED;
        }
    }

    // What is of the units.

    fn on_bus<R>(&mut self, news: &mut Vec<News>, what: impl FnOnce(&mut Bus<'_, S::Cx>) -> R) -> R {
        // Nothing goes there straight to the memory of the guest.
        let mut writes = Writes::default();
        what(&mut Bus { set: self.set, s: &mut self.s.bus, cx: self.side.cx(), writes: &mut writes, news })
    }
    /// Nobody wants the command any more. It may still take a while to leave.
    fn give_up(&mut self) {
        if self.s.busy {
            if self.s.waits.take().is_none() {
                self.on_bus(&mut Vec::new(), |b| b.abort(0));
            }
            (self.s.busy, self.s.wants) = (false, false);
            (self.s.len, self.s.at) = (0, 0);
        }
    }
    pub(crate) fn cancel(&mut self) {
        if self.s.busy {
            self.give_up();
            self.s.target = None;
        }
    }
    /// The chunk is done: the next one.
    fn next(&mut self) {
        if self.s.len > 0 && matches!(self.s.bus.phase(0), Phase::FromGuest(_)) {
            let bytes = self.s.chunk.as_slice()[..self.s.len as usize].to_vec();
            let mut news = Vec::new();
            self.on_bus(&mut news, |b| b.give(0, &bytes));
        }
        (self.s.len, self.s.at) = (0, 0);
        self.s.wants = true;
    }
    /// Goes on with the command as far as it can. After anything that the guest or a drive did.
    pub(crate) fn work(&mut self, mut news: Vec<News>) {
        loop {
            for one in std::mem::take(&mut news) {
                if let News::Moved { bytes: Some(b), .. } = one
                    && self.s.busy
                    && let Some(place) = self.s.chunk.piece(0, b.len())
                {
                    place.copy_from_slice(&b);
                    self.chunk(b.len() as u32);
                }
            }
            if !self.s.busy {
                return;
            }
            if self.s.waits.is_some() {
                if self.s.bus.phase(0) != Phase::Free {
                    return;
                }
                if let (Some(cdb), Some(target)) = (self.s.waits.take(), self.s.target) {
                    let unit = self.s.unit.into();
                    self.on_bus(&mut news, |b| b.begin(0, target.into(), unit, cdb));
                }
                continue;
            }
            if !self.s.wants {
                return;
            }
            match self.s.bus.phase(0) {
                Phase::Free | Phase::Busy => return,
                Phase::ToGuest(left) => {
                    self.begins(TO_GUEST, left);
                    let now = left.min(CHUNK as u64) as u32;
                    if !self.on_bus(&mut news, |b| b.fetch(0, now)) {
                        return;
                    }
                }
                Phase::FromGuest(left) => {
                    self.begins(TO_UNIT, left);
                    self.chunk(left.min(CHUNK as u64) as u32);
                }
                Phase::Ended { .. } => {
                    let ended = self.on_bus(&mut news, |b| b.take(0));
                    self.ended(ended.map_or(0, |e| e.0));
                }
            }
        }
    }
    fn begins(&mut self, phase: u8, left: u64) {
        if !self.s.ready {
            let left = i32::try_from(left).unwrap_or(i32::MAX);
            self.s.left = if phase == TO_GUEST { left } else { -left };
            self.go(phase);
        }
    }

    // From one phase to another.

    /// False if there is nobody there.
    fn select(&mut self) -> bool {
        self.give_up();
        let target = self.s.w[W_TARGET] & 7;
        self.s.left = 0;
        self.s.r[STEP] = 0;
        self.s.command.clear();
        self.s.message = 0;
        self.s.target = (who(self.set, target.into(), 0) != Who::NoTarget).then_some(target);
        if self.s.target.is_none() {
            self.s.r[STATUS] &= INT;
            self.s.r[WHY] = GONE;
            self.raise();
        }
        self.s.target.is_some()
    }
    fn run(&mut self) {
        if self.s.dma { self.with_dma() } else { self.without_dma() }
    }
    /// An order that uses the bus. With the memory closed it waits.
    fn begin(&mut self, what: Later) {
        if self.s.dma && !self.s.enabled {
            self.s.later = what;
            return;
        }
        match what {
            Later::Nothing => return,
            Later::Go => {
                self.run();
                if !self.s.dma && self.phase() == TO_UNIT {
                    self.fifo_to_unit();
                }
                return;
            }
            Later::Atn | Later::Stop | Later::NoAtn => {
                if !self.select() {
                    return;
                }
                self.go(if what == Later::NoAtn { COMMANDS } else { MESSAGE_OUT });
            }
        }
        self.run();
    }
    pub(crate) fn enable(&mut self, on: bool) {
        self.s.enabled = on;
        if on {
            let what = std::mem::replace(&mut self.s.later, Later::Nothing);
            self.begin(what);
        }
    }

    /// Takes what comes for the command, from memory or from the queue, and says how much it was.
    fn collect(&mut self, direct: bool, most: usize) -> usize {
        let room = COMMAND - self.s.command.len();
        let bytes = if direct && S::DIRECT {
            let n = room.min(self.count() as usize);
            let mut bytes = vec![0; n];
            self.side.take(&mut bytes);
            self.set_count(self.count() - n as u32);
            bytes
        } else {
            let mut bytes = self.pops(most);
            bytes.truncate(room);
            bytes
        };
        self.s.command.extend(&bytes);
        bytes.len()
    }
    fn is_whole(&self) -> bool {
        let command = self.s.command.get(usize::from(self.s.message)..).unwrap_or(&[]);
        command.first().and_then(|f| long(*f)).is_some_and(|n| command.len() >= n)
    }
    /// The message says the unit, and the rest is the command.
    fn command(&mut self) {
        let mut all = std::mem::take(&mut self.s.command);
        let message = std::mem::take(&mut self.s.message);
        if message > 0 {
            self.s.unit = all.first().copied().unwrap_or(0) & 7;
            // Those of several bytes say nothing that matters here.
            all.drain(..all.len().min(message.into()));
        }
        let Some(first) = all.first().copied().filter(|_| self.s.target.is_some()) else { return };
        // The guest may have begun another one.
        self.give_up();
        let mut cdb = [0; 16];
        if long(first).is_some_and(|n| all.len() >= n) {
            let n = all.len().min(16);
            cdb[..n].copy_from_slice(&all[..n]);
        } else {
            // Of one that is cut nobody knows what it wanted.
            cdb[0] = 0xff;
        }
        self.s.waits = Some(cdb);
        (self.s.busy, self.s.wants, self.s.ready, self.s.left) = (true, true, false, 0);
    }

    fn chunk_left(&self) -> usize {
        (self.s.len - self.s.at) as usize
    }
    /// The next `len` bytes of the chunk went on.
    fn moved(&mut self, len: usize) {
        self.s.at += len as u32;
        let len = len as i32;
        self.s.left = if self.phase() == TO_GUEST { self.s.left.wrapping_sub(len) } else { self.s.left.wrapping_add(len) };
    }
    fn fill(&mut self, bytes: &[u8]) {
        if let Some(place) = self.s.chunk.piece(self.s.at as usize, bytes.len()) {
            place.copy_from_slice(bytes);
        }
        self.moved(bytes.len());
    }
    fn check_count(&mut self) {
        if self.count() == 0 && self.s.fifo.len() < 2 {
            self.says(SERVICE);
        }
    }

    fn with_dma(&mut self) {
        let count = self.count() as usize;
        match self.phase() {
            MESSAGE_OUT => {
                let n = self.collect(true, FIFO);
                self.s.message = (usize::from(self.s.message) + n).min(COMMAND) as u8;
                match self.s.r[ORDER] {
                    SEL_ATN_DMA if !self.s.command.is_empty() => {
                        self.go(COMMANDS);
                        self.s.r[STEP] = STEP_COMMAND;
                        self.s.message = 1;
                        if self.s.command.len() > 1 {
                            self.with_dma();
                        }
                    }
                    SEL_STOP_DMA if self.s.command.len() == 1 => {
                        self.s.r[STEP] = STEP_MESSAGE;
                        self.s.message = 1;
                        self.says(SERVICE | DONE);
                    }
                    TI_DMA if self.count() == 0 => {
                        self.go(COMMANDS);
                        self.s.r[ORDER] = 0;
                        self.says(SERVICE);
                    }
                    _ => {}
                }
            }
            COMMANDS => {
                self.collect(true, FIFO);
                self.s.left = 0;
                if self.count() == 0 {
                    self.command();
                }
            }
            phase @ (TO_UNIT | TO_GUEST) => {
                if !self.s.busy || self.chunk_left() == 0 && count != 0 {
                    return;
                }
                let len = count.min(self.chunk_left());
                match (phase, self.s.r[ORDER]) {
                    (TO_UNIT, TI_DMA) if S::DIRECT => {
                        let mut bytes = vec![0; len];
                        self.side.take(&mut bytes);
                        self.fill(&bytes);
                        self.set_count((count - len) as u32);
                    }
                    (TO_UNIT, TI_DMA) => {
                        // It was counted when it came.
                        let bytes = self.pops(self.chunk_left());
                        self.fill(&bytes);
                    }
                    (TO_UNIT, PAD_DMA) => {
                        self.fill(&vec![0; len]);
                        self.set_count((count - len) as u32);
                    }
                    (TO_GUEST, order @ (TI_DMA | PAD_DMA)) => {
                        let len = if S::DIRECT { len } else { len.min(FIFO - self.s.fifo.len()) };
                        if order == TI_DMA {
                            let at = self.s.at as usize;
                            let bytes = self.s.chunk.as_slice()[at..at + len].to_vec();
                            if S::DIRECT { self.side.give(&bytes) } else { self.push(&bytes) }
                        }
                        self.moved(len);
                        self.set_count((count - len) as u32);
                    }
                    _ => {}
                }
                if self.chunk_left() == 0 && (self.s.fifo.len() < 2 || phase == TO_GUEST && self.s.left == 0 && self.count() != 0) {
                    self.next();
                } else {
                    self.check_count();
                }
            }
            ENDS if self.s.r[ORDER] == ICCS_DMA => {
                if count > 0 {
                    self.answer(self.s.status);
                    self.go(MESSAGE_IN);
                    if self.count() > 0 {
                        self.with_dma();
                    }
                }
            }
            // The guest asked for more than there was.
            ENDS if self.s.fifo.len() < 2 => self.says(SERVICE),
            MESSAGE_IN if self.s.r[ORDER] == ICCS_DMA && count > 0 => {
                self.answer(0);
                self.says(DONE);
            }
            _ => {}
        }
    }
    fn answer(&mut self, byte: u8) {
        if S::DIRECT { self.side.give(&[byte]) } else { self.push(&[byte]) }
        self.set_count(self.count() - 1);
    }

    /// What is in the queue goes to the unit, by an order to transfer without the memory.
    fn fifo_to_unit(&mut self) {
        if !self.s.busy || self.chunk_left() == 0 {
            return;
        }
        let bytes = self.pops(self.chunk_left());
        self.fill(&bytes);
        if self.chunk_left() == 0 { self.next() } else { self.says(SERVICE) }
    }
    fn without_dma(&mut self) {
        let order = self.s.r[ORDER];
        match self.phase() {
            MESSAGE_OUT => match order {
                SEL_ATN => {
                    self.collect(false, FIFO);
                    if !self.s.command.is_empty() {
                        self.go(COMMANDS);
                        self.s.r[STEP] = STEP_COMMAND;
                        self.s.message = 1;
                        if self.s.command.len() > 1 {
                            self.without_dma();
                        }
                    }
                }
                SEL_STOP => {
                    self.collect(false, 1);
                    if !self.s.command.is_empty() {
                        self.s.r[STEP] = STEP_MESSAGE;
                        self.s.message = 1;
                        self.says(SERVICE | DONE);
                    }
                }
                TI => {
                    self.collect(false, FIFO);
                    self.s.message = self.s.command.len() as u8;
                    self.go(COMMANDS);
                    self.s.r[ORDER] = 0;
                    self.says(SERVICE);
                }
                _ => {}
            },
            COMMANDS => match order {
                TI => {
                    let came = self.collect(false, FIFO);
                    if self.is_whole() {
                        self.command();
                    } else if came > 0 {
                        self.says(SERVICE);
                    }
                }
                // It began with the memory, and its last bytes come by the queue.
                SEL_DMA | SEL_ATN_DMA => {
                    self.collect(false, FIFO);
                    if self.is_whole() {
                        self.command();
                    }
                }
                SEL | SEL_ATN => {
                    self.collect(false, FIFO);
                    self.command();
                }
                _ => {}
            },
            TO_GUEST => {
                if !self.s.busy || self.chunk_left() == 0 {
                    return;
                }
                if self.s.fifo.is_empty() {
                    let byte = self.s.chunk.as_slice()[self.s.at as usize];
                    self.push(&[byte]);
                    self.moved(1);
                }
                if self.chunk_left() == 0 {
                    self.next();
                } else if order == TI {
                    self.says(SERVICE);
                }
            }
            ENDS if order == ICCS => {
                self.push(&[self.s.status]);
                self.go(MESSAGE_IN);
                self.without_dma();
            }
            MESSAGE_IN if order == ICCS => {
                self.push(&[0]);
                self.says(DONE);
            }
            // What goes to a unit waits in the queue for the order.
            _ => {}
        }
    }

    /// There is a chunk to give to the guest, or to take from it.
    fn chunk(&mut self, len: u32) {
        (self.s.len, self.s.at, self.s.wants) = (len, 0, false);
        if !std::mem::replace(&mut self.s.ready, true) {
            match self.s.r[ORDER] {
                SEL | SEL_DMA | SEL_ATN | SEL_ATN_DMA => {
                    self.s.r[WHY] |= SERVICE | DONE;
                    self.s.r[STEP] = STEP_COMMAND;
                }
                SEL_STOP | SEL_STOP_DMA => {
                    self.s.r[WHY] |= SERVICE;
                    self.s.r[STEP] = STEP_MESSAGE;
                }
                TI | TI_DMA => {
                    self.s.r[ORDER] = 0;
                    self.s.r[WHY] |= SERVICE;
                }
                _ => {}
            }
            self.raise();
        }
        // The first bytes go with the next order to transfer: only then is it known whether they go by the memory.
        match self.s.r[ORDER] {
            TI_DMA => {
                self.check_count();
                self.with_dma();
            }
            TI => {
                self.without_dma();
                if self.phase() == TO_UNIT {
                    self.fifo_to_unit();
                }
            }
            _ => {}
        }
    }
    fn ended(&mut self, status: u8) {
        self.s.status = status;
        (self.s.busy, self.s.wants, self.s.target) = (false, false, None);
        (self.s.len, self.s.at, self.s.left) = (0, 0, 0);
        match self.s.r[ORDER] {
            SEL | SEL_DMA | SEL_ATN | SEL_ATN_DMA => {
                self.s.r[WHY] |= DONE;
                self.s.r[STEP] = STEP_COMMAND;
            }
            TI | TI_DMA => self.s.r[ORDER] = 0,
            _ => {}
        }
        self.go(ENDS);
        // Nobody has to bring or take anything more.
        self.ask();
        self.says(SERVICE);
    }

    // The registers.

    /// All of it but the units begins again. What was under way is for nobody.
    pub(crate) fn reset(&mut self) {
        self.cancel();
        self.lower();
        self.set_drq(false);
        let s = &mut *self.s;
        (s.r, s.w) = ([0; 16], [0; 16]);
        s.r[HOW] = 7;
        (s.counted, s.left, s.dma, s.later, s.message, s.target) = (false, 0, false, Later::Nothing, 0, None);
        s.fifo.clear();
        s.command.clear();
    }
    /// The units too.
    pub(crate) fn reset_all(&mut self) {
        self.reset();
        self.on_bus(&mut Vec::new(), |b| b.anew());
    }
    fn order(&mut self, order: u8) {
        self.s.dma = order & DMA != 0;
        if self.s.dma {
            let [low, middle, high] = [TC_LOW, TC_MIDDLE, TC_HIGH].map(|n| self.s.w[n]);
            let count = u32::from_le_bytes([low, middle, high, 0]);
            self.set_count(if count == 0 { 0x10000 } else { count });
        }
        match order & !DMA {
            0x01 => {
                self.s.fifo.clear();
                self.ask();
            }
            0x02 => self.reset(),
            0x03 => {
                self.cancel();
                self.on_bus(&mut Vec::new(), |b| b.anew());
                if self.s.w[HOW] & 0x40 == 0 {
                    self.says(RESET);
                }
            }
            TI => self.begin(Later::Go),
            ICCS | 0x18 => self.run(),
            // It takes the message.
            0x12 => {
                self.s.r[STEP] = 0;
                self.says(GONE);
            }
            SEL => self.begin(Later::NoAtn),
            SEL_ATN => self.begin(Later::Atn),
            SEL_STOP => self.begin(Later::Stop),
            // To be chosen by another one, which there is not.
            0x44 => self.s.r[WHY] = 0,
            0x45 => {
                self.s.r[WHY] = 0;
                self.raise();
            }
            _ => {}
        }
    }
    pub(crate) fn read(&mut self, at: usize) -> u8 {
        match at {
            DATA => {
                self.s.r[DATA] = self.pop();
                self.s.r[DATA]
            }
            WHY => {
                let why = std::mem::replace(&mut self.s.r[WHY], 0);
                self.lower();
                self.s.r[STATUS] &= COUNTED | 7;
                // Its step stays, though a chip clears it: here the bytes go with the next order, and there are guests that look at it before.
                why
            }
            TC_HIGH if !self.s.counted => self.id,
            FLAGS => self.s.fifo.len() as u8,
            _ => self.s.r.get(at).copied().unwrap_or(0),
        }
    }
    pub(crate) fn write(&mut self, at: usize, value: u8) {
        match at {
            TC_LOW | TC_MIDDLE | TC_HIGH => {
                self.s.counted |= at == TC_HIGH;
                self.s.r[STATUS] &= !COUNTED;
            }
            DATA => {
                self.push(&[value]);
                self.without_dma();
            }
            ORDER => {
                self.s.r[ORDER] = value;
                self.order(value);
                // Nothing of what was written before counts after it.
                if value & !DMA == 0x02 {
                    return;
                }
            }
            HOW | 11..=13 | 15 => self.s.r[at] = value,
            4..=7 | 9 | 10 => {}
            _ => return,
        }
        self.s.w[at] = value;
    }
    /// Somebody else brings the bytes: one, or the high one first.
    pub(crate) fn brought(&mut self, bytes: &[u8]) {
        for b in bytes {
            let count = self.count();
            self.push(&[*b]);
            if count > 0 && self.s.drq {
                self.set_count(count - 1);
            }
        }
        self.with_dma();
    }
    pub(crate) fn taken(&mut self, bytes: &mut [u8]) {
        for b in bytes {
            *b = self.pop();
        }
        self.with_dma();
    }
    pub(crate) fn answered(&mut self, ask: Ask, answer: &Answer) {
        let mut news = Vec::new();
        self.on_bus(&mut news, |b| b.answered(ask, answer));
        self.work(news);
    }
    pub(crate) fn resume(&mut self) {
        self.on_bus(&mut Vec::new(), |b| b.resume());
    }
}
