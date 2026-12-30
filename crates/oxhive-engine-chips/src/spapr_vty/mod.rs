// Spec: docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference, "Virtual Terminal (Vterm)"
//! The terminal of a `pseries` machine. The guest speaks to it with calls to the hypervisor, that come here by registers that no guest sees.
//!
//! The original makes the processor wait while whoever reads does not take what was sent. Here up to 256 letters wait, and [`ROOM`] says how many more fit, so that the call can answer that it is busy.
//!
//! **A request whose end nobody knows is done again**, as in the serial port of a PC.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprVty>();

state! {
    pub struct SpaprVtyState: "spapr_vty", version 1 {
        /// What came and the guest has not taken.
        arrived: Fifo<16>,
        to_send: Fifo<256>,
        /// The first so many of those are on their way.
        going: u16,
        next: Ask,
        sending: Option<Ask>,
        listening: Option<Ask>,
    }
}

/// Four bytes: how many have come. Written, the guest has taken so many.
pub const COUNT: u64 = 0;
/// Four bytes: how many can be sent.
pub const ROOM: u64 = 4;
/// Sixteen bytes: what has come, and zeros after it. Written, in pieces of any size and from its beginning, they are sent.
pub const LETTERS: u64 = 16;

/// As many as go at once.
const AT_ONCE: usize = 16;

pub struct SpaprVty(SpaprVtyState);

impl SpaprVty {
    fn send(&mut self, cx: &mut Cx) {
        let s = &mut self.0;
        if s.sending.is_none() && !s.to_send.is_empty() {
            s.going = s.to_send.len().min(AT_ONCE) as u16;
            s.sending = Some(s.next.take());
            self.ask_to_send(cx);
        }
    }
    fn ask_to_send(&self, cx: &mut Cx) {
        if let Some(ask) = self.0.sending {
            cx.ask(ask, Request::Send(Letters::of(&self.0.to_send.as_slice()[..usize::from(self.0.going)])));
        }
    }
    fn listen(&mut self, cx: &mut Cx) {
        let s = &mut self.0;
        if s.listening.is_none() && !s.arrived.is_full() {
            let ask = s.next.take();
            s.listening = Some(ask);
            cx.ask(ask, Request::Listen { most: s.arrived.room() as u16 });
        }
    }
}

impl Device for SpaprVty {
    const NAME: &'static str = "spapr-vty";
    type Setup = ();
    type State = SpaprVtyState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(SpaprVty(SpaprVtyState { arrived: Fifo::new(), to_send: Fifo::new(), going: 0, next: Ask(1), sending: None, listening: None }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("spapr-vty", 32).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut SpaprVtyState {
        &mut self.0
    }
    fn check(&self, s: &SpaprVtyState) -> Result<(), Refused> {
        let asks = [s.sending, s.listening];
        let good = usize::from(s.going) <= s.to_send.len().min(AT_ONCE)
            && s.sending.is_some() == (s.going != 0)
            && !(s.listening.is_some() && s.arrived.is_full())
            && asks.iter().flatten().all(|a| *a < s.next)
            && (asks[0].is_none() || asks[0] != asks[1]);
        if good { Ok(()) } else { Err(Refused::new("the letters of the terminal do not agree with what it asked for")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.ask_to_send(cx);
        if let Some(ask) = self.0.listening {
            cx.ask(ask, Request::Listen { most: self.0.arrived.room() as u16 });
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let s = &mut self.0;
        for ask in [s.sending.take(), s.listening.take()].into_iter().flatten() {
            cx.forget(ask);
        }
        (s.arrived, s.to_send, s.going) = (Fifo::new(), Fifo::new(), 0);
        self.listen(cx);
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        match (place.at, size) {
            (COUNT, Size::Four) => self.0.arrived.len() as u64,
            (ROOM, Size::Four) => self.0.to_send.room() as u64,
            (at @ LETTERS.., _) => {
                let from = (at - LETTERS) as usize;
                (from..from + size.bytes()).fold(0, |all, n| all << 8 | u64::from(self.0.arrived.as_slice().get(n).copied().unwrap_or(0)))
            }
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match (place.at, size) {
            (COUNT, Size::Four) => {
                for _ in 0..value.min(16) {
                    self.0.arrived.pop();
                }
                self.listen(cx);
            }
            (LETTERS.., _) => {
                (0..size.bytes()).rev().for_each(|n| {
                    self.0.to_send.push((value >> (8 * n)) as u8);
                });
                self.send(cx);
            }
            _ => {}
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let s = &mut self.0;
        if s.sending == Some(ask) {
            s.sending = None;
            for _ in 0..std::mem::take(&mut s.going) {
                s.to_send.pop();
            }
            self.send(cx);
        } else if s.listening == Some(ask) {
            s.listening = None;
            if *answer == Answer::Failed {
                // Nobody will ever say anything.
                return;
            }
            let was_empty = s.arrived.is_empty();
            if let Answer::Letters(letters) = answer {
                letters.as_slice().iter().for_each(|l| {
                    s.arrived.push(*l);
                });
            }
            if was_empty && !s.arrived.is_empty() {
                // An edge: it is only told of the first one.
                cx.set(0, true);
                cx.set(0, false);
            }
            self.listen(cx);
        }
    }
}
