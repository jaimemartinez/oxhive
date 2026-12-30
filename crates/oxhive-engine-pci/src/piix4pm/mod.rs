// Public: Intel 82371AB PCI-to-ISA / IDE Xcelerator (PIIX4) datasheet, 290562-001, April 1997, 7
// Spec: docs/engine-specs/acpi-devices.md
// Spec: docs/engine-specs/pc-machines.md
//! The power function of a `pc` machine, 01.3 (PIIX4): the registers of ACPI and the SMBus.
//!
//! | Its lines | |
//! |---|---|
//! | `gpe`, that enter | An event of plugging (0 to 7): when it goes up its bit is put |
//! | `button` | The button of power, when it goes up |
//! | `sci`, that leaves | Its interrupt, for line 9 |
//! | `smi` | A message for each SMI, for the processor that wrote |
//! | `suspend` | A message when the guest suspends the machine to memory |
use crate::host::byte;
use crate::power::{self, Power};
use crate::regs::word;
use crate::smbus::{self, Smbus};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Area, Kind, Lines, Ns, Opt, Options, Place, Refused, Reset, Size, Space, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Piix4Pm>>();

state! {
    pub struct Piix4PmState: "piix4-pm", version 1 {
        power: Power,
        bus: Smbus,
        entered: u16,
        /// The ports 0xb2 and 0xb3.
        command: u8,
        note: u8,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// Where the SMBus is at first.
    pub smbus: u16,
    pub smm: bool,
    /// The kind of sleep that is to disk.
    pub to_disk: u8,
    /// Which chips it says that there are: 1 the first serial, 2 the second, 4 the parallel.
    pub decodes: u8,
}

pub struct Piix4Pm {
    setup: Setup,
    s: Piix4PmState,
}

const BASE: usize = 0x40;
const SMI: usize = 0x5b;
const ON: usize = 0x80;
const SMB_BASE: usize = 0x90;
const SMB_ON: usize = 0xd2;

const EVENTS: u16 = 0;
const CONTROL: u16 = 1;
const CLOCK: u16 = 2;
const GPE: u16 = 3;
const COMMAND: u16 = 4;
const SMBUS: u16 = 5;

const BUTTON: u16 = 8;
const SCI: u16 = 0;
const SMI_LINE: u16 = 1;
const SUSPEND: u16 = 2;

impl Piix4Pm {
    fn fresh(setup: &Setup, now: Ns) -> Piix4PmState {
        Piix4PmState { power: Power::new(!setup.smm, now), bus: Smbus::new(), entered: 0, command: 0, note: 0 }
    }
    fn lines(&self, cx: &mut Cx) {
        let now = cx.now();
        cx.set(SCI, self.s.power.interrupt(now) || self.s.bus.interrupt());
        cx.wake(0, self.s.power.next(now));
    }
    fn places(&self, cx: &mut Cx) {
        let ports = cx.seat().bus.ports();
        let base = u64::from(word(cx.config(), BASE) & 0xffc0);
        let on = byte(cx, ON) & 1 != 0;
        for (area, at) in [(EVENTS, 0), (CONTROL, 4), (CLOCK, 8)] {
            cx.place(area, on.then_some((ports, base + at)));
        }
        cx.place(GPE, Some((Space::PORTS, 0xafe0)));
        cx.place(COMMAND, Some((Space::PORTS, 0xb2)));
        let bus = u64::from(word(cx.config(), SMB_BASE) & 0xffc0);
        // Over the others if the guest puts both in the same place.
        cx.rank(SMBUS, crate::host::CHIP);
        cx.place(SMBUS, (byte(cx, SMB_ON) & 1 != 0).then_some((ports, bus)));
    }
}

impl Function for Piix4Pm {
    const NAME: &'static str = "piix4-pm";
    type Setup = Setup;
    type State = Piix4PmState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "smb_io_base", kind: "number", about: "where the SMBus is at first" },
        Opt { name: "smm-enabled", kind: "yes", about: "the machine has SMM" },
        Opt { name: "s4_val", kind: "number", about: "the kind of sleep that is to disk" },
        Opt { name: "decodes", kind: "number", about: "the chips that there are: 1 and 2 serial, 4 parallel" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup {
            smbus: options.fitting("smb_io_base")?.unwrap_or(0),
            smm: options.yes("smm-enabled")?.unwrap_or(false),
            to_disk: options.fitting("s4_val")?.unwrap_or(2),
            decodes: options.fitting("decodes")?.unwrap_or(0),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = Piix4Pm::fresh(&setup, Ns(0));
        Ok(Piix4Pm { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let has = |bit: u8, value: u8| if self.setup.decodes & bit != 0 { value } else { 0 };
        About {
            vendor: 0x8086,
            device: 0x7113,
            revision: 3,
            class: 0x06_80_00,
            pin: Some(0),
            areas: vec![
                Area::new("acpi-evt", 4).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
                Area::new("acpi-cnt", 2).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
                Area::new("acpi-tmr", 4),
                Area::new("acpi-gpe0", 4).works(Size::One, Size::One),
                Area::new("apm-io", 2).works(Size::One, Size::One),
                smbus::area(),
            ],
            lines_in: vec![Lines { name: "gpe", first: 0, count: 8 }, Lines { name: "button", first: BUTTON, count: 1 }],
            lines_out: vec![Lines { name: "sci", first: SCI, count: 1 }, Lines { name: "smi", first: SMI_LINE, count: 1 }, Lines { name: "suspend", first: SUSPEND, count: 1 }],
            begin: vec![
                (0x06, vec![0x80, 0x02]),
                (BASE as u16, vec![1]),
                // Without SMM the firmware is to think that it is done.
                (SMI as u16, vec![if self.setup.smm { 0 } else { 2 }]),
                (0x5f, vec![0x10 | has(4, 0x80)]),
                (0x63, vec![0x60]),
                (0x67, vec![has(1, 0x08) | has(2, 0x90)]),
                (SMB_BASE as u16, (self.setup.smbus | 1).to_le_bytes().to_vec()),
                (SMB_ON as u16, vec![9]),
            ],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Piix4PmState {
        &mut self.s
    }
    fn check(&self, s: &Piix4PmState) -> Result<(), Refused> {
        if s.entered >> 9 != 0 {
            return Err(Refused::new("it has more lines than there are"));
        }
        s.bus.check()
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.places(cx);
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = Piix4Pm::fresh(&self.setup, cx.now());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let p = &self.s.power;
        match place.area {
            EVENTS => power::read_events(p, place.at, cx.now()),
            CONTROL => u64::from(p.control) >> (8 * place.at),
            CLOCK => p.clock(cx.now()).into(),
            // Two bytes of state and two of what is enabled.
            GPE => u64::from(if place.at < 2 { p.gpe_status } else { p.gpe_enable }.to_le_bytes()[place.at as usize % 2]),
            COMMAND => if place.at == 0 { self.s.command } else { self.s.note }.into(),
            _ => {
                let value = self.s.bus.read(place.at);
                self.lines(cx);
                value.into()
            }
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.area {
            EVENTS => power::write_events(&mut self.s.power, place.at, value as u16, cx.now()),
            CONTROL => {
                let control = power::joined(self.s.power.control, place.at, value as u16);
                let how = self.s.power.control(control, self.setup.to_disk);
                power::sleep(how, SUSPEND, cx);
            }
            GPE => {
                let (shift, p) = (8 * (place.at % 2), &mut self.s.power);
                if place.at < 2 {
                    p.gpe_status &= !(value << shift);
                } else {
                    p.gpe_enable = p.gpe_enable & !(0xff << shift) | value << shift;
                }
            }
            COMMAND if place.at == 0 => {
                self.s.command = value as u8;
                match value {
                    0xf0 | 0xf1 => {
                        if self.setup.smm {
                            self.s.power.control = self.s.power.control & !power::ON | u16::from(value == 0xf1);
                        }
                    }
                    _ if self.setup.smm && byte(cx, SMI) & 2 != 0 => cx.send(SMI_LINE, 0, 0),
                    _ => {}
                }
            }
            COMMAND => self.s.note = value as u8,
            SMBUS => self.s.bus.write(place.at, value as u8),
            _ => {}
        }
        self.lines(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << line;
        if high && self.s.entered & bit == 0 {
            if line == BUTTON {
                self.s.power.button();
            } else {
                self.s.power.gpe_status |= u64::from(bit);
            }
        }
        self.s.entered = if high { self.s.entered | bit } else { self.s.entered & !bit };
        self.lines(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.lines(cx);
    }
    fn configured(&mut self, _: usize, _: usize, cx: &mut Cx) {
        self.places(cx);
    }
}
