// From: hw/ppc/ppc4xx_devs.c
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual", "Memory Access Layer"
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC 4xx embedded processors shared devices emulation
//
// Copyright (c) 2007 Jocelyn Mayer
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
//! The memory access layer of the 4xx, that moves what the network cards of the chip have. As there are none, it moves nothing: it keeps what is said to it.
//!
//! Its registers are of device control: a board puts them in a space of their own, four bytes for each one, from [`FIRST`].
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc4xxMal>();

pub const FIRST: u64 = 0x180;
pub const REGISTERS: u64 = 0x80;
/// In each direction.
const MOST: usize = 32;

/// How many channels it has in each direction.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub sends: u8,
    pub receives: u8,
}

state! {
    pub struct Ppc4xxMalState: "ppc4xx-mal", version 1 {
        config: u32,
        /// Which errors interrupt.
        errors: u32,
        /// Which channels work, of those that send and of those that receive: as they are set, and as they are cleared.
        sends: [u32; 2],
        receives: [u32; 2],
        /// Where the lists of each channel are, and how long its buffers are.
        send_lists: [u32; 32],
        receive_lists: [u32; 32],
        lengths: [u32; 32],
    }
}

/// From the first one.
mod register {
    pub const CONFIG: usize = 0;
    pub const ERRORS: usize = 2;
    pub const SENDS: usize = 4;
    pub const SENDS_NOT: usize = 5;
    pub const RECEIVES: usize = 0x10;
    pub const RECEIVES_NOT: usize = 0x11;
    pub const SEND_LISTS: usize = 0x20;
    pub const RECEIVE_LISTS: usize = 0x40;
    pub const LENGTHS: usize = 0x60;
}
const RESET: u32 = 1 << 31;
const CONFIG: u32 = 0x0007_c000;

pub struct Ppc4xxMal {
    setup: Setup,
    s: Ppc4xxMalState,
}

impl Ppc4xxMal {
    /// The lists, and what clears the channels, stay as they are.
    fn fresh(&mut self) {
        let s = &mut self.s;
        (s.config, s.errors, s.sends[0], s.receives[0]) = (CONFIG, 0, 0, 0);
    }
    /// The register of a channel, if there is that channel.
    fn channel(&mut self, n: usize) -> Option<&mut u32> {
        let (sends, receives) = (usize::from(self.setup.sends), usize::from(self.setup.receives));
        let (all, from, count) = match n {
            register::SEND_LISTS..register::RECEIVE_LISTS => (&mut self.s.send_lists, register::SEND_LISTS, sends),
            register::RECEIVE_LISTS..register::LENGTHS => (&mut self.s.receive_lists, register::RECEIVE_LISTS, receives),
            register::LENGTHS.. => (&mut self.s.lengths, register::LENGTHS, receives),
            _ => return None,
        };
        all[..count].get_mut(n - from)
    }
}

impl Device for Ppc4xxMal {
    const NAME: &'static str = "ppc4xx-mal";
    type Setup = Setup;
    type State = Ppc4xxMalState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "txc-num", kind: "number", about: "how many channels send" }, Opt { name: "rxc-num", kind: "number", about: "how many channels receive" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let count = |name| options.number(name).map(|n| u8::try_from(n.unwrap_or(0)).unwrap_or(u8::MAX));
        Ok(Setup { sends: count("txc-num")?, receives: count("rxc-num")? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if usize::from(setup.sends) > MOST || usize::from(setup.receives) > MOST {
            return Err(Refused::new("invalid TXC/RXC number"));
        }
        let s = Ppc4xxMalState { config: CONFIG, errors: 0, sends: [0; 2], receives: [0; 2], send_lists: [0; MOST], receive_lists: [0; MOST], lengths: [0; MOST] };
        Ok(Ppc4xxMal { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("mal", REGISTERS * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 4 }],
        }
    }
    fn state(&mut self) -> &mut Ppc4xxMalState {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.fresh();
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let n = (place.at / 4) as usize;
        let s = &self.s;
        let value = match n {
            register::CONFIG => s.config,
            register::ERRORS => s.errors,
            register::SENDS => s.sends[0],
            register::SENDS_NOT => s.sends[1],
            register::RECEIVES => s.receives[0],
            register::RECEIVES_NOT => s.receives[1],
            // The errors and the ends, that never happen.
            _ => self.channel(n).map_or(0, |v| *v),
        };
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        let (n, value) = ((place.at / 4) as usize, value as u32);
        let s = &mut self.s;
        match n {
            register::CONFIG => {
                if value & RESET != 0 {
                    self.fresh();
                }
                self.s.config = value & 0x00ff_c087;
            }
            register::ERRORS => s.errors = value & 0x1f,
            register::SENDS => s.sends[0] = value & 0xf000_0000,
            register::SENDS_NOT => s.sends[1] = value & 0xf000_0000,
            register::RECEIVES => s.receives[0] = value & 0xc000_0000,
            register::RECEIVES_NOT => s.receives[1] = value & 0xc000_0000,
            _ => {
                if let Some(v) = self.channel(n) {
                    *v = if n >= register::LENGTHS { value & 0xff } else { value };
                }
            }
        }
    }
}
