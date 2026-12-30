// From: hw/char/escc.c
//
// Release 10.0.16 of QEMU.
//
// QEMU ESCC (Z8030/Z8530/Z85C30/SCC/ESCC) serial port emulation
//
// Copyright (c) 2003-2005 Fabrice Bellard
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
// Spec: docs/engine-specs/mac.md
// Public: Zilog, "SCC/ESCC User Manual", UM010903
//! The 8530, a chip with two serial ports: that of the Macs and of some Suns. The second port, B, is the first one of its lines and of its addresses.
//!
//! The keyboard and the mouse of a Sun, that the original can have in the place of the ports, are not here: who asks for them is told so.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Escc>();

const B: usize = 0;
const A: usize = 1;

/// The registers that are written, by their numbers.
mod w {
    pub const COMMAND: u8 = 0;
    pub const INTERRUPTS: u8 = 1;
    pub const RECEIVES: u8 = 3;
    pub const FORMAT: u8 = 4;
    pub const SENDS: u8 = 5;
    pub const MASTER: u8 = 9;
    pub const CODING: u8 = 10;
    pub const CLOCK: u8 = 11;
    pub const SPEED_LOW: u8 = 12;
    pub const SPEED_HIGH: u8 = 13;
    pub const OTHER: u8 = 14;
    pub const EDGES: u8 = 15;
}
/// And those that are read.
mod r {
    pub const STATUS: u8 = 0;
    pub const SPECIAL: u8 = 1;
    pub const VECTOR: u8 = 2;
    pub const PENDING: u8 = 3;
    pub const OTHER: u8 = 10;
}
/// Which of all is meant: the lowest three bits, and one more by a command.
const POINTER: u8 = 7;
mod command {
    pub const MASK: u8 = 0x38;
    pub const HIGH: u8 = 8;
    pub const STATUS_SEEN: u8 = 0x10;
    pub const SENT_SEEN: u8 = 0x28;
    pub const SERVED: u8 = 0x38;
}
mod status {
    pub const ARRIVED: u8 = 1;
    pub const EMPTY: u8 = 4;
    pub const CARRIER: u8 = 8;
    pub const SYNC: u8 = 0x10;
    pub const CLEAR_TO_SEND: u8 = 0x20;
    pub const UNDERRUN: u8 = 0x40;
    pub const BREAK: u8 = 0x80;
}
const SENDS_INTERRUPT: u8 = 2;
const RECEIVES_INTERRUPT: u8 = 0x18;
const RECEIVES_ON: u8 = 1;
const HUNT: u8 = 0x10;
const SENDS_ON: u8 = 8;
const LOOP: u8 = 0x10;
const ALL_SENT: u8 = 1;
const EIGHT_BITS: u8 = 6;
/// What the vector says when nothing interrupts.
const NONE: u8 = 6;

state! {
    /// One of the ports.
    pub struct Port: "escc_chn", version 1 {
        /// Which register is next.
        pointer: u8,
        /// A letter came, or one went: each one interrupts, and is being served.
        came: bool,
        went: bool,
        came_served: bool,
        went_served: bool,
        letter: u8,
        written: [u8; 16],
        read: [u8; 16],
        /// Its line, as it was last worked out.
        line: bool,
        to_send: Letters,
        going: Letters,
        sending: Option<Ask>,
        /// What the outside gave and has no room yet.
        waiting: Letters,
        listening: Option<Ask>,
    }
}
state! {
    /// What a guest can notice of it.
    pub struct EsccState: "escc", version 1 {
        /// B and A.
        ports: [Port; 2],
        next: Ask,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// Each register is at so many bytes of the one before, as a power of two.
    pub shift: u8,
    /// The lowest bit of the address says the port, and not the register.
    pub swapped: bool,
    /// Nobody is at the other end: the signals of a modem say so in the original.
    pub disabled: bool,
    /// The same registers also in the older order of the Macs, in an area of their own.
    pub legacy: bool,
}
/// So that its registers end somewhere.
const MOST: u8 = 28;
/// Its second area: orders of B and of A, and letters of B and of A, two bytes each. After those there is nothing that this chip has.
const LEGACY: u16 = 1;
const LEGACY_END: u64 = 8;

pub struct Escc {
    setup: Setup,
    s: EsccState,
}

fn new_port() -> Port {
    let mut read = [0; 16];
    // Some firmware waits for it at once.
    read[0] = status::EMPTY;
    Port {
        pointer: 0,
        came: false,
        went: false,
        came_served: false,
        went_served: false,
        letter: 0,
        written: [0; 16],
        read,
        line: false,
        to_send: Letters::new(),
        going: Letters::new(),
        sending: None,
        waiting: Letters::new(),
        listening: None,
    }
}

impl Port {
    fn w(&mut self, n: u8) -> &mut u8 {
        &mut self.written[usize::from(n & 15)]
    }
    fn r(&mut self, n: u8) -> &mut u8 {
        &mut self.read[usize::from(n & 15)]
    }
    fn soft_reset(&mut self, disabled: bool) {
        (self.pointer, self.letter) = (0, 0);
        (self.came, self.went, self.came_served, self.went_served) = (false, false, false, false);
        *self.w(w::COMMAND) = 0;
        *self.w(w::INTERRUPTS) &= 0x24;
        *self.w(w::RECEIVES) &= !RECEIVES_ON;
        *self.w(w::FORMAT) |= 4;
        *self.w(w::SENDS) &= 0x61;
        *self.w(w::MASTER) &= !0x20;
        *self.w(w::CODING) &= 0x60;
        *self.w(w::OTHER) = *self.w(w::OTHER) & 0xc3 | 0x20;
        *self.w(w::EDGES) = 0xf8;
        let modem = status::CARRIER | status::SYNC | status::CLEAR_TO_SEND;
        let full = self.to_send.is_full();
        let s = self.r(r::STATUS);
        *s = *s & (modem | status::BREAK) | status::UNDERRUN | if full { 0 } else { status::EMPTY } | if disabled { modem } else { 0 };
        let special = self.r(r::SPECIAL);
        *special = *special & ALL_SENT | EIGHT_BITS;
        *self.r(r::PENDING) = 0;
        *self.r(r::OTHER) &= 0x40;
    }
    fn hard_reset(&mut self, disabled: bool) {
        self.soft_reset(disabled);
        *self.w(w::MASTER) = *self.w(w::MASTER) & 3 | 0xc0;
        *self.w(w::CODING) = 0;
        *self.w(w::CLOCK) = 8;
        *self.w(w::OTHER) = *self.w(w::OTHER) & 0xc0 | LOOP | 0x20;
    }
    fn interrupts(&mut self) -> bool {
        let on = *self.w(w::INTERRUPTS);
        on & SENDS_INTERRUPT != 0 && self.went
            || matches!(on & RECEIVES_INTERRUPT, 8 | 0x10) && self.came
            || *self.w(w::EDGES) & status::BREAK != 0 && *self.r(r::STATUS) & status::BREAK != 0
    }
}

impl Escc {
    /// Each port has its line, and says in it what it has: in the original each one also says what the other one had when it was last touched, and may stay so.
    fn update(&mut self, n: usize, cx: &mut Cx) {
        let high = self.s.ports[n].interrupts();
        self.s.ports[n].line = high;
        cx.set(n as u16, high);
    }
    /// The vector is in the registers of B, and why it interrupts in those of A.
    fn say(&mut self, vector: u8) {
        *self.s.ports[B].r(r::VECTOR) = vector;
    }
    fn pending(&mut self, bit: u8, on: bool) {
        let p = self.s.ports[A].r(r::PENDING);
        *p = if on { *p | bit } else { *p & !bit };
    }
    fn set_came(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        (p.came, p.came_served) = (true, true);
        self.pending(if n == A { 0x20 } else { 4 }, true);
        self.say(if n == A { 0xc } else { 4 });
        self.update(n, cx);
    }
    fn set_went(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        p.went = true;
        if p.came_served {
            return;
        }
        p.went_served = true;
        if *p.w(w::INTERRUPTS) & SENDS_INTERRUPT != 0 {
            self.pending(if n == A { 0x10 } else { 2 }, true);
        }
        self.say(if n == A { 8 } else { 0 });
        self.update(n, cx);
    }
    fn clear_came(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        (p.came, p.came_served) = (false, false);
        self.pending(if n == A { 0x20 } else { 4 }, false);
        self.say(NONE);
        if self.s.ports[n].went {
            self.set_went(n, cx);
        }
        self.update(n, cx);
    }
    fn clear_went(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        (p.went, p.went_served) = (false, false);
        self.pending(if n == A { 0x10 } else { 2 }, false);
        self.say(NONE);
        if self.s.ports[n].came {
            self.set_came(n, cx);
        }
        self.update(n, cx);
    }

    fn arrives(&mut self, n: usize, letter: u8, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        *p.r(r::STATUS) |= status::ARRIVED;
        p.letter = letter;
        self.set_came(n, cx);
    }
    /// Takes the letter that waits, if there is where to put it, and asks for more.
    fn take_in(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        if *p.w(w::RECEIVES) & RECEIVES_ON != 0
            && *p.r(r::STATUS) & status::ARRIVED == 0
            && let Some(letter) = p.waiting.pop()
        {
            self.arrives(n, letter, cx);
        }
        let s = &mut self.s;
        let p = &mut s.ports[n];
        if p.waiting.is_empty() && p.listening.is_none() {
            let ask = s.next.take();
            p.listening = Some(ask);
            listen(n, ask, cx);
        }
    }
    fn send(&mut self, n: usize, letter: u8, cx: &mut Cx) {
        self.s.ports[n].went = false;
        self.update(n, cx);
        let p = &mut self.s.ports[n];
        if *p.w(w::SENDS) & SENDS_ON != 0 {
            if *p.w(w::OTHER) & LOOP != 0 {
                self.arrives(n, letter, cx);
            } else {
                // One that does not fit is lost: the guest was told that there was no room.
                p.to_send.push(letter);
                self.go(n, cx);
            }
        }
        self.room(n, cx);
    }
    fn room(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        *p.r(r::SPECIAL) |= ALL_SENT;
        if p.to_send.is_full() {
            *p.r(r::STATUS) &= !status::EMPTY;
        } else {
            *p.r(r::STATUS) |= status::EMPTY;
            self.set_went(n, cx);
        }
    }
    /// What waits begins to go, if nothing is going.
    fn go(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        if p.sending.is_none() && !p.to_send.is_empty() {
            p.going = std::mem::take(&mut p.to_send);
            let ask = self.s.next.take();
            p.sending = Some(ask);
            send(n, ask, &p.going, cx);
        }
    }

    fn write_register(&mut self, n: usize, value: u8, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        let which = std::mem::take(&mut p.pointer);
        match which {
            w::COMMAND => {
                let high = value & command::MASK == command::HIGH;
                p.pointer = value & POINTER | if high { 8 } else { 0 };
                match value & command::MASK {
                    // It would interrupt for ever if this did not end it, as the original does.
                    command::STATUS_SEEN => {
                        *p.r(r::STATUS) &= !status::BREAK;
                        self.update(n, cx);
                    }
                    command::SENT_SEEN => self.clear_went(n, cx),
                    command::SERVED => {
                        if std::mem::take(&mut p.came_served) {
                            if p.went {
                                self.set_went(n, cx);
                            }
                        } else {
                            p.went_served = false;
                        }
                        self.update(n, cx);
                    }
                    _ => {}
                }
            }
            w::RECEIVES => {
                *p.w(which) = value;
                if value & HUNT != 0 {
                    *p.r(r::STATUS) |= status::SYNC;
                }
                self.take_in(n, cx);
            }
            w::FORMAT => {
                *p.w(which) = value;
                *p.r(r::SPECIAL) |= ALL_SENT;
            }
            w::SPEED_LOW | w::SPEED_HIGH => (*p.w(which), *p.r(which)) = (value, value),
            w::MASTER => {
                let disabled = self.setup.disabled;
                match value & 0xc0 {
                    0 => return,
                    0x40 => self.s.ports[B].soft_reset(disabled),
                    0x80 => self.s.ports[A].soft_reset(disabled),
                    _ => self.s.ports.iter_mut().for_each(|p| p.hard_reset(disabled)),
                }
                self.update(B, cx);
                self.update(A, cx);
            }
            _ => *p.w(which) = value,
        }
    }
    /// Which port, and whether it is its letters.
    fn at(&self, place: Place) -> (usize, bool) {
        if place.area == LEGACY {
            return ((place.at >> 1 & 1) as usize, place.at & 4 != 0);
        }
        let at = place.at;
        let (low, high) = (at >> self.setup.shift & 1, at >> self.setup.shift >> 1 & 1);
        if self.setup.swapped { (low as usize, high != 0) } else { (high as usize, low != 0) }
    }
}

/// The port A is the first one of those outside.
fn outside(n: usize) -> u8 {
    if n == A { 0 } else { 1 }
}
fn send(n: usize, ask: Ask, letters: &Letters, cx: &mut Cx) {
    cx.ask(ask, Request::Of { drive: outside(n), what: Box::new(Request::Send(letters.clone())) });
}
fn listen(n: usize, ask: Ask, cx: &mut Cx) {
    cx.ask(ask, Request::Of { drive: outside(n), what: Box::new(Request::Listen { most: 16 }) });
}

impl Device for Escc {
    const NAME: &'static str = "escc";
    type Setup = Setup;
    type State = EsccState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "it_shift", kind: "number", about: "each register is at 1 << it_shift bytes of the one before" },
        Opt { name: "bit_swap", kind: "yes", about: "the lowest bit of the address says the port, and not the register" },
        Opt { name: "disabled", kind: "number", about: "nobody is at the other end" },
        Opt { name: "frequency", kind: "number", about: "of its clock. Nobody outside is told of the speed" },
        Opt { name: "chnAtype", kind: "number", about: "0, a serial port, is the only one that there is" },
        Opt { name: "chnBtype", kind: "number", about: "0, a serial port, is the only one that there is" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        for name in ["chnAtype", "chnBtype"] {
            if options.number(name)?.unwrap_or(0) != 0 {
                return Err(Refused::new(format!("{name}: the keyboard and the mouse of a Sun are not there yet")));
            }
        }
        options.number("frequency")?;
        Ok(Setup { shift: options.fitting("it_shift")?.unwrap_or(0), swapped: options.yes("bit_swap")?.unwrap_or(false), disabled: options.number("disabled")?.unwrap_or(0) != 0, legacy: false })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.shift > MOST {
            return Err(Refused::new(format!("it_shift={}: it is {MOST} at most", setup.shift)));
        }
        Ok(Escc { setup, s: EsccState { ports: [new_port(), new_port()], next: Ask(1) } })
    }
    fn shape(&self) -> Shape {
        let mut areas = vec![Area::new("escc", 4 << self.setup.shift).accepts(Size::One, Size::One).works(Size::One, Size::One)];
        if self.setup.legacy {
            areas.push(Area::new("escc-legacy", 0x100).accepts(Size::One, Size::One).works(Size::One, Size::One));
        }
        Shape {
            areas,
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 2 }],
        }
    }
    fn state(&mut self) -> &mut EsccState {
        &mut self.s
    }
    fn check(&self, s: &EsccState) -> Result<(), Refused> {
        let mut asks: Vec<Ask> = s.ports.iter().flat_map(|p| [p.sending, p.listening]).flatten().collect();
        let count = asks.len();
        asks.sort_unstable();
        asks.dedup();
        let good = asks.len() == count
            && asks.iter().all(|a| *a < s.next)
            && s.ports.iter().all(|p| p.pointer < 16 && p.sending.is_some() != p.going.is_empty() && (p.sending.is_some() || p.to_send.is_empty()) && (p.listening.is_none() || p.waiting.is_empty()));
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for (n, p) in self.s.ports.iter().enumerate() {
            cx.set(n as u16, p.line);
            if let Some(ask) = p.sending {
                send(n, ask, &p.going, cx);
            }
            if let Some(ask) = p.listening {
                listen(n, ask, cx);
            }
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in self.s.ports.iter().flat_map(|p| [p.sending, p.listening]).flatten() {
            cx.forget(ask);
        }
        self.s.ports = [new_port(), new_port()];
        for n in [B, A] {
            self.update(n, cx);
            self.take_in(n, cx);
        }
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if place.area == LEGACY && place.at >= LEGACY_END {
            return 0;
        }
        let (n, letters) = self.at(place);
        let p = &mut self.s.ports[n];
        if !letters {
            let which = std::mem::take(&mut p.pointer);
            return (*p.r(which)).into();
        }
        *p.r(r::STATUS) &= !status::ARRIVED;
        let letter = p.letter;
        self.clear_came(n, cx);
        self.take_in(n, cx);
        letter.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.area == LEGACY && place.at >= LEGACY_END {
            return;
        }
        let (n, letters) = self.at(place);
        if letters { self.send(n, value as u8, cx) } else { self.write_register(n, value as u8, cx) }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        for n in [B, A] {
            let p = &mut self.s.ports[n];
            if ask == p.sending {
                // Whether they came out or not, they have left the port.
                p.sending = None;
                p.going.clear();
                let was_full = p.to_send.is_full();
                self.go(n, cx);
                if was_full {
                    self.room(n, cx);
                }
                return;
            }
            if ask == p.listening {
                p.listening = None;
                match answer {
                    Answer::Letters(letters) => p.waiting = letters.clone(),
                    Answer::Break => {
                        *p.r(r::STATUS) |= status::BREAK;
                        self.update(n, cx);
                    }
                    // Nobody will ever say anything.
                    Answer::Failed => return,
                    _ => {}
                }
                self.take_in(n, cx);
                return;
            }
        }
    }
}
