// Own
use super::*;
use crate::i2c::{pca9552::Pca9552, pca9554::Pca9554};

fn setup() -> Setup {
    let mut s = Setup::empty(2);
    s.ports[1].chip(0x63, None, (0..5).fold(Pca9552::new(), |c, n| c.joining(n, n + 5))).unwrap();
    s.ports[1].chip(0x25, None, Pca9554::new()).unwrap();
    s
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<PnvI2c>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<PnvI2c>(&setup(), &[include_str!("states/1.hex")]);
}

const FRESH: u64 = state::DONE | state::HIGH | 1 << 48;

fn order(address: u8, reads: bool, len: u16) -> u64 {
    order::START | order::ADDRESS | order::STOP | u64::from(address) << 49 | if reads { order::READS } else { 0 } | u64::from(len) << 32
}
fn made() -> PnvI2c {
    let mut c = PnvI2c::new(setup()).unwrap();
    c.s.mode = 1 << 42;
    c
}

#[test]
fn a_chip_is_written_and_read() {
    let mut c = made();
    assert_eq!(c.state_now(), FRESH);
    c.begins(order(0x25, false, 2));
    assert_eq!((c.state_now() & (state::DONE | state::WANTS), c.s.holds), (state::WANTS, Some(1)));
    [1, 0x5a].into_iter().for_each(|b| c.send(b));
    assert_eq!((c.state_now(), c.s.holds), (FRESH, None));
    c.begins(order(0x25, false, 1));
    c.send(1);
    c.begins(order(0x25, true, 3));
    assert_eq!(c.state_now() >> 32 & 0xff, 1);
    // An order before the end of this one.
    c.begins(order(0x25, true, 1));
    assert_ne!(c.s.state & state::NOT_VALID, 0);
    assert_eq!([c.take(), c.take(), c.take()], [0x5a; 3]);
    assert_eq!(c.s.state, state::DONE | state::NOT_VALID);
    c.take();
    assert_ne!(c.s.state & state::NOTHING_LEFT, 0);
}

#[test]
fn nobody_there_and_no_such_port() {
    let mut c = made();
    c.begins(order(0x40, false, 1));
    assert_eq!((c.s.state & state::NOBODY, c.s.bus_left, c.s.holds), (state::NOBODY, 0, None));
    c.send(1);
    assert_ne!(c.s.state & state::NOTHING_LEFT, 0);
    for (mode, order) in [(2 << 42, order(0x25, true, 1)), (1 << 42, 0)] {
        let mut c = made();
        c.s.mode = mode;
        c.begins(order);
        assert_ne!(c.s.state & state::NOT_VALID, 0);
    }
}

/// The two chips of the slots of PCI: what is switched on says so.
#[test]
fn a_slot_that_is_on_has_current() {
    let mut c = made();
    let pins = |c: &mut PnvI2c| {
        c.begins(order(0x63, false, 1));
        c.send(0x10);
        c.begins(order(0x63, true, 2));
        [c.take(), c.take()]
    };
    assert_eq!(pins(&mut c), [0xff, 0xff]);
    c.begins(order(0x63, false, 2));
    [6, 0x51].into_iter().for_each(|b| c.send(b));
    assert_eq!(pins(&mut c), [0xbd, 0xff]);
}
