// Spec: docs/engine-specs/pvpanic.md
// Public: PVPANIC DEVICE, in the specifications of QEMU
//! A port by which a guest says that it has crashed, or that it turns itself off. What is done then is said by whoever looks after the machine.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pvpanic>();

/// The port where guests look for it, if a person says no other.
pub const PORT: u16 = 0x505;

const CRASHED: u8 = 1;
const LOADED: u8 = 2;
const DOWN: u8 = 4;
/// All that it can say.
pub const ALL: u8 = CRASHED | LOADED | DOWN;

/// What the guest may say, from the option `events`.
pub fn events(options: &Options) -> Result<u8, Refused> {
    looked(options.fitting("events")?.unwrap_or(ALL))
}
/// The same, when somebody made it without options.
pub fn looked(events: u8) -> Result<u8, Refused> {
    if events & !ALL != 0 {
        return Err(Refused::new(format!("events={events}: there are three, and all of them are {ALL}")));
    }
    Ok(events)
}
pub const EVENTS: Opt = Opt { name: "events", kind: "number", about: "what the guest may say, added up: 1 it has crashed, 2 it has crashed and looks after it itself, 4 it turns itself off" };

/// What the guest says by writing this number: the lowest of the things that it was let say, and nothing else.
pub fn said(events: u8, value: u8) -> Option<Tell> {
    let heard = events & value;
    match heard & heard.wrapping_neg() {
        CRASHED => Some(Tell::Crashed { loaded: false }),
        LOADED => Some(Tell::Crashed { loaded: true }),
        DOWN => Some(Tell::Down),
        _ => None,
    }
}

state! {
    /// It remembers nothing.
    pub struct PvpanicState: "pvpanic", version 1 {}
}

pub struct Pvpanic {
    events: u8,
    s: PvpanicState,
}

impl Device for Pvpanic {
    const NAME: &'static str = "pvpanic";
    type Setup = u8;
    type State = PvpanicState;

    const OPTIONS: &'static [Opt] = &[EVENTS];
    fn setup(options: &Options) -> Result<u8, Refused> {
        events(options)
    }
    fn new(events: u8) -> Result<Self, Refused> {
        Ok(Pvpanic { events: looked(events)?, s: PvpanicState {} })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("pvpanic", 1).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut PvpanicState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {}
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.events.into()
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if let Some(what) = said(self.events, value as u8) {
            cx.tell(what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        for events in [0, 1, ALL] {
            trial::laws::<Pvpanic>(&events);
        }
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pvpanic>(&ALL, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_hears_only_what_it_offers() {
        assert!(KIND.make(&Options(vec![("events".into(), "8".into())])).is_err());
        for events in 0..=ALL {
            let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
            let slot = machine.add("pvpanic", KIND.make(&Options(vec![("events".into(), events.to_string())])).unwrap()).unwrap();
            machine.place(&slot, 0, Some((Space::PORTS, PORT.into())));
            machine.reset_all(Reset::On);
            let told = Arc::new(Mutex::new(Vec::new()));
            let to = told.clone();
            machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
            let mut door = machine.door();
            let mut b = [0];
            door.read(Space::PORTS, PORT.into(), &mut b);
            assert_eq!(b, [events]);
            for value in 0..=255 {
                door.write(Space::PORTS, PORT.into(), &[value]);
                let all = [(1, Tell::Crashed { loaded: false }), (2, Tell::Crashed { loaded: true }), (4, Tell::Down)];
                let first = all.into_iter().find(|(bit, _)| events & value & bit != 0).map(|(_, t)| t);
                assert_eq!(told.lock().unwrap().drain(..).next(), first, "{value:#x} to one that offers {events}");
            }
        }
    }
}
