// From: hw/ipmi/ipmi.c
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
//! The controller that looks after a machine, whichever it is, for those that speak with the guest.
use super::far::{self, Came, FarState};
use super::sim::{self, Sim, SimState};
use oxhive_engine_base::*;

/// The longest message.
pub const MOST: usize = 300;
/// The only timer: the end of the watchdog of one, or the patience with the other.
pub const TIMER: u16 = 0;

/// What the controller does to whoever speaks with the guest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Does {
    /// It has something to say, or not any more; and it is said with the line.
    Attention { on: bool, line: bool },
    /// Whether it may use the line.
    Interrupts(bool),
    /// It begins again.
    Cold,
}

/// Whoever speaks with the guest.
pub trait Face {
    fn does(&mut self, what: Does);
    /// What it answers to the command with that number.
    fn answer(&mut self, number: u8, answer: &[u8]);
}

#[derive(Clone, Debug)]
pub enum Setup {
    Sim(Box<sim::Setup>),
    Far,
}

/// The option `bmc` says which one, and those of `sim` are how it is.
pub fn setup(options: &Options) -> Result<Setup, Refused> {
    match options.text("bmc") {
        None | Some("sim") => Ok(Setup::Sim(Box::new(sim::Setup::read(options)?))),
        Some("extern") => Ok(Setup::Far),
        Some(other) => Err(Refused::new(format!("bmc={other}: it is sim or extern"))),
    }
}
/// With what each of the two has.
pub const OPTIONS: &[Opt] = &{
    let mut all = [Opt { name: "bmc", kind: "text", about: "the controller: sim, made up here, or extern, another program at the other end of a cable" }; sim::OPTIONS.len() + 1];
    let mut n = 0;
    while n < sim::OPTIONS.len() {
        all[n + 1] = sim::OPTIONS[n];
        n += 1;
    }
    all
};

state! {
    pub struct BmcState: "ipmi-bmc", version 1 {
        sim: Option<SimState>,
        far: Option<FarState>,
    }
}

pub struct Bmc {
    setup: Setup,
}

impl Bmc {
    pub fn new(setup: Setup) -> Result<Bmc, Refused> {
        if let Setup::Sim(s) = &setup {
            s.look()?;
        }
        Ok(Bmc { setup })
    }
    pub fn new_state(&self, next: Ask) -> BmcState {
        match &self.setup {
            Setup::Sim(s) => BmcState { sim: Some(sim::new_state(s)), far: None },
            Setup::Far => BmcState { sim: None, far: Some(far::new_state(next)) },
        }
    }
    pub fn check(&self, s: &BmcState) -> Result<(), Refused> {
        match (&self.setup, &s.sim, &s.far) {
            (Setup::Sim(setup), Some(s), None) if s.has_parts(setup) => s.check(),
            (Setup::Far, None, Some(f)) => f.check(),
            _ => Err(Refused::new("the state is of another controller of IPMI")),
        }
    }
    pub fn resume(&self, s: &BmcState, cx: &mut Cx) {
        if let Some(sim) = &s.sim {
            cx.wake(TIMER, sim.ends());
        }
        if let Some(far) = &s.far {
            far.resume(cx);
        }
    }
    /// The machine has been turned on.
    pub fn begin(&self, s: &mut BmcState, cx: &mut Cx) {
        let next = s.far.as_ref().map_or(Ask(0), |f| {
            f.forget(cx);
            f.next()
        });
        *s = self.new_state(next);
        cx.wake(TIMER, None);
        if let Some(far) = &mut s.far {
            far.greet(cx);
        }
    }

    pub fn command(&self, s: &mut BmcState, cmd: &[u8], cut: bool, number: u8, face: &mut impl Face, cx: &mut Cx) {
        let answer = match (&self.setup, s) {
            (Setup::Sim(setup), BmcState { sim: Some(s), .. }) => {
                let mut sim = Sim { setup, s: &mut *s, cx: &mut *cx, does: Vec::new() };
                let answer = sim.command(cmd, cut);
                sim.does.into_iter().for_each(|d| face.does(d));
                cx.wake(TIMER, s.ends());
                Some(answer)
            }
            (_, BmcState { far: Some(far), .. }) => far.command(cmd, cut, number, cx),
            _ => None,
        };
        if let Some(answer) = answer {
            face.answer(number, &answer);
        }
    }
    pub fn due(&self, s: &mut BmcState, face: &mut impl Face, cx: &mut Cx) {
        match (&self.setup, s) {
            (Setup::Sim(setup), BmcState { sim: Some(s), .. }) => {
                let mut sim = Sim { setup, s: &mut *s, cx: &mut *cx, does: Vec::new() };
                sim.due();
                sim.does.into_iter().for_each(|d| face.does(d));
                cx.wake(TIMER, s.ends());
            }
            (_, BmcState { far: Some(far), .. }) => said(far.due(cx), face),
            _ => {}
        }
    }
    pub fn answered(&self, s: &mut BmcState, ask: Ask, answer: &Answer, face: &mut impl Face, cx: &mut Cx) {
        if let Some(far) = &mut s.far {
            said(far.answered(ask, answer, cx), face);
        }
    }
}
fn said(came: Came, face: &mut impl Face) {
    came.does.into_iter().for_each(|d| face.does(d));
    came.answers.iter().for_each(|(number, a)| face.answer(*number, a));
}
