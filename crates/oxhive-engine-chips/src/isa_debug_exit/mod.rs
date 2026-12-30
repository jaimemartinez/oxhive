// Spec: docs/engine-specs/testing-devices.md
//! A port by which a small test program ends the machine, and says with a number how it went.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<DebugExit>();

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub port: u16,
    /// How many ports it has.
    pub ports: u16,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { port: 0x501, ports: 2 }
    }
}

state! {
    /// It remembers nothing.
    pub struct DebugExitState: "isa-debug-exit", version 1 {}
}

pub struct DebugExit {
    ports: u16,
    s: DebugExitState,
}

impl Device for DebugExit {
    const NAME: &'static str = "isa-debug-exit";
    type Setup = Setup;
    type State = DebugExitState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "iobase", kind: "number", about: "its first port" }, Opt { name: "iosize", kind: "number", about: "how many ports it has" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup { port: options.fitting("iobase")?.unwrap_or(own.port), ports: options.fitting("iosize")?.unwrap_or(own.ports) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.ports == 0 || setup.port.checked_add(setup.ports - 1).is_none() {
            return Err(Refused::new(format!("iosize={}: it has some port, and all of them are below 65536", setup.ports)));
        }
        Ok(DebugExit { ports: setup.ports, s: DebugExitState {} })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("isa-debug-exit", self.ports.into())], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut DebugExitState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {}
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        // It is never 0, that would be a program that ended by itself. Of the rest, what the node keeps.
        cx.tell(Tell::End((value as u8) << 1 | 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<DebugExit>(&Setup::default());
        trial::laws::<DebugExit>(&Setup { port: 0xf4, ports: 4 });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<DebugExit>(&Setup::default(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_ends_with_twice_the_number_and_one_more() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let options = Options(vec![("iobase".into(), "0xf4".into()), ("iosize".into(), "4".into())]);
        let slot = machine.add("exit", KIND.make(&options).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::PORTS, 0xf4)));
        machine.reset_all(Reset::On);
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
        let mut door = machine.door();
        let mut b = [7; 4];
        door.read(Space::PORTS, 0xf4, &mut b);
        assert_eq!(b, [0; 4]);
        for (value, code) in [(0_u32, 1), (1, 3), (0x7f, 0xff), (0x80, 1), (0x100, 1), (0x10, 33)] {
            door.write(Space::PORTS, 0xf4, &value.to_le_bytes());
            assert_eq!(told.lock().unwrap().drain(..).collect::<Vec<_>>(), [Tell::End(code)], "{value:#x}");
        }
        for wrong in [("iosize", "0"), ("iobase", "0xffff")] {
            assert!(KIND.make(&Options(vec![(wrong.0.into(), wrong.1.into())])).is_err());
        }
    }
}
