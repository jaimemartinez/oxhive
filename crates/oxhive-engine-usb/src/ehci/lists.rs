// Spec: docs/engine-specs/usb-ehci.md
// Public: Enhanced Host Controller Interface Specification for Universal Serial Bus, revision 1.0, Intel, March 2002, chapters 3 and 4
//! The lists that the guest has in its memory: that of all the queues, and one for each frame.
use super::*;

/// The most bytes that come back with an answer.
pub(super) const BACK: usize = 4096;
/// So many packets are under way at most.
pub(super) const ASKED: usize = 512;
/// Queues in the list, and steps along that of a frame.
const QUEUES: usize = 100;
const STEPS: u32 = 256;
/// Blocks of those that go by the clock in one frame.
const TIMED: u32 = 16;
/// Blocks of one queue that end without any device, one after another.
const TURNS: u32 = 64;
const VALID: u8 = 32;

/// The third word of a block, and the seventh of a queue.
mod token {
    pub const FAILED: u32 = 1 << 3;
    pub const BABBLE: u32 = 1 << 4;
    pub const HALTED: u32 = 1 << 6;
    pub const ACTIVE: u32 = 1 << 7;
    pub const ERRORS: u32 = 3 << 10;
    pub const PAGE: u32 = 7 << 12;
    pub const TELLS: u32 = 1 << 15;
    pub const LEFT: u32 = 0x7fff << 16;
    pub const TOGGLE: u32 = 1 << 31;
}

type Queue = [u32; 12];

/// The address and the end, with the way in bit 12.
fn end_of(q: &Queue) -> u32 {
    q[1] & 0xf7f | u32::from(q[6] >> 8 & 3 == 1) << 12
}
/// Where the bytes of a block are: 5 pages at most.
fn places_of(q: &Queue) -> Option<Vec<(u64, u32)>> {
    let mut left = q[6] >> 16 & 0x7fff;
    let mut page = (q[6] >> 12 & 7) as usize;
    let mut from = q[7] & 0xfff;
    let mut all: Vec<(u64, u32)> = vec![];
    if left > 5 * 4096 {
        return None;
    }
    while left != 0 {
        let at = *q.get(7..12)?.get(page)? & !0xfff | from;
        let len = left.min(4096 - from);
        match all.last_mut().filter(|l| l.0 + u64::from(l.1) == u64::from(at)) {
            Some(l) => l.1 += len,
            None => all.push((at.into(), len)),
        }
        (left, page, from) = (left - len, page + 1, 0);
    }
    Some(all)
}

impl<const CHIP: usize> Ehci<CHIP> {
    fn words<const N: usize>(&mut self, at: u32, cx: &mut Cx) -> Option<[u32; N]> {
        let mut words = [0; N];
        for (n, w) in words.iter_mut().enumerate() {
            let mut b = [0; 4];
            if cx.memory().and_then(|m| m.read(u64::from(at) + 4 * n as u64, &mut b)).is_err() {
                self.unreachable(cx);
                return None;
            }
            *w = u32::from_le_bytes(b);
        }
        Some(words)
    }
    fn set_words(&mut self, at: u32, words: &[u32], cx: &mut Cx) {
        for (n, w) in words.iter().enumerate() {
            if cx.memory().and_then(|m| m.write(u64::from(at) + 4 * n as u64, &w.to_le_bytes())).is_err() {
                return self.unreachable(cx);
            }
        }
    }
    /// The memory of the guest does not answer: it stops.
    fn unreachable(&mut self, cx: &mut Cx) {
        self.s.command &= !cmd::RUN;
        self.tell(sts::SYSTEM, cx);
        self.take_back(|_| true, cx);
        self.settle(cx);
    }
    fn runs(&self, which: u32) -> bool {
        !self.s.resetting && self.s.command & (cmd::RUN | which) == cmd::RUN | which
    }

    /// All that comes with the time.
    pub(super) fn turn(&mut self, cx: &mut Cx) {
        let late = self.late(cx);
        let Some(ends) = self.s.ends.filter(|_| late != 0) else { return self.wake(cx) };
        self.s.quiet = (self.s.quiet + 1).min(self.setup.most / 2);
        for a in &mut self.s.asked {
            a.valid = a.valid.saturating_sub(1);
        }
        // Those that are too old are lost.
        let lost = late.saturating_sub(self.setup.most);
        self.s.ends = Some(ends.after(u64::from(late) * FRAME));
        for n in 0..late {
            if n >= lost && self.runs(cmd::FRAMES) {
                self.frame((self.s.index >> 3) as u16, cx);
            }
            self.s.index = (self.s.index + 8) & 0x3fff;
            if self.s.index & 0x1fff == 0 {
                self.tell(sts::TURNED, cx);
            }
            if self.s.ends.is_none() || self.s.resetting {
                return self.wake(cx);
            }
        }
        if self.runs(cmd::LIST) {
            for at in self.around(cx).unwrap_or_default() {
                self.queue(at, None, cx);
            }
        }
        self.take_back(|a| a.valid == 0, cx);
        self.wake(cx);
    }

    /// The queues of the list. `None` if it has no head.
    pub(super) fn around(&mut self, cx: &mut Cx) -> Option<Vec<u32>> {
        let (mut at, mut all, mut has_head) = (self.s.list, vec![], false);
        while all.len() < QUEUES && !all.contains(&at) {
            all.push(at);
            let [next, end] = self.words::<2>(at, cx)?;
            has_head |= end & 1 << 15 != 0;
            // Only queues are in it.
            if next & 1 != 0 || next >> 1 & 3 != 1 {
                break;
            }
            at = next & !0x1f;
        }
        has_head.then_some(all)
    }

    /// The list of a frame.
    pub(super) fn frame(&mut self, frame: u16, cx: &mut Cx) {
        if !self.runs(cmd::FRAMES) {
            return;
        }
        let Some([mut link]) = self.words::<1>(self.s.base | u32::from(frame & 0x3ff) << 2, cx) else { return };
        let mut timed = 0;
        for _ in 0..STEPS {
            if link & 1 != 0 || !self.runs(cmd::FRAMES) {
                return;
            }
            let at = link & !0x1f;
            match link >> 1 & 3 {
                0 => {
                    timed += 1;
                    if timed > TIMED {
                        return self.fault(cx);
                    }
                    self.timed(at, frame, cx);
                }
                1 => self.queue(at, Some(frame), cx),
                // Those that go through a hub in parts, and the marks for them, are passed over.
                _ => {}
            }
            let Some([next]) = self.words::<1>(at, cx) else { return };
            link = next;
        }
    }

    /// Who has an address, if its port is open.
    fn device(&self, address: u32) -> Option<(u8, u32)> {
        places::find(&self.s.places, address as u8 & 0x7f).filter(|w| self.s.ports[usize::from(w.0)].control & (port::ENABLED | port::OWNER) == port::ENABLED)
    }
    fn send(&mut self, asked: Asked, way: Way, pieces: Vec<Piece>, cx: &mut Cx) {
        let timed = asked.part.is_some();
        let (to, end, number) = ((asked.port, asked.route), (asked.end >> 8 & 15) as u8, asked.number);
        self.s.quiet = 0;
        self.s.asked.push(asked);
        for p in pieces {
            self.say(to, Order::Piece(p), cx);
        }
        self.say(to, Order::Packet(Packet { way, end, stream: 0, whole: false, timed, number }), cx);
    }

    /// Goes on with a queue, of the list or of a frame.
    pub(super) fn queue(&mut self, at: u32, frame: Option<u16>, cx: &mut Cx) {
        for _ in 0..TURNS {
            if !self.runs(if frame.is_some() { cmd::FRAMES } else { cmd::LIST }) {
                return;
            }
            let Some(mut q) = self.words::<12>(at, cx) else { return };
            if let Some(n) = self.s.asked.iter().position(|a| a.at == at && a.part.is_none()) {
                let a = &mut self.s.asked[n];
                if q[6] & token::ACTIVE == 0 || q[3] != a.block || end_of(&q) != a.end {
                    // The guest put another one there.
                    self.take_back(|a| a.at == at && a.part.is_none(), cx);
                } else {
                    a.valid = VALID;
                    match a.answer {
                        None | Some(Status::Nothing) => return,
                        Some(status) => {
                            let a = self.s.asked.remove(n);
                            if !self.finish(at, &mut q, status, &a, cx) {
                                return;
                            }
                            continue;
                        }
                    }
                }
            }
            if q[6] & token::HALTED != 0 {
                return;
            }
            if q[6] & token::ACTIVE == 0 {
                // After a short one the guest may want another one next.
                let next = if q[6] & token::LEFT != 0 && q[5] & 1 == 0 { q[5] } else { q[4] };
                if next & 1 != 0 {
                    return;
                }
                let Some(b) = self.words::<8>(next & !0x1f, cx) else { return };
                if b[2] & token::ACTIVE == 0 {
                    return;
                }
                let toggle = if q[1] & 1 << 14 != 0 { b[2] } else { q[6] } & token::TOGGLE;
                (q[3], q[4], q[5], q[6]) = (next & !0x1f, b[0], b[1], b[2] & !token::TOGGLE | toggle);
                q[7..].copy_from_slice(&b[3..]);
                self.set_words(at.wrapping_add(12), &q[3..], cx);
            }
            let end = q[1] >> 8 & 15;
            let way = match q[6] >> 8 & 3 {
                0 => Way::Out,
                1 => Way::In,
                2 if end == 0 => Way::Setup,
                _ => return self.fault(cx),
            };
            let Some(places) = places_of(&q) else { return self.fault(cx) };
            let Some((port, route)) = self.device(q[1]) else {
                let nobody = Asked { number: 0, at, part: None, block: q[3], end: 0, port: 0, route: 0, frame, valid: 0, answer: None, len: 0, bytes: vec![] };
                self.finish(at, &mut q, Status::Nobody, &nobody, cx);
                return;
            };
            if self.s.asked.len() >= ASKED {
                return;
            }
            let len: u32 = places.iter().map(|p| p.1).sum();
            let pieces = if frame.is_some() && way == Way::In && (1..=BACK as u32).contains(&len) {
                vec![Piece::Back { len }]
            } else {
                places.into_iter().map(|(at, len)| Piece::Memory { at, len }).collect()
            };
            let number = self.number();
            let asked = Asked { number, at, part: None, block: q[3], end: end_of(&q), port, route, frame, valid: VALID, answer: None, len: 0, bytes: vec![] };
            return self.send(asked, way, pieces, cx);
        }
    }
    /// A block of a queue is over. True if the queue goes on.
    fn finish(&mut self, at: u32, q: &mut Queue, status: Status, a: &Asked, cx: &mut Cx) -> bool {
        self.s.quiet = 0;
        let had = q[6];
        let most = had >> 16 & 0x7fff;
        let is_in = had >> 8 & 3 == 1;
        q[6] &= !token::ACTIVE;
        let mut tells = 0;
        match status {
            Status::Good | Status::Nothing => {
                let mut len = if is_in { a.len.min(most) } else { most };
                if !a.bytes.is_empty() {
                    len = len.min(a.bytes.len() as u32);
                    if !self.put(&places_of(q).unwrap_or_default(), &a.bytes[..len as usize], cx) {
                        return false;
                    }
                }
                let to = (had >> 12 & 7) * 4096 + (q[7] & 0xfff) + len;
                q[7] = q[7] & !0xfff | to & 0xfff;
                q[6] = q[6] & !(token::LEFT | token::PAGE) ^ token::TOGGLE | (most - len) << 16 | (to >> 12 & 7) << 12;
                if had & token::TELLS != 0 || is_in && len < most {
                    tells |= sts::DONE;
                }
            }
            _ => {
                q[6] |= token::HALTED;
                match status {
                    Status::Stall => {}
                    Status::Babble => q[6] |= token::BABBLE,
                    _ => q[6] = q[6] & !token::ERRORS | token::FAILED,
                }
                tells |= sts::ERROR;
                if had & token::TELLS != 0 {
                    tells |= sts::DONE;
                }
            }
        }
        // First where it came, and then that it is over: nobody sees one that is over with an old count.
        for at in [at.wrapping_add(24), q[3].wrapping_add(8)] {
            self.set_words(at.wrapping_add(4), &[q[7]], cx);
            self.set_words(at, &[q[6]], cx);
        }
        if tells != 0 {
            self.tell_later(tells, cx);
        }
        q[6] & token::HALTED == 0
    }
    fn put(&mut self, places: &[(u64, u32)], mut bytes: &[u8], cx: &mut Cx) -> bool {
        for (at, len) in places {
            let (now, rest) = bytes.split_at(bytes.len().min(*len as usize));
            if cx.memory().and_then(|m| m.write(*at, now)).is_err() {
                self.unreachable(cx);
                return false;
            }
            bytes = rest;
        }
        true
    }

    /// A block of those that go by the clock: 8 packets, one for each part of the frame.
    fn timed(&mut self, at: u32, frame: u16, cx: &mut Cx) {
        let Some(b) = self.words::<16>(at, cx) else { return };
        let (address, end) = (b[9] & 0x7f, b[9] >> 8 & 15);
        let is_in = b[10] & 1 << 11 != 0;
        let most = (b[10] & 0x7ff) * (b[11] & 3).max(1);
        for part in 0..8u8 {
            let word = at.wrapping_add(4 + 4 * u32::from(part));
            let t = b[1 + usize::from(part)];
            let mine = self.s.asked.iter().position(|a| a.at == at && a.part == Some(part));
            if t & 1 << 31 == 0 {
                if mine.is_some() {
                    self.take_back(|a| a.at == at && a.part == Some(part), cx);
                }
                continue;
            }
            let (from, len, page) = (t & 0xfff, (t >> 16 & 0xfff).min(most), (t >> 12 & 7) as usize);
            if page > 6 || from + len > 4096 && page > 5 {
                return self.fault(cx);
            }
            let first = len.min(4096 - from);
            let places: Vec<(u64, u32)> = [(b[9 + page] & !0xfff | from, first), (b.get(10 + page).map_or(0, |p| p & !0xfff), len - first)].into_iter().filter(|p| p.1 != 0).map(|(at, len)| (at.into(), len)).collect();
            let mut over = |s: &mut Self, status: Status, bytes: &[u8]| {
                s.s.quiet = 0;
                let mut now = t & !(0xf << 28);
                match status {
                    Status::Good | Status::Nothing if is_in => {
                        let len = bytes.len().min(len as usize);
                        if !s.put(&places, &bytes[..len], cx) {
                            return;
                        }
                        now = now & !(0xfff << 16) | (len as u32) << 16;
                    }
                    Status::Good | Status::Nothing => {}
                    Status::Babble => now |= 1 << 29,
                    _ if is_in => now |= 1 << 28,
                    _ => {}
                }
                s.set_words(word, &[now], cx);
                if t & 1 << 15 != 0 {
                    s.tell_later(sts::DONE, cx);
                }
            };
            if let Some(n) = mine {
                self.s.asked[n].valid = VALID;
                if let Some(status) = self.s.asked[n].answer {
                    let a = self.s.asked.remove(n);
                    over(self, status, &a.bytes);
                }
                continue;
            }
            let Some((port, route)) = self.device(address) else {
                over(self, Status::Nobody, &[]);
                continue;
            };
            if self.s.asked.len() >= ASKED {
                return;
            }
            let (way, pieces) = if is_in {
                (Way::In, if len == 0 { vec![] } else { vec![Piece::Back { len }] })
            } else {
                (Way::Out, places.iter().map(|(at, len)| Piece::Memory { at: *at, len: *len }).collect())
            };
            let number = self.number();
            let asked = Asked { number, at, part: Some(part), block: at, end: address | end << 8 | u32::from(is_in) << 12, port, route, frame: Some(frame), valid: VALID, answer: None, len: 0, bytes: vec![] };
            self.send(asked, way, pieces, cx);
        }
    }
}
const _: () = assert!(PIECES >= 5);
