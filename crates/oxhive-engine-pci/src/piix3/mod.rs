// From: hw/isa/piix.c
// Public: Intel 82371FB (PIIX) and 82371SB (PIIX3) datasheet, 290550-002, April 1997
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PIIX PCI ISA Bridge Emulation
//
// Copyright (c) 2006 Fabrice Bellard
// Copyright (c) 2018 Hervé Poussineau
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
//! The bridge of a `pc` machine to the slow chips: PIIX3. To which interrupt each pin of the bus goes, and the port that restarts the machine.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is in the bus: device times 4 plus pin |
//! | `isa` | The interrupts of the slow chips, 0 to 15. Several can share one |
//! | `gsi`, that leave | The 16 interrupts, for both controllers |
use crate::host::{byte, raised};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Area, Kind, Lines, Options, Place, Refused, Reset, Size, Tell, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Piix3>>();

state! {
    pub struct Piix3State: "piix3", version 1 {
        /// The level of each pin of the 32 devices, 4 for each, and of those of the slow chips.
        pins: [u32; 4],
        isa: u16,
        /// The port 0xcf9.
        restart: u8,
    }
}
const NEW: Piix3State = Piix3State { pins: [0; 4], isa: 0, restart: 0 };

pub struct Piix3 {
    s: Piix3State,
}

/// Where each PIRQ goes. From 16 on, nowhere.
const ROUTES: usize = 0x60;
const ISA: u16 = 128;

impl Piix3 {
    fn lines(&self, cx: &mut Cx) {
        let mut high = u32::from(self.s.isa);
        for (device, pin) in raised(&self.s.pins) {
            // The pins go around by device: pin A of device 1 is PIRQ A, that of device 2, B.
            let to = byte(cx, ROUTES + (device + 3 + pin) % 4);
            if to < 16 {
                high |= 1 << to;
            }
        }
        for n in 0..16 {
            cx.set(n, high >> n & 1 != 0);
        }
    }
}

impl Function for Piix3 {
    const NAME: &'static str = "piix3";
    type Setup = ();
    type State = Piix3State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Piix3 { s: NEW })
    }
    fn about(&self, _: &Seat) -> About {
        let begin = [
            // It is always master of the bus, with its memory and its ports.
            (0x04, vec![0x07, 0x00, 0x00, 0x02]),
            (0x4c, vec![0x4d, 0, 0x03]),
            (0x60, vec![0x80; 4]),
            (0x69, vec![0x02]),
            (0x70, vec![0x80]),
            (0x76, vec![0x0c, 0x0c, 0x02]),
            (0xa0, vec![0x08]),
            (0xa8, vec![0x0f]),
        ];
        About {
            vendor: 0x8086,
            device: 0x7000,
            class: 0x06_01_00,
            areas: vec![Area::new("piix-reset-control", 1).works(Size::One, Size::One)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }, Lines { name: "isa", first: ISA, count: 16 }],
            lines_out: vec![Lines { name: "gsi", first: 0, count: 16 }],
            begin: begin.into(),
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Piix3State {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.rank(0, 1);
        cx.place(0, Some((cx.seat().bus.ports(), 0xcf9)));
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = NEW;
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.s.restart.into()
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        if value & 4 != 0 {
            cx.tell(Tell::Restart);
        } else {
            self.s.restart = value as u8 & 2;
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line < ISA {
            let bit = 1 << (line % 32);
            let word = &mut self.s.pins[usize::from(line / 32)];
            *word = if high { *word | bit } else { *word & !bit };
        } else {
            let bit = 1 << (line - ISA);
            self.s.isa = if high { self.s.isa | bit } else { self.s.isa & !bit };
        }
        self.lines(cx);
    }
    fn configured(&mut self, _: usize, _: usize, cx: &mut Cx) {
        self.lines(cx);
    }
}
