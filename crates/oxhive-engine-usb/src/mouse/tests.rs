// Own
use super::*;
use crate::hid::testing::{Hand, setup};
use oxhive_engine_base::{Input, trial};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Mouse>(&setup::<Is>(&[]));
    trial::laws::<Mouse>(&setup::<Is>(&[("usb_version", "1"), ("serial", "one"), ("msos-desc", "off")]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mouse>(&setup::<Is>(&[]), &[include_str!("states/1.hex")]);
}

#[test]
fn it_says_how_much_it_moved_and_loses_nothing() {
    let mut h = Hand::new::<Is>();
    assert_eq!(h.asks(), None);
    h.does(&[Input::Move { right: 100, down: -3 }, Input::Move { right: 200, down: 1 }]);
    assert_eq!(h.asks().unwrap(), [0, 127, 0xfe, 0]);
    assert_eq!(h.asks().unwrap(), [0, 127, 0, 0]);
    assert_eq!(h.asks().unwrap(), [0, 46, 0, 0]);
    assert_eq!(h.asks(), None);
}
