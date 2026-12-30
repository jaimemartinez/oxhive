// From: hw/ipmi/ipmi_bt.c
//
// Copyright (c) 2015 Corey Minyard, MontaVista Software, LLC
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
// Public: Intelligent Platform Management Interface Specification, second generation, version 2.0, chapter 11
//! The quicker way of speaking with the controller that looks after a machine: three ports, by which a message goes whole.
//!
//! Its controller is the option `bmc`, with those that `ipmi_kcs` has.
use crate::ipmi_kcs::bmc::{self, Bmc, BmcState, Does, Face, MOST};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Bt>();
/// Where guests look for it, and its interrupt.
pub const PORT: u16 = 0xe4;
pub const IRQ: u16 = 5;

state! {
    pub struct BtState: "isa-ipmi-bt", version 1 {
        face: FaceState,
        bmc: BmcState,
    }
}
state! {
    /// What the guest sees.
    pub struct FaceState: "ipmi-bt", version 1 {
        control: u8,
        mask: u8,
        entering: Vec<u8>,
        cut: bool,
        leaving: Vec<u8>,
        read: u32,
        /// The command that has its answer pending: the number that it has here, and the one that the guest gave it.
        number: u8,
        guest_number: u8,
        /// Whether the controller lets it use the line, and how it is.
        interrupts: bool,
        line: bool,
    }
}

/// In the control register.
const EMPTY_IN: u8 = 1;
const FIRST_OUT: u8 = 2;
const COMMAND: u8 = 4;
const ANSWER: u8 = 8;
const CALLS: u8 = 0x10;
const GUEST_BUSY: u8 = 0x40;
const BUSY: u8 = 0x80;
/// In the mask of interrupts: whether the guest wants them, and that there is one.
const WANTED: u8 = 1;
const PENDING: u8 = 2;

const TOO_MANY: u8 = 0xca;
/// What it can do: the only command that does not go to the controller.
const ABOUT: (u8, u8) = (6 << 2, 0x36);

const NEW: FaceState = FaceState { control: 0, mask: 0, entering: Vec::new(), cut: false, leaving: Vec::new(), read: 0, number: 0, guest_number: 0, interrupts: false, line: false };

impl FaceState {
    fn interrupt(&mut self) {
        self.mask |= PENDING;
        self.line |= self.interrupts;
    }
    fn quiet(&mut self) {
        if self.mask & PENDING != 0 {
            self.mask &= !PENDING;
            self.line = false;
        }
    }
    /// The answer is there to be read.
    fn ready(&mut self, answer: Vec<u8>) {
        (self.leaving, self.read) = (answer, 0);
        self.control = self.control & !BUSY | ANSWER;
        if self.mask & (PENDING | WANTED) == WANTED {
            self.interrupt();
        }
    }
    /// The guest says that its command is there. Gives what has to go to the controller.
    fn command(&mut self) -> Option<Vec<u8>> {
        let m = &self.entering;
        if m.len() < 4 {
            return None;
        }
        // The first byte says how many come after it.
        if self.cut || usize::from(m[0]) != m.len() - 1 {
            self.control |= BUSY;
            self.entering.clear();
            return None;
        }
        if (m[1], m[3]) == ABOUT {
            // One command at a time, the size of each buffer as far as a byte says it, 10 seconds for an answer, and no need to try again.
            let answer = vec![9, m[1] | 4, m[2], m[3], 0, 1, 0xff, 0xff, 10, 0];
            self.ready(answer);
            return None;
        }
        self.guest_number = m[2];
        Some([&[m[1]], &m[3..]].concat())
    }
}

impl Face for FaceState {
    fn does(&mut self, what: Does) {
        match what {
            Does::Attention { on, line } => {
                if on == (self.control & CALLS != 0) {
                    return;
                }
                self.control ^= CALLS;
                if self.control & ANSWER != 0 {
                    // What there is to say of the answer goes first.
                } else if !on {
                    self.quiet();
                } else if line && self.mask & WANTED != 0 {
                    self.interrupt();
                }
            }
            Does::Interrupts(on) => self.interrupts = on,
            Does::Cold => {
                self.quiet();
                self.mask &= !WANTED;
            }
        }
    }
    fn answer(&mut self, number: u8, answer: &[u8]) {
        // Only that of the last command, and only once.
        let [function, what, rest @ ..] = answer else { return };
        if self.number != number || self.control & BUSY == 0 {
            return;
        }
        self.number = number.wrapping_add(1);
        // The first byte says how many come after it, so it cannot be longer.
        let rest = if rest.len() + 3 > 0xff { &[TOO_MANY] } else { rest };
        self.ready([&[rest.len() as u8 + 3, *function, self.guest_number, *what], rest].concat());
    }
}

pub struct Bt {
    bmc: Bmc,
    s: BtState,
}

impl Device for Bt {
    const NAME: &'static str = "isa-ipmi-bt";
    type Setup = bmc::Setup;
    type State = BtState;

    /// Its controller goes on when the machine starts again, and so does what they were saying.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = bmc::OPTIONS;
    fn setup(options: &Options) -> Result<bmc::Setup, Refused> {
        bmc::setup(options)
    }
    fn new(setup: bmc::Setup) -> Result<Self, Refused> {
        let bmc = Bmc::new(setup)?;
        let s = BtState { face: NEW, bmc: bmc.new_state(Ask(0)) };
        Ok(Bt { bmc, s })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("ipmi-bt", 4).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![Lines { name: "irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut BtState {
        &mut self.s
    }
    fn check(&self, s: &BtState) -> Result<(), Refused> {
        let f = &s.face;
        if f.entering.len() > MOST || f.leaving.len() > MOST || f.read as usize > f.leaving.len() {
            return Err(Refused::new("isa-ipmi-bt: its messages are longer than they can be"));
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

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        let f = &mut self.s.face;
        let value = match place.at {
            0 => f.control,
            1 => {
                let letter = f.leaving.get(f.read as usize).copied();
                if letter.is_some() {
                    f.read += 1;
                    if f.read as usize == f.leaving.len() {
                        f.leaving.clear();
                        f.read = 0;
                    }
                }
                letter.unwrap_or(0xff)
            }
            2 => f.mask,
            _ => 0xff,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (f, value) = (&mut self.s.face, value as u8);
        match place.at {
            0 => {
                if value & EMPTY_IN != 0 {
                    f.entering.clear();
                    f.cut = false;
                }
                if value & FIRST_OUT != 0 {
                    f.read = 0;
                }
                f.control &= !(value & (ANSWER | CALLS));
                f.control ^= value & GUEST_BUSY;
                if value & COMMAND != 0 {
                    f.control |= BUSY;
                    if let Some(command) = f.command() {
                        let number = f.number;
                        self.bmc.command(&mut self.s.bmc, &command, false, number, f, cx);
                    }
                }
            }
            1 => {
                if f.entering.len() < MOST {
                    f.entering.push(value);
                } else {
                    f.cut = true;
                }
            }
            2 => {
                if value & WANTED != 0 && f.mask & WANTED == 0 {
                    f.mask |= WANTED;
                    if f.control & (ANSWER | CALLS) != 0 {
                        f.interrupt();
                    }
                } else if value & WANTED == 0 && f.mask & WANTED != 0 {
                    f.mask &= !WANTED;
                    f.quiet();
                }
                if value & PENDING != 0 {
                    f.quiet();
                }
            }
            _ => {}
        }
        cx.set(0, f.line);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipmi_kcs::tests::{Bench, bench, sim};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Bt>(&sim());
        trial::laws::<Bt>(&bmc::Setup::Far);
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Bt>(&bmc::Setup::Far, &[include_str!("states/1.hex")]);
    }

    fn say(b: &mut Bench, message: &[u8]) -> Vec<u8> {
        b.set(0, EMPTY_IN);
        message.iter().for_each(|m| b.set(1, *m));
        b.set(0, COMMAND);
        assert_eq!(b.get(0) & (ANSWER | BUSY), ANSWER);
        b.set(0, ANSWER | GUEST_BUSY);
        assert_eq!(b.get(0) & (ANSWER | GUEST_BUSY), GUEST_BUSY);
        b.set(0, FIRST_OUT);
        let many = b.get(1);
        let out = (0..many).map(|_| b.get(1)).collect();
        // There is no more.
        assert_eq!(b.get(1), 0xff);
        b.set(0, GUEST_BUSY);
        assert_eq!(b.get(0) & GUEST_BUSY, 0);
        out
    }

    #[test]
    fn a_message_goes_whole_and_its_answer_comes() {
        let mut b = bench(KIND.make(&Options::default()).unwrap());
        assert_eq!([0, 1, 2, 3].map(|p| b.get(p)), [0, 0xff, 0, 0xff]);
        assert_eq!(say(&mut b, &[3, 0x18, 0x77, 0x36]), [0x1c, 0x77, 0x36, 0, 1, 0xff, 0xff, 10, 0]);
        assert_eq!(say(&mut b, &[3, 0x18, 0x78, 1]), [0x1c, 0x78, 1, 0, 0x20, 0, 0, 0, 2, 7, 0, 0, 0, 0, 0]);
        // One whose length is a lie has no answer, and does no harm.
        b.set(0, EMPTY_IN);
        [9, 0x18, 1, 1].iter().for_each(|m| b.set(1, *m));
        b.set(0, COMMAND);
        assert_eq!(b.get(0) & (ANSWER | BUSY), BUSY);
        (0..1000).for_each(|_| b.set(1, 7));
        b.set(0, COMMAND);
        assert_eq!(b.get(0) & (ANSWER | BUSY), BUSY);
        assert_eq!(say(&mut b, &[3, 0x18, 0x79, 0x99]), [0x1c, 0x79, 0x99, 0xc1]);
    }

    #[test]
    fn an_answer_too_long_for_its_first_byte_is_refused() {
        let mut b = bench(KIND.make(&Options::default()).unwrap());
        // 252 of the list of parts, with their count, their head and how it went, do not fit in 255.
        assert_eq!(say(&mut b, &[7, 0x28, 1, 0x11, 0, 0, 0, 252]), [0x2c, 1, 0x11, 0xca]);
        assert_eq!(say(&mut b, &[7, 0x28, 1, 0x11, 0, 0, 0, 200]).len(), 205);
    }

    #[test]
    fn it_interrupts_if_the_guest_wants_and_it_is_let() {
        let mut b = bench(KIND.make(&Options::default()).unwrap());
        b.set(2, WANTED);
        say(&mut b, &[3, 0x18, 1, 1]);
        // It says so in its register, and the controller does not let it use the line.
        assert_eq!((b.get(2), b.irq()), (WANTED | PENDING, false));
        b.set(2, WANTED | PENDING);
        assert_eq!(b.get(2), WANTED);
        say(&mut b, &[4, 0x18, 1, 0x2e, 1]);
        b.set(2, WANTED | PENDING);
        say(&mut b, &[3, 0x18, 1, 1]);
        assert!(b.irq());
        b.set(2, WANTED | PENDING);
        assert_eq!((b.get(2), b.irq()), (WANTED, false));
        // It begins again.
        say(&mut b, &[3, 0x18, 1, 2]);
        assert_eq!(b.get(2) & WANTED, 0);
    }
}
