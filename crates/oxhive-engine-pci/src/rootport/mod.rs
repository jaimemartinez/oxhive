// Spec: docs/engine-specs/pcie.md
// Public: PCI Express Base Specification 5.0, PCI-SIG, May 2019, 6.7 and 7.5.3
//! A port of PCI Express, `pcie-root-port`: a bus with room for one device, that can be put and taken out while the machine runs.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is behind, device times 4 plus pin |
//! | `there` | High while there is a device behind, with its function 0 |
//! | `button` | When it goes up, the guest is asked to let the device go |
//! | `behind`, that leave | The pins of those behind, for its own place in the bus before |
//! | `bus-off`, `bus-reset` | For the `pci-off` and `pci-reset` of each function behind |
//! | `ejected` | A message: the guest let the device go, and it can be taken out |
//!
//! After a reset the masks of the errors begin again. In QEMU they stay as the guest left them.
use crate::bridge;
use crate::regs::{cap, long, word};
use crate::{About, Bus, Cap, Cx, Extended, Function, Link, Pci, Seat};
use oxhive_engine_base::{Kind, Lines, Opt, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<RootPort>>();

state! {
    pub struct RootPortState: "pcie-root-port", version 1 {
        /// Which pins of those behind are high.
        pins: [u32; 4],
        /// The levels of the other two lines that enter.
        there: bool,
        button: bool,
        /// Something of the slot that the guest wants to hear of has happened.
        asks: bool,
        /// The machine has been turned on: what changes from then on is told to the guest.
        runs: bool,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The bus behind.
    pub behind: Bus,
    pub port: u8,
    /// Its number for people, up to 8191.
    pub slot: u16,
    /// The guest is told of what is plugged, and is asked before it is taken out.
    pub plugs: bool,
}

pub struct RootPort {
    setup: Setup,
    s: RootPortState,
}

const EXPRESS: usize = 0x54;
const LINK: usize = EXPRESS + 0x12;
const SLOT: usize = EXPRESS + 0x14;
const CONTROL: usize = EXPRESS + 0x18;
const STATUS: usize = EXPRESS + 0x1a;

const LINK_UP: u16 = 1 << 13;
/// Of the status of the slot.
const BUTTON: u16 = 1;
const CHANGED: u16 = 1 << 3;
const DONE: u16 = 1 << 4;
const PRESENT: u16 = 1 << 6;
const LOCKED: u16 = 1 << 7;
/// Of its control. The first bits enable the events with the same number in the status.
const HEARS: u16 = 1 << 5;
const LIGHT: u16 = 3 << 8;
const POWER_OFF: u16 = 1 << 10;
const LOCK: u16 = 1 << 11;

const THERE: u16 = bridge::PINS;
const ASKED: u16 = THERE + 1;

const BUS_OFF: u16 = 4;
const BUS_RESET: u16 = 5;
const EJECTED: u16 = 6;

impl RootPort {
    fn change(at: usize, off: u16, on: u16, cx: &mut Cx) {
        let now = word(cx.config(), at) & !off | on;
        cx.set_config(at, &now.to_le_bytes());
    }
    /// The interrupt of the slot, and whether those behind are seen.
    fn tell(&mut self, cx: &mut Cx) {
        let (control, status) = (word(cx.config(), CONTROL), word(cx.config(), STATUS));
        let asks = control & HEARS != 0 && control & status & (BUTTON | CHANGED | DONE) != 0;
        if asks && !self.s.asks {
            cx.message(0);
        }
        self.s.asks = asks;
        self.lines(cx);
    }
    fn lines(&self, cx: &mut Cx) {
        cx.pin(self.s.asks);
        bridge::pins(&self.s.pins, 0, cx);
        let (control, status) = (word(cx.config(), CONTROL), word(cx.config(), STATUS));
        cx.set(BUS_OFF, status & PRESENT == 0 || control & POWER_OFF != 0);
        cx.set(BUS_RESET, bridge::resets(cx));
    }
    fn present(&self, yes: bool, cx: &mut Cx) {
        let (on, off) = if yes { (u16::MAX, 0) } else { (0, u16::MAX) };
        // With a device the link is as wide and quick as that one: one lane at 2.5 GT/s.
        RootPort::change(LINK, 0xffff, if yes { LINK_UP | 0x11 } else { 0x204 }, cx);
        RootPort::change(STATUS, PRESENT & off, PRESENT & on, cx);
    }
}

impl Function for RootPort {
    const NAME: &'static str = "pcie-root-port";
    type Setup = Setup;
    type State = RootPortState;
    // Whether there is something in the slot.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "behind", kind: "number", about: "the number of the bus behind, that its board gives" },
        Opt { name: "port", kind: "number", about: "the number of the port in its link" },
        Opt { name: "slot", kind: "number", about: "the number of the slot, for people" },
        Opt { name: "hotplug", kind: "yes", about: "the guest is told of what is plugged (on)" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let slot = options.fitting("slot")?.unwrap_or(0);
        if slot > 0x1fff {
            return Err(Refused::new(format!("slot={slot}: up to 8191")));
        }
        Ok(Setup { behind: Bus::new(options.fitting("behind")?.unwrap_or(1))?, port: options.fitting("port")?.unwrap_or(0), slot, plugs: options.yes("hotplug")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.behind == Bus::ROOT {
            return Err(Refused::new("the first bus is behind no port"));
        }
        Ok(RootPort { setup, s: RootPortState { pins: [0; 4], there: false, button: false, asks: false, runs: false } })
    }
    fn about(&self, _: &Seat) -> About {
        let (msix, bar) = Cap::msix_alone(0, 1);
        let msix = match msix {
            Cap::Msix { count, table, pending, .. } => Cap::Msix { at: Some(0x48), count, table, pending },
            other => other,
        };
        // The registers from the third byte of the capability on.
        let (mut bytes, mut mask, mut clears) = (vec![0; 58], vec![0; 58], vec![0; 58]);
        let put = |to: &mut Vec<u8>, at: usize, value: u32, len: usize| to[at - 2..at - 2 + len].copy_from_slice(&value.to_le_bytes()[..len]);
        let slot = 0x0002_007b & if self.setup.plugs { u32::MAX } else { !0x60 };
        for (at, value) in [(0x04, 0x8020), (0x0c, 0x0030_0604 | u32::from(self.setup.port) << 24), (0x14, slot | u32::from(self.setup.slot) << 19), (0x24, 0x0030_0020), (0x2c, 0x1e)] {
            put(&mut bytes, at, value, 4);
        }
        for (at, value) in [(0x02, 0x0142), (0x12, 0x204), (0x18, 0x07c0), (0x30, 4)] {
            put(&mut bytes, at, value, 2);
        }
        for (at, bits) in [(0x08, 0x000f), (0x18, 0x07f9), (0x1c, 7), (0x28, 0x8020)] {
            put(&mut mask, at, bits, 2);
        }
        for (at, bits) in [(0x0a, 0x000f), (0x1a, 0x0019)] {
            put(&mut clears, at, bits, 2);
        }
        let mut errors = Extended { id: 1, version: 2, at: 0x100, bytes: vec![0; 68], mask: vec![0; 68], clears: vec![0; 68] };
        for (at, value, can, clears) in [
            (0x04, 0, 0, 0x03ff_f030),
            (0x08, 0x0240_0000, 0x03ff_f030, 0),
            (0x0c, 0x0046_2030, 0x03ff_f030, 0),
            (0x10, 0, 0, 0xf1c1),
            (0x14, 0xe000, 0xf1c1, 0),
            (0x18, 0x2a0, 0x540, 0),
            (0x2c, 0, 7, 0),
            (0x30, 0, 0, 0x7f),
        ] {
            for (to, value) in [(&mut errors.bytes, value), (&mut errors.mask, can), (&mut errors.clears, clears)] {
                to[at - 4..at].copy_from_slice(&u32::to_le_bytes(value));
            }
        }
        let access = Extended { id: 0x0d, version: 1, at: 0x148, bytes: vec![0x5f, 0, 0, 0], mask: vec![0, 0, 0x5f, 0], clears: vec![] };
        About {
            vendor: 0x1b36,
            device: 0x000c,
            class: 0x06_04_00,
            pin: Some(0),
            express: true,
            bridge: true,
            bars: vec![bar],
            caps: vec![Cap::Plain { id: cap::SUBSYSTEM, at: Some(0x40), bytes: vec![0, 0, 0x36, 0x1b, 0, 0], mask: vec![], clears: vec![] }, msix, Cap::Plain { id: cap::EXPRESS, at: Some(EXPRESS as u8), bytes, mask, clears }],
            extended: vec![errors, access],
            areas: vec![bridge::nobody()],
            lines_in: vec![Lines { name: "pins", first: 0, count: bridge::PINS }, Lines { name: "there", first: THERE, count: 1 }, Lines { name: "button", first: ASKED, count: 1 }],
            lines_out: vec![
                bridge::pins_out(0),
                Lines { name: "bus-off", first: BUS_OFF, count: 1 },
                Lines { name: "bus-reset", first: BUS_RESET, count: 1 },
                Lines { name: "ejected", first: EJECTED, count: 1 },
            ],
            // Of PCI Express, the latency behind cannot be written.
            mask: vec![(crate::regs::bridge::LATENCY as u16, vec![0]), (crate::regs::bridge::CONTROL as u16, vec![0x5f, 0])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut RootPortState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        bridge::show(self.setup.behind, 0, cx);
        self.lines(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let there = self.s.there;
        self.s = RootPortState { asks: false, runs: self.s.runs || why == Reset::On, pins: [0; 4], there, button: self.s.button };
        self.present(there, cx);
        if there {
            RootPort::change(CONTROL, POWER_OFF, 0, cx);
        }
        // Those behind begin again with it.
        cx.set(BUS_RESET, true);
        self.resume(cx);
    }

    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        // Of nobody.
        u64::MAX
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        match line {
            THERE if high != self.s.there => {
                self.s.there = high;
                let was = word(cx.config(), STATUS) & PRESENT != 0;
                self.present(high, cx);
                if !self.s.runs {
                    RootPort::change(CONTROL, POWER_OFF, if high { 0 } else { POWER_OFF }, cx);
                } else if was != high {
                    RootPort::change(STATUS, 0, CHANGED | if high { BUTTON } else { 0 }, cx);
                }
                self.tell(cx);
            }
            ASKED => {
                if high && !self.s.button {
                    RootPort::change(STATUS, 0, BUTTON, cx);
                }
                self.s.button = high;
                self.tell(cx);
            }
            THERE => {}
            _ => {
                bridge::line(&mut self.s.pins, line, high);
                bridge::pins(&self.s.pins, 0, cx);
            }
        }
    }
    fn mask(&self, at: usize, mask: u8, config: &[u8]) -> u8 {
        // What the slot has not cannot be asked for.
        if at == CONTROL && long(config, SLOT) & 0x40 == 0 { mask & !(HEARS as u8) } else { mask }
    }
    fn written(&mut self, at: usize, old: &[u8], new: &[u8], cx: &mut Cx) {
        if bridge::moves(at, new.len()) {
            bridge::show(self.setup.behind, 0, cx);
        }
        let byte = |bytes: &[u8], n: usize| n.checked_sub(at).and_then(|n| bytes.get(n)).copied();
        if let (Some(old), Some(new)) = (byte(old, CONTROL + 1), byte(new, CONTROL + 1)) {
            if new & (LOCK >> 8) as u8 != 0 {
                let now = word(cx.config(), STATUS) ^ LOCKED;
                cx.set_config(STATUS, &now.to_le_bytes());
            }
            let off = |high: u8| u16::from(high) << 8 & (POWER_OFF | LIGHT) == POWER_OFF | LIGHT;
            // The guest let it go: it turned off its power and its light, and one of both was on.
            if off(new) && !off(old) && word(cx.config(), STATUS) & PRESENT != 0 {
                self.present(false, cx);
                RootPort::change(STATUS, 0, CHANGED, cx);
                cx.send(EJECTED, 0, 0);
            }
        }
        if byte(new, CONTROL).is_some() || byte(new, CONTROL + 1).is_some() {
            // An order to the slot is done at once.
            RootPort::change(STATUS, 0, DONE, cx);
        }
        self.tell(cx);
    }
}

/// How a port is, for whoever wants to take out what is behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    /// It is off already: it can go at once.
    Off,
    /// The guest is busy with it: its light blinks.
    Busy,
    Locked,
    /// It is in use: the guest has to be asked.
    On,
}
/// From the control and the status of the slot, which are at `SLOT_AT` in the configuration.
pub fn slot(registers: u32) -> Slot {
    let (control, status) = (registers as u16, (registers >> 16) as u16);
    if status & LOCKED != 0 {
        Slot::Locked
    } else if control & LIGHT == 2 << 8 {
        Slot::Busy
    } else if control & (LIGHT | POWER_OFF) == LIGHT | POWER_OFF {
        Slot::Off
    } else {
        Slot::On
    }
}
pub const SLOT_AT: u64 = CONTROL as u64;
/// The kind of bus that is behind.
pub const LINK_BEHIND: Link = Link::Port;
