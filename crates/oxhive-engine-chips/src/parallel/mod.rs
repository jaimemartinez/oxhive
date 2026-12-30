// From: hw/char/parallel.c
// Public: IBM Personal Computer Technical Reference, printer adapter
//
// Copyright (c) 2003-2005 Fabrice Bellard
// Copyright (c) 2007 Marko Kohtala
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
//! The parallel port, with a printer that is always ready. Each byte that the guest strobes goes to the other end of the cable.
//!
//! While the other end has not taken a byte, the printer says that it is busy, and nobody waits for it. A real port of the node, that the original can pass to the guest, is not here.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Parallel>();

state! {
    /// What a guest can notice of it.
    pub struct ParallelState: "isa-parallel", version 1 {
        data: u8,
        status: u8,
        control: u8,
        interrupts: bool,
        next: Ask,
        /// The byte that is on its way.
        sending: Option<Ask>,
        going: u8,
    }
}

mod status {
    /// 0 while it is busy.
    pub const FREE: u8 = 0x80;
    /// 0 while it says that it took a byte.
    pub const NOT_TAKEN: u8 = 0x40;
    pub const CHOSEN: u8 = 0x10;
    pub const NO_ERROR: u8 = 8;
    pub const LATE: u8 = 1;
    pub const READY: u8 = FREE | NOT_TAKEN | CHOSEN | NO_ERROR;
}
mod control {
    pub const STROBE: u8 = 1;
    pub const RUNS: u8 = 4;
    pub const CHOOSES: u8 = 8;
    pub const INTERRUPTS: u8 = 0x10;
    /// The bytes come from outside.
    pub const READS: u8 = 0x20;
    /// They are not there, and are read as ones.
    pub const NONE: u8 = 0xc0;
}

const IRQ: u16 = 0;

pub struct Parallel(ParallelState);

fn new_state(next: Ask) -> ParallelState {
    ParallelState {
        data: 0xff,
        status: status::READY | status::LATE,
        control: control::NONE | control::CHOOSES | control::RUNS,
        interrupts: false,
        next,
        sending: None,
        going: 0,
    }
}

impl Device for Parallel {
    const NAME: &'static str = "isa-parallel";
    type Setup = ();
    type State = ParallelState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Parallel(new_state(Ask(1))))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("parallel", 8).works(Size::One, Size::One)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: IRQ, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut ParallelState {
        &mut self.0
    }
    fn check(&self, s: &ParallelState) -> Result<(), Refused> {
        let good = s.control & control::NONE == control::NONE && s.sending.is_none_or(|a| a < s.next);
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.set(IRQ, self.0.interrupts);
        if let Some(ask) = self.0.sending {
            cx.ask(ask, Request::Send(Letters::of(&[self.0.going])));
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        if let Some(ask) = self.0.sending {
            cx.forget(ask);
        }
        self.0 = new_state(self.0.next);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let s = &mut self.0;
        match place.at {
            // Nobody sends anything from the other end.
            0 if s.control & control::READS != 0 => 0xff,
            0 => s.data.into(),
            1 => {
                let value = s.status;
                s.interrupts = false;
                // First it says that it took the byte, and then that it is free.
                if s.status & status::FREE == 0 && s.control & control::STROBE == 0 && s.sending.is_none() {
                    if s.status & status::NOT_TAKEN != 0 {
                        s.status &= !status::NOT_TAKEN;
                    } else {
                        s.status |= status::NOT_TAKEN | status::FREE;
                    }
                }
                cx.set(IRQ, false);
                value.into()
            }
            2 => s.control.into(),
            _ => 0xff,
        }
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let s = &mut self.0;
        match place.at {
            0 => s.data = value as u8,
            2 => {
                let value = value as u8 | control::NONE;
                let strobed = s.control & control::STROBE != 0;
                if value & control::RUNS == 0 {
                    s.status = status::READY;
                } else if value & control::CHOOSES != 0 {
                    if value & control::STROBE == 0 {
                        s.interrupts |= s.control & control::INTERRUPTS != 0;
                    } else {
                        s.status &= !status::FREE;
                        // A guest that does not wait for a busy printer loses the byte.
                        if !strobed && s.sending.is_none() {
                            let ask = s.next.take();
                            (s.sending, s.going) = (Some(ask), s.data);
                            cx.ask(ask, Request::Send(Letters::of(&[s.data])));
                        }
                    }
                }
                s.control = value;
                cx.set(IRQ, s.interrupts);
            }
            _ => {}
        }
    }

    fn answered(&mut self, ask: Ask, _answer: &Answer, _cx: &mut Cx) {
        if self.0.sending == Some(ask) {
            self.0.sending = None;
        }
    }
}
