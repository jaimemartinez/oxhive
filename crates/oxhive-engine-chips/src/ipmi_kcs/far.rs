// From: hw/ipmi/ipmi_bmc_extern.c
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
//! A controller that is another program, at the other end of a cable: that of OpenIPMI (`lanserv`), by its "VM" protocol.
//!
//! **Not done**: it is not told of a program that goes away and comes back, and the machine cannot be interrupted without being refused (NMI) nor asked for the ordinary shutdown. The other end is told what can be done.
use super::bmc::{Does, MOST};
use oxhive_engine_base::*;

/// What ends a message, what ends an order, and what goes before a byte that would be one of the three.
const MESSAGE: u8 = 0xa0;
const ORDER: u8 = 0xa1;
const ESCAPE: u8 = 0xaa;
/// So is one that goes behind `ESCAPE` changed.
const CHANGED: u8 = 0x10;

mod order {
    pub const VERSION: u8 = 0xff;
    pub const QUIET: u8 = 0;
    pub const ATTENTION: u8 = 1;
    pub const ATTENTION_LINE: u8 = 2;
    pub const POWER_OFF: u8 = 3;
    pub const RESTART: u8 = 4;
    pub const LINE_ON: u8 = 5;
    pub const LINE_OFF: u8 = 6;
    pub const CAN: u8 = 8;
}
/// What this machine can do: turn off, start again, interrupt and call.
const CAN: u8 = 1 | 2 | 4 | 0x10;

const TIMEOUT: u8 = 0xc3;
const TRUNCATED: u8 = 0xc6;
const LENGTH: u8 = 0xc7;
const BUSY: u8 = 0xc0;
const ABSENT: u8 = 0xd2;

/// How long an answer may take.
const PATIENCE: u64 = 4 * Ns::SECOND;
/// Of one message that comes: its number, the message and its sum.
const COMES: usize = MOST + 2;

state! {
    pub struct FarState: "ipmi-bmc-extern", version 1 {
        there: bool,
        next: Ask,
        sending: Option<Ask>,
        listening: Option<Ask>,
        going: u8,
        /// What is left to send; the first `going` are on their way.
        leaves: Vec<u8>,
        comes: Vec<u8>,
        escaped: bool,
        /// More came than fits, and it is thrown away.
        over: bool,
        /// Of the command that waits for its answer: its number, its function and what it is.
        waits: Option<[u8; 3]>,
        patience: Option<Ns>,
    }
}

pub fn new_state(next: Ask) -> FarState {
    FarState { there: true, next, sending: None, listening: None, going: 0, leaves: Vec::new(), comes: Vec::new(), escaped: false, over: false, waits: None, patience: None }
}

/// What has to be done in the machine, and the answers that came: the number of the command, and it.
#[derive(Default)]
pub struct Came {
    pub does: Vec<Does>,
    pub answers: Vec<(u8, Vec<u8>)>,
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |s: u8, b| s.wrapping_add(*b))
}

impl FarState {
    pub fn check(&self) -> Result<(), Refused> {
        let asks = [self.sending, self.listening];
        let good = usize::from(self.going) <= self.leaves.len().min(32)
            && self.sending.is_some() == (self.going > 0)
            && self.leaves.len() <= 4 * COMES
            && self.comes.len() <= COMES
            && asks.iter().flatten().all(|a| *a < self.next)
            && (asks[0].is_none() || asks[0] != asks[1]);
        if good { Ok(()) } else { Err(Refused::new("ipmi-bmc-extern: what it says does not agree with what it has")) }
    }
    pub fn next(&self) -> Ask {
        self.next
    }
    /// The first words, when the machine is turned on.
    pub fn greet(&mut self, cx: &mut Cx) {
        for (what, value) in [(order::VERSION, 1), (order::CAN, CAN)] {
            self.letter(what);
            self.letter(value);
            self.leaves.push(ORDER);
        }
        self.send(cx);
        self.listen(cx);
    }
    pub fn resume(&self, cx: &mut Cx) {
        if let Some(ask) = self.sending {
            cx.ask(ask, Request::Send(self.first()));
        }
        if let Some(ask) = self.listening {
            cx.ask(ask, Request::Listen { most: 32 });
        }
        cx.wake(super::bmc::TIMER, self.patience);
    }
    pub fn forget(&self, cx: &mut Cx) {
        [self.sending, self.listening].into_iter().flatten().for_each(|a| cx.forget(a));
    }

    fn first(&self) -> Letters {
        Letters::of(self.leaves.get(..self.going.into()).unwrap_or_default())
    }
    fn send(&mut self, cx: &mut Cx) {
        if self.sending.is_none() && !self.leaves.is_empty() && self.there {
            self.going = self.leaves.len().min(32) as u8;
            let ask = self.next.take();
            self.sending = Some(ask);
            cx.ask(ask, Request::Send(self.first()));
        }
    }
    fn listen(&mut self, cx: &mut Cx) {
        let ask = self.next.take();
        self.listening = Some(ask);
        cx.ask(ask, Request::Listen { most: 32 });
    }
    fn letter(&mut self, letter: u8) {
        if matches!(letter, MESSAGE | ORDER | ESCAPE) {
            self.leaves.extend([ESCAPE, letter | CHANGED]);
        } else {
            self.leaves.push(letter);
        }
    }
    fn wait(&mut self, until: Option<Ns>, cx: &mut Cx) {
        self.patience = until;
        cx.wake(super::bmc::TIMER, until);
    }

    /// Sends a command. If it cannot, that is the answer.
    pub fn command(&mut self, cmd: &[u8], cut: bool, number: u8, cx: &mut Cx) -> Option<Vec<u8>> {
        let at = |n: usize| cmd.get(n).copied().unwrap_or(0);
        let wrong = if cmd.len() < 2 {
            LENGTH
        } else if cut || cmd.len() > MOST {
            TRUNCATED
        } else if !self.there {
            ABSENT
        } else if !self.leaves.is_empty() {
            // The one before was given up while it was still going out.
            BUSY
        } else {
            self.letter(number);
            cmd.iter().for_each(|b| self.letter(*b));
            self.letter(number.wrapping_add(sum(cmd)).wrapping_neg());
            self.leaves.push(MESSAGE);
            self.waits = Some([number, at(0), at(1)]);
            let until = cx.now().after(PATIENCE);
            self.wait(Some(until), cx);
            self.send(cx);
            return None;
        };
        Some(vec![at(0) | 4, at(1), wrong])
    }
    /// The command that waits is answered with this.
    fn fails(&mut self, why: u8, out: &mut Came, cx: &mut Cx) {
        self.wait(None, cx);
        if let Some([number, function, what]) = self.waits.take() {
            out.answers.push((number, vec![function | 4, what, why]));
        }
    }
    pub fn due(&mut self, cx: &mut Cx) -> Came {
        let mut out = Came::default();
        self.fails(TIMEOUT, &mut out, cx);
        out
    }

    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) -> Came {
        let mut out = Came::default();
        if self.sending == Some(ask) {
            self.leaves.drain(..usize::from(self.going).min(self.leaves.len()));
            (self.sending, self.going) = (None, 0);
            if *answer == Answer::Failed {
                self.gone(&mut out, cx);
            }
            self.send(cx);
        } else if self.listening == Some(ask) {
            self.listening = None;
            match answer {
                Answer::Failed => {
                    self.gone(&mut out, cx);
                    return out;
                }
                Answer::Letters(letters) => letters.as_slice().iter().for_each(|l| self.takes(*l, &mut out, cx)),
                _ => {}
            }
            self.listen(cx);
        }
        out
    }
    /// Nobody is there any more: the guest does not wait for whoever called it.
    fn gone(&mut self, out: &mut Came, cx: &mut Cx) {
        if std::mem::take(&mut self.there) {
            if self.sending.is_none() {
                self.leaves.clear();
            }
            out.does.push(Does::Attention { on: false, line: false });
            self.fails(ABSENT, out, cx);
        }
    }

    fn takes(&mut self, letter: u8, out: &mut Came, cx: &mut Cx) {
        match letter {
            ESCAPE => self.escaped = true,
            MESSAGE | ORDER => {
                let (mut all, over, escaped) = (std::mem::take(&mut self.comes), std::mem::take(&mut self.over), std::mem::take(&mut self.escaped));
                if escaped {
                    return;
                }
                if letter == ORDER {
                    if let (Some(what), false) = (all.first(), over) {
                        self.order(*what, out, cx);
                    }
                    return;
                }
                // Its number, two bytes of head, how it went and the sum.
                if all.len() < 5 {
                    return;
                }
                if over {
                    all.truncate(4);
                    all[3] = TRUNCATED;
                } else if sum(&all) != 0 {
                    return;
                } else {
                    all.pop();
                }
                let number = all.remove(0);
                if self.waits.is_some_and(|w| w[0] == number) {
                    self.waits = None;
                    self.wait(None, cx);
                }
                out.answers.push((number, all));
            }
            _ => {
                let letter = if std::mem::take(&mut self.escaped) { letter & !CHANGED } else { letter };
                if self.comes.len() < COMES {
                    self.comes.push(letter);
                } else {
                    self.over = true;
                }
            }
        }
    }
    fn order(&mut self, what: u8, out: &mut Came, cx: &mut Cx) {
        match what {
            order::QUIET => out.does.push(Does::Attention { on: false, line: false }),
            order::ATTENTION => out.does.push(Does::Attention { on: true, line: false }),
            order::ATTENTION_LINE => out.does.push(Does::Attention { on: true, line: true }),
            order::LINE_ON => out.does.push(Does::Interrupts(true)),
            order::LINE_OFF => out.does.push(Does::Interrupts(false)),
            order::POWER_OFF => cx.tell(Tell::PowerOff),
            order::RESTART => cx.tell(Tell::Restart),
            _ => {}
        }
    }
}
