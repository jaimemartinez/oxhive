// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::{Speed, Status};
use oxhive_engine_base::{Made, trial};

fn setup(of: &[(&str, &str)]) -> Setup {
    let all = of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    Card::setup(&Options(all)).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Audio>(&setup(&[]));
    trial::laws::<Audio>(&setup(&[("multi", "on"), ("buffer", "768")]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Audio>(&setup(&[]), &[include_str!("states/1.hex")]);
}

/// It is in use, with that alternative.
fn plays(of: &[(&str, &str)], alternate: u16) -> Hand {
    let mut h = Hand::of(Made::of::<Audio>(setup(of)).unwrap(), Speed::Full);
    h.request(Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
    h.request(Request { what: 0x10b, value: alternate, index: 1, len: 0 }, &[]).unwrap();
    h
}
fn heard(h: &mut Hand) -> Vec<Sound> {
    h.told().into_iter().map(|t| if let Tell::Sound(s) = t { s } else { panic!("{t:?}") }).collect()
}

#[test]
fn what_it_says_of_itself() {
    for (multi, control, all) in [("off", 0x2b, 113), ("on", 0x37, 113 + 12 + 2 * 43)] {
        let c = Card::new(setup(&[("multi", multi)])).unwrap();
        let b = c.about().descriptor(Speed::Full, 2, 0, false).unwrap();
        // The configuration, the interface of the control, and what it has.
        assert_eq!((b[14], b[23], b.len(), u16::from_le_bytes([b[2], b[3]])), (1, control, all, all as u16));
    }
}

#[test]
fn packets_go_out_together_and_one_after_another() {
    let mut h = plays(&[], 1);
    let mut all = vec![];
    for n in 0..16u8 {
        assert_eq!(h.put_timed(1, &[n; 192]), Status::Good);
        h.step(1_000_000);
        all.extend(heard(&mut h));
    }
    assert_eq!(all.iter().map(|s| (s.at.0, s.bytes.len(), s.bytes[0], s.sides, s.rate, s.loud)).collect::<Vec<_>>(), [(16_000_000, 1536, 0, 2, 48000, [240; 2]), (24_000_000, 1536, 8, 2, 48000, [240; 2])]);
    // One alone does not stay inside for ever, and then there is silence and nothing to do.
    h.put_timed(1, &[9; 192]);
    h.step(1_000_000_000);
    let s = heard(&mut h);
    assert_eq!((s.len(), s[0].at.0, s[0].bytes.len()), (1, 32_000_000, 192));
    assert!(h.sleeps());
    // It begins again from there.
    h.put_timed(1, &[9; 192]);
    h.step(1_000_000_000);
    assert_eq!(heard(&mut h)[0].at.0, 1_016_000_000 + 16_000_000);
}

#[test]
fn one_that_goes_too_fast_or_is_of_another_size_is_not_heard() {
    let mut h = plays(&[], 1);
    for _ in 0..200 {
        assert_eq!(h.put_timed(1, &[1; 192]), Status::Good);
        assert_eq!(h.put_timed(1, &[1; 100]), Status::Good);
    }
    // It has room for 32, and the first one is 16 ahead.
    assert_eq!(heard(&mut h).iter().map(|s| s.bytes.len()).sum::<usize>(), 16 * 192);
    // The end is not there with nothing chosen.
    h.request(Request { what: 0x10b, value: 0, index: 1, len: 0 }, &[]).unwrap();
    assert_eq!(h.put_timed(1, &[1; 192]), Status::Stall);
}

#[test]
fn its_volumes() {
    let mut h = plays(&[("multi", "on")], 2);
    let ask = |what: u16, value: u16| Request { what: 0xa100 | what, value, index: 0x200, len: 2 };
    let set = |value: u16, len: u16| Request { what: 0x2101, value, index: 0x200, len };
    assert_eq!(h.request(ask(0x81, 0x201), &[]).unwrap(), 0u16.to_le_bytes());
    assert_eq!([0x82, 0x83, 0x84].map(|w| h.request(ask(w, 0x208), &[]).unwrap()), [[1, 0x80], [0, 8], [0x88, 0]]);
    assert!(h.request(ask(0x81, 0x200), &[]).is_err() && h.request(ask(0x81, 0x209), &[]).is_err());
    h.request(set(0x202, 2), &0x8000u16.to_le_bytes()).unwrap();
    assert!(h.request(set(0x202, 0), &[]).is_err() && h.request(set(0x202, 1), &[0]).is_err());
    for v in 0..=255 {
        assert_eq!(from_decibels(as_decibels(v)), v);
    }
    let all: Vec<u8> = (0..288).flat_map(|_| 255i16.to_le_bytes()).collect();
    h.put_timed(1, &all);
    // What was given before is heard as it was.
    h.request(set(0x100, 1), &[1]).unwrap();
    h.put_timed(1, &all);
    h.step(1_000_000_000);
    let s = heard(&mut h);
    let first: Vec<i16> = s[0].bytes.as_chunks::<2>().0[..6].iter().map(|b| i16::from_le_bytes(*b)).collect();
    assert_eq!((first, s[0].loud, s[1].loud, s[1].at.0 - s[0].at.0), (vec![240, 0, 240, 240, 240, 240], [256; 2], [0; 2], 1_000_000));
}
