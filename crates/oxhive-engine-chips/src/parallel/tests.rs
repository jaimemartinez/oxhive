// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Parallel>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Parallel>(&(), &[include_str!("states/1.hex")]);
}

/// Takes the letters at once, or never.
struct Paper(Arc<Mutex<Vec<u8>>>, bool);
impl Outside for Paper {
    fn ask(&mut self, _: Token, what: Request) -> Option<Answer> {
        let Request::Send(letters) = what else { return Some(Answer::Failed) };
        self.0.lock().unwrap().extend(letters.as_slice());
        self.1.then_some(Answer::Done)
    }
    fn forget(&mut self, _: Token) {}
    fn tell(&mut self, _: Tell) {}
}

fn port(takes: bool) -> (Arc<Machine>, Arc<Slot>, Arc<Mutex<Vec<u8>>>) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("lpt", Made::of::<Parallel>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x378)));
    let paper = Arc::new(Mutex::new(Vec::new()));
    machine.set_outside(&slot, |_| Box::new(Paper(paper.clone(), takes)));
    machine.reset(&slot, Reset::On);
    (machine, slot, paper)
}

fn get(door: &mut Door, port: u64) -> u8 {
    let mut b = [0];
    door.read(Space::PORTS, port, &mut b);
    b[0]
}

#[test]
fn it_prints() {
    let (machine, slot, paper) = port(true);
    let mut door = machine.door();
    assert_eq!([0x378, 0x379, 0x37a, 0x37b].map(|p| get(&mut door, p)), [0xff, 0xd9, 0xcc, 0xff]);
    door.write(Space::PORTS, 0x37a, &[0x1c]);
    for b in *b"ab" {
        door.write(Space::PORTS, 0x378, &[b]);
        door.write(Space::PORTS, 0x37a, &[0x1d]);
        assert_eq!(get(&mut door, 0x379) & 0xf8, 0x58, "busy");
        door.write(Space::PORTS, 0x37a, &[0x1c]);
        assert_eq!(slot.holds().0, [true]);
        assert_eq!([0; 3].map(|_| get(&mut door, 0x379) & 0xf8), [0x58, 0x18, 0xd8]);
        assert_eq!(slot.holds().0, [false]);
    }
    assert_eq!(*paper.lock().unwrap(), b"ab");
}

#[test]
fn it_is_busy_while_nobody_takes() {
    let (machine, _, paper) = port(false);
    let mut door = machine.door();
    for v in [0xd, 0xc, 0xd, 0xc] {
        door.write(Space::PORTS, 0x37a, &[v]);
    }
    assert_eq!([0; 3].map(|_| get(&mut door, 0x379) & 0xf8), [0x58; 3]);
    assert_eq!(paper.lock().unwrap().len(), 1);
}
