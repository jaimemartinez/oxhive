// Spec: docs/engine-specs/arm-primecell.md
//! A key that somebody presses for a moment: any change of its line raises the other one for a tenth of a second.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Key>();

state! {
    pub struct KeyState: "gpio-key", version 1 {
        line: bool,
        /// Until when it is pressed.
        until: Option<Ns>,
    }
}

const PRESSED: u64 = Ns::SECOND / 10;

pub struct Key(KeyState);

impl Device for Key {
    const NAME: &'static str = "gpio-key";
    type Setup = ();
    type State = KeyState;
    /// It keeps how its lines are: one that is told again after a reset has not moved.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Key(KeyState { line: false, until: None }))
    }
    fn shape(&self) -> Shape {
        let one = |name| vec![Lines { name, first: 0, count: 1 }];
        Shape { areas: vec![], lines_in: one("unnamed-gpio-in"), lines_out: one("unnamed-gpio-out") }
    }
    fn state(&mut self) -> &mut KeyState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.0.until.is_some());
        cx.wake(0, self.0.until);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0.until = None;
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn line(&mut self, _: u16, high: bool, cx: &mut Cx) {
        if std::mem::replace(&mut self.0.line, high) != high {
            self.0.until = Some(cx.now().after(PRESSED));
            self.resume(cx);
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        if self.0.until.is_some_and(|at| at <= cx.now()) {
            self.0.until = None;
        }
        self.resume(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Key>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Key>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_is_pressed_for_a_moment() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("key", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.reset_all(Reset::On);
        let high = || slot.holds().0.first() == Some(&true);
        assert!(!high());
        for (to, from) in [(true, 0), (false, PRESSED)] {
            machine.set_line(&slot, 0, to);
            assert!(high());
            machine.step(Ns(from + PRESSED - 1)).unwrap();
            assert!(high());
            machine.step(Ns(from + PRESSED)).unwrap();
            assert!(!high());
        }
    }
}
