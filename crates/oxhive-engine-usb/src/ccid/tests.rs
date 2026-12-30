// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::{Speed, Status};
use oxhive_engine_base::{Made, Token, trial};

type Whole = Usb<Reader>;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Whole>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Whole>(&(), &[include_str!("states/1.hex")]);
}

struct Bench {
    hand: Hand,
    hears: Option<Token>,
    looks: Option<Token>,
    sent: Vec<u8>,
}
impl Bench {
    fn new() -> Bench {
        let mut hand = Hand::of(Made::of::<Whole>(()).unwrap(), Speed::Full);
        hand.request(crate::wire::Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
        hand.message(CABLE, 0, 1);
        let mut b = Bench { hand, hears: None, looks: None, sent: vec![] };
        b.serve();
        let looks = b.looks.take().unwrap();
        b.hand.tells(looks, Answer::Link(true));
        b.serve();
        b
    }
    /// Takes all that goes by the cable.
    fn serve(&mut self) {
        loop {
            let mut any = false;
            for (token, what) in self.hand.asked() {
                match what {
                    Request::Send(l) => {
                        self.sent.extend(l.as_slice());
                        self.hand.tells(token, Answer::Done);
                        any = true;
                    }
                    Request::Listen { .. } => self.hears = Some(token),
                    Request::Link { .. } => self.looks = Some(token),
                    _ => {}
                }
            }
            if !any {
                return;
            }
        }
    }
    fn says(&mut self, what: u32, len: u32, more: &[u8]) {
        let mut all: Vec<u8> = [what, 0, len].iter().flat_map(|v| v.to_be_bytes()).collect();
        all.extend(more);
        for some in all.chunks(32) {
            let Some(token) = self.hears.take() else { return };
            self.hand.tells(token, Answer::Letters(Letters::of(some)));
            self.serve();
        }
    }
    fn order(&mut self, kind: u8, number: u8, more: &[u8]) -> Status {
        let mut b = vec![kind];
        b.extend((more.len() as u32).to_le_bytes());
        b.extend([0, number, 0, 0, 0]);
        b.extend(more);
        let s = self.hand.put(3, &b);
        self.serve();
        s
    }
}
const CARD: [u8; 4] = [0x3b, 0x02, 0x14, 0x50];

#[test]
fn a_card_from_beginning_to_end() {
    let mut b = Bench::new();
    assert_eq!(std::mem::take(&mut b.sent), [0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 12, b'V', b'S', b'C', b'D', 0, 0, 0, 2, 0, 0, 0, 0]);
    // Without a card it does not wake up.
    b.order(0x62, 1, &[]);
    assert_eq!(b.hand.get(2, 512).unwrap(), [0x80, 0, 0, 0, 0, 0, 1, 0x42, 0xfe, 0]);
    assert_eq!(b.hand.get(1, 8), Err(Status::Nothing));
    b.says(says::CARD, 4, &CARD);
    assert_eq!(std::mem::take(&mut b.sent), [0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
    assert_eq!((b.hand.get(1, 8).unwrap(), b.hand.get(1, 8)), (vec![0x50, 3], Err(Status::Nothing)));
    b.order(0x62, 2, &[]);
    assert_eq!(b.hand.get(2, 512).unwrap(), [&[0x80, 4, 0, 0, 0, 0, 2, 0, 0, 0][..], &CARD].concat());
    // A block, and another one before it has its answer.
    b.order(0x6f, 3, &[1, 2, 3]);
    assert_eq!(std::mem::take(&mut b.sent), [0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 3, 1, 2, 3]);
    b.order(0x6f, 4, &[1]);
    assert_eq!(b.hand.get(2, 512).unwrap()[6..9], [4, 0x40, BUSY]);
    b.says(says::ORDER, 2, &[0x90, 0]);
    assert_eq!(b.hand.get(2, 512).unwrap(), [0x80, 2, 0, 0, 0, 0, 3, 0, 0, 0, 0x90, 0]);
    // It is taken out with a block under way.
    b.order(0x6f, 5, &[1]);
    b.says(says::NO_CARD, 0, &[]);
    assert_eq!(b.hand.get(2, 512).unwrap()[6..9], [5, 0x42, HARDWARE]);
    assert_eq!(b.hand.get(1, 8).unwrap(), [0x50, 2]);
}

#[test]
fn lengths_that_are_not_true() {
    let mut b = Bench::new();
    b.sent.clear();
    // An init that is short, an answer to reset that is not whole, one that nobody knows.
    for (what, more) in [(says::INIT, &[1, 2][..]), (says::CARD, &[0x3b, 0x0f, 1]), (9, &[])] {
        b.says(what, more.len() as u32, more);
        assert_eq!(std::mem::take(&mut b.sent)[12..], [0, 0, 0, 1]);
    }
    b.says(says::ERROR, 2, &[0, 0]);
    assert!(b.sent.is_empty() && b.hears.is_some());
    b.says(says::CARD, 4, &CARD);
    // After one that is too long nothing of the cable is believed.
    b.says(says::ORDER, u32::MAX, &[]);
    assert!(b.hears.is_none());
    b.order(0x65, 1, &[]);
    assert_eq!(b.hand.get(2, 64).unwrap()[7], 2);
    // And from the guest.
    assert_eq!(b.hand.put(3, &[0x65, 9, 0, 0, 0, 0, 1, 0, 0, 0]), Status::Stall);
    assert_eq!(b.hand.put(3, &[0x65; 9]), Status::Stall);
    assert_eq!(b.order(0x65, 2, &[]), Status::Good);
}

#[test]
fn a_message_in_several_packets() {
    let mut b = Bench::new();
    b.says(says::CARD, 4, &CARD);
    b.sent.clear();
    let mut all = vec![0x6f, 118, 0, 0, 0, 0, 7, 0, 0, 0];
    all.resize(128, 5);
    assert_eq!((b.hand.put(3, &all[..64]), b.hand.put(3, &all[64..])), (Status::Good, Status::Good));
    b.serve();
    assert_eq!(b.sent.len(), TOP + 118);
    b.says(says::ORDER, 54, &[9; 54]);
    // It ends in a whole packet, and an empty one says so.
    assert_eq!([(); 3].map(|()| b.hand.get(2, 64).map(|b| b.len())), [Ok(64), Ok(0), Err(Status::Nothing)]);
}
