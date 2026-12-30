// Spec: docs/engine-specs/usb-mtp.md
// Public: Media Transfer Protocol Specification 1.1, USB-IF, April 2011
//! A folder of the node as a media player: `usb-mtp`. Here are only its ends. Who understands the orders and looks in the folder is outside, and speaks with it in packets whose first two bytes are of [`says`]:
//!
//! - what the guest sends, one packet at a time; the next one waits until that one was taken;
//! - what goes to the guest, up to [`MOST`] bytes in each one.
//!
//! Each time that all is forgotten (its port is reset, the guest cancels) the second byte changes, and what comes with that of before is thrown away.
use crate::describe::{Config, Description, End, Face, Microsoft, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{Piece, Request, Speed, Way};
use oxhive_engine_base::{Answer, Ask, Frame, Kind, Opt, Options, Refused, Reset, Takes, Work, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usb<Mtp>>();

/// The first byte of what is said to whoever is outside, or by them.
pub mod says {
    /// More is to come.
    pub const MORE: u8 = 0;
    /// And with this it is over.
    pub const LAST: u8 = 1;
    /// To them, with no bytes: all that was under way is nothing. With a session or without it.
    pub const CANCEL: u8 = 2;
    pub const RESET: u8 = 3;
    /// By them: something that happened, for the end 3.
    pub const EVENT: u8 = 4;
    /// By them: that was not in its turn.
    pub const STALL: u8 = 5;
}
/// Of one packet, without those two bytes.
pub const MOST: usize = 1 << 16;
const EVENTS: usize = 64;

state! {
    pub struct MtpState: "usb-mtp", version 1 {
        next: Ask,
        hears: Option<Ask>,
        sends: Option<Ask>,
        turn: u8,
        /// What is for the guest, and whether that is all.
        data: Vec<u8>,
        last: bool,
        /// So much of the packet that waits is there.
        went: u64,
        /// So much of this has gone, to know whether an empty packet has to end it.
        total: u64,
        ends: bool,
        stalls: bool,
        events: Vec<Vec<u8>>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    microsoft: bool,
}
pub struct Mtp {
    setup: Setup,
    s: MtpState,
}

fn new_state(next: Ask, turn: u8) -> MtpState {
    MtpState { next, hears: None, sends: None, turn, data: vec![], last: false, went: 0, total: 0, ends: false, stalls: false, events: vec![] }
}

impl Gadget for Mtp {
    const NAME: &'static str = "usb-mtp";
    type Setup = Setup;
    type State = MtpState;
    /// Whoever looks in the folder is not of the machine, and it is told that this began again.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "msos-desc", kind: "yes", about: "what Windows asks besides (on)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        Ok(Setup { microsoft: o.yes("msos-desc")? != Some(false) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Mtp { setup, s: new_state(Ask(0), 0) })
    }
    fn about(&self) -> Description {
        let shown = |usb, packet, name| {
            let bulk = |address| End { address, attributes: 2, packet, ..End::default() };
            let ends = vec![bulk(0x81), bulk(2), End { address: 0x83, attributes: 3, packet: 64, interval: 10, ..End::default() }];
            let face = Face { class: [6, 1, 1], name: 4, ends, ..Face::default() };
            Some(Shown { usb, class: [0; 3], packet: 64, configs: vec![Config { value: 1, name, attributes: 0xa0, power: 2, faces: vec![face] }] })
        };
        let names = ["QEMU", "QEMU filesharing", "34617", "MTP", "Full speed config (usb 1.1)", "High speed config (usb 2.0)"];
        Description {
            vendor: 0x46f4,
            product: 4,
            release: 0,
            names: [1, 2, 3],
            speeds: [None, shown(0x200, 64, 5), shown(0x200, 512, 6), None],
            strings: (1..).zip(names.map(Into::into)).collect(),
            microsoft: self.setup.microsoft.then_some(Microsoft { compatible: "MTP", sleeps: true, label: None }),
        }
    }
    fn state(&mut self) -> &mut MtpState {
        &mut self.s
    }
    fn check(&self, s: &MtpState) -> Result<(), Refused> {
        if s.data.len() > MOST || s.events.len() > EVENTS || s.events.iter().any(|e| e.len() > 64) {
            return Err(Refused::new("it has more than it can have"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        if let Some(ask) = self.s.sends {
            // Whoever is outside now has not heard what came before.
            cx.unsure(ask);
        }
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        self.forget(says::RESET, cx);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.forget(says::RESET, cx);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        // It cancels what is under way; and it asks whether that is done, which it always is.
        match r.what {
            0x2164 if data.starts_with(&[1, 0x40]) => self.forget(says::CANCEL, cx),
            0x2166 => self.forget(says::RESET, cx),
            0xa167 => *data = vec![4, 0, 1, 0x20],
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }
    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        match (p.packet.way, p.packet.end) {
            (Way::Out, 2) => {
                if self.s.sends.is_some() {
                    return Reply::Nothing;
                }
                if self.s.stalls || !self.s.data.is_empty() || self.s.last || self.s.ends {
                    // An order before it has taken what it asked for with the one of before.
                    self.s.stalls = false;
                    return Reply::Stall;
                }
                let len = gadget::len(p.pieces);
                let take = len.min(MOST as u64);
                let most = if cx.speed() == Speed::Full { 64 } else { 512 };
                let mut b = vec![0; 2 + take as usize];
                (b[0], b[1]) = (if !len.is_multiple_of(most) || len == 0 { says::LAST } else { says::MORE }, self.s.turn);
                if len > take {
                    // A controller never gives so much at once.
                    return Reply::Failed;
                }
                if cx.take(p.pieces, 0, &mut b[2..]).is_err() {
                    return Reply::Failed;
                }
                self.send(&b, cx);
                Reply::Done(len as u32)
            }
            (Way::In, 1) => {
                if std::mem::take(&mut self.s.stalls) {
                    return Reply::Stall;
                }
                if std::mem::take(&mut self.s.ends) {
                    return Reply::Done(0);
                }
                if self.s.data.is_empty() && !self.s.last {
                    return Reply::Nothing;
                }
                self.s.went = 0;
                let reply = self.fill(p.pieces, cx);
                self.hear(cx);
                reply
            }
            (Way::In, 3) => {
                let Some(first) = self.s.events.first() else { return Reply::Nothing };
                let Ok(n) = cx.put(p.pieces, 0, first) else { return Reply::Failed };
                self.s.events.remove(0);
                self.hear(cx);
                Reply::Done(n as u32)
            }
            _ => Reply::Stall,
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        if self.s.sends == Some(ask) {
            self.s.sends = None;
            // It was not heard, or nobody knows.
            self.s.stalls |= *answer != Answer::Done;
            cx.ready(Way::Out, 2, 0);
            cx.ready(Way::In, 1, 0);
        } else if self.s.hears == Some(ask) {
            self.s.hears = None;
            let Answer::Packets(all) = answer else { return };
            for p in all.iter() {
                let [what, turn, more @ ..] = &p.bytes[..] else { continue };
                if *turn == self.s.turn {
                    self.came(*what, more, cx);
                }
            }
            self.hear(cx);
        }
    }
}

const HEAR: oxhive_engine_base::Request = oxhive_engine_base::Request::Hear { most: 1, takes: Takes { sum: false, cut: false } };

impl Mtp {
    fn forget(&mut self, what: u8, cx: &mut Wire<'_, '_>) {
        let s = &mut self.s;
        for ask in [s.hears, s.sends].into_iter().flatten() {
            cx.forget(ask);
        }
        *s = new_state(s.next, s.turn.wrapping_add(1));
        while let Some(n) = cx.waiting().first().map(|w| w.number) {
            cx.finish(n, Reply::Nothing);
        }
        let b = [what, self.s.turn];
        self.send(&b, cx);
        self.hear(cx);
    }
    fn send(&mut self, b: &[u8], cx: &mut Wire<'_, '_>) {
        let ask = self.s.next.take();
        self.s.sends = Some(ask);
        cx.ask(ask, oxhive_engine_base::Request::Transmit { bytes: Frame::Own(b.into()), work: Work::default() });
    }
    /// It wants more when the guest has taken what there was.
    fn hear(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.hears.is_none() && self.s.data.is_empty() && !self.s.last && self.s.events.len() < EVENTS {
            let ask = self.s.next.take();
            self.s.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    fn came(&mut self, what: u8, more: &[u8], cx: &mut Wire<'_, '_>) {
        match what {
            says::MORE | says::LAST if self.s.data.is_empty() && more.len() <= MOST => {
                self.s.data = more.to_vec();
                self.s.last = what == says::LAST;
                self.wake(cx);
            }
            says::EVENT if self.s.events.len() < EVENTS && more.len() <= 64 => {
                self.s.events.push(more.to_vec());
                cx.ready(Way::In, 3, 0);
            }
            says::STALL => {
                if let Some(n) = cx.waiting().first().map(|w| w.number) {
                    cx.finish(n, Reply::Stall);
                } else {
                    self.s.stalls = true;
                    cx.ready(Way::In, 1, 0);
                }
            }
            _ => {}
        }
    }
    /// The packet that waits goes on, or the guest is told that there is something.
    fn wake(&mut self, cx: &mut Wire<'_, '_>) {
        let Some((number, pieces)) = cx.waiting().first().map(|w| (w.number, w.pieces.clone())) else { return cx.ready(Way::In, 1, 0) };
        match self.fill(&pieces, cx) {
            Reply::Later => {}
            reply => cx.finish(number, reply),
        }
    }
    /// As much as there is in what is left of a packet. It is over when it is full, or with the last.
    fn fill(&mut self, pieces: &[Piece], cx: &mut Wire<'_, '_>) -> Reply {
        let whole = gadget::len(pieces);
        let n = self.s.data.len().min((whole.saturating_sub(self.s.went)) as usize);
        let Ok(n) = cx.put(pieces, self.s.went, &self.s.data[..n]) else { return Reply::Failed };
        self.s.data.drain(..n);
        self.s.went += n as u64;
        self.s.total += n as u64;
        let (went, is_full) = (self.s.went, self.s.went >= whole);
        let over = self.s.last && self.s.data.is_empty();
        if over {
            // If it filled what the guest gave, nothing else tells that it is over.
            self.s.ends = is_full && self.s.total.is_multiple_of(if cx.speed() == Speed::Full { 64 } else { 512 });
            (self.s.last, self.s.total) = (false, 0);
            cx.ready(Way::Out, 2, 0);
        }
        if over || is_full {
            self.s.went = 0;
            return Reply::Done(went as u32);
        }
        Reply::Later
    }
}
