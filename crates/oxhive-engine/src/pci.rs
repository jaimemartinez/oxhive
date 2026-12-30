// Spec: docs/engine-specs/qmp.md
// From: hw/pci/pci-qmp-cmds.c, and of hw/pci/pci.c and hw/pci/pci_bridge.c the names of the classes and what a bridge lets through
//
// QMP commands related to PCI
//
// Copyright (c) 2004 Fabrice Bellard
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
//! What there is in the buses of PCI, as the guest has it now: `query-pci`. All of it is read from the configuration of each function, and nothing is written there.
use crate::engine::Engine;
use oxhive_engine_base::{BarOf, Slot};
use oxhive_engine_pci::{Bus, Seat};
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::qmp::{Order, orders};
use std::collections::BTreeMap;
use std::sync::Arc;

const CLASSES: &[(u16, &str)] = &[
    (0x0001, "VGA controller"),
    (0x0100, "SCSI controller"),
    (0x0101, "IDE controller"),
    (0x0102, "Floppy controller"),
    (0x0103, "IPI controller"),
    (0x0104, "RAID controller"),
    (0x0106, "SATA controller"),
    (0x0107, "SAS controller"),
    (0x0180, "Storage controller"),
    (0x0200, "Ethernet controller"),
    (0x0201, "Token Ring controller"),
    (0x0202, "FDDI controller"),
    (0x0203, "ATM controller"),
    (0x0280, "Network controller"),
    (0x0300, "VGA controller"),
    (0x0301, "XGA controller"),
    (0x0302, "3D controller"),
    (0x0380, "Display controller"),
    (0x0400, "Video controller"),
    (0x0401, "Audio controller"),
    (0x0402, "Phone"),
    (0x0403, "Audio controller"),
    (0x0480, "Multimedia controller"),
    (0x0500, "RAM controller"),
    (0x0501, "Flash controller"),
    (0x0580, "Memory controller"),
    (0x0600, "Host bridge"),
    (0x0601, "ISA bridge"),
    (0x0602, "EISA bridge"),
    (0x0603, "MC bridge"),
    (0x0604, "PCI bridge"),
    (0x0605, "PCMCIA bridge"),
    (0x0606, "NUBUS bridge"),
    (0x0607, "CARDBUS bridge"),
    (0x0608, "RACEWAY bridge"),
    (0x0680, "Bridge"),
    (0x0700, "Serial port"),
    (0x0701, "Parallel port"),
    (0x0800, "Interrupt controller"),
    (0x0801, "DMA controller"),
    (0x0802, "Timer"),
    (0x0803, "RTC"),
    (0x0900, "Keyboard"),
    (0x0901, "Pen"),
    (0x0902, "Mouse"),
    (0x0a00, "Dock station"),
    (0x0b00, "i386 cpu"),
    (0x0c00, "Firewire controller"),
    (0x0c01, "Access bus controller"),
    (0x0c02, "SSA controller"),
    (0x0c03, "USB controller"),
    (0x0c04, "Fibre channel controller"),
    (0x0c05, "SMBus"),
];

/// Where each thing is in the first bytes of the configuration.
mod at {
    pub const COMMAND: usize = 0x04;
    pub const CLASS: usize = 0x0a;
    pub const HEADER: usize = 0x0e;
    pub const BARS: usize = 0x10;
    pub const SUBSYSTEM: usize = 0x2c;
    pub const ROM: usize = 0x30;
    pub const LINE: usize = 0x3c;
    pub const PIN: usize = 0x3d;
    // Of a bridge.
    pub const BUSES: usize = 0x18;
    pub const PORTS: usize = 0x1c;
    pub const MEMORY: usize = 0x20;
    pub const PREFETCH: usize = 0x24;
    pub const PREFETCH_HIGH: usize = 0x28;
    pub const PORTS_HIGH: usize = 0x30;
    pub const BRIDGE_ROM: usize = 0x38;
}

/// A number of the configuration.
fn few(n: impl Into<u32>) -> Json {
    let n: u32 = n.into();
    n.into()
}

/// The first bytes of the configuration of one.
struct Config([u8; 64]);

impl Config {
    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }
    fn long(&self, at: usize) -> u32 {
        u32::from(self.word(at)) | u32::from(self.word(at + 2)) << 16
    }
    /// 0 for one of the most common, 1 for a bridge.
    fn kind(&self) -> u8 {
        self.0[at::HEADER] & 0x7f
    }
    /// Where the guest has put a BAR, if it is somewhere.
    fn place(&self, bar: &BarOf) -> Option<u64> {
        let needs = if bar.ports { 1 } else { 2 };
        if self.word(at::COMMAND) & needs == 0 {
            return None;
        }
        let from = match bar.number {
            6 if self.kind() == 1 => at::BRIDGE_ROM,
            6 => at::ROM,
            n => at::BARS + 4 * usize::from(n),
        };
        let low = self.long(from);
        if bar.number == 6 && low & 1 == 0 {
            return None;
        }
        let high = if bar.wide { self.long(from + 4) } else { 0 };
        let start = (u64::from(high) << 32 | u64::from(low)) & !(bar.size - 1);
        // One at 0 has not been put yet, and one that reaches the end is being measured.
        let last = start.checked_add(bar.size - 1)?;
        let top = if bar.wide { u64::MAX } else { u32::MAX.into() };
        (start != 0 && last < top).then_some(start)
    }
    /// What a bridge lets through: of the ports, of the memory, and of that which can be read ahead. The first address and the last one.
    fn lets(&self) -> [(u64, u64); 3] {
        let port = |n: usize| {
            let low = self.0[at::PORTS + n];
            let high = if low & 0xf == 1 { u64::from(self.word(at::PORTS_HIGH + 2 * n)) << 16 } else { 0 };
            high | u64::from(low & 0xf0) << 8
        };
        let memory = |at: usize| u64::from(self.word(at) & 0xfff0) << 16;
        let ahead = |n: usize| {
            let at = at::PREFETCH + 2 * n;
            let high = if self.word(at) & 0xf == 1 { u64::from(self.long(at::PREFETCH_HIGH + 4 * n)) << 32 } else { 0 };
            high | memory(at)
        };
        [(port(0), port(1) | 0xfff), (memory(at::MEMORY), memory(at::MEMORY + 2) | 0xf_ffff), (ahead(0), ahead(1) | 0xf_ffff)]
    }
}

struct There {
    seat: Seat,
    slot: Arc<Slot>,
    /// The one that a person gave it.
    id: Option<String>,
    config: Config,
    behind: Option<Bus>,
}

impl There {
    fn regions(&self) -> Json {
        let bars: BTreeMap<u8, BarOf> = self.slot.shape().areas.iter().filter_map(|a| a.bar).map(|b| (b.number, b)).collect();
        Json::List(bars.values().map(|b| {
            let of_memory = [("prefetch", b.prefetch.into()), ("mem_type_64", b.wide.into())];
            let place = self.config.place(b).map_or(Json::Int(-1), Json::from);
            let all = [("bar", few(b.number)), ("type", if b.ports { "io" } else { "memory" }.into()), ("address", place), ("size", b.size.into())];
            object(all.into_iter().chain(of_memory.into_iter().filter(|_| !b.ports)))
        }).collect())
    }
    /// `number` is that of its bus for the guest.
    fn said(&self, all: &[There], number: u8) -> Json {
        let c = &self.config;
        let class = c.word(at::CLASS);
        let name = CLASSES.iter().find(|(n, _)| *n == class).map(|(_, name)| ("desc", (*name).into()));
        let subsystem = (c.kind() == 0).then(|| [("subsystem-vendor", few(c.word(at::SUBSYSTEM))), ("subsystem", few(c.word(at::SUBSYSTEM + 2)))]);
        let mut out = vec![
            ("bus", few(number)),
            ("slot", few(self.seat.device())),
            ("function", few(self.seat.function())),
            ("class_info", object([("class", few(class))].into_iter().chain(name))),
            ("id", object([("vendor", few(c.word(0))), ("device", few(c.word(2)))].into_iter().chain(subsystem.into_iter().flatten()))),
            ("regions", self.regions()),
            ("qdev_id", self.id.as_deref().unwrap_or_default().into()),
            ("irq_pin", few(c.0[at::PIN])),
        ];
        if c.0[at::PIN] != 0 {
            out.push(("irq", few(c.0[at::LINE])));
        }
        if c.kind() == 1 {
            let [first, second, last] = [0, 1, 2].map(|n| c.0[at::BUSES + n]);
            let [ports, memory, ahead] = c.lets().map(|(base, limit)| object([("base", base.into()), ("limit", limit.into())]));
            let bus = object([("number", few(first)), ("secondary", few(second)), ("subordinate", few(last)), ("io_range", ports), ("memory_range", memory), ("prefetchable_range", ahead)]);
            // While the guest has given it no number nobody gets to what is behind.
            let behind = self.behind.filter(|_| second != 0).map(|b| ("devices", devices(all, b, second)));
            out.push(("pci_bridge", object([("bus", bus)].into_iter().chain(behind))));
        }
        object(out)
    }
}

fn devices(all: &[There], bus: Bus, number: u8) -> Json {
    Json::List(all.iter().filter(|t| t.seat.bus == bus).map(|t| t.said(all, number)).collect())
}

pub const ORDERS: &[Order<Engine>] = &[Order::lacking(orders::QUERY_PCI, "outside of x86 a machine with PCI refuses it", |e, _| {
    let Some(pc) = e.pc() else {
        // A board of another architecture may have a bus, and it does not say it here yet.
        return if e.board.is_bare() { Ok(Json::List(Vec::new())) } else { Err("this machine does not say yet what is in its buses".into()) };
    };
    // They are read without the lock.
    let (machine, seats) = {
        let pc = pc.lock().unwrap_or_else(|e| e.into_inner());
        (pc.machine.clone(), pc.seats().map(|(seat, slot)| (seat, slot.clone(), pc.behind_of(slot).map(|(bus, ..)| bus))).collect::<Vec<_>>())
    };
    if seats.is_empty() {
        return Ok(Json::List(Vec::new()));
    }
    let mut door = machine.door();
    let mut all: Vec<There> = seats.into_iter().map(|(seat, slot, behind)| {
        let mut config = Config([0; 64]);
        for (four, at) in config.0.chunks_exact_mut(4).zip((0..).step_by(4)) {
            door.read(seat.bus.config(), u64::from(seat.devfn) << 12 | at, four);
        }
        There { seat, id: e.id_of(&slot), slot, config, behind }
    }).collect();
    all.sort_by_key(|t| t.seat.devfn);
    Ok(Json::List(vec![object([("bus", 0.into()), ("devices", devices(&all, Bus::ROOT, 0))])]))
})];
