// Own
use super::*;
use std::sync::{Arc, Mutex};

fn setup() -> GedSetup {
    GedSetup { memory: 3, processors: vec![(0, true), (1, true), (0x1_0000_0100, false), (7, false)] }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ged>(&setup());
    trial::laws::<Ged>(&GedSetup::default());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ged>(&setup(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Heard {
    out: Mutex<Vec<(u16, u64)>>,
    told: Mutex<Vec<Tell>>,
}
impl Sink for Heard {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, line: u16, _: u64, data: u64) -> bool {
        self.out.lock().unwrap().push((line, data));
        true
    }
}
const AT: [u64; 4] = [0x1000, 0x2000, 0x3000, 0x4000];
struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    heard: Arc<Heard>,
}
fn chip() -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("ged", Made::of::<Ged>(setup()).unwrap()).unwrap();
    (0..).zip(AT).for_each(|(n, at)| machine.place(&slot, n, Some((Space::MEMORY, at))));
    let heard = Arc::new(Heard::default());
    [leaves::MEMORY, leaves::PROCESSOR].into_iter().for_each(|n| machine.join_sink(&slot, n, heard.clone(), n));
    let told = heard.clone();
    machine.listen(Box::new(move |_, what| told.told.lock().unwrap().push(what.clone())));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot, heard }
}
impl Chip {
    fn get(&mut self, area: u16, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT[usize::from(area)] + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, area: u16, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT[usize::from(area)] + at, &value.to_le_bytes());
    }
    fn byte(&mut self, area: u16, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, AT[usize::from(area)] + at, &mut b);
        b[0]
    }
    fn set_byte(&mut self, area: u16, at: u64, value: u8) {
        self.door.write(Space::MEMORY, AT[usize::from(area)] + at, &[value]);
    }
    fn say(&self, line: u16, place: u64, what: u64, data: u64) {
        self.machine.message(&self.slot, line, what << said::PLACE | place, data);
    }
    fn high(&self) -> bool {
        self.slot.holds().0.first().copied().unwrap_or(false)
    }
}

#[test]
fn the_button_is_told_once() {
    let mut c = chip();
    c.machine.set_line(&c.slot, enters::BUTTON, true);
    assert!(c.high());
    c.machine.set_line(&c.slot, enters::BUTTON, true);
    c.set(area::EVENTS, 0, 0);
    assert!(c.high());
    assert_eq!((c.get(area::EVENTS, 0), c.get(area::EVENTS, 0), c.high()), (event::BUTTON, 0, false));
    c.machine.set_line(&c.slot, enters::BUTTON, false);
    assert!(!c.high());
}

#[test]
fn off_and_on_again() {
    let mut c = chip();
    for (at, value) in [(0, 0x14), (1, 0x34), (2, 0x34), (0, 0x42), (0, 0x24)] {
        c.set_byte(area::REGISTERS, at, value);
    }
    assert_eq!(*c.heard.told.lock().unwrap(), []);
    c.set_byte(area::REGISTERS, 2, 0x42);
    c.set_byte(area::REGISTERS, 0, 0x34);
    assert_eq!(*c.heard.told.lock().unwrap(), [Tell::Restart, Tell::PowerOff]);
    assert_eq!([0, 1, 2].map(|at| c.byte(area::REGISTERS, at)), [0; 3]);
}

#[test]
fn memory_comes_and_goes() {
    let mut c = chip();
    let m = enters::MEMORY;
    c.say(m, 2, said::AT, 0x1_4000_0000);
    c.say(m, 2, said::LEN, 0x2_0800_0000);
    c.say(m, 2, said::NODE, 1);
    assert!(!c.high());
    c.say(m, 2, said::THERE, 1);
    assert_eq!((c.high(), c.get(area::EVENTS, 0)), (true, event::MEMORY));
    c.set(area::MEMORY, 0, 2);
    assert_eq!([0, 4, 8, 0xc, 0x10].map(|at| c.get(area::MEMORY, at)), [0x4000_0000, 1, 0x0800_0000, 2, 1]);
    assert_eq!(c.byte(area::MEMORY, 0x14), 3);
    c.set_byte(area::MEMORY, 0x14, 2);
    assert_eq!(c.byte(area::MEMORY, 0x14), 1);
    // It is asked to go, and it goes when the guest says. A reset does not forget that it was asked.
    c.say(m, 2, said::ASKED, 0);
    c.machine.reset_all(Reset::Machine);
    assert_eq!((c.get(area::EVENTS, 0), c.get(area::MEMORY, 8)), (event::MEMORY, 0));
    c.set(area::MEMORY, 0, 2);
    assert_eq!(c.byte(area::MEMORY, 0x14), 5);
    c.set_byte(area::MEMORY, 0x14, 8);
    assert_eq!(*c.heard.out.lock().unwrap(), [(leaves::MEMORY, 2)]);
    c.say(m, 2, said::THERE, 0);
    assert_eq!((c.byte(area::MEMORY, 0x14), c.get(area::MEMORY, 8)), (0, 0));
    // One that is not there does not go.
    c.set_byte(area::MEMORY, 0x14, 8);
    c.say(m, 2, said::ASKED, 0);
    assert_eq!((c.byte(area::MEMORY, 0x14), c.heard.out.lock().unwrap().len()), (0, 1));
}

/// The first place that there is not, and the highest that can be written.
#[test]
fn places_that_there_are_not() {
    let mut c = chip();
    for n in [3, 4, u32::MAX] {
        c.set(area::MEMORY, 0, n);
        c.set(area::PROCESSORS, 0, n);
        for at in [4, 8, 0x14] {
            c.set(area::MEMORY, at, u32::MAX);
        }
        assert_eq!([0, 4, 8, 0xc, 0x10, 0x14].map(|at| c.get(area::MEMORY, at)), [0; 6]);
    }
    for n in [4, u32::MAX] {
        c.set(area::PROCESSORS, 0, n);
        c.set_byte(area::PROCESSORS, 5, 3);
        c.set_byte(area::PROCESSORS, 4, 8);
        assert_eq!([0, 4, 8].map(|at| c.get(area::PROCESSORS, at)), [0; 3]);
    }
    for (line, place) in [(enters::MEMORY, 3), (enters::PROCESSOR, 4), (enters::MEMORY, 0xffff)] {
        c.say(line, place, said::THERE, 1);
    }
    c.say(enters::MEMORY, 0, 5, 1);
    c.machine.message(&c.slot, enters::PROCESSOR, u64::MAX, 1);
    assert!(!c.high() && c.heard.out.lock().unwrap().is_empty());
}

#[test]
fn processors_come_and_go() {
    let mut c = chip();
    let area = area::PROCESSORS;
    // As the guest finds out how many there can be.
    c.set_byte(area, 5, 0);
    let there: Vec<u8> = (0..4).map(|n| {
        c.set(area, 0, n);
        assert_eq!((c.get(area, 8), c.get(area, 0)), (n, 0));
        c.byte(area, 4)
    }).collect();
    assert_eq!(there, [1, 1, 0, 0]);
    c.say(enters::PROCESSOR, 2, said::THERE, 1);
    assert_eq!(c.get(area::EVENTS, 0), event::PROCESSOR);
    c.set(area, 0, 3);
    c.set_byte(area, 5, 0);
    assert_eq!((c.get(area, 8), c.byte(area, 4)), (2, 3));
    c.set_byte(area, 5, 3);
    assert_eq!((c.get(area, 8), c.get(area, 0)), (0x100, 1));
    c.set_byte(area, 4, 2);
    assert_eq!(c.byte(area, 4), 1);
    // Now nobody waits: it stays where it was.
    c.set_byte(area, 5, 0);
    assert_eq!(c.get(area, 8), 2);
    c.say(enters::PROCESSOR, 2, said::ASKED, 1);
    assert_eq!(c.byte(area, 4), 5);
    c.set_byte(area, 4, 4);
    c.set_byte(area, 4, 16);
    assert_eq!(c.byte(area, 4), 0x11);
    c.set_byte(area, 4, 8);
    c.say(enters::PROCESSOR, 2, said::THERE, 0);
    assert_eq!((c.byte(area, 4), &c.heard.out.lock().unwrap()[..]), (0, &[(leaves::PROCESSOR, 2)][..]));
    // The first one stays, and one that is not there too.
    c.set_byte(area, 4, 8);
    c.set(area, 0, 0);
    c.set_byte(area, 4, 8);
    assert_eq!((c.byte(area, 4), c.heard.out.lock().unwrap().len()), (1, 1));
}
