// Own
use super::*;
use crate::hid::testing::{Hand, setup};
use oxhive_engine_base::{Input, trial};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Tablet>(&setup::<Is>(&[]));
    trial::laws::<Tablet>(&setup::<Is>(&[("usb_version", "1"), ("serial", "one"), ("msos-desc", "off")]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Tablet>(&setup::<Is>(&[]), &[include_str!("states/1.hex")]);
}

#[test]
fn it_says_where_the_pointer_is() {
    let mut h = Hand::new::<Is>();
    assert_eq!(h.asks(), None);
    h.does(&[Input::At { x: 10, y: 0x1234 }, Input::At { x: 20, y: 0x9999 }, Input::Wheel { away: -2, right: 0 }]);
    assert_eq!(h.asks().unwrap(), [0, 20, 0, 0xff, 0x7f, 0xfe]);
    assert_eq!(h.asks(), None);
    // Nothing changed.
    h.does(&[Input::At { x: 20, y: 0x7fff }]);
    assert_eq!(h.asks(), None);
    h.does(&[Input::Button { button: 1, down: true }, Input::At { x: 0, y: 0 }, Input::Button { button: 1, down: false }]);
    // It was pressed where it was before, and taken there.
    assert_eq!(h.asks().unwrap(), [2, 20, 0, 0xff, 0x7f, 0]);
    assert_eq!(h.asks().unwrap(), [0, 0, 0, 0, 0, 0]);
    assert_eq!(h.asks(), None);
}

#[test]
fn a_guest_that_does_not_look_gets_the_last_place() {
    let mut h = Hand::new::<Is>();
    assert_eq!(h.asks(), None);
    for n in 0..100 {
        h.does(&[Input::Button { button: 0, down: n % 2 == 0 }, Input::At { x: n, y: n }]);
    }
    let mut last = None;
    let mut count = 0;
    while let Some(r) = h.asks() {
        (last, count) = (Some(r), count + 1);
    }
    assert!(count <= 17, "{count}");
    assert_eq!(last.unwrap(), [0, 99, 0, 99, 0, 0]);
}
