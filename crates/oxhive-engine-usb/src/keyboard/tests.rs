// Own
use super::*;
use crate::hid::testing::{Hand, setup};
use oxhive_engine_base::{Input, trial};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Keyboard>(&setup::<Is>(&[]));
    trial::laws::<Keyboard>(&setup::<Is>(&[("usb_version", "1"), ("serial", "one"), ("msos-desc", "off")]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Keyboard>(&setup::<Is>(&[]), &[include_str!("states/1.hex")]);
}

fn key(usage: u32, down: bool) -> Input {
    Input::Key { usage: (7 << 16 | usage), down }
}

#[test]
fn it_says_each_key_one_after_another() {
    let mut h = Hand::new::<Is>();
    h.does(&[key(0xe1, true), key(4, true), key(4, true), key(4, false), key(0xe1, false)]);
    for want in [[2, 0, 0, 0], [2, 0, 4, 0], [2, 0, 0, 0], [0, 0, 0, 0]] {
        assert_eq!(h.asks().unwrap()[..4], want);
    }
    assert_eq!(h.asks(), None);
}

#[test]
fn no_key_stays_down_for_ever() {
    let mut h = Hand::new::<Is>();
    // Many more than fit before the guest looks.
    for k in 4..40 {
        h.does(&[key(k, true)]);
    }
    for k in 4..39 {
        h.does(&[key(k, false)]);
    }
    let mut last = vec![];
    while let Some(r) = h.asks() {
        last = r;
    }
    assert_eq!(last, [0, 0, 39, 0, 0, 0, 0, 0]);
}

#[test]
fn more_keys_than_fit_are_said_so() {
    let mut h = Hand::new::<Is>();
    for k in 4..11 {
        h.does(&[key(k, true)]);
    }
    let all: Vec<_> = (0..7).map(|_| h.asks().unwrap()).collect();
    assert_eq!(all[5], [0, 0, 4, 5, 6, 7, 8, 9]);
    assert_eq!(all[6], [0, 0, 1, 1, 1, 1, 1, 1]);
}
