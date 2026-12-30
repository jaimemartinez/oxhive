// Spec: docs/engine-specs/usb-xhci.md
// Public: eXtensible Host Controller Interface for Universal Serial Bus, revision 1.0, Intel, May 2010, 4.6 and 6.4.3
//! The ring of commands. One after another: the next one waits until this one has its answer, and this one until the devices have let go of what is taken from them.
use super::*;
use crate::wire::{Packet, Request, Status, Way};

/// So many commands in a row. Then the rest of the machine has its turn.
const TURNS: u32 = 256;
/// The states of a slot, in its context.
const DEFAULT: u32 = 1 << 27;
const ADDRESSED: u32 = 2 << 27;
const CONFIGURED: u32 = 3 << 27;

/// The kinds of commands.
mod does {
    pub const LINK: u32 = 6;
    pub const ENABLE_SLOT: u32 = 9;
    pub const DISABLE_SLOT: u32 = 10;
    pub const ADDRESS: u32 = 11;
    pub const CONFIGURE: u32 = 12;
    pub const EVALUATE: u32 = 13;
    pub const RESET_END: u32 = 14;
    pub const STOP_END: u32 = 15;
    pub const SET_DEQUEUE: u32 = 16;
    pub const RESET_DEVICE: u32 = 17;
    pub const BANDWIDTH: u32 = 21;
    pub const NOTHING: u32 = 23;
    pub const NEC_FIRMWARE: u32 = 49;
}

/// How far a command came.
enum Went {
    /// This is its answer.
    Done(u8),
    /// It is done from the beginning when no device has anything that was taken back.
    Leaves,
    /// It ends as this packet does.
    Asks(u32),
}
use Went::{Asks, Done, Leaves};

impl<const NEC: bool> Xhci<NEC> {
    /// The guest gets the answer of a command.
    pub(super) fn answer_command(&mut self, b: &Block, how: u8, slot: u32, cx: &mut Cx) {
        self.event(0, [b.at as u32, (b.at >> 32) as u32, u32::from(how) << 24, slot << 24 | event::COMMAND << 10], cx);
    }

    /// Goes on with the ring of commands.
    pub(super) fn commands(&mut self, cx: &mut Cx) {
        for _ in 0..TURNS {
            if !self.runs() || !self.s.commanding || self.s.doing.is_some() {
                return;
            }
            let Some(b) = self.block(self.s.ring_at, cx) else {
                self.s.commanding = false;
                return;
            };
            if (b.control & 1 != 0) != self.s.ring_cycle {
                return;
            }
            if b.kind() == does::LINK {
                self.s.ring_at = b.value & !15;
                self.s.ring_cycle ^= b.control & 2 != 0;
                continue;
            }
            self.s.ring_at = self.s.ring_at.wrapping_add(16);
            self.command(b, cx);
        }
        let next = self.frame(cx) + 1;
        self.later(next, cx);
    }
    /// The one that waited for the devices is done now.
    pub(super) fn go_on(&mut self, cx: &mut Cx) {
        if let Some(c) = self.s.doing.take() {
            self.command(c.block, cx);
            self.commands(cx);
        }
    }

    fn command(&mut self, b: Block, cx: &mut Cx) {
        let mut slot = b.control >> 24;
        let free = self.s.slots.iter().position(|s| !s.on);
        let went = match b.kind() {
            does::ENABLE_SLOT => match free {
                None => {
                    slot = 0;
                    Done(code::NO_SLOTS)
                }
                Some(n) => {
                    if let Some(s) = self.s.slots.at(n) {
                        *s = SlotOf { on: true, addressed: false, port: 0, route: 0, context: 0, ends: vec![] };
                    }
                    slot = n as u32 + 1;
                    Done(code::GOOD)
                }
            },
            does::NOTHING => {
                slot = 0;
                Done(code::GOOD)
            }
            does::BANDWIDTH => {
                slot = 0;
                let mut bytes = [0u8; 32];
                bytes[1..=usize::from(self.setup.ports())].fill(80);
                let mut words = [0; 8];
                for (w, b) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *w = u32::from_le_bytes(*b);
                }
                let count = (usize::from(self.setup.ports()) / 8 + 1) * 2;
                Done(if self.set_words(b.value & !15, &words[..count], cx) { code::GOOD } else { code::BLOCK })
            }
            does::NEC_FIRMWARE if self.setup.nec => {
                return self.event(0, [b.at as u32, (b.at >> 32) as u32, u32::from(code::GOOD) << 24 | 0x3034, event::NEC << 10], cx);
            }
            does::DISABLE_SLOT..=does::RESET_DEVICE => match self.s.slots.get((slot as usize).wrapping_sub(1)) {
                None => Done(code::BLOCK),
                Some(s) if !s.on => Done(code::SLOT_OFF),
                Some(_) => self.of_slot(&b, slot as usize - 1, cx),
            },
            _ => Done(code::BLOCK),
        };
        match went {
            Done(how) => self.over(&b, how, slot, cx),
            Leaves => self.s.doing = Some(Command { block: b, number: None }),
            Asks(number) => self.s.doing = Some(Command { block: b, number: Some(number) }),
        }
    }
    /// A command is over, and what its slot has to do goes on.
    fn over(&mut self, b: &Block, how: u8, slot: u32, cx: &mut Cx) {
        self.answer_command(b, how, slot, cx);
        if slot != 0 {
            self.wake_slot(slot as usize - 1, cx);
        }
    }

    fn of_slot(&mut self, b: &Block, slot: usize, cx: &mut Cx) -> Went {
        let id = (b.control >> 16 & 31) as u8;
        match b.kind() {
            does::DISABLE_SLOT => self.disable(slot, cx),
            does::ADDRESS => self.address(b, slot, cx),
            does::CONFIGURE => self.configure(b, slot, cx),
            does::EVALUATE => self.evaluate(b, slot, cx),
            does::RESET_DEVICE => self.reset_device(slot, cx),
            _ if id == 0 => Done(code::BLOCK),
            _ if self.end(slot, id).is_none() => Done(code::END_OFF),
            does::STOP_END => self.stop(slot, id, cx),
            does::RESET_END => self.reset_end(slot, id, cx),
            does::SET_DEQUEUE => self.set_dequeue(b, slot, id, cx),
            _ => Done(code::BLOCK),
        }
    }

    /// Takes back what the devices have of these ends. True if there is nothing left with them.
    fn free(&mut self, slot: usize, ends: u32, cx: &mut Cx) -> bool {
        self.take_back(slot, ends, cx);
        self.s.leaving.is_empty()
    }
    /// Changes the state of a slot where the guest sees it.
    fn show_slot(&mut self, slot: usize, state: u32, cx: &mut Cx) -> bool {
        let Some(at) = self.s.slots.get(slot).map(|s| s.context.wrapping_add(12)) else { return false };
        self.set_words(at, &[state], cx)
    }

    fn disable(&mut self, slot: usize, cx: &mut Cx) -> Went {
        if !self.free(slot, u32::MAX, cx) {
            return Leaves;
        }
        if let Some(s) = self.s.slots.at(slot) {
            *s = SlotOf { on: false, addressed: false, port: 0, route: 0, context: 0, ends: vec![] };
        }
        Done(code::GOOD)
    }

    fn address(&mut self, b: &Block, slot: usize, cx: &mut Cx) -> Went {
        if !self.free(slot, u32::MAX, cx) {
            return Leaves;
        }
        // All is copied once, and looked at after that.
        let from = b.value & !15;
        let place = self.s.contexts.wrapping_add(8 * (slot as u64 + 1));
        let Some([low, high]) = self.words::<2>(place, cx) else { return Done(code::BLOCK) };
        let Some([drop, add]) = self.words::<2>(from, cx) else { return Done(code::BLOCK) };
        let Some(mut of_slot) = self.words::<8>(from.wrapping_add(0x20), cx) else { return Done(code::BLOCK) };
        let Some(mut of_end) = self.words::<8>(from.wrapping_add(0x40), cx) else { return Done(code::BLOCK) };
        if (drop, add) != (0, 3) {
            return Done(code::BLOCK);
        }
        let out = (u64::from(low) | u64::from(high) << 32) & !0x3f;
        let (route, port) = (of_slot[0] & 0xf_ffff, (of_slot[1] >> 16) as u8);
        if port == 0 || port > self.setup.ports() {
            return Done(code::BLOCK);
        }
        if self.port(port) & port::CONNECTED == 0 {
            return Done(code::TRANSACTION);
        }
        if self.s.slots.iter().enumerate().any(|(n, s)| n != slot && s.on && (s.port, s.route) == (port, route)) {
            return Done(code::BLOCK);
        }
        // The state is said when the device has its address.
        of_slot[3] = 0;
        of_end[0] = of_end[0] & !7 | u32::from(is::RUNNING);
        if !self.set_words(out, &of_slot, cx) || !self.set_words(out.wrapping_add(0x20), &of_end, cx) {
            return Done(code::BLOCK);
        }
        let mut end = self.end_from(1, &of_end, out.wrapping_add(0x20));
        (end.kind, end.streams, end.interval) = (4, 0, 1);
        if end.rings.is_empty() {
            end.rings.push(ring_from(&of_end));
        }
        if let Some(s) = self.s.slots.at(slot) {
            *s = SlotOf { on: true, addressed: false, port, route, context: out, ends: vec![end] };
        }
        let to = (port, route);
        let reset = self.number(slot);
        self.say(to, Order::Reset(self.speed_behind(port, &of_slot), reset), cx);
        if b.control & 1 << 9 != 0 {
            return Asks(reset);
        }
        // Set Address, with the number of the slot.
        let number = self.number(slot);
        self.say(to, Order::Setup(Request { what: 0x0005, value: slot as u16 + 1, index: 0, len: 0 }.bytes()), cx);
        self.say(to, Order::Packet(Packet { way: Way::Out, end: 0, stream: 0, whole: true, timed: false, number }), cx);
        Asks(number)
    }
    /// Behind a hub it is the guest who says how fast a device goes.
    fn speed_behind(&self, port: u8, of_slot: &[u32; 8]) -> Speed {
        if of_slot[0] & 0xf_ffff == 0 {
            return self.speed_of(port);
        }
        match of_slot[0] >> 20 & 15 {
            2 => Speed::Low,
            3 => Speed::High,
            4 => Speed::Super,
            _ => Speed::Full,
        }
    }
    /// The device answered to what a command asked of it.
    pub(super) fn addressed(&mut self, status: Status, cx: &mut Cx) {
        let Some(Command { block, .. }) = self.s.doing.take() else { return };
        let id = block.control >> 24;
        let slot = (id as usize).wrapping_sub(1);
        let mut how = if status == Status::Good { code::GOOD } else { code::TRANSACTION };
        if how == code::GOOD {
            let state = if block.control & 1 << 9 != 0 { DEFAULT } else { ADDRESSED | id };
            if !self.show_slot(slot, state, cx) {
                how = code::BLOCK;
            }
        }
        if let Some(s) = self.s.slots.at(slot) {
            if how == code::GOOD {
                s.addressed = block.control & 1 << 9 == 0;
            } else {
                *s = SlotOf { on: true, addressed: false, port: 0, route: 0, context: 0, ends: vec![] };
            }
        }
        self.over(&block, how, id, cx);
        self.commands(cx);
    }

    fn configure(&mut self, b: &Block, slot: usize, cx: &mut Cx) -> Went {
        let Some((addressed, out)) = self.s.slots.get(slot).map(|s| (s.addressed, s.context)) else { return Done(code::SLOT_OFF) };
        if !addressed {
            return Done(code::STATE);
        }
        if b.control & 1 << 9 != 0 {
            if !self.free(slot, !3, cx) {
                return Leaves;
            }
            self.close(slot, !3, cx);
            return Done(if self.show_slot(slot, ADDRESSED | (slot as u32 + 1), cx) { code::GOOD } else { code::BLOCK });
        }
        let from = b.value & !15;
        let Some([drop, add]) = self.words::<2>(from, cx) else { return Done(code::BLOCK) };
        if drop & 3 != 0 || add & 3 != 1 {
            return Done(code::BLOCK);
        }
        if !self.free(slot, drop | add & !1, cx) {
            return Leaves;
        }
        let Some([entries]) = self.words::<1>(from.wrapping_add(0x20), cx) else { return Done(code::BLOCK) };
        // All of them are read and found good before anything changes.
        let mut new = vec![];
        for id in (2..32u8).filter(|id| add >> id & 1 != 0) {
            let Some(mut words) = self.words::<8>(from.wrapping_add(0x20 * (u64::from(id) + 1)), cx) else { return Done(code::BLOCK) };
            words[0] = words[0] & !7 | u32::from(is::RUNNING);
            let kind = words[1] >> 3 & 7;
            // Whether it goes in or out is in its number too.
            let right = kind != 0 && (kind >= 4) == (id & 1 != 0);
            if !right || kind & 3 == 2 && words[0] >> 10 & 31 > 7 {
                return Done(code::BLOCK);
            }
            new.push((words, self.end_from(id, &words, out.wrapping_add(0x20 * u64::from(id)))));
        }
        self.close(slot, drop | add & !1, cx);
        for (words, end) in new {
            if !self.set_words(end.context, &words, cx) {
                return Done(code::BLOCK);
            }
            if let Some(s) = self.s.slots.at(slot) {
                s.ends.push(end);
            }
        }
        let Some([old]) = self.words::<1>(out, cx) else { return Done(code::BLOCK) };
        let good = self.set_words(out, &[old & !(31 << 27) | entries & 31 << 27], cx) && self.show_slot(slot, CONFIGURED | (slot as u32 + 1), cx);
        Done(if good { code::GOOD } else { code::BLOCK })
    }
    /// Those ends are no more.
    fn close(&mut self, slot: usize, ends: u32, cx: &mut Cx) {
        let Some(s) = self.s.slots.at(slot) else { return };
        let mut gone = vec![];
        s.ends.retain(|e| {
            let goes = ends >> e.id & 1 != 0;
            if goes {
                gone.push(e.context);
            }
            !goes
        });
        for at in gone {
            if let Some([old]) = self.words::<1>(at, cx) {
                self.set_words(at, &[old & !7 | u32::from(is::OFF)], cx);
            }
        }
    }
    /// What the guest says of an end.
    fn end_from(&self, id: u8, words: &[u32; 8], context: u64) -> EndOf {
        let kind = (words[1] >> 3 & 7) as u8;
        let primary = words[0] >> 10 & 31;
        // Only those that go when they can have streams.
        let streams = if self.setup.streams && kind & 3 == 2 && primary != 0 { 2 << primary.min(7) } else { 0 };
        let r = ring_from(words);
        EndOf {
            id,
            kind,
            state: is::RUNNING,
            packet: (words[1] >> 16) as u16,
            interval: 1 << (words[0] >> 16 & 0xff).min(15),
            streams,
            table: r.at,
            context,
            last: None,
            rings: if streams == 0 { vec![r] } else { vec![] },
        }
    }

    fn evaluate(&mut self, b: &Block, slot: usize, cx: &mut Cx) -> Went {
        let Some((out, there)) = self.s.slots.get(slot).map(|s| (s.context, !s.ends.is_empty())) else { return Done(code::SLOT_OFF) };
        if !there {
            return Done(code::STATE);
        }
        let from = b.value & !15;
        let Some([drop, add]) = self.words::<2>(from, cx) else { return Done(code::BLOCK) };
        if drop != 0 || add & !3 != 0 {
            return Done(code::BLOCK);
        }
        let mut good = true;
        if add & 1 != 0 {
            let (Some(new), Some(mut now)) = (self.words::<4>(from.wrapping_add(0x20), cx), self.words::<4>(out, cx)) else { return Done(code::BLOCK) };
            now[1] = now[1] & !0xffff | new[1] & 0xffff;
            now[2] = now[2] & !(0x3ff << 22) | new[2] & 0x3ff << 22;
            good &= self.set_words(out, &now, cx);
        }
        if add & 2 != 0 {
            let (Some(new), Some(now)) = (self.words::<2>(from.wrapping_add(0x40), cx), self.words::<2>(out.wrapping_add(0x20), cx)) else { return Done(code::BLOCK) };
            good &= self.set_words(out.wrapping_add(0x24), &[now[1] & 0xffff | new[1] & !0xffff], cx);
            if let Some(e) = self.end_at(slot, 1) {
                e.packet = (new[1] >> 16) as u16;
            }
        }
        Done(if good { code::GOOD } else { code::BLOCK })
    }

    fn stop(&mut self, slot: usize, id: u8, cx: &mut Cx) -> Went {
        if self.end(slot, id).is_none_or(|e| e.state != is::RUNNING) {
            return Done(code::STATE);
        }
        if !self.free(slot, 1 << id, cx) {
            return Leaves;
        }
        let Some(e) = self.end_at(slot, id) else { return Done(code::END_OFF) };
        e.state = is::STOPPED;
        // It begins there again when the bell rings.
        let mut first = None;
        for r in &mut e.rings {
            if let Some(t) = r.now.take() {
                first = first.or(t.blocks.into_iter().next());
            }
        }
        self.show_end(slot, id, cx);
        if let Some(b) = first {
            self.tell((slot, id), &b, b.at, u32::from(code::STOPPED) << 24 | b.status & 0x1_ffff, false, cx);
        }
        Done(code::GOOD)
    }
    fn reset_end(&mut self, slot: usize, id: u8, cx: &mut Cx) -> Went {
        if self.end(slot, id).is_none_or(|e| e.state != is::HALTED) {
            return Done(code::STATE);
        }
        // Other streams of it may be under way.
        if !self.free(slot, 1 << id, cx) {
            return Leaves;
        }
        let port = self.s.slots.get(slot).map_or(0, |s| s.port);
        if self.port(port) & port::CONNECTED == 0 {
            return Done(code::TRANSACTION);
        }
        if let Some(e) = self.end_at(slot, id) {
            e.state = is::STOPPED;
            for r in &mut e.rings {
                r.now = None;
            }
        }
        self.show_end(slot, id, cx);
        Done(code::GOOD)
    }
    fn set_dequeue(&mut self, b: &Block, slot: usize, id: u8, cx: &mut Cx) -> Went {
        let Some(e) = self.end_at(slot, id) else { return Done(code::END_OFF) };
        if e.state != is::STOPPED {
            return Done(code::STATE);
        }
        let stream = if e.streams == 0 { 0 } else { (b.status >> 16) as u16 };
        if e.streams != 0 && (stream == 0 || u32::from(stream) >= e.streams) {
            return Done(code::STREAM);
        }
        let ring = Ring { stream, at: b.value & !15, cycle: b.value & 1 != 0, now: None };
        let entry = (e.streams != 0).then(|| e.table.wrapping_add(u64::from(stream) * 16));
        match e.rings.iter_mut().find(|r| r.stream == stream) {
            Some(r) => *r = ring,
            None => e.rings.push(ring),
        }
        if let Some(at) = entry
            && !self.set_words(at, &[b.value as u32 & !0xe | 2, (b.value >> 32) as u32], cx)
        {
            return Done(code::BLOCK);
        }
        self.show_end(slot, id, cx);
        Done(code::GOOD)
    }
    fn reset_device(&mut self, slot: usize, cx: &mut Cx) -> Went {
        if self.s.slots.get(slot).is_none_or(|s| !s.addressed) {
            return Done(code::STATE);
        }
        if !self.free(slot, u32::MAX, cx) {
            return Leaves;
        }
        self.close(slot, !3, cx);
        if let Some(s) = self.s.slots.at(slot) {
            s.addressed = false;
        }
        Done(if self.show_slot(slot, DEFAULT, cx) { code::GOOD } else { code::BLOCK })
    }
}

fn ring_from(words: &[u32; 8]) -> Ring {
    Ring { stream: 0, at: u64::from(words[2] & !15) | u64::from(words[3]) << 32, cycle: words[2] & 1 != 0, now: None }
}
