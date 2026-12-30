// Spec: docs/engine-specs/openrisc.md
//! The calls between the processors of an OpenRISC: each one has a register to call another one with 16 bits of a message, and one that says who called it.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Ompic>();

/// The most processors that it can have.
const MOST: usize = 4;

state! {
    pub struct OmpicState: "or1k-ompic", version 1 {
        of: [OfState; MOST],
    }
}
state! {
    /// What each processor has.
    pub struct OfState: "or1k-ompic processor", version 1 {
        control: u32,
        state: u32,
    }
}

/// It has seen who called it.
const SEEN: u32 = 1 << 31;
/// In the control, to call; in the state, somebody calls.
const CALL: u32 = 1 << 30;
/// Who is called, or who calls.
const WHO: u32 = 0x3fff;
const MESSAGE: u32 = 0xffff;
const EACH: u64 = 8;

#[derive(Clone, Debug)]
pub struct Setup {
    pub cpus: u32,
}

pub struct Ompic {
    cpus: usize,
    s: OmpicState,
}

const NEW: OmpicState = OmpicState { of: [const { OfState { control: 0, state: 0 } }; MOST] };

impl Device for Ompic {
    const NAME: &'static str = "or1k-ompic";
    type Setup = Setup;
    type State = OmpicState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-cpus", kind: "number", about: "how many processors call each other" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { cpus: options.fitting("num-cpus")?.unwrap_or(1) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        match setup.cpus as usize {
            cpus @ 1..=MOST => Ok(Ompic { cpus, s: NEW }),
            0 => Err(Refused::new("num-cpus=0: somebody has to be there")),
            _ => Err(Refused::new(format!("Exceeded maximum CPUs {}", setup.cpus))),
        }
    }
    fn shape(&self) -> Shape {
        let area = Area::new("or1k-ompic", EACH * self.cpus as u64).works(Size::Four, Size::Four).order(Order::Big);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: self.cpus as u16 }] }
    }
    fn state(&mut self) -> &mut OmpicState {
        &mut self.s
    }

    fn check(&self, s: &OmpicState) -> Result<(), Refused> {
        // One that is not there has nothing, and nobody calls it.
        if s.of.iter().skip(self.cpus).all(|c| *c == NEW.of[0]) { Ok(()) } else { Err(Refused::new("it has calls to a processor that is not there")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for (line, c) in (0..).zip(self.s.of.iter().take(self.cpus)) {
            cx.set(line, c.state & CALL != 0);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = NEW;
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        let Some(c) = self.s.of.get((place.at / EACH) as usize) else { return 0 };
        if place.at.is_multiple_of(EACH) { c.control } else { c.state }.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (me, value) = ((place.at / EACH) as usize, value as u32);
        // The state is only read.
        let Some(c) = self.s.of.get_mut(me).filter(|_| place.at.is_multiple_of(EACH)) else { return };
        c.control = value;
        if value & SEEN != 0 {
            c.state &= !CALL;
        }
        let called = (value >> 16 & WHO) as usize;
        if value & CALL != 0
            && let Some(c) = self.s.of[..self.cpus].get_mut(called)
        {
            c.state = CALL | (me as u32) << 16 | value & MESSAGE;
        }
        self.resume(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_keeps_the_laws() {
        for cpus in 1..=4 {
            trial::laws::<Ompic>(&Setup { cpus });
        }
        assert!(Ompic::new(Setup { cpus: 5 }).is_err() && Ompic::new(Setup { cpus: 0 }).is_err());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Ompic>(&Setup { cpus: 1 }, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn one_calls_another_that_says_that_it_has_seen_it() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let slot = machine.add("ompic", Made::of::<Ompic>(Setup { cpus: 2 }).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let set = |at, value: u32| machine.door().write(Space::MEMORY, at, &value.to_be_bytes());
        let get = |at| {
            let mut b = [0; 4];
            machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_be_bytes(b)
        };
        let lines = |slot: &Arc<Slot>| slot.holds().0;
        // The second one calls the first one.
        set(8, CALL | 0xabcd);
        assert_eq!((get(8), get(4), lines(&slot)), (CALL | 0xabcd, CALL | 1 << 16 | 0xabcd, vec![true, false]));
        // Nothing can be written there.
        set(4, 0);
        assert_eq!(get(4), CALL | 1 << 16 | 0xabcd);
        set(0, SEEN);
        assert_eq!((get(4), lines(&slot)), (1 << 16 | 0xabcd, vec![false, false]));
        // Of the four that it can have at most, two are here; the next one, the last one that has a place, and the highest number.
        for nobody in [2, 3, 4, WHO] {
            set(0, CALL | nobody << 16 | 1);
            assert_eq!((get(4), get(12), lines(&slot)), (1 << 16 | 0xabcd, 0, vec![false, false]), "{nobody}");
        }
    }
}
