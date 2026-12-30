// From: hw/usb/redirect.c
// Spec: docs/engine-specs/usb-redir.md
// Spec: docs/engine-specs/usb-others.md
// Public: USB redirection protocol, version 0.7
//
// Release 10.0.16 of QEMU. The author that it names: Hans de Goede, of Red Hat.
//
// Copyright (c) 2011-2012 Red Hat, Inc.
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
//! `usb-redir`: a device that is somewhere else, at the other end of a connection (that of SPICE, or a program like `usbredirect`). What the guest asks goes there and its answer comes back, and nothing here knows what the device is.
//!
//! The ends that go by the clock, and those that a device speaks by without being asked, are read ahead of time there, and what they said waits here for the guest.
//!
//! The other end is not trusted: its bytes take room as they come and not by what they promise, all that is kept has a limit, and what does not belong is passed over.
use crate::describe::Description;
use crate::gadget::{Asked, Gadget, Reply, Usb, Wire, len};
use crate::wire::{PACKETS, Piece, Request, Speed, Way};
use oxhive_engine_base::{Answer, Ask, Kind, Ns, Opt, Options, Refused, Reset, Takes, Tell, choice, state};
use std::sync::Arc;
use talk::{Rule, half, kind, knows, sort, status, word};

mod talk;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Redirected>();
pub type Redirected = Usb<Far>;

/// So many bytes may wait to go out before the guest has to wait too.
const QUEUE: usize = 4 << 20;
/// The largest packet of the guest, and so of an answer.
const LARGEST: u64 = 16 << 20;
/// What an end that is read ahead may have here.
const KEPT: usize = 4 << 20;
const ENDS: usize = 32;
const FACES: usize = 32;
/// A guest sees that one went before another one comes.
const BETWEEN: Ns = Ns(200_000_000);
const HEAR: oxhive_engine_base::Request = oxhive_engine_base::Request::Hear { most: 4, takes: Takes { sum: false, cut: false } };

choice! {
    /// Whether an end that brings much is read ahead of time.
    pub enum Ahead {
        No = 0,
        Plain = 1,
        /// Each packet begins with two bytes of its state (FTDI).
        Marked = 2,
    }
}
state! {
    /// Some bytes of an end that is read ahead.
    pub struct Chunk: "usb-redir-chunk", version 1 {
        status: u8,
        /// So many were given already.
        given: u16,
        bytes: Arc<[u8]>,
    }
}
state! {
    pub struct FarEnd: "usb-redir-end", version 1 {
        sort: u8,
        interval: u8,
        face: u8,
        packet: u16,
        streams: u32,
        /// The other end was told to read ahead, or to expect what goes by the clock.
        started: bool,
        error: u8,
        ahead: Ahead,
        /// Enough came to begin to give it by the clock.
        filled: bool,
        /// Too much came, and it is thrown away until there is only this.
        drops: bool,
        target: u32,
        chunks: Vec<Chunk>,
    }
}
state! {
    /// A packet of the guest that is there.
    pub struct Flying: "usb-redir-packet", version 1 {
        id: u64,
        number: u32,
        /// The address of its end.
        end: u8,
        /// What its answer is.
        answer: u32,
        most: u32,
    }
}
state! {
    /// What the device is, as the other end says.
    pub struct About: "usb-redir-device", version 1 {
        speed: u8,
        class: [u8; 3],
        vendor: u16,
        product: u16,
        version: u16,
    }
}
state! {
    pub struct FarState: "usb-redir", version 1 {
        next: Ask,
        /// Somebody is at the other end.
        up: bool,
        hears: Option<Ask>,
        looks: Option<Ask>,
        sends: Option<Ask>,
        going: u32,
        sent: Vec<u8>,
        heard: Vec<u8>,
        /// So many bytes that come are of nobody.
        skips: u32,
        /// It does not speak as it should: nothing more of it is heard.
        deaf: bool,
        /// Its first word came, and what both know.
        met: bool,
        knows: u32,
        about: Option<About>,
        /// Number, class, subclass and protocol of each interface, once they were said.
        faces: Option<Vec<[u8; 4]>>,
        ends: Vec<FarEnd>,
        /// At which other speeds it could go.
        other_speeds: u8,
        there: bool,
        comes: Option<Ns>,
        not_before: Ns,
        count: u64,
        flying: Vec<Flying>,
        has_streams: bool,
        /// Ends that were told to wait, by their address and stream.
        wait: Vec<(u8, u16)>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    filter: Option<Vec<Rule>>,
    streams: bool,
    no_wake: bool,
}
pub struct Far {
    setup: Setup,
    s: FarState,
}

fn no_ends() -> Vec<FarEnd> {
    let none = FarEnd { sort: 0, interval: 0, face: 0, packet: 0, streams: 0, started: false, error: 0, ahead: Ahead::No, filled: false, drops: false, target: 0, chunks: vec![] };
    vec![none; ENDS]
}
fn new_state() -> FarState {
    FarState {
        next: Ask(0),
        up: false,
        hears: None,
        looks: None,
        sends: None,
        going: 0,
        sent: vec![],
        heard: vec![],
        skips: 0,
        deaf: false,
        met: false,
        knows: 0,
        about: None,
        faces: None,
        ends: no_ends(),
        other_speeds: SLOWER,
        there: false,
        comes: None,
        not_before: Ns(0),
        count: 0,
        flying: vec![],
        has_streams: false,
        wait: vec![],
    }
}
const SLOWER: u8 = Speed::Full.bit() | Speed::High.bit();

/// The place of an end in the lists, by its address.
fn place(end: u8) -> usize {
    usize::from((end & 0x80) >> 3 | end & 15)
}
fn address(place: usize) -> u8 {
    (place as u8 & 16) << 3 | place as u8 & 15
}
fn reply(s: u8, len: u32) -> Reply {
    match s {
        status::GOOD => Reply::Done(len),
        status::STALL => Reply::Stall,
        status::BABBLE => Reply::Babble,
        _ => Reply::Failed,
    }
}

impl About {
    fn speed(&self) -> Speed {
        Speed::ALL.get(usize::from(self.speed)).copied().unwrap_or(Speed::Full)
    }
}
impl FarEnd {
    fn kept(&self) -> usize {
        self.chunks.iter().map(|c| c.bytes.len()).sum()
    }
    /// Keeps some bytes, if they are not too many. False if they were thrown away.
    fn keep(&mut self, status: u8, bytes: &[u8]) -> bool {
        let target = self.target as usize;
        self.drops |= self.chunks.len() > 2 * target;
        self.drops &= self.chunks.len() > target;
        if self.drops || self.kept() + bytes.len() > KEPT {
            return false;
        }
        self.chunks.push(Chunk { status, given: 0, bytes: bytes.into() });
        true
    }
    fn starts(&mut self, target: u32) {
        (self.started, self.filled, self.drops, self.target) = (true, false, false, target);
    }
}

impl FarState {
    fn has(&self, bit: u32) -> bool {
        self.knows & bit != 0
    }

    // What goes out.

    /// The head of a packet and its own bytes. `more` is how many come after them, that whoever calls puts.
    fn says(&mut self, what: u32, id: u64, own: &[u8], more: usize) {
        self.sent.extend(what.to_le_bytes());
        self.sent.extend(((own.len() + more) as u32).to_le_bytes());
        let id = id.to_le_bytes();
        self.sent.extend(&id[..if self.has(knows::LONG_IDS) { 8 } else { 4 }]);
        self.sent.extend(own);
    }
    fn send(&mut self, cx: &mut Wire<'_, '_>) {
        if !self.up || self.sends.is_some() || self.sent.is_empty() {
            return;
        }
        let ask = self.next.take();
        let bytes = std::mem::take(&mut self.sent).into_boxed_slice();
        (self.sends, self.going) = (Some(ask), bytes.len() as u32);
        cx.ask(ask, oxhive_engine_base::Request::Write { at: 0, bytes });
    }
    fn is_full(&self) -> bool {
        self.sent.len() + self.going as usize > QUEUE
    }
    /// The number of a packet that is answered with `answer`.
    fn flies(&mut self, number: u32, end: u8, answer: u32, most: u32) -> u64 {
        self.count += 1;
        // The other end may know only half of it.
        let id = if self.has(knows::LONG_IDS) { self.count } else { self.count & u64::from(u32::MAX) };
        self.flying.push(Flying { id, number, end, answer, most });
        id
    }
    /// That packet, if somebody still waits for it.
    fn lands(&mut self, id: u64, answer: u32, end: u8) -> Option<Flying> {
        let n = self.flying.iter().position(|f| (f.id, f.answer, f.end) == (id, answer, end))?;
        Some(self.flying.remove(n))
    }

    // The connection.

    fn look(&mut self, cx: &mut Wire<'_, '_>) {
        let ask = self.next.take();
        self.looks = Some(ask);
        cx.ask(ask, oxhive_engine_base::Request::Link { seen: self.up });
    }
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.up && self.hears.is_none() {
            let ask = self.next.take();
            self.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    fn opens(&mut self, setup: &Setup, cx: &mut Wire<'_, '_>) {
        self.up = true;
        let mut own = b"oxhive usb-redir guest ".to_vec();
        own.extend(env!("CARGO_PKG_VERSION").bytes());
        own.resize(64, 0);
        own.extend(own_knows(setup).to_le_bytes());
        self.says(kind::HELLO, 0, &own, 0);
        self.send(cx);
        self.listen(cx);
    }
    /// Nobody is there any more.
    fn closes(&mut self, cx: &mut Wire<'_, '_>) {
        self.leaves(cx);
        for ask in [self.hears.take(), self.sends.take()].into_iter().flatten() {
            cx.forget(ask);
        }
        self.sent = vec![];
        self.heard = vec![];
        (self.up, self.going, self.skips, self.deaf, self.met, self.knows) = (false, 0, 0, false, false, 0);
        if self.looks.is_none() {
            self.look(cx);
        }
    }

    // The device.

    fn speeds(&self) -> u8 {
        self.about.as_ref().map_or(0, |a| a.speed().bit() | self.other_speeds)
    }
    /// The device is not there any more.
    fn leaves(&mut self, cx: &mut Wire<'_, '_>) {
        cx.wake(0, None);
        if self.there {
            self.not_before = cx.now().after(BETWEEN.0);
        }
        self.flying.clear();
        self.wait.clear();
        self.ends = no_ends();
        (self.there, self.comes, self.about, self.faces, self.other_speeds, self.has_streams) = (false, None, None, None, SLOWER, false);
    }
    fn refuse(&mut self, cx: &mut Wire<'_, '_>) {
        self.leaves(cx);
        if self.has(knows::FILTER) {
            self.says(kind::REFUSED, 0, &[], 0);
        }
    }
    /// Whether the device may be here. If not, it is refused.
    fn is_allowed(&mut self, setup: &Setup, cx: &mut Wire<'_, '_>) -> bool {
        let (Some(a), Some(faces)) = (&self.about, &self.faces) else {
            self.refuse(cx);
            return false;
        };
        let classes: Vec<[u8; 3]> = faces.iter().map(|f| [f[1], f[2], f[3]]).collect();
        let good = setup.filter.as_ref().is_none_or(|rules| self.has(knows::VERSION) && talk::allows(rules, a.class[0], [a.vendor, a.product, a.version], &classes));
        if !good {
            cx.tell(Tell::Said(format!("usb-redir: Device {:04x}:{:04x} rejected by device filter, not attaching", a.vendor, a.product).into()));
            self.refuse(cx);
        }
        good
    }
    /// Which ends are read ahead because their device speaks without being asked: the adapters of serial ports.
    fn adapters(&mut self) {
        if !self.has(knows::AHEAD) {
            return;
        }
        let vendor = self.about.as_ref().map_or(0, |a| a.vendor);
        let how = match vendor {
            0x0403 => Ahead::Marked,
            0x10c4 | 0x067b => Ahead::Plain,
            _ => Ahead::No,
        };
        let mut set = [Ahead::No; ENDS];
        for f in self.faces.iter().flatten().filter(|f| f[1] == 0xff) {
            // Only the first one of each interface.
            if let Some(n) = (16..ENDS).find(|n| self.ends[*n].face == f[0] && self.ends[*n].sort == sort::BULK && self.ends[*n].packet > 2) {
                set[n] = how;
            }
        }
        for (n, how) in set.into_iter().enumerate().skip(16) {
            if how == Ahead::No && self.ends[n].ahead != Ahead::No {
                self.stops(n);
            }
            self.ends[n].ahead = how;
        }
    }
    /// Tells the other end not to read that end ahead any more.
    fn stops(&mut self, n: usize) {
        let e = &mut self.ends[n];
        e.chunks.clear();
        (e.error, e.filled) = (0, false);
        if !std::mem::take(&mut e.started) {
            return;
        }
        let (to, what) = (address(n), e.sort);
        match what {
            sort::ISO => self.says(kind::STOP_ISO, 0, &[to], 0),
            sort::INTERRUPT => self.says(kind::STOP_INTERRUPT, 0, &[to], 0),
            sort::BULK => self.says(kind::STOP_BULK, 0, &[0, 0, 0, 0, to], 0),
            _ => {}
        }
    }

    // What comes.

    fn parse(&mut self, setup: &Setup, cx: &mut Wire<'_, '_>) {
        let all = std::mem::take(&mut self.heard);
        let mut b = &all[..];
        while !b.is_empty() && !self.deaf {
            if self.skips != 0 {
                let n = b.len().min(self.skips as usize);
                self.skips -= n as u32;
                b = &b[n..];
                continue;
            }
            // The first one has a short head: nobody knows yet what the other knows.
            let head = if self.has(knows::LONG_IDS) { 16 } else { 12 };
            if b.len() < head {
                break;
            }
            let (what, size) = (word(b, 0), word(b, 4));
            let id = u64::from(word(b, 8)) | if head == 16 { u64::from(word(b, 12)) << 32 } else { 0 };
            if !self.met && what != kind::HELLO {
                self.deaf = true;
                cx.tell(Tell::Said("usb-redir error: the other end speaks without having said what it knows".into()));
                break;
            }
            let own = talk::size(what, self.knows).filter(|own| {
                let more = (size as usize).checked_sub(*own);
                more == Some(0) || more.is_some() && talk::has_more(what)
            });
            let Some(own) = own.filter(|_| u64::from(size) <= LARGEST + 1024) else {
                b = &b[head..];
                self.skips = size;
                continue;
            };
            let Some(whole) = b.get(head..head + size as usize) else { break };
            b = &b[head + size as usize..];
            self.hear(what, id, whole.split_at(own), setup, cx);
        }
        if !self.deaf {
            self.heard = b.to_vec();
        }
    }

    fn hear(&mut self, what: u32, id: u64, (own, more): (&[u8], &[u8]), setup: &Setup, cx: &mut Wire<'_, '_>) {
        // Where the end of one that is read ahead is, in those that say how it goes.
        let of = |end: u8, wanted: u8, s: &Self| (end & 0x70 == 0 && s.there && s.ends[place(end)].sort == wanted && s.ends[place(end)].started).then(|| place(end));
        match what {
            kind::HELLO if self.met => {}
            kind::HELLO => {
                self.met = true;
                self.knows = own_knows(setup) & word(more, 0);
                if self.knows & knows::PACKETS == 0 {
                    self.knows &= !knows::STREAMS;
                }
                if let Some(rules) = &setup.filter
                    && self.has(knows::FILTER)
                {
                    let text = talk::as_text(rules);
                    self.says(kind::FILTER, 0, &text, 0);
                }
            }
            kind::COMES if self.there || self.comes.is_some() => {}
            kind::COMES => {
                let a = About { speed: own[0], class: [own[1], own[2], own[3]], vendor: half(own, 4), product: half(own, 6), version: half(own, 8) };
                self.other_speeds &= match a.speed() {
                    Speed::Low => 0,
                    Speed::Full => !Speed::High.bit(),
                    _ => u8::MAX,
                };
                self.about = Some(a);
                if self.is_allowed(setup, cx) {
                    self.adapters();
                    let at = cx.now().max(self.not_before);
                    self.comes = Some(at);
                    cx.wake(0, Some(at));
                }
            }
            kind::GOES => {
                self.leaves(cx);
                if self.has(knows::GONE) {
                    self.says(kind::GONE, 0, &[], 0);
                }
            }
            kind::FACES => {
                let count = word(own, 0) as usize;
                if count > FACES {
                    return;
                }
                self.faces = Some((0..count).map(|n| [0, 1, 2, 3].map(|t| own[4 + t * FACES + n])).collect());
                if self.about.is_some() && self.is_allowed(setup, cx) {
                    self.adapters();
                }
            }
            kind::ENDS => self.ends(own, cx),
            kind::CONFIG | kind::ALTERNATE => {
                if let Some(f) = self.lands(id, what, 0) {
                    let value = own[own.len() - 1];
                    cx.finish_with(f.number, reply(own[0], 0), &[value]);
                }
            }
            kind::ISO_STATUS | kind::INTERRUPT_STATUS => {
                let wanted = if what == kind::ISO_STATUS { sort::ISO } else { sort::INTERRUPT };
                if let Some(n) = of(own[1], wanted, self) {
                    self.ends[n].error = own[0];
                    self.ends[n].started = own[0] != status::STALL;
                    if wanted == sort::INTERRUPT && own[0] != status::GOOD {
                        cx.ready(Way::In, own[1] & 15, 0);
                    }
                }
            }
            kind::BULK_STATUS => {
                if let Some(n) = of(own[4], sort::BULK, self)
                    && own[5] == status::STALL
                {
                    self.ends[n].started = false;
                    self.ahead(n, cx);
                }
            }
            kind::STREAMS => {
                if own[8] != status::GOOD && self.about.is_some() {
                    cx.tell(Tell::Said("usb-redir error: usb-redir-host does not provide streams, disconnecting".into()));
                    self.refuse(cx);
                }
            }
            kind::CONTROL => self.control(id, own, more, setup, cx),
            kind::BULK => {
                let Some(f) = self.lands(id, what, own[0]) else { return };
                let said = u32::from(half(own, 2)) | u32::from(half(own, 8)) << 16;
                if own[0] & 0x80 == 0 {
                    return cx.finish(f.number, reply(own[1], said.min(f.most)));
                }
                let room = more.len().min(f.most as usize);
                let r = match put(f.number, &more[..room], cx) {
                    false => Reply::Failed,
                    true if room < more.len() => Reply::Babble,
                    true => reply(own[1], room as u32),
                };
                cx.finish(f.number, r);
            }
            kind::ISO => {
                if let Some(n) = of(own[0], sort::ISO, self).filter(|n| *n >= 16) {
                    self.ends[n].keep(own[1], more);
                }
            }
            kind::INTERRUPT => {
                if let Some(n) = of(own[0], sort::INTERRUPT, self).filter(|n| *n >= 16) {
                    self.ends[n].keep(own[1], more);
                    cx.ready(Way::In, own[0] & 15, 0);
                }
            }
            kind::AHEAD => {
                let Some(n) = of(own[8], sort::BULK, self).filter(|n| *n >= 16) else { return };
                let e = &mut self.ends[n];
                let (had, each) = (e.chunks.len(), usize::from(e.packet).max(1));
                let count = more.chunks(each).len();
                // All of it or nothing.
                let kept = more.chunks(each).enumerate().all(|(k, b)| e.keep(if k + 1 == count { own[9] } else { status::GOOD }, b));
                if !kept {
                    e.chunks.truncate(had);
                }
                self.ahead(n, cx);
            }
            _ => {}
        }
    }

    /// What the ends of the device are now.
    fn ends(&mut self, own: &[u8], cx: &mut Wire<'_, '_>) {
        let knows_packets = self.has(knows::PACKETS);
        for n in 0..ENDS {
            let sort = own[n];
            let interval = own[32 + n];
            let packet = if knows_packets { half(own, 96 + 2 * n) } else { 0 };
            if matches!(sort, sort::ISO | sort::INTERRUPT) && interval == 0 || !matches!(sort, 0..=3 | sort::NONE) {
                cx.tell(Tell::Said("usb-redir error: the other end speaks of an end that there cannot be".into()));
                return self.refuse(cx);
            }
            match sort {
                sort::ISO => self.other_speeds = 0,
                // At full speed they are no larger than this, and at high speed than that.
                sort::INTERRUPT if !knows_packets || packet > 1024 => self.other_speeds = 0,
                sort::INTERRUPT if packet > 64 => self.other_speeds &= !Speed::Full.bit(),
                _ => {}
            }
            // One that is not what it was does not go on as it went.
            if self.ends[n].started && (self.ends[n].sort != sort || sort == sort::BULK && packet == 0) {
                self.stops(n);
            }
            let streams = if self.has(knows::STREAMS) { word(own, 160 + 4 * n) } else { 0 };
            let e = &mut self.ends[n];
            (e.sort, e.interval, e.face, e.packet, e.streams) = (sort, interval, own[64 + n], packet, streams);
        }
        self.adapters();
        for n in 16..ENDS {
            self.ahead(n, cx);
        }
    }

    fn control(&mut self, id: u64, own: &[u8], more: &[u8], setup: &Setup, cx: &mut Wire<'_, '_>) {
        let Some(f) = self.lands(id, kind::CONTROL, 0) else { return };
        let mut b = more[..more.len().min(f.most as usize)].to_vec();
        let r = Request { what: u16::from(own[2]) << 8 | u16::from(own[1]), value: half(own, 4), index: half(own, 6), len: half(own, 8) };
        if (r.what, r.index) == (0x8006, 0) {
            // At super speed the size of the end 0 is a power of 2, and this one goes slower here.
            let is_super = self.about.as_ref().is_some_and(|a| a.speed() == Speed::Super);
            if r.value == 0x100 && is_super && cx.speed() != Speed::Super && b.len() >= 18 && b[7] == 9 {
                b[7] = 64;
            }
            // One that may awaken its port is put to sleep by Windows.
            if r.value == 0x200 && setup.no_wake && b.len() > 7 {
                b[7] &= !0x20;
            }
        }
        cx.finish_with(f.number, reply(own[3], 0), &b);
    }

    // The ends that are read ahead.

    /// Gives what came to the packets that wait for it.
    fn ahead(&mut self, n: usize, cx: &mut Wire<'_, '_>) {
        let end = n as u8 & 15;
        // The ones that went there are not of these.
        let next = |s: &Self, cx: &Wire<'_, '_>| cx.waiting().iter().find(|w| (w.way, w.end) == (Way::In, end) && !s.flying.iter().any(|f| f.number == w.number)).map(|w| (w.number, len(&w.pieces) as usize));
        while let Some((number, room)) = next(self, cx) {
            if self.ends[n].ahead == Ahead::No {
                cx.finish(number, Reply::Failed);
                continue;
            }
            if self.ends[n].chunks.is_empty() {
                // It stopped by itself, and somebody wants more.
                return self.begins(n);
            }
            let mut b = Vec::with_capacity(room.min(1 << 16));
            let s = self.ends[n].gives(room, &mut b);
            let r = if put(number, &b, cx) { reply(s, b.len() as u32) } else { Reply::Failed };
            cx.finish(number, r);
        }
    }
    fn begins(&mut self, n: usize) {
        let e = &mut self.ends[n];
        if e.started || e.packet == 0 {
            return;
        }
        // They are not to be lost, but there is an end to all.
        e.starts(5000);
        let packet = u32::from(e.packet);
        let each = 512u32.div_ceil(packet) * packet;
        let mut own = vec![0; 4];
        own.extend(each.to_le_bytes());
        own.extend([address(n), 5]);
        self.says(kind::START_BULK, 0, &own, 0);
    }

    // The guest.

    fn takes(&mut self, p: Asked<'_>, all: u64, cx: &mut Wire<'_, '_>) -> Reply {
        let end = p.packet.end | u8::from(p.packet.way == Way::In) << 7;
        match (self.ends[place(end)].sort, p.packet.way) {
            (sort::ISO, Way::In) => self.iso_in(end, p.pieces, all, cx),
            (sort::ISO, _) => self.iso_out(end, p.pieces, all, cx),
            (sort::INTERRUPT, Way::In) => self.interrupt_in(end, p.pieces, all, cx),
            (sort::INTERRUPT, _) => {
                if all > u64::from(u16::MAX) {
                    return Reply::Failed;
                }
                self.count += 1;
                let id = self.count;
                // The guest does not wait: they always go well, and if one does not nobody could say so.
                if self.brings(kind::INTERRUPT, id, &[end, 0, all as u8, (all >> 8) as u8], p.pieces, all, cx) { Reply::Done(all as u32) } else { Reply::Failed }
            }
            (sort::BULK, _) => self.bulk(p, end, all, cx),
            _ => Reply::Nothing,
        }
    }
    /// A packet with bytes of the guest.
    fn brings(&mut self, what: u32, id: u64, own: &[u8], pieces: &[Piece], all: u64, cx: &mut Wire<'_, '_>) -> bool {
        let from = self.sent.len();
        self.says(what, id, own, all as usize);
        let at = self.sent.len();
        self.sent.resize(at + all as usize, 0);
        let good = cx.take(pieces, 0, &mut self.sent[at..]).is_ok();
        if !good {
            self.sent.truncate(from);
        }
        good
    }

    fn bulk(&mut self, p: Asked<'_>, end: u8, all: u64, cx: &mut Wire<'_, '_>) -> Reply {
        let n = place(end);
        if self.ends[n].ahead != Ahead::No {
            if all != 0 && all.is_multiple_of(self.ends[n].packet.max(1).into()) {
                // It is given in `waits`.
                return Reply::Later;
            }
            // It asks for something else: from now on each packet goes there.
            self.stops(n);
            self.ends[n].ahead = Ahead::No;
        }
        if all > if self.has(knows::LONG_BULK) { LARGEST } else { u16::MAX.into() } {
            cx.tell(Tell::Said("usb-redir error: a packet of the guest is larger than what the other end takes".into()));
            return Reply::Failed;
        }
        let stream = p.packet.stream;
        if stream != 0 && !self.has_streams {
            // All those that can have them, and all of them.
            let most = self.ends.iter().filter(|e| e.streams != 0).map(|e| e.streams).min().unwrap_or(0);
            let which = (0..ENDS).filter(|n| self.ends[*n].streams != 0).fold(0u32, |m, n| m | 1 << n);
            if u32::from(stream) > most {
                return Reply::Stall;
            }
            self.says(kind::MAKE_STREAMS, 0, &[which, most].map(u32::to_le_bytes).concat(), 0);
            self.has_streams = true;
        }
        let id = self.flies(p.packet.number, end, kind::BULK, all as u32);
        let len = (all as u32).to_le_bytes();
        let mut own = vec![end, 0, len[0], len[1]];
        own.extend(u32::from(stream).to_le_bytes());
        if self.has(knows::LONG_BULK) {
            own.extend(&len[2..]);
        }
        if end & 0x80 != 0 {
            self.says(kind::BULK, id, &own, 0);
        } else if !self.brings(kind::BULK, id, &own, p.pieces, all, cx) {
            self.flying.pop();
            return Reply::Failed;
        }
        Reply::Later
    }

    fn iso_starts(&mut self, end: u8, cx: &Wire<'_, '_>) {
        let e = &mut self.ends[place(end)];
        if e.started || e.error != status::GOOD {
            return;
        }
        let each_second = if cx.speed() as u8 >= Speed::High as u8 { 8000 } else { 1000 } / u32::from(e.interval.max(1));
        // It is known that some 60 ms are needed, and some 100 messages in each second are good for both.
        let target = each_second * 60 / 1000;
        let each = (each_second / 100).clamp(1, 32);
        let most = target.div_ceil(each) * if end & 0x80 == 0 { 2 } else { 1 };
        e.starts(target);
        self.says(kind::START_ISO, 0, &[end, each as u8, most.clamp(1, 16) as u8], 0);
    }
    fn iso_in(&mut self, end: u8, pieces: &[Piece], all: u64, cx: &mut Wire<'_, '_>) -> Reply {
        self.iso_starts(end, cx);
        let e = &mut self.ends[place(end)];
        if e.started && !e.filled {
            if e.chunks.len() < e.target as usize {
                return Reply::Done(0);
            }
            e.filled = true;
        }
        if e.chunks.is_empty() {
            // It gathers some again. Without a fault, only what came late is missing.
            e.filled = false;
            return if std::mem::take(&mut e.error) == status::GOOD { Reply::Done(0) } else { Reply::Failed };
        }
        let c = e.chunks.remove(0);
        let room = c.bytes.len().min(all as usize);
        if cx.put(pieces, 0, &c.bytes[..room]).is_err() {
            return Reply::Failed;
        }
        if room < c.bytes.len() { Reply::Babble } else { reply(c.status, room as u32) }
    }
    fn iso_out(&mut self, end: u8, pieces: &[Piece], all: u64, cx: &mut Wire<'_, '_>) -> Reply {
        if all > u64::from(u16::MAX) {
            return Reply::Failed;
        }
        self.iso_starts(end, cx);
        // By the clock nothing waits: what does not fit is lost.
        if self.ends[place(end)].started && !self.is_full() && !self.brings(kind::ISO, 0, &[end, 0, all as u8, (all >> 8) as u8], pieces, all, cx) {
            return Reply::Failed;
        }
        reply(std::mem::take(&mut self.ends[place(end)].error), all as u32)
    }
    fn interrupt_in(&mut self, end: u8, pieces: &[Piece], all: u64, cx: &mut Wire<'_, '_>) -> Reply {
        let e = &mut self.ends[place(end)];
        let begins = !e.started && e.error == status::GOOD;
        if begins {
            e.starts(1000);
        }
        // What it says ends with a packet that is not full.
        let (mut sum, mut count) = (0, 0);
        let whole = e.chunks.iter().any(|c| {
            sum += c.bytes.len() as u64;
            count += 1;
            c.bytes.len() < e.packet.into() || sum >= all
        });
        if begins {
            self.says(kind::START_INTERRUPT, 0, &[end], 0);
        }
        let e = &mut self.ends[place(end)];
        if !whole {
            return match std::mem::take(&mut e.error) {
                status::GOOD => Reply::Nothing,
                s => reply(s, 0),
            };
        }
        let said: Vec<Chunk> = e.chunks.drain(..count).collect();
        let bytes: Vec<u8> = said.iter().flat_map(|c| c.bytes.iter().copied()).collect();
        let room = bytes.len().min(all as usize);
        if cx.put(pieces, 0, &bytes[..room]).is_err() {
            return Reply::Failed;
        }
        let bad = said.iter().map(|c| c.status).find(|s| *s != status::GOOD);
        if room < bytes.len() { Reply::Babble } else { reply(bad.unwrap_or(status::GOOD), room as u32) }
    }

    /// Those that waited for room may ask again.
    fn room(&mut self, cx: &mut Wire<'_, '_>) {
        if !self.is_full() {
            for (end, stream) in std::mem::take(&mut self.wait) {
                cx.ready(if end & 0x80 != 0 { Way::In } else { Way::Out }, end & 15, stream);
            }
        }
    }
    /// The guest does not wait for anything any more.
    fn forget(&mut self) {
        self.wait.clear();
        for f in std::mem::take(&mut self.flying) {
            self.says(kind::CANCEL, f.id, &[], 0);
        }
    }
}

impl FarEnd {
    /// Up to so many bytes of those that came, in packets joined, and how they ended.
    fn gives(&mut self, room: usize, out: &mut Vec<u8>) -> u8 {
        let packet = usize::from(self.packet).max(3);
        let mut mark = [0, 0];
        while out.len() < room {
            let Some(c) = self.chunks.first_mut() else { break };
            let mut most = room - out.len();
            if self.ahead == Ahead::Marked {
                let Some(own) = c.bytes.first_chunk::<2>().copied() else {
                    self.chunks.remove(0);
                    continue;
                };
                if out.len().is_multiple_of(packet) {
                    mark = own;
                    if most < 2 {
                        break;
                    }
                    out.extend(own);
                } else if own != mark {
                    // Those are for the next one.
                    break;
                }
                c.given = c.given.max(2);
                most = (room - out.len()).min(packet - out.len() % packet);
            }
            let from = usize::from(c.given);
            let n = most.min(c.bytes.len() - from);
            out.extend(&c.bytes[from..from + n]);
            c.given += n as u16;
            if usize::from(c.given) == c.bytes.len() {
                let status = self.chunks.remove(0).status;
                if status != status::GOOD {
                    return status;
                }
            }
        }
        status::GOOD
    }
}

fn own_knows(setup: &Setup) -> u32 {
    use knows::*;
    VERSION | FILTER | GONE | PACKETS | LONG_IDS | LONG_BULK | AHEAD | if setup.streams { STREAMS } else { 0 }
}
/// Bytes for a packet that waits. False if they could not be put.
fn put(number: u32, bytes: &[u8], cx: &mut Wire<'_, '_>) -> bool {
    let Some(pieces) = cx.waiting().iter().find(|w| w.number == number).map(|w| w.pieces.clone()) else { return false };
    cx.put(&pieces, 0, bytes).is_ok()
}

impl Gadget for Far {
    const NAME: &'static str = "usb-redir";
    type Setup = Setup;
    type State = FarState;
    /// Neither the device nor the connection are of the machine.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "filter", kind: "text", about: "which devices may be here: CLASS:VENDOR:PRODUCT:VERSION:ALLOW, -1 for any, and | between one and another" },
        Opt { name: "streams", kind: "bool", about: "with streams, if the other end has them (on)" },
        Opt { name: "suppress-remote-wake", kind: "bool", about: "the guest does not see that it may awaken its port (on)" },
        Opt { name: "debug", kind: "number", about: "taken, and nothing changes" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        o.number("debug")?;
        let filter = o.text("filter").map(|t| talk::rules(t).ok_or_else(|| Refused::new("Parameter 'filter' expects a usb device filter string"))).transpose()?;
        Ok(Setup { filter, streams: o.yes("streams")?.unwrap_or(true), no_wake: o.yes("suppress-remote-wake")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Far { setup, s: new_state() })
    }
    fn about(&self) -> Description {
        Description::default()
    }
    fn state(&mut self) -> &mut FarState {
        &mut self.s
    }
    fn check(&self, s: &FarState) -> Result<(), Refused> {
        let end = |e: &FarEnd| {
            e.kept() <= KEPT + usize::from(u16::MAX)
                && e.target <= 5000
                && e.chunks.len() <= 2 * 5000 + 1
                && e.chunks.iter().all(|c| usize::from(c.given) < c.bytes.len().max(1))
                && !(e.started && e.sort == sort::BULK && e.packet == 0)
        };
        let good = s.sent.len() + s.going as usize <= QUEUE + 2 * LARGEST as usize
            && s.heard.len() as u64 <= LARGEST + 4 * (1 << 16)
            && s.ends.len() == ENDS
            && s.ends.iter().all(end)
            && s.faces.as_ref().is_none_or(|f| f.len() <= FACES)
            && s.flying.len() <= PACKETS
            && s.wait.len() <= PACKETS
            && s.sends.is_some() == (s.going != 0)
            && (s.about.is_some() || !s.there && s.comes.is_none())
            && !(s.there && s.comes.is_some())
            && (s.up || !s.met && s.about.is_none() && s.hears.is_none() && s.sends.is_none())
            && s.knows & !own_knows(&self.setup) == 0;
        if good { Ok(()) } else { Err(Refused::new("a device that is somewhere else is as it cannot be")) }
    }
    fn is_there(&self) -> bool {
        self.s.there
    }
    fn speeds(&self) -> Option<u8> {
        Some(self.s.speeds())
    }
    fn timed(&self, way: Way, end: u8) -> Option<bool> {
        Some(self.s.ends[place(end & 15 | u8::from(way == Way::In) << 7)].sort == sort::ISO)
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        if let Some(at) = self.s.comes {
            cx.wake(0, Some(at));
        }
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
        if let Some(ask) = self.s.looks {
            cx.ask(ask, oxhive_engine_base::Request::Link { seen: self.s.up });
        }
        if let Some(ask) = self.s.sends {
            // Half of a packet twice would break all that comes after it.
            cx.unsure(ask);
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        self.s.forget();
        self.s.send(cx);
        if let Some(at) = self.s.comes {
            cx.wake(0, Some(at));
        }
        if self.s.looks.is_none() && !self.s.up {
            self.s.look(cx);
        }
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.there {
            self.s.forget();
            self.s.has_streams = false;
            self.s.says(kind::RESET, 0, &[], 0);
            self.s.send(cx);
        }
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, number: u32, cx: &mut Wire<'_, '_>) -> Reply {
        let s = &mut self.s;
        if s.flying.len() >= PACKETS || s.sent.len() > QUEUE + LARGEST as usize {
            return Reply::Failed;
        }
        let (what, answer, own) = match r.what {
            0x0009 => {
                (0..ENDS).for_each(|n| s.stops(n));
                s.has_streams = false;
                (kind::SET_CONFIG, kind::CONFIG, vec![r.value as u8])
            }
            0x8008 => (kind::GET_CONFIG, kind::CONFIG, vec![]),
            0x010b => {
                for n in 0..ENDS {
                    if s.ends[n].face == r.index as u8 {
                        s.stops(n);
                    }
                }
                s.has_streams = false;
                (kind::SET_ALTERNATE, kind::ALTERNATE, vec![r.index as u8, r.value as u8])
            }
            0x810a => (kind::GET_ALTERNATE, kind::ALTERNATE, vec![r.index as u8]),
            _ => {
                let [sort, which] = r.what.to_be_bytes();
                let mut own = vec![sort & 0x80, which, sort, 0];
                own.extend([r.value, r.index, r.len].iter().flat_map(|w| w.to_le_bytes()));
                (kind::CONTROL, kind::CONTROL, own)
            }
        };
        let id = s.flies(number, 0, answer, r.len.into());
        let more = if what == kind::CONTROL && !r.is_in() { std::mem::take(data) } else { vec![] };
        s.says(what, id, &own, more.len());
        s.sent.extend(more);
        s.send(cx);
        Reply::Later
    }
    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        let all = len(p.pieces);
        let end = p.packet.end | u8::from(p.packet.way == Way::In) << 7;
        let s = &mut self.s;
        if s.flying.len() >= PACKETS || all > LARGEST {
            return Reply::Failed;
        }
        if s.is_full() && s.ends[place(end)].sort != sort::ISO && s.wait.len() < PACKETS {
            if !s.wait.contains(&(end, p.packet.stream)) {
                s.wait.push((end, p.packet.stream));
            }
            return Reply::Nothing;
        }
        let r = s.takes(p, all, cx);
        s.send(cx);
        r
    }
    fn waits(&mut self, number: u32, cx: &mut Wire<'_, '_>) {
        let Some(end) = cx.waiting().iter().find(|w| w.number == number && w.way == Way::In && w.end != 0).map(|w| w.end) else { return };
        self.s.ahead(place(0x80 | end), cx);
        self.s.send(cx);
    }
    fn cancel(&mut self, number: u32, cx: &mut Wire<'_, '_>) -> bool {
        // Its bytes would come here, and here they stop.
        if let Some(n) = self.s.flying.iter().position(|f| f.number == number) {
            let f = self.s.flying.remove(n);
            self.s.says(kind::CANCEL, f.id, &[], 0);
            self.s.send(cx);
        }
        true
    }
    fn due(&mut self, _: u16, _: &mut Wire<'_, '_>) {
        if self.s.comes.take().is_some() {
            self.s.there = true;
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        let (s, ask) = (&mut self.s, Some(ask));
        if s.sends == ask {
            (s.sends, s.going) = (None, 0);
            if *answer != Answer::Done {
                return s.closes(cx);
            }
            s.room(cx);
        } else if s.hears == ask {
            s.hears = None;
            let Answer::Packets(all) = answer else { return s.closes(cx) };
            for p in all {
                s.heard.extend(&p.bytes[..]);
            }
            s.parse(&self.setup, cx);
            s.listen(cx);
        } else if s.looks == ask {
            s.looks = None;
            match answer {
                Answer::Link(true) if !s.up => s.opens(&self.setup, cx),
                Answer::Link(_) => s.look(cx),
                _ => {}
            }
        }
        s.send(cx);
    }
}
