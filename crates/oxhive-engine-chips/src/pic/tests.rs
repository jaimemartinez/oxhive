// Own
use super::*;
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pic>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pic>(&(), &[include_str!("states/1.hex")]);
}

const ACK: Space = Space(100);

struct Pair {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}

/// As a PC leaves them: vectors 0x08 and 0x70, all open.
fn pair() -> Pair {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("pic", KIND.make(&Options::default()).unwrap()).unwrap();
    for (area, at) in [(0, 0x20), (1, 0xa0), (ELCR, 0x4d0)] {
        machine.place(&slot, area, Some((Space::PORTS, at)));
    }
    machine.place(&slot, ACKNOWLEDGE, Some((ACK, 0)));
    machine.reset(&slot, Reset::On);
    let mut p = Pair { door: machine.door(), machine, slot };
    p.begin(1);
    p
}

impl Pair {
    fn begin(&mut self, fourth: u8) {
        for (port, base, other) in [(0x20, 0x08, 4), (0xa0, 0x70, 2)] {
            self.set(port, 0x11);
            for word in [base, other, fourth] {
                self.set(port + 1, word);
            }
        }
    }
    fn set(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.slot, n, high);
    }
    fn pulse(&self, n: u16) {
        self.line(n, true);
        self.line(n, false);
    }
    fn out(&self, n: usize) -> bool {
        self.slot.holds().0.get(n) == Some(&true)
    }
    /// What a processor does: the vector, if there is something.
    fn take(&mut self) -> Option<u8> {
        self.out(0).then(|| {
            let mut b = [0];
            self.door.read(ACK, 0, &mut b);
            b[0]
        })
    }
}

#[test]
fn the_most_urgent_goes_first_and_waits_for_nobody_below() {
    let mut p = pair();
    p.pulse(6);
    p.pulse(4);
    assert_eq!(p.take(), Some(0x0c));
    assert_eq!(p.take(), None, "6 waits for the end of 4");
    p.pulse(1);
    assert_eq!(p.take(), Some(0x09), "1 does not");
    p.set(0x20, 0x20);
    assert_eq!(p.take(), None);
    p.set(0x20, 0x20);
    assert_eq!(p.take(), Some(0x0e));
    p.set(0x20, 0x0b);
    assert_eq!(p.get(0x20), 0x40);
    p.set(0x20, 0x66);
    assert_eq!(p.get(0x20), 0);
}

#[test]
fn the_second_one_goes_through_the_first() {
    let mut p = pair();
    p.pulse(12);
    p.pulse(8);
    assert_eq!(p.get(0x20), 4);
    assert_eq!(p.take(), Some(0x70));
    assert_eq!(p.take(), None);
    p.set(0xa0, 0x20);
    assert_eq!(p.take(), None, "the first one has not ended");
    p.set(0x20, 0x20);
    assert_eq!(p.take(), Some(0x74));
    // The line 2 of the outside is nobody's.
    p.set(0xa0, 0x20);
    p.set(0x20, 0x20);
    p.pulse(2);
    assert_eq!(p.take(), None);
}

#[test]
fn one_that_goes_away_leaves_a_seven() {
    let mut p = pair();
    let mut b = [0];
    p.door.read(ACK, 0, &mut b);
    assert_eq!(b, [0x0f]);
    // By level, and only the second one had it.
    p.set(0x4d1, 0xff);
    assert_eq!((p.get(0x4d0), p.get(0x4d1)), (0, 0xde));
    p.line(11, true);
    assert!(p.out(0));
    p.line(11, false);
    p.door.read(ACK, 0, &mut b);
    assert_eq!(b, [0x77]);
}

#[test]
fn by_level_it_asks_until_it_is_quiet() {
    let mut p = pair();
    p.set(0x4d0, 0xff);
    assert_eq!(p.get(0x4d0), 0xf8);
    p.line(5, true);
    for _ in 0..3 {
        assert_eq!(p.take(), Some(0x0d));
        p.set(0x20, 0x20);
    }
    p.line(5, false);
    assert_eq!(p.take(), None);
}

#[test]
fn it_ends_by_itself_and_turns() {
    let mut p = pair();
    p.begin(3);
    p.set(0x20, 0x80);
    for n in [3, 4, 3] {
        p.pulse(3);
        p.pulse(4);
        let first = p.take();
        assert_eq!(first, Some(0x08 + n), "the last one served goes last");
        // The other one is left for the next turn.
        assert_eq!(p.take(), Some(0x08 + 7 - n));
        p.set(0x20, if n == 3 { 0xc3 } else { 0xc4 });
    }
}

#[test]
fn asked_by_hand() {
    let mut p = pair();
    p.pulse(3);
    p.set(0x20, 0x0c);
    assert_eq!(p.get(0x20), 0x83);
    assert_eq!((p.get(0x20), p.out(0)), (0, false), "only once");
    p.set(0x20, 0x0c);
    assert_eq!(p.get(0x21), 0);
}

#[test]
fn a_mask_does_not_lose_an_edge_and_says_when_more_of_them_are_no_use() {
    let mut p = pair();
    p.set(0x21, 1);
    assert!(!p.out(DEAF.into()), "the next one is noted");
    p.pulse(0);
    assert_eq!((p.out(0), p.out(DEAF.into()), p.get(0x20)), (false, true, 1));
    p.set(0x21, 0);
    assert_eq!((p.out(DEAF.into()), p.take()), (false, Some(0x08)));
    p.set(0x21, 1);
    assert!(!p.out(DEAF.into()));
}
