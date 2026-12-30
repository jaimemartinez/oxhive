// From: hw/isa/lpc_ich9.c
// Public: Intel I/O Controller Hub 9 (ICH9) Family datasheet, 316972-004, August 2008
// Spec: docs/engine-specs/pc-machines.md
// Spec: docs/engine-specs/acpi-devices.md
//
// Release 10.0.16 of QEMU.
//
// QEMU ICH9 Emulation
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
//! The south bridge of a `q35` machine: ICH9 LPC. To which interrupt each pin of the bus goes, the registers of power, and the port that restarts the machine.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is in the first bus: device times 4 plus pin |
//! | `gpe` | An event of plugging (0 to 7): when it goes up its bit is put |
//! | `button` | The button of power, when it goes up |
//! | `isa` | The interrupts of the slow chips, 0 to 15. Several can share one |
//! | `agreed` | A message with what the firmware agreed on about SMI by `fw_cfg`, as `at`: with bit 0 the order of the port 0xb2 is for all the processors |
//! | `gsi`, that leave | 0 to 15 go to both controllers of interrupts, 16 to 23 only to the I/O APIC |
//! | `smi` | A message for each SMI: `at` is 0 for the processor that wrote, 1 for all, 2 for the first one |
//! | `suspend` | A message when the guest suspends the machine to memory |
//!
//! When the guest has left its watchdog (TCO) to end twice, and lets it restart the machine, it is said with `Tell::Watchdog`.
use crate::host::{self, byte, raised, touches};
use crate::power::{self, Power};
use crate::regs::{long, number, word};
use crate::tco::{self, Asks, Tco};
use crate::{About, Bus, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Area, Buffer, Kind, Lines, Ns, Opt, Options, Place, Refused, Reset, Size, Tell, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Lpc>>();

state! {
    pub struct LpcState: "ich9-lpc", version 3 {
        /// The level of each pin of the 32 devices, 4 for each.
        pins: [u32; 4],
        /// Those that enter besides: 8 of events and the button.
        entered: u16,
        isa: u16,
        /// The registers in memory (RCBA).
        chipset: Buffer,
        power: Power,
        /// To which interrupt that of ACPI goes. A choice that does not exist changes nothing.
        sci: u8,
        smi_enable: u32,
        smi_status: u32,
        /// When the two clocks that make an SMI go off.
        quick: Option<Ns>,
        slow: Option<Ns>,
        /// The ports 0xb2, 0xb3 and 0xcf9.
        command: u8,
        note: u8,
        restart: u8,
        tco: Tco => since 2 else Tco::default(),
        /// What the firmware agreed on about SMI.
        agreed: u64 => since 3 else 0,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The machine has SMM. Without it ACPI is always on.
    pub smm: bool,
    /// The two clocks that make an SMI are there.
    pub quick: bool,
    pub slow: bool,
    /// The watchdog is there, and it may never restart the machine, whatever the guest says.
    pub watchdog: bool,
    pub never: bool,
    /// Which ports it says that it decodes: 1 the first serial, 2 the second, 4 the parallel, 8 the floppy.
    pub decodes: u8,
    /// The kind of sleep that is to disk.
    pub to_disk: u8,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { smm: false, quick: true, slow: true, watchdog: true, never: false, decodes: 0, to_disk: 2 }
    }
}

pub struct Lpc {
    setup: Setup,
    s: LpcState,
}

const BASE: usize = 0x40;
const ACPI: usize = 0x44;
const ROUTES: [usize; 2] = [0x60, 0x68];
const DECODES: usize = 0x82;
const PMCON: usize = 0xa0;
const RCBA: usize = 0xf0;

/// The registers of RCBA that count.
const CHIPSET: usize = 0x4000;
/// From device 25 to 31, where it says to which PIRQ each pin goes.
const ROUTED: [usize; 7] = [0x3150, 0x314c, 0x3148, 0x3146, 0x3144, 0x3142, 0x3140];
const GCS: usize = 0x3410;
/// In it: the watchdog does not restart the machine. It is on until the guest clears it.
const NO_RESTART: u16 = 1 << 5;

/// Its areas.
const EVENTS: u16 = 0;
const CONTROL: u16 = 1;
const CLOCK: u16 = 2;
const GPE: u16 = 3;
const SMI: u16 = 4;
const COMMAND: u16 = 5;
const RESTART: u16 = 6;
const MEMORY: u16 = 7;
const WATCHDOG: u16 = 8;

const PINS: u16 = 0;
const EVENT: u16 = 128;
const BUTTON: u16 = 136;
const ISA: u16 = 137;
const AGREED: u16 = ISA + 16;

const GSIS: u16 = 24;
const SMI_LINE: u16 = 24;
const SUSPEND: u16 = 25;

/// Its timers.
const T_POWER: u16 = 0;
const T_QUICK: u16 = 1;
const T_SLOW: u16 = 2;
const T_WATCHDOG: u16 = 3;

const E_COMMAND: u32 = 1 << 5;
const E_QUICK: u32 = 1 << 6;
const E_WATCHDOG: u32 = 1 << 13;
const E_SLOW: u32 = 1 << 14;
const LOCK: u8 = 0x10;

/// Whom an SMI is for.
pub const SMI_WRITER: u64 = 0;
pub const SMI_ALL: u64 = 1;
pub const SMI_FIRST: u64 = 2;
/// Of what is agreed: an SMI goes to all the processors.
const AGREED_ALL: u64 = 1;

impl Lpc {
    fn fresh(setup: &Setup, now: Ns) -> LpcState {
        let mut chipset = Buffer::new(CHIPSET);
        // Written whole, so that what is kept of the one of before changes too.
        let _ = chipset.piece(0, CHIPSET);
        for (at, value) in ROUTED.iter().map(|at| (*at, if *at == 0x3142 { 0 } else { 0x3210u16 })).chain([(GCS, 0x20)]) {
            if let Some(to) = chipset.piece(at, 2) {
                to.copy_from_slice(&value.to_le_bytes());
            }
        }
        LpcState {
            pins: [0; 4],
            entered: 0,
            isa: 0,
            chipset,
            power: Power::new(!setup.smm, now),
            sci: 9,
            // Without SMM the firmware is to think that it is done.
            smi_enable: if setup.smm { 0 } else { E_COMMAND },
            smi_status: 0,
            quick: None,
            slow: None,
            command: 0,
            note: 0,
            restart: 0,
            tco: Tco::default(),
            agreed: 0,
        }
    }

    /// To which PIRQ this pin goes. Those of devices 0 to 24 and 30 are always the same.
    fn pirq(&self, device: usize, pin: usize) -> usize {
        match device {
            25..=29 | 31 => usize::from(word(self.s.chipset.as_slice(), ROUTED[device - 25])) >> (4 * pin) & 7,
            30 => pin + 4,
            _ => (device + pin) % 4 + 4,
        }
    }
    /// The interrupts, as they are to be now.
    fn lines(&self, cx: &mut Cx) {
        let mut pirqs = 0u32;
        for (device, pin) in raised(&self.s.pins) {
            pirqs |= 1 << self.pirq(device, pin);
        }
        // The I/O APIC has them always, from 16 on.
        let mut high = pirqs << 16 | u32::from(self.s.isa);
        for n in (0..8).filter(|n| pirqs >> n & 1 != 0) {
            let route = byte(cx, ROUTES[n / 4] + n % 4);
            if route & 0x80 == 0 {
                high |= 1 << (route & 15);
            }
        }
        let now = cx.now();
        if self.s.power.interrupt(now) {
            high |= 1 << self.s.sci;
        }
        for n in 0..GSIS {
            cx.set(n, high >> n & 1 != 0);
        }
        cx.wake(T_POWER, self.s.power.next(now));
    }
    /// Where its registers are.
    fn places(&self, cx: &mut Cx) {
        let ports = cx.seat().bus.ports();
        let base = u64::from(word(cx.config(), BASE) & 0xff80);
        let on = byte(cx, ACPI) & 0x80 != 0 && base != 0;
        for (area, at) in [(EVENTS, 0), (CONTROL, 4), (CLOCK, 8), (GPE, 0x20), (SMI, 0x30)] {
            cx.place(area, on.then_some((ports, base + at)));
        }
        cx.place(WATCHDOG, (on && self.setup.watchdog).then_some((ports, base + 0x60)));
        cx.place(COMMAND, Some((ports, 0xb2)));
        // Over the last ports of the address of the configuration.
        cx.rank(RESTART, host::CHIP);
        cx.place(RESTART, Some((ports, 0xcf9)));
        let rcba = long(cx.config(), RCBA);
        // In the bus, over what the cards have there: the chipset asks the bus only for what is not memory, so they are never seen over it, nor over that of SMM.
        cx.rank(MEMORY, host::FIRST);
        cx.place(MEMORY, (rcba & 1 != 0).then_some((Bus::ROOT.memory(), u64::from(rcba & !0x3fff))));
    }
    fn choose_sci(&mut self, cx: &Cx) {
        self.s.sci = match byte(cx, ACPI) & 7 {
            n @ 0..=2 => 9 + n,
            4 => 20,
            5 => 21,
            _ => return,
        };
    }

    /// How long the two clocks take, by its configuration.
    fn periods(cx: &Cx) -> (u64, u64) {
        const MS: u64 = 1_000_000;
        let quick = [1_500_000, 16 * MS, 32 * MS, 64 * MS][usize::from(byte(cx, PMCON + 4) >> 6)];
        let slow = [64, 32, 16, 8][usize::from(byte(cx, PMCON) & 3)] * Ns::SECOND;
        (quick, slow)
    }
    /// Starts them if they are enabled, from now on.
    fn clocks(&mut self, cx: &mut Cx) {
        let now = cx.now();
        let (quick, slow) = Lpc::periods(cx);
        let enable = self.s.smi_enable;
        self.s.quick = (self.setup.quick && enable & E_QUICK != 0).then(|| now.after(quick));
        self.s.slow = (self.setup.slow && enable & E_SLOW != 0).then(|| now.after(slow));
        self.wake(cx);
    }
    fn wake(&self, cx: &mut Cx) {
        cx.wake(T_QUICK, self.s.quick);
        cx.wake(T_SLOW, self.s.slow);
        cx.wake(T_WATCHDOG, self.s.tco.end());
    }
    /// What the watchdog asks for. It says whether there was something.
    fn asked(&self, what: Asks, cx: &mut Cx) -> bool {
        match what {
            Asks::Bite => cx.tell(Tell::Watchdog),
            Asks::Smi | Asks::Ended if self.setup.smm && (what == Asks::Smi || self.s.smi_enable & E_WATCHDOG != 0) => cx.send(SMI_LINE, SMI_FIRST, 0),
            _ => {}
        }
        what != Asks::Nothing
    }

    fn command(&mut self, value: u8, cx: &mut Cx) {
        self.s.command = value;
        match value {
            2 | 3 => {
                if self.setup.smm {
                    self.s.power.control = self.s.power.control & !power::ON | u16::from(value == 2);
                }
            }
            _ if self.s.smi_enable & E_COMMAND != 0 && self.setup.smm => cx.send(SMI_LINE, if self.s.agreed & AGREED_ALL != 0 { SMI_ALL } else { SMI_WRITER }, 0),
            _ => {}
        }
    }
}

impl Function for Lpc {
    const NAME: &'static str = "ich9-lpc";
    type Setup = Setup;
    type State = LpcState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "smm-enabled", kind: "yes", about: "the machine has SMM" },
        Opt { name: "x-smi-swsmi-timer", kind: "yes", about: "the quick clock that makes an SMI is there" },
        Opt { name: "x-smi-periodic-timer", kind: "yes", about: "the slow one is there" },
        Opt { name: "enable_tco", kind: "yes", about: "the watchdog is there" },
        Opt { name: "noreboot", kind: "yes", about: "the watchdog never restarts the machine" },
        Opt { name: "decodes", kind: "number", about: "the chips that there are: 1 and 2 serial, 4 parallel, 8 floppy" },
        Opt { name: "s4_val", kind: "number", about: "the kind of sleep that is to disk" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup {
            smm: options.yes("smm-enabled")?.unwrap_or(own.smm),
            quick: options.yes("x-smi-swsmi-timer")?.unwrap_or(own.quick),
            slow: options.yes("x-smi-periodic-timer")?.unwrap_or(own.slow),
            watchdog: options.yes("enable_tco")?.unwrap_or(own.watchdog),
            never: options.yes("noreboot")?.unwrap_or(own.never),
            decodes: options.fitting("decodes")?.unwrap_or(own.decodes),
            to_disk: options.fitting("s4_val")?.unwrap_or(own.to_disk),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = Lpc::fresh(&setup, Ns(0));
        Ok(Lpc { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let areas = vec![
            Area::new("acpi-evt", 4).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
            Area::new("acpi-cnt", 2).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
            Area::new("acpi-tmr", 4),
            Area::new("acpi-gpe0", 16).works(Size::One, Size::One),
            Area::new("acpi-smi", 8).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
            Area::new("apm-io", 2).works(Size::One, Size::One),
            Area::new("lpc-reset-control", 1).works(Size::One, Size::One),
            Area::new("lpc-rcrb-mmio", CHIPSET as u64),
            Area::new("sm-tco", tco::LEN as u64).works(Size::One, Size::Two),
        ];
        let route = vec![0x80; 4];
        About {
            vendor: 0x8086,
            device: 0x2918,
            revision: 2,
            class: 0x06_01_00,
            areas,
            lines_in: vec![Lines { name: "pins", first: PINS, count: 128 }, Lines { name: "gpe", first: EVENT, count: 8 }, Lines { name: "button", first: BUTTON, count: 1 }, Lines { name: "isa", first: ISA, count: 16 }, Lines { name: "agreed", first: AGREED, count: 1 }],
            lines_out: vec![Lines { name: "gsi", first: 0, count: GSIS }, Lines { name: "smi", first: SMI_LINE, count: 1 }, Lines { name: "suspend", first: SUSPEND, count: 1 }],
            begin: vec![(BASE as u16, vec![1]), (ROUTES[0] as u16, route.clone()), (ROUTES[1] as u16, route), (DECODES as u16, vec![self.setup.decodes])],
            mask: vec![(BASE as u16, vec![0x87, 0xff, 0, 0])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut LpcState {
        &mut self.s
    }
    fn check(&self, s: &LpcState) -> Result<(), Refused> {
        if s.chipset.as_slice().len() != CHIPSET || !matches!(s.sci, 9..=11 | 20 | 21) || s.entered >> 9 != 0 {
            return Err(Refused::new("its registers are not those of this chip"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.places(cx);
        self.lines(cx);
        self.wake(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = Lpc::fresh(&self.setup, cx.now());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let p = &self.s.power;
        let at = place.at as usize;
        match place.area {
            EVENTS => power::read_events(p, place.at, cx.now()),
            CONTROL => u64::from(p.control) >> (8 * at),
            // Its lowest bits, whatever the place.
            CLOCK => p.clock(cx.now()).into(),
            GPE => u64::from(if at < 8 { p.gpe_status } else { p.gpe_enable }.to_le_bytes()[at % 8]),
            SMI => if at == 0 { self.s.smi_enable } else { self.s.smi_status }.into(),
            COMMAND => if at == 0 { self.s.command } else { self.s.note }.into(),
            RESTART => self.s.restart.into(),
            WATCHDOG => self.s.tco.read(at, size, cx.now()),
            _ => number(self.s.chipset.as_slice(), at, size.bytes()),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let at = place.at as usize;
        match place.area {
            EVENTS => power::write_events(&mut self.s.power, place.at, value as u16, cx.now()),
            CONTROL => {
                let control = power::joined(self.s.power.control, place.at, value as u16);
                let how = self.s.power.control(control, self.setup.to_disk);
                power::sleep(how, SUSPEND, cx);
            }
            GPE => {
                let (bits, p) = (value << (8 * (at % 8)), &mut self.s.power);
                if at < 8 {
                    p.gpe_status &= !bits;
                } else {
                    p.gpe_enable = p.gpe_enable & !(0xff << (8 * (at % 8))) | bits;
                }
            }
            SMI if at == 0 => {
                // Its lowest bit has a lock, and that of the watchdog has the lock of the watchdog.
                let kept = u32::from(byte(cx, PMCON) & LOCK != 0) | if self.s.tco.locked() { E_WATCHDOG } else { 0 };
                self.s.smi_enable = value as u32 & !kept | self.s.smi_enable & kept;
                return self.clocks(cx);
            }
            SMI => {
                let clears = if self.setup.quick { E_QUICK } else { 0 } | if self.setup.slow { E_SLOW } else { 0 };
                self.s.smi_status &= !(value as u32 & clears);
                return;
            }
            COMMAND if at == 0 => return self.command(value as u8, cx),
            COMMAND => self.s.note = value as u8,
            WATCHDOG => {
                let what = self.s.tco.write(at, size, value, cx.now());
                self.asked(what, cx);
                return self.wake(cx);
            }
            RESTART if value & 4 != 0 => cx.tell(Tell::Restart),
            RESTART => self.s.restart = value as u8 & 0x0a,
            MEMORY => {
                if let Some(to) = self.s.chipset.piece(at, size.bytes()) {
                    to.copy_from_slice(&value.to_le_bytes()[..size.bytes()]);
                }
            }
            _ => {}
        }
        self.lines(cx);
    }
    fn message(&mut self, line: u16, at: u64, _: u64, _: &mut Cx) {
        if line == AGREED {
            self.s.agreed = at;
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line >= AGREED {
            return;
        }
        if line < EVENT {
            let bit = 1 << (line % 32);
            let word = &mut self.s.pins[usize::from(line / 32)];
            *word = if high { *word | bit } else { *word & !bit };
        } else if line >= ISA {
            let bit = 1 << (line - ISA);
            self.s.isa = if high { self.s.isa | bit } else { self.s.isa & !bit };
        } else {
            let bit = 1 << (line - EVENT);
            let up = high && self.s.entered & bit == 0;
            self.s.entered = if high { self.s.entered | bit } else { self.s.entered & !bit };
            if up && line == BUTTON {
                self.s.power.button();
            } else if up {
                self.s.power.gpe_status |= u64::from(bit);
            }
        }
        self.lines(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        let now = cx.now();
        let (quick, slow) = Lpc::periods(cx);
        match timer {
            T_QUICK => {
                self.s.quick = Some(now.after(quick));
                self.s.smi_status |= E_QUICK;
            }
            T_SLOW => {
                self.s.slow = Some(now.after(slow));
                self.s.smi_status |= E_SLOW;
            }
            T_WATCHDOG => {
                let bites = !self.setup.never && word(self.s.chipset.as_slice(), GCS) & NO_RESTART == 0;
                // Two at the most have ended, and the second begins from now.
                loop {
                    let what = self.s.tco.due(bites, now);
                    if !self.asked(what, cx) {
                        break;
                    }
                }
                return self.wake(cx);
            }
            _ => return self.lines(cx),
        }
        if self.setup.smm {
            cx.send(SMI_LINE, SMI_FIRST, 0);
        }
        self.wake(cx);
    }

    fn mask(&self, at: usize, mask: u8, config: &[u8]) -> u8 {
        if at == PMCON && config[PMCON] & LOCK != 0 { mask & !LOCK } else { mask }
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if touches(at, len, BASE, 5) {
            self.choose_sci(cx);
            self.places(cx);
        }
        if touches(at, len, RCBA, 4) {
            self.places(cx);
        }
        if touches(at, len, PMCON, 8) {
            self.clocks(cx);
        }
        self.lines(cx);
    }
}
