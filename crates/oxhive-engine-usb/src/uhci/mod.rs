// From: hw/usb/hcd-uhci.c
// Public: Universal Host Controller Interface Design Guide, revision 1.1, Intel, March 1996
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2005 Fabrice Bellard
// Copyright (c) 2008 Max Krasnyansky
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
//! The controller of USB 1 of the old PCs: `piix3-usb-uhci`, and its brothers of other chips.
//!
//! The guest leaves its lists in memory and tells nobody, so the controller has to look at them each millisecond while it runs. If for some of them nothing happens it looks less often, and then at all those that it did not see.
//!
//! A packet for which its device has nothing is not asked again and again: the device says when it has something.
//!
//! The guest takes a packet back only by not having it in its lists any more. So no device writes in the memory of the guest: its bytes come here with its answer, and they go to memory if the packet is still there.
use crate::places::{self, Place as Where};
use crate::wire::{self, LINES, Order, Packet, Piece, Said, Speed, Status, THERE, Way};
use oxhive_engine_base::{Area, Kind, Ns, Opt, Options, Place, Refused, Reset, Size, state};
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Uhci<0>>>();
static PIIX4: Kind = Kind::of::<Pci<Uhci<1>>>();
static ICH9: [Kind; 6] =
    [Kind::of::<Pci<Uhci<2>>>(), Kind::of::<Pci<Uhci<3>>>(), Kind::of::<Pci<Uhci<4>>>(), Kind::of::<Pci<Uhci<5>>>(), Kind::of::<Pci<Uhci<6>>>(), Kind::of::<Pci<Uhci<7>>>()];
/// Its brothers.
pub static MORE: [&Kind; 7] = [&PIIX4, &ICH9[0], &ICH9[1], &ICH9[2], &ICH9[3], &ICH9[4], &ICH9[5]];

/// Name, device, revision and pin.
const CHIPS: [(&str, u16, u8, u8); 8] = [
    ("piix3-usb-uhci", 0x7020, 1, 3),
    ("piix4-usb-uhci", 0x7112, 1, 3),
    ("ich9-usb-uhci1", 0x2934, 3, 0),
    ("ich9-usb-uhci2", 0x2935, 3, 1),
    ("ich9-usb-uhci3", 0x2936, 3, 2),
    ("ich9-usb-uhci4", 0x2937, 3, 0),
    ("ich9-usb-uhci5", 0x2938, 3, 1),
    ("ich9-usb-uhci6", 0x2939, 3, 2),
];

state! {
    pub struct Port: "uhci-port", version 1 {
        /// The lines of its device.
        levels: u8,
        control: u16,
    }
}
state! {
    /// A packet that a device has, or that had its answer and the guest has not been told.
    pub struct Asked: "uhci-packet", version 1 {
        number: u32,
        /// Where the guest has it: its block, and the queue in which it is.
        block: u32,
        queue: u32,
        token: u32,
        port: u8,
        route: u32,
        /// In so many frames it is forgotten if it is not seen in the lists.
        valid: u8,
        answer: Option<Status>,
        /// The frame in whose lists it was.
        frame: u16,
        bytes: Vec<u8>,
    }
}
state! {
    pub struct UhciState: "uhci", version 1 {
        ports: Vec<Port>,
        command: u16,
        status: u16,
        /// Which of the two reasons of an interrupt it was: that the guest wanted it, or a short packet.
        reasons: u8,
        /// Those that the guest is told of at the end of the frame.
        waits: u8,
        interrupts: u16,
        frame: u16,
        base: u32,
        start: u8,
        /// The end of the frame that comes, if it runs.
        ends: Option<Ns>,
        /// How many times nothing happened.
        quiet: u8,
        /// Bytes of this frame.
        spent: u32,
        places: Vec<Where>,
        asked: Vec<Asked>,
        next: u32,
    }
}

mod cmd {
    pub const RUN: u16 = 1;
    pub const RESET: u16 = 2;
    pub const ALL_RESET: u16 = 4;
    pub const SUSPEND: u16 = 8;
    pub const RESUME: u16 = 16;
}
mod sts {
    pub const DONE: u16 = 1;
    pub const ERROR: u16 = 2;
    pub const RESUME: u16 = 4;
    pub const SYSTEM: u16 = 8;
    pub const PROCESS: u16 = 16;
    pub const HALTED: u16 = 32;
}
mod port {
    pub const CONNECTED: u16 = 1;
    pub const CONNECT_CHANGE: u16 = 1 << 1;
    pub const ENABLED: u16 = 1 << 2;
    pub const ENABLE_CHANGE: u16 = 1 << 3;
    pub const RESUME: u16 = 1 << 6;
    pub const ONE: u16 = 1 << 7;
    pub const LOW: u16 = 1 << 8;
    pub const RESET: u16 = 1 << 9;
    pub const SUSPENDED: u16 = 1 << 12;
    /// Those that the guest cannot write, and those that go off with a 1.
    pub const FIXED: u16 = 0x1bb;
    pub const CLEARS: u16 = CONNECT_CHANGE | ENABLE_CHANGE;
}
/// Of the second word of a block.
mod block {
    pub const LEN: u32 = 0x7ff;
    pub const TIMEOUT: u32 = 1 << 18;
    pub const NOTHING: u32 = 1 << 19;
    pub const BABBLE: u32 = 1 << 20;
    pub const STALL: u32 = 1 << 22;
    pub const ACTIVE: u32 = 1 << 23;
    pub const TELLS: u32 = 1 << 24;
    pub const TIMED: u32 = 1 << 25;
    pub const ERRORS: u32 = 3 << 27;
    pub const SHORT: u32 = 1 << 29;
}
const IN: u32 = 0x69;
const OUT: u32 = 0xe1;
const SETUP: u32 = 0x2d;

const FRAME: u64 = Ns::SECOND / 1000;
/// Steps along the lists of one frame, and queues in them.
const STEPS: u32 = 256;
const QUEUES: usize = 128;
/// Frames in which a packet is not seen until it is forgotten.
const VALID: u8 = 32;
/// Frames that are done in one go.
const TOGETHER: u64 = 16;
/// After so many times without anything, it looks each so many frames.
const QUIET: u8 = 8;
const SLOW: u64 = 4;
const TIMER: u16 = 0;

#[derive(Clone, Debug)]
pub struct Setup {
    /// Bytes for each frame.
    bandwidth: u32,
    /// If the program was stopped, frames that are made up for.
    most: u32,
}

pub struct Uhci<const CHIP: usize> {
    setup: Setup,
    s: UhciState,
}

/// What became of a block, and so where the list goes on.
enum Went {
    /// It is done: with the next one.
    Done,
    /// With the next queue.
    Next,
    /// The frame ends here.
    Ends,
}

fn new_state(levels: [u8; 2], next: u32) -> UhciState {
    UhciState {
        ports: levels.map(|levels| Port { levels, control: port::ONE }).to_vec(),
        command: 0,
        status: sts::HALTED,
        reasons: 0,
        waits: 0,
        interrupts: 0,
        frame: 0,
        base: 0,
        start: 64,
        ends: None,
        quiet: 0,
        spent: 0,
        places: vec![],
        asked: vec![],
        next,
    }
}
/// What tells an end of a device from another: a request goes both ways.
fn end_of(token: u32) -> u32 {
    if token & 0xf << 15 == 0 { token & 0x7ff00 } else { token & 0x7ffff }
}

impl<const CHIP: usize> Function for Uhci<CHIP> {
    const NAME: &'static str = CHIPS[CHIP].0;
    type Setup = Setup;
    type State = UhciState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "bandwidth", kind: "number", about: "bytes in each frame (1280)" },
        Opt { name: "maxframes", kind: "number", about: "how many frames it makes up for after being stopped (128)" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        Ok(Setup { bandwidth: o.fitting("bandwidth")?.unwrap_or(1280), most: o.fitting("maxframes")?.unwrap_or(128) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Uhci { setup, s: new_state([0; 2], 0) })
    }
    fn about(&self, _: &Seat) -> About {
        let (_, device, revision, pin) = CHIPS[CHIP];
        let [enters, leaves] = wire::ports(2, 0, 0);
        About {
            vendor: 0x8086,
            device,
            revision,
            class: 0x0c_03_00,
            pin: Some(pin),
            bars: vec![Bar::new(4, Wide::Ports, Area::new("uhci", 0x20).accepts(Size::One, Size::Four).works(Size::Two, Size::Two))],
            lines_in: vec![enters],
            lines_out: vec![leaves, wire::companion(2)],
            begin: vec![(0x60, vec![0x10]), (0x6a, vec![1, 0])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut UhciState {
        &mut self.s
    }
    fn check(&self, s: &UhciState) -> Result<(), Refused> {
        let wrong = |a: &Asked| usize::from(a.port) >= 2 || a.bytes.len() > block::LEN as usize + 1;
        if s.ports.len() != 2 || s.places.len() > places::MOST || s.places.iter().any(|p| p.port >= 2) || s.asked.len() > QUEUES * 2 || s.asked.iter().any(wrong) {
            return Err(Refused::new("it is as it cannot be"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.set(2, true);
        self.pin(cx);
        self.wake(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.forget(|_| true, cx);
        self.s = new_state([0; 2], self.s.next);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match place.at {
            0x00 => self.s.command,
            0x02 => self.s.status,
            0x04 => self.s.interrupts,
            0x06 => self.s.frame,
            0x08 => self.s.base as u16,
            0x0a => (self.s.base >> 16) as u16,
            0x0c => self.s.start.into(),
            0x10 => self.s.ports[0].control,
            0x12 => self.s.ports[1].control,
            _ => 0xff7f,
        }
        .into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let v = value as u16;
        match place.at {
            0x00 => self.set_command(v, cx),
            0x02 => {
                self.s.status &= !v;
                if v & sts::DONE != 0 {
                    self.s.reasons = 0;
                }
                self.pin(cx);
            }
            0x04 => {
                self.s.interrupts = v;
                self.pin(cx);
            }
            0x06 if self.s.status & sts::HALTED != 0 => self.s.frame = v & 0x7ff,
            0x08 => self.s.base = self.s.base & 0xffff_0000 | u32::from(v & 0xf000),
            0x0a => self.s.base = self.s.base & 0xffff | u32::from(v) << 16,
            0x0c => self.s.start = v as u8,
            0x10 => self.set_port(0, v, cx),
            0x12 => self.set_port(1, v, cx),
            _ => {}
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (n, bit) = (line / LINES, 1u8 << (line % LINES));
        let Some(p) = self.s.ports.get_mut(usize::from(n)) else { return };
        if (p.levels & bit != 0) == high {
            return;
        }
        p.levels ^= bit;
        if bit != THERE {
            return;
        }
        if high {
            self.connect(n.into());
        } else {
            if p.control & port::CONNECTED != 0 {
                p.control = p.control & !port::CONNECTED | port::CONNECT_CHANGE;
            }
            if p.control & port::ENABLED != 0 {
                p.control = p.control & !port::ENABLED | port::ENABLE_CHANGE;
            }
            self.lost(n as u8, 0, cx);
        }
        self.awaken(cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let (n, route) = ((line / LINES) as u8, wire::route(at));
        if usize::from(n) >= self.s.ports.len() {
            return;
        }
        match Said::read(at, data) {
            Some(Said::Address(address)) => places::set(&mut self.s.places, address, n, route),
            Some(Said::Gone) => self.lost(n, route, cx),
            Some(Said::Ready { way, end, wakes, .. }) => {
                // It is asked again in the next frame.
                let is_in = way == Way::In;
                let had = self.s.asked.len();
                self.s.asked.retain(|a| (a.port, a.route) != (n, route) || a.token >> 15 & 15 != end.into() || (a.token & 0xff == IN) != is_in || a.answer != Some(Status::Nothing));
                if self.s.asked.len() != had {
                    self.s.quiet = 0;
                    self.wake(cx);
                }
                let p = &mut self.s.ports[usize::from(n)];
                if wakes && p.control & (port::SUSPENDED | port::RESUME) == port::SUSPENDED {
                    p.control |= port::RESUME;
                    self.awaken(cx);
                }
            }
            Some(Said::Bytes { number, bytes, len }) => {
                if let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none())
                    && a.bytes.len() + usize::from(len) <= block::LEN as usize + 1
                {
                    a.bytes.extend(&bytes[..len.into()]);
                }
            }
            Some(Said::Done { number, status, .. }) => {
                let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none()) else { return };
                a.answer = Some(status);
                let frame = a.frame;
                if self.s.command & cmd::RUN != 0 {
                    // The lists of that frame go on from there. The guest is told at the end of this one.
                    self.walk(frame, cx);
                    self.wake(cx);
                }
            }
            Some(Said::Over(_)) | None => {}
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        let Some(ends) = self.s.ends else { return };
        let now = cx.now();
        let mut frames = 1 + now.since(ends) / FRAME;
        let skipped = frames.saturating_sub(self.setup.most.max(1).into());
        self.s.frame = (u64::from(self.s.frame) + skipped) as u16 & 0x7ff;
        frames = (frames - skipped).min(TOGETHER);
        self.s.quiet = self.s.quiet.saturating_add(1);
        for _ in 0..frames {
            if self.s.command & cmd::RUN == 0 {
                break;
            }
            self.s.spent = 0;
            for a in &mut self.s.asked {
                a.valid = a.valid.saturating_sub(1);
            }
            self.walk(self.s.frame, cx);
            self.forget(|a| a.valid == 0, cx);
            self.s.frame = (self.s.frame + 1) & 0x7ff;
        }
        self.s.ends = Some(ends.after(skipped.saturating_add(frames).saturating_mul(FRAME)));
        self.tell(cx);
        if self.s.command & cmd::RUN == 0 {
            self.stop(cx);
        }
        self.wake(cx);
    }
}

impl<const CHIP: usize> Uhci<CHIP> {
    fn pin(&mut self, cx: &mut Cx) {
        let (s, i, r) = (self.s.status, self.s.interrupts, self.s.reasons);
        let high = r & 1 != 0 && i & 4 != 0 || r & 2 != 0 && i & 8 != 0 || s & sts::ERROR != 0 && i & 1 != 0 || s & sts::RESUME != 0 && i & 2 != 0 || s & (sts::SYSTEM | sts::PROCESS) != 0;
        cx.pin(high);
    }
    fn tell(&mut self, cx: &mut Cx) {
        if self.s.waits != 0 {
            self.s.reasons |= std::mem::take(&mut self.s.waits);
            self.s.status |= sts::DONE;
        }
        self.pin(cx);
    }
    fn wake(&mut self, cx: &mut Cx) {
        let more = if self.s.quiet > QUIET { (SLOW - 1) * FRAME } else { 0 };
        cx.wake(TIMER, self.s.ends.map(|e| e.after(more)));
    }
    fn say(&mut self, port: u8, route: u32, order: Order, cx: &mut Cx) {
        let (at, data) = order.pack(route);
        cx.send(port.into(), at, data);
    }
    /// Those packets are of nobody any more. No device has where to write, so nobody waits for them.
    fn forget(&mut self, which: impl Fn(&Asked) -> bool, cx: &mut Cx) {
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.s.asked).into_iter().partition(which);
        self.s.asked = stay;
        for a in gone.iter().filter(|a| a.answer.is_none()) {
            self.say(a.port, a.route, Order::Cancel(a.number), cx);
        }
    }
    fn lost(&mut self, port: u8, route: u32, cx: &mut Cx) {
        self.forget(|a| a.port == port && places::is_behind(a.route, route), cx);
        places::lose(&mut self.s.places, port, route);
    }
    fn stop(&mut self, cx: &mut Cx) {
        self.s.status |= sts::HALTED;
        self.s.ends = None;
        self.forget(|_| true, cx);
        self.wake(cx);
    }
    /// A port changed, and the guest had put the bus to sleep.
    fn awaken(&mut self, cx: &mut Cx) {
        if self.s.command & cmd::SUSPEND != 0 {
            self.s.command |= cmd::RESUME;
            self.s.status |= sts::RESUME;
            self.pin(cx);
        }
    }

    fn speed(&self, n: usize) -> Option<Speed> {
        let levels = self.s.ports[n].levels;
        Speed::best(levels & 15, Speed::Low.bit() | Speed::Full.bit()).filter(|_| levels & THERE != 0)
    }
    fn connect(&mut self, n: usize) {
        if let Some(speed) = self.speed(n) {
            let p = &mut self.s.ports[n];
            p.control = p.control & !port::LOW | port::CONNECTED | port::CONNECT_CHANGE | if speed == Speed::Low { port::LOW } else { 0 };
        }
    }
    fn reset_device(&mut self, n: u8, cx: &mut Cx) {
        if let Some(speed) = self.speed(n.into()) {
            self.lost(n, 0, cx);
            let number = self.number();
            self.say(n, 0, Order::Reset(speed, number), cx);
        }
    }
    fn number(&mut self) -> u32 {
        self.s.next = self.s.next.wrapping_add(1).max(1);
        self.s.next
    }
    fn set_port(&mut self, n: usize, mut v: u16, cx: &mut Cx) {
        if v & port::RESET != 0 && self.s.ports[n].control & port::RESET == 0 {
            self.reset_device(n as u8, cx);
        }
        let p = &mut self.s.ports[n];
        // Only one with a device is turned on.
        if p.control & port::CONNECTED == 0 {
            v &= !port::ENABLED;
        }
        p.control = (p.control & port::FIXED | v & !port::FIXED) & !(v & port::CLEARS);
    }
    fn set_command(&mut self, v: u16, cx: &mut Cx) {
        if v & (cmd::RESET | cmd::ALL_RESET) != 0 {
            self.forget(|_| true, cx);
            let levels = [0, 1].map(|n: usize| self.s.ports[n].levels);
            self.s = new_state(levels, self.s.next);
            for n in 0..2 {
                self.reset_device(n, cx);
                self.connect(n.into());
            }
            return self.resume(cx);
        }
        let ran = self.s.command & cmd::RUN != 0;
        self.s.command = v;
        if v & cmd::RUN == 0 {
            self.stop(cx);
        } else if !ran {
            self.s.status &= !sts::HALTED;
            self.s.ends = Some(cx.now().after(FRAME));
            self.s.quiet = 0;
            self.wake(cx);
        }
        if self.s.ports.iter().any(|p| p.control & port::RESUME != 0) {
            self.awaken(cx);
        }
    }

    /// Words of the memory of the guest. What cannot be read ends the lists, as a controller that does not reach its memory stops.
    fn words<const N: usize>(&mut self, at: u32, cx: &mut Cx) -> Option<[u32; N]> {
        let mut words = [0; N];
        for (n, w) in words.iter_mut().enumerate() {
            let mut b = [0; 4];
            if cx.memory().and_then(|m| m.read(u64::from(at) + 4 * n as u64, &mut b)).is_err() {
                self.s.status |= sts::SYSTEM;
                self.s.command &= !cmd::RUN;
                return None;
            }
            *w = u32::from_le_bytes(b);
        }
        Some(words)
    }
    fn set_word(&mut self, at: u32, value: u32, cx: &mut Cx) {
        // If it was there to be read it is there.
        let _ = cx.memory().and_then(|m| m.write(at.into(), &value.to_le_bytes()));
    }

    /// Goes along the lists of a frame.
    fn walk(&mut self, frame: u16, cx: &mut Cx) {
        let Some([mut link]) = self.words::<1>(self.s.base.wrapping_add(u32::from(frame & 0x3ff) << 2), cx) else { return };
        // The queue in which it is, and the one after it.
        let mut queue: Option<(u32, u32)> = None;
        let mut seen: Vec<u32> = vec![];
        let mut did = false;
        for _ in 0..STEPS {
            if link & 1 != 0 {
                break;
            }
            if link & 2 != 0 {
                if seen.contains(&link) || seen.len() >= QUEUES {
                    // A list may go in circles, and it is over when nothing was done in one of them.
                    if !did {
                        break;
                    }
                    did = false;
                    seen.clear();
                }
                seen.push(link);
                let Some([next, first]) = self.words::<2>(link & !15, cx) else { break };
                (queue, link) = if first & 1 != 0 { (None, next) } else { (Some((link, next)), first) };
                continue;
            }
            let Some(mut td) = self.words::<4>(link & !15, cx) else { break };
            let had = td[1];
            let went = self.block(queue.map_or(0, |q| q.0), link & !15, &mut td, frame, cx);
            if td[1] != had {
                self.set_word((link & !15).wrapping_add(4), td[1], cx);
            }
            match went {
                Went::Ends => break,
                Went::Next => link = queue.map_or(td[0], |q| q.1),
                Went::Done => {
                    did = true;
                    link = td[0];
                    if let Some((at, next)) = queue {
                        self.set_word((at & !15).wrapping_add(4), link, cx);
                        // Unless the guest wants it to go on down, the other queues have their turn.
                        if link & 4 == 0 {
                            (queue, link) = (None, next);
                        }
                    }
                }
            }
        }
    }

    fn block(&mut self, queue: u32, at: u32, td: &mut [u32; 4], frame: u16, cx: &mut Cx) -> Went {
        let token = td[2];
        let end = end_of(token);
        let is_active = td[1] & block::ACTIVE != 0;
        // What was asked for this end in another place, or here for another one, the guest took back. But those that go by the clock are one for each frame.
        let is_alone = is_active && td[1] & block::TIMED == 0;
        self.forget(|a| (a.block == at || end_of(a.token) == end && is_alone) && (a.block, a.queue, end_of(a.token), is_active) != (at, queue, end, true), cx);
        if !is_active {
            if td[1] & block::TELLS != 0 {
                self.s.waits |= 1;
            }
            return Went::Next;
        }
        let pid = token & 0xff;
        let number = (token >> 15 & 15) as u8;
        if !(pid == IN || pid == OUT || pid == SETUP && number == 0) {
            self.s.status |= sts::PROCESS;
            self.s.command &= !cmd::RUN;
            self.pin(cx);
            return Went::Ends;
        }
        if let Some(n) = self.s.asked.iter().position(|a| a.block == at) {
            let a = &mut self.s.asked[n];
            a.valid = VALID;
            return match a.answer {
                None => Went::Next,
                Some(Status::Nothing) => {
                    td[1] |= block::NOTHING;
                    Went::Next
                }
                Some(status) => {
                    let a = self.s.asked.remove(n);
                    self.s.quiet = 0;
                    self.done(status, &a, td, cx)
                }
            };
        }
        if self.s.spent >= self.setup.bandwidth || self.s.asked.len() >= QUEUES * 2 {
            return Went::Next;
        }
        let len = (token >> 21).wrapping_add(1) & 0x7ff;
        let there = places::find(&self.s.places, (token >> 8) as u8 & 0x7f).filter(|w| self.s.ports[usize::from(w.0)].control & port::ENABLED != 0);
        let Some((port, route)) = there else {
            return self.failed(Status::Nobody, td);
        };
        // The smallest one counts for something too, so that a circle of them ends.
        self.s.spent += len.max(8);
        self.s.quiet = 0;
        let (way, piece) = match pid {
            IN => (Way::In, Piece::Back { len }),
            OUT => (Way::Out, Piece::Memory { at: td[3].into(), len }),
            _ => (Way::Setup, Piece::Memory { at: td[3].into(), len }),
        };
        let id = self.number();
        self.s.asked.push(Asked { number: id, block: at, queue, token, port, route, valid: VALID, answer: None, frame, bytes: vec![] });
        if len != 0 {
            self.say(port, route, Order::Piece(piece), cx);
        }
        self.say(port, route, Order::Packet(Packet { way, end: number, stream: 0, whole: false, timed: td[1] & block::TIMED != 0, number: id }), cx);
        Went::Next
    }

    fn failed(&mut self, status: Status, td: &mut [u32; 4]) -> Went {
        let went = match status {
            Status::Stall => {
                td[1] |= block::STALL;
                Went::Next
            }
            Status::Babble => {
                td[1] |= block::BABBLE | block::STALL;
                Went::Ends
            }
            _ => {
                td[1] = td[1] & !block::ERRORS | block::TIMEOUT;
                Went::Next
            }
        };
        td[1] &= !block::ACTIVE;
        self.s.status |= sts::ERROR;
        if td[1] & block::TELLS != 0 {
            self.s.waits |= 1;
        }
        went
    }
    fn done(&mut self, status: Status, a: &Asked, td: &mut [u32; 4], cx: &mut Cx) -> Went {
        if td[1] & block::TIMED != 0 {
            td[1] &= !block::ACTIVE;
        }
        if status != Status::Good {
            return self.failed(status, td);
        }
        let most = (td[2] >> 21).wrapping_add(1) & 0x7ff;
        let goes_in = td[2] & 0xff == IN;
        // What there is now in the block is what counts.
        let len = if goes_in { a.bytes.len().min(most as usize) as u32 } else { most };
        td[1] = td[1] & !(block::LEN | block::ACTIVE | block::NOTHING) | len.wrapping_sub(1) & block::LEN;
        if td[1] & block::TELLS != 0 {
            self.s.waits |= 1;
        }
        if goes_in {
            let put = cx.memory().and_then(|m| m.write(td[3].into(), &a.bytes[..len as usize]));
            if put.is_err() {
                self.s.status |= sts::SYSTEM;
                self.s.command &= !cmd::RUN;
                return Went::Ends;
            }
            if td[1] & block::SHORT != 0 && len < most {
                self.s.waits |= 2;
                return Went::Next;
            }
        }
        Went::Done
    }
}
