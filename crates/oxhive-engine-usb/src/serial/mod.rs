// Spec: docs/engine-specs/usb-serial.md
// Public: Universal Serial Bus Specification 2.0, USB-IF, April 2000
//! A serial port that is plugged in USB, as the FT232BM of FTDI: `usb-serial`, and `usb-braille`, that is the same for a display that is read with the fingers.
//!
//! Unless it is told to be always there, it is plugged while somebody is at the other end of the cable.
use crate::describe::{self, Config, Description, End, Face, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Answer, Ask, Kind, Letters, Opt, Options, Parity, Refused, Reset, Tell, signals, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usb<Serial<false>>>();

/// Each packet of its ends, and what comes first in one for the guest.
const PACKET: usize = 64;
const HEAD: usize = 2;
/// So many letters wait for the guest, and so many for the cable.
const HEARD: usize = 496;
const SENT: usize = 4096;
const NOBODY_LOOKS: u8 = signals::CLEAR_TO_SEND | signals::DATA_SET_READY | signals::CARRIER;

state! {
    pub struct SerialState: "usb-serial", version 1 {
        next: Ask,
        there: bool,
        looks: Option<Ask>,
        hears: Option<Ask>,
        signs: Option<Ask>,
        sends: Option<Ask>,
        /// How many of the first of those that `sends` has.
        going: u8,
        heard: Vec<u8>,
        broke: bool,
        signals: u8,
        /// The guest knows of them.
        told: bool,
        sent: Vec<u8>,
        /// Of the first packet that waits, so many letters are in `sent` already.
        went: u32,
        divisor: u32,
        format: u16,
        lines: u8,
        flow: u32,
        letters: [u8; 2],
        delay: u8,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    always: bool,
    serial: Option<String>,
    place: Option<String>,
}
/// With `BRAILLE`, that of Baum.
pub struct Serial<const BRAILLE: bool> {
    setup: Setup,
    s: SerialState,
}

fn new_state(next: Ask, there: bool) -> SerialState {
    SerialState {
        next,
        there,
        looks: None,
        hears: None,
        signs: None,
        sends: None,
        going: 0,
        heard: vec![],
        broke: false,
        signals: NOBODY_LOOKS,
        told: true,
        sent: vec![],
        went: 0,
        divisor: 312,
        format: 8,
        lines: 0,
        flow: 0,
        letters: [0; 2],
        delay: 16,
    }
}

/// The divisor comes with its eighths in another order.
fn rate(divisor: u32) -> u32 {
    let (whole, eighths) = (divisor & 0x3fff, [0, 4, 2, 1, 3, 5, 6, 7][(divisor >> 14 & 7) as usize]);
    match (whole, eighths) {
        (0, 0) => 3_000_000,
        (1, 0) => 2_000_000,
        _ => 24_000_000 / (8 * whole + eighths),
    }
}

impl<const BRAILLE: bool> Gadget for Serial<BRAILLE> {
    const NAME: &'static str = if BRAILLE { "usb-braille" } else { "usb-serial" };
    type Setup = Setup;
    type State = SerialState;
    /// Neither is the cable of the machine.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "always-plugged", kind: "yes", about: "it is there also with nobody at the other end (off)" },
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let always = o.yes("always-plugged")?;
        if BRAILLE && always.is_some() {
            return Err(Refused::new("Property 'usb-braille.always-plugged' not found"));
        }
        Ok(Setup { always: always == Some(true), serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = new_state(Ask(0), setup.always);
        Ok(Serial { setup, s })
    }
    fn about(&self) -> Description {
        let end = |address| End { address, attributes: 2, packet: PACKET as u16, ..End::default() };
        let face = Face { class: [0xff; 3], ends: vec![end(0x81), end(2)], ..Face::default() };
        let (product, name) = if BRAILLE { (0xfe72, "QEMU USB BAUM BRAILLE") } else { (0x6001, "QEMU USB SERIAL") };
        Description {
            vendor: 0x403,
            product,
            release: 0x400,
            names: [1, 2, 3],
            speeds: [None, Some(Shown { usb: 0x200, class: [0; 3], packet: 8, configs: vec![Config { value: 1, name: 0, attributes: 0xa0, power: 50, faces: vec![face] }] }), None, None],
            strings: vec![(1, "QEMU".into()), (2, name.into()), (3, describe::serial("1", &self.setup.serial, &self.setup.place))],
            microsoft: None,
        }
    }
    fn state(&mut self) -> &mut SerialState {
        &mut self.s
    }
    fn check(&self, s: &SerialState) -> Result<(), Refused> {
        if s.heard.len() > HEARD || s.sent.len() > SENT || usize::from(s.going) > s.sent.len() || s.sends.is_some() != (s.going != 0) || self.setup.always && !s.there {
            return Err(Refused::new("it has more than it can have"));
        }
        Ok(())
    }
    fn is_there(&self) -> bool {
        self.s.there
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        self.cable(cx);
        self.modem(cx);
        if let Some(ask) = self.s.looks {
            cx.ask(ask, self.look());
        }
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
        if let Some(ask) = self.s.signs {
            cx.ask(ask, oxhive_engine_base::Request::Signals { seen: self.s.signals });
        }
        if let Some(ask) = self.s.sends {
            // They may have gone: twice is worse than never.
            cx.unsure(ask);
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        let s = &mut self.s;
        for ask in [s.looks, s.hears, s.signs, s.sends].into_iter().flatten() {
            cx.forget(ask);
        }
        let there = s.there;
        *s = new_state(s.next, there);
        (s.looks, s.signs) = (Some(s.next.take()), Some(s.next.take()));
        self.listen(cx);
        self.resume(cx);
    }
    fn port_reset(&mut self, _: &mut Wire<'_, '_>) {
        self.s.heard.clear();
        (self.s.went, self.s.broke) = (0, false);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        let v = r.value;
        match r.what {
            0x4000 => match v {
                0 | 1 => {
                    self.s.heard.clear();
                    if v == 0 {
                        self.s.flow = 0;
                    }
                    self.listen(cx);
                }
                2 => {}
                _ => return Reply::Stall,
            },
            0x4001 => {
                // The high byte says which ones count.
                let which = (v >> 8) as u8 & 3;
                self.s.lines = self.s.lines & !which | v as u8 & which;
                self.modem(cx);
            }
            0x4002 => self.s.flow = u32::from(r.index >> 8) << 16 | u32::from(v),
            0x4003 => {
                self.s.divisor = u32::from(v) | u32::from(r.index & 1) << 16;
                self.cable(cx);
            }
            0x4004 => {
                if v >> 8 & 7 > 2 || !matches!(v >> 11 & 3, 0 | 2) {
                    return Reply::Stall;
                }
                self.s.format = v;
                self.cable(cx);
            }
            0xc005 => *data = vec![self.status(), 0x60],
            0x4006 | 0x4007 => self.s.letters[usize::from(r.what & 1)] = v as u8,
            0x4009 => self.s.delay = v as u8,
            0xc00a => *data = vec![self.s.delay],
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }

    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        match (p.packet.way, p.packet.end) {
            (Way::In, 1) => self.give(p, cx),
            (Way::Out, 2) => {
                let len = gadget::len(p.pieces) as usize;
                if cx.waiting().is_empty() && len <= SENT - self.s.sent.len() {
                    let mut bytes = vec![0; len];
                    let Ok(n) = cx.take(p.pieces, 0, &mut bytes) else { return Reply::Failed };
                    self.s.sent.extend(&bytes[..n]);
                    self.send(cx);
                    return Reply::Done(len as u32);
                }
                // There is something under way, and with its end there is room.
                Reply::Later
            }
            _ => Reply::Stall,
        }
    }
    fn cancel(&mut self, number: u32, cx: &mut Wire<'_, '_>) -> bool {
        if cx.waiting().first().is_some_and(|w| w.number == number) {
            self.s.went = 0;
        }
        true
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        let s = &mut self.s;
        let ask = Some(ask);
        if s.sends == ask {
            s.sent.drain(..usize::from(s.going));
            (s.sends, s.going) = (None, 0);
            self.fill(cx);
            self.send(cx);
        } else if s.hears == ask {
            s.hears = None;
            match answer {
                Answer::Letters(all) => {
                    let room = HEARD - s.heard.len();
                    s.heard.extend(all.as_slice().iter().take(room));
                }
                Answer::Break => s.broke = true,
                // Nobody will ever say anything.
                _ => return,
            }
            cx.ready(Way::In, 1, 0);
            self.listen(cx);
        } else if s.signs == ask {
            s.signs = None;
            if let Answer::Signals(now) = answer {
                if *now & 15 != s.signals {
                    (s.signals, s.told) = (*now & 15, false);
                    cx.ready(Way::In, 1, 0);
                }
                let ask = s.next.take();
                s.signs = Some(ask);
                cx.ask(ask, oxhive_engine_base::Request::Signals { seen: s.signals });
            }
        } else if s.looks == ask {
            s.looks = None;
            // A cable that knows nothing of this has always somebody.
            let up = if let Answer::Link(up) = answer { *up } else { true };
            s.there = up || self.setup.always;
            if matches!(answer, Answer::Link(_)) {
                let ask = s.next.take();
                s.looks = Some(ask);
                cx.ask(ask, oxhive_engine_base::Request::Link { seen: up });
            }
            if !self.s.there {
                self.s.heard.clear();
                if let Some(ask) = self.s.hears.take() {
                    cx.forget(ask);
                }
            }
            self.listen(cx);
        }
    }
}

const HEAR: oxhive_engine_base::Request = oxhive_engine_base::Request::Listen { most: 32 };

impl<const BRAILLE: bool> Serial<BRAILLE> {
    fn look(&self) -> oxhive_engine_base::Request {
        oxhive_engine_base::Request::Link { seen: self.s.there }
    }
    fn cable(&self, cx: &mut Wire<'_, '_>) {
        let f = self.s.format;
        let parity = [Parity::None, Parity::Odd, Parity::Even][usize::from(f >> 8 & 3).min(2)];
        cx.tell(Tell::Cable { bits_per_second: rate(self.s.divisor), bits: if f as u8 == 7 { 7 } else { 8 }, parity, stops: if f >> 11 & 3 == 0 { 1 } else { 2 } });
    }
    fn modem(&self, cx: &mut Wire<'_, '_>) {
        cx.tell(Tell::Modem { terminal_ready: self.s.lines & 1 != 0, request_to_send: self.s.lines & 2 != 0 });
    }
    /// The first byte of each packet, and of what it is asked.
    fn status(&self) -> u8 {
        self.s.signals << 4 | 1
    }
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.there && self.s.hears.is_none() && self.s.heard.len() + 32 <= HEARD {
            let ask = self.s.next.take();
            self.s.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    fn send(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.sends.is_none() && !self.s.sent.is_empty() {
            let ask = self.s.next.take();
            let n = self.s.sent.len().min(32);
            (self.s.sends, self.s.going) = (Some(ask), n as u8);
            cx.ask(ask, oxhive_engine_base::Request::Send(Letters::of(&self.s.sent[..n])));
        }
    }
    /// Those that waited for room.
    fn fill(&mut self, cx: &mut Wire<'_, '_>) {
        while let Some(w) = cx.waiting().first() {
            let room = SENT - self.s.sent.len();
            let (number, len, pieces) = (w.number, gadget::len(&w.pieces), w.pieces.clone());
            let mut bytes = vec![0; room.min((len.saturating_sub(self.s.went.into())) as usize)];
            let reply = match cx.take(&pieces, self.s.went.into(), &mut bytes) {
                Err(_) => Reply::Failed,
                Ok(n) => {
                    self.s.sent.extend(&bytes[..n]);
                    self.s.went += n as u32;
                    if u64::from(self.s.went) < len {
                        return;
                    }
                    Reply::Done(len as u32)
                }
            };
            self.s.went = 0;
            cx.finish(number, reply);
        }
    }
    fn give(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        let room = gadget::len(p.pieces) as usize;
        let s = &self.s;
        if room <= HEAD || s.heard.is_empty() && !s.broke && s.told {
            return Reply::Nothing;
        }
        let first = self.status();
        let mut b = vec![];
        if s.broke {
            b.extend([first, 0x10]);
        } else if s.heard.is_empty() {
            b.extend([first, 0]);
        } else {
            let packets = room.div_ceil(PACKET);
            let most = room.saturating_sub(packets * HEAD).min(s.heard.len());
            for some in s.heard[..most].chunks(PACKET - HEAD) {
                b.extend([first, 0]);
                b.extend(some);
            }
        }
        let Ok(n) = cx.put(p.pieces, 0, &b) else { return Reply::Failed };
        if self.s.broke {
            self.s.broke = false;
        } else {
            let took = n.saturating_sub(n.div_ceil(PACKET) * HEAD).min(self.s.heard.len());
            self.s.heard.drain(..took);
        }
        self.s.told = true;
        self.listen(cx);
        Reply::Done(n as u32)
    }
}
