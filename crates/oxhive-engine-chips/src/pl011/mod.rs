// Spec: docs/engine-specs/arm-primecell.md
// Public: ARM DDI 0183, PrimeCell UART (PL011) Technical Reference Manual
//! The serial port of the ARM boards. The speed is kept and changes nothing: what goes out goes at once.
//!
//! Where whoever takes the letters is slower than the guest, up to 32 wait here, and then its flag says that it is full until there is room, as in the chip.
//!
//! **A request whose end nobody knows is done again**, as in the serial port of a PC.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pl011>();

state! {
    pub struct Pl011State: "pl011", version 1 {
        control: u16,
        line: u8,
        levels: u8,
        mask: u16,
        raw: u16,
        dma: u8,
        low_power: u8,
        whole: u16,
        fraction: u8,
        /// What was wrong with the last one that was read.
        errors: u8,
        /// Those that wait for the guest, with what is wrong with each one from bit 8 on.
        received: Vec<u16>,
        /// The last one that was read: it is given again if there are no more.
        last: u16,
        /// One had no place after those that are there.
        lost: bool,
        /// Letters that the outside gave and that the guest has no room for.
        waiting: Fifo<16>,
        to_send: Letters,
        going: Letters,
        next: Ask,
        sending: Option<Ask>,
        listening: Option<Ask>,
    }
}

mod reg {
    pub const DATA: u64 = 0x00;
    pub const ERRORS: u64 = 0x04;
    pub const FLAGS: u64 = 0x18;
    pub const LOW_POWER: u64 = 0x20;
    pub const WHOLE: u64 = 0x24;
    pub const FRACTION: u64 = 0x28;
    pub const LINE: u64 = 0x2c;
    pub const CONTROL: u64 = 0x30;
    pub const LEVELS: u64 = 0x34;
    pub const MASK: u64 = 0x38;
    pub const RAW: u64 = 0x3c;
    pub const SEEN: u64 = 0x40;
    pub const CLEAR: u64 = 0x44;
    pub const DMA: u64 = 0x48;
}
mod flag {
    pub const EMPTY: u16 = 0x10;
    pub const NO_ROOM: u16 = 0x20;
    pub const FULL: u16 = 0x40;
    pub const ALL_SENT: u16 = 0x80;
    pub const BUSY: u16 = 8;
}
/// Each line of the modem: the output that it follows when the port is joined to itself, its flag and its interrupt.
const MODEM: [(u16, u16, u16); 4] = [(1 << 11, 1, 1 << 1), (1 << 10, 2, 1 << 3), (1 << 12, 4, 1 << 2), (1 << 13, 0x100, 1 << 0)];
const LOOP: u16 = 1 << 7;
mod line {
    pub const BREAK: u8 = 1;
    pub const QUEUE: u8 = 0x10;
}
mod why {
    pub const RECEIVED: u16 = 1 << 4;
    pub const SENT: u16 = 1 << 5;
    pub const LATE: u16 = 1 << 6;
    pub const MODEM: u16 = 0xf;
    pub const ERRORS: u16 = 0x780;
    pub const ALL: u16 = 0x7ff;
}
/// Its lines out, and which interrupts go by each one.
const LINES: [u16; 6] = [why::ALL, why::RECEIVED, why::SENT, why::LATE, why::MODEM, why::ERRORS];
const BREAK: u16 = 1 << 10;
const LOST: u16 = 1 << 11;
const PLACES: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pl011Setup {
    /// That of Luminary, that only says another identity.
    pub luminary: bool,
}

pub struct Pl011 {
    setup: Pl011Setup,
    s: Pl011State,
}

fn new_state(next: Ask) -> Pl011State {
    Pl011State {
        control: 0x300,
        line: 0,
        levels: 0x12,
        mask: 0,
        raw: 0,
        dma: 0,
        low_power: 0,
        whole: 0,
        fraction: 0,
        errors: 0,
        received: Vec::new(),
        last: 0,
        lost: false,
        waiting: Fifo::new(),
        to_send: Letters::new(),
        going: Letters::new(),
        next,
        sending: None,
        listening: None,
    }
}

/// The identity of a piece of ARM: a byte in each word from 0xfe0 on, that ends as all of them.
pub(crate) fn identity(at: u64, own: [u8; 4]) -> u64 {
    match at {
        0xfe0..=0xfec if at.is_multiple_of(4) => own[(at - 0xfe0) as usize / 4].into(),
        0xff0..=0xffc if at.is_multiple_of(4) => [0x0d, 0xf0, 0x05, 0xb1][(at - 0xff0) as usize / 4],
        _ => 0,
    }
}

impl Pl011State {
    fn places(&self) -> usize {
        if self.line & line::QUEUE != 0 { PLACES } else { 1 }
    }
    fn looped(&self) -> bool {
        self.control & LOOP != 0
    }
    /// The flags of the modem: only joined to itself is there one.
    fn modem(&self) -> u16 {
        MODEM.iter().filter(|(out, ..)| self.looped() && self.control & out != 0).fold(0, |all, (_, flag, _)| all | flag)
    }
    fn flags(&self) -> u16 {
        let is = |so: bool, flag: u16| if so { flag } else { 0 };
        let none = self.to_send.is_empty();
        self.modem() | is(self.received.is_empty(), flag::EMPTY) | is(self.received.len() >= self.places(), flag::FULL) | is(none, flag::ALL_SENT) | is(!none, flag::BUSY) | is(self.to_send.is_full(), flag::NO_ROOM)
    }
}

impl Pl011 {
    fn tell(&self, cx: &mut Cx) {
        for (n, of) in (0..).zip(LINES) {
            cx.set(n, self.s.raw & self.s.mask & of != 0);
        }
    }
    fn receive(&mut self, letter: u16) {
        let s = &mut self.s;
        if s.received.len() >= s.places() {
            s.lost = true;
            return;
        }
        s.received.push(letter | if std::mem::take(&mut s.lost) { LOST } else { 0 });
        s.raw |= why::RECEIVED;
    }
    /// Gives the guest what waits, as far as there is room, and asks for more when nothing is left.
    fn take_in(&mut self, cx: &mut Cx) {
        if self.s.looped() {
            // What comes from outside is lost.
            self.s.waiting.clear();
        }
        while self.s.received.len() < self.s.places()
            && let Some(letter) = self.s.waiting.pop()
        {
            self.receive(letter.into());
        }
        if self.s.waiting.is_empty() && self.s.listening.is_none() {
            let ask = self.s.next.take();
            self.s.listening = Some(ask);
            cx.ask(ask, Request::Listen { most: PLACES as u16 });
        }
    }
    fn read_data(&mut self, cx: &mut Cx) -> u16 {
        let s = &mut self.s;
        if !s.received.is_empty() {
            s.last = s.received.remove(0);
        }
        if s.received.is_empty() {
            s.raw &= !why::RECEIVED;
        }
        s.errors = (s.last >> 8) as u8;
        let letter = s.last;
        self.take_in(cx);
        letter
    }
    fn send(&mut self, letter: u8, cx: &mut Cx) {
        if self.s.looped() {
            self.receive(letter.into());
            self.s.raw |= why::SENT;
        } else if self.s.to_send.push(letter) {
            self.go(cx);
            if !self.s.to_send.is_full() {
                self.s.raw |= why::SENT;
            }
        }
    }
    /// What waits begins to go, if nothing is going.
    fn go(&mut self, cx: &mut Cx) {
        let s = &mut self.s;
        if s.sending.is_none() && !s.to_send.is_empty() {
            s.going = std::mem::take(&mut s.to_send);
            let ask = s.next.take();
            s.sending = Some(ask);
            cx.ask(ask, Request::Send(s.going.clone()));
        }
    }
    fn write_line(&mut self, value: u8, cx: &mut Cx) {
        let changed = std::mem::replace(&mut self.s.line, value) ^ value;
        if changed & line::QUEUE != 0 {
            self.s.received.clear();
            self.s.lost = false;
            self.s.raw &= !why::RECEIVED;
        }
        if changed & line::BREAK != 0 {
            let on = value & line::BREAK != 0;
            if !self.s.looped() {
                cx.tell(Tell::Break(on));
            } else if on {
                self.receive(BREAK);
            }
        }
        self.take_in(cx);
    }
    fn write_control(&mut self, value: u16, cx: &mut Cx) {
        let before = self.s.modem();
        self.s.control = value;
        let moved = before ^ self.s.modem();
        self.s.raw |= MODEM.iter().filter(|(_, flag, _)| moved & flag != 0).fold(0, |all, (.., why)| all | why);
        self.take_in(cx);
    }
}

impl Device for Pl011 {
    const NAME: &'static str = "pl011";
    type Setup = Pl011Setup;
    type State = Pl011State;

    const OPTIONS: &'static [Opt] = &[Opt { name: "luminary", kind: "yes", about: "it says that it is the one of Luminary" }];
    fn setup(options: &Options) -> Result<Pl011Setup, Refused> {
        Ok(Pl011Setup { luminary: options.yes("luminary")?.unwrap_or(false) })
    }
    fn new(setup: Pl011Setup) -> Result<Self, Refused> {
        Ok(Pl011 { setup, s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("pl011", 0x1000).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES.len() as u16 }] }
    }
    fn state(&mut self) -> &mut Pl011State {
        &mut self.s
    }
    fn check(&self, s: &Pl011State) -> Result<(), Refused> {
        let asks = [s.sending, s.listening];
        let good = s.received.len() <= s.places()
            && s.received.iter().chain([&s.last]).all(|n| n >> 12 == 0)
            && s.sending.is_some() != s.going.is_empty()
            && (s.sending.is_some() || s.to_send.is_empty())
            && !(s.listening.is_some() && !s.waiting.is_empty())
            && asks.iter().flatten().all(|a| *a < s.next)
            && (asks[0].is_none() || asks[0] != asks[1]);
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
        if let Some(ask) = self.s.sending {
            cx.ask(ask, Request::Send(self.s.going.clone()));
        }
        if let Some(ask) = self.s.listening {
            cx.ask(ask, Request::Listen { most: PLACES as u16 });
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.sending, self.s.listening].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        self.s.listening = Some(self.s.next.take());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let s = &self.s;
        match place.at {
            reg::DATA => {
                let letter = self.read_data(cx);
                self.tell(cx);
                letter.into()
            }
            reg::ERRORS => s.errors.into(),
            reg::FLAGS => s.flags().into(),
            reg::LOW_POWER => s.low_power.into(),
            reg::WHOLE => s.whole.into(),
            reg::FRACTION => s.fraction.into(),
            reg::LINE => s.line.into(),
            reg::CONTROL => s.control.into(),
            reg::LEVELS => s.levels.into(),
            reg::MASK => s.mask.into(),
            reg::RAW => s.raw.into(),
            reg::SEEN => (s.raw & s.mask).into(),
            reg::DMA => s.dma.into(),
            at => identity(at, if self.setup.luminary { [0x11, 0x00, 0x18, 0x01] } else { [0x11, 0x10, 0x14, 0x00] }),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let s = &mut self.s;
        match place.at {
            reg::DATA => self.send(value as u8, cx),
            reg::ERRORS => s.errors = 0,
            reg::LOW_POWER => s.low_power = value as u8,
            reg::WHOLE => s.whole = value as u16,
            reg::FRACTION => s.fraction = value as u8 & 0x3f,
            reg::LINE => self.write_line(value as u8, cx),
            reg::CONTROL => self.write_control(value as u16, cx),
            reg::LEVELS => s.levels = value as u8 & 0x3f,
            reg::MASK => s.mask = value as u16 & why::ALL,
            reg::CLEAR => s.raw &= !(value as u16),
            reg::DMA => s.dma = value as u8 & 7,
            _ => {}
        }
        self.tell(cx);
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let ask = Some(ask);
        if ask == self.s.sending {
            // Whether they came out or not, they have left the port.
            self.s.sending = None;
            self.s.going.clear();
            if self.s.to_send.is_full() {
                self.s.raw |= why::SENT;
            }
            self.go(cx);
        } else if ask == self.s.listening {
            self.s.listening = None;
            match answer {
                Answer::Letters(letters) => letters.as_slice().iter().for_each(|l| {
                    self.s.waiting.push(*l);
                }),
                Answer::Break if !self.s.looped() => self.receive(BREAK),
                // Nobody will ever say anything.
                Answer::Failed => return,
                _ => {}
            }
            self.take_in(cx);
        }
        self.tell(cx);
    }
}
