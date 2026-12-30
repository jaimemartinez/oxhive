// Spec: docs/engine-specs/via-southbridge.md
// Public: VIA, "VT82C686B" and "VT8231" data sheets
//! The power of the south bridges of VIA: the registers of ACPI and the SMBus, each one in the ports that the guest says and while it wants them.
//!
//! It has no interrupt, as its configuration says: what happens is only seen by who looks.
use crate::host::byte;
use crate::power::{self, Power, Sleep};
use crate::regs::word;
use crate::smbus::{self, Smbus};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<ViaPm>>();

state! {
    pub struct ViaPmState: "via-pm", version 1 {
        power: Power,
        bus: Smbus,
        /// The ports 0xb2 and 0xb3.
        notes: [u8; 2],
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Setup {
    /// That of the VT8231, and not that of the VT82C686B.
    pub of_8231: bool,
    /// The memories of its bus, each one with its number from 0x50.
    pub memories: Vec<(u8, [u8; 256])>,
}

pub struct ViaPm {
    setup: Setup,
    s: ViaPmState,
}

/// Where its ports are, and the bit that opens them.
const BASE: usize = 0x48;
const ON: usize = 0x41;
const SMB_BASE: usize = 0x90;
const SMB_ON: usize = 0xd2;

const EVENTS: u16 = 0;
const CONTROL: u16 = 1;
const CLOCK: u16 = 2;
/// The rest of its 128 ports, under those.
const REST: u16 = 3;
const NOTES: u16 = 4;
const SMBUS: u16 = 5;
/// The kind of sleep that turns the machine off.
const OFF: u8 = 2;

impl ViaPm {
    fn fresh(setup: &Setup, now: Ns) -> ViaPmState {
        ViaPmState { power: Power::new(false, now), bus: Smbus::with(&setup.memories), notes: [0; 2] }
    }
    /// Which memories there are.
    fn there(&self) -> u8 {
        self.setup.memories.iter().fold(0, |all, (n, _)| all | 1 << (n % 8))
    }
    fn places(&self, cx: &mut Cx) {
        let ports = cx.seat().bus.ports();
        let base = u64::from(word(cx.config(), BASE) & 0xff80);
        let on = byte(cx, ON) & 0x80 != 0;
        cx.rank(REST, crate::host::UNDER);
        for (area, at) in [(EVENTS, 0), (CONTROL, 4), (CLOCK, 8), (REST, 0)] {
            cx.place(area, on.then_some((ports, base + at)));
        }
        cx.place(NOTES, Some((ports, 0xb2)));
        let bus = u64::from(word(cx.config(), SMB_BASE) & 0xfff0);
        // Over the others if the guest puts both in the same place.
        cx.rank(SMBUS, crate::host::CHIP);
        cx.place(SMBUS, (byte(cx, SMB_ON) & 1 != 0).then_some((ports, bus)));
    }
}

impl Function for ViaPm {
    const NAME: &'static str = "via-pm";
    type Setup = Setup;
    type State = ViaPmState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { of_8231: false, memories: Vec::new() })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.memories.iter().any(|(n, _)| *n > 7) {
            return Err(Refused::new("there are eight memories in that bus"));
        }
        let s = ViaPm::fresh(&setup, Ns(0));
        Ok(ViaPm { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1106,
            device: if self.setup.of_8231 { 0x8235 } else { 0x3057 },
            revision: 0x40,
            class: 0x06_80_00,
            areas: vec![
                Area::new("acpi-evt", 4).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
                Area::new("acpi-cnt", 2).accepts(Size::One, Size::Two).works(Size::One, Size::Two),
                Area::new("acpi-tmr", 4),
                Area::new("via-pm", 0x80),
                Area::new("apm-io", 2).works(Size::One, Size::One),
                smbus::area(),
            ],
            begin: vec![(0x06, vec![0x80, 0x02]), (BASE as u16, vec![1]), (SMB_BASE as u16, vec![1])],
            mask: vec![(BASE as u16, vec![0x80, 0xff, 0, 0]), (SMB_BASE as u16, vec![0xf0, 0xff, 0, 0]), (SMB_ON as u16, vec![0xf])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut ViaPmState {
        &mut self.s
    }
    fn check(&self, s: &ViaPmState) -> Result<(), Refused> {
        s.bus.check()
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.places(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = ViaPm::fresh(&self.setup, cx.now());
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let p = &self.s.power;
        match place.area {
            EVENTS => power::read_events(p, place.at, cx.now()),
            CONTROL => u64::from(p.control) >> (8 * place.at),
            CLOCK => p.clock(cx.now()).into(),
            NOTES => self.s.notes[place.at as usize % 2].into(),
            SMBUS => {
                let there = self.there();
                self.s.bus.having(there, |b| b.read(place.at)).into()
            }
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.area {
            EVENTS => power::write_events(&mut self.s.power, place.at, value as u16, cx.now()),
            CONTROL => {
                let control = power::joined(self.s.power.control, place.at, value as u16);
                // It has no sleep with the memory kept.
                if matches!(self.s.power.control(control, OFF), Some(Sleep::Off | Sleep::ToDisk)) {
                    cx.tell(Tell::PowerOff);
                }
            }
            NOTES => self.s.notes[place.at as usize % 2] = value as u8,
            // Where it says who, that is only written.
            SMBUS if place.at == 4 => self.s.bus.write(4, value as u8),
            SMBUS => {
                let there = self.there();
                self.s.bus.having(there, |b| b.write(place.at, value as u8));
            }
            _ => {}
        }
    }
    fn configured(&mut self, _: usize, _: usize, cx: &mut Cx) {
        self.places(cx);
    }
}
