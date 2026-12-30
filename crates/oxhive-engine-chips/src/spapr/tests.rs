// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Spapr>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Spapr>(&(), &[include_str!("states/1.hex")]);
}

struct Listens(Arc<Mutex<Vec<Tell>>>);
impl Outside for Listens {
    fn ask(&mut self, _: Token, _: Request) -> Option<Answer> {
        None
    }
    fn forget(&mut self, _: Token) {}
    fn tell(&mut self, what: Tell) {
        self.0.lock().unwrap().push(what);
    }
}
/// How many times each of its interrupts came.
struct Counts(Arc<Mutex<[u32; 2]>>);
impl Sink for Counts {
    fn line(&self, line: u16, high: bool) {
        self.0.lock().unwrap()[usize::from(line)] += u32::from(high);
    }
    fn message(&self, _: u16, _: u64, _: u64) -> bool {
        false
    }
}

struct One {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    told: Arc<Mutex<Vec<Tell>>>,
    came: Arc<Mutex<[u32; 2]>>,
}
impl One {
    fn new() -> One {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("spapr", Made::of::<Spapr>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        let (told, came) = (Arc::default(), Arc::default());
        machine.set_outside(&slot, |_| Box::new(Listens(Arc::clone(&told))));
        let sink: Arc<dyn Sink> = Arc::new(Counts(Arc::clone(&came)));
        for n in 0..2 {
            machine.join_sink(&slot, n, sink.clone(), n);
        }
        machine.reset_all(Reset::On);
        One { machine, slot, told, came }
    }
    fn put(&self, at: u64, value: u32) {
        self.machine.door().write(Space::MEMORY, at, &value.to_be_bytes());
    }
    fn take(&self, mask: u32) -> Vec<u8> {
        self.put(register::TAKE, mask);
        let mut door = self.machine.door();
        let mut len = [0; 4];
        door.read(Space::MEMORY, register::LEN, &mut len);
        let mut all = vec![0; u32::from_be_bytes(len) as usize];
        door.read(Space::MEMORY, register::TAKEN, &mut all);
        all
    }
    fn came(&self) -> [u32; 2] {
        std::mem::take(&mut *self.came.lock().unwrap())
    }
}

#[test]
fn the_button() {
    let p = One::new();
    assert!(p.take(u32::MAX).is_empty());
    p.machine.set_line(&p.slot, line::BUTTON, true);
    p.machine.set_line(&p.slot, line::BUTTON, false);
    assert_eq!(p.came(), [1, 0]);
    // Another class has none.
    assert!(p.take(class::PLUGS).is_empty());
    p.put(register::SCAN, 0);
    assert_eq!(p.came(), [1, 0]);
    let log = p.take(class::POWER);
    assert_eq!((log.len(), &log[..8]), (TAKEN, &[0x06, 0x34, 0, 0x40, 0, 0, 0, 108][..]));
    assert_eq!((&log[8..12], &log[20..24]), (&[0x86, 0, 0x8e, 0][..], &b"IBM\0"[..]));
    assert_eq!((&log[24..28], &log[72..76], &log[96..100]), (&b"PH\0\x30"[..], &b"UH\0\x18"[..], &b"EP\0\x14"[..]));
    // Who it is of and what happened, and then: the system goes off, as is usual, this partition.
    assert_eq!((&log[80..84], &log[104..107]), (&[0xa0, 0, 0, 0xd0][..], &[3, 1, 1][..]));
    assert!(p.take(u32::MAX).is_empty());
}

#[test]
fn what_is_plugged() {
    let p = One::new();
    let core = Sort::Core.number(8);
    p.put(register::PLUGGED, core);
    // Without an agreement it goes by the interrupt of the power.
    assert_eq!(p.came(), [1, 0]);
    p.put(register::APART, 1);
    p.put(register::ASKED, Sort::Place.number(0x18));
    p.put(register::PLUGGED, 0x3000_0000);
    assert_eq!(p.came(), [0, 1]);
    assert!(p.take(class::POWER).is_empty());
    let log = p.take(class::PLUGS);
    assert_eq!((&log[..4], &log[96..98], log[100], &log[104..112]), (&[0x06, 0x34, 0x60, 0xe5][..], &b"HP"[..], 1, &[1, 1, 2, 0, 0x10, 0, 0, 8][..]));
    let log = p.take(class::PLUGS);
    assert_eq!(&log[104..112], [5, 2, 2, 0, 0x40, 0, 0, 0x18]);
    p.put(register::PLUGGED, core);
    p.put(register::FORGET, 0);
    assert!(p.take(u32::MAX).is_empty());
}

#[test]
fn a_guest_that_never_asks_fills_nothing() {
    let p = One::new();
    for _ in 0..MOST + 10 {
        p.put(register::PLUGGED, Sort::Core.number(0));
    }
    let many = (0..).take_while(|_| !p.take(u32::MAX).is_empty()).count();
    assert_eq!(many, MOST);
}

#[test]
fn it_turns_itself_off() {
    let p = One::new();
    for what in [power::OFF, power::RESTART, power::CRASHED, 77] {
        p.put(register::POWER, what);
    }
    assert_eq!(*p.told.lock().unwrap(), [Tell::PowerOff, Tell::Restart, Tell::Crashed { loaded: false }]);
}
