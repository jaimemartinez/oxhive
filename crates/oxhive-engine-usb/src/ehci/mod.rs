// Spec: docs/engine-specs/usb-ehci.md
// Public: Enhanced Host Controller Interface Specification for Universal Serial Bus, revision 1.0, Intel, March 2002
//! The controller of USB 2: `usb-ehci`, and those of the ICH9. It serves only high speed. What is slower goes to its companions, the controllers of USB 1 that share its connectors: a device that is of one of them goes
//! through here as it is.
//!
//! The guest rings when it takes a queue out of the list, and it is told that it may have its memory again only when the device has let go of it. Where there is no bell (the lists of each frame) no device writes in the memory
//! of the guest: its bytes come here with its answer, and they go to memory if the guest still has it in its lists.
use crate::places::{self, Place as Where};
use crate::wire::{self, LINES, Order, PIECES, Packet, Piece, Said, Speed, Status, THERE, Way};
use oxhive_engine_base::{Area, Kind, Lines, Ns, Opt, Options, Place, Refused, Reset, Size, Tell, state};
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

mod lists;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Ehci<0>>>();
static ICH9: [Kind; 2] = [Kind::of::<Pci<Ehci<1>>>(), Kind::of::<Pci<Ehci<2>>>()];
/// Its brothers.
pub static MORE: [&Kind; 2] = [&ICH9[0], &ICH9[1]];

/// Name, device and revision.
const CHIPS: [(&str, u16, u8); 3] = [("usb-ehci", 0x24cd, 0x10), ("ich9-usb-ehci1", 0x293a, 3), ("ich9-usb-ehci2", 0x293c, 3)];

pub(crate) const PORTS: usize = 6;
/// Those that enter: of the devices, one for each port that has a companion, and the orders of the companions.
const HAS: u16 = PORTS as u16 * LINES;
const FROM: u16 = HAS + PORTS as u16;
/// Those that leave: to the devices, and to the companions, as a device does.
const TO: u16 = PORTS as u16;

state! {
    pub struct Port: "ehci-port", version 1 {
        /// The lines of its device.
        levels: u8,
        /// It shares this connector.
        companion: bool,
        control: u32,
    }
}
state! {
    /// A packet that a device has, or that has its answer.
    pub struct Asked: "ehci-packet", version 1 {
        number: u32,
        /// The queue, or the block of those that go by the clock and which of its 8.
        at: u32,
        part: Option<u8>,
        /// The block of the queue, and its end.
        block: u32,
        end: u32,
        port: u8,
        route: u32,
        /// Of the lists of this frame, or of the other list.
        frame: Option<u16>,
        /// In so many turns it is forgotten if nobody sees it.
        valid: u8,
        answer: Option<Status>,
        len: u32,
        bytes: Vec<u8>,
    }
}
state! {
    pub struct EhciState: "ehci", version 1 {
        ports: Vec<Port>,
        command: u32,
        status: u32,
        interrupts: u32,
        index: u32,
        base: u32,
        list: u32,
        configured: u32,
        /// The end of the frame that comes, if it runs.
        ends: Option<Ns>,
        /// So many frames more until the next turn.
        quiet: u32,
        /// What the guest is told of later, and when.
        waits: u32,
        tells: Option<Ns>,
        places: Vec<Where>,
        asked: Vec<Asked>,
        /// Those that were taken back and are not over, and whose they are.
        leaving: Vec<(u32, (u8, u32))>,
        /// The guest rang, or began it again.
        rang: bool,
        resetting: bool,
        next: u32,
    }
}

mod cmd {
    pub const RUN: u32 = 1;
    pub const RESET: u32 = 2;
    pub const SIZE: u32 = 3 << 2;
    pub const FRAMES: u32 = 1 << 4;
    pub const LIST: u32 = 1 << 5;
    pub const BELL: u32 = 1 << 6;
}
mod sts {
    pub const DONE: u32 = 1;
    pub const ERROR: u32 = 1 << 1;
    pub const PORT: u32 = 1 << 2;
    pub const TURNED: u32 = 1 << 3;
    pub const SYSTEM: u32 = 1 << 4;
    pub const BELL: u32 = 1 << 5;
    pub const HALTED: u32 = 1 << 12;
    pub const FRAMES: u32 = 1 << 14;
    pub const LIST: u32 = 1 << 15;
}
mod port {
    pub const CONNECTED: u32 = 1;
    pub const CONNECT_CHANGE: u32 = 1 << 1;
    pub const ENABLED: u32 = 1 << 2;
    pub const ENABLE_CHANGE: u32 = 1 << 3;
    pub const RESUME: u32 = 1 << 6;
    pub const SUSPENDED: u32 = 1 << 7;
    pub const RESET: u32 = 1 << 8;
    pub const POWER: u32 = 1 << 12;
    pub const OWNER: u32 = 1 << 13;
    pub const CLEARS: u32 = CONNECT_CHANGE | ENABLE_CHANGE | 1 << 5;
    /// The lights, the tests and what awakens it are only kept.
    pub const KEPT: u32 = 0x7f_c000;
}

const FRAME: u64 = Ns::SECOND / 1000;
const TURN: u16 = 0;
const TELL: u16 = 1;

#[derive(Clone, Debug)]
pub struct Setup {
    /// How many frames it makes up for if it comes late.
    most: u32,
}
pub struct Ehci<const CHIP: usize> {
    setup: Setup,
    s: EhciState,
}

fn new_state(next: u32) -> EhciState {
    EhciState {
        ports: vec![Port { levels: 0, companion: false, control: port::POWER }; PORTS],
        command: 0x8_0000,
        status: sts::HALTED,
        interrupts: 0,
        index: 0,
        base: 0,
        list: 0,
        configured: 0,
        ends: None,
        quiet: 0,
        waits: 0,
        tells: None,
        places: vec![],
        asked: vec![],
        leaving: vec![],
        rang: false,
        resetting: false,
        next,
    }
}

impl<const CHIP: usize> Function for Ehci<CHIP> {
    const NAME: &'static str = CHIPS[CHIP].0;
    type Setup = Setup;
    type State = EhciState;
    const OPTIONS: &'static [Opt] = &[Opt { name: "maxframes", kind: "number", about: "how many frames it makes up for if it comes late, 8 to 512 (128)" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let most = o.fitting("maxframes")?.unwrap_or(128u32);
        if !(8..=512).contains(&most) {
            return Err(Refused::new(format!("maxframes {most} out if range (8 .. 512)")));
        }
        Ok(Setup { most })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Ehci { setup, s: new_state(0) })
    }
    fn about(&self, _: &Seat) -> About {
        let (_, device, revision) = CHIPS[CHIP];
        let [enters, leaves] = wire::ports(PORTS as u16, 0, 0);
        let parts = vec![
            (0, Area::new("capabilities", 0x20).accepts(Size::One, Size::Four).works(Size::Four, Size::Four)),
            (0x20, Area::new("registers", 0x1000 - 0x20).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)),
        ];
        About {
            vendor: 0x8086,
            device,
            revision,
            class: 0x0c_03_20,
            pin: Some(3),
            bars: vec![Bar { number: 0, wide: Wide::Memory, size: 0x1000, parts }],
            lines_in: vec![enters, Lines { name: "usb-companion-there", first: HAS, count: PORTS as u16 }, Lines { name: "usb-companion-orders", first: FROM, count: PORTS as u16 }],
            lines_out: vec![leaves, Lines { name: "usb-companion", first: TO, count: PORTS as u16 * LINES }],
            begin: vec![(0x60, vec![0x20, 0x20]), (0x68, vec![1, 0, 0, 0, 0, 0, 0, 0xc0])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut EhciState {
        &mut self.s
    }
    fn check(&self, s: &EhciState) -> Result<(), Refused> {
        let wrong = |a: &Asked| usize::from(a.port) >= PORTS || a.bytes.len() > lists::BACK || a.part.is_some_and(|p| p >= 8);
        if s.ports.len() != PORTS || s.places.len() > places::MOST || s.places.iter().any(|p| usize::from(p.port) >= PORTS) || s.asked.len() > lists::ASKED || s.asked.iter().any(wrong) {
            return Err(Refused::new("it is as it cannot be"));
        }
        if s.index >= 1 << 14 || s.quiet > self.setup.most || s.leaving.len() > lists::ASKED || s.leaving.iter().any(|l| usize::from(l.1.0) >= PORTS) {
            return Err(Refused::new("it is where it cannot be"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        for n in 0..PORTS {
            self.pass(n, cx);
        }
        self.pin(cx);
        self.wake(cx);
        cx.wake(TELL, self.s.tells);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        for (number, way) in self.s.asked.iter().filter(|a| a.answer.is_none()).map(|a| (a.number, (a.port, a.route))).collect::<Vec<_>>() {
            self.say(way, Order::Cancel(number), cx);
        }
        self.s = new_state(self.s.next);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if place.area == 0 {
            return self.capability(place.at).into();
        }
        let v = match place.at {
            0x00 => self.s.command,
            0x04 => self.s.status,
            0x08 => self.s.interrupts,
            0x0c => (self.s.index + self.late(cx).saturating_mul(8)) & 0x3fff,
            0x14 => self.s.base,
            0x18 => self.s.list,
            0x40 => self.s.configured,
            0x44..0x5c => self.s.ports[(place.at as usize - 0x44) / 4].control,
            _ => 0,
        };
        v.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let v = value as u32;
        // While it begins again nothing is taken.
        if place.area == 0 || self.s.resetting {
            return;
        }
        match place.at {
            0x00 => self.set_command(v, cx),
            0x04 => {
                self.s.status &= !(v & 0x3f);
                self.pin(cx);
            }
            0x08 => {
                self.s.interrupts = v & 0x3f;
                self.pin(cx);
                self.begin(cx);
            }
            0x0c => self.s.index = v & 0x3ff8,
            0x14 => self.s.base = v & !0xfff,
            0x18 => self.s.list = v & !0x1f,
            0x40 => {
                self.s.configured = v & 1;
                if v & 1 != 0 {
                    for n in 0..PORTS {
                        self.own(n, false, cx);
                    }
                }
            }
            0x44..0x5c => self.set_port((place.at as usize - 0x44) / 4, v, cx),
            _ => {}
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if (HAS..FROM).contains(&line) {
            let n = usize::from(line - HAS);
            if self.s.ports[n].companion != high {
                self.s.ports[n].companion = high;
                // Until the guest says that it knows this controller the other one has the port.
                self.own(n, high && self.s.configured == 0, cx);
            }
            return;
        }
        let (n, bit) = (usize::from(line / LINES), 1u8 << (line % LINES));
        let Some(p) = self.s.ports.get_mut(n) else { return };
        if (p.levels & bit != 0) == high {
            return;
        }
        p.levels ^= bit;
        if p.control & port::OWNER != 0 {
            return self.pass(n, cx);
        }
        if bit == THERE {
            if high {
                self.connect(n, cx);
            } else {
                self.disconnect(n, cx);
                if self.s.ports[n].companion {
                    self.own(n, true, cx);
                }
            }
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        if line >= FROM {
            let n = usize::from(line - FROM);
            if self.s.ports.get(n).is_some_and(|p| p.control & port::OWNER != 0) {
                cx.send(n as u16, at, data);
            }
            return;
        }
        let n = usize::from(line / LINES);
        let Some(p) = self.s.ports.get(n) else { return };
        if p.control & port::OWNER != 0 {
            // What was taken back here before it went to the other one is still waited for.
            if !matches!(Said::read(at, data), Some(Said::Over(number) | Said::Done { number, .. }) if self.s.leaving.iter().any(|l| l.0 == number)) {
                return cx.send(TO + line, at, data);
            }
        }
        if let Some(said) = Said::read(at, data) {
            self.heard(n as u8, wire::route(at), said, cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        if timer == TELL {
            self.s.tells = None;
            self.s.status |= std::mem::take(&mut self.s.waits);
            return self.pin(cx);
        }
        self.turn(cx);
    }
}

impl<const CHIP: usize> Ehci<CHIP> {
    fn capability(&self, at: u64) -> u32 {
        // The controllers that share its ports, two for each.
        let companions = self.s.ports.iter().filter(|p| p.companion).count() as u32 / 2;
        match at & !3 {
            0 => 0x0100_0020,
            4 => PORTS as u32 | if companions != 0 { companions << 12 | 2 << 8 } else { 0 },
            8 => 0x6880,
            _ => 0,
        }
    }
    fn pin(&mut self, cx: &mut Cx) {
        cx.pin(self.s.status & self.s.interrupts & 0x3f != 0);
    }
    /// At once.
    fn tell(&mut self, what: u32, cx: &mut Cx) {
        self.s.status |= what;
        self.pin(cx);
    }
    /// After the time that the guest wants between two interrupts.
    fn tell_later(&mut self, what: u32, cx: &mut Cx) {
        self.s.waits |= what;
        if self.s.tells.is_none() {
            self.s.tells = Some(cx.now().after(u64::from(self.s.command >> 16 & 0xff) * FRAME / 8));
            cx.wake(TELL, self.s.tells);
        }
    }
    fn say(&mut self, (port, route): (u8, u32), order: Order, cx: &mut Cx) {
        let (at, data) = order.pack(route);
        cx.send(port.into(), at, data);
    }
    fn number(&mut self) -> u32 {
        // Those of the companions that share the port are lower.
        self.s.next = self.s.next.wrapping_add(1) | 1 << 31;
        self.s.next
    }

    /// Whether the guest needs it to look at its lists, or to count.
    fn has_turns(&self) -> bool {
        self.s.command & (cmd::FRAMES | cmd::LIST) != 0 || self.s.interrupts & sts::TURNED != 0
    }
    fn wake(&mut self, cx: &mut Cx) {
        let more = u64::from(self.s.quiet) * FRAME;
        cx.wake(TURN, self.s.ends.filter(|_| self.has_turns()).map(|e| e.after(more)));
    }
    /// It looks at its lists soon.
    fn begin(&mut self, cx: &mut Cx) {
        self.s.quiet = 0;
        self.wake(cx);
    }
    /// How many frames went since the index was counted.
    fn late(&self, cx: &mut Cx) -> u32 {
        let now = cx.now();
        self.s.ends.filter(|e| *e <= now).map_or(0, |e| (1 + now.since(e) / FRAME).min(1 << 20) as u32)
    }

    /// The companion sees the device if the port is its own.
    fn pass(&mut self, n: usize, cx: &mut Cx) {
        let p = &self.s.ports[n];
        let levels = if p.control & port::OWNER != 0 { p.levels } else { 0 };
        for bit in 0..LINES {
            cx.set(TO + n as u16 * LINES + bit, levels >> bit & 1 != 0);
        }
    }
    /// A port goes to the companion, or comes back.
    fn own(&mut self, n: usize, other: bool, cx: &mut Cx) {
        let other = other && self.s.ports[n].companion;
        if (self.s.ports[n].control & port::OWNER != 0) == other {
            return;
        }
        if other {
            self.disconnect(n, cx);
            self.s.ports[n].control = self.s.ports[n].control & !port::CONNECT_CHANGE | port::OWNER;
            self.pass(n, cx);
        } else {
            self.s.ports[n].control &= !port::OWNER;
            self.pass(n, cx);
            self.connect(n, cx);
        }
    }
    fn connect(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        if p.levels & THERE != 0 {
            p.control |= port::CONNECTED | port::CONNECT_CHANGE;
            self.tell(sts::PORT, cx);
        }
    }
    fn disconnect(&mut self, n: usize, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        if p.control & port::CONNECTED == 0 {
            return;
        }
        p.control = p.control & !(port::CONNECTED | port::SUSPENDED | port::RESUME) | port::CONNECT_CHANGE;
        if p.control & port::ENABLED != 0 {
            p.control = p.control & !port::ENABLED | port::ENABLE_CHANGE;
        }
        self.lost(n as u8, 0, cx);
        self.tell(sts::PORT, cx);
    }
    fn set_port(&mut self, n: usize, v: u32, cx: &mut Cx) {
        let p = &mut self.s.ports[n];
        p.control &= !(v & port::CLEARS);
        p.control = p.control & !port::KEPT | v & port::KEPT;
        if p.companion && (v ^ p.control) & port::OWNER != 0 {
            self.own(n, v & port::OWNER != 0, cx);
        }
        let p = &mut self.s.ports[n];
        if p.control & port::OWNER != 0 {
            return;
        }
        if v & port::ENABLED == 0 {
            p.control &= !port::ENABLED;
        }
        let is_high = p.levels & THERE != 0 && p.levels & Speed::High.bit() != 0;
        if v & port::RESET != 0 {
            p.control = p.control & !(port::ENABLED | port::SUSPENDED | port::RESUME) | port::RESET;
        } else if p.control & port::RESET != 0 {
            p.control &= !port::RESET;
            if is_high {
                p.control |= port::ENABLED;
                self.lost(n as u8, 0, cx);
                let number = self.number();
                self.say((n as u8, 0), Order::Reset(Speed::High, number), cx);
            }
        }
        let p = &mut self.s.ports[n];
        if v & port::SUSPENDED != 0 && p.control & port::ENABLED != 0 {
            p.control |= port::SUSPENDED;
        }
        if p.control & port::SUSPENDED != 0 {
            if v & port::RESUME != 0 {
                p.control |= port::RESUME;
            } else if p.control & port::RESUME != 0 {
                p.control &= !(port::RESUME | port::SUSPENDED);
            }
        }
    }

    fn set_command(&mut self, v: u32, cx: &mut Cx) {
        if v & cmd::RESET != 0 {
            return self.begin_again(cx);
        }
        let had = self.s.command;
        if (v ^ had) & cmd::SIZE != 0 {
            cx.tell(Tell::Said(format!("attempt to set frame list size -- value {}", v & cmd::SIZE).into()));
        }
        self.s.command = v & 0xff_08b1 | had & (cmd::SIZE | cmd::BELL) | v & cmd::BELL;
        let runs = v & cmd::RUN != 0;
        if runs && self.s.status & sts::HALTED != 0 {
            self.s.status &= !sts::HALTED;
            self.s.ends = Some(cx.now().after(FRAME));
        }
        for (on, shown) in [(cmd::FRAMES, sts::FRAMES), (cmd::LIST, sts::LIST)] {
            if runs && v & on != 0 {
                self.s.status |= shown;
            } else {
                self.take_back(|a| a.frame.is_some() == (on == cmd::FRAMES), cx);
            }
        }
        if v & cmd::BELL != 0 && !self.s.rang {
            self.s.rang = true;
            // Those that are in the list stay.
            let list = if v & cmd::LIST != 0 && runs { self.around(cx).unwrap_or_default() } else { vec![] };
            self.take_back(|a| a.frame.is_none() && !list.contains(&a.at), cx);
        }
        self.settle(cx);
        self.begin(cx);
    }
    /// All is as at the beginning, once no device has anything of the guest.
    fn begin_again(&mut self, cx: &mut Cx) {
        self.s.command |= cmd::RESET;
        self.s.resetting = true;
        self.take_back(|_| true, cx);
        self.settle(cx);
    }
    /// The lists of the guest are as they cannot be.
    fn fault(&mut self, cx: &mut Cx) {
        cx.tell(Tell::Said("processing error - resetting ehci HC".into()));
        self.begin_again(cx);
    }

    fn take_back(&mut self, which: impl Fn(&Asked) -> bool, cx: &mut Cx) {
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.s.asked).into_iter().partition(which);
        self.s.asked = stay;
        for a in gone.iter().filter(|a| a.answer.is_none()) {
            self.s.leaving.push((a.number, (a.port, a.route)));
            self.say((a.port, a.route), Order::Cancel(a.number), cx);
        }
    }
    /// What waited until the devices had let go of what was taken back.
    fn settle(&mut self, cx: &mut Cx) {
        if !self.s.leaving.is_empty() {
            return;
        }
        if self.s.resetting {
            let had = std::mem::take(&mut self.s.ports);
            self.s = new_state(self.s.next);
            for (n, p) in had.into_iter().enumerate() {
                (self.s.ports[n].levels, self.s.ports[n].companion) = (p.levels, p.companion);
                if p.companion {
                    self.s.ports[n].control |= port::OWNER;
                } else {
                    self.connect(n, cx);
                }
            }
            return self.resume(cx);
        }
        let runs = self.s.command & cmd::RUN != 0;
        for (on, shown) in [(cmd::FRAMES, sts::FRAMES), (cmd::LIST, sts::LIST)] {
            if !runs || self.s.command & on == 0 {
                self.s.status &= !shown;
            }
        }
        if !runs && self.s.status & sts::HALTED == 0 {
            // The index stays where it was.
            self.s.index = (self.s.index + self.late(cx).saturating_mul(8)) & 0x3ff8;
            self.s.status |= sts::HALTED;
            self.s.ends = None;
            self.wake(cx);
        }
        if self.s.rang {
            self.s.rang = false;
            self.s.command &= !cmd::BELL;
            self.tell(sts::BELL, cx);
        }
    }

    fn lost(&mut self, port: u8, route: u32, cx: &mut Cx) {
        let is = |p: u8, r: u32| p == port && places::is_behind(r, route);
        // The guest is told when its lists are looked at again: nobody is there.
        for a in self.s.asked.iter().filter(|a| a.answer.is_none() && is(a.port, a.route)).map(|a| (a.number, (a.port, a.route))).collect::<Vec<_>>() {
            self.say(a.1, Order::Cancel(a.0), cx);
        }
        self.s.asked.retain(|a| !is(a.port, a.route));
        self.s.leaving.retain(|l| !is(l.1.0, l.1.1));
        places::lose(&mut self.s.places, port, route);
        self.settle(cx);
        self.begin(cx);
    }
    fn heard(&mut self, port: u8, route: u32, said: Said, cx: &mut Cx) {
        match said {
            Said::Address(address) => places::set(&mut self.s.places, address, port, route),
            Said::Gone => self.lost(port, route, cx),
            Said::Bytes { number, bytes, len } => {
                if let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none())
                    && a.bytes.len() + usize::from(len) <= lists::BACK
                {
                    a.bytes.extend(&bytes[..len.into()]);
                }
            }
            Said::Over(number) => self.left(number, cx),
            Said::Done { number, status, len } => {
                if let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none()) {
                    (a.answer, a.len) = (Some(status), len);
                    let (at, frame) = (a.at, a.frame);
                    match frame {
                        Some(frame) => self.frame(frame, cx),
                        None => self.queue(at, None, cx),
                    }
                    self.wake(cx);
                } else {
                    self.left(number, cx);
                }
            }
            Said::Ready { way, end, wakes, .. } => {
                let mut again = vec![];
                let end = u32::from(end) | u32::from(way == Way::In) << 4;
                self.s.asked.retain(|a| {
                    let is = (a.port, a.route) == (port, route) && a.answer == Some(Status::Nothing) && a.end >> 8 == end;
                    if is {
                        again.push((a.at, a.frame));
                    }
                    !is
                });
                for (at, _) in again.iter().filter(|a| a.1.is_none()) {
                    self.queue(*at, None, cx);
                }
                if !again.is_empty() {
                    self.begin(cx);
                }
                let p = &mut self.s.ports[usize::from(port)];
                if wakes && p.control & (port::SUSPENDED | port::RESUME) == port::SUSPENDED {
                    p.control |= port::RESUME;
                    self.tell(sts::PORT, cx);
                }
            }
        }
    }
    fn left(&mut self, number: u32, cx: &mut Cx) {
        let had = self.s.leaving.len();
        self.s.leaving.retain(|l| l.0 != number);
        if self.s.leaving.len() != had {
            self.settle(cx);
        }
    }
}
