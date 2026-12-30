// Spec: docs/engine-specs/avr.md
// Public: ATmega640/1280/1281/2560/2561 data sheet, chapter 22, USART
//! A serial port of an ATmega. The speed, the parity and the stop bits are kept and change nothing; what goes out goes at once.
//!
//! Where whoever takes the letters is slower than the guest, up to 32 wait here, and then the bit that says that there is room goes off until there is, as in the chip.
//!
//! **A request whose end nobody knows is done again**, as in the serial port of a PC.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usart>();

state! {
    /// What a guest can notice of it.
    pub struct UsartState: "avr-usart", version 1 {
        status: u8,
        control: u8,
        format: u8,
        speed: [u8; 2],
        /// The bits of a letter that count.
        bits: u8,
        /// The letter that came, if the guest has not read it.
        arrived: Option<u8>,
        /// One that the outside gave and that has no room yet.
        waiting: Option<u8>,
        /// The three lines, as they are.
        lines: u8,
        /// It is turned off to save.
        off: bool,
        to_send: Letters,
        going: Letters,
        next: Ask,
        sending: Option<Ask>,
        listening: Option<Ask>,
    }
}

/// UCSRnA.
mod status {
    pub const ARRIVED: u8 = 0x80;
    pub const SENT: u8 = 0x40;
    pub const EMPTY: u8 = 0x20;
    /// Double speed, and the way of several processors.
    pub const KEPT: u8 = 3;
}
/// UCSRnB. Those that ask for an interrupt are where the status has why.
mod control {
    pub const RECEIVES: u8 = 0x10;
    pub const SENDS: u8 = 8;
    pub const LONG: u8 = 4;
    /// The ninth bit that came is only read.
    pub const NINTH: u8 = 2;
}
/// Its lines, and the bit of the status and of the control that each one goes by.
const LINES: [(u16, u8); 3] = [(0, status::ARRIVED), (1, status::EMPTY), (2, status::SENT)];
const OFF: u16 = 0;

pub struct Usart(UsartState);

fn new_state(next: Ask) -> UsartState {
    UsartState {
        status: status::EMPTY,
        control: 0,
        format: 6,
        speed: [0; 2],
        bits: 0xff,
        arrived: None,
        waiting: None,
        lines: 0,
        off: false,
        to_send: Letters::new(),
        going: Letters::new(),
        next,
        sending: None,
        listening: None,
    }
}

impl Usart {
    fn set(&mut self, why: u8, high: bool, cx: &mut Cx) {
        let s = &mut self.0;
        s.lines = if high { s.lines | why } else { s.lines & !why };
        for (line, bit) in LINES {
            if bit == why {
                cx.set(line, high);
            }
        }
    }
    /// The line goes up again, also if it was: a processor that has already taken that interrupt takes another one.
    fn again(&mut self, why: u8, cx: &mut Cx) {
        self.set(why, false, cx);
        self.set(why, true, cx);
    }
    fn asks(&self, why: u8) -> bool {
        self.0.control & why != 0
    }

    /// Takes the letter that waits, if there is where to put it, and asks for the next one.
    fn take_in(&mut self, cx: &mut Cx) {
        let s = &mut self.0;
        if s.control & control::RECEIVES != 0 && s.arrived.is_none() && s.waiting.is_some() {
            s.arrived = s.waiting.take();
            s.status |= status::ARRIVED;
            if self.asks(status::ARRIVED) {
                self.again(status::ARRIVED, cx);
            }
        }
        let s = &mut self.0;
        if s.waiting.is_none() && s.listening.is_none() {
            let ask = s.next.take();
            s.listening = Some(ask);
            cx.ask(ask, Request::Listen { most: 1 });
        }
    }

    fn send(&mut self, letter: u8, cx: &mut Cx) {
        let s = &mut self.0;
        if s.control & control::SENDS == 0 || !s.to_send.push(letter) {
            return;
        }
        s.status |= status::SENT;
        self.go(cx);
        if self.asks(status::SENT) {
            self.again(status::SENT, cx);
            self.0.status &= !status::SENT;
        }
        self.room(cx);
    }
    /// What waits begins to go, if nothing is going.
    fn go(&mut self, cx: &mut Cx) {
        let s = &mut self.0;
        if s.sending.is_none() && !s.to_send.is_empty() {
            s.going = std::mem::take(&mut s.to_send);
            let ask = s.next.take();
            s.sending = Some(ask);
            cx.ask(ask, Request::Send(s.going.clone()));
        }
    }
    /// Says whether another letter fits.
    fn room(&mut self, cx: &mut Cx) {
        let s = &mut self.0;
        if s.to_send.is_full() {
            s.status &= !status::EMPTY;
            self.set(status::EMPTY, false, cx);
        } else {
            s.status |= status::EMPTY;
            if self.asks(status::EMPTY) {
                self.again(status::EMPTY, cx);
            }
        }
    }

    fn read_data(&mut self, cx: &mut Cx) -> u8 {
        let letter = self.0.arrived.take().unwrap_or(0) & self.0.bits;
        self.0.status &= !status::ARRIVED;
        self.set(status::ARRIVED, false, cx);
        self.take_in(cx);
        letter
    }

    fn write_control(&mut self, value: u8, cx: &mut Cx) {
        let s = &mut self.0;
        s.control = value & !control::NINTH | s.control & control::NINTH;
        if s.control & control::RECEIVES == 0 {
            s.arrived = None;
        }
        self.size();
        for (_, why) in LINES {
            if self.asks(why) && self.0.status & why != 0 {
                self.again(why, cx);
            } else {
                self.set(why, false, cx);
            }
        }
        self.take_in(cx);
    }

    /// Those that are not allowed leave the last one. Of nine bits, eight are seen.
    fn size(&mut self) {
        let s = &mut self.0;
        let n = s.format >> 1 & 3 | s.control & control::LONG;
        match n {
            0..4 => s.bits = 0xff >> (3 - n),
            7 => s.bits = 0xff,
            _ => {}
        }
    }
}

impl Device for Usart {
    const NAME: &'static str = "avr-usart";
    type Setup = ();
    type State = UsartState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Usart(new_state(Ask(1))))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("avr-usart", 7).works(Size::One, Size::One).unaligned()],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: OFF, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 3 }],
        }
    }
    fn state(&mut self) -> &mut UsartState {
        &mut self.0
    }

    fn check(&self, s: &UsartState) -> Result<(), Refused> {
        let asks = [s.sending, s.listening];
        let good = s.lines & !(status::ARRIVED | status::SENT | status::EMPTY) == 0
            && matches!(s.bits, 0x1f | 0x3f | 0x7f | 0xff)
            && s.sending.is_some() != s.going.is_empty()
            && (s.sending.is_some() || s.to_send.is_empty())
            && !(s.listening.is_some() && s.waiting.is_some())
            && asks.iter().flatten().all(|a| *a < s.next)
            && (asks[0].is_none() || asks[0] != asks[1]);
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        let s = &self.0;
        for (line, why) in LINES {
            cx.set(line, s.lines & why != 0);
        }
        if let Some(ask) = s.sending {
            cx.ask(ask, Request::Send(s.going.clone()));
        }
        if let Some(ask) = s.listening {
            cx.ask(ask, Request::Listen { most: 1 });
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.0.sending, self.0.listening].into_iter().flatten() {
            cx.forget(ask);
        }
        self.0 = new_state(self.0.next);
        self.0.listening = Some(self.0.next.take());
        self.resume(cx);
    }

    fn line(&mut self, _line: u16, high: bool, cx: &mut Cx) {
        if std::mem::replace(&mut self.0.off, high) == high || !high {
            return;
        }
        // Its registers begin again. What was already given to the outside goes on.
        let s = &mut self.0;
        *s = UsartState { off: true, waiting: s.waiting, to_send: s.to_send.clone(), going: s.going.clone(), sending: s.sending, listening: s.listening, ..new_state(s.next) };
        if s.to_send.is_full() {
            s.status &= !status::EMPTY;
        }
        for (_, why) in LINES {
            self.set(why, false, cx);
        }
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        if self.0.off {
            return 0;
        }
        let s = &self.0;
        let value = match place.at {
            0 => s.status,
            1 => s.control,
            2 => s.format,
            4 => s.speed[0],
            5 => s.speed[1],
            6 => self.read_data(cx),
            _ => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if self.0.off {
            return;
        }
        let value = value as u8;
        let s = &mut self.0;
        match place.at {
            0 => {
                s.status = s.status & !status::KEPT | value & status::KEPT;
                if value & status::SENT != 0 {
                    s.status &= !status::SENT;
                    self.set(status::SENT, false, cx);
                }
            }
            1 => self.write_control(value, cx),
            2 => {
                s.format = value;
                self.size();
            }
            4 => s.speed[0] = value,
            5 => s.speed[1] = value & 0x0f,
            6 => self.send(value, cx),
            _ => {}
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        if ask == self.0.sending {
            // Whether they came out or not, they have left the port.
            self.0.sending = None;
            self.0.going.clear();
            let was_full = self.0.to_send.is_full();
            self.go(cx);
            if was_full {
                self.room(cx);
            }
        } else if ask == self.0.listening {
            match answer {
                Answer::Letters(letters) => {
                    self.0.listening = None;
                    self.0.waiting = letters.as_slice().first().copied();
                }
                // It counts as a letter of zeros.
                Answer::Break => {
                    self.0.listening = None;
                    self.0.waiting = Some(0);
                }
                // Nobody will ever say anything.
                Answer::Failed => {
                    self.0.listening = None;
                    return;
                }
                _ => self.0.listening = None,
            }
            self.take_in(cx);
        }
    }
}
