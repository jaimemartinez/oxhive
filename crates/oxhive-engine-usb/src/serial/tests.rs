// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::{Speed, Status};
use oxhive_engine_base::{Made, Token, trial};

type Port = Usb<Serial<false>>;

fn setup(always: bool) -> Setup {
    Setup { always, serial: None, place: None }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Port>(&setup(false));
    trial::laws::<Port>(&setup(true));
    trial::laws::<Usb<Serial<true>>>(&setup(false));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Port>(&setup(false), &[include_str!("states/1.hex")]);
}

#[test]
fn how_fast_it_goes() {
    // 9600, 115200, 921600 and the two that are apart.
    let all = [(0x4138, 0), (0x001a, 0), (0x8003, 0), (0, 0), (1, 0), (0xc001, 1)];
    assert_eq!(all.map(|(v, i)| rate(v | i << 16)), [9600, 115_384, 923_076, 3_000_000, 2_000_000, 1_600_000]);
}

fn open(always: bool) -> Hand {
    let mut h = Hand::of(Made::of::<Port>(setup(always)).unwrap(), Speed::Full);
    if always {
        h.request(Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
    }
    h
}
type Asked = (Option<Token>, Option<(Token, Vec<u8>)>, Option<Token>);
/// The one that listens, what it sends, and the one that looks.
fn asks(h: &mut Hand) -> Asked {
    let mut all = (None, None, None);
    for (token, what) in h.asked() {
        match what {
            oxhive_engine_base::Request::Listen { .. } => all.0 = Some(token),
            oxhive_engine_base::Request::Send(l) => all.1 = Some((token, l.as_slice().to_vec())),
            oxhive_engine_base::Request::Link { .. } => all.2 = Some(token),
            _ => {}
        }
    }
    all
}

#[test]
fn letters_go_and_come() {
    let mut h = open(true);
    let ask = asks(&mut h).0.unwrap();
    assert_eq!(h.get(1, 64), Err(Status::Nothing));
    h.tells(ask, Answer::Letters(Letters::of(&[7; 32])));
    let ask = asks(&mut h).0.unwrap();
    h.tells(ask, Answer::Letters(Letters::of(&[8; 32])));
    // Each packet begins with how the port is.
    let b = h.get(1, 512).unwrap();
    assert_eq!((b.len(), b[..3].to_vec(), b[62..68].to_vec()), (68, vec![0xb1, 0, 7], vec![8, 8, 0xb1, 0, 8, 8]));
    let ask = asks(&mut h).0.unwrap();
    h.tells(ask, Answer::Break);
    assert_eq!(h.get(1, 64).unwrap(), [0xb1, 0x10]);
    assert_eq!(h.get(1, 64), Err(Status::Nothing));

    assert_eq!(h.put(2, &[1; 40]), Status::Good);
    let (token, first) = asks(&mut h).1.unwrap();
    assert_eq!(first, [1; 32]);
    h.tells(token, Answer::Done);
    assert_eq!(asks(&mut h).1.unwrap().1, [1; 8]);
    // An odd format, and one that it does not have.
    assert!(h.request(Request { what: 0x4004, value: 0x0107, index: 0, len: 0 }, &[]).is_ok());
    assert!(h.request(Request { what: 0x4004, value: 0x0808, index: 0, len: 0 }, &[]).is_err());
    assert_eq!(h.request(Request { what: 0xc005, value: 0, index: 0, len: 2 }, &[]).unwrap(), [0xb1, 0x60]);
}

#[test]
fn it_goes_with_who_is_at_the_other_end() {
    let mut h = open(false);
    let (hears, _, looks) = asks(&mut h);
    assert!(hears.is_none() && !h.is_plugged());
    h.tells(looks.unwrap(), Answer::Link(true));
    assert!(h.is_plugged());
    let (hears, _, looks) = asks(&mut h);
    assert!(hears.is_some());
    h.tells(looks.unwrap(), Answer::Link(false));
    assert!(!h.is_plugged());
}
