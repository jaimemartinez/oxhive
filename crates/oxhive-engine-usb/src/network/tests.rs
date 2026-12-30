// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::{Speed, Status};
use oxhive_engine_base::{Made, Packet, Token, trial};

fn setup() -> Setup {
    Card::setup(&Options(vec![("mac".into(), "52:54:00:aa:bb:cc".into())])).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Network>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Network>(&setup(), &[include_str!("states/1.hex")]);
}

fn hand(config: u8) -> Hand {
    let mut h = Hand::of(Made::of::<Network>(setup()).unwrap(), Speed::Full);
    h.request(Request { what: 9, value: config.into(), index: 0, len: 0 }, &[]).unwrap();
    h
}
/// The frames that it sends, and whether it waits for others.
fn sent(h: &mut Hand) -> (Vec<(Token, Vec<u8>)>, Option<Token>) {
    let (mut all, mut hears) = (vec![], None);
    for (token, what) in h.asked() {
        match what {
            oxhive_engine_base::Request::Transmit { bytes: Frame::Own(b), .. } => all.push((token, b.to_vec())),
            oxhive_engine_base::Request::Hear { .. } => hears = Some(token),
            _ => {}
        }
    }
    (all, hears)
}
fn frame(len: usize) -> Packet {
    Packet { bytes: vec![0x5a; len].into(), work: Work::default() }
}

#[test]
fn it_speaks_as_the_standard_says() {
    let mut h = hand(CDC);
    let address = h.request(Request { what: 0x8006, value: 0x303, index: 0x409, len: 64 }, &[]).unwrap();
    assert_eq!(address[2..].iter().step_by(2).copied().collect::<Vec<u8>>(), b"525400aabbcc");
    // Until its interface is chosen it does not listen.
    assert!(sent(&mut h).1.is_none());
    h.request(Request { what: 0x10b, value: 1, index: 1, len: 0 }, &[]).unwrap();
    let hears = sent(&mut h).1.unwrap();
    // It tells of its cable once.
    assert_eq!(h.get(1, 16).unwrap(), [0xa1, 0, 1, 0, 1, 0, 0, 0]);
    assert_eq!(h.get(1, 16), Err(Status::Nothing));
    // A frame in packets, and one that ends in a full one.
    assert_eq!((h.put(2, &[1; 64]), h.put(2, &[2; 10])), (Status::Good, Status::Good));
    assert_eq!(sent(&mut h).0[0].1, [&[1; 64][..], &[2; 10]].concat());
    assert_eq!((h.put(2, &[1; 64]), h.put(2, &[])), (Status::Good, Status::Good));
    assert_eq!(sent(&mut h).0[0].1, [1; 64]);
    h.tells(hears, Answer::Packets([frame(100), frame(64)].into()));
    assert_eq!([64; 5].map(|n| h.get(2, n).map(|b| b.len())), [Ok(64), Ok(36), Ok(64), Ok(0), Err(Status::Nothing)]);
    assert!(sent(&mut h).1.is_some());
}

#[test]
fn it_speaks_as_windows_wants() {
    let mut h = hand(RNDIS);
    let order = |h: &mut Hand, what: &[u32]| {
        let b = words(what);
        h.request(Request { what: 0x2100, value: 0, index: 0, len: b.len() as u16 }, &b).map(|_| {
            let b = h.request(Request { what: 0xa101, value: 0, index: 0, len: 1024 }, &[]).unwrap();
            (0..b.len() / 4).map(|n| word(&b, n).unwrap()).collect::<Vec<u32>>()
        })
    };
    assert_eq!(order(&mut h, &[2, 24, 7, 1, 0, 0x4000]).unwrap()[..4], [0x8000_0002, 52, 7, 0]);
    // Its address, and an object that it does not know.
    assert_eq!(order(&mut h, &[4, 28, 8, 0x0101_0101, 0, 0, 0]).unwrap(), [0x8000_0004, 30, 8, 0, 6, 16, 0xaa00_5452]);
    assert_eq!(order(&mut h, &[4, 28, 8, 5, 0, 0, 0]).unwrap(), [0x8000_0004, 24, 8, 0xc000_00bb, 0, 0]);
    // Bytes that are not in the message, and a message that is none.
    assert!(order(&mut h, &[5, 32, 9, 0x0001_010e, 4, 0xffff_fff0, 0, 15]).is_err());
    assert!(order(&mut h, &[77, 8]).is_err());
    assert!(sent(&mut h).1.is_none());
    assert_eq!(order(&mut h, &[5, 32, 9, 0x0001_010e, 4, 20, 0, 15]).unwrap(), [0x8000_0005, 16, 9, 0]);
    let hears = sent(&mut h).1.unwrap();
    // Two frames in one packet, with a byte at the end that is of nobody.
    let one = |fill: u8| [words(&[1, 47, 36, 3, 0, 0, 0, 0, 0, 0, 0]), vec![fill; 3]].concat();
    assert_eq!(h.put(2, &[one(1), one(2), vec![0]].concat()), Status::Good);
    assert_eq!(sent(&mut h).0.iter().map(|s| s.1.clone()).collect::<Vec<_>>(), [[1; 3], [2; 3]]);
    // A length that cannot be stops nothing of what comes after.
    assert_eq!(h.put(2, &words(&[1, 0, 36, 3, 0])), Status::Good);
    assert_eq!(h.put(2, &one(3)), Status::Good);
    assert_eq!(sent(&mut h).0[0].1, [3; 3]);
    h.tells(hears, Answer::Packets([frame(100)].into()));
    let b = h.get(2, 2048).unwrap();
    assert_eq!((b.len(), word(&b, 1), word(&b, 3)), (144, Some(144), Some(100)));
}

#[test]
fn a_network_that_is_slow() {
    let mut h = hand(CDC);
    h.request(Request { what: 0x10b, value: 1, index: 1, len: 0 }, &[]).unwrap();
    for _ in 0..SENDS {
        assert_eq!(h.put(2, &[1; 20]), Status::Good);
    }
    assert_eq!(h.put(2, &[1; 20]), Status::Nothing);
    let (all, _) = sent(&mut h);
    assert_eq!(all.len(), SENDS);
    h.tells(all[0].0, Answer::Done);
    assert_eq!(h.put(2, &[1; 20]), Status::Good);
}
