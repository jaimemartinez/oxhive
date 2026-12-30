// Spec: docs/engine-specs/usb-ohci.md
// Public: OpenHCI, Open Host Controller Interface Specification for USB, release 1.0a, Compaq, Microsoft and National Semiconductor, September 1999
//! The controller of USB 1 of other makers: `pci-ohci`.
//!
//! The guest puts an end aside, waits for the next frame, and has its memory again. So no device writes in it: its bytes come here with its answer, and they go to memory if the guest still has them in its lists.
use crate::places::{self, Place as Where};
use crate::wire::{self, LINES, Order, Packet, Piece, Said, Speed, Status, THERE, Way};
use oxhive_engine_base::{Area, Kind, Ns, Opt, Options, Place, Refused, Reset, Size, Tell, state};
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Ohci>>();

/// As many as its registers have room for.
const MOST_PORTS: u16 = 15;
/// Ends of one list, and transfers of one end in a turn.
const ENDS: usize = 32;
const TURNS: u32 = 33;
/// So many bytes has a transfer at most.
const BACK: u32 = 8192;
const ASKED: usize = 128;
/// Frames that nobody sees and after which a packet is forgotten: the lists of the frames are 32.
const VALID: u8 = 40;
/// After so many frames without anything it looks each `SLOW`.
const QUIET: u8 = 8;
const SLOW: u64 = 4;
/// How many frames it makes up for if it comes late.
const LATE: u64 = 128;
const FRAME: u64 = Ns::SECOND / 1000;
const TIMER: u16 = 0;

state! {
    pub struct Port: "ohci-port", version 1 {
        levels: u8,
        control: u32,
    }
}
state! {
    /// A packet that a device has, or that has its answer.
    pub struct Asked: "ohci-packet", version 1 {
        number: u32,
        /// The end and its transfer.
        end: u32,
        block: u32,
        port: u8,
        route: u32,
        list: u8,
        frame: u16,
        timed: bool,
        number_of_end: u8,
        is_in: bool,
        valid: u8,
        answer: Option<Status>,
        len: u32,
        bytes: Vec<u8>,
    }
}
state! {
    pub struct OhciState: "ohci", version 1 {
        ports: Vec<Port>,
        control: u32,
        command: u32,
        status: u32,
        interrupts: u32,
        area: u32,
        /// The heads and the current ones of the control list and of the other one.
        lists: [u32; 4],
        done: u32,
        /// So many frames until the guest is told of what is done; 7 if there is no hurry.
        wait: u8,
        interval: u32,
        toggle: bool,
        frame: u16,
        periodic: u32,
        low_speed: u32,
        root: u32,
        /// Those of the PXA27x.
        more: [u32; 4],
        ends: Option<Ns>,
        quiet: u8,
        places: Vec<Where>,
        asked: Vec<Asked>,
        next: u32,
    }
}

mod ctl {
    pub const PERIODIC: u32 = 1 << 2;
    pub const TIMED: u32 = 1 << 3;
    pub const CONTROL: u32 = 1 << 4;
    pub const BULK: u32 = 1 << 5;
    pub const STATE: u32 = 3 << 6;
    pub const RESUMES: u32 = 1 << 6;
    pub const RUNS: u32 = 2 << 6;
    pub const SLEEPS: u32 = 3 << 6;
    pub const ROUTE: u32 = 1 << 8;
}
mod sts {
    pub const DONE: u32 = 1 << 1;
    pub const FRAME: u32 = 1 << 2;
    pub const RESUME: u32 = 1 << 3;
    pub const LOST: u32 = 1 << 4;
    pub const TURNED: u32 = 1 << 5;
    pub const HUB: u32 = 1 << 6;
    pub const ALL: u32 = 0x4000_007f;
    pub const MASTER: u32 = 1 << 31;
}
mod port {
    pub const CONNECTED: u32 = 1;
    pub const ENABLED: u32 = 1 << 1;
    pub const SUSPENDED: u32 = 1 << 2;
    pub const RESET: u32 = 1 << 4;
    pub const POWER: u32 = 1 << 8;
    pub const LOW: u32 = 1 << 9;
    pub const CONNECT_CHANGE: u32 = 1 << 16;
    pub const ENABLE_CHANGE: u32 = 1 << 17;
    pub const SUSPEND_CHANGE: u32 = 1 << 18;
    pub const RESET_CHANGE: u32 = 1 << 20;
    pub const CHANGES: u32 = 0x1f << 16;
}
/// How a transfer ended, as the guest reads it.
mod code {
    pub const STALL: u32 = 4;
    pub const NOBODY: u32 = 5;
    pub const WRONG: u32 = 7;
    pub const OVER: u32 = 8;
    pub const UNDER: u32 = 9;
}

#[derive(Clone, Debug)]
pub struct Setup {
    ports: u16,
}
pub struct Ohci {
    setup: Setup,
    s: OhciState,
}

fn new_state(ports: u16, next: u32) -> OhciState {
    OhciState {
        ports: vec![Port { levels: 0, control: port::POWER }; ports.into()],
        control: 0,
        command: 0,
        status: 0,
        interrupts: sts::MASTER,
        area: 0,
        lists: [0; 4],
        done: 0,
        wait: 7,
        interval: 0x2778_2edf,
        toggle: false,
        frame: 0,
        periodic: 0,
        low_speed: 0x628,
        root: 0,
        more: [0; 4],
        ends: None,
        quiet: 0,
        places: vec![],
        asked: vec![],
        next,
    }
}

impl Function for Ohci {
    const NAME: &'static str = "pci-ohci";
    type Setup = Setup;
    type State = OhciState;
    const OPTIONS: &'static [Opt] = &[Opt { name: "num-ports", kind: "number", about: "its ports, up to 15 (3)" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let ports = o.fitting("num-ports")?.unwrap_or(3u16);
        if ports > MOST_PORTS {
            return Err(Refused::new(format!("OHCI num-ports={ports} is too big (limit is {MOST_PORTS} ports)")));
        }
        Ok(Setup { ports })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = new_state(setup.ports, 0);
        Ok(Ohci { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let n = self.setup.ports;
        let [enters, leaves] = wire::ports(n, 0, 0);
        About {
            vendor: 0x106b,
            device: 0x003f,
            class: 0x0c_03_10,
            pin: Some(0),
            bars: vec![Bar::new(0, Wide::Memory, Area::new("ohci", 0x100).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four))],
            lines_in: vec![enters],
            lines_out: vec![leaves, wire::companion(n)],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut OhciState {
        &mut self.s
    }
    fn check(&self, s: &OhciState) -> Result<(), Refused> {
        let ports = self.setup.ports.into();
        let wrong = |a: &Asked| usize::from(a.port) >= ports || a.bytes.len() > BACK as usize || a.list > 2;
        if s.ports.len() != ports || s.places.len() > places::MOST || s.places.iter().any(|p| usize::from(p.port) >= ports) || s.asked.len() > ASKED || s.asked.iter().any(wrong) || s.wait > 7 {
            return Err(Refused::new("it is as it cannot be"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.set(self.setup.ports, true);
        self.pin(cx);
        self.wake(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.forget(|_| true, cx);
        self.s = new_state(self.setup.ports, self.s.next);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let s = &self.s;
        let ports = 0x54 + 4 * u64::from(self.setup.ports);
        let v = match place.at {
            0x00 => 0x10,
            0x04 => s.control,
            0x08 => s.command,
            0x0c => s.status,
            0x10 | 0x14 => s.interrupts,
            0x18 => s.area,
            0x1c => 0,
            0x20..0x30 => s.lists[(place.at as usize - 0x20) / 4],
            0x30 => s.done,
            0x34 => s.interval,
            0x38 => self.remaining(cx),
            0x3c => s.frame.wrapping_add(self.late(cx) as u16).into(),
            0x40 => s.periodic,
            0x44 => s.low_speed,
            0x48 => 0x200 | u32::from(self.setup.ports),
            0x4c => 0,
            0x50 => s.root,
            at if (0x54..ports).contains(&at) => s.ports[(at as usize - 0x54) / 4].control,
            at @ 0x60..0x70 => s.more[(at as usize - 0x60) / 4],
            _ => u32::MAX,
        };
        v.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let v = value as u32;
        let ports = 0x54 + 4 * u64::from(self.setup.ports);
        match place.at {
            0x04 => self.set_control(v, cx),
            0x08 => {
                self.s.command |= v & 0xf;
                if v & 1 != 0 {
                    self.begin_again(cx);
                }
            }
            0x0c => self.s.status &= !v,
            0x10 => self.s.interrupts |= v & (sts::ALL | sts::MASTER),
            0x14 => self.s.interrupts &= !v,
            0x18 => self.s.area = v & !0xff,
            0x20..0x30 => self.s.lists[(place.at as usize - 0x20) / 4] = v & !0xf,
            0x34 => {
                self.s.interval = v & 0xffff_3fff;
                self.s.toggle = v >> 31 != 0;
            }
            0x40 => self.s.periodic = v & 0xffff,
            0x44 => self.s.low_speed = v & 0xffff,
            0x50 => {
                if v & 1 << 31 != 0 {
                    self.s.root &= !(1 << 15);
                }
                self.s.root |= v & 1 << 15;
            }
            at if (0x54..ports).contains(&at) => self.set_port((at as usize - 0x54) / 4, v, cx),
            0x60 => self.s.more[0] &= !v,
            0x64 => {
                self.s.more[1] = v & !1;
                if v & 1 != 0 {
                    let more = [self.s.more[0], 0, self.s.more[2], self.s.more[3]];
                    self.begin_again(cx);
                    (self.s.control, self.s.more) = (0, more);
                }
            }
            0x68 | 0x6c => self.s.more[(place.at as usize - 0x60) / 4] = v,
            _ => {}
        }
        self.pin(cx);
        // Whatever the guest wants, it is soon.
        self.begin(cx);
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (n, bit) = (usize::from(line / LINES), 1u8 << (line % LINES));
        let Some(p) = self.s.ports.get_mut(n) else { return };
        if (p.levels & bit != 0) == high {
            return;
        }
        p.levels ^= bit;
        if bit != THERE {
            return;
        }
        if high {
            if !self.connect(n) {
                return;
            }
            if self.s.control & ctl::STATE == ctl::SLEEPS {
                self.s.status |= sts::RESUME;
            }
        } else {
            if p.control & port::CONNECTED == 0 {
                return;
            }
            p.control = p.control & !(port::CONNECTED | port::LOW | port::SUSPENDED) | port::CONNECT_CHANGE;
            if p.control & port::ENABLED != 0 {
                p.control = p.control & !port::ENABLED | port::ENABLE_CHANGE;
            }
            self.lost(n as u8, 0);
        }
        self.s.status |= sts::HUB;
        self.pin(cx);
        self.begin(cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let (n, route) = ((line / LINES) as u8, wire::route(at));
        if usize::from(n) >= self.s.ports.len() {
            return;
        }
        match Said::read(at, data) {
            Some(Said::Address(address)) => places::set(&mut self.s.places, address, n, route),
            Some(Said::Gone) => self.lost(n, route),
            Some(Said::Bytes { number, bytes, len }) => {
                if let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none())
                    && a.bytes.len() + usize::from(len) <= BACK as usize
                {
                    a.bytes.extend(&bytes[..len.into()]);
                }
            }
            Some(Said::Done { number, status, len }) => {
                let Some(a) = self.s.asked.iter_mut().find(|a| a.number == number && a.answer.is_none()) else { return };
                (a.answer, a.len) = (Some(status), len);
                let (list, frame) = (a.list, a.frame);
                // Its list goes on from there.
                self.list(list, frame, cx);
                self.begin(cx);
            }
            Some(Said::Ready { way, end, wakes, .. }) => {
                let had = self.s.asked.len();
                self.s.asked.retain(|a| (a.port, a.route, a.number_of_end, a.is_in) != (n, route, end, way == Way::In) || a.answer != Some(Status::Nothing));
                if self.s.asked.len() != had {
                    self.begin(cx);
                }
                let p = &mut self.s.ports[usize::from(n)];
                if wakes && p.control & port::SUSPENDED != 0 {
                    p.control = p.control & !port::SUSPENDED | port::SUSPEND_CHANGE;
                    self.s.status |= sts::HUB;
                }
                if wakes && self.s.control & ctl::STATE == ctl::SLEEPS {
                    // It is told only of this, and not of the port too.
                    self.s.status = self.s.status & !sts::HUB | sts::RESUME;
                    self.s.control = self.s.control & !ctl::STATE | ctl::RESUMES;
                }
                self.pin(cx);
            }
            Some(Said::Over(_)) | None => {}
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        let late = self.late(cx);
        let Some(ends) = self.s.ends.filter(|_| late != 0) else { return self.wake(cx) };
        let lost = late.saturating_sub(LATE);
        self.s.ends = Some(ends.after(late.saturating_mul(FRAME)));
        self.s.quiet = self.s.quiet.saturating_add(1);
        if lost != 0 {
            self.count(lost);
        }
        for _ in lost..late {
            if self.s.ends.is_none() {
                break;
            }
            self.one_frame(cx);
        }
        self.pin(cx);
        self.wake(cx);
    }
}

impl Ohci {
    fn pin(&mut self, cx: &mut Cx) {
        let s = &self.s;
        cx.pin(s.interrupts & sts::MASTER != 0 && s.status & s.interrupts & sts::ALL != 0);
    }
    fn wake(&mut self, cx: &mut Cx) {
        let is_slow = self.s.quiet > QUIET && self.s.interrupts & (sts::FRAME | sts::TURNED) == 0 && self.s.wait == 7;
        let more = if is_slow { (SLOW - 1) * FRAME } else { 0 };
        cx.wake(TIMER, self.s.ends.map(|e| e.after(more)));
    }
    fn begin(&mut self, cx: &mut Cx) {
        self.s.quiet = 0;
        self.wake(cx);
    }
    /// How many frames went that have not been counted.
    fn late(&self, cx: &mut Cx) -> u64 {
        let now = cx.now();
        self.s.ends.filter(|e| *e <= now).map_or(0, |e| 1 + now.since(e) / FRAME)
    }
    /// Bits of the wire that are left in this frame.
    fn remaining(&self, cx: &mut Cx) -> u32 {
        let toggle = u32::from(self.s.toggle) << 31;
        let Some(ends) = self.s.ends else { return toggle };
        let now = cx.now();
        let left = if now < ends { ends.since(now) } else { FRAME - now.since(ends) % FRAME };
        let went = FRAME.saturating_sub(left) * 12_000 / FRAME;
        toggle | (self.s.interval & 0x3fff).saturating_sub(went as u32)
    }
    fn count(&mut self, frames: u64) {
        let had = self.s.frame;
        self.s.frame = had.wrapping_add(frames as u16);
        if (had ^ self.s.frame) & 0x8000 != 0 {
            self.s.status |= sts::TURNED;
        }
    }

    fn say(&mut self, port: u8, route: u32, order: Order, cx: &mut Cx) {
        let (at, data) = order.pack(route);
        cx.send(port.into(), at, data);
    }
    fn number(&mut self) -> u32 {
        self.s.next = self.s.next.wrapping_add(1) & 0x7fff_ffff;
        self.s.next
    }
    /// Those packets are of nobody any more. No device has where to write, so nobody waits for them.
    fn forget(&mut self, which: impl Fn(&Asked) -> bool, cx: &mut Cx) {
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.s.asked).into_iter().partition(which);
        self.s.asked = stay;
        for a in gone.iter().filter(|a| a.answer.is_none()) {
            self.say(a.port, a.route, Order::Cancel(a.number), cx);
        }
    }
    /// The guest is told of what was under way when its list is looked at.
    fn lost(&mut self, port: u8, route: u32) {
        for a in self.s.asked.iter_mut().filter(|a| a.port == port && places::is_behind(a.route, route) && a.answer.is_none()) {
            a.answer = Some(Status::Nobody);
        }
        places::lose(&mut self.s.places, port, route);
    }

    fn speed(&self, n: usize) -> Option<Speed> {
        let levels = self.s.ports[n].levels;
        Speed::best(levels & 15, Speed::Low.bit() | Speed::Full.bit()).filter(|_| levels & THERE != 0)
    }
    fn connect(&mut self, n: usize) -> bool {
        let Some(speed) = self.speed(n) else { return false };
        let p = &mut self.s.ports[n];
        p.control = p.control & !port::LOW | port::CONNECTED | port::CONNECT_CHANGE | if speed == Speed::Low { port::LOW } else { 0 };
        true
    }
    fn set_port(&mut self, n: usize, v: u32, cx: &mut Cx) {
        let speed = self.speed(n);
        let p = &mut self.s.ports[n];
        let had = p.control;
        p.control &= !(v & port::CHANGES);
        if v & 1 != 0 {
            p.control &= !port::ENABLED;
        }
        if v & (port::ENABLED | port::SUSPENDED | port::RESET) != 0 {
            match speed.filter(|_| p.control & port::CONNECTED != 0) {
                None => p.control |= port::CONNECT_CHANGE,
                Some(speed) => {
                    p.control |= v & (port::ENABLED | port::SUSPENDED);
                    if v & port::RESET != 0 {
                        p.control = p.control & !port::SUSPENDED | port::ENABLED | port::RESET_CHANGE;
                        self.lost(n as u8, 0);
                        let number = self.number();
                        self.say(n as u8, 0, Order::Reset(speed, number), cx);
                    }
                }
            }
        }
        let p = &mut self.s.ports[n];
        if v & 1 << 3 != 0 && p.control & port::SUSPENDED != 0 {
            p.control = p.control & !port::SUSPENDED | port::SUSPEND_CHANGE;
        }
        if p.control & port::CHANGES & !had != 0 {
            self.s.status |= sts::HUB;
        }
    }
    fn set_control(&mut self, v: u32, cx: &mut Cx) {
        let had = self.s.control;
        self.s.control = v & 0x7ff;
        let now = v & ctl::STATE;
        if had & ctl::STATE != now {
            if now == ctl::RUNS {
                self.s.ends = Some(cx.now().after(FRAME));
            } else {
                self.s.ends = None;
                self.forget(|_| true, cx);
            }
            match now {
                // If not, Linux stays in its handler for ever.
                ctl::SLEEPS => self.s.status &= !sts::FRAME,
                0 => {
                    for n in 0..self.s.ports.len() {
                        self.reset_port(n, cx);
                    }
                }
                _ => {}
            }
        }
        let off = had & !v;
        self.forget(|a| a.list == 0 && off & ctl::CONTROL != 0 || a.list == 1 && off & ctl::BULK != 0, cx);
    }
    fn reset_port(&mut self, n: usize, cx: &mut Cx) {
        if let Some(speed) = self.speed(n) {
            self.lost(n as u8, 0);
            let number = self.number();
            self.say(n as u8, 0, Order::Reset(speed, number), cx);
        }
    }
    /// The guest begins it again. It sleeps after it.
    fn begin_again(&mut self, cx: &mut Cx) {
        self.forget(|_| true, cx);
        let control = self.s.control & ctl::ROUTE | ctl::SLEEPS;
        let levels: Vec<u8> = self.s.ports.iter().map(|p| p.levels).collect();
        self.s = new_state(self.setup.ports, self.s.next);
        self.s.control = control;
        for (n, levels) in levels.into_iter().enumerate() {
            self.s.ports[n].levels = levels;
            self.connect(n);
            self.reset_port(n, cx);
        }
    }
    /// It goes no further until the guest begins it again.
    fn fault(&mut self, why: &str, cx: &mut Cx) {
        cx.tell(Tell::Said(format!("ohci: {why}").into()));
        self.s.status |= sts::LOST;
        self.s.ends = None;
        // It tells its bus too.
        let status = cx.config()[7] | 0x80;
        cx.set_config(7, &[status]);
        self.forget(|_| true, cx);
        self.pin(cx);
        self.wake(cx);
    }

    /// Words of the memory of the guest.
    fn words<const N: usize>(&mut self, at: u32, cx: &mut Cx) -> Option<[u32; N]> {
        let mut words = [0; N];
        for (n, w) in words.iter_mut().enumerate() {
            let mut b = [0; 4];
            if cx.memory().and_then(|m| m.read(u64::from(at) + 4 * n as u64, &mut b)).is_err() {
                self.fault("its lists cannot be read", cx);
                return None;
            }
            *w = u32::from_le_bytes(b);
        }
        Some(words)
    }
    fn set_words(&mut self, at: u32, words: &[u32], cx: &mut Cx) -> bool {
        for (n, w) in words.iter().enumerate() {
            if cx.memory().and_then(|m| m.write(u64::from(at) + 4 * n as u64, &w.to_le_bytes())).is_err() {
                self.fault("its lists cannot be written", cx);
                return false;
            }
        }
        true
    }

    fn one_frame(&mut self, cx: &mut Cx) {
        for a in &mut self.s.asked {
            a.valid = a.valid.saturating_sub(1);
        }
        self.list(2, self.s.frame, cx);
        for n in 0..2 {
            let filled = 2 << n;
            // Of what is done nothing is left there: the guest says when it puts something.
            if self.s.command & filled != 0 && self.is_on(n) && !self.list(n, self.s.frame, cx) {
                self.s.command &= !filled;
            }
        }
        self.forget(|a| a.valid == 0, cx);
        if self.s.ends.is_none() {
            return;
        }
        self.count(1);
        let mut done = 0;
        if self.s.wait == 0 && self.s.status & sts::DONE == 0 && self.s.done != 0 {
            done = self.s.done | u32::from(self.s.status & self.s.interrupts & sts::ALL != 0);
            (self.s.done, self.s.wait) = (0, 7);
            self.s.status |= sts::DONE;
        }
        if self.s.wait != 0 && self.s.wait != 7 {
            self.s.wait -= 1;
        }
        self.s.status |= sts::FRAME;
        self.s.toggle = self.s.interval >> 31 != 0;
        let area = self.s.area;
        if self.set_words(area + 0x80, &[self.s.frame.into()], cx) && done != 0 {
            self.set_words(area + 0x84, &[done], cx);
        }
    }

    fn is_on(&self, list: u8) -> bool {
        let bit = [ctl::CONTROL, ctl::BULK, ctl::PERIODIC][usize::from(list.min(2))];
        self.s.ends.is_some() && self.s.control & bit != 0
    }
    /// Goes along a list: 0 is that of control, 1 the other one and 2 that of a frame. False if there was nothing in it.
    fn list(&mut self, list: u8, frame: u16, cx: &mut Cx) -> bool {
        if !self.is_on(list) {
            return false;
        }
        let mut at = if list < 2 {
            self.s.lists[usize::from(list) * 2]
        } else {
            let Some([first]) = self.words::<1>(self.s.area + 4 * u32::from(frame & 31), cx) else { return false };
            first & !15
        };
        let mut is_busy = false;
        for _ in 0..ENDS {
            if at == 0 {
                return is_busy;
            }
            is_busy |= self.end(at, list, frame, cx);
            if self.s.ends.is_none() {
                return false;
            }
            let Some([next]) = self.words::<1>(at.wrapping_add(12), cx) else { return false };
            at = next & !15;
        }
        if at != 0 {
            self.fault("Too many endpoint descriptors in loop", cx);
        }
        is_busy
    }

    /// Does what it can of one end. False if it has nothing.
    fn end(&mut self, at: u32, list: u8, frame: u16, cx: &mut Cx) -> bool {
        for _ in 0..TURNS {
            let Some(e) = self.words::<4>(at, cx) else { return false };
            let block = e[2] & !15;
            // Halted, put aside, or nothing in it.
            if e[2] & 1 != 0 || e[0] & 1 << 14 != 0 || block == e[1] & !15 {
                self.forget(|a| a.end == at, cx);
                return false;
            }
            if e[0] & 1 << 15 != 0 {
                if list != 2 || self.s.control & ctl::TIMED == 0 {
                    return false;
                }
                if !self.timed(at, &e, frame, cx) {
                    return true;
                }
            } else if !self.transfer(at, &e, list, frame, cx) {
                return true;
            }
        }
        true
    }

    /// Where the bytes of a transfer are: in two pages at most. `None` if it ends before it begins.
    fn places(from: u32, to: u32) -> Option<Vec<(u64, u32)>> {
        if from == 0 {
            return Some(vec![]);
        }
        if from & !0xfff == to & !0xfff {
            return Some(vec![(from.into(), to.checked_sub(from)? + 1)]);
        }
        Some(vec![(from.into(), 4096 - (from & 0xfff)), ((to & !0xfff).into(), (to & 0xfff) + 1)])
    }
    fn device(&self, address: u32) -> Option<(u8, u32)> {
        places::find(&self.s.places, address as u8 & 0x7f).filter(|w| self.s.ports[usize::from(w.0)].control & (port::ENABLED | port::SUSPENDED) == port::ENABLED)
    }
    /// The transfer that was asked for the end that is at `at`, with its answer if it has it.
    fn had(&mut self, at: u32, block: u32, cx: &mut Cx) -> Option<Option<Asked>> {
        self.forget(|a| a.end == at && a.block != block, cx);
        let n = self.s.asked.iter().position(|a| a.end == at)?;
        self.s.asked[n].valid = VALID;
        match self.s.asked[n].answer {
            None | Some(Status::Nothing) => Some(None),
            Some(_) => Some(Some(self.s.asked.remove(n))),
        }
    }
    fn send(&mut self, asked: Asked, way: Way, places: Vec<(u64, u32)>, cx: &mut Cx) {
        let (port, route, end, number, timed) = (asked.port, asked.route, asked.number_of_end, asked.number, asked.timed);
        self.s.quiet = 0;
        self.s.asked.push(asked);
        let len = places.iter().map(|p| p.1).sum();
        if way == Way::In && len != 0 {
            self.say(port, route, Order::Piece(Piece::Back { len }), cx);
        } else {
            for (at, len) in places.into_iter().filter(|p| p.1 != 0) {
                self.say(port, route, Order::Piece(Piece::Memory { at, len }), cx);
            }
        }
        self.say(port, route, Order::Packet(Packet { way, end, stream: 0, whole: false, timed, number }), cx);
    }
    fn put(&mut self, places: &[(u64, u32)], mut bytes: &[u8], cx: &mut Cx) -> bool {
        for (at, len) in places {
            let (now, rest) = bytes.split_at(bytes.len().min(*len as usize));
            if cx.memory().and_then(|m| m.write(*at, now)).is_err() {
                self.fault("the bytes of a transfer have nowhere to go", cx);
                return false;
            }
            bytes = rest;
        }
        true
    }
    /// A transfer goes to those that are done, and its end has the next one.
    fn retire(&mut self, at: u32, head: u32, block: u32, words: &[u32], wait: u8, cx: &mut Cx) -> bool {
        let mut words = words.to_vec();
        let next = std::mem::replace(&mut words[2], self.s.done);
        if !self.set_words(block, &words, cx) || !self.set_words(at.wrapping_add(8), &[next & !15 | head & 3], cx) {
            return false;
        }
        self.s.done = block;
        self.s.wait = self.s.wait.min(wait);
        true
    }

    /// The first transfer of an end. True if the next one may go too.
    fn transfer(&mut self, at: u32, e: &[u32; 4], list: u8, frame: u16, cx: &mut Cx) -> bool {
        let block = e[2] & !15;
        if block == 0 {
            self.fault("a transfer that is nowhere", cx);
            return false;
        }
        let Some(mut t) = self.words::<4>(block, cx) else { return false };
        let number_of_end = (e[0] >> 7 & 15) as u8;
        let way = match (e[0] >> 11 & 3, t[0] >> 19 & 3) {
            (1, _) | (0 | 3, 1) => Way::Out,
            (2, _) | (0 | 3, 2) => Way::In,
            (_, 0) if number_of_end == 0 => Way::Setup,
            _ => {
                self.fault("a transfer that goes nowhere", cx);
                return false;
            }
        };
        let most = e[0] >> 16 & 0x7ff;
        let Some(places) = Self::places(t[1], t[3]).filter(|p| most != 0 || way == Way::In || p.is_empty()) else {
            self.fault("a transfer that cannot be", cx);
            return false;
        };
        let len: u32 = places.iter().map(|p| p.1).sum();
        let a = match self.had(at, block, cx) {
            Some(None) => return false,
            Some(Some(a)) => a,
            None => {
                let Some((port, route)) = self.device(e[0]).filter(|_| self.s.asked.len() < ASKED) else { return false };
                let number = self.number();
                let asked = Asked { number, end: at, block, port, route, list, frame, timed: false, number_of_end, is_in: way == Way::In, valid: VALID, answer: None, len: 0, bytes: vec![] };
                self.send(asked, way, places, cx);
                return false;
            }
        };
        let mut head = e[2] & 3;
        let mut wait = (t[0] >> 21 & 7) as u8;
        let failed = match a.answer {
            Some(Status::Good) => {
                let got = if way == Way::In { a.bytes.len().min(len as usize) as u32 } else { len };
                if way == Way::In && !self.put(&places, &a.bytes[..got as usize], cx) {
                    return false;
                }
                // One packet for each piece, and one if it is empty.
                let packets = got.div_ceil(most.max(1)).max(1);
                let toggle = if t[0] & 1 << 25 != 0 { t[0] >> 24 & 1 } else { head >> 1 & 1 } ^ packets & 1;
                head = head & 1 | toggle << 1;
                t[0] = t[0] & !(3 << 24) | (2 | toggle) << 24;
                if got == len {
                    t[1] = 0;
                    None
                } else {
                    let first = places.first().map_or(0, |p| p.1);
                    t[1] = if got < first { t[1] + got } else { (t[3] & !0xfff) + (got - first) };
                    (t[0] & 1 << 18 == 0).then_some(code::UNDER)
                }
            }
            Some(Status::Stall) => Some(code::STALL),
            Some(Status::Babble) => Some(code::OVER),
            Some(Status::Nobody) => Some(code::NOBODY),
            _ => Some(code::WRONG),
        };
        t[0] &= !(0x3f << 26);
        if let Some(why) = failed {
            t[0] |= why << 28 | if why == code::WRONG { 3 << 26 } else { 0 };
            head |= 1;
            if why != code::UNDER {
                wait = 0;
            }
        }
        self.retire(at, head, block, &t, wait, cx) && failed.is_none()
    }

    /// The first transfer of an end that goes by the clock. True if the next one is to be looked at too.
    fn timed(&mut self, at: u32, e: &[u32; 4], frame: u16, cx: &mut Cx) -> bool {
        let block = e[2] & !15;
        if block == 0 {
            self.fault("a transfer that is nowhere", cx);
            return false;
        }
        let Some(mut t) = self.words::<8>(block, cx) else { return false };
        let is_in = match e[0] >> 11 & 3 {
            1 => false,
            2 => true,
            _ => return false,
        };
        let which = frame.wrapping_sub(t[0] as u16) as i16;
        let count = (t[0] >> 24 & 7) as i16;
        let wait = (t[0] >> 21 & 7) as u8;
        if which < 0 {
            return false;
        }
        if which > count {
            self.forget(|a| a.end == at, cx);
            t[0] = t[0] & !(15 << 28) | code::OVER << 28;
            return self.retire(at, e[2] & 3, block, &t, wait, cx);
        }
        let which = which as usize;
        let offset = |n: usize| t[4 + n / 2] >> (16 * (n & 1)) & 0xffff;
        let from = offset(which);
        // Those that were done say how they ended.
        if from >> 13 == 0 {
            return false;
        }
        let (first, last) = (t[1] & !0xfff, t[3]);
        let page = |offset: u32| if offset & 0x1000 == 0 { first } else { last & !0xfff } | offset & 0xfff;
        let start = page(from);
        let end = if which < count as usize {
            let next = offset(which + 1);
            if next >> 13 == 0 || next & 0x1fff < from & 0x1fff {
                return false;
            }
            if next & 0x1fff == from & 0x1fff { None } else { Some(page((next & 0x1fff) - 1)) }
        } else {
            Some(last)
        };
        if first == 0 || last == 0 {
            return false;
        }
        let Some(places) = end.map_or(Some(vec![]), |end| Self::places(start, end)) else { return false };
        let len: u32 = places.iter().map(|p| p.1).sum();
        let (how, size) = match self.had(at, block, cx) {
            Some(None) if self.s.asked.iter().any(|a| a.end == at && a.answer == Some(Status::Nothing)) => {
                self.forget(|a| a.end == at, cx);
                (code::STALL, 0)
            }
            Some(None) => return false,
            // The answer of a frame that went by is of nobody.
            Some(Some(a)) if a.frame != frame => return true,
            Some(Some(a)) => match a.answer {
                Some(Status::Good) if is_in => {
                    let got = a.bytes.len().min(len as usize);
                    if !self.put(&places, &a.bytes[..got], cx) {
                        return false;
                    }
                    (0, got as u32)
                }
                Some(Status::Good) => (0, 0),
                Some(Status::Babble) => (code::OVER, 0),
                Some(Status::Nobody) => (code::NOBODY, 0),
                _ => (code::STALL, 0),
            },
            None => {
                let Some((port, route)) = self.device(e[0]).filter(|_| self.s.asked.len() < ASKED) else { return false };
                let number = self.number();
                let asked = Asked { number, end: at, block, port, route, list: 2, frame, timed: true, number_of_end: (e[0] >> 7 & 15) as u8, is_in, valid: VALID, answer: None, len: 0, bytes: vec![] };
                self.send(asked, if is_in { Way::In } else { Way::Out }, places, cx);
                return false;
            }
        };
        let shift = 16 * (which & 1);
        let word = &mut t[4 + which / 2];
        *word = *word & !(0xffff << shift) | (how << 12 | size & 0x7ff) << shift;
        if which == count as usize {
            t[0] &= !(15 << 28);
            return self.retire(at, e[2] & 3, block, &t, wait, cx) && self.s.ends.is_some();
        }
        self.set_words(block.wrapping_add(16 + 4 * (which as u32 / 2)), &[t[4 + which / 2]], cx);
        false
    }
}
