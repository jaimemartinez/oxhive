// Spec: docs/engine-specs/usb-xhci.md
// Public: eXtensible Host Controller Interface for Universal Serial Bus, revision 1.0, Intel, May 2010, 4.9 to 4.11
//! What goes between the rings of the guest and the ends of its devices. Each ring has one transfer under way.
use super::*;
use crate::wire::{PIECES, Packet, Piece, Request, Status, Way};

/// So many blocks may a transfer have.
pub(super) const BLOCKS: usize = PIECES + 8;
/// So many links may follow one another.
const LINKS: u32 = 32;
/// So many packets may be on their way back: one for each ring that a guest can have open.
pub(super) const LEAVING: usize = 64 * 31 * 257;
/// So many transfers that need no device are done in a row. Then the rest of the machine has its turn.
const TURNS: u32 = 256;

impl Block {
    pub(super) fn kind(&self) -> u32 {
        self.control >> 10 & 63
    }
    fn len(&self) -> u32 {
        self.status & 0x1_ffff
    }
    fn teller(&self) -> usize {
        (self.status >> 22) as usize
    }
    /// The guest wants to know when it is done.
    fn tells(&self) -> bool {
        self.control & 1 << 5 != 0
    }
    fn tells_short(&self) -> bool {
        self.control & 1 << 2 != 0
    }
    fn is_chained(&self) -> bool {
        self.control & 1 << 4 != 0
    }
    /// Its bytes are in the block itself.
    fn is_immediate(&self) -> bool {
        self.control & 1 << 6 != 0
    }
}
/// The kinds of blocks of a ring of transfers.
mod block {
    pub const NORMAL: u32 = 1;
    pub const SETUP: u32 = 2;
    pub const DATA: u32 = 3;
    pub const STATUS: u32 = 4;
    pub const TIMED: u32 = 5;
    pub const LINK: u32 = 6;
    pub const EVENT: u32 = 7;
    pub const NOTHING: u32 = 8;
}

impl EndOf {
    pub(super) fn is_control(&self) -> bool {
        self.kind == 4
    }
    fn is_timed(&self) -> bool {
        self.kind & 3 == 1
    }
    fn is_periodic(&self) -> bool {
        self.kind & 1 != 0
    }
    fn is_in(&self) -> bool {
        self.kind > 4
    }
}

/// What a transfer is for a device.
struct Told {
    pieces: Vec<Piece>,
    way: Way,
    setup: Option<[u8; 8]>,
}

impl<const NEC: bool> Xhci<NEC> {
    pub(super) fn end(&self, slot: usize, id: u8) -> Option<&EndOf> {
        self.s.slots.get(slot)?.ends.iter().find(|e| e.id == id)
    }
    pub(super) fn end_at(&mut self, slot: usize, id: u8) -> Option<&mut EndOf> {
        self.end(slot, id)?;
        self.s.slots.at(slot)?.ends.iter_mut().find(|e| e.id == id)
    }
    fn ring_of(&mut self, slot: usize, id: u8, stream: u16) -> Option<&mut Ring> {
        self.end_at(slot, id)?.rings.iter_mut().find(|r| r.stream == stream)
    }
    fn way_to(&self, slot: usize) -> (u8, u32) {
        self.s.slots.get(slot).map_or((0, 0), |s| (s.port, s.route))
    }
    /// Which ring has that packet.
    pub(super) fn whose(&self, number: u32) -> Option<(usize, u8, u16)> {
        let slot = (number >> 26) as usize;
        let is = |r: &Ring| r.now.as_ref().is_some_and(|t| t.sent && t.number == number);
        self.s.slots.get(slot)?.ends.iter().find_map(|e| Some((slot, e.id, e.rings.iter().find(|r| is(r))?.stream)))
    }
    pub(super) fn transfer(&mut self, number: u32) -> Option<&mut Transfer> {
        let (slot, id, stream) = self.whose(number)?;
        self.ring_of(slot, id, stream)?.now.as_mut()
    }
    /// All the packets that devices have.
    pub(super) fn under_way(&self) -> Vec<(u32, (u8, u32))> {
        let mut all: Vec<_> = self.s.slots.iter().flat_map(|s| s.ends.iter().flat_map(|e| &e.rings).filter_map(|r| r.now.as_ref()).filter(|t| t.sent).map(|t| (t.number, (s.port, s.route)))).collect();
        all.retain(|p| !self.s.leaving.contains(p));
        all
    }

    /// The state of an end, and where it goes on, in the memory of the guest: another engine begins from there.
    pub(super) fn show_end(&mut self, slot: usize, id: u8, cx: &mut Cx) {
        let Some(e) = self.end(slot, id) else { return };
        let (at, state, first) = (e.context, e.state, e.rings.first().filter(|_| e.streams == 0).map(|r| r.at | u64::from(r.cycle)));
        let Some([old]) = self.words::<1>(at, cx) else { return };
        self.set_words(at, &[old & !7 | u32::from(state)], cx);
        if let Some(to) = first {
            self.set_words(at.wrapping_add(8), &[to as u32, (to >> 32) as u32], cx);
        }
    }

    /// The ring of a stream, opened if it is the first time. `Err` says why there is none.
    fn open(&mut self, slot: usize, id: u8, stream: u16, cx: &mut Cx) -> Result<(), u8> {
        let Some(e) = self.end(slot, id) else { return Err(code::END_OFF) };
        if e.rings.iter().any(|r| r.stream == stream) {
            return Ok(());
        }
        if stream == 0 || u32::from(stream) >= e.streams {
            return Err(code::STREAM);
        }
        let at = e.table.wrapping_add(u64::from(stream) * 16);
        let Some([a, b]) = self.words::<2>(at, cx) else { return Err(code::BLOCK) };
        // Only one table: this entry has to be a ring.
        if a >> 1 & 7 != 1 {
            return Err(code::STREAM);
        }
        if let Some(e) = self.end_at(slot, id) {
            e.rings.push(Ring { stream, at: u64::from(a & !15) | u64::from(b) << 32, cycle: a & 1 != 0, now: None });
        }
        Ok(())
    }

    /// The next transfer of a ring, if all of it is there. `Err` if it can never be done: what there is of it, and why.
    fn gather(&mut self, slot: usize, id: u8, stream: u16, cx: &mut Cx) -> Result<Option<Transfer>, (Block, u8)> {
        let Some(e) = self.end(slot, id) else { return Ok(None) };
        let control = e.is_control();
        let Some(r) = e.rings.iter().find(|r| r.stream == stream) else { return Ok(None) };
        let (mut at, mut cycle) = (r.at, r.cycle);
        let (mut blocks, mut links, mut first) = (Vec::<Block>::new(), 0, cycle);
        let mut ended = false;
        loop {
            let Some(b) = self.block(at, cx) else { return Ok(None) };
            if (b.control & 1 != 0) != cycle {
                return Ok(None);
            }
            if b.kind() == block::LINK {
                links += 1;
                if links > LINKS {
                    return Err((b, code::BLOCK));
                }
                at = b.value & !15;
                cycle ^= b.control & 2 != 0;
                continue;
            }
            links = 0;
            if blocks.is_empty() {
                first = cycle;
            }
            if blocks.len() >= BLOCKS || b.teller() >= self.setup.tellers.into() || control && (b.kind() == block::SETUP) != blocks.is_empty() {
                return Err((blocks.into_iter().next().unwrap_or(b), code::BLOCK));
            }
            at = at.wrapping_add(16);
            ended |= !control || b.kind() == block::STATUS;
            let last = ended && !b.is_chained();
            blocks.push(b);
            if last {
                return Ok(Some(Transfer { number: 0, sent: false, waits: false, when: None, blocks, cycle: first, next: (at, cycle) }));
            }
        }
    }
    pub(super) fn block(&mut self, at: u64, cx: &mut Cx) -> Option<Block> {
        let [a, b, status, control] = self.words::<4>(at, cx)?;
        Some(Block { at, value: u64::from(a) | u64::from(b) << 32, status, control })
    }

    /// What there is in the blocks for a device. `None` if it is nothing: only the guest is told.
    fn told(&mut self, kind: u8, blocks: &[Block]) -> Result<Option<Told>, u8> {
        let control = kind == 4;
        let mut way = if kind > 4 { Way::In } else { Way::Out };
        let mut setup = None;
        if control {
            let b = &blocks[0];
            if !b.is_immediate() || b.len() != 8 {
                return Err(code::BLOCK);
            }
            let bytes = b.value.to_le_bytes();
            if Request::read(bytes).is_in() {
                way = Way::In;
            }
            setup = Some(bytes);
        } else if blocks.iter().all(|b| matches!(b.kind(), block::NOTHING | block::EVENT)) {
            return Ok(None);
        }
        let mut pieces: Vec<Piece> = vec![];
        for b in blocks {
            match b.kind() {
                block::DATA if control => {
                    if (b.control >> 16 & 1 != 0) != (way == Way::In) {
                        self.s.status |= sts::FAILED;
                        return Err(code::BLOCK);
                    }
                }
                block::NORMAL => {}
                block::TIMED if kind & 3 == 1 => {}
                block::SETUP | block::STATUS if control => continue,
                block::EVENT | block::NOTHING => continue,
                _ => return Err(code::BLOCK),
            }
            if b.len() == 0 {
                continue;
            }
            if b.is_immediate() {
                if way == Way::In || b.len() > 8 {
                    return Err(code::BLOCK);
                }
                pieces.push(Piece::Bytes { bytes: b.value.to_le_bytes(), len: b.len() as u8 });
                continue;
            }
            // Pages one after another are one piece.
            if let Some(Piece::Memory { at, len }) = pieces.last_mut()
                && at.checked_add((*len).into()) == Some(b.value)
                && let Some(more) = len.checked_add(b.len())
            {
                *len = more;
                continue;
            }
            pieces.push(Piece::Memory { at: b.value, len: b.len() });
        }
        if pieces.len() > PIECES { Err(code::BLOCK) } else { Ok(Some(Told { pieces, way, setup })) }
    }

    /// From when on a transfer can go, for the ends that have their time.
    fn moment(&self, e: &EndOf, t: &Transfer, now: u64) -> u64 {
        if !e.is_periodic() {
            return now;
        }
        let every = u64::from(e.interval.max(1));
        let least = e.last.map_or(0, |l| l + every);
        let b = &t.blocks[0];
        if e.is_timed() && b.control >> 31 == 0 {
            // In the frame that it says, which is the next one with that number if it is not one that has just gone.
            let want = u64::from(b.control >> 20 & 0x7ff) * 8;
            let at = now / WRAP * WRAP + want;
            return if at >= now {
                if at - now > WRAP - 0x80 { now } else { at }
            } else if now - at > WRAP / 2 {
                at + WRAP
            } else {
                now
            };
        }
        now.max(least).div_ceil(every) * every
    }

    /// Goes on with a ring, if it can.
    pub(super) fn kick(&mut self, slot: usize, id: u8, stream: u16, cx: &mut Cx) {
        for _ in 0..TURNS {
            if !self.runs() || self.is_busy(slot) || self.end(slot, id).is_none_or(|e| e.state != is::RUNNING) {
                return;
            }
            if let Err(why) = self.open(slot, id, stream, cx) {
                if why == code::STREAM {
                    // There is no block of whom to say it.
                    self.fail(slot, id, stream, None, why, cx);
                }
                return;
            }
            let Some(kind) = self.end(slot, id).map(|e| e.kind) else { return };
            if self.ring_of(slot, id, stream).is_some_and(|r| r.now.is_none()) {
                match self.gather(slot, id, stream, cx) {
                    Ok(None) => return,
                    Ok(Some(t)) => {
                        if let Some(r) = self.ring_of(slot, id, stream) {
                            r.now = Some(t);
                        }
                    }
                    Err((b, why)) => return self.fail(slot, id, stream, Some(b), why, cx),
                }
            }
            let frame = self.frame(cx);
            let Some(e) = self.end(slot, id) else { return };
            let Some(t) = e.rings.iter().find(|r| r.stream == stream).and_then(|r| r.now.as_ref()) else { return };
            if t.sent || t.waits {
                return;
            }
            let when = t.when.unwrap_or_else(|| self.moment(e, t, frame));
            let blocks = t.blocks.clone();
            if let Some(t) = self.ring_of(slot, id, stream).and_then(|r| r.now.as_mut()) {
                t.when = Some(when);
            }
            if when > frame {
                return self.later(when, cx);
            }
            match self.told(kind, &blocks) {
                Err(why) => return self.fail(slot, id, stream, blocks.into_iter().next(), why, cx),
                Ok(None) => self.finish((slot, id, stream), Status::Good, 0, cx),
                Ok(Some(told)) => {
                    let (number, to) = (self.number(slot), self.way_to(slot));
                    if let Some(t) = self.ring_of(slot, id, stream).and_then(|r| r.now.as_mut()) {
                        (t.number, t.sent) = (number, true);
                    }
                    for p in told.pieces {
                        self.say(to, Order::Piece(p), cx);
                    }
                    if let Some(s) = told.setup {
                        self.say(to, Order::Setup(s), cx);
                    }
                    return self.say(to, Order::Packet(Packet { way: told.way, end: id / 2, stream, whole: told.setup.is_some(), timed: kind & 3 == 1, number }), cx);
                }
            }
        }
        // The guest gives it more and more to say: it goes on in a moment.
        let next = self.frame(cx) + 1;
        self.later(next, cx);
    }
    pub(super) fn later(&mut self, frame: u64, cx: &mut Cx) {
        let Some(at) = self.s.started.map(|s| s.after(frame.saturating_mul(MICROFRAME))) else { return };
        self.s.due = Some(self.s.due.map_or(at, |d| d.min(at)));
        cx.wake(DUE, self.s.due);
    }
    /// All the rings of an end.
    fn kick_all(&mut self, slot: usize, id: u8, cx: &mut Cx) {
        let Some(e) = self.end(slot, id) else { return };
        for stream in e.rings.iter().map(|r| r.stream).collect::<Vec<_>>() {
            self.kick(slot, id, stream, cx);
        }
    }
    pub(super) fn wake_slot(&mut self, slot: usize, cx: &mut Cx) {
        let ids: Vec<u8> = self.s.slots.get(slot).into_iter().flat_map(|s| &s.ends).map(|e| e.id).collect();
        for id in ids {
            self.kick_all(slot, id, cx);
        }
    }
    pub(super) fn wake_all(&mut self, cx: &mut Cx) {
        for slot in 0..self.s.slots.len() {
            self.wake_slot(slot, cx);
        }
    }
    /// A command is at work on it: nothing new begins until that is over.
    pub(super) fn is_busy(&self, slot: usize) -> bool {
        self.s.doing.as_ref().is_some_and(|c| (c.block.control >> 24) as usize == slot + 1)
    }
    /// An end whose transfer waited has something.
    pub(super) fn has_something(&mut self, slot: usize, id: u8, stream: u16, cx: &mut Cx) {
        let Some(e) = self.end_at(slot, id) else { return };
        let mut waited = vec![];
        for r in e.rings.iter_mut().filter(|r| stream == 0 || r.stream == stream) {
            if let Some(t) = r.now.as_mut().filter(|t| t.waits) {
                t.waits = false;
                waited.push(r.stream);
            }
        }
        for stream in waited {
            self.kick(slot, id, stream, cx);
        }
    }

    /// A device answered.
    pub(super) fn done(&mut self, number: u32, status: Status, len: u32, cx: &mut Cx) {
        if self.s.doing.as_ref().is_some_and(|c| c.number == Some(number)) {
            return self.addressed(status, cx);
        }
        // One that was taken back may have ended before its device knew it: it counts.
        let left = self.s.leaving.iter().position(|l| l.0 == number).map(|n| self.s.leaving.swap_remove(n));
        if let Some(who) = self.whose(number) {
            if status == Status::Nothing {
                if let Some(t) = self.transfer(number) {
                    (t.sent, t.waits) = (false, true);
                }
            } else {
                self.finish(who, status, len, cx);
                if left.is_none() {
                    self.kick(who.0, who.1, who.2, cx);
                }
            }
        }
        if left.is_some() {
            self.settle(cx);
        }
    }

    /// A transfer is over: the guest is told as it asked, and its ring goes on after it.
    pub(super) fn finish(&mut self, (slot, id, stream): (usize, u8, u16), status: Status, len: u32, cx: &mut Cx) {
        let frame = self.frame(cx);
        let Some(e) = self.end_at(slot, id) else { return };
        let (timed, going_in) = (e.is_timed(), e.is_in());
        e.last = Some(frame);
        let Some(r) = e.rings.iter_mut().find(|r| r.stream == stream) else { return };
        let Some(t) = r.now.take() else { return };
        let how = match status {
            Status::Good => code::GOOD,
            Status::Stall => code::STALL,
            Status::Babble => code::BABBLE,
            _ => code::TRANSACTION,
        };
        if how != code::GOOD {
            // Where it was. Those that go by the clock go on with the next one.
            let mut sum = 0u64;
            let is_data = |b: &&Block| matches!(b.kind(), block::NORMAL | block::DATA | block::TIMED);
            let place = t.blocks.iter().filter(is_data).find(|b| {
                sum += u64::from(b.len());
                sum > u64::from(len)
            });
            let b = place.or(t.blocks.last()).cloned();
            if !timed {
                (r.at, r.cycle) = (t.blocks[0].at, t.cycle);
                return self.fail(slot, id, stream, b, how, cx);
            }
            (r.at, r.cycle) = t.next;
            self.show_end(slot, id, cx);
            if let Some(b) = b {
                self.tell((slot, id), &b, b.at, u32::from(how) << 24 | b.len(), false, cx);
            }
            return self.dry(slot, id, stream, going_in, cx);
        }
        (r.at, r.cycle) = t.next;
        // Before the guest is told, so that it finds it right.
        self.show_end(slot, id, cx);
        let (mut left, mut sum, mut short, mut told) = (len, 0u32, false, false);
        for b in &t.blocks {
            match b.kind() {
                block::NORMAL | block::DATA | block::TIMED => {
                    let got = left.min(b.len());
                    left -= got;
                    sum = sum.wrapping_add(got);
                    short |= got < b.len();
                    let how = if short { code::SHORT } else { code::GOOD };
                    if b.tells() && !(short && told) || short && !told && b.tells_short() {
                        told = short;
                        self.tell((slot, id), b, b.at, u32::from(how) << 24 | (b.len() - got), false, cx);
                    }
                }
                block::EVENT => {
                    if b.tells() {
                        let how = if short { code::SHORT } else { code::GOOD };
                        self.tell((slot, id), b, b.value, u32::from(how) << 24 | sum & 0xff_ffff, true, cx);
                    }
                    sum = 0;
                }
                _ => {
                    if b.tells() {
                        self.tell((slot, id), b, b.at, u32::from(code::GOOD) << 24, false, cx);
                    }
                }
            }
        }
        if timed {
            self.dry(slot, id, stream, going_in, cx);
        }
    }
    /// One that goes by the clock has no more: the guest came late.
    fn dry(&mut self, slot: usize, id: u8, stream: u16, going_in: bool, cx: &mut Cx) {
        if self.end(slot, id).is_none_or(|e| e.state != is::RUNNING) || !matches!(self.gather(slot, id, stream, cx), Ok(None)) {
            return;
        }
        let how = if going_in { code::OVERRUN } else { code::UNDERRUN };
        let nothing = Block { at: 0, value: 0, status: 0, control: 0 };
        self.tell((slot, id), &nothing, 0, u32::from(how) << 24, false, cx);
    }
    pub(super) fn tell(&mut self, (slot, id): (usize, u8), of: &Block, value: u64, status: u32, data: bool, cx: &mut Cx) {
        let control = (slot as u32 + 1) << 24 | u32::from(id) << 16 | event::TRANSFER << 10 | u32::from(data) << 2;
        self.event(of.teller(), [value as u32, (value >> 32) as u32, status, control], cx);
    }
    /// The end is halted, and the guest is told of which block.
    fn fail(&mut self, slot: usize, id: u8, stream: u16, of: Option<Block>, why: u8, cx: &mut Cx) {
        let Some(e) = self.end_at(slot, id) else { return };
        e.state = is::HALTED;
        if let Some(r) = e.rings.iter_mut().find(|r| r.stream == stream) {
            r.now = None;
        }
        self.show_end(slot, id, cx);
        let b = of.unwrap_or(Block { at: 0, value: 0, status: 0, control: 0 });
        // One of a wrong teller is told by the first one.
        let b = if b.teller() < self.setup.tellers.into() { b } else { Block { status: b.len(), ..b } };
        self.tell((slot, id), &b, b.at, u32::from(why) << 24 | b.len(), false, cx);
    }

    /// Takes back what the devices have of these ends of a slot, a bit for each.
    pub(super) fn take_back(&mut self, slot: usize, ends: u32, cx: &mut Cx) {
        let to = self.way_to(slot);
        let numbers: Vec<u32> = self
            .s
            .slots
            .get(slot)
            .into_iter()
            .flat_map(|s| &s.ends)
            .filter(|e| ends >> e.id & 1 != 0)
            .flat_map(|e| &e.rings)
            .filter_map(|r| r.now.as_ref().filter(|t| t.sent).map(|t| t.number))
            .collect();
        for number in numbers {
            if !self.s.leaving.iter().any(|l| l.0 == number) && self.s.leaving.len() < LEAVING {
                self.s.leaving.push((number, to));
                self.say(to, Order::Cancel(number), cx);
            }
        }
    }
    /// From all of them. When it runs again they begin again.
    pub(super) fn take_all_back(&mut self, cx: &mut Cx) {
        for slot in 0..self.s.slots.len() {
            if self.s.slots.get(slot).is_some_and(|s| s.on) {
                self.take_back(slot, u32::MAX, cx);
                for e in self.s.slots.at(slot).into_iter().flat_map(|s| &mut s.ends) {
                    e.last = None;
                    for t in e.rings.iter_mut().filter_map(|r| r.now.as_mut()) {
                        (t.when, t.waits) = (None, false);
                    }
                }
            }
        }
    }

    /// Nobody is at the end of a way any more, nor behind it: what they had is over, and they write nowhere.
    pub(super) fn lost(&mut self, port: u8, route: u32, cx: &mut Cx) {
        let deep = (0..5).find(|n| route >> (4 * n) == 0).unwrap_or(5);
        let behind = |way: (u8, u32)| way.0 == port && way.1 & ((1 << (4 * deep)) - 1) == route;
        self.s.leaving.retain(|l| !behind(l.1));
        for slot in 0..self.s.slots.len() {
            let Some(s) = self.s.slots.get(slot).filter(|s| s.on && s.port != 0 && behind((s.port, s.route))) else { continue };
            let all: Vec<(u8, u16)> = s.ends.iter().flat_map(|e| e.rings.iter().filter(|r| r.now.is_some()).map(|r| (e.id, r.stream))).collect();
            for (id, stream) in all {
                if self.runs() {
                    self.finish((slot, id, stream), Status::Nobody, 0, cx);
                } else if let Some(r) = self.ring_of(slot, id, stream) {
                    r.now = None;
                }
            }
        }
        // What waited for the answer of one of them has it.
        let asked = self.s.doing.as_ref().filter(|c| c.number.is_some()).map(|c| (c.block.control >> 24) as usize);
        if let Some(slot) = asked
            && behind(self.way_to(slot.wrapping_sub(1)))
        {
            self.addressed(Status::Nobody, cx);
        }
        self.settle(cx);
    }
}
