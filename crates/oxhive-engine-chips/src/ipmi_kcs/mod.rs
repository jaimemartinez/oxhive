// From: hw/ipmi/ipmi_kcs.c
//
// Copyright (c) 2015,2017 Corey Minyard, MontaVista Software, LLC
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
//! The serial port of a PC where it is seen in memory, as many boards that are no PC have it: the same registers, each one at `1 << regshift` bytes of the one before, and in the order of bytes of its board.
// Public: Intelligent Platform Management Interface Specification, second generation, version 2.0, chapter 9
//! The way in which most servers speak with the controller that looks after them: two ports, by which a message goes letter by letter.
//!
//! Its controller is the option `bmc`. BT, the other way, uses the same ones.
pub mod bmc;
mod far;
mod sim;
#[cfg(test)]
pub mod tests;

use bmc::{Bmc, BmcState, Does, Face, MOST};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Kcs>();
/// Where guests look for it, and its interrupt.
pub const PORT: u16 = 0xca2;
pub const IRQ: u16 = 5;

state! {
    pub struct KcsState: "isa-ipmi-kcs", version 1 {
        face: FaceState,
        bmc: BmcState,
    }
}
state! {
    /// What the guest sees.
    pub struct FaceState: "ipmi-kcs", version 1 {
        status: u8,
        out: u8,
        command: Option<u8>,
        data: Option<u8>,
        /// What the guest is writing, and whether the next byte is the last one.
        entering: Vec<u8>,
        cut: bool,
        last: bool,
        leaving: Vec<u8>,
        read: u32,
        /// The number of the command that has its answer pending.
        number: u8,
        /// Why the line is up: there is a letter, or the controller calls.
        letter: bool,
        calls: bool,
        /// Whether the controller lets it use the line, and how it is.
        interrupts: bool,
        line: bool,
    }
}

/// In the status.
const FULL_OUT: u8 = 1;
const FULL_IN: u8 = 2;
const CALLS: u8 = 4;
const PHASE: u8 = 0xc0;
const IDLE: u8 = 0;
const READS: u8 = 0x40;
const WRITES: u8 = 0x80;
const WRONG: u8 = 0xc0;

/// What the guest says by the second port.
const ABORT: u8 = 0x60;
const BEGIN: u8 = 0x61;
const END: u8 = 0x62;
const NEXT: u8 = 0x68;

/// Why it went wrong.
const ABORTED: u8 = 1;
const MISTAKE: u8 = 2;

const NEW: FaceState = FaceState { status: 0, out: 0, command: None, data: None, entering: Vec::new(), cut: false, last: false, leaving: Vec::new(), read: 0, number: 0, letter: false, calls: false, interrupts: false, line: false };

impl FaceState {
    fn is(&mut self, phase: u8) {
        self.status = self.status & !PHASE | phase;
    }
    fn raise(&mut self) {
        // One that is not allowed now does not come later.
        self.line |= self.interrupts;
    }
    /// There is a letter for the guest, or it is its turn.
    fn turn(&mut self) {
        self.status |= FULL_OUT;
        if !std::mem::replace(&mut self.letter, true) && !self.calls {
            self.raise();
        }
    }
    fn wrong(&mut self, why: u8) {
        (self.leaving, self.read) = (vec![why], 0);
        self.is(WRONG);
    }
    /// What the guest wrote has been seen.
    fn seen(&mut self) {
        (self.command, self.data) = (None, None);
        self.status &= !FULL_IN;
    }
    /// The guest wants the next letter of the answer.
    fn give(&mut self) {
        match self.leaving.get(self.read as usize) {
            None => {
                self.is(IDLE);
                self.turn();
            }
            Some(letter) if self.data == Some(NEXT) => {
                self.out = *letter;
                self.read += 1;
                self.turn();
            }
            Some(_) => {
                self.wrong(MISTAKE);
                self.turn();
                // Whatever else it wrote does not count.
                self.command = None;
            }
        }
    }
    /// The guest wrote something. Gives the command, if it is whole.
    fn wrote(&mut self) -> Option<Vec<u8>> {
        if self.command == Some(ABORT) {
            if self.status & PHASE != WRONG {
                // The answer that comes is of nobody.
                self.number = self.number.wrapping_add(1);
                self.wrong(ABORTED);
                self.turn();
            }
            self.seen();
            return None;
        }
        match self.status & PHASE {
            IDLE if self.command == Some(BEGIN) => {
                self.is(WRITES);
                self.command = None;
                (self.last, self.cut) = (false, false);
                self.entering.clear();
                self.turn();
            }
            READS => self.give(),
            WRITES => {
                if let Some(d) = self.data {
                    if self.entering.len() < MOST {
                        self.entering.push(d);
                    } else {
                        self.cut = true;
                    }
                }
                if std::mem::take(&mut self.last) {
                    self.leaving.clear();
                    self.read = 0;
                    // The guest waits until there is an answer.
                    return Some(std::mem::take(&mut self.entering));
                }
                if self.command == Some(END) {
                    self.command = None;
                    self.last = true;
                }
                self.turn();
            }
            WRONG if self.data.is_some() => {
                // It wants to know why.
                self.is(READS);
                self.data = Some(NEXT);
                self.give();
            }
            _ => {}
        }
        if self.command.is_some() {
            self.wrong(MISTAKE);
        }
        self.seen();
        None
    }
}

impl Face for FaceState {
    fn does(&mut self, what: Does) {
        match what {
            Does::Attention { on, line } => {
                self.status = self.status & !CALLS | if on { CALLS } else { 0 };
                if !on {
                    if std::mem::take(&mut self.calls) && !self.letter {
                        self.line = false;
                    }
                } else if line && !std::mem::replace(&mut self.calls, true) && !self.letter {
                    self.raise();
                }
            }
            Does::Interrupts(on) => self.interrupts = on,
            Does::Cold => {}
        }
    }
    fn answer(&mut self, number: u8, answer: &[u8]) {
        // Only that of the last command, and only once.
        if self.number != number || self.status & (PHASE | FULL_IN) != WRITES | FULL_IN {
            return;
        }
        self.number = number.wrapping_add(1);
        self.leaving = answer.iter().copied().take(MOST).collect();
        self.read = 0;
        self.is(READS);
        self.data = Some(NEXT);
        self.command = None;
        self.give();
        self.seen();
    }
}

pub struct Kcs {
    bmc: Bmc,
    s: KcsState,
}

impl Device for Kcs {
    const NAME: &'static str = "isa-ipmi-kcs";
    type Setup = bmc::Setup;
    type State = KcsState;

    /// Its controller goes on when the machine starts again, and so does what they were saying.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = bmc::OPTIONS;
    fn setup(options: &Options) -> Result<bmc::Setup, Refused> {
        bmc::setup(options)
    }
    fn new(setup: bmc::Setup) -> Result<Self, Refused> {
        let bmc = Bmc::new(setup)?;
        let s = KcsState { face: NEW, bmc: bmc.new_state(Ask(0)) };
        Ok(Kcs { bmc, s })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("ipmi-kcs", 2).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![Lines { name: "irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut KcsState {
        &mut self.s
    }
    fn check(&self, s: &KcsState) -> Result<(), Refused> {
        let f = &s.face;
        if f.entering.len() > MOST || f.leaving.len() > MOST || f.read as usize > f.leaving.len() {
            return Err(Refused::new("isa-ipmi-kcs: its messages are longer than they can be"));
        }
        self.bmc.check(&s.bmc)
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.face.line);
        self.bmc.resume(&self.s.bmc, cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if why == Reset::On {
            self.s.face = NEW;
            self.bmc.begin(&mut self.s.bmc, cx);
        }
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let f = &mut self.s.face;
        let value = if place.at == 0 {
            f.status &= !FULL_OUT;
            if std::mem::take(&mut f.letter) && !f.calls {
                f.line = false;
            }
            f.out
        } else {
            if std::mem::take(&mut f.calls) && !f.letter {
                f.line = false;
            }
            f.status
        };
        cx.set(0, f.line);
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let KcsState { face, bmc } = &mut self.s;
        if face.status & FULL_IN != 0 {
            // It has not seen what the guest wrote before.
            return;
        }
        *(if place.at == 0 { &mut face.data } else { &mut face.command }) = Some(value as u8);
        face.status |= FULL_IN;
        if let Some(command) = face.wrote() {
            let (cut, number) = (face.cut, face.number);
            self.bmc.command(bmc, &command, cut, number, face, cx);
        }
        cx.set(0, face.line);
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.bmc.due(&mut self.s.bmc, &mut self.s.face, cx);
        cx.set(0, self.s.face.line);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.bmc.answered(&mut self.s.bmc, ask, answer, &mut self.s.face, cx);
        cx.set(0, self.s.face.line);
    }
}
