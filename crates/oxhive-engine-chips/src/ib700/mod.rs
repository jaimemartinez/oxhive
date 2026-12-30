// Spec: docs/engine-specs/watchdog.md
//! An old card that ends a machine that nobody looks after: the guest has to write in one port again and again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Ib700>();

/// Writing in the first one turns it off, and in the second one it begins to count.
pub const OFF: u16 = 0x441;
pub const ON: u16 = 0x443;
/// The number of the area of `ON`; the other one is 0.
const AREA_ON: u16 = 1;

state! {
    pub struct Ib700State: "ib700", version 1 {
        ends: Option<Ns>,
    }
}

pub struct Ib700 {
    s: Ib700State,
}

impl Device for Ib700 {
    const NAME: &'static str = "ib700";
    type Setup = ();
    type State = Ib700State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Ib700 { s: Ib700State { ends: None } })
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, 1).works(Size::One, Size::One);
        Shape { areas: vec![area("ib700-off"), area("ib700-on")], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Ib700State {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.wake(0, self.s.ends);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.ends = None;
        self.resume(cx);
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        // As a port with nobody behind.
        0xff
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.s.ends = (place.area == AREA_ON).then(|| cx.now().after((15 - (value & 0xf)) * 2 * Ns::SECOND));
        self.resume(cx);
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        let now = cx.now();
        if self.s.ends.is_some_and(|at| at <= now) {
            self.s.ends = None;
            cx.tell(Tell::Watchdog);
        }
        self.resume(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Ib700>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Ib700>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_ends_the_machine_of_whoever_does_not_write() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("ib700", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::PORTS, OFF.into())));
        machine.place(&slot, 1, Some((Space::PORTS, ON.into())));
        machine.reset_all(Reset::On);
        machine.clock.start();
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
        let mut door = machine.door();
        let after = |ns| {
            machine.step(machine.clock.now().after(ns)).unwrap();
            told.lock().unwrap().drain(..).collect::<Vec<_>>()
        };
        assert_eq!(after(100 * Ns::SECOND), []);
        for value in 0..=15_u8 {
            door.write(Space::PORTS, ON.into(), &[value | 0xa0]);
            let seconds = 30 - 2 * u64::from(value);
            if seconds > 0 {
                assert_eq!(after(seconds * Ns::SECOND - 1), [], "{value}");
            }
            assert_eq!(after(1), [Tell::Watchdog], "{value}");
            // Once, and it is off.
            assert_eq!(after(100 * Ns::SECOND), []);
        }
        // Looked after, it does not end; nor once it is off, or the machine has begun again.
        for _ in 0..5 {
            door.write(Space::PORTS, ON.into(), &[10]);
            assert_eq!(after(9 * Ns::SECOND), []);
        }
        door.write(Space::PORTS, OFF.into(), &[0]);
        assert_eq!(after(100 * Ns::SECOND), []);
        door.write(Space::PORTS, ON.into(), &[10]);
        machine.reset_all(Reset::Machine);
        assert_eq!(after(100 * Ns::SECOND), []);
    }
}
