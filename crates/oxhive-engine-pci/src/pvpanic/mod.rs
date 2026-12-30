// Spec: docs/engine-specs/pvpanic.md
// Public: PVPANIC DEVICE, in the specifications of QEMU
//! `pvpanic` as a card of PCI: how a guest says that it has crashed, where there are no ports.
use crate::{About, Bar, Cx, Function, Pci, Seat, Wide};
use oxhive_engine_base::*;
use oxhive_engine_chips::pvpanic::{EVENTS, events, looked, said};

pub static KIND: Kind = Kind::of::<Pci<Pvpanic>>();

state! {
    /// It remembers nothing.
    pub struct PvpanicState: "pvpanic-pci", version 1 {}
}

pub struct Pvpanic {
    events: u8,
    s: PvpanicState,
}

impl Function for Pvpanic {
    const NAME: &'static str = "pvpanic-pci";
    type Setup = u8;
    type State = PvpanicState;

    const OPTIONS: &'static [Opt] = &[EVENTS];
    fn setup(options: &Options) -> Result<u8, Refused> {
        events(options)
    }
    fn new(events: u8) -> Result<Self, Refused> {
        Ok(Pvpanic { events: looked(events)?, s: PvpanicState {} })
    }
    fn about(&self, _: &Seat) -> About {
        // Two bytes that are the same one.
        let area = Area::new("pvpanic", 2).works(Size::One, Size::One);
        About { vendor: 0x1b36, device: 0x0011, revision: 1, class: 0x08_80_00, bars: vec![Bar::new(0, Wide::Memory, area)], ..About::default() }
    }
    fn state(&mut self) -> &mut PvpanicState {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.events.into()
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        if let Some(what) = said(self.events, value as u8) {
            cx.tell(what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bus, regs, sample::SEAT};
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<Pvpanic>>(&(SEAT, 7));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<Pvpanic>>(&(SEAT, 7), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_is_heard_where_the_guest_puts_it() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        machine.add("p", KIND.make(&Options(vec![("addr".into(), "3".into())])).unwrap()).unwrap();
        machine.reset_all(Reset::On);
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
        let mut door = machine.door();
        door.write(Bus::ROOT.config(), 3 << 15 | regs::BARS as u64, &0xe000_0000_u32.to_le_bytes());
        door.write(Bus::ROOT.config(), 3 << 15 | regs::COMMAND as u64, &[2]);
        let mut both = [0; 2];
        door.read(Space::MEMORY, 0xe000_0000, &mut both);
        assert_eq!(both, [7, 7]);
        door.write(Space::MEMORY, 0xe000_0000, &[1]);
        door.write(Space::MEMORY, 0xe000_0001, &[4]);
        assert_eq!(*told.lock().unwrap(), [Tell::Crashed { loaded: false }, Tell::Down]);
    }
}
