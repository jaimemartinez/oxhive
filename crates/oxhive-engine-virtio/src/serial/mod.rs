// Spec: docs/engine-specs/virtio-small.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Console Device"
//! Serial ports, for a console and for the agents that run in the guest. Each port is a cable with somebody at its other end or not.
//!
//! What a port has to be told is kept as what it is, and not as a list of messages: so nothing is lost when the guest gives no buffer for it, and it is never more than a few bits for each port.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::front;
use crate::queue::{Chain, Fault, MOST_PIECES, Tag, bytes_of};
use crate::{Look, Mmio, Work, ccw, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Letters, Opt, Options, Pieces, Refused, Request, Tell, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Serial>>();
pub static PCI: [Kind; 3] = pci::kinds::<Serial>();
pub static CCW: Kind = ccw::kind::<Serial>();

mod feature {
    pub const SEVERAL: u64 = 1 << 1;
    pub const EMERGENCY: u64 = 1 << 2;
}
/// The orders that go one way or the other.
mod order {
    pub const DEVICE_READY: u16 = 0;
    pub const ADD: u16 = 1;
    pub const PORT_READY: u16 = 3;
    pub const CONSOLE: u16 = 4;
    pub const OPEN: u16 = 6;
    pub const NAME: u16 = 7;
}
/// What the guest has still to be told of a port, in the order in which it is.
const NEWS: [(u8, u16); 4] = [(1, order::ADD), (2, order::CONSOLE), (4, order::NAME), (8, order::OPEN)];
const ADD: u8 = 1;
const CONSOLE: u8 = 2;
const NAME: u8 = 4;
const OPEN: u8 = 8;

const PLACES: u16 = 128;
const CONTROL_PLACES: u16 = 32;
const MOST_PORTS: u16 = 511;
/// The letters of the emergency register that wait for the other end. Those after them are lost.
const EMERGENCIES: usize = 256;

state! {
    pub struct SerialState: "virtio-serial-device", version 1 {
        /// One for each of the setup, in its order.
        ports: Vec<Port>,
        /// What the guest sends, by the place of its port in that list.
        work: Work<Sending>,
        emergencies: Vec<Ask>,
    }
}
state! {
    #[derive(Default)]
    pub struct Port: "virtio-serial-port", version 1 {
        number: u16,
        /// The guest has it open, and there is somebody at the other end.
        open: bool,
        somebody: bool,
        news: u8,
        watching: Option<Ask>,
        /// The buffer for what comes next, and who was asked for it.
        room: Option<(u16, (u16, Pieces))>,
        hearing: Option<Ask>,
    }
}
state! {
    pub struct Sending: "virtio-serial-letters", version 1 {
        port: u8,
        bytes: Pieces,
    }
}

#[derive(Clone, Debug)]
pub struct PortSetup {
    pub number: u8,
    pub console: bool,
    pub name: String,
}
#[derive(Clone, Debug)]
pub struct Setup {
    pub ports: Vec<PortSetup>,
    /// How many there may be.
    pub most: u16,
    pub emergency: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { ports: vec![PortSetup { number: 0, console: true, name: String::new() }], most: 31, emergency: true }
    }
}

pub struct Serial {
    setup: Setup,
    s: SerialState,
}

fn fresh(setup: &Setup) -> SerialState {
    let port = |p: &PortSetup| Port { number: p.number.into(), ..Port::default() };
    SerialState { ports: setup.ports.iter().map(port).collect(), work: Work::default(), emergencies: Vec::new() }
}

/// The queue where a port receives. The one where it sends is the next one.
fn queue_of(port: u16) -> u16 {
    if port == 0 { 0 } else { 2 * port + 2 }
}
fn of(number: u16, what: Request) -> Request {
    Request::Of { drive: number as u8, what: Box::new(what) }
}
/// All that a port sends arrives in its order.
fn send(s: &Sending) -> Request {
    of(s.port.into(), Request::Drain { at: 0, from: s.bytes.clone(), safe: false })
}

impl Serial {
    fn hear(&mut self, n: usize, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let p = &mut self.s.ports[n];
        if !p.open || !p.somebody || p.hearing.is_some() {
            return Ok(());
        }
        let queue = queue_of(p.number);
        while p.room.is_none() {
            if !cx.take(queue, chain)? {
                return Ok(());
            }
            if chain.into.is_empty() {
                cx.give(chain.tag, 0);
            } else {
                p.room = Some((chain.tag.head, (chain.tag.count, chain.into.clone().into())));
            }
        }
        let Some((_, (_, room))) = &p.room else { return Ok(()) };
        let ask = cx.alone();
        p.hearing = Some(ask);
        cx.ask(ask, of(p.number, Request::Receive { to: room.clone() }));
        Ok(())
    }
    /// Nothing is put in the buffer of that port from here on; it stays for when it is open again.
    fn quiet(&mut self, n: usize, cx: &mut Cx<'_>) {
        if let Some(ask) = self.s.ports[n].hearing.take() {
            cx.forget(ask);
        }
    }
    fn watch(&mut self, cx: &mut Cx<'_>) {
        for p in &mut self.s.ports {
            let ask = cx.alone();
            p.watching = Some(ask);
            cx.ask(ask, of(p.number, Request::Link { seen: p.somebody }));
        }
    }

    /// Tells the guest what it has to know, as far as it gives buffers for it.
    fn say(&mut self, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if !cx.agreed().has(feature::SEVERAL) {
            return Ok(());
        }
        for (p, setup) in self.s.ports.iter_mut().zip(&self.setup.ports) {
            for (bit, what) in NEWS {
                if p.news & bit == 0 {
                    continue;
                }
                if !cx.take(2, chain)? {
                    return Ok(());
                }
                p.news &= !bit;
                let value = if bit == OPEN { u16::from(p.somebody || setup.console) } else { 1 };
                let mut message = u64::from(p.number).to_le_bytes().to_vec();
                message[4..6].copy_from_slice(&what.to_le_bytes());
                message[6..].copy_from_slice(&value.to_le_bytes());
                if bit == NAME {
                    message.extend(setup.name.as_bytes());
                }
                let n = cx.write(&chain.into, &message);
                cx.give(chain.tag, n);
            }
        }
        Ok(())
    }

    fn order(&mut self, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let mut b = [0; 8];
        let whole = front(cx.memory()?, &mut chain.out, &mut b)?;
        cx.give(chain.tag, 0);
        let what = u16::from_le_bytes([b[4], b[5]]);
        let on = b[6] | b[7] != 0;
        if !whole {
            return Ok(());
        }
        if what == order::DEVICE_READY {
            for p in self.s.ports.iter_mut().filter(|_| on) {
                p.news |= ADD;
            }
            return Ok(());
        }
        let number = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let Some(n) = self.s.ports.iter().position(|p| u32::from(p.number) == number) else { return Ok(()) };
        let (p, setup) = (&mut self.s.ports[n], &self.setup.ports[n]);
        match what {
            order::PORT_READY if on => {
                for (is, bit) in [(setup.console, CONSOLE), (!setup.name.is_empty(), NAME), (p.somebody || setup.console, OPEN)] {
                    p.news |= if is { bit } else { 0 };
                }
            }
            order::OPEN => {
                if std::mem::replace(&mut p.open, on) != on {
                    cx.tell(Tell::Port { number, open: on });
                }
                if on {
                    return self.hear(n, chain, cx);
                }
                self.quiet(n, cx);
            }
            _ => {}
        }
        Ok(())
    }
}

impl Virtio for Serial {
    const NAME: &'static str = "virtio-serial-device";
    const ID: u32 = 3;
    const PCI: Look = Look { names: ["virtio-serial-pci", "virtio-serial-pci-transitional", "virtio-serial-pci-non-transitional"], old: Some(0x1003), class: 0x07_80_00 };
    type Setup = Setup;
    type State = SerialState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "ports", kind: "text", about: "its ports, with ; between them: console, the name of one, or N=name. Without it, a console" },
        Opt { name: "max_ports", kind: "number", about: "how many there may be, from 1 to 511" },
        Opt { name: "emergency-write", kind: "yes", about: "a register sends a letter to the console without any queue" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let mut setup = Setup { emergency: o.yes("emergency-write")?.unwrap_or(true), ..Setup::default() };
        if let Some(n) = o.number("max_ports")? {
            setup.most = u16::try_from(n).ok().filter(|n| *n <= MOST_PORTS).ok_or_else(|| Refused::new(format!("maximum ports supported: {MOST_PORTS}")))?;
            if n == 0 {
                return Err(Refused::new("Maximum number of serial ports not specified"));
            }
        }
        let Some(text) = o.text("ports") else { return Ok(setup) };
        setup.ports.clear();
        for one in text.split(';').filter(|one| !one.is_empty()) {
            let (number, name) = match one.split_once('=') {
                Some((n, name)) => (Some(n.parse::<u16>().map_err(|_| Refused::new(format!("ports={one}: {n} is not the number of a port")))?), name),
                None => (None, one),
            };
            let console = name == "console";
            let taken = |n: u16| setup.ports.iter().any(|p| u16::from(p.number) == n);
            let free = || (1..=MOST_PORTS).find(|n| !taken(*n)).unwrap_or(MOST_PORTS);
            // The first console is number 0, that is of nobody else.
            let number = number.unwrap_or_else(|| if console && !taken(0) { 0 } else { free() });
            if number == 0 && !console {
                return Err(Refused::new("Port number 0 on virtio-serial devices reserved for virtconsole devices for backward compatibility."));
            }
            if taken(number) {
                return Err(Refused::new(format!("virtio-serial-bus: A port already exists at id {number}")));
            }
            if !console && setup.ports.iter().any(|p| p.name == name) {
                return Err(Refused::new(format!("virtio-serial-bus: A port already exists by name {name}")));
            }
            let most = setup.most.min(256);
            let number = u8::try_from(number).ok().filter(|n| u16::from(*n) < most).ok_or_else(|| Refused::new(format!("virtio-serial-bus: Out-of-range port id specified, max. allowed: {}", most - 1)))?;
            setup.ports.push(PortSetup { number, console, name: if console { String::new() } else { name.into() } });
        }
        Ok(setup)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Serial { s: fresh(&setup), setup })
    }
    fn queues(&self) -> Vec<u16> {
        let mut all = vec![PLACES; 2];
        if self.setup.most > 1 {
            all.extend([CONTROL_PLACES; 2]);
            all.resize(2 * usize::from(self.setup.most) + 2, PLACES);
        }
        all
    }
    fn offers(&self, _modern: bool) -> u64 {
        let several = if self.setup.most > 1 { feature::SEVERAL } else { 0 };
        several | if self.setup.emergency { feature::EMERGENCY } else { 0 }
    }
    fn state(&mut self) -> &mut SerialState {
        &mut self.s
    }
    fn check(&self, s: &SerialState, next: u64) -> Result<(), Refused> {
        let ask = |a: &Ask| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next;
        let port = |(p, setup): (&Port, &PortSetup)| {
            let room = p.room.as_ref().is_none_or(|(_, (_, room))| (1..=MOST_PIECES).contains(&room.len()));
            p.number == u16::from(setup.number) && room && p.news < 16 && p.watching.iter().chain(&p.hearing).all(ask) && (p.hearing.is_none() || p.room.is_some())
        };
        let queues = self.queues().len();
        let known = |s: &Sending| s.bytes.len() <= MOST_PIECES;
        if s.ports.len() != self.setup.ports.len() || !s.ports.iter().zip(&self.setup.ports).all(port) {
            return Err(Refused::new("its ports are not the same"));
        }
        if s.emergencies.len() > EMERGENCIES || !s.emergencies.iter().all(ask) || !s.work.good(queues, next, known) {
            return Err(Refused::new("what it sends cannot be"));
        }
        Ok(())
    }

    fn config(&self, _agreed: Agreed) -> Config {
        // Columns and rows are never offered.
        Config::new(12).with(4, &u32::from(self.setup.most).to_le_bytes())
    }
    fn write_config(&mut self, at: usize, written: &[u8], cx: &mut Cx<'_>) {
        let Some(console) = self.setup.ports.iter().find(|p| p.console).filter(|_| self.setup.emergency && at == 8) else { return };
        let Some(letter) = written.first().filter(|_| self.s.emergencies.len() < EMERGENCIES) else { return };
        let ask = cx.alone();
        self.s.emergencies.push(ask);
        cx.ask(ask, of(console.number.into(), Request::Send(Letters::of(&[*letter]))));
    }

    fn started(&mut self, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if !cx.agreed().has(feature::SEVERAL)
            && let Some(first) = self.s.ports.iter_mut().find(|p| p.number == 0)
        {
            first.open = true;
        }
        Ok(())
    }
    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        match queue {
            2 => return self.say(chain, cx),
            3 => {
                while cx.take(queue, chain)? {
                    self.order(chain, cx)?;
                }
                return self.say(chain, cx);
            }
            _ => {}
        }
        let number = if queue < 2 { 0 } else { queue / 2 - 1 };
        let port = self.s.ports.iter().position(|p| p.number == number);
        if queue.is_multiple_of(2) {
            return port.map_or(Ok(()), |n| self.hear(n, chain, cx));
        }
        while cx.take(queue, chain)? {
            // With nobody to hear it, it is thrown away. A console always sends: whoever is behind says what is done with it.
            let port = port.filter(|n| self.s.ports[*n].somebody || self.setup.ports[*n].console);
            if port.is_some() && bytes_of(&chain.out) > 0 {
                self.s.work.next(chain.tag, Sending { port: number as u8, bytes: chain.out.clone().into() }, cx, send);
            } else {
                cx.give(chain.tag, 0);
            }
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if let Some((tag, _)) = self.s.work.end(ask, cx) {
            cx.give(tag, 0);
            return Ok(());
        }
        if let Some(n) = self.s.emergencies.iter().position(|a| *a == ask) {
            self.s.emergencies.swap_remove(n);
            return Ok(());
        }
        let mut chain = Chain::default();
        if let Some(n) = self.s.ports.iter().position(|p| p.watching == Some(ask)) {
            let p = &mut self.s.ports[n];
            p.watching = None;
            let Answer::Link(somebody) = answer else { return Ok(()) };
            let changed = p.somebody != *somebody;
            p.somebody = *somebody;
            let ask = cx.alone();
            p.watching = Some(ask);
            cx.ask(ask, of(p.number, Request::Link { seen: *somebody }));
            if changed && !self.setup.ports[n].console && cx.agreed().has(feature::SEVERAL) {
                self.s.ports[n].news |= OPEN;
                self.say(&mut chain, cx)?;
            }
            if !*somebody {
                self.quiet(n, cx);
            }
            return self.hear(n, &mut chain, cx);
        }
        let Some(n) = self.s.ports.iter().position(|p| p.hearing == Some(ask)) else { return Ok(()) };
        let p = &mut self.s.ports[n];
        p.hearing = None;
        // If it failed the buffer waits, until somebody comes or the guest rings.
        let Answer::Filled(len @ 1..) = answer else { return Ok(()) };
        if let Some((head, (count, room))) = p.room.take() {
            let len = u64::from(*len).min(bytes_of(&room)) as u32;
            cx.give(Tag { queue: queue_of(p.number), head, count }, len);
        }
        self.hear(n, &mut chain, cx)
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
        for n in 0..self.s.ports.len() {
            if queue.is_none_or(|q| q == queue_of(self.s.ports[n].number)) {
                self.quiet(n, cx);
                self.s.ports[n].room = None;
            }
        }
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        if whole {
            for ask in self.s.ports.iter().filter_map(|p| p.watching).chain(self.s.emergencies.iter().copied()) {
                cx.forget(ask);
            }
            self.s = fresh(&self.setup);
            self.watch(cx);
        } else {
            for p in &mut self.s.ports {
                p.news = 0;
                if std::mem::take(&mut p.open) {
                    cx.tell(Tell::Port { number: p.number.into(), open: false });
                }
            }
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        // Nobody expects the same letters twice.
        self.s.work.unsure(cx);
        for ask in &self.s.emergencies {
            cx.unsure(*ask);
        }
        for p in &self.s.ports {
            if let Some(ask) = p.watching {
                cx.ask(ask, of(p.number, Request::Link { seen: p.somebody }));
            }
            if let (Some(ask), Some((_, (_, room)))) = (p.hearing, &p.room) {
                cx.ask(ask, of(p.number, Request::Receive { to: room.clone() }));
            }
        }
    }
}
