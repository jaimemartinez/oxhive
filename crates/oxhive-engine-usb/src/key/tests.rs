// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::{Speed, Status};
use oxhive_engine_base::{Made, Packet, Token, trial};

type Real = Usb<Key<false>>;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Real>(&());
    trial::laws::<Usb<Key<true>>>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Real>(&(), &[include_str!("states/1.hex")]);
}

fn hand() -> Hand {
    let mut h = Hand::of(Made::of::<Real>(()).unwrap(), Speed::Full);
    h.request(Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
    h
}
fn asks(h: &mut Hand) -> (usize, Option<Token>) {
    let (mut sent, mut hears) = (0, None);
    for (token, what) in h.asked() {
        match what {
            oxhive_engine_base::Request::Transmit { .. } => sent += 1,
            oxhive_engine_base::Request::Hear { .. } => hears = Some(token),
            _ => {}
        }
    }
    (sent, hears)
}
/// One that begins, of so many bytes.
fn first(channel: u32, len: u16, nonce: u8) -> [u8; 64] {
    let mut b = [nonce; 64];
    b[..4].copy_from_slice(&channel.to_le_bytes());
    b[4] = 0x86;
    b[5..7].copy_from_slice(&len.to_be_bytes());
    b
}
fn says(b: [u8; 64]) -> Answer {
    Answer::Packets([Packet { bytes: b[..].into(), work: Work::default() }].into())
}

#[test]
fn it_hears_only_its_own() {
    let mut h = hand();
    // Nobody listens before something is asked.
    assert_eq!(asks(&mut h), (0, None));
    assert_eq!(h.put(1, &first(ANYBODY, 8, 7)), Status::Good);
    let (sent, hears) = asks(&mut h);
    assert_eq!(sent, 1);
    // The answer to a program of the node.
    h.tells(hears.unwrap(), says(first(ANYBODY, 17, 9)));
    assert_eq!(h.get(1, 64), Err(Status::Nothing));
    let hears = asks(&mut h).1.unwrap();
    h.tells(hears, says(first(ANYBODY, 17, 7)));
    assert_eq!(h.get(1, 64).unwrap(), first(ANYBODY, 17, 7));
    // And it listens no more.
    assert_eq!(asks(&mut h), (0, None));
}

#[test]
fn a_long_answer_comes_whole() {
    let mut h = hand();
    h.put(1, &first(5, 1, 0));
    let hears = asks(&mut h).1.unwrap();
    h.tells(hears, says(first(5, 57 + 60, 0)));
    let mut more = [0; 64];
    more[0] = 5;
    for n in 0..2 {
        more[4] = n;
        let hears = asks(&mut h).1.unwrap();
        h.tells(hears, says(more));
    }
    assert_eq!(asks(&mut h).1, None);
    assert_eq!([(); 4].map(|()| h.get(1, 64).is_ok()), [true, true, true, false]);
}

#[test]
fn one_that_is_taken_out_goes() {
    let mut h = hand();
    h.put(1, &first(5, 1, 0));
    let hears = asks(&mut h).1.unwrap();
    h.tells(hears, Answer::Failed);
    assert!(!h.is_plugged());
}
