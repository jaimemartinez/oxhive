// Spec: docs/engine-specs/arm-primecell.md
//! Two lines with which a guest starts its machine again, or turns it off.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Power>();

state! {
    /// How they are: only when one goes up does something happen.
    pub struct PowerState: "gpio-pwr", version 1 {
        lines: [bool; 2],
    }
}

pub const RESET: u16 = 0;
pub const SHUTDOWN: u16 = 1;

pub struct Power(PowerState);

impl Device for Power {
    const NAME: &'static str = "gpio-pwr";
    type Setup = ();
    type State = PowerState;
    /// It keeps how its lines are: one that is told again after a reset has not moved.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Power(PowerState { lines: [false; 2] }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "reset", first: RESET, count: 1 }, Lines { name: "shutdown", first: SHUTDOWN, count: 1 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut PowerState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let Some(was) = self.0.lines.get_mut(usize::from(line)) else { return };
        if !std::mem::replace(was, high) && high {
            cx.tell(if line == RESET { Tell::Restart } else { Tell::PowerOff });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Power>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Power>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn the_guest_ends() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("power", KIND.make(&Options::default()).unwrap()).unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = said.clone();
        machine.listen(Box::new(move |_, t| to.lock().unwrap().push(format!("{t:?}"))));
        machine.reset_all(Reset::On);
        for (line, high) in [(SHUTDOWN, false), (SHUTDOWN, true), (SHUTDOWN, false), (RESET, true)] {
            machine.set_line(&slot, line, high);
        }
        assert_eq!(*said.lock().unwrap(), ["PowerOff", "Restart"]);
    }
}
