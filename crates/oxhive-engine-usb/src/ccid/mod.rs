// Spec: docs/engine-specs/usb-ccid.md
// Public: Universal Serial Bus Device Class: Smart Card CCID 1.1, USB-IF, April 2005
// Public: ISO/IEC 7816-3
//! A reader of smart cards with one slot, `usb-ccid`. Its card is at the other end of a cable (`ccid-card-passthru`), where a program has it: with nobody there the slot is empty.
//!
//! What comes by the cable is of somebody else, as what comes from the guest: no length in it is believed.
use crate::describe::{Config, Description, End, Face, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::Way;
use oxhive_engine_base::{Answer, Ask, Kind, Letters, Lines, Opt, Options, Refused, Request, Reset, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usb<Reader>>();

/// The line where the program says that a cable has been put in the slot (1) or taken out (0).
pub const CABLE: u16 = Usb::<Reader>::IN;

const PACKET: u64 = 64;
const HEAD: usize = 10;
/// So long is a message of the guest, and what comes by the cable.
const MOST: usize = 65536;
/// Of the cable: what, whose, and how much follows.
const TOP: usize = 12;
const ANSWERS: usize = 8;
/// More than this does not wait for the cable.
const QUEUE: usize = 1 << 18;
const ATR: usize = 40;

/// What is said by the cable.
mod says {
    pub const INIT: u32 = 1;
    pub const ERROR: u32 = 2;
    pub const READER: u32 = 3;
    pub const NO_READER: u32 = 4;
    pub const CARD: u32 = 5;
    pub const NO_CARD: u32 = 6;
    pub const ORDER: u32 = 7;
}
const GOOD: u32 = 0;
const BAD: u32 = 1;
const NOBODY: u32 = 0xffff_ffff;

/// Why an order failed.
const MUTE: u8 = 0xfe;
const HARDWARE: u8 = 0xfb;
const BUSY: u8 = 0xe0;

state! {
    pub struct ReaderState: "usb-ccid", version 1 {
        next: Ask,
        /// There is a cable, and somebody at its other end.
        cable: bool,
        there: bool,
        hears: Option<Ask>,
        looks: Option<Ask>,
        /// What it knew when it asked.
        looked: bool,
        sends: Option<Ask>,
        going: u8,
        /// What waits for the cable, and what came by it and is not whole.
        sent: Vec<u8>,
        heard: Vec<u8>,
        /// The answer to reset of the card that there is.
        card: Option<Vec<u8>>,
        power: bool,
        /// The guest does not know that it came or went.
        changed: bool,
        protocol: u8,
        parameters: [u8; 7],
        gathered: Vec<u8>,
        /// Slot and number of the block that the card has.
        block: Option<(u8, u8)>,
        answers: Vec<Vec<u8>>,
        went: u32,
        /// The last one ended in a whole packet: an empty one says so.
        ends: bool,
    }
}

pub struct Reader {
    s: ReaderState,
}

const FIRST: [u8; 7] = [0x77, 0, 0, 0, 0, 0xfe, 0];

fn new_state(next: Ask) -> ReaderState {
    ReaderState {
        next,
        cable: false,
        there: false,
        hears: None,
        looks: None,
        looked: false,
        sends: None,
        going: 0,
        sent: vec![],
        heard: vec![],
        card: None,
        power: true,
        changed: false,
        protocol: 0,
        parameters: FIRST,
        gathered: vec![],
        block: None,
        answers: vec![],
        went: 0,
        ends: false,
    }
}

impl Gadget for Reader {
    const NAME: &'static str = "usb-ccid";
    type Setup = ();
    type State = ReaderState;
    /// The card and its cable are not of the machine.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "debug", kind: "number", about: "taken, and nothing changes" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<(), Refused> {
        o.number("debug").map(|_| ())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Reader { s: new_state(Ask(0)) })
    }
    fn about(&self) -> Description {
        let end = |address, attributes, interval| End { address, attributes, packet: PACKET as u16, interval, ..End::default() };
        let mut more = vec![54, 0x21, 0x10, 1, 0, 7];
        let word = |more: &mut Vec<u8>, v: u32| more.extend(v.to_le_bytes());
        for v in [1, 4000, 65536] {
            word(&mut more, v);
        }
        more.push(0);
        for v in [9600, 115_200] {
            word(&mut more, v);
        }
        more.push(0);
        for v in [254, 0, 0, 0x0001_04fe, 65554] {
            word(&mut more, v);
        }
        more.extend([0xff, 0xff, 0, 0, 1, 1]);
        let face = Face { class: [0xb, 0, 0], name: 4, more, ends: vec![end(0x81, 3, 255), end(0x82, 2, 0), end(3, 2, 0)], ..Face::default() };
        let shown = Shown { usb: 0x110, class: [0; 3], packet: PACKET as u8, configs: vec![Config { value: 1, name: 0, attributes: 0xe0, power: 50, faces: vec![face] }] };
        let names = ["QEMU", "QEMU USB CCID", "1", "CCID Interface"];
        Description { vendor: 0x8e6, product: 0x4433, release: 0, names: [1, 2, 3], speeds: [None, Some(shown), None, None], strings: (1..).zip(names.map(Into::into)).collect(), microsoft: None }
    }
    fn state(&mut self) -> &mut ReaderState {
        &mut self.s
    }
    fn check(&self, s: &ReaderState) -> Result<(), Refused> {
        let answers = s.answers.len() > ANSWERS || s.answers.iter().any(|a| a.len() > MOST + HEAD) || s.answers.first().map_or(0, Vec::len) < s.went as usize;
        let cable = s.sent.len() > QUEUE + MOST + TOP || s.heard.len() > MOST + TOP + 32 || usize::from(s.going) > s.sent.len() || s.sends.is_some() != (s.going != 0);
        if answers || cable || s.gathered.len() > MOST || s.protocol > 1 || s.card.as_ref().is_some_and(|c| !is_whole(c)) {
            return Err(Refused::new("a reader of cards is as it cannot be"));
        }
        Ok(())
    }
    fn lines(&self) -> [Vec<Lines>; 2] {
        [vec![Lines { name: "ccid-bus", first: CABLE, count: 1 }], vec![]]
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
        if let Some(ask) = self.s.looks {
            cx.ask(ask, Request::Link { seen: self.s.looked });
        }
        if let Some(ask) = self.s.sends {
            // Half of a message twice would break all that comes after it.
            cx.unsure(ask);
        }
    }
    fn reset(&mut self, _: Reset, _: &mut Wire<'_, '_>) {
        self.forget();
        (self.s.power, self.s.protocol, self.s.parameters) = (true, 0, FIRST);
    }
    fn port_reset(&mut self, _: &mut Wire<'_, '_>) {
        self.forget();
    }

    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        match (p.packet.way, p.packet.end) {
            (Way::In, 1) => {
                if !std::mem::take(&mut self.s.changed) {
                    return Reply::Nothing;
                }
                let now = [0x50, 2 | u8::from(self.s.card.is_some())];
                cx.put(p.pieces, 0, &now).map_or(Reply::Failed, |n| Reply::Done(n as u32))
            }
            (Way::In, 2) => self.give(p, cx),
            (Way::Out, 3) => self.take(p, cx),
            _ => Reply::Stall,
        }
    }

    fn message(&mut self, _: u16, _: u64, is: u64, cx: &mut Wire<'_, '_>) {
        for ask in [self.s.hears.take(), self.s.looks.take(), self.s.sends.take()].into_iter().flatten() {
            cx.forget(ask);
        }
        (self.s.cable, self.s.there, self.s.going) = (is != 0, false, 0);
        self.gone(cx);
        if self.s.cable {
            self.look(cx);
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        let ask = Some(ask);
        if self.s.sends == ask {
            self.s.sent.drain(..usize::from(self.s.going));
            (self.s.sends, self.s.going) = (None, 0);
            self.send(cx);
            self.listen(cx);
        } else if self.s.hears == ask {
            self.s.hears = None;
            match answer {
                Answer::Letters(all) => {
                    self.s.heard.extend(all.as_slice());
                    self.parse(cx);
                }
                Answer::Break => self.s.heard.clear(),
                // Nobody will ever say anything more.
                _ => return self.gone(cx),
            }
            self.send(cx);
            self.listen(cx);
        } else if self.s.looks == ask {
            self.s.looks = None;
            let up = if let Answer::Link(up) = answer { *up } else { true };
            if up != self.s.there {
                self.s.there = up;
                if up {
                    // It begins to speak without waiting to be spoken to.
                    let mut hello = b"VSCD".to_vec();
                    hello.extend([0, 0, 0, 2, 0, 0, 0, 0]);
                    self.say(says::INIT, NOBODY, &hello);
                    self.send(cx);
                    self.listen(cx);
                } else {
                    self.gone(cx);
                }
            }
            if matches!(answer, Answer::Link(_)) {
                self.look(cx);
            }
        }
    }
}

const HEAR: Request = Request::Listen { most: 32 };

/// Whether an answer to reset has all that it says that it has.
fn is_whole(atr: &[u8]) -> bool {
    protocol(atr).is_some()
}
/// The protocol that it offers first, if it is whole.
fn protocol(atr: &[u8]) -> Option<u8> {
    let (first, about) = (*atr.first()?, *atr.get(1)?);
    if !matches!(first, 0x3b | 0x3f) || atr.len() > ATR {
        return None;
    }
    let (mut more, mut at, mut found) = (about >> 4, 2, None);
    loop {
        at += (more & 7).count_ones() as usize;
        if more & 8 == 0 {
            break;
        }
        let next = *atr.get(at)?;
        found = found.or(Some(next & 15));
        at += 1;
        more = next >> 4;
    }
    (at + usize::from(about & 15) <= atr.len()).then_some(found.unwrap_or(0))
}
fn word(b: &[u8], n: usize) -> u32 {
    b.get(4 * n..4 * n + 4).and_then(|w| w.try_into().ok()).map_or(0, u32::from_be_bytes)
}

impl Reader {
    /// What was under way for the guest.
    fn forget(&mut self) {
        let s = &mut self.s;
        s.gathered.clear();
        s.answers.clear();
        (s.block, s.went, s.ends) = (None, 0, false);
    }

    // The cable.

    fn look(&mut self, cx: &mut Wire<'_, '_>) {
        let ask = self.s.next.take();
        (self.s.looks, self.s.looked) = (Some(ask), self.s.there);
        cx.ask(ask, Request::Link { seen: self.s.there });
    }
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.there && self.s.hears.is_none() && self.s.sent.len() <= MOST {
            let ask = self.s.next.take();
            self.s.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    fn say(&mut self, what: u32, whose: u32, more: &[u8]) {
        for v in [what, whose, more.len() as u32] {
            self.s.sent.extend(v.to_be_bytes());
        }
        self.s.sent.extend(more);
    }
    fn send(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.there && self.s.sends.is_none() && !self.s.sent.is_empty() {
            let ask = self.s.next.take();
            let n = self.s.sent.len().min(32);
            (self.s.sends, self.s.going) = (Some(ask), n as u8);
            cx.ask(ask, Request::Send(Letters::of(&self.s.sent[..n])));
        }
    }
    /// Whoever had the card is not there.
    fn gone(&mut self, cx: &mut Wire<'_, '_>) {
        self.s.heard.clear();
        // One that is going goes whole.
        self.s.sent.truncate(self.s.going.into());
        self.card(None, cx);
    }
    fn parse(&mut self, cx: &mut Wire<'_, '_>) {
        while self.s.heard.len() >= TOP {
            let [what, whose, len] = [0, 1, 2].map(|n| word(&self.s.heard, n));
            let len = len as usize;
            if len > MOST {
                // Where the next one begins cannot be known.
                self.s.there = false;
                return self.gone(cx);
            }
            if self.s.heard.len() < TOP + len {
                return;
            }
            let all: Vec<u8> = self.s.heard.drain(..TOP + len).collect();
            let more = &all[TOP..];
            let answers = |s: &mut Self, code: u32| s.say(says::ERROR, whose, &code.to_be_bytes());
            match what {
                says::INIT if len < 12 => answers(self, BAD),
                // Ours went already.
                says::INIT => {}
                says::READER => self.say(says::ERROR, 0, &GOOD.to_be_bytes()),
                says::NO_READER | says::NO_CARD => {
                    self.card(None, cx);
                    answers(self, GOOD);
                }
                says::CARD if is_whole(more) => {
                    self.card(Some(more.to_vec()), cx);
                    answers(self, GOOD);
                }
                says::ORDER => self.block(Some(more), cx),
                says::ERROR if len < 4 => {}
                says::ERROR => self.block(None, cx),
                _ => answers(self, BAD),
            }
        }
    }
    fn card(&mut self, card: Option<Vec<u8>>, cx: &mut Wire<'_, '_>) {
        let was = self.s.card.is_some();
        if card.is_none() && !was {
            return;
        }
        self.s.card = card;
        self.s.changed = true;
        cx.ready(Way::In, 1, 0);
        if self.s.card.is_none() {
            // Whoever waited for it knows it, and nobody has half an answer.
            self.block(None, cx);
        }
    }
    /// The answer of the card to its block, or none.
    fn block(&mut self, bytes: Option<&[u8]>, cx: &mut Wire<'_, '_>) {
        let Some((slot, number)) = self.s.block.take() else { return };
        match bytes {
            Some(b) if b.len() <= MOST => self.answer(0x80, (slot, number), None, 0, b),
            _ => self.answer(0x80, (slot, number), Some(HARDWARE), 0, &[]),
        }
        cx.ready(Way::In, 2, 0);
    }

    // The guest.

    fn answer(&mut self, kind: u8, (slot, number): (u8, u8), error: Option<u8>, last: u8, more: &[u8]) {
        let card = match (&self.s.card, self.s.power) {
            (None, _) => 2,
            (_, false) => 1,
            _ => 0,
        };
        let mut b = vec![kind];
        b.extend((more.len() as u32).to_le_bytes());
        b.extend([slot, number, card | u8::from(error.is_some()) << 6, error.unwrap_or(0), last]);
        b.extend(more);
        self.s.answers.push(b);
    }
    fn take(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        // One place is for the block that the card has.
        if self.s.answers.len() + 1 >= ANSWERS {
            return Reply::Nothing;
        }
        let len = gadget::len(p.pieces);
        let had = self.s.gathered.len();
        if len > (MOST - had) as u64 {
            self.s.gathered.clear();
            return Reply::Stall;
        }
        if len == 0 && had == 0 {
            return Reply::Done(0);
        }
        self.s.gathered.resize(had + len as usize, 0);
        if cx.take(p.pieces, 0, &mut self.s.gathered[had..]).is_err() {
            self.s.gathered.clear();
            return Reply::Failed;
        }
        let b = &self.s.gathered;
        let whole = b.get(1..5).filter(|_| b.len() >= HEAD).and_then(|w| w.try_into().ok()).map(|w| HEAD as u64 + u64::from(u32::from_le_bytes(w)));
        let now = b.len() as u64;
        if whole == Some(now) {
            let b = std::mem::take(&mut self.s.gathered);
            self.order(&b);
            self.send(cx);
            cx.ready(Way::In, 2, 0);
        } else if !len.is_multiple_of(PACKET) || len == 0 || whole.is_some_and(|w| w < now) {
            self.s.gathered.clear();
            return Reply::Stall;
        }
        Reply::Done(len as u32)
    }
    /// A message, whole.
    fn order(&mut self, b: &[u8]) {
        let (who, more) = ((b[5], b[6]), &b[HEAD..]);
        // There is only the first slot.
        let slot = if who.0 == 0 { None } else { Some(5) };
        match b[0] {
            0x62 => {
                let atr = self.s.card.clone().filter(|_| slot.is_none());
                if let Some(atr) = atr {
                    (self.s.power, self.s.protocol, self.s.parameters) = (true, protocol(&atr).filter(|p| *p < 2).unwrap_or(0), [0; 7]);
                    self.answer(0x80, who, None, 0, &atr);
                } else {
                    self.answer(0x80, who, slot.or(Some(MUTE)), 0, &[]);
                }
            }
            0x63 | 0x65 => {
                if b[0] == 0x63 && slot.is_none() {
                    self.s.power = false;
                }
                self.answer(0x81, who, slot, 0, &[]);
            }
            0x6f => {
                let no = if self.s.card.is_none() || !self.s.power {
                    Some(MUTE)
                } else if self.s.block.is_some() || self.s.sent.len() > QUEUE {
                    Some(BUSY)
                } else {
                    None
                };
                if let Some(no) = slot.or(no) {
                    return self.answer(0x80, who, Some(no), 0, &[]);
                }
                self.s.block = Some(who);
                self.say(says::ORDER, 0, more);
            }
            0x61 | 0x6c | 0x6d => {
                let mut wrong = slot;
                if b[0] == 0x6d && slot.is_none() {
                    (self.s.protocol, self.s.parameters) = (0, FIRST);
                } else if b[0] == 0x61 && slot.is_none() {
                    if b[7] > 1 {
                        wrong = Some(0);
                    } else {
                        self.s.protocol = b[7];
                        self.s.parameters = [0; 7];
                        let n = more.len().min(7);
                        self.s.parameters[..n].copy_from_slice(&more[..n]);
                    }
                }
                let (p, all) = (self.s.protocol, self.s.parameters);
                self.answer(0x82, who, wrong, p, &all[..if p == 0 { 5 } else { 7 }]);
            }
            _ => self.answer(0x81, who, slot.or(Some(0)), 0, &[]),
        }
    }
    fn give(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if std::mem::take(&mut self.s.ends) {
            return Reply::Done(0);
        }
        let Some(first) = self.s.answers.first() else { return Reply::Nothing };
        let left = &first[(self.s.went as usize).min(first.len())..];
        let Ok(n) = cx.put(p.pieces, 0, &left[..left.len().min(gadget::len(p.pieces) as usize)]) else { return Reply::Failed };
        self.s.went += n as u32;
        if n == left.len() {
            // If it filled what the guest gave, nothing else tells that it is over.
            self.s.ends = n as u64 == gadget::len(p.pieces) && (first.len() as u64).is_multiple_of(PACKET);
            self.s.answers.remove(0);
            self.s.went = 0;
            cx.ready(Way::Out, 3, 0);
        }
        Reply::Done(n as u32)
    }
}
