// Spec: docs/engine-specs/pcie.md
// Public: PCI Express Base Specification 5.0, PCI-SIG, May 2019, 6.7 and 7.5.3
//! A port of PCI Express, `pcie-root-port`: a bus with room for one device, that can be put and taken out while the machine runs. The other ports are the same with other numbers: that of a chip of Intel in `ioh3420`, and those of a
//! switch in `x3130` (towards the machine) and `xio3130` (towards a device).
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
use crate::regs::{self, cap, word};
use crate::reserve::Reserve;
use crate::{About, Bus, Cap, Cx, Extended, Function, Pci, Seat};
use oxhive_engine_base::{Kind, Lines, Opt, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<RootPort>>();

/// What is not equal in all the ports.
struct Model {
    name: &'static str,
    ids: (u16, u16, u8),
    /// The kind of port, as its capability says it.
    kind: u16,
    /// Where that capability is.
    at: usize,
}
pub const ROOT: usize = 0;
pub const IOH: usize = 1;
pub const DOWN: usize = 2;
pub const UP: usize = 3;
const MODELS: [Model; 4] = [
    Model { name: "pcie-root-port", ids: (0x1b36, 0x000c, 0), kind: 4, at: 0x54 },
    Model { name: "ioh3420", ids: (0x8086, 0x3420, 2), kind: 4, at: 0x90 },
    Model { name: "xio3130-downstream", ids: (0x104c, 0x8233, 1), kind: 6, at: 0x90 },
    Model { name: "x3130-upstream", ids: (0x104c, 0x8232, 2), kind: 5, at: 0x90 },
];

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
    /// ACPI tells the guest what is put behind, and the port says nothing: it only turns on its power.
    pub quiet: bool,
    /// The guest can take the power away from the slot.
    pub power: bool,
    /// It says what it separates.
    pub acs: bool,
    /// Its log keeps more than one error.
    pub several: bool,
    /// As the standard numbers them: 1 is 2.5 GT/s, and 4 is 16.
    pub speed: u8,
    /// How many lanes.
    pub width: u8,
    pub reserve: Option<Reserve>,
}
impl Default for Setup {
    fn default() -> Setup {
        Setup { behind: Bus::ROOT, port: 0, slot: 0, plugs: true, quiet: false, power: true, acs: true, several: true, speed: 4, width: 32, reserve: None }
    }
}

pub struct RootPort<const M: usize = ROOT> {
    setup: Setup,
    s: RootPortState,
}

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

impl<const M: usize> RootPort<M> {
    const EXPRESS: usize = MODELS[M].at;
    const LINK: usize = Self::EXPRESS + 0x12;
    const CONTROL: usize = Self::EXPRESS + 0x18;
    const STATUS: usize = Self::EXPRESS + 0x1a;
    const IS_ROOT: bool = MODELS[M].kind == 4;

    fn change(at: usize, off: u16, on: u16, cx: &mut Cx) {
        let now = word(cx.config(), at) & !off | on;
        cx.set_config(at, &now.to_le_bytes());
    }
    /// The interrupt of the slot, and whether those behind are seen.
    fn tell(&mut self, cx: &mut Cx) {
        let (control, status) = (word(cx.config(), Self::CONTROL), word(cx.config(), Self::STATUS));
        let asks = control & HEARS != 0 && control & status & (BUTTON | CHANGED | DONE) != 0;
        if asks && !self.s.asks {
            cx.message(0);
        }
        self.s.asks = asks;
        self.lines(cx);
    }
    fn lines(&self, cx: &mut Cx) {
        bridge::pins(&self.s.pins, 0, cx);
        cx.set(BUS_RESET, bridge::resets(cx));
        if M == UP {
            return;
        }
        cx.pin(self.s.asks);
        let (control, status) = (word(cx.config(), Self::CONTROL), word(cx.config(), Self::STATUS));
        cx.set(BUS_OFF, status & PRESENT == 0 || control & POWER_OFF != 0);
    }
    /// Its own speed and width, while there is nothing behind.
    fn link(&self) -> u16 {
        u16::from(self.setup.width) << 4 | u16::from(self.setup.speed)
    }
    /// The bit that takes the power away, if it has it.
    fn power_off(&self) -> u16 {
        if self.setup.power { POWER_OFF } else { 0 }
    }
    fn present(&self, yes: bool, cx: &mut Cx) {
        let (on, off) = if yes { (u16::MAX, 0) } else { (0, u16::MAX) };
        // With a device the link is as wide and quick as that one: one lane at 2.5 GT/s.
        Self::change(Self::LINK, 0xffff, if yes { LINK_UP | 0x11 } else { self.link() }, cx);
        Self::change(Self::STATUS, PRESENT & off, PRESENT & on, cx);
    }
}

impl<const M: usize> Function for RootPort<M> {
    const NAME: &'static str = MODELS[M].name;
    type Setup = Setup;
    type State = RootPortState;
    // Whether there is something in the slot.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = match M {
        ROOT => &{
            let [a, b, c, d, e, f, g, h, i] = SLOT;
            let [r0, r1, r2, r3, r4] = Reserve::OPTIONS;
            [
                BEHIND, a, b, c, d, e, f, g, h, i, r0, r1, r2, r3, r4,
                Opt { name: "x-speed", kind: "text", about: "2_5, 5, 8 or 16 GT/s (16)" },
                Opt { name: "x-width", kind: "number", about: "how many lanes: 1, 2, 4, 8, 12, 16 or 32 (32)" },
                Opt { name: "x-migrate-msix", kind: "yes", about: "taken as it comes: what is kept of it always has its messages" },
            ]
        },
        UP => &[BEHIND],
        _ => &{
            let [a, b, c, d, e, f, g, h, i] = SLOT;
            [BEHIND, a, b, c, d, e, f, g, h, i]
        },
    };
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let (own, behind) = (Setup::default(), Bus::new(options.fitting("behind")?.unwrap_or(1))?);
        let least = Setup { behind, speed: 1, width: 1, acs: false, ..own.clone() };
        if M == UP {
            return Ok(least);
        }
        let slot = options.fitting("slot")?.unwrap_or(0);
        if slot > 0x1fff {
            return Err(Refused::new(format!("slot={slot}: up to 8191")));
        }
        options.fitting::<u8>("chassis")?;
        let log = options.fitting::<u16>("aer_log_max")?.unwrap_or(8);
        if log > 128 {
            return Err(Refused::new(format!("Invalid aer_log_max {log}. The max number of aer log is 128")));
        }
        let slot = Setup {
            port: options.fitting("port")?.unwrap_or(0),
            slot,
            plugs: options.yes("hotplug")?.unwrap_or(true),
            quiet: options.yes("quiet")?.unwrap_or(false),
            power: options.yes("power_controller_present")?.unwrap_or(true),
            several: log > 0,
            ..least
        };
        if M != ROOT {
            return Ok(slot);
        }
        let speed = match options.text("x-speed") {
            None | Some("16") => 4,
            Some("2_5") => 1,
            Some("5") => 2,
            Some("8") => 3,
            Some(other) => return Err(Refused::new(format!("x-speed={other}: it is 2_5, 5, 8 or 16"))),
        };
        let width = options.fitting("x-width")?.unwrap_or(own.width);
        if !matches!(width, 1 | 2 | 4 | 8 | 12 | 16 | 32) {
            return Err(Refused::new(format!("x-width={width}: it is 1, 2, 4, 8, 12, 16 or 32")));
        }
        options.yes("x-migrate-msix")?;
        Ok(Setup { acs: !options.yes("disable-acs")?.unwrap_or(false), speed, width, reserve: Reserve::read(options)?, ..slot })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.behind == Bus::ROOT {
            return Err(Refused::new("the first bus is behind no port"));
        }
        Ok(RootPort { setup, s: RootPortState { pins: [0; 4], there: false, button: false, asks: false, runs: false } })
    }
    fn about(&self, _: &Seat) -> About {
        let (model, up) = (&MODELS[M], M == UP);
        // The registers from the third byte of the capability on.
        let (mut bytes, mut mask, mut clears) = (vec![0; 58], vec![0; 58], vec![0; 58]);
        let put = |to: &mut Vec<u8>, at: usize, value: u32, len: usize| to[at - 2..at - 2 + len].copy_from_slice(&value.to_le_bytes()[..len]);
        // One quicker than 2.5 GT/s says whether its link is up, and one with something to lose tells when it goes slower. That of a port down says neither lanes nor speed, as in QEMU.
        let quick = if self.setup.speed > 1 { 0x0030_0000 } else if self.setup.width > 1 { 0x0020_0000 } else { 0 };
        let link = 0x0400 | quick | if M == DOWN { 0 } else { u32::from(self.link()) } | u32::from(self.setup.port) << 24;
        let resets = !Self::IS_ROOT;
        put(&mut bytes, 0x02, u32::from(2 | model.kind << 4 | if up { 0 } else { 0x100 }), 2);
        put(&mut bytes, 0x04, 0x8020 | if resets { 1 << 28 } else { 0 }, 4);
        put(&mut mask, 0x08, 0x000f | if resets { 0x8000 } else { 0 }, 2);
        put(&mut clears, 0x0a, 0x000f, 2);
        put(&mut bytes, 0x0c, link, 4);
        put(&mut bytes, 0x12, self.link().into(), 2);
        if !up {
            let slot = 0x0002_007b & if self.setup.plugs { u32::MAX } else { !0x60 } & if self.setup.power { u32::MAX } else { !2 };
            put(&mut bytes, 0x14, slot | u32::from(self.setup.slot) << 19, 4);
            put(&mut bytes, 0x18, 0x03c0 | u32::from(self.power_off()), 2);
            put(&mut mask, 0x18, 0x03f9 | u32::from(self.power_off()), 2);
            put(&mut clears, 0x1a, 0x0019, 2);
        }
        if Self::IS_ROOT {
            put(&mut mask, 0x1c, 7, 2);
        }
        let forwards = if up { 0 } else { 0x20 };
        put(&mut bytes, 0x24, 0x0030_0000 | forwards, 4);
        put(&mut mask, 0x28, 0x8000 | forwards, 2);
        if self.setup.speed > 1 {
            // The list of speeds is only of one quicker than 5 GT/s.
            if self.setup.speed > 2 {
                put(&mut bytes, 0x2c, (2 << self.setup.speed) - 2, 4);
            }
            put(&mut bytes, 0x30, self.setup.speed.into(), 2);
        }
        let subsystem = |at, vendor: u16| {
            let [low, high] = vendor.to_le_bytes();
            Cap::Plain { id: cap::SUBSYSTEM, at: Some(at), bytes: vec![0, 0, low, high, 0, 0], mask: vec![], clears: vec![] }
        };
        let express = Cap::Plain { id: cap::EXPRESS, at: Some(model.at as u8), bytes, mask, clears };
        let (mut bars, mut extended) = (vec![], vec![bridge::errors(Self::IS_ROOT, self.setup.several)]);
        let caps = match M {
            ROOT => {
                let (msix, bar) = Cap::msix_alone(0, 1);
                bars.push(bar);
                let msix = match msix {
                    Cap::Msix { count, table, pending, .. } => Cap::Msix { at: Some(0x48), count, table, pending },
                    other => other,
                };
                [Some(subsystem(0x40, 0x1b36)), Some(msix), Some(express), self.setup.reserve.as_ref().map(Reserve::cap)].into_iter().flatten().collect()
            }
            IOH => vec![subsystem(0x40, 0x8086), Cap::Msi { at: Some(0x60), count: 2, wide: false, masks: true }, express],
            _ => vec![Cap::Msi { at: Some(0x70), count: 1, wide: true, masks: false }, subsystem(0x80, 0), express],
        };
        if self.setup.acs {
            extended.push(Extended { id: 0x0d, version: 1, at: 0x148, bytes: vec![0x5f, 0, 0, 0], mask: vec![0, 0, 0x5f, 0], clears: vec![] });
        }
        let one = |name, first| Lines { name, first, count: 1 };
        let (mut lines_in, mut lines_out) = (vec![Lines { name: "pins", first: 0, count: bridge::PINS }], vec![bridge::pins_out(0), one("bus-reset", BUS_RESET)]);
        if !up {
            lines_in.extend([one("there", THERE), one("button", ASKED)]);
            lines_out.extend([one("bus-off", BUS_OFF), one("ejected", EJECTED)]);
        }
        // Of PCI Express, the latency behind cannot be written. Without ports for those behind, neither can their window.
        let mut allowed = vec![(regs::bridge::LATENCY as u16, vec![0]), (regs::bridge::CONTROL as u16, vec![0x5f, 0])];
        if self.setup.reserve.as_ref().is_some_and(|r| r.ports == Some(0)) {
            allowed.extend([(regs::COMMAND as u16, vec![6]), (regs::bridge::PORTS_BASE as u16, vec![0, 0])]);
        }
        // The windows of a root come closed: they end before they begin.
        let begin = if Self::IS_ROOT { vec![(regs::bridge::PORTS_BASE as u16, vec![0xf0, 0]), (regs::bridge::MEMORY_BASE as u16, vec![0xf0, 0xff, 0, 0, 0xf1, 0xff, 1, 0])] } else { vec![] };
        let (vendor, device, revision) = model.ids;
        About { vendor, device, revision, class: 0x06_04_00, pin: Self::IS_ROOT.then_some(0), express: true, bridge: true, bars, caps, extended, areas: vec![bridge::nobody()], lines_in, lines_out, begin, mask: allowed, ..About::default() }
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
        if M == UP {
            self.s.pins = [0; 4];
            cx.set(BUS_RESET, true);
            return self.resume(cx);
        }
        self.s = RootPortState { asks: false, runs: self.s.runs || why == Reset::On, pins: [0; 4], there, button: self.s.button };
        self.present(there, cx);
        if there {
            Self::change(Self::CONTROL, POWER_OFF, 0, cx);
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
                let was = word(cx.config(), Self::STATUS) & PRESENT != 0;
                self.present(high, cx);
                if !self.s.runs || self.setup.quiet {
                    Self::change(Self::CONTROL, POWER_OFF, if high { 0 } else { self.power_off() }, cx);
                } else if was != high {
                    Self::change(Self::STATUS, 0, CHANGED | if high { BUTTON } else { 0 }, cx);
                }
                self.tell(cx);
            }
            ASKED => {
                if high && !self.s.button {
                    Self::change(Self::STATUS, 0, BUTTON, cx);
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
    fn written(&mut self, at: usize, old: &[u8], new: &[u8], cx: &mut Cx) {
        if bridge::moves(at, new.len()) {
            bridge::show(self.setup.behind, 0, cx);
        }
        if M == UP {
            return self.lines(cx);
        }
        let byte = |bytes: &[u8], n: usize| n.checked_sub(at).and_then(|n| bytes.get(n)).copied();
        if let (Some(old), Some(new)) = (byte(old, Self::CONTROL + 1), byte(new, Self::CONTROL + 1)) {
            if new & (LOCK >> 8) as u8 != 0 {
                let now = word(cx.config(), Self::STATUS) ^ LOCKED;
                cx.set_config(Self::STATUS, &now.to_le_bytes());
            }
            let off = |high: u8| u16::from(high) << 8 & (POWER_OFF | LIGHT) == POWER_OFF | LIGHT;
            // The guest let it go: it turned off its power and its light, and one of both was on.
            if off(new) && !off(old) && word(cx.config(), Self::STATUS) & PRESENT != 0 {
                self.present(false, cx);
                Self::change(Self::STATUS, 0, CHANGED, cx);
                cx.send(EJECTED, 0, 0);
            }
        }
        if byte(new, Self::CONTROL).is_some() || byte(new, Self::CONTROL + 1).is_some() {
            // An order to the slot is done at once.
            Self::change(Self::STATUS, 0, DONE, cx);
        }
        self.tell(cx);
    }
}

const BEHIND: Opt = Opt { name: "behind", kind: "number", about: "the number of the bus behind, that its board gives" };
/// Of one with a slot.
const SLOT: [Opt; 9] = [
    Opt { name: "port", kind: "number", about: "the number of the port in its link" },
    Opt { name: "chassis", kind: "number", about: "with `slot`, for people: no other port has the same two" },
    Opt { name: "slot", kind: "number", about: "the number of the slot, for people" },
    Opt { name: "hotplug", kind: "yes", about: "the guest is told of what is plugged (on)" },
    Opt { name: "quiet", kind: "yes", about: "it is told by ACPI, and not by the port" },
    Opt { name: "power_controller_present", kind: "yes", about: "the guest can take the power away from the slot (on)" },
    Opt { name: "aer_log_max", kind: "number", about: "how many errors wait in its log, up to 128 (8)" },
    Opt { name: "disable-acs", kind: "yes", about: "it does not say what it separates. Only that of `pcie-root-port` does" },
    Opt { name: "x-pcie-lnksta-dllla", kind: "yes", about: "taken as it comes: it always says whether its link is up" },
];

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
/// From the control and the status of the slot, which are at `slot_at` in the configuration.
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

/// Where they are in a port with that name.
pub fn slot_at(name: &str) -> Option<u64> {
    MODELS.iter().find(|m| m.name == name && m.kind != 5).map(|m| m.at as u64 + 0x18)
}
