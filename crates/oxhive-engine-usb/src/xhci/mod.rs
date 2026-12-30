// Spec: docs/engine-specs/usb-xhci.md
// Public: eXtensible Host Controller Interface for Universal Serial Bus, revision 1.0, Intel, May 2010
//! The controller of USB that serves all speeds: `qemu-xhci`, and `nec-usb-xhci`, that imitates a chip of NEC.
//!
//! What a device does comes later, by a message: nothing here waits for it. A transfer that its device has nothing for stays there, without a timer, until the device says that it has something. So a machine whose guest waits for
//! a tablet is as quiet as one without it.
//!
//! What the guest takes back (it stops an end, or the whole controller) is over only when its device says that it does nothing more with the memory of the guest: until then the command has no answer.
use crate::several::Several;
use crate::wire::{self, LINES, Order, Said, Speed, THERE};
use oxhive_engine_base::{Area, Kind, Ns, Opt, Options, Place, Refused, Reset, Size, state};
use oxhive_engine_pci::{About, Bar, Cap, Cx, Function, Link, Messages, Pci, Seat, Wide};

mod commands;
#[cfg(test)]
mod tests;
mod transfers;

pub static KIND: Kind = Kind::of::<Pci<Xhci>>();

state! {
    /// One of those that tell the guest what happened: its registers, and where it writes next.
    pub struct Teller: "xhci-interrupter", version 1 {
        manage: u32,
        /// How often it may interrupt. It is only kept.
        often: u32,
        table_len: u32,
        table: u64,
        /// Up to where the guest has read, and in bit 3 that it is at it.
        read: u64,
        on: bool,
        start: u64,
        len: u32,
        at: u32,
        cycle: bool,
    }
}

state! {
    /// A piece of a ring as it was when it was read. The guest may change it later, and nobody looks again.
    pub struct Block: "xhci-block", version 1 {
        at: u64,
        value: u64,
        status: u32,
        control: u32,
    }
}

state! {
    pub struct Transfer: "xhci-transfer", version 1 {
        number: u32,
        /// Its device has it.
        sent: bool,
        /// Its device had nothing for it, and will say when it has.
        waits: bool,
        /// Not before this microframe.
        when: Option<u64>,
        blocks: Vec<Block>,
        /// The cycle of its first block, and where the ring goes on after it.
        cycle: bool,
        next: (u64, bool),
    }
}

state! {
    pub struct Ring: "xhci-ring", version 1 {
        stream: u16,
        at: u64,
        cycle: bool,
        now: Option<Transfer>,
    }
}

state! {
    /// An end of a device, as the guest configured it.
    pub struct EndOf: "xhci-end", version 1 {
        /// Twice its number, and one more if it goes to the guest.
        id: u8,
        /// As in its context: 1 to 7.
        kind: u8,
        state: u8,
        packet: u16,
        /// In microframes.
        interval: u32,
        /// How many streams are in its table, or 0.
        streams: u32,
        table: u64,
        context: u64,
        /// The microframe of its last one.
        last: Option<u64>,
        rings: Vec<Ring>,
    }
}

state! {
    pub struct SlotOf: "xhci-slot", version 1 {
        on: bool,
        addressed: bool,
        /// The port of the guest, from 1 on, and the way behind it. 0 if it has none yet.
        port: u8,
        route: u32,
        context: u64,
        ends: Vec<EndOf>,
    }
}

state! {
    /// A command that waits for a device.
    pub struct Command: "xhci-command", version 1 {
        block: Block,
        /// The packet whose end it waits for.
        number: Option<u32>,
    }
}

state! {
    /// What a guest can notice of it.
    pub struct XhciState: "xhci", version 1 {
        /// The lines of each port.
        levels: Vec<u8>,
        command: u32,
        status: u32,
        notify: u32,
        config: u32,
        contexts: u64,
        /// As the guest wrote it, and where the ring of commands is.
        ring: u64,
        ring_at: u64,
        ring_cycle: bool,
        commanding: bool,
        /// When microframe 0 was, if it runs.
        started: Option<Ns>,
        ports: Several<u32>,
        tellers: Several<Teller>,
        slots: Several<SlotOf>,
        next: u32,
        doing: Option<Command>,
        /// The packets that were taken back and are not over: number, port, and way.
        leaving: Vec<(u32, (u8, u32))>,
        /// When those have left, it halts, or begins again.
        halting: bool,
        resetting: bool,
        due: Option<Ns>,
        wraps: Option<Ns>,
    }
}

const TELLERS: usize = 16;
const MICROFRAME: u64 = 125_000;
/// The microframes that the guest sees go up to here.
const WRAP: u64 = 1 << 14;

mod cmd {
    pub const RUN: u32 = 1;
    pub const RESET: u32 = 2;
    pub const INTERRUPTS: u32 = 4;
    pub const SAVE: u32 = 1 << 8;
    pub const RESTORE: u32 = 1 << 9;
    pub const WRAPS: u32 = 1 << 10;
    pub const KEPT: u32 = 0xc0f & !RESET;
}
mod sts {
    pub const HALTED: u32 = 1;
    pub const INTERRUPT: u32 = 1 << 3;
    pub const PORT: u32 = 1 << 4;
    pub const RESTORE_FAILED: u32 = 1 << 10;
    pub const FAILED: u32 = 1 << 12;
    /// Those that go off by writing 1.
    pub const CLEARS: u32 = 1 << 2 | INTERRUPT | PORT | RESTORE_FAILED;
}
mod port {
    pub const CONNECTED: u32 = 1;
    pub const ENABLED: u32 = 1 << 1;
    pub const RESET: u32 = 1 << 4;
    pub const LINK: u32 = 15 << 5;
    pub const POWER: u32 = 1 << 9;
    pub const STROBE: u32 = 1 << 16;
    pub const CONNECT_CHANGE: u32 = 1 << 17;
    pub const WARM_CHANGE: u32 = 1 << 19;
    pub const RESET_CHANGE: u32 = 1 << 21;
    pub const LINK_CHANGE: u32 = 1 << 22;
    pub const CHANGES: u32 = 0x7f << 17;
    pub const WAKES: u32 = 7 << 25;
    pub const WARM_RESET: u32 = 1 << 31;

    pub const U0: u32 = 0;
    pub const U3: u32 = 3;
    pub const EMPTY: u32 = 5;
    pub const POLLING: u32 = 7;
    pub const RESUME: u32 = 15;
    pub fn link(n: u32) -> u32 {
        n << 5
    }
}
/// The kinds of the events, and how things end.
mod event {
    pub const TRANSFER: u32 = 32;
    pub const COMMAND: u32 = 33;
    pub const PORT: u32 = 34;
    pub const CONTROLLER: u32 = 37;
    pub const WRAP: u32 = 39;
    pub const NEC: u32 = 48;
}
mod code {
    pub const GOOD: u8 = 1;
    pub const BABBLE: u8 = 3;
    pub const TRANSACTION: u8 = 4;
    pub const BLOCK: u8 = 5;
    pub const STALL: u8 = 6;
    pub const NO_SLOTS: u8 = 9;
    pub const SLOT_OFF: u8 = 11;
    pub const END_OFF: u8 = 12;
    pub const SHORT: u8 = 13;
    pub const UNDERRUN: u8 = 14;
    pub const OVERRUN: u8 = 15;
    pub const STATE: u8 = 19;
    pub const RING_FULL: u8 = 21;
    pub const RING_STOPPED: u8 = 24;
    pub const ABORTED: u8 = 25;
    pub const STOPPED: u8 = 26;
    pub const STREAM: u8 = 34;
}
/// How an end is, in its context.
mod is {
    pub const OFF: u8 = 0;
    pub const RUNNING: u8 = 1;
    pub const HALTED: u8 = 2;
    pub const STOPPED: u8 = 3;
}

const DUE: u16 = 0;
const WRAPS: u16 = 1;

#[derive(Clone, Debug)]
pub struct Setup {
    /// It imitates that of NEC.
    nec: bool,
    /// Ports of USB 2 and of USB 3.
    two: u8,
    three: u8,
    tellers: u16,
    slots: u8,
    streams: bool,
    msi: bool,
    msix: bool,
    /// Without messages all goes to the first of those that tell.
    only_one: bool,
}

/// `NEC`: it imitates that of NEC, for a guest that knows only that one.
pub struct Xhci<const NEC: bool = false> {
    setup: Setup,
    s: XhciState,
}

impl Setup {
    /// How many plugs it has.
    fn plugs(&self) -> u8 {
        self.two.max(self.three)
    }
    fn ports(&self) -> u8 {
        self.two + self.three
    }
    /// The plug of a port of the guest, that begin with 1.
    fn plug(&self, port: u8) -> u16 {
        let n = port.saturating_sub(1);
        u16::from(if n < self.three { n } else { n - self.three })
    }
    /// The port of the guest where what is in a plug is seen at that speed, if there is one.
    fn port(&self, plug: u8, speed: Speed) -> Option<u8> {
        match speed {
            Speed::Super => (plug < self.three).then_some(plug + 1),
            _ => (plug < self.two).then_some(self.three + plug + 1),
        }
    }
}

fn new_state(setup: &Setup, levels: Vec<u8>, next: u32) -> XhciState {
    let teller = Teller { manage: 0, often: 0, table_len: 0, table: 0, read: 0, on: false, start: 0, len: 0, at: 0, cycle: true };
    XhciState {
        levels,
        command: 0,
        status: sts::HALTED,
        notify: 0,
        config: 0,
        contexts: 0,
        ring: 0,
        ring_at: 0,
        ring_cycle: false,
        commanding: false,
        started: None,
        ports: Several::new(setup.ports().into(), port::POWER | port::link(port::EMPTY)),
        tellers: Several::new(TELLERS, teller),
        slots: Several::new(setup.slots.into(), SlotOf { on: false, addressed: false, port: 0, route: 0, context: 0, ends: vec![] }),
        next,
        doing: None,
        leaving: vec![],
        halting: false,
        resetting: false,
        due: None,
        wraps: None,
    }
}

/// The parts of one BAR.
const CAPS: u16 = 0;
const PORTS_AT: u64 = 0x400;
const RUNTIME: u64 = 0x1000 - 0x40;
const BELLS: u64 = 0x2000 - 0x40;

impl<const NEC: bool> Function for Xhci<NEC> {
    const NAME: &'static str = if NEC { "nec-usb-xhci" } else { "qemu-xhci" };
    type Setup = Setup;
    type State = XhciState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "p2", kind: "number", about: "its ports of USB 2, up to 15 (4)" },
        Opt { name: "p3", kind: "number", about: "its ports of USB 3, up to 15 (4)" },
        Opt { name: "streams", kind: "yes", about: "an end may have several rings (on)" },
        Opt { name: "msi", kind: "text", about: "on, off or auto (off; auto as that of NEC)" },
        Opt { name: "msix", kind: "text", about: "on, off or auto (auto)" },
        Opt { name: "conditional-intr-mapping", kind: "yes", about: "without messages all its interrupts are the first one (off)" },
        Opt { name: "intrs", kind: "number", about: "how many interrupts it has, 1 to 16 (16); only as that of NEC" },
        Opt { name: "slots", kind: "number", about: "how many devices it serves, 1 to 64 (64); only as that of NEC" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let ports = |name| Ok::<u8, Refused>(o.fitting::<u32>(name)?.unwrap_or(4).min(15) as u8);
        let messages = |name: &str, usual: bool| match o.text(name) {
            None => Ok(usual),
            Some("on" | "auto") => Ok(true),
            Some("off") => Ok(false),
            Some(other) => Err(Refused::new(format!("{name}={other}: it is on, off or auto"))),
        };
        let upto = |name: &str, most: u64| match o.number(name)? {
            None => Ok(most),
            Some(n) if NEC && (1..=most).contains(&n) => Ok(n),
            Some(n) => Err(Refused::new(format!("{name}={n}: it is 1 to {most}, and only with that of NEC"))),
        };
        let setup = Setup {
            nec: NEC,
            two: ports("p2")?,
            three: ports("p3")?,
            tellers: upto("intrs", TELLERS as u64)? as u16,
            slots: upto("slots", 64)? as u8,
            streams: o.yes("streams")?.unwrap_or(true),
            msi: messages("msi", NEC)?,
            msix: messages("msix", true)?,
            only_one: o.yes("conditional-intr-mapping")?.unwrap_or(false),
        };
        if setup.ports() == 0 {
            return Err(Refused::new("p2=0,p3=0: it has no port"));
        }
        Ok(setup)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = new_state(&setup, vec![0; setup.plugs().into()], 0);
        Ok(Xhci { setup, s })
    }
    fn about(&self, seat: &Seat) -> About {
        let n = self.setup.tellers;
        let mut caps = vec![];
        if self.setup.msi {
            caps.push(Cap::Msi { at: Some(0x70), count: n.next_power_of_two() as u8, wide: true, masks: false });
        }
        if self.setup.msix {
            caps.push(Cap::Msix { at: Some(0x90), count: n, table: (0, 0x3000), pending: (0, 0x3800) });
        }
        let express = seat.link != Link::Pci;
        if express {
            caps.push(Cap::Express { at: Some(0xa0), version: 2, resets: false, link: 0 });
        }
        let parts = vec![
            (0, Area::new("capabilities", 0x40).works(Size::Four, Size::Four)),
            (0x40, Area::new("registers", 0x3000 - 0x40).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Four)),
        ];
        let (vendor, device, revision) = if self.setup.nec { (0x1033, 0x194, 3) } else { (0x1b36, 0xd, 1) };
        let [enters, leaves] = wire::ports(self.setup.plugs().into(), 0, 0);
        About {
            vendor,
            device,
            revision,
            class: 0x0c_03_30,
            pin: Some(0),
            bars: vec![Bar { number: 0, wide: Wide::Memory64, size: 0x4000, parts }],
            caps,
            express,
            lines_in: vec![enters],
            lines_out: vec![leaves],
            begin: vec![(0x60, vec![0x30])],
            mask: vec![(0x60, vec![0])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut XhciState {
        &mut self.s
    }
    fn check(&self, s: &XhciState) -> Result<(), Refused> {
        s.check(&self.setup)
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.pin(cx);
        cx.wake(DUE, self.s.due);
        cx.wake(WRAPS, self.s.wraps);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        // Whoever has a packet of it answers with a number that it does not know any more.
        for (number, way) in self.under_way() {
            self.say(way, Order::Cancel(number), cx);
        }
        self.s = new_state(&self.setup, vec![0; self.setup.plugs().into()], self.s.next);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if place.area == CAPS { self.capability(place.at) } else { self.register(place.at, cx) }.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.area != CAPS {
            self.set_register(place.at, value as u32, cx);
        }
    }
    /// The speeds of a device are said before that it is there.
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (plug, bit) = (line / LINES, 1u8 << (line % LINES));
        let Some(l) = self.s.levels.get_mut(usize::from(plug)) else { return };
        if (*l & bit != 0) == high {
            return;
        }
        *l ^= bit;
        if bit == THERE {
            if high {
                self.connect(plug as u8, cx);
            } else {
                self.disconnect(plug as u8, cx);
            }
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let (plug, bit) = (line / LINES, 1u8 << (line % LINES));
        if bit == THERE
            && let Some(port) = self.connected(plug)
            && let Some(said) = Said::read(at, data)
        {
            self.heard(port, wire::route(at), said, cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        if timer == WRAPS {
            self.event(0, [0, 0, u32::from(code::GOOD) << 24, event::WRAP << 10], cx);
            self.s.wraps = None;
            return self.wrap(cx);
        }
        self.s.due = None;
        self.commands(cx);
        for slot in 0..self.s.slots.len() {
            let Some(s) = self.s.slots.get(slot) else { continue };
            let late: Vec<(u8, u16)> = s.ends.iter().flat_map(|e| e.rings.iter().filter(|r| r.now.as_ref().is_some_and(|t| !t.sent && !t.waits)).map(|r| (e.id, r.stream))).collect();
            for (id, stream) in late {
                self.kick(slot, id, stream, cx);
            }
        }
    }
}

impl XhciState {
    /// Whether one that was made like this can go on from here.
    fn check(&self, setup: &Setup) -> Result<(), Refused> {
        if self.levels.len() != usize::from(setup.plugs()) || self.ports.len() != usize::from(setup.ports()) || self.tellers.len() != TELLERS || self.slots.len() != usize::from(setup.slots) {
            return Err(Refused::new("it has other ports, slots or interrupters"));
        }
        let ring = |r: &Ring| r.now.as_ref().is_some_and(|t| t.blocks.is_empty() || t.blocks.len() > transfers::BLOCKS);
        let end = |e: &EndOf| !(1..=31).contains(&e.id) || !(1..=7).contains(&e.kind) || e.interval == 0 || e.interval > 1 << 15 || e.rings.len() > 257 || e.streams > 256 || e.rings.iter().any(ring);
        let slot = |s: &SlotOf| s.port > setup.ports() || s.route > 0xf_ffff || s.ends.len() > 31 || s.ends.iter().any(end);
        let teller = |t: &Teller| t.on && !(16..=4096).contains(&t.len) || t.at >= t.len.max(1);
        if self.slots.iter().any(slot) || self.tellers.iter().any(teller) || self.leaving.len() > transfers::LEAVING || self.leaving.iter().any(|l| l.1.0 > setup.ports()) {
            return Err(Refused::new("it is as it cannot be"));
        }
        Ok(())
    }
}

impl<const NEC: bool> Xhci<NEC> {
    fn runs(&self) -> bool {
        self.s.command & cmd::RUN != 0 && self.s.started.is_some()
    }
    /// The microframe of now, counted without end.
    fn frame(&self, cx: &mut Cx) -> u64 {
        self.s.started.map_or(0, |s| cx.now().since(s) / MICROFRAME)
    }

    /// Bytes of the memory of the guest as words. If they are not there the guest is told that the controller failed.
    fn words<const N: usize>(&mut self, at: u64, cx: &mut Cx) -> Option<[u32; N]> {
        let mut bytes = [0; 32];
        let bytes = &mut bytes[..(4 * N).min(32)];
        if cx.memory().and_then(|m| m.read(at, bytes)).is_err() {
            self.s.status |= sts::FAILED;
            return None;
        }
        let mut words = [0; N];
        for (w, b) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *w = u32::from_le_bytes(*b);
        }
        Some(words)
    }
    fn set_words(&mut self, at: u64, words: &[u32], cx: &mut Cx) -> bool {
        let mut bytes = [0; 32];
        for (b, w) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            b.copy_from_slice(&w.to_le_bytes());
        }
        let good = cx.memory().and_then(|m| m.write(at, &bytes[..(4 * words.len()).min(32)])).is_ok();
        if !good {
            self.s.status |= sts::FAILED;
        }
        good
    }

    /// Something for the guest: `e` is one block of the ring, without its cycle.
    fn event(&mut self, n: usize, mut e: [u32; 4], cx: &mut Cx) {
        let n = if self.setup.only_one && cx.messages() == Messages::Pin { 0 } else { n };
        let Some(t) = self.s.tellers.get(n).filter(|t| t.on) else { return };
        let (start, len, at, cycle) = (t.start, t.len, t.at, t.cycle);
        let read = (t.read & !15).wrapping_sub(start) / 16;
        if read >= len.into() {
            self.s.status |= sts::FAILED;
            return;
        }
        let read = read as u32;
        let next = (at + 1) % len;
        if next == read {
            // There is no room, and the guest knows it since the last one.
            return;
        }
        if (at + 2) % len == read {
            e = [0, 0, u32::from(code::RING_FULL) << 24, event::CONTROLLER << 10];
        }
        // What says that it is there goes last.
        let to = start.wrapping_add(u64::from(at) * 16);
        if !self.set_words(to, &e[..3], cx) {
            return;
        }
        let last = e[3] | u32::from(cycle);
        if cx.memory().and_then(|m| m.store_u32(to + 12, last)).is_err() {
            self.s.status |= sts::FAILED;
            return;
        }
        if let Some(t) = self.s.tellers.at(n) {
            t.at = next;
            t.cycle ^= next == 0;
        }
        self.interrupt(n, cx);
    }
    /// The guest has something to read there. While it is at it, it is not told.
    fn interrupt(&mut self, n: usize, cx: &mut Cx) {
        let Some(t) = self.s.tellers.at(n) else { return };
        if t.read & 8 != 0 {
            return;
        }
        t.read |= 8;
        t.manage |= 1;
        self.s.status |= sts::INTERRUPT;
        self.deliver(n, cx);
    }
    fn deliver(&mut self, n: usize, cx: &mut Cx) {
        if self.s.command & cmd::INTERRUPTS != 0
            && cx.messages() != Messages::Pin
            && self.s.tellers.get(n).is_some_and(|t| t.manage & 3 == 3)
            && let Some(t) = self.s.tellers.at(n)
        {
            t.manage &= !1;
            cx.message(n as u32);
        }
        self.pin(cx);
    }
    fn pin(&mut self, cx: &mut Cx) {
        let high = self.s.command & cmd::INTERRUPTS != 0 && self.s.tellers.get(0).is_some_and(|t| t.manage & 3 == 3);
        cx.pin(high);
    }

    /// An order for the device at the end of a way.
    fn say(&mut self, (port, route): (u8, u32), order: Order, cx: &mut Cx) {
        let (at, data) = order.pack(route);
        cx.send(self.setup.plug(port), at, data);
    }
    /// Its slot is in it, so that nobody has to look for it.
    fn number(&mut self, slot: usize) -> u32 {
        self.s.next = self.s.next.wrapping_add(1) & 0x3ff_ffff;
        (slot as u32) << 26 | self.s.next
    }

    /// The port in which the device of a plug is seen.
    fn connected(&self, plug: u16) -> Option<u8> {
        let plug = u8::try_from(plug).ok()?;
        [Speed::Super, Speed::High].into_iter().filter_map(|s| self.setup.port(plug, s)).find(|p| self.port(*p) & port::CONNECTED != 0)
    }
    fn port(&self, n: u8) -> u32 {
        self.s.ports.get(usize::from(n).wrapping_sub(1)).copied().unwrap_or(0)
    }
    fn set_port(&mut self, n: u8, value: u32) {
        if let Some(p) = self.s.ports.at(usize::from(n).wrapping_sub(1)) {
            *p = value;
        }
    }
    /// A change that the guest may not know. It is told once.
    fn changed(&mut self, n: u8, change: u32, cx: &mut Cx) {
        let now = self.port(n);
        if now & change == change {
            return;
        }
        self.set_port(n, now | change);
        if self.runs() {
            self.s.status |= sts::PORT;
            self.event(0, [u32::from(n) << 24, 0, u32::from(code::GOOD) << 24, event::PORT << 10], cx);
        }
    }
    fn speeds(&self, plug: u8) -> u8 {
        let of = |ports, speeds| if plug < ports { speeds } else { 0 };
        of(self.setup.two, 7) | of(self.setup.three, 8)
    }
    fn connect(&mut self, plug: u8, cx: &mut Cx) {
        let level = self.s.levels.get(usize::from(plug)).copied().unwrap_or(0);
        let Some(speed) = Speed::best(level & 15, self.speeds(plug)).filter(|_| level & THERE != 0) else { return };
        let Some(n) = self.setup.port(plug, speed) else { return };
        // Those of the standard: full 1, low 2, high 3, super 4.
        let number = [2, 1, 3, 4][speed as usize];
        let how = if speed == Speed::Super { port::ENABLED | port::link(port::U0) } else { port::link(port::POLLING) };
        let kept = self.port(n) & (port::CHANGES | port::WAKES);
        self.set_port(n, kept | port::POWER | port::CONNECTED | how | number << 10);
        self.changed(n, port::CONNECT_CHANGE, cx);
    }
    fn disconnect(&mut self, plug: u8, cx: &mut Cx) {
        let Some(n) = self.connected(plug.into()) else { return };
        let kept = self.port(n) & (port::CHANGES | port::WAKES);
        self.set_port(n, kept | port::POWER | port::link(port::EMPTY));
        self.lost(n, 0, cx);
        self.changed(n, port::CONNECT_CHANGE, cx);
    }
    fn speed_of(&self, n: u8) -> Speed {
        [Speed::Full, Speed::Full, Speed::Low, Speed::High, Speed::Super].get((self.port(n) >> 10 & 15) as usize).copied().unwrap_or(Speed::Full)
    }
    fn write_port(&mut self, n: u8, value: u32, cx: &mut Cx) {
        let warm = value & port::WARM_RESET != 0 && n <= self.setup.three;
        if value & port::RESET != 0 || warm {
            if self.port(n) & port::CONNECTED != 0 {
                let speed = self.speed_of(n);
                let number = self.number(0);
                self.say((n, 0), Order::Reset(speed, number), cx);
                let now = self.port(n) & !port::LINK | port::ENABLED;
                self.set_port(n, now);
                self.changed(n, port::RESET_CHANGE | if warm { port::WARM_CHANGE } else { 0 }, cx);
            }
            return;
        }
        let mut now = self.port(n) & !(value & port::CHANGES);
        now = now & !port::WAKES | value & port::WAKES;
        // Writing 1 where it is enabled turns it off.
        if value & port::ENABLED != 0 {
            now &= !port::ENABLED;
        }
        let was = (now & port::LINK) >> 5;
        let mut moved = false;
        if value & port::STROBE != 0 {
            match (value & port::LINK) >> 5 {
                port::U0 if was != port::U0 && now & port::CONNECTED != 0 => {
                    now &= !port::LINK;
                    moved = true;
                }
                port::U3 if was < port::U3 => now = now & !port::LINK | port::link(port::U3),
                _ => {}
            }
        }
        self.set_port(n, now);
        if moved {
            self.changed(n, port::LINK_CHANGE, cx);
        }
    }

    fn capability(&self, at: u64) -> u32 {
        let (two, three) = (u32::from(self.setup.two), u32::from(self.setup.three));
        match at & !3 {
            0x00 => 0x0100_0040,
            0x04 => u32::from(self.setup.ports()) << 24 | u32::from(self.setup.tellers) << 8 | u32::from(self.setup.slots),
            0x08 => 0xf,
            0x10 => 0x0008_0001 | if self.setup.streams { 0x7000 } else { 0 },
            0x14 => 0x2000,
            0x18 => 0x1000,
            0x20 => 0x0200_0402,
            0x24 | 0x34 => 0x2042_5355,
            0x28 => two << 8 | (three + 1),
            0x30 => 0x0300_0002,
            0x38 => three << 8 | 1,
            _ => 0,
        }
    }
    /// From 0x40 on.
    fn register(&mut self, at: u64, cx: &mut Cx) -> u32 {
        match at {
            0x00 => self.s.command,
            0x04 => self.s.status,
            0x08 => 1,
            0x14 => self.s.notify,
            0x18 => self.s.ring as u32 & !0xe,
            0x1c => (self.s.ring >> 32) as u32,
            0x30 => self.s.contexts as u32,
            0x34 => (self.s.contexts >> 32) as u32,
            0x38 => self.s.config,
            PORTS_AT..RUNTIME => {
                let (n, at) = ((at - PORTS_AT) / 16, (at - PORTS_AT) % 16);
                if at == 0 { self.s.ports.get(n as usize).copied().unwrap_or(0) } else { 0 }
            }
            RUNTIME => (self.frame(cx) % WRAP) as u32,
            _ if (RUNTIME + 0x20..BELLS).contains(&at) => {
                let (n, at) = ((at - RUNTIME - 0x20) / 32, (at - RUNTIME) % 32);
                let Some(t) = self.s.tellers.get(n as usize).filter(|_| n < self.setup.tellers.into()) else { return 0 };
                match at {
                    0x00 => t.manage,
                    0x04 => t.often,
                    0x08 => t.table_len,
                    0x10 => t.table as u32,
                    0x14 => (t.table >> 32) as u32,
                    0x18 => t.read as u32,
                    0x1c => (t.read >> 32) as u32,
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
    fn set_register(&mut self, at: u64, v: u32, cx: &mut Cx) {
        let low = |old: u64| old & !0xffff_ffff | u64::from(v);
        let high = |old: u64| old & 0xffff_ffff | u64::from(v) << 32;
        match at {
            0x00 => self.set_command(v, cx),
            0x04 => self.s.status &= !(v & sts::CLEARS),
            0x14 => self.s.notify = v & 0xffff,
            0x18 => {
                self.s.ring = low(self.s.ring);
                // It is to stop, now or after the command that it is doing, which for the guest is the same.
                if v & 6 != 0 && self.s.commanding {
                    self.s.commanding = false;
                    if let Some(c) = self.s.doing.take() {
                        self.answer_command(&c.block, code::ABORTED, 0, cx);
                    }
                    self.event(0, [0, 0, u32::from(code::RING_STOPPED) << 24, event::COMMAND << 10], cx);
                }
            }
            0x1c => {
                self.s.ring = high(self.s.ring);
                if !self.s.commanding && self.s.ring & 6 == 0 {
                    (self.s.ring_at, self.s.ring_cycle) = (self.s.ring & !0x3f, self.s.ring & 1 != 0);
                }
            }
            0x30 => self.s.contexts = low(self.s.contexts) & !0x3f,
            0x34 => self.s.contexts = high(self.s.contexts),
            0x38 => self.s.config = v & 0xff,
            PORTS_AT..RUNTIME => {
                let (n, at) = ((at - PORTS_AT) / 16, (at - PORTS_AT) % 16);
                if at == 0 && n < self.setup.ports().into() {
                    self.write_port(n as u8 + 1, v, cx);
                }
            }
            _ if (RUNTIME + 0x20..BELLS).contains(&at) => {
                let (n, at) = (((at - RUNTIME - 0x20) / 32) as usize, (at - RUNTIME) % 32);
                if n < self.setup.tellers.into() {
                    self.set_teller(n, at, v, cx);
                }
            }
            _ if at >= BELLS => self.bell(((at - BELLS) / 4) as usize, v, cx),
            _ => {}
        }
    }

    fn set_teller(&mut self, n: usize, at: u64, v: u32, cx: &mut Cx) {
        let Some(t) = self.s.tellers.at(n) else { return };
        match at {
            0x00 => {
                t.manage = t.manage & 1 & !v | v & 2;
                self.deliver(n, cx);
            }
            0x04 => t.often = v,
            0x08 => t.table_len = v & 0xffff,
            0x10 => t.table = t.table & !0xffff_ffff | u64::from(v & !0x3f),
            0x14 => {
                t.table = t.table & 0xffff_ffff | u64::from(v) << 32;
                let (table, len) = (t.table, t.table_len);
                t.on = false;
                // With none it is off.
                if len == 0 {
                    return;
                }
                let Some([a, b, size, _]) = self.words::<4>(table, cx) else { return };
                if len != 1 || !(16..=4096).contains(&size) {
                    self.s.status |= sts::FAILED;
                    return;
                }
                if let Some(t) = self.s.tellers.at(n) {
                    (t.on, t.start, t.len, t.at, t.cycle) = (true, (u64::from(a) | u64::from(b) << 32) & !0x3f, size, 0, true);
                }
            }
            0x18 => {
                let busy = t.read & 8 & !u64::from(v);
                let was = t.read & 8 != 0;
                t.read = t.read & !0xffff_ffff | u64::from(v & !8) | busy;
                let behind = t.on && (t.read & !15) != t.start.wrapping_add(u64::from(t.at) * 16);
                // What came while the guest was at it.
                if was && busy == 0 && behind {
                    self.interrupt(n, cx);
                }
            }
            0x1c => t.read = t.read & 0xffff_ffff | u64::from(v) << 32,
            _ => {}
        }
    }

    fn set_command(&mut self, v: u32, cx: &mut Cx) {
        if self.s.resetting {
            return;
        }
        if v & cmd::RESET != 0 {
            self.s.command = self.s.command & !cmd::RUN | cmd::RESET;
            self.s.resetting = true;
            self.take_all_back(cx);
            return self.settle(cx);
        }
        if v & cmd::SAVE != 0 {
            self.s.status &= !sts::RESTORE_FAILED;
        }
        if v & cmd::RESTORE != 0 {
            // The guest begins it afresh then.
            self.s.status |= sts::RESTORE_FAILED;
        }
        let ran = self.s.command & cmd::RUN != 0;
        let runs = v & cmd::RUN != 0;
        // While it halts it cannot be told to run.
        self.s.command = v & cmd::KEPT & if self.s.halting { !cmd::RUN } else { u32::MAX };
        if runs && !ran && !self.s.halting {
            self.s.status &= !sts::HALTED;
            self.s.started = Some(cx.now());
            self.wake_all(cx);
        } else if ran && !runs {
            self.s.commanding = false;
            self.s.doing = None;
            self.s.halting = true;
            self.take_all_back(cx);
            self.settle(cx);
        }
        self.wrap(cx);
        for n in 0..self.s.tellers.len() {
            self.deliver(n, cx);
        }
    }
    /// When the count of microframes goes round, only for who wants to know it.
    fn wrap(&mut self, cx: &mut Cx) {
        let wanted = self.s.started.filter(|_| self.runs() && self.s.command & cmd::WRAPS != 0);
        self.s.wraps = wanted.map(|s| s.after((self.frame(cx) / WRAP + 1).saturating_mul(WRAP * MICROFRAME)));
        cx.wake(WRAPS, self.s.wraps);
    }

    /// What waited for its devices goes on, if they have left what was taken back.
    fn settle(&mut self, cx: &mut Cx) {
        if !self.s.leaving.is_empty() {
            return;
        }
        if self.s.resetting {
            let levels = std::mem::take(&mut self.s.levels);
            self.s = new_state(&self.setup, levels, self.s.next);
            for plug in 0..self.setup.plugs() {
                self.connect(plug, cx);
            }
            self.resume(cx);
        } else if self.s.halting {
            self.s.halting = false;
            self.s.status |= sts::HALTED;
            self.s.started = None;
            self.s.due = None;
            cx.wake(DUE, None);
        } else if self.s.doing.as_ref().is_some_and(|c| c.number.is_none()) {
            self.go_on(cx);
        } else if self.s.doing.is_none() && self.runs() {
            // The command for which they were taken back was aborted.
            self.wake_all(cx);
        }
    }

    fn bell(&mut self, n: usize, v: u32, cx: &mut Cx) {
        if !self.runs() {
            return;
        }
        if n == 0 {
            if v == 0 {
                self.s.commanding = true;
                self.commands(cx);
            }
            return;
        }
        let (id, stream) = (v as u8, (v >> 16) as u16);
        let slot = n - 1;
        if self.is_busy(slot) {
            return;
        }
        if let Some(e) = self.s.slots.at(slot).and_then(|s| s.ends.iter_mut().find(|e| e.id == id)) {
            if e.state == is::STOPPED {
                e.state = is::RUNNING;
                self.show_end(slot, id, cx);
            }
            self.kick(slot, id, stream, cx);
        }
    }

    /// What a device says, by the port of the guest and the way behind it.
    fn heard(&mut self, port: u8, route: u32, said: Said, cx: &mut Cx) {
        match said {
            Said::Done { number, status, len } => self.done(number, status, len, cx),
            Said::Over(number) => {
                let Some(n) = self.s.leaving.iter().position(|l| l.0 == number) else {
                    // The device was reset, and forgot it.
                    if let Some(who) = self.whose(number) {
                        self.finish(who, wire::Status::Nobody, 0, cx);
                        self.kick(who.0, who.1, who.2, cx);
                    }
                    return;
                };
                self.s.leaving.swap_remove(n);
                if let Some(t) = self.transfer(number) {
                    t.sent = false;
                }
                self.settle(cx);
            }
            Said::Ready { way, end, stream, wakes } => {
                let now = self.port(port);
                if wakes && (now & port::LINK) >> 5 == port::U3 {
                    self.set_port(port, now & !port::LINK | port::link(port::RESUME));
                    self.changed(port, port::LINK_CHANGE, cx);
                }
                let Some(slot) = self.s.slots.iter().position(|s| s.on && (s.port, s.route) == (port, route)) else { return };
                let id = end * 2 + u8::from(way == wire::Way::In);
                self.has_something(slot, id, stream, cx);
            }
            Said::Address(_) | Said::Bytes { .. } => {}
            Said::Gone => self.lost(port, route, cx),
        }
    }
}
