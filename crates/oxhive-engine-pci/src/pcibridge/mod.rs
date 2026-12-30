// Spec: docs/engine-specs/pcie.md
// Public: PCI-to-PCI Bridge Architecture Specification 1.2, PCI-SIG, June 2003
//! A bridge to another PCI bus with 32 places, `pci-bridge`. Its lines are those of `rootport` that are of the bus and not of the slot. What is behind is put before the machine begins: the controller of plugging of
//! those bridges (`shpc`) is not there.
use crate::{bridge, regs};
use crate::{About, Bus, Cap, Cx, Function, Pci, Seat};
use oxhive_engine_base::{Kind, Lines, Opt, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<PciBridge>>();

state! {
    pub struct PciBridgeState: "pci-bridge", version 1 {
        /// Which pins of those behind are high.
        pins: [u32; 4],
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub behind: Bus,
    /// Its number for people, not 0.
    pub chassis: u8,
}

pub struct PciBridge {
    setup: Setup,
    s: PciBridgeState,
}

const BUS_RESET: u16 = 4;

impl PciBridge {
    fn lines(&self, cx: &mut Cx) {
        bridge::pins(&self.s.pins, 0, cx);
        cx.set(BUS_RESET, bridge::resets(cx));
    }
}

impl Function for PciBridge {
    const NAME: &'static str = "pci-bridge";
    type Setup = Setup;
    type State = PciBridgeState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "behind", kind: "number", about: "the number of the bus behind, that its board gives" },
        Opt { name: "chassis_nr", kind: "number", about: "the number of the bridge, for people: not 0, and of no other" },
        Opt { name: "shpc", kind: "yes", about: "its controller of plugging: only off" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        if options.yes("shpc")? != Some(false) {
            return Err(Refused::new("pci-bridge: its controller of plugging is not there yet: say shpc=off"));
        }
        Ok(Setup { behind: Bus::new(options.fitting("behind")?.unwrap_or(1))?, chassis: options.fitting("chassis_nr")?.unwrap_or(0) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.behind == Bus::ROOT {
            return Err(Refused::new("the first bus is behind no bridge"));
        }
        if setup.chassis == 0 {
            return Err(Refused::new("Bridge chassis not specified. Each bridge is required to be assigned a unique chassis id > 0."));
        }
        Ok(PciBridge { setup, s: PciBridgeState { pins: [0; 4] } })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1b36,
            device: 0x0001,
            class: 0x06_04_00,
            bridge: true,
            // The first one of its chassis, without slots. The guest can give it another number until the reset; in QEMU that number stays.
            caps: vec![Cap::Plain { id: 4, at: Some(0x40), bytes: vec![0x20, self.setup.chassis], mask: vec![0, 0xff], clears: vec![] }],
            // Both buses go at 66 MHz and take one thing after another.
            begin: vec![(regs::STATUS as u16, vec![0xb0]), (regs::bridge::STATUS as u16, vec![0xa0])],
            areas: vec![bridge::nobody()],
            lines_in: vec![Lines { name: "pins", first: 0, count: bridge::PINS }],
            lines_out: vec![bridge::pins_out(0), Lines { name: "bus-reset", first: BUS_RESET, count: 1 }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut PciBridgeState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        bridge::show(self.setup.behind, 0, cx);
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = PciBridgeState { pins: [0; 4] };
        // Those behind begin again with it.
        cx.set(BUS_RESET, true);
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        // Of nobody.
        u64::MAX
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        bridge::line(&mut self.s.pins, line, high);
        bridge::pins(&self.s.pins, 0, cx);
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if bridge::moves(at, len) {
            bridge::show(self.setup.behind, 0, cx);
            self.lines(cx);
        }
    }
}
