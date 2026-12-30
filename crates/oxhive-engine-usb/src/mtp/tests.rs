// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::Status;
use oxhive_engine_base::{Made, Packet, Token, trial};

type Whole = Usb<Mtp>;
const SETUP: Setup = Setup { microsoft: true };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Whole>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Whole>(&SETUP, &[include_str!("states/1.hex")]);
}

struct Bench {
    hand: Hand,
    hears: Option<Token>,
}
impl Bench {
    fn new() -> Bench {
        let mut hand = Hand::of(Made::of::<Whole>(SETUP).unwrap(), Speed::High);
        hand.request(Request { what: 9, value: 1, index: 0, len: 0 }, &[]).unwrap();
        let mut b = Bench { hand, hears: None };
        b.sent(Answer::Done);
        b
    }
    /// The last that it said, and it has this answer.
    fn sent(&mut self, answer: Answer) -> Vec<u8> {
        let mut last = vec![];
        for (token, what) in self.hand.asked() {
            match what {
                oxhive_engine_base::Request::Transmit { bytes: Frame::Own(b), .. } => {
                    last = b.to_vec();
                    self.hand.tells(token, answer.clone());
                }
                oxhive_engine_base::Request::Hear { .. } => self.hears = Some(token),
                _ => {}
            }
        }
        last
    }
    fn says(&mut self, what: u8, turn: u8, more: &[u8]) {
        let bytes = [&[what, turn][..], more].concat();
        let hears = self.hears.take().unwrap();
        self.hand.tells(hears, Answer::Packets([Packet { bytes: bytes.into(), work: Work::default() }].into()));
        self.sent(Answer::Done);
    }
}

#[test]
fn an_order_and_its_answer() {
    let mut b = Bench::new();
    assert_eq!(b.hand.get(1, 512), Err(Status::Nothing));
    assert_eq!(b.hand.put(2, &[9; 12]), Status::Good);
    let order = b.sent(Answer::Done);
    let turn = order[1];
    assert_eq!((order[0], &order[2..]), (says::LAST, &[9; 12][..]));
    // In several parts, that fill what the guest gives exactly.
    b.says(says::MORE, turn, &[1; 512]);
    b.says_last_after_reading(turn);
    // One of another turn is nothing.
    b.says(says::LAST, turn.wrapping_sub(1), &[3; 4]);
    assert_eq!(b.hand.get(1, 512), Err(Status::Nothing));
    b.says(says::EVENT, turn, &[4; 16]);
    assert_eq!((b.hand.get(3, 64).unwrap(), b.hand.get(3, 64)), (vec![4; 16], Err(Status::Nothing)));
}
impl Bench {
    fn says_last_after_reading(&mut self, turn: u8) {
        assert_eq!(self.hand.get(1, 512).unwrap(), [1; 512]);
        self.sent(Answer::Done);
        self.says(says::LAST, turn, &[2; 512]);
        assert_eq!([(); 3].map(|()| self.hand.get(1, 512).map(|b| b.len())), [Ok(512), Ok(0), Err(Status::Nothing)]);
        self.sent(Answer::Done);
    }
}

#[test]
fn out_of_its_turn() {
    let mut b = Bench::new();
    b.hand.put(2, &[9; 12]);
    let turn = b.sent(Answer::Done)[1];
    b.says(says::LAST, turn, &[1; 12]);
    assert_eq!(b.hand.put(2, &[9; 12]), Status::Stall);
    // It cancels, and what was for it goes.
    b.hand.request(Request { what: 0x2164, value: 0, index: 0, len: 6 }, &[1, 0x40, 0, 0, 0, 0]).unwrap();
    assert_eq!(b.sent(Answer::Done), [says::CANCEL, turn.wrapping_add(1)]);
    assert_eq!(b.hand.get(1, 512), Err(Status::Nothing));
    // Nobody knows whether an order was heard.
    b.hand.put(2, &[9; 12]);
    b.sent(Answer::Unknown);
    assert_eq!((b.hand.get(1, 512), b.hand.get(1, 512)), (Err(Status::Stall), Err(Status::Nothing)));
}
