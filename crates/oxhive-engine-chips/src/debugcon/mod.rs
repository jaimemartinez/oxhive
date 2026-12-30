// From: hw/char/debugcon.c
//
// Release 10.0.16 of QEMU.
//
// QEMU Bochs-style debug console ("port E9") emulation
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2008 Citrix Systems, Inc.
// Copyright (c) Intel Corporation; author: H. Peter Anvin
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
//! The port where a firmware tells what it does: each byte that is written there comes out, and a read says that somebody listens. SeaBIOS and OVMF use the port 0x402, and Bochs the 0xE9.
//!
//! The original makes the processor wait until the letter is out. Here it does not wait: if whoever reads is so slow that there are 256 waiting, those that come then are lost.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Debugcon>();

state! {
    pub struct DebugconState: "isa-debugcon", version 1 {
        next: Ask,
        /// The first `going` of those that wait are on their way out.
        sending: Option<Ask>,
        going: u16,
        waiting: Fifo<256>,
    }
}

/// As many as go at once.
const AT_ONCE: usize = 16;

pub struct Debugcon {
    /// What is read there.
    readback: u8,
    s: DebugconState,
}

impl Debugcon {
    fn send(&mut self, cx: &mut Cx) {
        if self.s.sending.is_none() && !self.s.waiting.is_empty() {
            self.s.going = self.s.waiting.len().min(AT_ONCE) as u16;
            self.s.sending = Some(self.s.next.take());
            self.resume(cx);
        }
    }
}

impl Device for Debugcon {
    const NAME: &'static str = "isa-debugcon";
    type Setup = u8;
    type State = DebugconState;

    fn setup(options: &Options) -> Result<u8, Refused> {
        Ok(options.fitting("readback")?.unwrap_or(0xe9))
    }
    fn new(readback: u8) -> Result<Self, Refused> {
        Ok(Debugcon { readback, s: DebugconState { next: Ask(0), sending: None, going: 0, waiting: Fifo::new() } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("isa-debugcon", 1).accepts(Size::One, Size::One).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut DebugconState {
        &mut self.s
    }
    fn check(&self, s: &DebugconState) -> Result<(), Refused> {
        if usize::from(s.going) > s.waiting.len().min(AT_ONCE) || s.sending.is_some() != (s.going != 0) {
            return Err(Refused::new("isa-debugcon: more letters are on their way than there are"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.sending {
            cx.ask(ask, Request::Send(Letters::of(&self.s.waiting.as_slice()[..usize::from(self.s.going)])));
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        if let Some(ask) = self.s.sending.take() {
            cx.forget(ask);
        }
        (self.s.going, self.s.waiting) = (0, Fifo::new());
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.readback.into()
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.s.waiting.push(value as u8);
        self.send(cx);
    }
    fn answered(&mut self, ask: Ask, _answer: &Answer, cx: &mut Cx) {
        if self.s.sending == Some(ask) {
            for _ in 0..std::mem::take(&mut self.s.going) {
                self.s.waiting.pop();
            }
            self.s.sending = None;
            self.send(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Debugcon>(&0xe9);
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Debugcon>(&0xe9, &[include_str!("states/1.hex")]);
    }

    #[derive(Clone, Default)]
    struct End(Arc<Mutex<(Vec<u8>, Option<Token>)>>);
    impl Outside for End {
        fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
            let mut e = self.0.lock().unwrap();
            let Request::Send(letters) = what else { return Some(Answer::Failed) };
            e.0.extend(letters.as_slice());
            // The first ones have to wait.
            if e.0.len() > 1 {
                return Some(Answer::Done);
            }
            e.1 = Some(token);
            None
        }
        fn forget(&mut self, _: Token) {}
    }

    #[test]
    fn what_is_written_comes_out_in_its_order() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("debug", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::PORTS, 0x402)));
        machine.reset_all(Reset::On);
        let end = End::default();
        let mut back = None;
        let its = end.clone();
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(its)
        });
        let mut door = machine.door();
        let mut byte = [0];
        door.read(Space::PORTS, 0x402, &mut byte);
        assert_eq!(byte, [0xe9]);
        let all: Vec<u8> = (0..=255).collect();
        for b in &all {
            door.write(Space::PORTS, 0x402, &[*b]);
        }
        // There is no more room.
        door.write(Space::PORTS, 0x402, &[7]);
        assert_eq!(end.0.lock().unwrap().0, [0]);
        let token = end.0.lock().unwrap().1.take().unwrap();
        back.unwrap().answer(token, Answer::Done);
        assert_eq!(end.0.lock().unwrap().0, all);
    }
}
