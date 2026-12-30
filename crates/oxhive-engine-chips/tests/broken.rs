// Own
//! The laws notice a device that does not keep them.
use oxhive_engine_base::*;

state! {
    struct S: "broken", version 1 { count: u8, high: bool }
}
/// `HIDES`: it keeps something out of its state. `TWICE`: it takes a line that is told again for one that moved.
struct Broken<const HIDES: bool, const TWICE: bool> {
    s: S,
    hidden: u8,
}

impl<const HIDES: bool, const TWICE: bool> Device for Broken<HIDES, TWICE> {
    const NAME: &'static str = "broken";
    type Setup = ();
    type State = S;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Broken { s: S { count: 0, high: false }, hidden: 0 })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("a", 4)], lines_in: vec![Lines { name: "in", first: 0, count: 1 }], ..Shape::default() }
    }
    fn state(&mut self) -> &mut S {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = S { count: 0, high: false };
        self.hidden = 0;
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        u64::from(self.s.count) + if HIDES { u64::from(self.hidden) } else { 0 }
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        cx.now();
        self.hidden = value as u8;
    }
    fn line(&mut self, _: u16, high: bool, _: &mut Cx) {
        if TWICE || high != self.s.high {
            self.s.count = self.s.count.wrapping_add(1);
        }
        self.s.high = high;
    }
}

#[test]
fn one_that_keeps_them() {
    trial::laws::<Broken<false, false>>(&());
}
#[test]
#[should_panic(expected = "broke a law")]
fn one_that_hides_something() {
    trial::laws::<Broken<true, false>>(&());
}
#[test]
#[should_panic(expected = "broke a law")]
fn one_that_counts_a_line_twice() {
    trial::laws::<Broken<false, true>>(&());
}
