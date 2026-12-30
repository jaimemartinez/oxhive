// From: hw/usb/dev-hub.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2005 Fabrice Bellard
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
//! A hub: more ports, each with a device of low or full speed.
//!
//! What goes to a device behind it goes through it as it is, and its answer too. The hub knows only whether that port is open.
use crate::describe::{self, Config, Description, End, Face, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{self, LINES, Order, Request, Said, Speed, THERE, Way};
use oxhive_engine_base::{Kind, Lines, Ns, Opt, Options, Refused, Reset, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usb<Hub>>();

state! {
    pub struct Port: "usb-hub-port", version 1 {
        /// The lines of its device.
        levels: u8,
        status: u16,
        change: u16,
    }
}
state! {
    pub struct HubState: "usb-hub", version 1 {
        ports: Vec<Port>,
        /// When one that was given power sees its device.
        due: Option<Ns>,
    }
}

const CONNECTED: u16 = 1;
const ENABLED: u16 = 1 << 1;
const SUSPENDED: u16 = 1 << 2;
const RESET: u16 = 1 << 4;
const POWER: u16 = 1 << 8;
const LOW: u16 = 1 << 9;
/// Those whose change is told.
const TOLD: u16 = 0x1f;
/// Since power is given until the device is seen.
const RISES: u64 = 5_000_000;
/// The resets that the hub makes have this number, that no controller uses.
const OWN: u32 = 0;

#[derive(Clone, Debug)]
pub struct Setup {
    ports: u8,
    power: bool,
    serial: Option<String>,
    place: Option<String>,
}

pub struct Hub {
    setup: Setup,
    s: HubState,
}

impl Port {
    fn set(&mut self, bit: u16) {
        if self.status & bit == 0 {
            self.status |= bit;
            self.change |= bit & TOLD;
        }
    }
    fn clear(&mut self, bit: u16) {
        if self.status & bit != 0 {
            self.status &= !bit;
            self.change |= bit & TOLD;
        }
    }
    /// How its device goes, if there is one.
    fn speed(&self) -> Option<Speed> {
        Speed::best(self.levels & 15, Speed::Low.bit() | Speed::Full.bit()).filter(|_| self.levels & THERE != 0)
    }
    fn look(&mut self) {
        if let Some(speed) = self.speed() {
            self.set(CONNECTED);
            self.status = self.status & !LOW | if speed == Speed::Low { LOW } else { 0 };
        }
    }
    fn is_open(&self) -> bool {
        self.status & (CONNECTED | ENABLED) == CONNECTED | ENABLED
    }
}

impl Hub {
    /// The guest is told if something changed.
    fn tell(&self, cx: &mut Wire<'_, '_>) {
        if self.s.ports.iter().any(|p| p.change != 0) {
            cx.ready(Way::In, 1, 0);
        }
    }
    fn begin(&mut self, cx: &mut Wire<'_, '_>) {
        for p in &mut self.s.ports {
            (p.status, p.change) = (POWER, 0);
            p.look();
        }
        self.s.due = None;
        cx.wake(0, None);
    }
    /// Those of a port are counted from 1.
    fn port(&mut self, index: u16) -> Option<&mut Port> {
        self.s.ports.get_mut(usize::from(index).wrapping_sub(1))
    }

    fn feature(&mut self, r: Request, cx: &mut Wire<'_, '_>) -> Reply {
        let power = self.setup.power;
        let set = r.what == 0x2303;
        let Some(p) = self.port(r.index) else { return Reply::Stall };
        match (set, r.value) {
            (true, 2) => p.status |= SUSPENDED,
            (true, 4) => {
                p.set(RESET);
                p.clear(RESET);
                if let Some(speed) = p.speed() {
                    p.set(ENABLED);
                    let (at, data) = Order::Reset(speed, OWN).pack(0);
                    cx.send(Usb::<Hub>::OUT + r.index - 1, at, data);
                }
                self.tell(cx);
            }
            (true, 8) => {
                if power {
                    p.set(POWER);
                    self.s.due = Some(cx.now().after(RISES));
                    cx.wake(0, self.s.due);
                }
            }
            (false, 1) => p.status &= !ENABLED,
            (false, 2) => p.clear(SUSPENDED),
            (false, 8) => {
                if power {
                    (p.status, p.change) = (p.status & !(POWER | CONNECTED | ENABLED | SUSPENDED), 0);
                }
            }
            // What changed is known.
            (false, 16..=20) => p.change &= !(1 << (r.value - 16)),
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }
}

impl Gadget for Hub {
    const NAME: &'static str = "usb-hub";
    type Setup = Setup;
    type State = HubState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "ports", kind: "number", about: "how many it has, 1 to 8 (8)" },
        Opt { name: "port-power", kind: "yes", about: "the guest gives power to each port and takes it (off)" },
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let ports = o.fitting("ports")?.unwrap_or(8u32);
        if !(1..=8).contains(&ports) {
            return Err(Refused::new(format!("num_ports ({ports}) out of range (1..8)")));
        }
        Ok(Setup { ports: ports as u8, power: o.yes("port-power")?.unwrap_or(false), serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = HubState { ports: vec![Port { levels: 0, status: 0, change: 0 }; setup.ports.into()], due: None };
        Ok(Hub { setup, s })
    }
    fn about(&self) -> Description {
        let shown = Shown {
            usb: 0x110,
            class: [9, 0, 0],
            packet: 8,
            configs: vec![Config {
                value: 1,
                name: 0,
                attributes: 0xe0,
                power: 0,
                faces: vec![Face { class: [9, 0, 0], ends: vec![End { address: 0x81, attributes: 3, packet: 2, interval: 0xff, ..End::default() }], ..Face::default() }],
            }],
        };
        Description {
            vendor: 0x409,
            product: 0x55aa,
            release: 0x101,
            names: [1, 2, 3],
            speeds: [None, Some(shown), None, None],
            strings: vec![(1, "QEMU".into()), (2, "QEMU USB Hub".into()), (3, describe::serial("314159", &self.setup.serial, &self.setup.place))],
            microsoft: None,
        }
    }
    fn state(&mut self) -> &mut HubState {
        &mut self.s
    }
    fn check(&self, s: &HubState) -> Result<(), Refused> {
        if s.ports.len() == usize::from(self.setup.ports) { Ok(()) } else { Err(Refused::new("the hub has other ports")) }
    }
    fn lines(&self) -> [Vec<Lines>; 2] {
        wire::ports(self.setup.ports.into(), Usb::<Hub>::IN, Usb::<Hub>::OUT).map(|l| vec![l])
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        cx.wake(0, self.s.due);
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        for p in &mut self.s.ports {
            p.levels = 0;
        }
        self.begin(cx);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.begin(cx);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        match r.what {
            0x0201 if r.value != 0 || r.index == 0x81 => {}
            0xa000 => *data = vec![0; 4],
            0xa300 => {
                let Some(p) = self.port(r.index) else { return Reply::Stall };
                *data = [p.status.to_le_bytes(), p.change.to_le_bytes()].concat();
            }
            0x2001 | 0x2003 if r.value < 2 => {}
            0x2301 | 0x2303 => return self.feature(r, cx),
            0xa006 => {
                let n = self.setup.ports;
                let mut b = vec![0, 0x29, n, if self.setup.power { 9 } else { 10 }, 0, 1, 0];
                // Those that cannot be taken out, and a bit for each for old guests.
                b.resize(b.len() + usize::from(n + 1).div_ceil(8), 0);
                b.resize(b.len() + usize::from(n).div_ceil(8), 0xff);
                b[0] = b.len() as u8;
                *data = b;
            }
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }
    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if p.packet.way != Way::In || p.packet.end != 1 {
            return Reply::Stall;
        }
        // FreeBSD asks for one byte.
        let len = if gadget::len(p.pieces) == 1 { 1 } else { (self.s.ports.len() + 1).div_ceil(8) };
        if len as u64 > gadget::len(p.pieces) {
            return Reply::Babble;
        }
        let changed = self.s.ports.iter().enumerate().filter(|(_, p)| p.change != 0).fold(0u16, |all, (n, _)| all | 2 << n);
        if changed == 0 {
            return Reply::Nothing;
        }
        cx.put(p.pieces, 0, &changed.to_le_bytes()[..len]).map_or(Reply::Failed, |n| Reply::Done(n as u32))
    }

    fn beyond(&mut self, at: u64, data: u64, cx: &mut Wire<'_, '_>) {
        let route = wire::route(at);
        let port = route as u16 & 15;
        // One that has to be over is always asked.
        let goes = matches!(Order::read(at, data), Some(Order::Cancel(_)));
        match self.port(port) {
            Some(p) if p.is_open() || goes && p.levels & THERE != 0 => cx.send(Usb::<Hub>::OUT + port - 1, wire::with_route(at, route >> 4), data),
            _ => cx.nobody(at, data),
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Wire<'_, '_>) {
        let (n, bit) = ((line - Usb::<Hub>::IN) / LINES, 1u8 << ((line - Usb::<Hub>::IN) % LINES));
        let Some(p) = self.port(n + 1) else { return };
        if (p.levels & bit != 0) == high {
            return;
        }
        p.levels ^= bit;
        if bit != THERE {
            return;
        }
        if high {
            p.look();
        } else {
            p.clear(CONNECTED);
            p.clear(ENABLED);
            p.clear(SUSPENDED);
            cx.say(Said::Gone.pack(u32::from(n) + 1));
        }
        self.tell(cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Wire<'_, '_>) {
        let n = (line - Usb::<Hub>::IN) / LINES;
        let Some(said) = Said::read(at, data) else { return };
        if matches!(said, Said::Done { number: OWN, .. }) {
            return;
        }
        if matches!(said, Said::Ready { wakes: true, .. })
            && let Some(p) = self.port(n + 1)
            && p.status & SUSPENDED != 0
        {
            p.clear(SUSPENDED);
            self.tell(cx);
        }
        // Behind five hubs there is no more way.
        let route = wire::route(at);
        if route >> 16 == 0 {
            cx.say((wire::with_route(at, route << 4 | (u32::from(n) + 1)), data));
        }
    }
    fn due(&mut self, _: u16, cx: &mut Wire<'_, '_>) {
        self.s.due = None;
        for p in self.s.ports.iter_mut().filter(|p| p.status & POWER != 0) {
            p.look();
        }
        self.tell(cx);
    }
}
