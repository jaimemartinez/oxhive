// Spec: docs/engine-specs/microvm.md
// Public: ACPI 6.5, chapters 4.8.3.7 (the registers of sleep) and 5.6.9 (the device of events)
//! What a machine without the hardware of ACPI has in its place: a register that says what has happened, with an interrupt of its own, and three bytes with which the guest turns it off or starts it again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Ged>();

state! {
    pub struct GedState: "acpi-ged-small", version 1 {
        /// What has happened and nobody has read.
        events: u32,
    }
}

/// The areas.
pub const EVENTS: u16 = 0;
pub const POWER: u16 = 1;

/// The button of the power, among the events.
const BUTTON: u32 = 2;
/// Do it, and the only kind of sleep that there is.
const SLEEP: u8 = 1 << 5;
const OFF: u8 = 5;
const AGAIN: u8 = 0x42;

pub struct Ged(GedState);

impl Device for Ged {
    // `acpi-ged` is the one of the boards of ARM and LoongArch, with other registers.
    const NAME: &'static str = "acpi-ged-small";
    type Setup = ();
    type State = GedState;
    /// The original keeps what nobody read when only the machine starts again.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Ged(GedState { events: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("acpi-ged", 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four), Area::new("acpi-ged-regs", 3).accepts(Size::One, Size::One).works(Size::One, Size::One)],
            lines_in: vec![Lines { name: "button", first: 0, count: 1 }],
            lines_out: vec![Lines { name: "irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut GedState {
        &mut self.0
    }
    fn check(&self, s: &GedState) -> Result<(), Refused> {
        if s.events & !BUTTON == 0 { Ok(()) } else { Err(Refused::new("acpi-ged-small: it has events that there are not")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, false);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if let Reset::On = why {
            self.0.events = 0;
        }
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        if place.area == EVENTS { std::mem::take(&mut self.0.events).into() } else { 0 }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        match (place.area, place.at) {
            (POWER, 0) if value & SLEEP != 0 && value >> 2 & 7 == OFF => cx.tell(Tell::PowerOff),
            (POWER, 2) if value == AGAIN => cx.tell(Tell::Restart),
            _ => {}
        }
    }
    fn line(&mut self, _line: u16, high: bool, cx: &mut Cx) {
        if high {
            self.0.events |= BUTTON;
            // The interrupt is by edge.
            cx.set(0, true);
            cx.set(0, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Ged>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Ged>(&(), &[include_str!("states/1.hex")]);
    }

    #[derive(Default)]
    struct Pulses(Mutex<Vec<bool>>);
    impl Sink for Pulses {
        fn line(&self, _: u16, high: bool) {
            self.0.lock().unwrap().push(high);
        }
    }

    #[test]
    fn the_button_and_the_end() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("ged", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, EVENTS, Some((Space::MEMORY, 0x1000)));
        machine.place(&slot, POWER, Some((Space::MEMORY, 0x1200)));
        let (pulses, told) = (Arc::new(Pulses::default()), Arc::new(Mutex::new(Vec::new())));
        machine.join_sink(&slot, 0, pulses.clone(), 0);
        let its = told.clone();
        machine.listen(Box::new(move |_, t| its.lock().unwrap().push(format!("{t:?}"))));
        machine.reset_all(Reset::On);
        pulses.0.lock().unwrap().clear();
        let mut door = machine.door();
        machine.set_line(&slot, 0, true);
        machine.set_line(&slot, 0, false);
        assert_eq!(*pulses.0.lock().unwrap(), [true, false]);
        let mut event = || {
            let mut b = [0; 4];
            door.read(Space::MEMORY, 0x1000, &mut b);
            u32::from_le_bytes(b)
        };
        assert_eq!((event(), event()), (2, 0));
        // Another kind of sleep, one that is not to be done, and another number: nothing.
        for (at, value) in [(0x1200, 0x20 | 3 << 2), (0x1200, 5 << 2), (0x1201, 0xff), (0x1202, 0x43)] {
            door.write(Space::MEMORY, at, &[value]);
        }
        assert!(told.lock().unwrap().is_empty());
        door.write(Space::MEMORY, 0x1200, &[0x20 | 5 << 2]);
        door.write(Space::MEMORY, 0x1202, &[0x42]);
        assert_eq!(*told.lock().unwrap(), ["PowerOff", "Restart"]);
    }
}
