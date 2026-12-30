// From: hw/char/serial.c
// Public: PC16550D, Universal Asynchronous Receiver/Transmitter with FIFOs, National Semiconductor, June 1995
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2008 Citrix Systems, Inc.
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
//! The serial port of a PC, a 16550A. It is also the example of how a device is written: what it holds is in `SerialState`, and everything else is worked out from it.
//!
//! What goes out goes at once, and not at the speed that the guest set: only the wait for more letters (four letters long) follows it.
//!
//! **A request whose end nobody knows is done again**: a letter may come out twice if the engine is replaced or fails between sending it and noting it. For a console that is allowed.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Serial>();

state! {
    /// What a guest can notice of a serial port.
    pub struct SerialState: "serial", version 1 {
        divisor: u16,
        enable: u8,
        control: u8,
        modem: u8,
        line: u8,
        scratch: u8,
        /// What stays of the FIFO control register: `FIFO` and the level.
        fifo: u8,
        /// The signals from outside, where the modem status register has them, and which ones moved since it was read.
        signals: u8,
        moved: u8,
        /// The letter that came and the one that waits to go, when there are no FIFOs.
        arrived: u8,
        holding: u8,
        received: Fifo<16>,
        to_send: Fifo<16>,
        /// Letters that the outside gave and that the guest has no room for.
        waiting: Fifo<16>,
        /// There is room to send, and the guest has not been told.
        room_unseen: bool,
        /// Letters have been waiting for too long without the level being reached.
        late: bool,
        late_at: Option<Ns>,
        /// The letter that is going out.
        going: u8,
        next: Ask,
        sending: Option<Ask>,
        listening: Option<Ask>,
        watching: Option<Ask>,
    }
}

/// Interrupt enable register.
mod enable {
    pub const RECEIVED: u8 = 1;
    pub const ROOM: u8 = 2;
    pub const LINE: u8 = 4;
    pub const MODEM: u8 = 8;
}
/// Interrupt identification register.
mod cause {
    pub const MODEM: u8 = 0;
    pub const NONE: u8 = 1;
    pub const ROOM: u8 = 2;
    pub const RECEIVED: u8 = 4;
    pub const LINE: u8 = 6;
    pub const LATE: u8 = 12;
    pub const FIFOS: u8 = 0xc0;
}
/// FIFO control register.
mod fifo {
    pub const ON: u8 = 1;
    pub const CLEAR_RECEIVED: u8 = 2;
    pub const CLEAR_TO_SEND: u8 = 4;
    /// What it remembers: whether they are on, the DMA mode and the level.
    pub const STAYS: u8 = 0xc9;
}
/// Line control register.
mod control {
    pub const TWO_STOPS: u8 = 4;
    pub const PARITY: u8 = 8;
    pub const EVEN: u8 = 0x10;
    pub const BREAK: u8 = 0x40;
    pub const DIVISOR: u8 = 0x80;
}
/// Modem control register.
mod modem {
    pub const TERMINAL_READY: u8 = 1;
    pub const REQUEST_TO_SEND: u8 = 2;
    pub const OUT1: u8 = 4;
    pub const OUT2: u8 = 8;
    pub const LOOP: u8 = 0x10;
}
/// Line status register.
mod line {
    pub const READY: u8 = 1;
    pub const OVERRUN: u8 = 2;
    pub const BREAK: u8 = 0x10;
    pub const ROOM: u8 = 0x20;
    pub const EMPTY: u8 = 0x40;
    /// Overrun, parity, frame and break.
    pub const FAULTS: u8 = 0x1e;
}
/// Modem status register: how each signal is. Those that moved are the same bits four places lower.
mod status {
    pub const CLEAR_TO_SEND: u8 = 0x10;
    pub const DATA_SET_READY: u8 = 0x20;
    pub const RING: u8 = 0x40;
    pub const CARRIER: u8 = 0x80;
}

/// The cable with somebody at the other end, which is how it is when nobody says anything.
const SIGNALS: u8 = status::CARRIER | status::DATA_SET_READY | status::CLEAR_TO_SEND;
const LATE: u16 = 0;
const IRQ: u16 = 0;

pub struct Serial {
    setup: Setup,
    s: SerialState,
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The speed with a divisor of 1.
    pub baudbase: u32,
    /// A letter that comes wakes up a machine that sleeps.
    pub wakeup: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { baudbase: 115_200, wakeup: false }
    }
}

fn new_state(next: Ask) -> SerialState {
    SerialState {
        // 9600 with the usual speed.
        divisor: 12,
        enable: 0,
        control: 0,
        modem: modem::OUT2,
        line: line::EMPTY | line::ROOM,
        scratch: 0,
        fifo: 0,
        signals: SIGNALS,
        moved: 0,
        arrived: 0,
        holding: 0,
        received: Fifo::new(),
        to_send: Fifo::new(),
        waiting: Fifo::new(),
        room_unseen: false,
        late: false,
        late_at: None,
        going: 0,
        next,
        sending: None,
        listening: None,
        watching: None,
    }
}

impl SerialState {
    fn fifos(&self) -> bool {
        self.fifo & fifo::ON != 0
    }
    fn looped(&self) -> bool {
        self.modem & modem::LOOP != 0
    }
    /// With how many letters it is worth telling the guest.
    fn level(&self) -> usize {
        [1, 4, 8, 14][usize::from(self.fifo >> 6)]
    }
    /// Why it interrupts: the first one of those that there are.
    fn cause(&self) -> u8 {
        let on = |what| self.enable & what != 0;
        if on(enable::LINE) && self.line & line::FAULTS != 0 {
            cause::LINE
        } else if on(enable::RECEIVED) && self.late {
            // The data sheet does not say that this one is covered too, but the chips do it.
            cause::LATE
        } else if on(enable::RECEIVED) && self.line & line::READY != 0 && (!self.fifos() || self.received.len() >= self.level()) {
            cause::RECEIVED
        } else if on(enable::ROOM) && self.room_unseen {
            cause::ROOM
        } else if on(enable::MODEM) && self.moved != 0 {
            cause::MODEM
        } else {
            cause::NONE
        }
    }
    /// How the signals that enter are: those of the outside, or the ones that leave when it is joined to itself.
    fn seen(&self) -> u8 {
        if !self.looped() {
            return self.signals;
        }
        let from = |out: u8, into: u8| if self.modem & out != 0 { into } else { 0 };
        from(modem::REQUEST_TO_SEND, status::CLEAR_TO_SEND) | from(modem::TERMINAL_READY, status::DATA_SET_READY) | from(modem::OUT1, status::RING) | from(modem::OUT2, status::CARRIER)
    }
    /// How many letters may be given to the guest now. Up to its level and no more, so that it has the time to answer that it wanted; above it, one at a time.
    fn room(&self) -> usize {
        if self.looped() {
            0
        } else if !self.fifos() {
            usize::from(self.line & line::READY == 0)
        } else if self.received.is_full() {
            0
        } else {
            self.level().checked_sub(self.received.len()).unwrap_or(1)
        }
    }
}

impl Serial {
    fn interrupt(&self, cx: &mut Cx) {
        cx.set(IRQ, self.s.cause() != cause::NONE);
    }

    /// How long a letter takes, with all its bits.
    fn letter(&self) -> u64 {
        let c = self.s.control;
        let bits = 1 + 5 + u64::from(c & 3) + u64::from(c & control::PARITY != 0) + if c & control::TWO_STOPS != 0 { 2 } else { 1 };
        match self.s.divisor {
            // The chip does not say. About this is what it gives.
            0 => bits * Ns::SECOND / 3500,
            d => bits * Ns::SECOND * u64::from(d) / u64::from(self.setup.baudbase),
        }
    }

    fn late_from_now(&mut self, cx: &mut Cx) {
        let at = Some(cx.now().after(4 * self.letter()));
        self.s.late_at = at;
        cx.wake(LATE, at);
    }

    fn receive(&mut self, letter: u8, cx: &mut Cx) {
        let s = &mut self.s;
        if s.fifos() {
            // One that does not fit is lost, and not those that were there.
            if !s.received.push(letter) {
                s.line |= line::OVERRUN;
            }
            s.line |= line::READY;
            self.late_from_now(cx);
        } else {
            if s.line & line::READY != 0 {
                s.line |= line::OVERRUN;
            }
            s.arrived = letter;
            s.line |= line::READY;
        }
    }

    /// Gives the guest what waits, as far as there is room, and asks for more when nothing is left.
    fn take_in(&mut self, cx: &mut Cx) {
        let mut some = false;
        while self.s.room() > 0
            && let Some(letter) = self.s.waiting.pop()
        {
            self.receive(letter, cx);
            some = true;
        }
        if some {
            self.interrupt(cx);
        }
        if self.s.waiting.is_empty() && self.s.listening.is_none() {
            let ask = self.s.next.take();
            self.s.listening = Some(ask);
            cx.ask(ask, self.listen());
        }
    }
    fn listen(&self) -> Request {
        Request::Listen { most: 16 }
    }
    fn watch(&self) -> Request {
        Request::Signals { seen: self.s.signals >> 4 }
    }

    /// The next letter begins to go, if there is one.
    fn send(&mut self, cx: &mut Cx) {
        while self.s.line & line::ROOM == 0 {
            let s = &mut self.s;
            s.going = if s.fifos() { s.to_send.pop().unwrap_or(0) } else { s.holding };
            if s.to_send.is_empty() {
                s.line |= line::ROOM;
                s.room_unseen = true;
                self.interrupt(cx);
            }
            if self.s.looped() {
                self.receive(self.s.going, cx);
                self.interrupt(cx);
            } else {
                let ask = self.s.next.take();
                self.s.sending = Some(ask);
                cx.ask(ask, Request::Send(Letters::of(&[self.s.going])));
                return;
            }
        }
        self.s.line |= line::EMPTY;
    }

    /// Notes which signals moved. A bell that begins to ring does not count, only one that stops.
    fn signals_were(&mut self, before: u8, cx: &mut Cx) {
        let now = self.s.seen();
        let mut moved = before ^ now;
        if now & status::RING != 0 {
            moved &= !status::RING;
        }
        if moved != 0 {
            self.s.moved |= moved >> 4;
            self.interrupt(cx);
        }
    }

    fn tell_cable(&self, cx: &mut Cx) {
        let c = self.s.control;
        cx.tell(Tell::Cable {
            bits_per_second: match self.s.divisor {
                0 => 3500,
                d => self.setup.baudbase / u32::from(d),
            },
            bits: 5 + (c & 3),
            parity: match c & (control::PARITY | control::EVEN) {
                control::PARITY => Parity::Odd,
                n if n & control::PARITY != 0 => Parity::Even,
                _ => Parity::None,
            },
            stops: if c & control::TWO_STOPS != 0 { 2 } else { 1 },
        });
    }
    fn tell_break(&self, cx: &mut Cx) {
        cx.tell(Tell::Break(self.s.control & control::BREAK != 0));
    }
    fn tell_modem(&self, cx: &mut Cx) {
        // Joined to itself it moves nothing outside.
        if !self.s.looped() {
            let on = |what| self.s.modem & what != 0;
            cx.tell(Tell::Modem { terminal_ready: on(modem::TERMINAL_READY), request_to_send: on(modem::REQUEST_TO_SEND) });
        }
    }

    fn write_data(&mut self, value: u8, cx: &mut Cx) {
        let s = &mut self.s;
        s.holding = value;
        if s.fifos() {
            // The guest wrote without looking: the oldest one is lost.
            if s.to_send.is_full() {
                s.to_send.pop();
            }
            s.to_send.push(value);
        }
        s.room_unseen = false;
        s.line &= !(line::ROOM | line::EMPTY);
        self.interrupt(cx);
        if self.s.sending.is_none() {
            self.send(cx);
        }
    }

    fn read_data(&mut self, cx: &mut Cx) -> u8 {
        let s = &mut self.s;
        let letter;
        if s.fifos() {
            letter = s.received.pop().unwrap_or(0);
            s.late = false;
            if s.received.is_empty() {
                s.line &= !(line::READY | line::BREAK);
            } else {
                self.late_from_now(cx);
            }
        } else {
            letter = s.arrived;
            s.line &= !(line::READY | line::BREAK);
        }
        self.interrupt(cx);
        self.take_in(cx);
        letter
    }

    fn write_enable(&mut self, value: u8, cx: &mut Cx) {
        let changed = (self.s.enable ^ value) & 0x0f;
        self.s.enable = value & 0x0f;
        if changed & enable::ROOM != 0 {
            // If there is room, asking for this interrupt gives it again, also when it had been seen. Windows needs it, and the data sheet does not say it.
            self.s.room_unseen = value & enable::ROOM != 0 && self.s.line & line::ROOM != 0;
        }
        self.interrupt(cx);
    }

    fn write_fifo(&mut self, mut value: u8, cx: &mut Cx) {
        let s = &mut self.s;
        if (value ^ s.fifo) & fifo::ON != 0 {
            value |= fifo::CLEAR_RECEIVED | fifo::CLEAR_TO_SEND;
        }
        if value & fifo::CLEAR_RECEIVED != 0 {
            s.received.clear();
            s.line &= !(line::READY | line::BREAK);
            s.late = false;
            s.late_at = None;
            cx.wake(LATE, None);
        }
        if value & fifo::CLEAR_TO_SEND != 0 {
            s.to_send.clear();
            s.line |= line::ROOM;
            s.room_unseen = true;
        }
        s.fifo = value & fifo::STAYS;
        self.interrupt(cx);
        self.take_in(cx);
    }
}

impl Device for Serial {
    const NAME: &'static str = "serial";
    type Setup = Setup;
    type State = SerialState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "baudbase", kind: "number", about: "the speed with a divisor of 1" },
        Opt { name: "wakeup", kind: "yes", about: "a letter that comes wakes up a machine that sleeps" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup { baudbase: options.fitting("baudbase")?.unwrap_or(own.baudbase), wakeup: options.yes("wakeup")?.unwrap_or(own.wakeup) })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.baudbase == 0 {
            return Err(Refused::new("baudbase=0: a port needs some speed"));
        }
        Ok(Serial { setup, s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("serial", 8).works(Size::One, Size::One).unaligned()],
            lines_in: vec![],
            lines_out: vec![Lines { name: "irq", first: IRQ, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut SerialState {
        &mut self.s
    }

    fn check(&self, s: &SerialState) -> Result<(), Refused> {
        let (room, empty) = (s.line & line::ROOM != 0, s.line & line::EMPTY != 0);
        let asks = [s.sending, s.listening, s.watching];
        let good = s.enable < 0x10
            && s.modem < 0x20
            && s.fifo & !fifo::STAYS == 0
            && s.signals & 0x0f == 0
            && s.moved < 0x10
            && empty == s.sending.is_none()
            && (room || !empty)
            && (room || !s.fifos() || !s.to_send.is_empty())
            && (s.fifos() || s.received.is_empty() && s.to_send.is_empty())
            && asks.iter().flatten().all(|a| *a < s.next)
            && (0..3).all(|n| asks[n].is_none() || !asks[..n].contains(&asks[n]));
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.interrupt(cx);
        cx.wake(LATE, self.s.late_at);
        self.tell_cable(cx);
        self.tell_break(cx);
        self.tell_modem(cx);
        if let Some(ask) = self.s.sending {
            cx.ask(ask, Request::Send(Letters::of(&[self.s.going])));
        }
        if let Some(ask) = self.s.listening {
            cx.ask(ask, self.listen());
        }
        if let Some(ask) = self.s.watching {
            cx.ask(ask, self.watch());
        }
    }

    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.sending, self.s.listening, self.s.watching].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        self.s.watching = Some(self.s.next.take());
        self.s.listening = Some(self.s.next.take());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let divisor = self.s.control & control::DIVISOR != 0;
        let value = match place.at {
            0 if divisor => self.s.divisor as u8,
            0 => self.read_data(cx),
            1 if divisor => (self.s.divisor >> 8) as u8,
            1 => self.s.enable,
            2 => {
                let cause = self.s.cause();
                if cause == cause::ROOM {
                    self.s.room_unseen = false;
                    self.interrupt(cx);
                }
                cause | if self.s.fifos() { cause::FIFOS } else { 0 }
            }
            3 => self.s.control,
            4 => self.s.modem,
            5 => {
                let value = self.s.line;
                if value & (line::BREAK | line::OVERRUN) != 0 {
                    self.s.line &= !(line::BREAK | line::OVERRUN);
                    self.interrupt(cx);
                }
                value
            }
            6 => {
                let value = self.s.seen() | self.s.moved;
                if self.s.moved != 0 {
                    self.s.moved = 0;
                    self.interrupt(cx);
                }
                value
            }
            _ => self.s.scratch,
        };
        value.into()
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        let divisor = self.s.control & control::DIVISOR != 0;
        match place.at {
            0 if divisor => {
                self.s.divisor = self.s.divisor & 0xff00 | u16::from(value);
                self.tell_cable(cx);
            }
            0 => self.write_data(value, cx),
            1 if divisor => {
                self.s.divisor = self.s.divisor & 0x00ff | u16::from(value) << 8;
                self.tell_cable(cx);
            }
            1 => self.write_enable(value, cx),
            2 => self.write_fifo(value, cx),
            3 => {
                let before = std::mem::replace(&mut self.s.control, value);
                self.tell_cable(cx);
                if (before ^ value) & control::BREAK != 0 {
                    self.tell_break(cx);
                }
            }
            4 => {
                let before = self.s.seen();
                let was = std::mem::replace(&mut self.s.modem, value & 0x1f);
                self.signals_were(before, cx);
                if was != self.s.modem {
                    self.tell_modem(cx);
                    // What came while it was joined to itself waited outside.
                    self.take_in(cx);
                }
            }
            // Those of the status are only read.
            5 | 6 => {}
            _ => self.s.scratch = value,
        }
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.s.late_at = None;
        if !self.s.received.is_empty() {
            self.s.late = true;
            self.interrupt(cx);
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        if ask == self.s.sending {
            // Whether it came out or not, it has left the port.
            self.s.sending = None;
            self.send(cx);
        } else if ask == self.s.listening {
            self.s.listening = None;
            if self.setup.wakeup && matches!(answer, Answer::Letters(_) | Answer::Break) {
                cx.tell(Tell::WakeUp);
            }
            match answer {
                Answer::Letters(letters) => {
                    for l in letters.as_slice() {
                        self.s.waiting.push(*l);
                    }
                }
                Answer::Break if !self.s.looped() => {
                    // It counts as a letter of zeros.
                    self.receive(0, cx);
                    self.s.line |= line::BREAK;
                    self.interrupt(cx);
                }
                // Nobody will ever say anything.
                Answer::Failed => return,
                _ => {}
            }
            self.take_in(cx);
        } else if ask == self.s.watching {
            self.s.watching = None;
            match answer {
                Answer::Signals(now) => {
                    let before = self.s.seen();
                    self.s.signals = now << 4;
                    self.signals_were(before, cx);
                }
                Answer::Failed => return,
                _ => {}
            }
            let ask = self.s.next.take();
            self.s.watching = Some(ask);
            cx.ask(ask, self.watch());
        }
    }
}
