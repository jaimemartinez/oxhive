// Own
use super::*;
use std::sync::Arc;

const LUMINARY: Pl061Setup = Pl061Setup { luminary: true, up: 0, down: 0 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pl061>(&Pl061Setup::default());
    trial::laws::<Pl061>(&Pl061Setup { up: 0x0f, down: 0x30, ..Pl061Setup::default() });
    trial::laws::<Pl061>(&LUMINARY);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pl061>(&LUMINARY, &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(setup: Pl061Setup) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("gpio", Made::of::<Pl061>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.slot, n, high);
    }
    fn high(&self) -> bool {
        self.slot.holds().0.first() == Some(&true)
    }
    fn gives(&self) -> u8 {
        self.slot.holds().0.iter().skip(1).enumerate().fold(0, |all, (n, h)| all | u8::from(*h) << n)
    }
}

#[test]
fn what_cannot_be() {
    let no = |name: &str, value: &str| Pl061::setup(&Options(vec![(name.into(), value.into())])).and_then(Pl061::new).err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(no("pullups", "0x100"), "pullups property must be between 0 and 0xff");
    assert_eq!(no("pulldowns", "256"), "pulldowns property must be between 0 and 0xff");
    assert_eq!(no("pulldowns", "1"), "no bit may be set both in pullups and pulldowns");
}

#[test]
fn the_address_says_which_lines() {
    let mut c = chip(Pl061Setup { up: 0x0f, down: 0x30, ..Pl061Setup::default() });
    assert_eq!((c.gives(), c.get(0x3fc)), (0x0f, 0));
    c.set(0x400, 0x81);
    assert_eq!(c.gives(), 0x0e);
    c.set(0x3fc, 0xff);
    assert_eq!((c.gives(), c.get(0x3fc)), (0x8f, 0x81));
    c.set(0x80 << 2, 0);
    c.line(1, true);
    assert_eq!([c.get(0x3fc), c.get(1 << 2), c.get(2 << 2), c.get(0)], [3, 1, 2, 0]);
    // What the guest gives is seen by it, and not what comes by that line.
    c.line(0, true);
    c.set(1 << 2, 0);
    assert_eq!((c.get(0x3fc), c.gives()), (2, 0x0e));
    // One that is neither pulled nor moved stays as it was.
    c.set(0x80 << 2, 0x80);
    c.set(0x400, 0);
    assert_eq!((c.gives(), c.get(0x3fc)), (0x8f, 3));
    assert_eq!([0xfe0, 0xfe4, 0xfe8, 0xfec, 0xfd0, 0x500].map(|at| c.get(at)), [0x61, 0x10, 4, 0, 0, 0]);
}

#[test]
fn edges_and_levels() {
    let mut c = chip(Pl061Setup::default());
    c.set(0x410, 0xff);
    // Line 0 when it goes down, 1 when it goes up, 2 both, 3 while it is high, 4 while it is low.
    c.set(0x404, 0x18);
    c.set(0x408, 0x04);
    c.set(0x40c, 0x0a);
    assert_eq!((c.get(0x414), c.high()), (0x10, true));
    c.line(4, true);
    assert!(!c.high());
    for (n, up, down) in [(0, 0, 1), (1, 2, 0), (2, 4, 4)] {
        c.line(n, true);
        assert_eq!((c.get(0x418), c.high()), (up, up != 0), "{n}");
        c.set(0x41c, 0xff);
        c.line(n, false);
        assert_eq!((c.get(0x418), c.high()), (down, down != 0), "{n}");
        c.set(0x41c, 0xff);
    }
    // A level is not cleared while it is there.
    c.line(3, true);
    c.set(0x41c, 0xff);
    assert_eq!((c.get(0x414), c.high()), (8, true));
    c.set(0x410, 0);
    assert_eq!((c.get(0x414), c.get(0x418), c.high()), (8, 0, false));
    c.set(0x410, 8);
    c.line(3, false);
    assert!(!c.high());
    // What it does itself is no edge.
    c.set(0x410, 0xff);
    c.set(0x400, 4);
    c.set(0x3fc, 4);
    c.set(0x3fc, 0);
    c.set(0x400, 0);
    assert_eq!(c.get(0x414), 0);
}

#[test]
fn a_reset_with_a_line_that_is_held() {
    let mut c = chip(Pl061Setup::default());
    // By a line that is joined: what is put by hand is not told again.
    let key = c.machine.add("key", crate::gpio_key::KIND.make(&Options::default()).unwrap()).unwrap();
    c.machine.join(&key, 0, &c.slot, 3);
    c.machine.set_line(&key, 0, true);
    c.machine.reset(&c.slot, Reset::Machine);
    assert_eq!([c.get(0x3fc), c.get(0x414)], [8, 0]);
}

#[test]
fn the_one_of_luminary() {
    let mut c = chip(LUMINARY);
    let all = |c: &mut Chip| (0..11).map(|n| c.get(0x500 + 4 * n)).collect::<Vec<_>>();
    assert_eq!((all(&mut c), c.gives()), (vec![0xff, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, 0], 0));
    c.set(0x524, 0);
    assert_eq!(c.get(0x524), 0xff);
    c.set(0x520, 0x1acc_e551);
    c.set(0x524, 0x0f);
    c.set(0x420, 0xff);
    c.set(0x520, 1);
    assert_eq!([0x520, 0x524, 0x420].map(|at| c.get(at)), [1, 0x0f, 0x0f]);
    c.set(0x504, 3);
    c.set(0x510, 0xf0);
    assert_eq!((c.gives(), [0x500, 0x504].map(|at| c.get(at))), (0xf0, [0xfc, 3]));
    c.set(0x514, 0x30);
    assert_eq!((c.gives(), c.get(0x510)), (0xc0, 0xc0));
    assert_eq!([0xfe0, 0xfe4, 0xfe8, 0xfec].map(|at| c.get(at)), [0x61, 0, 0x18, 1]);
}
