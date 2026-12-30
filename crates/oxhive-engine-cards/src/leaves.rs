// Own
//! The packets that a card has already told its guest are gone, and that wait for their turn in the cable. For the cards whose drivers look for the end right after they ask.
use crate::wire::{Asks, Wire};
use oxhive_engine_base::{Packet, Refused, Work, state};

const MOST: usize = 32;

state! {
    #[derive(Default)]
    pub struct Leaves: "leaves", version 1 {
        waiting: Vec<Packet>,
    }
}

impl Leaves {
    pub fn check(&self) -> Result<(), Refused> {
        if self.waiting.len() > MOST { Err(Refused::new("there are more packets waiting to go than a card keeps")) } else { Ok(()) }
    }
    pub fn has_room(&self) -> bool {
        self.waiting.len() < MOST
    }
    /// One more. An empty one is nothing.
    pub fn put(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.waiting.push(Packet { bytes: bytes.into(), work: Work::default() });
        }
    }
    /// The first one goes, if none is on its way.
    pub fn go(&mut self, wire: &mut Wire, cx: &mut impl Asks) {
        if !wire.is_sending() && !self.waiting.is_empty() {
            wire.send(self.waiting.remove(0), cx);
        }
    }
}

/// How many descriptors are looked at in one call. The rest are after a while.
pub const AT_ONCE: usize = 1024;
/// That while, in ns.
pub const REST: u64 = 10_000;
