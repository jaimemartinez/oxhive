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
use crate::far::{Far, Going, Got};
use crate::filter::{Filter, Verdict, Way};
use crate::socket::with_room;
use crate::turn::{Answers, Ends, Turn, is_thread, lock, straight};
use crate::{LEAST, MOST};
use oxhive_engine_base::{Answer, Arrived, Back, APART, Frame, Lent, Memory, Outside, Packet, Pieces, Request, Shared, Takes, Token, Work};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most that waits for one end: the packets of QEMU, and also so many bytes.
const KEPT: usize = 10_000;
const KEPT_BYTES: usize = 32 << 20;
/// What goes in one answer, or is read in one turn; one more packet may go over it.
const AT_ONCE: usize = 256 << 10;
const READ: usize = 64;
/// How much of the memory of a guest is offered for one packet, when the last one was long and when it was not. One that does not fit there is not lost: the rest is copied.
const LONG: usize = 65_536 + 256;
const NOT_LONG: usize = 4096;
/// Packets of a card are of the same burst when no more than this is between them.
const NEAR: Duration = Duration::from_micros(200);
/// From this one on the thread sends them. One that still has to be cut is long, and is left sooner.
const IN_A_ROW: u32 = 2;
/// How many times a card may read by itself in the call of a processor, without having rested this long: between two of the same call there is less, and between two calls there is more.
const STRAIGHT: u32 = 16;
const REST: Duration = Duration::from_micros(50);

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
    /// What the thread is to send, in the order in which it was given, and whether it was called for it.
    soon: VecDeque<Soon>,
    called: bool,
}

/// A packet that is still where its guest left it. Whoever sent it has no answer yet, so it is there.
struct Soon {
    n: usize,
    token: Token,
    bytes: Frame,
    work: Work,
    memory: Arc<Mutex<Memory>>,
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
    /// When it sent the last one, and how many it has sent one behind another with none for it between them.
    last: Option<Instant>,
    row: u32,
    /// The last one that came was long.
    long: bool,
}

enum What {
    Card {
        back: Back,
        hears: Option<Hears>,
        link: Option<(Token, bool)>,
    },
    Far {
        far: Box<dyn Far>,
        /// What is waited for of its file: reading, writing.
        watched: Option<(bool, bool)>,
    },
    Gone,
}

/// What a card asked for.
struct Hears {
    token: Token,
    most: u16,
    takes: Takes,
    into: Option<Room>,
}

/// The buffers of a guest where packets go straight, for `Request::Into`.
///
/// They are only written with the lock of the net, and only while the machine runs: so whoever has forgotten the request, or has stopped the net, knows that nothing more is.
struct Room {
    lent: Vec<Lent>,
    /// Where the pieces of each buffer end in `lent`.
    ends: Vec<usize>,
    pieces: Pieces,
    counts: Arc<[u16]>,
    /// What is left alone at the beginning of each packet: the header, and the bytes that go apart.
    skip: usize,
    memory: Arc<Mutex<Memory>>,
    /// How many buffers are taken, by whom, and with how many bytes.
    taken: usize,
    /// The first piece of the next one.
    at: usize,
    came: Vec<Arrived>,
    bytes: usize,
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
            inner: Mutex::new(Inner { ends: Vec::new(), held: false, room: Vec::new(), soon: VecDeque::new(), called: false, reads: (None, 0) }),
        })
    }
    fn add(self: &Arc<Self>, what: What) -> Port {
        let mut inner = lock(&self.inner);
        let end = End { what, up: true, waits: VecDeque::new(), bytes: 0, short: false, filters: Vec::new(), last: None, row: 0, long: true };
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
    /// Sends what the cards left for the thread. Only the thread calls this.
    pub(crate) fn send_soon(&self) -> Answers {
        let mut inner = lock(&self.inner);
        let mut told = Told::new();
        let mut lent = Vec::new();
        for _ in 0..READ {
            let Some(s) = inner.soon.pop_front() else { break };
            let answer = match &s.bytes {
                Frame::Guest(p) if lend(&s.memory, p, &mut lent) => inner.straight(s.n, &lent, &s.work),
                _ => None,
            };
            if let Some(answer) = answer {
                told.push((s.n, s.token, answer));
            } else if let Some(bytes) = copied(&s.memory, s.bytes) {
                inner.sent(s.n, Packet { bytes, work: s.work }, Some(s.token), &mut told);
                inner.pump(&mut told);
            } else {
                told.push((s.n, s.token, Answer::Failed));
            }
        }
        inner.called = !inner.soon.is_empty();
        if inner.called {
            self.turn.shared.soon(self.number);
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
    /// Whether this end is read: some other one can take a packet of it now. Or, if there are filters, or if it is a connection, whose end would not be known otherwise, one is brought before anybody wants it, and it waits here.
    fn wanted(&self, n: usize) -> bool {
        let connection = matches!(&self.ends[n].what, What::Far { far, .. } if far.is_connection());
        if (connection || self.ends.iter().any(|e| !e.filters.is_empty())) && self.others(n).all(|e| e.waits.is_empty()) {
            return true;
        }
        !self.held
            && self.others(n).any(|e| match &e.what {
                What::Card { hears, .. } => hears.as_ref().is_some_and(|h| e.waits.len() < usize::from(h.most) && e.bytes < AT_ONCE && h.into.as_ref().is_none_or(Room::has_more)),
                What::Far { far, .. } => far.is_up() && e.waits.is_empty(),
                What::Gone => false,
            })
    }
    /// The work that all the cards take from this end.
    fn takes(&self, n: usize) -> Takes {
        let mut all = self.others(n).filter_map(|e| match &e.what {
            What::Card { hears, .. } => Some(hears.as_ref().map_or(Takes::default(), |h| h.takes)),
            _ => None,
        });
        let first = all.next().unwrap_or_default();
        all.fold(first, |a, b| Takes { sum: a.sum && b.sum, cut: a.cut && b.cut })
    }

    /// Brings what a far end has, while somebody wants it. False if it broke.
    fn read(&mut self, n: usize, most: usize, told: &mut Told) -> bool {
        let good = self.read_all(n, most, told);
        for (n, e) in self.ends.iter_mut().enumerate() {
            if let What::Card { hears, .. } = &mut e.what
                && let Some(Hears { token, into: Some(room), .. }) = hears.take_if(|h| h.into.as_ref().is_some_and(|r| !r.came.is_empty()))
            {
                e.row = 0;
                told.push((n, token, Answer::Went(room.came.into())));
            }
        }
        good
    }
    fn read_all(&mut self, n: usize, most: usize, told: &mut Told) -> bool {
        let takes = self.takes(n);
        for done in 0.. {
            if !self.wanted(n) {
                return true;
            }
            let What::Far { far, .. } = &self.ends[n].what else { return true };
            if done >= most && !far.has_more() {
                return true;
            }
            match self.read_into(n, takes, told) {
                Some(Ok(true)) => continue,
                Some(Ok(false)) => return true,
                Some(Err(_)) => return false,
                None => {}
            }
            let What::Far { far, .. } = &mut self.ends[n].what else { return true };
            match far.receive(takes) {
                Ok(Some(packet)) => self.sent(n, packet, None, told),
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
        true
    }

    /// One that goes straight to the memory of the guest of the only other end, with nobody looking at it nor any before it. False if there is none now; `None` if it cannot be so.
    fn read_into(&mut self, n: usize, takes: Takes, told: &mut Told) -> Option<std::io::Result<bool>> {
        if !self.ends[n].up || !self.ends[n].filters.is_empty() {
            return None;
        }
        let mut others = self.ends.iter().enumerate().filter(|(m, e)| *m != n && !matches!(e.what, What::Gone)).map(|(m, _)| m);
        let (Some(to), None) = (others.next(), others.next()) else { return None };
        let [mine, e] = self.ends.get_disjoint_mut([n, to]).ok()?;
        if !e.up || !e.filters.is_empty() || !e.waits.is_empty() || !e.short {
            return None;
        }
        let (What::Far { far, .. }, What::Card { hears: Some(Hears { into: Some(room), .. }), .. }) = (&mut mine.what, &mut e.what) else { return None };
        if far.has_more() {
            return None;
        }
        let (long, mut other) = (&mut mine.long, None);
        let read = with_room(|over| {
            let (to, offered) = room.next(if *long { LONG } else { NOT_LONG });
            let got = match far.receive_lent(takes, to, room.skip, over)? {
                Ok(Some(got)) => got,
                Ok(None) => return Some(Ok(false)),
                Err(e) => return Some(Err(e)),
            };
            *long = got.len > NOT_LONG;
            if (1..=MOST).contains(&got.len) {
                // What was asked before the work that is taken changed may still have it.
                let work = &got.work;
                let as_it_is = if work.cut.is_some() { takes.cut && takes.sum } else { work.sum.is_none() || takes.sum };
                if !as_it_is || !room.take(&got, offered, over) {
                    other = room.whole(&got, offered, over);
                }
            }
            Some(Ok(true))
        })?;
        if let Some(packet) = other {
            self.sent(n, packet, None, told);
        }
        Some(read)
    }

    /// One that goes straight from the memory of its guest to the only other end, with nobody looking at it nor any before it. `None` if it is not so, or if there is no room now: then it is copied, and it waits.
    fn straight(&mut self, n: usize, bytes: &[Lent], work: &Work) -> Option<Answer> {
        let mine = &self.ends[n];
        if !mine.up || !mine.filters.is_empty() {
            return None;
        }
        let mut others = self.ends.iter_mut().enumerate().filter(|(m, e)| *m != n && !matches!(e.what, What::Gone));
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
        let Some(Hears { token, most, takes, .. }) = *hears else { return };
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
            e.row = 0;
            told.push((n, token, Answer::Packets(list.into())));
        }
    }
}

impl Room {
    /// `None` if some of it is not memory that can be written, or if there are not as many pieces as it says.
    fn new(memory: &Arc<Mutex<Memory>>, pieces: Pieces, counts: Arc<[u16]>, head: usize) -> Option<Room> {
        let (mut lent, mut ends) = (Vec::with_capacity(pieces.len()), Vec::with_capacity(counts.len()));
        let (m, mut all) = (lock(memory), pieces.iter());
        for n in counts.iter() {
            for (at, len) in all.by_ref().take((*n).into()) {
                m.lend_all(*at, (*len).into(), true, &mut lent).ok()?;
            }
            ends.push(lent.len());
        }
        if counts.iter().map(|n| usize::from(*n)).sum::<usize>() != pieces.len() {
            return None;
        }
        drop((m, all));
        Some(Room { lent, ends, pieces, counts, skip: head + APART, memory: memory.clone(), taken: 0, at: 0, came: Vec::new(), bytes: 0 })
    }
    fn has_more(&self) -> bool {
        self.taken < self.ends.len() && self.bytes < AT_ONCE
    }
    /// The pieces of the buffers that nobody has taken: whole buffers until there are so many bytes, and one at least. And how many bytes there are in them after those that are left alone.
    fn next(&self, bytes: usize) -> (&[Lent], usize) {
        // As many as go in one call.
        const PIECES: usize = 125;
        let from = self.taken.checked_sub(1).map_or(0, |n| self.ends[n]);
        let (mut to, mut sum) = (from, 0);
        for (n, end) in self.ends.iter().enumerate().skip(self.taken) {
            if n > self.taken && (sum >= bytes || end - from > PIECES) {
                break;
            }
            sum += self.lent[to..*end].iter().map(Lent::len).sum::<usize>();
            to = *end;
        }
        (&self.lent[from..to], sum.saturating_sub(self.skip))
    }
    /// Where a packet goes that begins in the next buffer, after what is left alone: each address, and which bytes of those behind the first ones go there.
    fn places(&self) -> impl Iterator<Item = (u64, std::ops::Range<usize>)> {
        let (mut skip, mut at) = (self.skip, 0);
        self.pieces[self.at..].iter().map(move |(address, len)| {
            let from = skip.min(*len as usize);
            skip -= from;
            let part = at..at + (*len as usize - from);
            at = part.end;
            (address + from as u64, part)
        })
    }
    /// Counts the packet that was just put from the next buffer on. What was more than what was offered is copied to the buffers behind. False if there are not enough, and then nothing is taken.
    fn take(&mut self, got: &Got, offered: usize, over: &[u8]) -> bool {
        let need = (self.skip - APART + got.len) as u64;
        let (mut sum, mut at) = (0, self.at);
        let Some(n) = self.counts[self.taken..].iter().position(|n| {
            let to = at + usize::from(*n);
            sum += self.pieces[at..to].iter().map(|p| u64::from(p.1)).sum::<u64>();
            at = to;
            sum >= need
        }) else {
            return false;
        };
        let rest = got.len.saturating_sub(APART);
        if rest > offered {
            let memory = lock(&self.memory);
            for (address, part) in self.places().take_while(|(_, p)| p.start < rest) {
                let (from, to) = (part.start.max(offered), part.end.min(rest));
                if from < to && memory.write(address + (from - part.start) as u64, &over[from - offered..to - offered]).is_err() {
                    return false;
                }
            }
        }
        (self.taken, self.at) = (self.taken + n + 1, at);
        self.bytes += got.len;
        self.came.push(Arrived { first: got.first, len: got.len as u32, buffers: n as u16 + 1, work: got.work });
        true
    }
    /// The same packet, taken out of those buffers.
    fn whole(&self, got: &Got, offered: usize, over: &[u8]) -> Option<Packet> {
        let mut bytes = vec![0; got.len];
        let (first, rest) = bytes.split_at_mut(got.len.min(APART));
        first.copy_from_slice(&got.first[..first.len()]);
        let (there, behind) = rest.split_at_mut(rest.len().min(offered));
        let (memory, len) = (lock(&self.memory), there.len());
        for (address, part) in self.places().take_while(|(_, p)| p.start < len) {
            let to = part.end.min(len);
            memory.read(address, &mut there[part.start..to]).ok()?;
        }
        behind.copy_from_slice(&over[..behind.len()]);
        Some(Packet { bytes: bytes.into(), work: got.work })
    }
}

impl End {
    fn there(&self) -> bool {
        self.up && !matches!(self.what, What::Gone)
    }
}

impl Port {
    /// See [`Turn::lend`].
    pub fn lend_thread(&self) -> Option<Ends> {
        self.net.turn.lend()
    }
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
    /// Sends a packet as if its card did. Nobody waits for it, and it is lost where one of the card would be.
    pub fn say(&self, bytes: &[u8]) {
        self.net.do_later(|i, told| {
            i.sent(self.n, Packet { bytes: bytes.into(), work: Work::default() }, None, told);
            i.pump(told);
        });
    }
    /// The memory of the machine is not what it was. What a card left to be written straight is looked for again, so that nothing is written where there was some before.
    pub fn memory_changed(&self) {
        let mut i = lock(&self.net.inner);
        if let What::Card { hears: Some(h), .. } = &mut i.ends[self.n].what
            && let Some(r) = h.into.take()
        {
            h.into = Room::new(&r.memory, r.pieces, r.counts, r.skip - APART);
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
            i.soon.retain(|s| s.n != self.n);
            let e = &mut i.ends[self.n];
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
    fn straight(&self, bytes: &[Lent], work: &Work) -> Option<Answer> {
        lock(&self.net.inner).straight(self.n, bytes, work)
    }
    /// Whether a packet that a card sends now is left to the thread: when others wait for it already, or when it is one of many. The guest goes on meanwhile, and what it adds goes in the same turn. A lone one goes at once, which is sooner.
    fn is_for_later(&self, work: &Work) -> bool {
        let mut i = lock(&self.net.inner);
        if i.soon.iter().any(|s| s.n == self.n) {
            return true;
        }
        let e = &mut i.ends[self.n];
        let now = Instant::now();
        let near = e.last.replace(now).is_some_and(|l| now - l < NEAR);
        e.row = if near { e.row.saturating_add(1) } else { 0 };
        !is_thread() && near && (work.cut.is_some() || e.row >= IN_A_ROW)
    }
    fn leave(&self, token: Token, bytes: Frame, work: Work, memory: &Arc<Mutex<Memory>>) {
        let mut i = lock(&self.net.inner);
        i.soon.push_back(Soon { n: self.n, token, bytes, work, memory: memory.clone() });
        if !std::mem::replace(&mut i.called, true) {
            self.net.turn.shared.soon(self.net.number);
        }
    }
    fn hear(&self, token: Token, most: u16, takes: Takes, into: Option<Room>) -> Option<Answer> {
        self.ask(token, |i, told| {
            if let What::Card { hears, .. } = &mut i.ends[self.n].what {
                *hears = Some(Hears { token, most: most.max(1), takes, into });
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
                if !told.iter().any(|t| matches!(t.2, Answer::Packets(_) | Answer::Went(_))) && i.ends.iter().all(|e| e.waits.is_empty()) {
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
        i.soon.retain(|s| s.n != self.n || s.token != token);
        if let What::Card { hears, link, .. } = &mut i.ends[self.n].what {
            hears.take_if(|h| h.token == token);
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
    bursts: bool,
}

impl Cable {
    pub fn new(queues: Vec<Port>, memory: Arc<Mutex<Memory>>) -> Cable {
        Cable { queues, memory, lent: Vec::new(), bursts: false }
    }
    /// Many packets one behind another are sent by the thread of the nets, and the processor that gave them does not wait.
    pub fn in_bursts(mut self) -> Cable {
        self.bursts = true;
        self
    }
    fn straight(&mut self, queue: usize, pieces: &Pieces, work: &Work) -> Option<Answer> {
        let there = lend(&self.memory, pieces, &mut self.lent);
        let answer = if there { self.queues.get(queue)?.straight(&self.lent, work) } else { None };
        self.lent.clear();
        answer
    }
}

/// The pieces of a packet, where they are. False if they are not all in the memory, or are more than a packet.
fn lend(memory: &Mutex<Memory>, pieces: &Pieces, lent: &mut Vec<Lent>) -> bool {
    lent.clear();
    if pieces.len_all() > MOST as u64 {
        return false;
    }
    let memory = lock(memory);
    pieces.iter().all(|(at, len)| memory.lend_all(*at, (*len).into(), false, lent).is_ok())
}
fn copied(memory: &Mutex<Memory>, bytes: Frame) -> Option<Shared> {
    let pieces = match bytes {
        Frame::Own(b) => return Some(b),
        Frame::Guest(p) => p,
    };
    let len = usize::try_from(pieces.len_all()).ok().filter(|n| *n <= MOST)?;
    let memory = lock(memory);
    let mut all = vec![0; len];
    let mut rest = &mut all[..];
    for (at, len) in pieces.iter() {
        let (now, later) = std::mem::take(&mut rest).split_at_mut(*len as usize);
        memory.read(*at, now).ok()?;
        rest = later;
    }
    Some(all.into())
}

impl Outside for Cable {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let (queue, what) = match what {
            Request::Of { drive, what } => (usize::from(drive), *what),
            what => (0, what),
        };
        let what = match what {
            Request::Transmit { bytes, work } if self.bursts && self.queues.get(queue).is_some_and(|p| p.is_for_later(&work)) => {
                self.queues[queue].leave(token, bytes, work, &self.memory);
                return None;
            }
            what => what,
        };
        if let Request::Transmit { bytes: Frame::Guest(pieces), work } = &what
            && let Some(answer) = self.straight(queue, pieces, work)
        {
            return Some(answer);
        }
        let Some(port) = self.queues.get(queue) else { return what.is_work().then_some(Answer::Failed) };
        match what {
            Request::Transmit { bytes, work } => {
                match copied(&self.memory, bytes) {
                    Some(bytes) => port.transmit(token, Packet { bytes, work }),
                    None => Some(Answer::Failed),
                }
            }
            Request::Hear { most, takes } => port.hear(token, most, takes, None),
            // Whoever gave what is no memory hears it as before, and finds it when it writes there.
            Request::Into { pieces, counts, head, takes } => {
                let most = counts.len().min(u16::MAX.into()) as u16;
                port.hear(token, most, takes, Room::new(&self.memory, pieces, counts, head.into()))
            }
            Request::Link { seen } => port.link(token, seen),
            what => what.is_work().then_some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.queues.iter().for_each(|p| p.forget(token));
    }
}
