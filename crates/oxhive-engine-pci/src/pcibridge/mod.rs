// Spec: docs/engine-specs/pcie.md
// Public: PCI-to-PCI Bridge Architecture Specification 1.2, PCI-SIG, June 2003
//! A bridge to another PCI bus with 32 places, `pci-bridge`. The same for a place of PCI Express is in `pciepcibridge`, and that of a chip of Intel, that
//! plugs nothing, in `i82801b11`.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of those behind, device times 4 plus pin |
//! | `there` | One for each place behind: high while there is a device in it, with its function 0 |
//! | `button` | The same: when one goes up, the guest is asked to let that device go |
//! | `behind`, that leave | The pins of those behind, for its own place in the bus before |
//! | `bus-reset` | For the `pci-reset` of each function behind |
//! | `ejected` | A message, with the place as `at`: the guest let that device go, and it can be taken out |
//!
//! With `shpc=off` nothing is plugged by the bridge itself. After a reset the number of its chassis and what was chosen in the capability of plugging begin again; in QEMU they stay as the guest left them.
use crate::reserve::Reserve;
use crate::shpc::{self, Shpc};
use crate::{About, Bar, Bus, Cap, Cx, Function, Pci, Seat, Wide};
use crate::{bridge, regs};
use oxhive_engine_base::{Area, Kind, Lines, Opt, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<PciBridge>>();

state! {
    pub struct PciBridgeState: "pci-bridge", version 2 {
        /// Which pins of those behind are high.
        pins: [u32; 4],
        /// In which places there is a device, and the level of the lines that ask for them.
        there: u32 => since 2 else 0,
        button: u32 => since 2 else 0,
        /// The machine has been turned on: what changes from then on is told to the guest.
        runs: bool => since 2 else true,
        /// Without a controller, one that nobody sees.
        shpc: Shpc => since 2 else Shpc::new(0),
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub behind: Bus,
    /// Its number for people, not 0. That of PCI Express has none.
    pub chassis: u8,
    /// It has the controller of plugging.
    pub shpc: bool,
    pub msi: bool,
    /// ACPI tells the guest what is plugged, and the controller says nothing.
    pub quiet: bool,
    pub reserve: Option<Reserve>,
}

const BEHIND: Opt = Opt { name: "behind", kind: "number", about: "the number of the bus behind, that its board gives" };
const CHASSIS: Opt = Opt { name: "chassis_nr", kind: "number", about: "the number of the bridge, for people: not 0, and of no other" };
const SHPC: Opt = Opt { name: "shpc", kind: "yes", about: "it has its own controller of plugging (on)" };
const MSI: Opt = Opt { name: "msi", kind: "yes", about: "its controller can interrupt with a message (on)" };
const QUIET: Opt = Opt { name: "quiet", kind: "yes", about: "what is plugged is told by ACPI, and not by the bridge" };

/// Which one it is.
pub const PLAIN: usize = 0;
pub const FROM_EXPRESS: usize = 1;
pub const I82801B11: usize = 2;

pub struct PciBridge<const M: usize = PLAIN> {
    setup: Setup,
    s: PciBridgeState,
}

const THERE: u16 = bridge::PINS;
const BUTTON: u16 = THERE + 32;

const BUS_RESET: u16 = 4;
const EJECTED: u16 = 5;

impl<const M: usize> PciBridge<M> {
    /// The area of nobody goes after that of the controller.
    fn nobody(&self) -> u16 {
        self.setup.shpc.into()
    }
    fn lines(&self, cx: &mut Cx) {
        bridge::pins(&self.s.pins, 0, cx);
        cx.set(BUS_RESET, bridge::resets(cx));
        if self.setup.shpc {
            self.s.shpc.tell(None, cx);
        }
    }
    fn eject(&self, gone: u32, cx: &mut Cx) {
        for device in (1..32).filter(|d| gone >> d & 1 != 0) {
            cx.send(EJECTED, device, 0);
        }
    }
}

impl<const M: usize> Function for PciBridge<M> {
    const NAME: &'static str = ["pci-bridge", "pcie-pci-bridge", "i82801b11-bridge"][M];
    type Setup = Setup;
    type State = PciBridgeState;
    // What there is in its places.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = match M {
        PLAIN => &[BEHIND, CHASSIS, SHPC, MSI, QUIET, Reserve::OPTIONS[0], Reserve::OPTIONS[1], Reserve::OPTIONS[2], Reserve::OPTIONS[3], Reserve::OPTIONS[4]],
        FROM_EXPRESS => &[BEHIND, MSI, QUIET],
        _ => &[BEHIND],
    };
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup {
            behind: Bus::new(options.fitting("behind")?.unwrap_or(1))?,
            chassis: options.fitting("chassis_nr")?.unwrap_or(0),
            shpc: M != I82801B11 && options.yes("shpc")?.unwrap_or(true),
            msi: options.text("msi") == Some("auto") || options.yes("msi")?.unwrap_or(true),
            quiet: options.yes("quiet")?.unwrap_or(false),
            reserve: Reserve::read(options)?,
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.behind == Bus::ROOT {
            return Err(Refused::new("the first bus is behind no bridge"));
        }
        if M == FROM_EXPRESS && !setup.shpc {
            return Err(Refused::new("pcie-pci-bridge always has its controller of plugging"));
        }
        if M == PLAIN && setup.chassis == 0 {
            return Err(Refused::new("Bridge chassis not specified. Each bridge is required to be assigned a unique chassis id > 0."));
        }
        Ok(PciBridge { setup, s: PciBridgeState { pins: [0; 4], there: 0, button: 0, runs: false, shpc: Shpc::new(0) } })
    }
    fn about(&self, _: &Seat) -> About {
        let express = M == FROM_EXPRESS;
        let mut caps = Vec::new();
        let plain = |id, at, bytes: Vec<u8>, mask, clears| Cap::Plain { id, at: Some(at), bytes, mask, clears };
        if self.setup.shpc {
            // Which register, and its word.
            caps.push(plain(0x0c, shpc::CAP as u8, vec![0; 6], vec![0xff, 0, 0xff, 0xff, 0xff, 0xff], vec![]));
        }
        if express {
            // From its third byte: a bridge from PCI Express to PCI.
            let (mut bytes, mut mask, mut clears) = (vec![0; 58], vec![0; 58], vec![0; 58]);
            let put = |to: &mut Vec<u8>, at: usize, value: u32| to[at - 2..at + 2].copy_from_slice(&value.to_le_bytes());
            for (at, value) in [(0x04, 0x8020), (0x0c, 0x411), (0x10, 0x0011_0000), (0x24, 0x0030_0020)] {
                put(&mut bytes, at, value);
            }
            bytes[0] = 0x72;
            put(&mut mask, 0x08, 0x000f);
            put(&mut mask, 0x28, 0x8020);
            put(&mut clears, 0x08, 0x000f_0000);
            caps.push(plain(regs::cap::EXPRESS, 0x48, bytes, mask, clears));
            // Always awake.
            caps.push(plain(1, 0x84, vec![3, 0, 0, 0, 0, 0], vec![], vec![]));
        } else if M == I82801B11 {
            caps.push(plain(regs::cap::SUBSYSTEM, 0x50, vec![0; 6], vec![], vec![]));
        } else {
            // The first one of its chassis, without slots of its own.
            caps.push(plain(4, if self.setup.shpc { 0x48 } else { 0x40 }, vec![0x20, self.setup.chassis], vec![0, 0xff], vec![]));
        }
        if self.setup.shpc && self.setup.msi {
            caps.push(Cap::Msi { at: Some(if express { 0x8c } else { 0x4c }), count: 1, wide: true, masks: true });
        }
        caps.extend(self.setup.reserve.as_ref().map(Reserve::cap));
        // Both buses go at 66 MHz and take one thing after another.
        let begin = vec![(regs::STATUS as u16, vec![0xb0]), (regs::bridge::STATUS as u16, vec![0xa0])];
        let (vendor, device, revision, class) = [(0x1b36, 0x0001, 0, 0x06_04_00), (0x1b36, 0x000e, 0, 0x06_04_00), (0x8086, 0x244e, 0x92, 0x06_04_01)][M];
        let each = |name, first| Lines { name, first, count: 32 };
        About {
            vendor,
            device,
            revision,
            class,
            pin: self.setup.shpc.then_some(0),
            express,
            bridge: true,
            bars: if self.setup.shpc { vec![Bar::new(0, Wide::Memory64, Area::new("shpc-mmio", shpc::LEN))] } else { vec![] },
            caps,
            extended: if express { vec![bridge::errors(false, false)] } else { vec![] },
            begin,
            areas: vec![bridge::nobody()],
            lines_in: vec![Lines { name: "pins", first: 0, count: bridge::PINS }, each("there", THERE), each("button", BUTTON)],
            lines_out: vec![bridge::pins_out(0), Lines { name: "bus-reset", first: BUS_RESET, count: 1 }, Lines { name: "ejected", first: EJECTED, count: 1 }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut PciBridgeState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        bridge::show(self.setup.behind, self.nobody(), cx);
        self.lines(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        let there = self.s.there;
        self.s = PciBridgeState { pins: [0; 4], there, button: self.s.button, runs: self.s.runs || why == Reset::On, shpc: Shpc::new(there) };
        // Those behind begin again with it.
        cx.set(BUS_RESET, true);
        self.resume(cx);
    }
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        // Of nobody, all ones.
        if place.area == self.nobody() { u64::MAX } else { self.s.shpc.read(place.at, size) }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area != self.nobody() {
            let before = self.s.shpc.clone();
            let gone = self.s.shpc.write(place.at, size, value);
            self.s.shpc.tell(Some(&before), cx);
            self.eject(gone, cx);
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line < THERE {
            bridge::line(&mut self.s.pins, line, high);
            return bridge::pins(&self.s.pins, 0, cx);
        }
        let device = (line - THERE) % 32;
        let word = if line < BUTTON { &mut self.s.there } else { &mut self.s.button };
        let was = *word >> device & 1 != 0;
        *word = *word & !(1 << device) | u32::from(high) << device;
        if was == high || !self.setup.shpc {
            return;
        }
        let before = self.s.shpc.clone();
        if line < BUTTON {
            self.s.shpc.there(device, high, self.s.runs && !self.setup.quiet);
        } else if high && self.s.shpc.asked(device, cx) {
            self.eject(1 << device, cx);
        }
        self.s.shpc.tell(Some(&before), cx);
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if bridge::moves(at, len) {
            bridge::show(self.setup.behind, self.nobody(), cx);
            self.lines(cx);
        }
    }
    fn written(&mut self, at: usize, _: &[u8], new: &[u8], cx: &mut Cx) {
        if self.setup.shpc && Shpc::touched(at, new.len()) {
            let before = self.s.shpc.clone();
            let gone = self.s.shpc.through(at, new, cx);
            self.s.shpc.tell(Some(&before), cx);
            self.eject(gone, cx);
        }
    }
}
