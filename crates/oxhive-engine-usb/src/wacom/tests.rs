// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::Speed;
use oxhive_engine_base::{Made, trial};

fn setup() -> Setup {
    Pen::setup(&Options::default()).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Wacom>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Wacom>(&setup(), &[include_str!("states/1.hex")]);
}

#[test]
fn a_mouse_until_its_driver_wants_the_pen() {
    let mut h = Hand::of(Made::of::<Wacom>(setup()).unwrap(), Speed::Full);
    h.request(Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
    assert_eq!(h.request(Request { what: 0x8106, value: 0x2200, index: 0, len: 255 }, &[]).unwrap(), REPORT);
    // At the beginning it says how it is.
    assert_eq!(h.asks().unwrap(), [0, 0, 0, 0]);
    assert_eq!(h.asks(), None);
    h.does(&[Input::Move { right: 200, down: -3 }, Input::Button { button: 1, down: true }]);
    assert_eq!(h.asks().unwrap(), [2, 127, 0xfd, 0]);
    assert_eq!(h.asks().unwrap(), [2, 73, 0, 0]);
    h.request(Request { what: 0x2109, value: 0x302, index: 0, len: 2 }, &[2, 2]).unwrap();
    assert!(!h.waits());
    assert_eq!(h.request(Request { what: 0xa101, value: 0x302, index: 0, len: 2 }, &[]).unwrap(), [0, 2]);
    assert_eq!(h.asks(), None);
    h.does(&[Input::At { x: Input::EDGE, y: Input::EDGE }, Input::Button { button: 1, down: false }, Input::Button { button: 0, down: true }]);
    let [w, l, a, b] = [5040u16.to_le_bytes(), 3780u16.to_le_bytes()].concat()[..] else { panic!() };
    assert_eq!(h.asks().unwrap(), [2, w, l, a, b, 0, 0]);
    // Without its report nothing is changed.
    assert!(h.request(Request { what: 0x2109, value: 0x302, index: 0, len: 0 }, &[]).is_err());
}
