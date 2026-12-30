// From: hw/pci-host/i440fx.c
// Public: Intel 82441FX PCI and Memory Controller datasheet, 290549-001, May 1996
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// QEMU i440FX PCI Bridge Emulation
//
// Copyright (c) 2006 Fabrice Bellard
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
//! The bridge between the processors, the memory and the bus of a `pc` machine: 82441FX.
use crate::host::{self, RAM, SMM, byte, show, touches};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Kind, Opt, Options, Place, Refused, Reset, Size, Space, Window, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<I440fx>>();

state! {
    pub struct I440fxState: "i440fx", version 1 {
        /// The port 0xcf8.
        chosen: u32,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// All the memory of the machine: an old firmware reads it here.
    pub memory: u64,
}

pub struct I440fx {
    setup: Setup,
    s: I440fxState,
}

const SIZE: usize = 0x57;
const PAM: usize = 0x59;
const SMRAM: usize = 0x72;

const OPEN: u8 = 0x40;
const LOCKED: u8 = 0x10;
const ON: u8 = 0x08;
const SMRAM_AT: u64 = 0xa0000;
const SMRAM_LEN: u64 = 0x20000;

const W_PAM: u16 = 0;
const W_BUS: u16 = W_PAM + host::PAMS;
const W_SMM: u16 = W_BUS + 1;
const W_SMM_LOW: u16 = W_BUS + 2;
const W_BLANK: u16 = W_BUS + 3;
const W_BLANK_PAM: u16 = W_BUS + 4;

impl I440fx {
    fn show(&self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        host::blank(W_BLANK_PAM, true, 0xc0000, 0x40000, cx);
        host::pam(W_PAM, PAM, bus, cx);
        cx.window(W_SMM, Some(Window { space: SMM, at: 0, len: u64::MAX, rank: host::MEMORY, shows: (Space::MEMORY, 0), read_only: false, written: None }));
        let smram = byte(cx, SMRAM);
        // What is only for SMM is not for a device that works by itself either.
        cx.close(0, (smram & OPEN == 0).then_some((SMRAM_AT, SMRAM_LEN)));
        host::blank(W_BLANK, smram & OPEN == 0, SMRAM_AT, SMRAM_LEN, cx);
        show(W_BUS, smram & OPEN == 0, Space::MEMORY, SMRAM_AT, SMRAM_LEN, (bus.memory(), SMRAM_AT), cx);
        show(W_SMM_LOW, smram & ON != 0, SMM, SMRAM_AT, SMRAM_LEN, (RAM, SMRAM_AT), cx);
    }
}

impl Function for I440fx {
    const NAME: &'static str = "i440fx";
    type Setup = Setup;
    type State = I440fxState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "memory", kind: "number", about: "all the memory of the machine, in bytes" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { memory: options.number("memory")?.unwrap_or(128 << 20) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(I440fx { setup, s: I440fxState { chosen: 0 } })
    }
    fn about(&self, _: &Seat) -> About {
        // In pieces of 8 MiB, up to 255 of them.
        let size = (self.setup.memory >> 23).min(255) as u8;
        About { vendor: 0x8086, device: 0x1237, revision: 2, class: 0x06_00_00, areas: host::areas(), begin: vec![(SIZE as u16, vec![size]), (SMRAM as u16, vec![0x02])], ..About::default() }
    }
    fn state(&mut self) -> &mut I440fxState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        host::places(cx.seat().bus, cx);
        self.show(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = I440fxState { chosen: 0 };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        host::read(self.s.chosen, cx.seat().bus, place, cx)
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        host::write(&mut self.s.chosen, cx.seat().bus, place, size, value, cx);
    }
    fn mask(&self, at: usize, mask: u8, config: &[u8]) -> u8 {
        // Once it is locked it stays as it is until a reset, as the datasheet of the chip says.
        if at == SMRAM && config[SMRAM] & LOCKED != 0 { 0 } else { mask }
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        let smram = byte(cx, SMRAM);
        if smram & LOCKED != 0 {
            cx.set_config(SMRAM, &[smram & !OPEN]);
        }
        if touches(at, len, PAM, 7) || touches(at, len, SMRAM, 1) {
            self.show(cx);
        }
    }
}
