// Spec: docs/engine-specs/avr.md
//! A place of the registers of a chip that nobody has done: it is there by its name, reads 0 and ignores what is written. The first time that a guest looks for it after a reset it says so, and never again, as
//! a guest could fill the log.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Unimplemented>();

state! {
    pub struct UnimplementedState: "unimplemented-device", version 1 {
        said: bool,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The chip that should be there.
    pub name: String,
    pub size: u64,
}

pub struct Unimplemented {
    setup: Setup,
    s: UnimplementedState,
}

impl Unimplemented {
    fn say(&mut self, cx: &mut Cx) {
        if !self.s.said {
            self.s.said = true;
            cx.tell(Tell::Said(format!("the guest looks for {}, that is not done: it reads 0 and ignores what is written", self.setup.name).into()));
        }
    }
}

impl Device for Unimplemented {
    const NAME: &'static str = "unimplemented-device";
    type Setup = Setup;
    type State = UnimplementedState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "name", kind: "text", about: "the chip that should be there" }, Opt { name: "size", kind: "number", about: "how many bytes" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { name: options.text("name").unwrap_or("a chip").into(), size: options.number("size")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.size == 0 {
            return Err(Refused::new("property 'size' not specified or zero"));
        }
        if setup.name.is_empty() {
            return Err(Refused::new("property 'name' not specified"));
        }
        Ok(Unimplemented { setup, s: UnimplementedState { said: false } })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("registers", self.setup.size).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned();
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut UnimplementedState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.said = false;
    }
    fn read(&mut self, _place: Place, _size: Size, cx: &mut Cx) -> u64 {
        self.say(cx);
        0
    }
    fn write(&mut self, _place: Place, _size: Size, _value: u64, cx: &mut Cx) {
        self.say(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn setup() -> Setup {
        Setup { name: "avr-adc".into(), size: 8 }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Unimplemented>(&setup());
        trial::laws::<Unimplemented>(&Setup { size: 1 << 40, ..setup() });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Unimplemented>(&setup(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_needs_a_name_and_a_size() {
        assert!(Unimplemented::new(Setup { size: 0, ..setup() }).is_err() && Unimplemented::new(Setup { name: String::new(), ..setup() }).is_err());
    }

    #[test]
    fn it_reads_zeros_and_says_so_once() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let slot = machine.add("adc", Made::of::<Unimplemented>(setup()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0x78)));
        let said = Arc::new(Mutex::new(0));
        let count = said.clone();
        machine.listen(Box::new(move |_, tell| {
            if let Tell::Said(text) = tell {
                assert!(text.contains("avr-adc"));
                *count.lock().unwrap() += 1;
            }
        }));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        for _ in 0..3 {
            let mut all = [1; 8];
            door.write(Space::MEMORY, 0x78, &[0xff; 8]);
            door.read(Space::MEMORY, 0x78, &mut all);
            assert_eq!(all, [0; 8]);
        }
        assert_eq!(*said.lock().unwrap(), 1);
    }
}
