// Spec: docs/engine-specs/ppc-amiga.md
//! What the bridge MV64361 of Marvell has at the place 0 of each of its two buses. The registers are in `mv64361`.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is in its bus: device times 4 plus pin |
//! | `wires`, that leave | The four wires that they go to |
use crate::host::{UNDER, raised};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pci<Mv64361Bridge>>();

state! {
    pub struct Mv64361BridgeState: "mv64361-bridge", version 1 {
        pins: [u32; 4],
    }
}

/// All ones, where there is no function.
const NOBODY: u16 = 0;

pub struct Mv64361Bridge(Mv64361BridgeState);

impl Mv64361Bridge {
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.0.pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
        (0..4).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
}

impl Function for Mv64361Bridge {
    const NAME: &'static str = "mv64361-pcibridge";
    type Setup = ();
    type State = Mv64361BridgeState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Mv64361Bridge(Mv64361BridgeState { pins: [0; 4] }))
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x11ab,
            device: 0x6460,
            class: 0x06_00_00,
            areas: vec![Area::new("pci-nobody", 256 << 20)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "wires", first: 0, count: 4 }],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Mv64361BridgeState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((cx.seat().bus.config(), 0)));
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0.pins = [0; 4];
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        u64::MAX
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.0.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        self.lines(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bus, Link};

    fn seat() -> Seat {
        Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<Mv64361Bridge>>(&(seat(), ()));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<Mv64361Bridge>>(&(seat(), ()), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn each_pin_in_its_wire() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("bridge", Made::of::<Pci<Mv64361Bridge>>((seat(), ())).unwrap()).unwrap();
        machine.reset_all(Reset::On);
        for (device, pin, wire) in [(12, 0, 0), (1, 0, 1), (2, 3, 1), (31, 3, 2)] {
            machine.set_line(&slot, device * 4 + pin, true);
            assert_eq!(slot.holds().0[..4], (0..4).map(|n| n == wire).collect::<Vec<_>>());
            machine.set_line(&slot, device * 4 + pin, false);
        }
        assert_eq!(slot.holds().0[..4], [false; 4]);
    }
}
