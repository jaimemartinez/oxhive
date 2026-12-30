// From: hw/usb/dev-network.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2006 Thomas Sailer
// Copyright (c) 2008 Andrzej Zaborowski
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
// Public: Universal Serial Bus Class Definitions for Communications Devices 1.2, USB-IF, November 2010
// Public: Remote NDIS Specification 1.1, Microsoft
//! A network card. It has two ways to speak: that of the standard (CDC), and that of Windows (RNDIS). The guest chooses one with its configuration.
use crate::describe::{self, Config, Description, End, Face, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Answer, Ask, Frame, Kind, Opt, Options, Refused, Reset, Takes, Work, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Network>();
pub type Network = Usb<Card>;

/// The configuration of each way to speak.
const CDC: u8 = 1;
const RNDIS: u8 = 2;
/// Without the sum at the end.
const FRAME: usize = 1514;
/// So much of what comes from the guest is gathered.
const GATHERED: usize = 2048;
/// Before each frame, for Windows.
const HEAD: usize = 44;
/// Its ends take so much at once: a frame is over with the first packet that is shorter.
const PACKET: usize = 64;
/// So many frames may be on their way out, and so many come at once.
const SENDS: usize = 32;
const HEARD: u16 = 16;
const ANSWERS: usize = 16;

state! {
    pub struct CardState: "usb-net", version 1 {
        next: Ask,
        hears: Option<Ask>,
        looks: Option<Ask>,
        sends: Vec<Ask>,
        /// Somebody was told that there was no room.
        full: bool,
        /// There is a cable, and the guest knows how it is with it.
        link: bool,
        told: bool,
        /// What waits for the guest, and how much of the first one went.
        frames: Vec<Vec<u8>>,
        went: u32,
        gathered: Vec<u8>,
        /// Of Windows: it spoke first, and it wants frames.
        spoke: bool,
        filter: u32,
        answers: Vec<Vec<u8>>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    serial: Option<String>,
    place: Option<String>,
}
pub struct Card {
    setup: Setup,
    s: CardState,
}

fn new_state(next: Ask, link: bool) -> CardState {
    CardState { next, hears: None, looks: None, sends: vec![], full: false, link, told: false, frames: vec![], went: 0, gathered: vec![], spoke: false, filter: 0, answers: vec![] }
}
fn words(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|w| w.to_le_bytes()).collect()
}
fn word(b: &[u8], n: usize) -> Option<u32> {
    b.as_chunks::<4>().0.get(n).map(|w| u32::from_le_bytes(*w))
}

impl Gadget for Card {
    const NAME: &'static str = "usb-net";
    type Setup = Setup;
    type State = CardState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address" },
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let mut mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        if let Some(text) = o.text("mac") {
            let one = |t: &str| (t.len() == 2 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u8::from_str_radix(t, 16).ok())?;
            let parts: Option<Vec<u8>> = text.split([':', '-']).map(one).collect();
            mac = parts.and_then(|p| p.try_into().ok()).ok_or_else(|| Refused::new(format!("mac={text}: it is six numbers as 52:54:00:12:34:56")))?;
        }
        Ok(Setup { mac, serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Card { setup, s: new_state(Ask(0), true) })
    }
    fn about(&self) -> Description {
        let bulk = |address| End { address, attributes: 2, packet: PACKET as u16, ..End::default() };
        let tells = End { address: 0x81, attributes: 3, packet: 16, interval: 32, ..End::default() };
        let header = [5, 0x24, 0, 0x10, 1];
        let union = [5, 0x24, 6, 0, 1];
        let rndis = Face { class: [2, 2, 0xff], name: 6, more: [&header[..], &[5, 0x24, 1, 0, 1], &[4, 0x24, 2, 0], &union].concat(), ends: vec![tells.clone()], ..Face::default() };
        let [low, high] = (FRAME as u16).to_le_bytes();
        let cdc = Face { class: [2, 6, 0], name: 5, more: [&header[..], &union, &[13, 0x24, 15, 3, 0, 0, 0, 0, low, high, 0, 0, 0]].concat(), ends: vec![tells], ..Face::default() };
        let off = Face { number: 1, class: [10, 0, 0], ..Face::default() };
        let data = |alternate| Face { alternate, name: 4, ends: vec![bulk(0x82), bulk(2)], ..off.clone() };
        let config = |value, name, faces| Config { value, name, attributes: 0xc0, power: 50, faces };
        let configs = vec![config(RNDIS, 9, vec![rndis, data(0)]), config(CDC, 7, vec![cdc, off.clone(), data(1)])];
        let mac: String = self.setup.mac.iter().map(|b| format!("{b:02x}")).collect();
        let names = ["QEMU", "RNDIS/QEMU USB Network Device", &mac, "QEMU USB Net Data Interface", "QEMU USB Net Control Interface", "QEMU USB Net RNDIS Control Interface", "QEMU USB Net CDC", "QEMU USB Net Subset", "QEMU USB Net RNDIS"];
        let mut strings: Vec<(u8, String)> = (1..).zip(names.map(Into::into)).collect();
        strings.push((10, describe::serial("1", &self.setup.serial, &self.setup.place)));
        Description {
            vendor: 0x525,
            product: 0xa4a2,
            release: 0,
            names: [1, 2, 10],
            speeds: [None, Some(Shown { usb: 0x200, class: [2, 0, 0], packet: 64, configs }), None, None],
            strings,
            microsoft: None,
        }
    }
    fn state(&mut self) -> &mut CardState {
        &mut self.s
    }
    fn check(&self, s: &CardState) -> Result<(), Refused> {
        let fits = s.frames.len() <= HEARD.into() && s.frames.iter().all(|f| f.len() <= GATHERED) && s.frames.first().map_or(0, Vec::len) >= s.went as usize;
        if !fits || s.gathered.len() > GATHERED + 1 || s.sends.len() > SENDS || s.answers.len() > ANSWERS {
            return Err(Refused::new("it has more than it can have"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        for ask in &self.s.sends {
            cx.unsure(*ask);
        }
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
        if let Some(ask) = self.s.looks {
            cx.ask(ask, oxhive_engine_base::Request::Link { seen: self.s.link });
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        for ask in self.s.sends.iter().chain(&self.s.hears).chain(&self.s.looks) {
            cx.forget(*ask);
        }
        self.s = new_state(self.s.next, true);
        self.s.looks = Some(self.s.next.take());
        self.resume(cx);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.begin_again();
        self.hear(cx);
    }
    fn chosen(&mut self, _: Option<u8>, cx: &mut Wire<'_, '_>) {
        self.begin_again();
        self.hear(cx);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        let is_windows = cx.config() == RNDIS;
        match r.what {
            0x2100 if is_windows && (r.value, r.index) == (0, 0) => {
                if self.s.answers.len() >= ANSWERS || !self.order(data, cx) {
                    return Reply::Stall;
                }
                if !self.s.answers.is_empty() {
                    cx.ready(Way::In, 1, 0);
                }
                self.hear(cx);
            }
            0xa101 if is_windows && (r.value, r.index) == (0, 0) => {
                // One byte says that there is none.
                *data = if self.s.answers.is_empty() { vec![0] } else { self.s.answers.remove(0) };
            }
            // Which frames it wants: it has them all.
            0x2143 if !is_windows => {}
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }

    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        match (p.packet.way, p.packet.end) {
            (Way::In, 1) => self.status(p, cx),
            (Way::In, 2) => self.give(p, cx),
            (Way::Out, 2) => self.take(p, cx),
            _ => Reply::Stall,
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        if let Some(n) = self.s.sends.iter().position(|a| *a == ask) {
            // One that is lost is lost, as in any network.
            self.s.sends.remove(n);
            if std::mem::take(&mut self.s.full) {
                cx.ready(Way::Out, 2, 0);
            }
        } else if self.s.hears == Some(ask) {
            self.s.hears = None;
            if let Answer::Packets(all) = answer
                && self.wants(cx)
            {
                let is_windows = cx.config() == RNDIS;
                for p in all.iter().filter(|p| !p.bytes.is_empty() && p.bytes.len() <= GATHERED - HEAD).take(HEARD.into()) {
                    let len = p.bytes.len() as u32;
                    let mut frame = if is_windows { words(&[1, len + HEAD as u32, HEAD as u32 - 8, len, 0, 0, 0, 0, 0, 0, 0]) } else { vec![] };
                    frame.extend(&p.bytes[..]);
                    self.s.frames.push(frame);
                }
                if !self.s.frames.is_empty() {
                    cx.ready(Way::In, 2, 0);
                }
            }
            self.hear(cx);
        } else if self.s.looks == Some(ask) {
            self.s.looks = None;
            if let Answer::Link(up) = answer
                && *up != self.s.link
            {
                (self.s.link, self.s.told) = (*up, false);
                if self.s.spoke && self.s.answers.len() < ANSWERS {
                    self.s.answers.push(words(&[7, 20, if *up { 0x4001_000b } else { 0x4001_000c }, 0, 0]));
                }
                cx.ready(Way::In, 1, 0);
            }
            let ask = self.s.next.take();
            self.s.looks = Some(ask);
            cx.ask(ask, oxhive_engine_base::Request::Link { seen: self.s.link });
        }
    }
}

const HEAR: oxhive_engine_base::Request = oxhive_engine_base::Request::Hear { most: HEARD, takes: Takes { sum: false, cut: false } };

impl Card {
    /// The guest chose something: what was of before goes.
    fn begin_again(&mut self) {
        let s = &mut self.s;
        (s.told, s.went, s.spoke, s.filter) = (false, 0, false, 0);
        s.frames.clear();
        s.gathered.clear();
        s.answers.clear();
    }
    fn wants(&self, cx: &Wire<'_, '_>) -> bool {
        match cx.config() {
            CDC => cx.alternate(1) == 1,
            RNDIS => self.s.filter != 0,
            _ => false,
        }
    }
    /// It asks the network when it has nothing left and the guest wants something.
    fn hear(&mut self, cx: &mut Wire<'_, '_>) {
        if !self.wants(cx) {
            if let Some(ask) = self.s.hears.take() {
                cx.forget(ask);
            }
        } else if self.s.hears.is_none() && self.s.frames.is_empty() {
            let ask = self.s.next.take();
            self.s.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    fn send(&mut self, frame: &[u8], cx: &mut Wire<'_, '_>) {
        if frame.is_empty() || frame.len() > GATHERED {
            return;
        }
        let ask = self.s.next.take();
        self.s.sends.push(ask);
        cx.ask(ask, oxhive_engine_base::Request::Transmit { bytes: Frame::Own(frame.into()), work: Work::default() });
    }

    fn status(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if gadget::len(p.pieces) < 8 {
            return Reply::Stall;
        }
        let says = if cx.config() == RNDIS {
            if self.s.answers.is_empty() {
                return Reply::Nothing;
            }
            words(&[1, 0])
        } else {
            // Once, and not each time that it is asked: the guest would be awake for nothing.
            if std::mem::replace(&mut self.s.told, true) {
                return Reply::Nothing;
            }
            vec![0xa1, 0, u8::from(self.s.link), 0, 1, 0, 0, 0]
        };
        cx.put(p.pieces, 0, &says).map_or(Reply::Failed, |n| Reply::Done(n as u32))
    }
    fn give(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        let Some(frame) = self.s.frames.first() else { return Reply::Nothing };
        let len = frame.len();
        let Ok(n) = cx.put(p.pieces, 0, &frame[self.s.went as usize..]) else { return Reply::Failed };
        self.s.went += n as u32;
        // It is over when the guest sees that it is: with a packet that is not full.
        if self.s.went as usize >= len && ((n as u64) < gadget::len(p.pieces) || !len.is_multiple_of(PACKET)) {
            self.s.frames.remove(0);
            self.s.went = 0;
            self.hear(cx);
        }
        Reply::Done(n as u32)
    }
    fn take(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if self.s.sends.len() >= SENDS {
            self.s.full = true;
            return Reply::Nothing;
        }
        let len = gadget::len(p.pieces);
        // One more than those that fit says that it is too long.
        let mut bytes = vec![0; (GATHERED + 1 - self.s.gathered.len()).min(len as usize)];
        let Ok(n) = cx.take(p.pieces, 0, &mut bytes) else { return Reply::Failed };
        self.s.gathered.extend(&bytes[..n]);
        let is_over = !len.is_multiple_of(PACKET as u64) || len == 0;
        if cx.config() != RNDIS {
            if is_over {
                let frame = std::mem::take(&mut self.s.gathered);
                self.send(&frame, cx);
            }
            return Reply::Done(len as u32);
        }
        let all = std::mem::take(&mut self.s.gathered);
        let mut rest = &all[..];
        while let Some(len) = word(rest, 1).map(|n| n as usize) {
            if !(8..=GATHERED).contains(&len) {
                // No message is so: what comes with it is lost.
                rest = &[];
                break;
            }
            if rest.len() < len {
                break;
            }
            let (message, after) = rest.split_at(len);
            rest = after;
            if word(message, 0) == Some(1)
                && let (Some(at), Some(size)) = (word(message, 2), word(message, 3))
                && let Some(frame) = message[8..].get(at as usize..).and_then(|m| m.get(..size as usize))
                && self.s.sends.len() < SENDS
            {
                self.send(frame, cx);
            }
        }
        // A message begins with its packet. What is left at the end of one is there only to make it longer.
        if !is_over && all.len() <= GATHERED {
            self.s.gathered = rest.to_vec();
        }
        Reply::Done(len as u32)
    }

    /// A message of Windows. False if it is none.
    fn order(&mut self, b: &[u8], cx: &mut Wire<'_, '_>) -> bool {
        const DONE: u32 = 1 << 31;
        const NO: u32 = 0xc000_00bb;
        let (Some(kind), number) = (word(b, 0), word(b, 2)) else { return false };
        // What an object is asked or told, with its bytes.
        let object = || {
            let (what, len, at) = (word(b, 3)?, word(b, 4)?, word(b, 5)?);
            Some((what, b.get(8..)?.get(at as usize..)?.get(..len as usize)?))
        };
        let answer = match (kind, number) {
            (2, Some(number)) => {
                self.s.spoke = true;
                words(&[DONE | 2, 52, number, 0, 1, 0, 1, 0, 1, (FRAME + HEAD + 22) as u32, 0, 0, 0])
            }
            (3, _) => {
                (self.s.spoke, self.s.filter) = (false, 0);
                return true;
            }
            (4, Some(number)) => {
                let Some((what, _)) = object() else { return false };
                let says = self.query(what);
                let (status, at) = match &says {
                    Some(b) => (0, if b.is_empty() { 0 } else { 16 }),
                    None => (NO, 0),
                };
                let says = says.unwrap_or_default();
                [words(&[DONE | 4, 24 + says.len() as u32, number, status, says.len() as u32, at]), says].concat()
            }
            (5, Some(number)) => {
                let Some((what, bytes)) = object() else { return false };
                let status = match (what, word(bytes, 0)) {
                    (0x0001_010e, Some(filter)) => {
                        self.s.filter = filter;
                        0
                    }
                    (0x0101_0103, _) => 0,
                    _ => NO,
                };
                words(&[DONE | 5, 16, number, status])
            }
            (6, _) => {
                let filter = self.s.filter;
                self.begin_again();
                (self.s.spoke, self.s.filter) = (true, filter);
                self.hear(cx);
                words(&[DONE | 6, 16, 0, 1])
            }
            (8, Some(number)) => words(&[DONE | 8, 16, number, 0]),
            _ => return false,
        };
        self.s.answers.push(answer);
        true
    }
    fn query(&self, what: u32) -> Option<Vec<u8>> {
        /// All that it answers.
        const KNOWS: [u32; 28] = [
            0x0001_0101,
            0x0001_0102,
            0x0001_0103,
            0x0001_0104,
            0x0001_0106,
            0x0001_0107,
            0x0001_010a,
            0x0001_010b,
            0x0001_010c,
            0x0001_010d,
            0x0001_0116,
            0x0001_010e,
            0x0001_0111,
            0x0001_0114,
            0x0001_0202,
            0x0002_0101,
            0x0002_0102,
            0x0002_0103,
            0x0002_0104,
            0x0002_0105,
            0x0101_0101,
            0x0101_0102,
            0x0101_0103,
            0x0101_0105,
            0x0101_0104,
            0x0102_0101,
            0x0102_0102,
            0x0102_0103,
        ];
        Some(match what {
            0x0001_0101 => words(&KNOWS),
            // The longest frame, and the biggest piece that goes and that comes.
            0x0001_0106 | 0x0001_010a | 0x0001_010b => words(&[FRAME as u32]),
            // 100 Mb/s, in hundreds of bits.
            0x0001_0107 => words(&[1_000_000]),
            0x0001_010c => words(&[0x1234]),
            0x0001_010d => b"QEMU USB RNDIS Net\0".into(),
            0x0001_0116 => words(&[1]),
            0x0001_010e => words(&[self.s.filter]),
            0x0001_0111 => words(&[(FRAME + HEAD) as u32]),
            0x0001_0114 => words(&[u32::from(!self.s.link)]),
            // One frame after another, and in both ways at once.
            0x0001_0113 => words(&[1 << 1 | 1 << 4]),
            0x0101_0101 | 0x0101_0102 => self.setup.mac.into(),
            0x0101_0103 => words(&[0xe000_0000]),
            0x0101_0104 => words(&[1]),
            0x0101_0105 => vec![],
            // How it is, of what kind, and what it counts.
            0x0001_0102..=0x0001_0104 | 0x0001_0202 | 0x0002_0101..=0x0002_0105 | 0x0102_0101..=0x0102_0103 => words(&[0]),
            _ => return None,
        })
    }
}
