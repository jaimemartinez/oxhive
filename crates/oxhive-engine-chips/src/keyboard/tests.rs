// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for slowly in [false, true] {
        trial::laws::<Keyboard>(&Setup { slowly });
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Keyboard>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// What it asked and what it told.
#[derive(Default)]
struct Seen {
    asked: Vec<(Token, u8)>,
    told: Vec<Tell>,
}
struct Person(Arc<Mutex<Seen>>);
impl Outside for Person {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Input { with } = what else { panic!("{what:?}") };
        self.0.lock().unwrap().asked.push((token, with));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|(t, _)| *t != token);
    }
    fn tell(&mut self, what: Tell) {
        self.0.lock().unwrap().told.push(what);
    }
}

struct Pc {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    back: Back,
    seen: Arc<Mutex<Seen>>,
}

fn pc() -> Pc {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("i8042", Made::of::<Keyboard>(Setup::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x60)));
    machine.place(&slot, 1, Some((Space::PORTS, 0x64)));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(Person(seen.clone()))
    });
    machine.reset(&slot, Reset::On);
    Pc { door: machine.door(), machine, slot, back: back.unwrap(), seen }
}

impl Pc {
    fn out(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    /// All that waits, and that each byte interrupts by the line of whose it is.
    fn all(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        loop {
            let status = self.get(0x64);
            if status & 1 == 0 {
                return all;
            }
            let lines = self.slot.holds().0;
            assert_eq!((lines[0], lines[1]), (status & 0x20 == 0, status & 0x20 != 0), "{status:x}");
            all.push(self.get(0x60));
        }
    }
    fn set_mode(&mut self, mode: u8) {
        self.out(0x64, 0x60);
        self.out(0x60, mode);
    }
    fn keys(&mut self, values: &[u8]) -> Vec<u8> {
        for v in values {
            self.out(0x60, *v);
        }
        self.all()
    }
    fn mouse(&mut self, values: &[u8]) -> Vec<u8> {
        let mut all = Vec::new();
        for v in values {
            self.out(0x64, 0xd4);
            self.out(0x60, *v);
            all.extend(self.all());
        }
        all
    }
    /// Whether it had asked for it.
    fn does(&mut self, what: &[Input]) -> bool {
        let with = if matches!(what[0], Input::Key { .. }) { inputs::KEYS } else { inputs::MOVES };
        let token = {
            let mut seen = self.seen.lock().unwrap();
            let Some(n) = seen.asked.iter().position(|(_, w)| *w == with) else { return false };
            seen.asked.remove(n).0
        };
        self.back.answer(token, Answer::Input(what.into()));
        true
    }
    fn key(&mut self, usage: u32, down: bool) -> Vec<u8> {
        assert!(self.does(&[Input::Key { usage: 7 << 16 | usage, down }]));
        self.all()
    }
}

#[test]
fn its_controller() {
    let mut p = pc();
    assert_eq!((p.get(0x64), p.get(0x60)), (0x18, 0));
    p.out(0x64, 0xaa);
    assert_eq!((p.get(0x64), p.all()), (0x1d, vec![0x55]));
    for (command, answer) in [(0x20, 3), (0xa9, 0), (0xab, 0), (0xc0, 0x80), (0xd0, 0xcf)] {
        p.out(0x64, command);
        assert_eq!(p.all(), [answer], "{command:x}");
    }
    p.out(0x64, 0xd3);
    p.out(0x60, 0x77);
    assert_eq!((p.get(0x64), p.all(), p.get(0x60)), (0x3d, vec![0x77], 0x77));
    // The line 20 of the addresses.
    assert!(p.slot.holds().0[2]);
    p.out(0x64, 0xd1);
    p.out(0x60, 0xdd);
    assert!(!p.slot.holds().0[2]);
    p.out(0x64, 0xdf);
    assert!(p.slot.holds().0[2]);
    // It starts the machine again.
    let restarts = |p: &Pc| p.seen.lock().unwrap().told.iter().filter(|t| **t == Tell::Restart).count();
    p.out(0x64, 0xff);
    assert_eq!(restarts(&p), 0);
    p.out(0x64, 0xfe);
    assert_eq!(restarts(&p), 1);
}

#[test]
fn its_keys() {
    let mut p = pc();
    assert_eq!(p.keys(&[0xf2]), [0xfa, 0xab, 0x83]);
    assert_eq!((p.key(4, true), p.key(4, false)), (vec![0x1c], vec![0xf0, 0x1c]));
    p.set_mode(0x43);
    assert_eq!((p.key(4, true), p.key(4, false)), (vec![0x1e], vec![0x9e]));
    assert_eq!((p.key(0x52, true), p.key(0x52, false)), (vec![0xe0, 0x48], vec![0xe0, 0xc8]));
    // F7 is twice in the table.
    assert_eq!((p.key(0x40, true), p.key(0x40, false)), (vec![0x41], vec![0xc1]));
    assert_eq!((p.key(0x48, true), p.key(0x48, false)), (vec![0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0xc5], vec![]));
    assert_eq!((p.key(0x46, true), p.key(0x46, false)), (vec![0xe0, 0x2a, 0xe0, 0x37], vec![0xe0, 0xb7, 0xe0, 0xaa]));
    p.key(0xe2, true);
    assert_eq!((p.key(0x46, true), p.key(0x46, false)), (vec![0xb8, 0x38, 0x54], vec![0xd4, 0xb8, 0x38]));
    p.key(0xe2, false);
    // As they are, in the three sets.
    p.set_mode(3);
    assert_eq!(p.key(0x48, true), [0xe1, 0x14, 0x77, 0xe1, 0xf0, 0x14, 0xf0, 0x77]);
    assert_eq!(p.keys(&[0xf0, 3]), [0xfa]);
    assert_eq!((p.key(0x52, true), p.key(0x52, false)), (vec![0x63], vec![0xf0, 0x63]));
    assert_eq!(p.keys(&[0xf0, 0]), [0xfa, 3]);
    p.keys(&[0xf0, 1]);
    assert_eq!((p.key(0x52, true), p.key(0x52, false)), (vec![0xe0, 0x48], vec![0xe0, 0xc8]));
    // Two lights, and none after it starts again.
    p.keys(&[0xed, 6]);
    assert_eq!(p.seen.lock().unwrap().told.last(), Some(&Tell::Lights(lights::NUMBERS | lights::CAPITALS)));
    assert_eq!(p.keys(&[0xff]), [0xfa, 0xaa]);
    assert_eq!(p.seen.lock().unwrap().told.last(), Some(&Tell::Lights(0)));
    // It says nothing while it is off.
    p.keys(&[0xf5]);
    assert!(p.key(5, true).is_empty());
}

#[test]
fn it_waits_for_the_guest() {
    let mut p = pc();
    p.out(0x64, 0xad);
    let mut pressed = 0;
    while p.does(&[Input::Key { usage: 7 << 16 | 5, down: true }, Input::Key { usage: 7 << 16 | 5, down: false }]) {
        pressed += 1;
    }
    assert_eq!((pressed, p.get(0x64) & 1), (6, 0));
    p.out(0x64, 0xae);
    assert_eq!(p.all(), [0x32, 0xf0, 0x32].repeat(6));
    assert!(p.does(&[Input::Key { usage: 7 << 16 | 5, down: true }]), "it asks again");
}

#[test]
fn a_key_that_stays_down() {
    let mut p = pc();
    p.key(4, true);
    assert_eq!(p.machine.next_due(), Some(Ns(500_000_000)));
    p.machine.step(Ns(500_000_000)).unwrap();
    assert_eq!(p.machine.next_due(), Some(Ns(500_000_000 + 91_666_666)));
    p.machine.step(Ns(600_000_000)).unwrap();
    assert_eq!(p.machine.next_due(), None, "the guest does not read");
    assert_eq!(p.all(), [0x1c]);
    p.machine.step(Ns(700_000_000)).unwrap();
    assert_eq!((p.all(), p.key(4, false), p.machine.next_due()), (vec![0x1c], vec![0xf0, 0x1c], None));
}

#[test]
fn its_mouse() {
    let mut p = pc();
    assert_eq!(p.mouse(&[0xff]), [0xfa, 0xaa, 0]);
    assert!(p.does(&[Input::Move { right: 5, down: 5 }]));
    assert!(p.all().is_empty(), "it is off");
    assert_eq!(p.mouse(&[0xf4, 0xe9]), [0xfa, 0xfa, 0x20, 2, 100]);
    assert!(p.does(&[Input::Move { right: 200, down: 3 }]));
    assert_eq!(p.all(), [0x28, 127, 253, 8, 73, 0]);
    assert!(p.does(&[Input::Button { button: 0, down: true }, Input::Button { button: 0, down: false }]));
    assert_eq!(p.all(), [9, 0, 0, 8, 0, 0]);
    // With a wheel, and with two.
    assert_eq!(p.mouse(&[0xf3, 200, 0xf3, 100, 0xf3, 80, 0xf2]), [&[0xfa; 7][..], &[3]].concat());
    assert!(p.does(&[Input::Wheel { away: 1, right: 0 }]));
    assert_eq!(p.all(), [8, 0, 0, 255]);
    p.mouse(&[0xf3, 200, 0xf3, 200, 0xf3, 80]);
    assert!(p.does(&[Input::Wheel { away: 0, right: 1 }, Input::Button { button: 4, down: true }]));
    assert_eq!(p.all(), [8, 0, 0, 0x7f, 8, 0, 0, 0x20]);
    assert_eq!(p.mouse(&[0xeb]), [0xfa, 8, 0, 0, 0x20]);
    assert_eq!(p.mouse(&[0x01]), [0xfe]);
    // What did not fit comes when there is room, and until then nothing more is asked for.
    assert!(p.does(&[Input::Move { right: 1000, down: 0 }]));
    assert!(!p.does(&[Input::Move { right: 1, down: 0 }]));
    let far: u32 = p.all().chunks(4).map(|c| u32::from(c[1])).sum();
    assert_eq!(far, 1000);
    assert!(p.does(&[Input::Move { right: 1, down: 0 }]));
}

#[test]
fn an_interrupt_that_was_asked_for_is_not_taken_back() {
    let mut p = pc();
    assert!(p.does(&[Input::Key { usage: 7 << 16 | 4, down: true }]));
    assert_eq!(p.slot.holds().0, [true, false, true]);
    p.out(0x64, 0xad);
    assert_eq!(p.slot.holds().0, [true, false, true]);
    p.get(0x60);
    p.out(0x64, 0xae);
    assert_eq!(p.slot.holds().0, [false, false, true]);
}
