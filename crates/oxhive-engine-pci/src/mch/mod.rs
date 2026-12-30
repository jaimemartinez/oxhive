// From: hw/pci-host/q35.c
// Public: Intel 3 Series Express Chipset Family datasheet, 316966-002, August 2007
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// QEMU MCH/ICH9 PCI Bridge Emulation
//
// Copyright (c) 2006 Fabrice Bellard
// Copyright (c) 2009, 2010, 2011
//               Isaku Yamahata
//               VA Linux Systems Japan K.K.
// Copyright (C) 2012 Jason Baron
//
// This is based on piix.c, but heavily modified.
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
//! The bridge between the processors, the memory and the first bus of a `q35` machine: 82P35 MCH. It says what is seen at each address.
use crate::host::{self, CLOSED, RAM, SMM, byte, show, touches};
use crate::regs::number;
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Kind, Opt, Options, Place, Refused, Reset, Size, Space, Window, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Mch>>();

state! {
    pub struct MchState: "mch", version 1 {
        /// The port 0xcf8.
        chosen: u32,
        /// Where the whole configuration is in memory, and how much of it. It is kept apart because a size that does not exist changes nothing.
        window: Option<(u64, u64)>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// How much of the memory is under 4 GiB, from address 0 on.
    pub below: u64,
    /// The size of the fourth kind of TSEG, in MiB.
    pub tseg: u16,
    /// The memory of 0x30000 can be closed.
    pub smbase: bool,
    /// There is a memory for SMM.
    pub smm: bool,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { below: 128 << 20, tseg: 16, smbase: true, smm: true }
    }
}

pub struct Mch {
    setup: Setup,
    s: MchState,
}

const TSEG_MIB: usize = 0x50;
const ECAM: usize = 0x60;
const PAM: usize = 0x90;
const SMBASE: usize = 0x9c;
const SMRAM: usize = 0x9d;
const ESMRAMC: usize = 0x9e;

const OPEN: u8 = 0x40;
const LOCKED: u8 = 0x10;
const ON: u8 = 0x08;
/// The memory of SMM is seen high.
const HIGH: u8 = 0x80;
const TSEG_ON: u8 = 1;

const SMBASE_CAN: u8 = 1;
const SMBASE_CLOSED: u8 = 2;

/// Where the 128 KiB of SMM are in the memory, and where they are seen if they go high.
const LOW_AT: u64 = 0xa0000;
const HIGH_AT: u64 = 0xfeda0000;
const LOW_LEN: u64 = 0x20000;
const SMBASE_AT: u64 = 0x30000;

/// The windows.
const W_ECAM: u16 = 0;
const W_PAM: u16 = 1;
const W_BUS: u16 = W_PAM + host::PAMS;
const W_OPEN_HIGH: u16 = W_BUS + 1;
const W_SMM: u16 = W_BUS + 2;
const W_SMM_LOW: u16 = W_BUS + 3;
const W_SMM_HIGH: u16 = W_BUS + 4;
const W_TSEG: u16 = W_BUS + 5;
const W_SMM_TSEG: u16 = W_BUS + 6;
const W_SMBASE: u16 = W_BUS + 7;
const W_SMM_SMBASE: u16 = W_BUS + 8;
const W_BLANK: u16 = W_BUS + 9;
const W_BLANK_PAM: u16 = W_BUS + 10;

impl Mch {
    /// Everything that is seen by its registers.
    fn show(&self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        host::blank(W_BLANK_PAM, true, 0xc0000, 0x40000, cx);
        host::pam(W_PAM, PAM, bus, cx);
        let (at, len) = self.s.window.unwrap_or_default();
        show(W_ECAM, self.s.window.is_some(), Space::MEMORY, at, len, (bus.config(), 0), cx);
        // Who is in SMM sees the same as the others, and over it what is only for them.
        cx.window(W_SMM, Some(Window { space: SMM, at: 0, len: u64::MAX, rank: host::MEMORY, shows: (Space::MEMORY, 0), read_only: false, written: None }));

        let (smram, more) = if self.setup.smm { (byte(cx, SMRAM), byte(cx, ESMRAMC)) } else { (0, 0) };
        let (open, on, high) = (smram & OPEN != 0, smram & ON != 0, more & HIGH != 0);
        // Where the memory of SMM is and is not seen, there is the screen.
        // What is only for SMM is not for a device that works by itself either.
        cx.close(0, (!open || high).then_some((LOW_AT, LOW_LEN)));
        host::blank(W_BLANK, !open || high, LOW_AT, LOW_LEN, cx);
        show(W_BUS, !open || high, Space::MEMORY, LOW_AT, LOW_LEN, (bus.memory(), LOW_AT), cx);
        show(W_OPEN_HIGH, open && high, Space::MEMORY, HIGH_AT, LOW_LEN, (RAM, LOW_AT), cx);
        show(W_SMM_LOW, on && !high, SMM, LOW_AT, LOW_LEN, (RAM, LOW_AT), cx);
        show(W_SMM_HIGH, on && high, SMM, HIGH_AT, LOW_LEN, (RAM, LOW_AT), cx);

        let tseg = match more >> 1 & 3 {
            _ if !on || more & TSEG_ON == 0 => 0,
            0 => 1,
            1 => 2,
            2 => 8,
            _ => u64::from(self.setup.tseg),
        };
        let len = (tseg << 20).min(self.setup.below);
        let at = self.setup.below - len;
        cx.close(1, (len != 0).then_some((at, len)));
        show(W_TSEG, true, Space::MEMORY, at, len, (CLOSED, 0), cx);
        show(W_SMM_TSEG, true, SMM, at, len, (RAM, at), cx);

        let closed = self.setup.smm && self.setup.smbase && byte(cx, SMBASE) == SMBASE_CLOSED;
        cx.close(2, closed.then_some((SMBASE_AT, LOW_LEN)));
        show(W_SMBASE, closed, Space::MEMORY, SMBASE_AT, LOW_LEN, (CLOSED, 0), cx);
        show(W_SMM_SMBASE, closed, SMM, SMBASE_AT, LOW_LEN, (RAM, SMBASE_AT), cx);
    }

    fn ecam(&mut self, cx: &Cx) {
        let register = number(cx.config(), ECAM, 8);
        let bits = match register >> 1 & 3 {
            0 => 28,
            1 => 27,
            2 => 26,
            _ => return,
        };
        let address = register & ((1 << 36) - (1 << bits));
        self.s.window = (register & 1 != 0).then_some((address, 1 << bits));
    }
}

impl Function for Mch {
    const NAME: &'static str = "mch";
    type Setup = Setup;
    type State = MchState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "below-4g-mem-size", kind: "number", about: "how much of the memory is under 4 GiB" },
        Opt { name: "extended-tseg-mbytes", kind: "number", about: "the size of the fourth kind of TSEG, up to 4095" },
        Opt { name: "smbase-smram", kind: "yes", about: "the memory where a processor begins in SMM can be closed" },
        Opt { name: "smm-ranges", kind: "yes", about: "it has a memory for SMM" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup {
            below: options.number("below-4g-mem-size")?.unwrap_or(own.below),
            tseg: options.fitting("extended-tseg-mbytes")?.unwrap_or(own.tseg),
            smbase: options.yes("smbase-smram")?.unwrap_or(own.smbase),
            smm: options.yes("smm-ranges")?.unwrap_or(own.smm),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.tseg > 0xfff {
            return Err(Refused::new(format!("invalid extended-tseg-mbytes value: {}", setup.tseg)));
        }
        if setup.below > 0xf000_0000 {
            return Err(Refused::new(format!("{:#x} bytes of memory do not fit under 4 GiB", setup.below)));
        }
        Ok(Mch { setup, s: MchState { chosen: 0, window: None } })
    }
    fn about(&self, _: &Seat) -> About {
        let mut begin = vec![(ECAM as u16, 0xb000_0000u32.to_le_bytes().to_vec())];
        if self.setup.smm {
            begin.push((SMRAM as u16, vec![0x02, 0x38]));
            begin.push((TSEG_MIB as u16, self.setup.tseg.to_le_bytes().to_vec()));
        }
        About { vendor: 0x8086, device: 0x29c0, class: 0x06_00_00, areas: host::areas(), begin, ..About::default() }
    }
    fn state(&mut self) -> &mut MchState {
        &mut self.s
    }
    fn check(&self, s: &MchState) -> Result<(), Refused> {
        let good = |(at, len): (u64, u64)| [28, 27, 26].contains(&len.trailing_zeros()) && len.is_power_of_two() && at & (len - 1) == 0 && at < 1 << 36;
        if s.window.is_none_or(good) { Ok(()) } else { Err(Refused::new("its configuration is seen in a place where it cannot be")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        host::places(cx.seat().bus, cx);
        self.show(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = MchState { chosen: 0, window: None };
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        host::read(self.s.chosen, cx.seat().bus, place, cx)
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        host::write(&mut self.s.chosen, cx.seat().bus, place, size, value, cx);
    }

    fn mask(&self, at: usize, mask: u8, config: &[u8]) -> u8 {
        if !self.setup.smm {
            return mask;
        }
        let locked = config[SMRAM] & LOCKED != 0;
        match at {
            SMRAM if locked => 0x20,
            SMRAM => 0x78,
            ESMRAMC if locked => 0,
            ESMRAMC => 0x87,
            SMBASE if self.setup.smbase => match config[SMBASE] {
                SMBASE_CAN => SMBASE_CLOSED,
                SMBASE_CLOSED => 0,
                _ => 0xff,
            },
            _ => mask,
        }
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if touches(at, len, ECAM, 8) {
            self.ecam(cx);
        }
        if self.setup.smm {
            let smram = byte(cx, SMRAM);
            if smram & LOCKED != 0 {
                cx.set_config(SMRAM, &[smram & !OPEN]);
            }
            if self.setup.tseg != 0 && cx.config()[TSEG_MIB..TSEG_MIB + 2] == [0xff, 0xff] {
                cx.set_config(TSEG_MIB, &self.setup.tseg.to_le_bytes());
            }
            if self.setup.smbase {
                match byte(cx, SMBASE) {
                    // It asks whether it can be done.
                    0xff => cx.set_config(SMBASE, &[SMBASE_CAN]),
                    SMBASE_CAN => {}
                    b if b & SMBASE_CLOSED != 0 => cx.set_config(SMBASE, &[SMBASE_CLOSED]),
                    _ => {}
                }
            }
        }
        if touches(at, len, ECAM, 8) || touches(at, len, PAM, ESMRAMC + 1 - PAM) {
            self.show(cx);
        }
    }
}
