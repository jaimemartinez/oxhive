// Spec: docs/engine-specs/s390x-virtio-ccw.md, docs/engine-specs/watchdog.md
//! The watchdog of s390x, that the guest speaks with by an instruction, the diagnose 0x288.
//!
//! Whoever runs that instruction writes 8 bytes: the order in the high half and the seconds in the low one, that are 0 if the guest gave more than fit there. Then it reads there whether it was taken.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Diag288>();

mod order {
    pub const START: u32 = 0;
    pub const CHANGE: u32 = 1;
    pub const STOP: u32 = 2;
}
/// The least seconds that it can be given.
const LEAST: u32 = 15;

state! {
    pub struct Diag288State: "diag288", version 1 {
        on: bool,
        /// When it ends. It is on without it if it ended, and the machine went on.
        until: Option<Ns>,
        /// The last order was not taken.
        refused: bool,
    }
}

pub struct Diag288(Diag288State);

impl Device for Diag288 {
    const NAME: &'static str = "diag288";
    type Setup = ();
    type State = Diag288State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Diag288(Diag288State { on: false, until: None, refused: false }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("diag288", 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Diag288State {
        &mut self.0
    }
    fn check(&self, s: &Diag288State) -> Result<(), Refused> {
        if s.until.is_some() && !s.on { Err(Refused::new("diag288: it is off and ends")) } else { Ok(()) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.wake(0, self.0.until);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0 = Diag288State { on: false, until: None, refused: false };
        cx.wake(0, None);
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.0.refused.into()
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (order, seconds) = ((value >> 32) as u32, value as u32);
        let s = &mut self.0;
        s.refused = false;
        match order {
            order::START | order::CHANGE if seconds >= LEAST && (order == order::START || s.on) => {
                (s.on, s.until) = (true, Some(Ns(cx.now().0.saturating_add(u64::from(seconds) * 1_000_000_000))));
            }
            order::STOP if s.on => (s.on, s.until) = (false, None),
            _ => s.refused = true,
        }
        cx.wake(0, s.until);
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        if self.0.until.take().is_some() {
            cx.tell(Tell::Watchdog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Diag288>(&());
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Diag288>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_ends_when_nobody_looks_after_it() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("watchdog", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let told = Arc::new(Mutex::new(0));
        let its = told.clone();
        machine.listen(Box::new(move |_, what| {
            if *what == Tell::Watchdog {
                *its.lock().unwrap() += 1;
            }
        }));
        let does = |order: u32, seconds: u32| {
            let mut b = [0; 8];
            machine.door().write(Space::MEMORY, 0, &(u64::from(order) << 32 | u64::from(seconds)).to_be_bytes());
            machine.door().read(Space::MEMORY, 0, &mut b);
            b[7] == 0
        };
        let at = |seconds: u64| {
            machine.step(Ns(seconds * 1_000_000_000)).unwrap();
            *told.lock().unwrap()
        };
        // Neither changed nor stopped before it is started.
        assert_eq!([does(1, 20), does(2, 0), does(0, 14), does(0, 0), does(3, 20)], [false; 5]);
        assert!(does(0, 15));
        assert_eq!(at(14), 0);
        assert!(does(1, 16));
        assert_eq!((at(29), at(30), at(100)), (0, 1, 1));
        // It is on still.
        assert!(does(1, 15) && does(2, 0) && !does(1, 15));
        assert_eq!(at(200), 1);
        assert!(does(0, u32::MAX));
        machine.reset_all(Reset::Machine);
        assert!(!does(2, 0));
    }
}
