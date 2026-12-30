// Own
use super::*;

fn order(m: &mut Memory, bytes: &[u8]) -> Vec<u8> {
    m.select();
    let out = bytes.iter().map(|b| m.exchange(*b)).collect();
    m.let_go();
    out
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Csm04>(&());
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Csm04>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn it_is_written_only_if_it_was_let() {
    let mut m = Memory::default();
    order(&mut m, &[2, 0, 0, 0, 1]);
    assert_eq!((order(&mut m, &[3, 0, 0, 0, 0])[4], order(&mut m, &[5, 0])[1]), (0xff, 0));
    order(&mut m, &[6]);
    assert_eq!(order(&mut m, &[5, 0])[1], 2);
    order(&mut m, &[2, 0, 0, 0xfe, 1, 2, 3]);
    // It is locked again after it, and what goes over its page is at its beginning.
    assert_eq!(order(&mut m, &[5, 0])[1], 0);
    assert_eq!(order(&mut m, &[3, 0, 0, 0xfe, 0, 0, 0])[4..], [1, 2, 0xff]);
    assert_eq!(order(&mut m, &[3, 0, 0, 0, 0])[4], 3);
    let (sector, bytes) = m.next_change().unwrap();
    assert_eq!((sector, bytes[0], bytes[0xfe], bytes[0xff]), (0, 3, 1, 2));
    assert!(m.next_change().is_none());
}

#[test]
fn an_address_over_its_end_begins_again() {
    let mut m = Memory::default();
    m.load(0, &[7]);
    assert_eq!(order(&mut m, &[3, 0xff, 0xff, 0xff, 0, 0])[4..], [0xff, 7]);
    // Nobody selected it.
    assert_eq!(m.exchange(5), 0xff);
    assert!(m.order.is_none());
}
