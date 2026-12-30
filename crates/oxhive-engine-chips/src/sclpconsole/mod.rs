// Spec: docs/engine-specs/s390x-machine.md
//! The two consoles of s390x: `sclpconsole`, a terminal, and `sclplmconsole` (its folder has only its name), that goes by lines. They are the cable: what is typed is sent to the service processor (`sclp`),
//! that makes events of it, and what it takes of the guest comes here.
//!
//! The original makes the processor wait until its letters are out. Here the service call takes longer: the service processor says that it ended when the console has let go of them.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Console<false>>();

/// What it and the service processor tell each other: `at` is one of these with how many letters below, and `data` the letters, the first one in the lowest byte.
pub mod says {
    /// To the console: letters of the guest.
    pub const PRINT: u8 = 1;
    /// To the console: so many letters (in `data`) were read, and there is room again.
    pub const TAKEN: u8 = 2;
    /// To the service processor: it is there, and has nothing.
    pub const HERE: u8 = 3;
    /// Letters that were typed.
    pub const TYPED: u8 = 4;
    /// All that there was to print is out.
    pub const OUT: u8 = 5;
}
pub const fn at(what: u8, many: usize) -> u64 {
    (what as u64) << 8 | many as u64
}
/// So many letters fit in one message.
pub const EACH: usize = 8;
/// In messages, in their order.
pub fn letters(what: u8, all: &[u8]) -> impl Iterator<Item = (u64, u64)> {
    all.chunks(EACH).map(move |some| (at(what, some.len()), some.iter().rev().fold(0, |n, l| n << 8 | u64::from(*l))))
}
pub fn of_message(at: u64, data: u64) -> ([u8; EACH], usize) {
    (data.to_le_bytes(), usize::from(at as u8).min(EACH))
}

/// How many letters wait until the guest reads them: those of a terminal, and those of a line.
pub const ROOM: u16 = 4080;
pub const LINE: u16 = 4066;
/// The most that wait to be printed. One service call has fewer, and the next one waits for the end of the first.
const MOST: usize = 8192;

state! {
    pub struct ConsoleState: "sclp-console", version 1 {
        next: Ask,
        listens: Option<Ask>,
        /// The first `going` of those that wait are on their way out.
        sending: Option<Ask>,
        going: u16,
        prints: Vec<u8>,
        /// How many letters more the guest may be sent.
        room: u16,
        /// By lines: one is ended, and what came after it waits until it is read.
        ended: bool,
        after: Vec<u8>,
    }
}
fn fresh(next: Ask, room: u16) -> ConsoleState {
    ConsoleState { next, listens: None, sending: None, going: 0, prints: Vec::new(), room, ended: false, after: Vec::new() }
}

pub struct Console<const LINES: bool> {
    echo: bool,
    s: ConsoleState,
}

impl<const LINES: bool> Console<LINES> {
    const ROOM: u16 = if LINES { LINE } else { ROOM };

    fn send(&mut self, cx: &mut Cx) {
        if self.s.sending.is_none() && !self.s.prints.is_empty() {
            self.s.going = self.s.prints.len().min(32) as u16;
            let ask = self.s.next.take();
            self.s.sending = Some(ask);
            cx.ask(ask, self.what_goes());
        }
    }
    fn what_goes(&self) -> Request {
        Request::Send(Letters::of(&self.s.prints[..usize::from(self.s.going)]))
    }
    fn how_many(&self) -> Request {
        // By lines all of them are taken, and those that do not fit are lost.
        Request::Listen { most: if LINES { 32 } else { self.s.room.min(32) } }
    }
    fn listen(&mut self, cx: &mut Cx) {
        let may = if LINES { !self.s.ended } else { self.s.room > 0 };
        if self.s.listens.is_none() && may {
            let ask = self.s.next.take();
            self.s.listens = Some(ask);
            cx.ask(ask, self.how_many());
        }
    }
    fn typed(&mut self, all: &[u8], cx: &mut Cx) {
        let mut some = all;
        if LINES {
            let end = all.iter().position(|l| matches!(l, b'\n' | b'\r'));
            some = &all[..end.map_or(all.len(), |n| n + 1)];
            self.s.ended = end.is_some();
            self.s.after = all[some.len()..].to_vec();
            if self.echo && self.s.prints.len() + some.len() <= MOST {
                self.s.prints.extend(some);
                self.send(cx);
            }
            // The end of a line always fits: it has a place of its own.
            let fits = usize::from(self.s.room);
            if some.len() > fits {
                let last = &some[some.len() - 1..];
                let kept = [&some[..fits], if self.s.ended { last } else { &[] }].concat();
                self.s.room = 0;
                return self.tell(&kept, cx);
            }
        }
        self.s.room = self.s.room.saturating_sub(some.len() as u16);
        self.tell(some, cx);
    }
    fn tell(&self, all: &[u8], cx: &mut Cx) {
        for (at, data) in letters(says::TYPED, all) {
            cx.send(0, at, data);
        }
    }
}

impl<const LINES: bool> Device for Console<LINES> {
    const NAME: &'static str = if LINES { "sclplmconsole" } else { "sclpconsole" };
    type Setup = bool;
    type State = ConsoleState;

    const OPTIONS: &'static [Opt] = if LINES { &[Opt { name: "echo", kind: "yes", about: "what is typed is printed too" }] } else { &[] };
    fn setup(options: &Options) -> Result<bool, Refused> {
        Ok(options.yes("echo")?.unwrap_or(true))
    }
    fn new(echo: bool) -> Result<Self, Refused> {
        Ok(Console { echo, s: fresh(Ask(0), Self::ROOM) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "sclp-in", first: 0, count: 1 }], lines_out: vec![Lines { name: "sclp-out", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut ConsoleState {
        &mut self.s
    }
    fn check(&self, s: &ConsoleState) -> Result<(), Refused> {
        let good = usize::from(s.going) <= s.prints.len().min(32) && s.sending.is_some() == (s.going != 0) && s.prints.len() <= MOST && s.room <= Self::ROOM && s.after.len() <= 32;
        if good && (LINES || !s.ended && s.after.is_empty()) { Ok(()) } else { Err(Refused::new("the letters of this console cannot be so many")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.sending {
            cx.ask(ask, self.what_goes());
        }
        if let Some(ask) = self.s.listens {
            cx.ask(ask, self.how_many());
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.sending, self.s.listens].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = fresh(self.s.next, Self::ROOM);
        cx.send(0, at(says::HERE, 0), LINES.into());
        self.listen(cx);
    }
    // It has no registers.
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn message(&mut self, _line: u16, at: u64, data: u64, cx: &mut Cx) {
        match (at >> 8) as u8 {
            says::PRINT => {
                let (some, n) = of_message(at, data);
                if self.s.prints.len() + n <= MOST {
                    self.s.prints.extend(&some[..n]);
                }
                self.send(cx);
            }
            says::TAKEN => {
                if LINES {
                    // One line at a time.
                    (self.s.room, self.s.ended) = (Self::ROOM, false);
                    let after = std::mem::take(&mut self.s.after);
                    if !after.is_empty() {
                        self.typed(&after, cx);
                    }
                } else {
                    self.s.room = (u64::from(self.s.room) + data.min(Self::ROOM.into())).min(Self::ROOM.into()) as u16;
                }
                self.listen(cx);
            }
            _ => {}
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.sending == Some(ask) {
            self.s.prints.drain(..usize::from(std::mem::take(&mut self.s.going)));
            self.s.sending = None;
            self.send(cx);
            if self.s.prints.is_empty() {
                cx.send(0, at(says::OUT, 0), 0);
            }
        } else if self.s.listens == Some(ask) {
            self.s.listens = None;
            match answer {
                Answer::Letters(l) => self.typed(l.as_slice(), cx),
                // There is nobody, nor will there be.
                Answer::Failed => return,
                _ => {}
            }
            self.listen(cx);
        }
    }
}
