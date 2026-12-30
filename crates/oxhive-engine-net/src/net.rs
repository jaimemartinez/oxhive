// From: net/net.c
// From: net/queue.c
//
// Release 10.0.16 of QEMU: what is kept while an end cannot take it, how much of it, and who waits.
//
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Red Hat, Inc.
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
//! A net: ends that are joined. Two of them are a card and its tap; more are a hub, where what one sends goes to all the others.
//!
//! **Who waits.** With two ends, a far one is read only while the card has asked for packets, so that what it cannot take stays in the kernel or in the other machine; and a card knows that its packet has
//! gone only when it has. With more ends nobody waits for the slowest: each one keeps what it cannot take, up to a limit, and beyond it is lost, as in a hub.
use crate::far::{Far, Going};
use crate::filter::{Filter, Verdict, Way};
use crate::turn::{Answers, Turn, lock, straight};
use crate::{LEAST, MOST};
use oxhive_engine_base::{Answer, Back, Frame, Lent, Memory, Outside, Packet, Pieces, Request, Takes, Token, Work};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most that waits for one end: the packets of QEMU, and also so many bytes.
const KEPT: usize = 10_000;
const KEPT_BYTES: usize = 32 << 20;
/// What goes in one answer, or is read in one turn; one more packet may go over it.
const AT_ONCE: usize = 256 << 10;
const READ: usize = 64;
/// How many times a card may read by itself in the call of a processor, without having rested this long.
const STRAIGHT: u32 = 16;
const REST: Duration = Duration::from_millis(1);

pub struct Net {
    turn: Arc<Turn>,
    number: u32,
    inner: Mutex<Inner>,
}

/// Where a filter goes among the others: the first one is by the side of the host.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spot {
    First,
    Last,
    Before(u64),
    Behind(u64),
}

/// An end of a net.
#[derive(Clone)]
pub struct Port {
    net: Arc<Net>,
    n: usize,
}

struct Inner {
    ends: Vec<End>,
    /// The machine does not run: nothing is taken nor given.
    held: bool,
    room: Vec<u8>,
    /// When a card that is not in the thread of the nets last read by itself, and how many times one after another.
    reads: (Option<Instant>, u32),
}

struct End {
    what: What,
    up: bool,
    waits: VecDeque<Waiting>,
    bytes: usize,
    /// A card that takes what is shorter than a frame as it is.
    short: bool,
    /// In the order in which a packet that goes out sees them.
    filters: Vec<(u64, Box<dyn Filter>)>,
}

enum What {
    Card {
        back: Back,
        hears: Option<(Token, u16, Takes)>,
        link: Option<(Token, bool)>,
    },
    Far {
        far: Box<dyn Far>,
        /// What is waited for of its file: reading, writing.
        watched: Option<(bool, bool)>,
    },
    Gone,
}

struct Waiting {
    going: Going,
    /// Which card waits for it to go, and its request.
    done: Option<(usize, Token)>,
}

/// Answers by the number of the end.
type Told = Vec<(usize, Token, Answer)>;

impl Net {
    pub fn new(turn: &Arc<Turn>) -> Arc<Net> {
        Arc::new_cyclic(|me| Net {
            turn: turn.clone(),
            number: turn.shared.enter(me.clone()),
            inner: Mutex::new(Inner { ends: Vec::new(), held: false, room: Vec::new(), reads: (None, 0) }),
        })
    }
    fn add(self: &Arc<Self>, what: What) -> Port {
        let mut inner = lock(&self.inner);
        let end = End { what, up: true, waits: VecDeque::new(), bytes: 0, short: false, filters: Vec::new() };
        let n = match inner.ends.iter().position(|e| matches!(e.what, What::Gone)) {
            Some(n) => {
                inner.ends[n] = end;
                n
            }
            None => {
                inner.ends.push(end);
                inner.ends.len() - 1
            }
        };
        self.arm(&mut inner);
        Port { net: self.clone(), n }
    }
    pub fn add_far(self: &Arc<Self>, far: Box<dyn Far>) -> Port {
        let port = self.add(What::Far { far, watched: None });
        let mut inner = lock(&self.inner);
        // One that could not call at the beginning calls again.
        if matches!(&inner.ends[port.n].what, What::Far { far, .. } if far.fd().is_none()) {
            self.begin_again(&mut inner, port.n);
            self.arm(&mut inner);
        }
        drop(inner);
        port
    }
    pub fn add_card(self: &Arc<Self>, back: Back) -> Port {
        self.add(What::Card { back, hears: None, link: None })
    }

    /// While the machine does not run nothing is read nor given: it stays where it is.
    pub fn hold(&self, held: bool) {
        self.do_later(|i, told| {
            i.held = held;
            i.pump(told);
        });
    }

    fn answers(inner: &Inner, told: Told) -> Answers {
        // The cards, and what each one is told.
        let (mut who, mut out) = (Vec::new(), Answers::new());
        for (n, token, answer) in told {
            if let Some(at) = who.iter().position(|w| *w == n) {
                out[at].1.push((token, answer));
            } else if let Some(What::Card { back, .. }) = inner.ends.get(n).map(|e| &e.what) {
                who.push(n);
                out.push((back.clone(), vec![(token, answer)]));
            }
        }
        out
    }
    fn do_later<R>(&self, call: impl FnOnce(&mut Inner, &mut Told) -> R) -> R {
        let mut inner = lock(&self.inner);
        let mut told = Told::new();
        let r = call(&mut inner, &mut told);
        self.arm(&mut inner);
        self.turn.shared.later(Self::answers(&inner, told));
        r
    }

    /// Has the thread wait for what is wanted now. A file that is still read and nobody wants is left so: if something comes it is seen then.
    fn arm(&self, inner: &mut Inner) {
        for n in 0..inner.ends.len() {
            let read = inner.wanted(n);
            let e = &mut inner.ends[n];
            let What::Far { far, watched } = &mut e.what else { continue };
            let Some(fd) = far.fd() else {
                *watched = None;
                continue;
            };
            let want = (read || far.is_waiting(), !e.waits.is_empty() || far.is_behind() || far.is_waiting());
            let has = watched.unwrap_or((false, false));
            if (want.0 && !has.0 || want.1 && !has.1) && self.turn.shared.watch(self.number, n, fd, *watched, want).is_ok() {
                *watched = Some(want);
            }
        }
    }

    /// Something happened to the file of an end. Only the thread calls this.
    pub(crate) fn event(&self, n: usize, reads: bool, writes: bool, bad: bool) -> Answers {
        let mut inner = lock(&self.inner);
        let mut told = Told::new();
        let i = &mut *inner;
        let wanted = i.wanted(n);
        let Some(End { what: What::Far { far, .. }, .. }) = i.ends.get_mut(n) else { return Vec::new() };
        let mut broken = far.is_waiting();
        if !broken {
            broken = (writes || bad) && far.flush().is_err();
            if !broken && (reads || bad) && wanted {
                broken = !i.read(n, READ, &mut told);
            }
            i.pump(&mut told);
        }
        if broken {
            self.begin_again(&mut inner, n);
            inner.pump(&mut told);
        } else if let Some(End { what: What::Far { far, watched }, waits, .. }) = inner.ends.get_mut(n)
            && let (Some(fd), Some(has)) = (far.fd(), *watched)
        {
            // What came and nobody wants would wake the thread again and again.
            let keep = (has.0 && (wanted || !reads), !waits.is_empty() || far.is_behind());
            if bad && !wanted {
                self.turn.shared.unwatch(fd);
                *watched = None;
            } else if keep != has && self.turn.shared.watch(self.number, n, fd, *watched, keep).is_ok() {
                *watched = Some(keep);
            }
        }
        self.arm(&mut inner);
        Self::answers(&inner, told)
    }
    /// It has nobody at the other end any more, or somebody came.
    fn begin_again(&self, inner: &mut Inner, n: usize) {
        let Some(End { what: What::Far { far, watched }, .. }) = inner.ends.get_mut(n) else { return };
        if let Some(fd) = far.fd() {
            self.turn.shared.unwatch(fd);
        }
        *watched = None;
        if let Some(after) = far.again() {
            self.turn.shared.call(self.number, n, after);
        }
    }
    /// The time that a far end asked for has come.
    pub(crate) fn again(&self, n: usize) -> Answers {
        let mut inner = lock(&self.inner);
        let mut told = Told::new();
        // The time may be of one that was here before.
        if !matches!(inner.ends.get(n), Some(End { what: What::Far { far, .. }, .. }) if far.fd().is_none()) {
            return Vec::new();
        }
        self.begin_again(&mut inner, n);
        inner.pump(&mut told);
        self.arm(&mut inner);
        Self::answers(&inner, told)
    }
}

impl Inner {
    /// Whether a card may read by itself, in the call of a processor. A guest that makes room without rest gets to an end: the thread goes on with it.
    fn may_read(&mut self) -> bool {
        let now = Instant::now();
        if self.reads.0.replace(now).is_none_or(|last| now - last > REST) {
            self.reads.1 = 0;
        }
        self.reads.1 += 1;
        self.reads.1 <= STRAIGHT
    }
    fn others(&self, n: usize) -> impl Iterator<Item = &End> {
        self.ends.iter().enumerate().filter(move |(m, e)| *m != n && !matches!(e.what, What::Gone)).map(|(_, e)| e)
    }
    /// Whether some other end can take a packet of this one.
    fn wanted(&self, n: usize) -> bool {
        !self.held
            && self.others(n).any(|e| match &e.what {
                What::Card { hears, .. } => hears.is_some_and(|h| e.waits.len() < usize::from(h.1) && e.bytes < AT_ONCE),
                What::Far { far, .. } => far.is_up() && e.waits.is_empty(),
                What::Gone => false,
            })
    }
    /// The work that all the cards take from this end.
    fn takes(&self, n: usize) -> Takes {
        let mut all = self.others(n).filter_map(|e| match &e.what {
            What::Card { hears, .. } => Some(hears.map_or(Takes::default(), |h| h.2)),
            _ => None,
        });
        let first = all.next().unwrap_or_default();
        all.fold(first, |a, b| Takes { sum: a.sum && b.sum, cut: a.cut && b.cut })
    }

    /// Brings what a far end has, while somebody wants it. False if it broke.
    fn read(&mut self, n: usize, most: usize, told: &mut Told) -> bool {
        let takes = self.takes(n);
        for done in 0.. {
            if !self.wanted(n) {
                return true;
            }
            let What::Far { far, .. } = &mut self.ends[n].what else { return true };
            if done >= most && !far.has_more() {
                return true;
            }
            match far.receive(takes) {
                Ok(Some(packet)) => self.sent(n, packet, None, told),
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
        true
    }

    /// An end sends a packet. `done` is of whoever waits for it to have gone.
    fn sent(&mut self, n: usize, packet: Packet, done: Option<Token>, told: &mut Told) {
        let seen = packet.bytes.len() <= MOST && self.ends[n].up && !self.filtered(n, &packet);
        self.goes(n, packet, seen, done, told);
    }
    /// What the filters let pass goes to the others.
    fn goes(&mut self, n: usize, packet: Packet, seen: bool, done: Option<Token>, told: &mut Told) {
        let to: Vec<usize> = if seen { (0..self.ends.len()).filter(|m| *m != n && self.ends[*m].there()).collect() } else { Vec::new() };
        match to[..] {
            [to] => {
                let e = &mut self.ends[to];
                e.bytes += packet.bytes.len();
                e.waits.push_back(Waiting { going: Going::new(packet), done: done.map(|t| (n, t)) });
            }
            _ => {
                for to in &to {
                    let e = &mut self.ends[*to];
                    if e.waits.len() < KEPT && e.bytes + packet.bytes.len() <= KEPT_BYTES {
                        e.bytes += packet.bytes.len();
                        e.waits.push_back(Waiting { going: Going::new(packet.clone()), done: None });
                    }
                }
                told.extend(done.map(|t| (n, t, Answer::Done)));
            }
        }
    }
    /// Whether a filter took it: first those of whoever sends it, and then those of whoever has it, the other way around.
    fn filtered(&mut self, n: usize, packet: &Packet) -> bool {
        if self.ends[n].filters.iter_mut().any(|(_, f)| f.see(packet, Way::Out) == Verdict::Taken) {
            return true;
        }
        let mut others = self.ends.iter_mut().enumerate().filter(|(m, e)| *m != n && !matches!(e.what, What::Gone));
        // A hub has no filters of its own ends in the original: there is only one other end where they are.
        others.any(|(_, e)| e.filters.iter_mut().rev().any(|(_, f)| f.see(packet, Way::In) == Verdict::Taken))
    }

    /// Everything that waits and can go, goes.
    fn pump(&mut self, told: &mut Told) {
        loop {
            for n in 0..self.ends.len() {
                match self.ends[n].what {
                    What::Card { .. } if !self.held => self.give(n, told),
                    What::Far { .. } => self.push(n, told),
                    _ => {}
                }
            }
            // What was already brought from a file wakes nobody any more.
            let more = (0..self.ends.len()).find(|n| matches!(&self.ends[*n].what, What::Far { far, .. } if far.has_more()) && self.wanted(*n));
            if !more.is_some_and(|n| self.read(n, 0, told)) {
                return;
            }
        }
    }
    fn push(&mut self, n: usize, told: &mut Told) {
        let Inner { ends, room, .. } = self;
        let e = &mut ends[n];
        let What::Far { far, .. } = &mut e.what else { return };
        while let Some(w) = e.waits.front_mut() {
            let mut answer = Answer::Done;
            if far.is_up() {
                let sent = if far.takes_work() {
                    far.send(&w.going.packet.bytes, &w.going.packet.work)
                } else {
                    match w.going.piece(room) {
                        Some(p) => far.send(p, &Work::default()),
                        None => Err(std::io::ErrorKind::InvalidData.into()),
                    }
                };
                match sent {
                    Ok(true) if !far.takes_work() && w.going.step() => continue,
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(_) => answer = Answer::Failed,
                }
            }
            e.bytes -= w.going.packet.bytes.len();
            if let Some((to, token)) = w.done {
                told.push((to, token, answer));
            }
            e.waits.pop_front();
        }
    }
    /// What waits for a card that has asked for it.
    fn give(&mut self, n: usize, told: &mut Told) {
        let Inner { ends, room, .. } = self;
        let e = &mut ends[n];
        let What::Card { hears, .. } = &mut e.what else { return };
        let Some((token, most, takes)) = *hears else { return };
        let (mut list, mut bytes) = (Vec::new(), 0);
        while list.len() < most.into() && bytes < AT_ONCE {
            let Some(w) = e.waits.front_mut() else { break };
            let work = w.going.packet.work;
            let as_it_is = if work.cut.is_some() { takes.cut && takes.sum } else { work.sum.is_none() || takes.sum };
            let (packet, more) = if as_it_is {
                (Some(w.going.packet.clone()), false)
            } else {
                let piece = w.going.piece(room).map(|p| Packet { bytes: p.into(), work: Work { good: true, ..Work::default() } });
                let more = piece.is_some() && w.going.step();
                (piece, more)
            };
            if !more {
                e.bytes -= w.going.packet.bytes.len();
                if let Some((to, token)) = w.done {
                    told.push((to, token, Answer::Done));
                }
                e.waits.pop_front();
            }
            let Some(mut packet) = packet else { continue };
            if packet.bytes.len() < LEAST && !e.short {
                let mut whole = [0; LEAST];
                whole[..packet.bytes.len()].copy_from_slice(&packet.bytes);
                packet.bytes = whole.into();
            }
            bytes += packet.bytes.len();
            list.push(packet);
        }
        if !list.is_empty() {
            *hears = None;
            told.push((n, token, Answer::Packets(list.into())));
        }
    }
}

impl End {
    fn there(&self) -> bool {
        self.up && !matches!(self.what, What::Gone)
    }
}

impl Port {
    /// This card has frames shorter than 60 bytes as they come, without zeros up to there: those of VirtIO, whose guests may give smaller buffers.
    pub fn take_short(&self) {
        lock(&self.net.inner).ends[self.n].short = true;
    }
    /// How its far end is. Nothing for a card.
    pub fn info(&self) -> String {
        match &lock(&self.net.inner).ends[self.n].what {
            What::Far { far, .. } => far.info(),
            _ => String::new(),
        }
    }
    /// The state of its cable. A card is told; what is sent without a cable is lost.
    pub fn set_link(&self, up: bool) {
        self.net.do_later(|i, told| {
            let e = &mut i.ends[self.n];
            e.up = up;
            if let What::Card { link, .. } = &mut e.what
                && let Some((token, _)) = link.take_if(|(_, seen)| *seen != up)
            {
                told.push((self.n, token, Answer::Link(up)));
            }
        });
    }
    /// False if the one that it was to be beside is not here.
    pub fn add_filter(&self, name: u64, filter: Box<dyn Filter>, at: Spot) -> bool {
        self.net.do_later(|i, _| {
            let all = &mut i.ends[self.n].filters;
            let of = |name: u64| all.iter().position(|f| f.0 == name);
            let at = match at {
                Spot::First => Some(0),
                Spot::Last => Some(all.len()),
                Spot::Before(other) => of(other),
                Spot::Behind(other) => of(other).map(|n| n + 1),
            };
            at.map(|at| all.insert(at, (name, filter))).is_some()
        })
    }
    /// A packet that a filter had, or that it brings, goes on from the one after it. False, and it is as before, if there is no room for it now.
    pub fn go_on(&self, name: u64, way: Way, packet: &Packet) -> bool {
        self.net.do_later(|i, told| {
            let n = self.n;
            // What the others send comes from one of them; which one does not matter, for a filter is only where there are two ends.
            let Some(other) = (0..i.ends.len()).find(|m| *m != n && !matches!(i.ends[*m].what, What::Gone)) else { return true };
            let (from, to) = if way == Way::Out { (n, other) } else { (other, n) };
            if packet.bytes.len() > MOST || !i.ends[from].there() || !i.ends[to].there() {
                return true;
            }
            if i.ends[to].waits.len() >= KEPT || i.ends[to].bytes >= KEPT_BYTES {
                return false;
            }
            let all = &mut i.ends[n].filters;
            let at = all.iter().position(|f| f.0 == name);
            let taken = match (way, at) {
                (_, None) => false,
                (Way::Out, Some(at)) => all[at + 1..].iter_mut().any(|(_, f)| f.see(packet, way) == Verdict::Taken),
                (Way::In, Some(at)) => all[..at].iter_mut().rev().any(|(_, f)| f.see(packet, way) == Verdict::Taken),
            };
            if !taken {
                i.goes(from, packet.clone(), true, None, told);
                i.pump(told);
            }
            true
        })
    }
    pub fn remove_filter(&self, name: u64) {
        self.net.do_later(|i, _| i.ends[self.n].filters.retain(|f| f.0 != name));
    }
    /// It is not of the net any more. What waited for it is lost, and whoever sent it is told that it went.
    pub fn remove(&self) {
        self.take_far();
    }
    /// The same, and it gives the far end that it had, to be put in another net.
    pub fn take_far(&self) -> Option<Box<dyn Far>> {
        let mut was = None;
        self.net.do_later(|i, told| {
            let e = &mut i.ends[self.n];
            if let What::Far { far, watched: Some(_) } = &e.what
                && let Some(fd) = far.fd()
            {
                self.net.turn.shared.unwatch(fd);
            }
            if let What::Far { far, .. } = std::mem::replace(&mut e.what, What::Gone) {
                was = Some(far);
            }
            e.bytes = 0;
            e.filters.clear();
            told.extend(e.waits.drain(..).filter_map(|w| w.done).map(|(to, token)| (to, token, Answer::Done)));
        });
        was
    }

    /// For a card. What can be answered at once is, and what is of others goes by the thread.
    fn ask(&self, token: Token, call: impl FnOnce(&mut Inner, &mut Told)) -> Option<Answer> {
        let net = &self.net;
        let mut inner = lock(&net.inner);
        let mut told = Told::new();
        call(&mut inner, &mut told);
        net.arm(&mut inner);
        let mine = told.iter().position(|(n, t, _)| *n == self.n && *t == token).map(|at| told.remove(at).2);
        if !told.is_empty() {
            net.turn.shared.later(Net::answers(&inner, told));
        }
        mine
    }
    fn transmit(&self, token: Token, packet: Packet) -> Option<Answer> {
        self.ask(token, |i, told| {
            i.sent(self.n, packet, Some(token), told);
            i.pump(told);
        })
    }
    /// One that goes straight from the memory of its guest to the only other end, with nobody looking at it nor any before it. `None` if it is not so, or if there is no room now: then it is copied, and it waits.
    fn straight(&self, bytes: &[Lent], work: &Work) -> Option<Answer> {
        let mut i = lock(&self.net.inner);
        let mine = &i.ends[self.n];
        if !mine.up || !mine.filters.is_empty() {
            return None;
        }
        let mut others = i.ends.iter_mut().enumerate().filter(|(m, e)| *m != self.n && !matches!(e.what, What::Gone));
        let (Some((_, e)), None) = (others.next(), others.next()) else { return None };
        if !e.up || !e.filters.is_empty() || !e.waits.is_empty() {
            return None;
        }
        let What::Far { far, .. } = &mut e.what else { return None };
        if !far.is_up() || !far.takes_work() {
            return None;
        }
        match far.send_lent(bytes, work)? {
            Ok(true) => Some(Answer::Done),
            Ok(false) => None,
            Err(_) => Some(Answer::Failed),
        }
    }
    fn hear(&self, token: Token, most: u16, takes: Takes) -> Option<Answer> {
        self.ask(token, |i, told| {
            if let What::Card { hears, .. } = &mut i.ends[self.n].what {
                *hears = Some((token, most.max(1), takes));
            }
            // A card that asks because its guest has just made room has what already waits in the file before that call ends, as the guest may look at once.
            let most = if straight() { READ } else { usize::from(i.may_read()) };
            if most > 0 {
                for n in 0..i.ends.len() {
                    // One that broke is seen by the thread.
                    if matches!(i.ends[n].what, What::Far { .. }) {
                        i.read(n, most, told);
                    }
                }
                if !told.iter().any(|t| matches!(t.2, Answer::Packets(_))) && i.ends.iter().all(|e| e.waits.is_empty()) {
                    i.reads.1 = 0;
                }
            }
            i.pump(told);
        })
    }
    fn link(&self, token: Token, seen: bool) -> Option<Answer> {
        self.ask(token, |i, told| {
            let e = &mut i.ends[self.n];
            if e.up != seen {
                told.push((self.n, token, Answer::Link(e.up)));
            } else if let What::Card { link, .. } = &mut e.what {
                *link = Some((token, seen));
            }
        })
    }
    fn forget(&self, token: Token) {
        let mut i = lock(&self.net.inner);
        if let What::Card { hears, link, .. } = &mut i.ends[self.n].what {
            hears.take_if(|h| h.0 == token);
            link.take_if(|l| l.0 == token);
        }
        for w in i.ends.iter_mut().flat_map(|e| &mut e.waits) {
            w.done.take_if(|(n, t)| *n == self.n && *t == token);
        }
    }
}

/// The outside of a card: one end for each of its queues.
pub struct Cable {
    pub queues: Vec<Port>,
    /// Where what a card leaves in the memory of its guest is read, for `Frame::Guest`. It is copied before the answer, so nobody reads there later.
    pub memory: Arc<Mutex<Memory>>,
    /// Between two calls there is nothing in it: it is only to have its room.
    lent: Vec<Lent>,
}

impl Cable {
    pub fn new(queues: Vec<Port>, memory: Arc<Mutex<Memory>>) -> Cable {
        Cable { queues, memory, lent: Vec::new() }
    }
    fn straight(&mut self, queue: usize, pieces: &Pieces, work: &Work) -> Option<Answer> {
        if pieces.len_all() > MOST as u64 {
            return None;
        }
        self.lent.clear();
        let memory = lock(&self.memory);
        let there = pieces.iter().all(|(at, len)| memory.lend_all(*at, (*len).into(), false, &mut self.lent).is_ok());
        drop(memory);
        let answer = if there { self.queues.get(queue)?.straight(&self.lent, work) } else { None };
        self.lent.clear();
        answer
    }
    fn copied(&self, pieces: &Pieces) -> Option<Arc<[u8]>> {
        let len = usize::try_from(pieces.len_all()).ok().filter(|n| *n <= MOST)?;
        let memory = lock(&self.memory);
        let mut all = vec![0; len];
        let mut rest = &mut all[..];
        for (at, len) in pieces.iter() {
            let (now, later) = std::mem::take(&mut rest).split_at_mut(*len as usize);
            memory.read(*at, now).ok()?;
            rest = later;
        }
        Some(all.into())
    }
}

impl Outside for Cable {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let (queue, what) = match what {
            Request::Of { drive, what } => (usize::from(drive), *what),
            what => (0, what),
        };
        if let Request::Transmit { bytes: Frame::Guest(pieces), work } = &what
            && let Some(answer) = self.straight(queue, pieces, work)
        {
            return Some(answer);
        }
        let Some(port) = self.queues.get(queue) else { return what.is_work().then_some(Answer::Failed) };
        match what {
            Request::Transmit { bytes, work } => {
                let bytes = match bytes {
                    Frame::Own(b) => Some(b),
                    Frame::Guest(p) => self.copied(&p),
                };
                match bytes {
                    Some(bytes) => port.transmit(token, Packet { bytes, work }),
                    None => Some(Answer::Failed),
                }
            }
            Request::Hear { most, takes } => port.hear(token, most, takes),
            Request::Link { seen } => port.link(token, seen),
            what => what.is_work().then_some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.queues.iter().for_each(|p| p.forget(token));
    }
}
