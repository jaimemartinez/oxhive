// From: hw/i386/pc_piix.c
// Spec: docs/engine-specs/pc-machines.md
// Spec: docs/engine-specs/memory.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PC System Emulator
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! What the two PCs with PCI have in common: the memory with its hole under 4 GiB, the firmware, the serial ports and the places of the first bus.
use oxhive_engine_base::{Kind, Lines, Machine, Made, Memory, Options, Part, Refused, Reset, Sink, Slot, Space, Window};
use oxhive_engine_chips::serial;
use oxhive_engine_pci::host::{self, RAM};
use oxhive_engine_pci::{Bus, FunctionLines, Link, Seat, pcibridge, rootport};
use std::sync::Arc;

const GIB: u64 = 1 << 30;
const TOP: u64 = 4 * GIB;
/// The memory where the firmware is.
const FIRMWARE: Space = Space(11);

/// What a person can choose of a machine.
#[derive(Default)]
pub struct Wanted {
    /// The memory of the guest, one piece after another from 0 on. Where the hole is, the board says.
    pub memory: Vec<Part>,
    /// No more than this is under 4 GiB (`max-ram-below-4g`).
    pub most_below: Option<u64>,
    /// The program that is run first: a multiple of 64 KiB, up to 16 MiB.
    pub firmware: Vec<u8>,
    /// How many serial ports, up to 4.
    pub serials: usize,
    pub smm: bool,
    /// How many processors; 0 is 1.
    pub cpus: u32,
    /// The clock with battery. Without it, it follows that of the node.
    pub clock: Option<oxhive_engine_chips::rtc::Setup>,
    /// The kernel has the controllers of interrupts and the 8254: here they are not put.
    pub kernel: bool,
    /// The clock goes on only with `Machine::step`: for tests.
    pub held: bool,
}

/// A PC with its first bus. What it lacks is put with `add`; then `machine.reset_all(Reset::On)`, and it can begin.
pub struct Pc {
    pub machine: Arc<Machine>,
    /// How much of the memory is under 4 GiB, and how much from there on.
    pub below: u64,
    pub above: u64,
    /// The bridge to the slow chips, that has the interrupts.
    pub south: Arc<Slot>,
    /// Who has the power: the registers of ACPI, the button and what is plugged.
    pub power: Arc<Slot>,
    pub serials: Vec<Arc<Slot>>,
    /// Its line `replaces` is high while the 8254 has to be quiet.
    pub hpet: Option<Arc<Slot>>,
    /// The local APICs, if they are of the engine: `APIC` says how a processor speaks to its own.
    pub apic: Option<Arc<Slot>>,
    /// The lines that go to the controllers: whose, which, and the interrupt.
    pub(crate) feeds: Vec<(Arc<Slot>, u16, u16)>,
    /// Who is in each place of all the buses.
    seats: Vec<(Seat, Arc<Slot>)>,
    /// The ports: the bus that each one has behind.
    ports: Vec<Port>,
}

struct Port {
    /// The one behind it.
    bus: Bus,
    slot: Arc<Slot>,
    /// It is one of PCI Express, with one device; if not, a bridge to a bus of PCI.
    link: Link,
    /// Its device can be put and taken out with the machine running.
    plugs: bool,
}

/// The number of the line of a device with this name.
pub(crate) fn line(lines: &[Lines], name: &str) -> Result<u16, Refused> {
    lines.iter().find(|l| l.name == name).map(|l| l.first).ok_or_else(|| Refused::new(format!("it has no line {name}")))
}

/// The machine with its memory, before anything is put in it. `below` says how much of so much goes under 4 GiB, with what the person said.
pub(crate) fn begin(wanted: &mut Wanted, below: impl Fn(u64, Option<u64>) -> u64) -> Result<(Arc<Machine>, u64, u64), Refused> {
    let parts = std::mem::take(&mut wanted.memory);
    let mut size = 0u64;
    for p in &parts {
        if p.start != size {
            return Err(Refused::new(format!("the memory has a hole at {size:#x}")));
        }
        size = size.checked_add(p.len).filter(|s| *s <= 1 << 46).ok_or_else(|| Refused::new("that is too much memory"))?;
    }
    if size < 1 << 20 {
        return Err(Refused::new("a PC needs 1 MiB of memory at least"));
    }
    let most = below(size, wanted.most_below);
    if most < 1 << 20 {
        return Err(Refused::new("max-ram-below-4g: 1 MiB at least"));
    }
    let (below, above) = (size.min(most), size.saturating_sub(most));

    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: wanted.held, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(RAM, Memory::new(parts)?);
    let show = |at, len, rank, shows, read_only| Window { space: Space::MEMORY, at, len, rank, shows, read_only, written: None };
    machine.window(0, Some(show(0, below, host::MEMORY, (RAM, 0), false)));
    machine.window(1, (above != 0).then(|| show(TOP, above, host::MEMORY, (RAM, below), false)));
    // Where there is nothing else, the bus.
    machine.window(2, Some(show(0, u64::MAX, host::UNDER, (Bus::ROOT.memory(), 0), false)));

    let rom = wanted.firmware.len() as u64;
    if rom != 0 {
        if !rom.is_multiple_of(0x10000) || rom > 16 << 20 {
            return Err(Refused::new(format!("a firmware of {rom} bytes: it has to be a multiple of 64 KiB, up to 16 MiB")));
        }
        let memory = Memory::new(vec![Part { start: 0, len: rom, file: None, read_only: false }])?;
        memory.write(0, &wanted.firmware).map_err(|_| Refused::new("the firmware does not fit"))?;
        machine.set_memory_of(FIRMWARE, memory);
        // It ends at 4 GiB, and its last 128 KiB are also seen under 1 MiB.
        let low = rom.min(0x20000);
        for (n, at, len, from) in [(3, TOP - rom, rom, 0), (4, 0x100000 - low, low, rom - low)] {
            machine.window(n, Some(Window { space: Bus::ROOT.memory(), at, len, rank: host::OVER, shows: (FIRMWARE, from), read_only: true, written: None }));
        }
    }
    Ok((machine, below, above))
}

impl Pc {
    pub(crate) fn new((machine, below, above): (Arc<Machine>, u64, u64), wanted: &Wanted, north: (Seat, Made), south: (Seat, Made)) -> Result<Pc, Refused> {
        let first = machine.add("north", north.1)?;
        let second = machine.add("south", south.1)?;
        let mut pc = Pc { machine, below, above, power: second.clone(), south: second.clone(), serials: Vec::new(), hpet: None, apic: None, feeds: Vec::new(), seats: vec![(north.0, first), (south.0, second)], ports: Vec::new() };
        if wanted.serials > 4 {
            return Err(Refused::new("a PC has 4 serial ports at most"));
        }
        for (n, (port, irq)) in [(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)].into_iter().take(wanted.serials).enumerate() {
            let slot = pc.chip(&format!("serial{n}"), &serial::KIND, &Options::default(), &[(0, port)], &[("irq", irq)])?;
            pc.serials.push(slot);
        }
        Ok(pc)
    }

    /// Puts a slow chip: at which port each of its areas is, and to which interrupt (0 to 15) each of its lines goes.
    pub fn chip(&self, name: &str, kind: &Kind, options: &Options, ports: &[(u16, u64)], interrupts: &[(&str, u16)]) -> Result<Arc<Slot>, Refused> {
        let made = kind.make(options)?;
        let joined = interrupts.iter().map(|(from, to)| Ok((line(&made.shape().lines_out, from)?, *to))).collect::<Result<Vec<_>, Refused>>()?;
        self.chip_made(name, made, ports, &joined)
    }
    pub(crate) fn chip_made(&self, name: &str, made: Made, ports: &[(u16, u64)], interrupts: &[(u16, u16)]) -> Result<Arc<Slot>, Refused> {
        let isa = line(&self.south.shape().lines_in, "isa")?;
        for (_, to) in interrupts {
            if *to > 15 {
                return Err(Refused::new(format!("{name}: there is no interrupt {to}")));
            }
        }
        let slot = self.machine.add(name, made)?;
        for (area, port) in ports {
            self.machine.place(&slot, *area, Some((Space::PORTS, *port)));
        }
        for (from, to) in interrupts {
            self.machine.join(&slot, *from, &self.south, isa + to);
        }
        Ok(slot)
    }
    /// The power is in a chip of its own, with its interrupt in line 9.
    pub(crate) fn power(&mut self, slot: Arc<Slot>) -> Result<(), Refused> {
        self.machine.join(&slot, line(&slot.shape().lines_out, "sci")?, &self.south, line(&self.south.shape().lines_in, "isa")? + 9);
        self.power = slot;
        Ok(())
    }

    /// Puts a device of PCI in its `bus`, the first one if nothing is said: at its `addr`, or in the first device that is free. Before the machine begins; then, `plug`.
    pub fn add(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        let bus = Bus::new(options.fitting("bus")?.unwrap_or(0))?;
        let link = if bus == Bus::ROOT {
            self.seats[0].0.link
        } else if let Some(p) = self.ports.iter().find(|p| p.bus == bus) {
            p.link
        } else {
            return Err(Refused::new(format!("{name}: there is no such bus")));
        };
        if options.text("addr").is_none() {
            // A port has one device, the first.
            let most = if link == Link::Port { 1 } else { 32 };
            let free = (0..most).find(|d| !self.seats.iter().any(|(s, _)| s.bus == bus && s.device() == *d)).ok_or_else(|| Refused::new(format!("{name}: there is no place left in the bus")))?;
            options.0.push(("addr".into(), format!("{free:x}")));
        }
        let link = match link {
            Link::Pci => "pci",
            Link::Root => "root",
            Link::Port => "port",
        };
        options.0.push(("link".into(), link.into()));
        let seat = Seat::of(&options)?;
        if seat.link == Link::Port && seat.device() != 0 {
            return Err(Refused::new(format!("{name}: behind a port there is only the device 0")));
        }
        if self.seats.iter().any(|(s, _)| (s.bus, s.devfn) == (seat.bus, seat.devfn)) {
            return Err(Refused::new(format!("{name}: {:02x}.{} is taken", seat.device(), seat.function())));
        }
        self.put(name, seat, kind.make(&options)?)
    }
    /// Puts one that is made already, in a place that is free.
    pub(crate) fn put(&mut self, name: &str, seat: Seat, made: Made) -> Result<Arc<Slot>, Refused> {
        let lines = FunctionLines::of(made.shape()).ok_or_else(|| Refused::new(format!("{name}: it is not of PCI")))?;
        let port = self.ports.iter().find(|p| p.bus == seat.bus).map(|p| p.slot.clone());
        let to = port.as_ref().unwrap_or(&self.south);
        let pins = line(&to.shape().lines_in, "pins")? + u16::from(seat.device()) * 4;
        let slot = self.machine.add(name, made)?;
        self.machine.join(&slot, lines.out, to, pins + u16::from(lines.pin));
        self.seats.push((seat, slot.clone()));
        if let Some(port) = &port {
            self.machine.join(port, line(&port.shape().lines_out, "bus-reset")?, &slot, lines.reset);
            if seat.link == Link::Port {
                self.machine.join(port, line(&port.shape().lines_out, "bus-off")?, &slot, lines.off);
                self.there(port, seat.bus)?;
            }
        }
        Ok(slot)
    }
    /// Tells a port whether it has a device: once its function 0 is there, for all of them.
    fn there(&self, port: &Arc<Slot>, bus: Bus) -> Result<(), Refused> {
        let there = self.seats.iter().any(|(s, _)| s.bus == bus && s.devfn == 0);
        self.machine.set_line(port, line(&port.shape().lines_in, "there")?, there);
        Ok(())
    }

    /// Puts a port of PCI Express in the first bus, and gives the number of the bus behind it, for the `bus` of others. Its options are those of `rootport`.
    pub fn port(&mut self, name: &str, options: Options) -> Result<u16, Refused> {
        if self.seats[0].0.link != Link::Root || options.text("bus").is_some_and(|b| b != "0") {
            return Err(Refused::new(format!("{name}: a port hangs from the first bus of a machine with PCI Express")));
        }
        self.behind(name, &rootport::KIND, options, Link::Port)
    }
    /// The same with a bridge to a bus of PCI, with 32 places, in any bus that is not of a port. Its options are those of `pcibridge`.
    pub fn bridge(&mut self, name: &str, options: Options) -> Result<u16, Refused> {
        self.behind(name, &pcibridge::KIND, options, Link::Pci)
    }
    fn behind(&mut self, name: &str, kind: &Kind, mut options: Options, link: Link) -> Result<u16, Refused> {
        let number = (1..).find(|n| Bus::new(*n).is_ok_and(|b| !self.ports.iter().any(|p| p.bus == b))).unwrap_or(u16::MAX);
        let bus = Bus::new(number)?;
        options.0.retain(|(n, _)| n != "behind");
        options.0.push(("behind".into(), number.to_string()));
        let plugs = link == Link::Port && options.yes("hotplug")?.unwrap_or(true);
        let slot = self.add(name, kind, options)?;
        let seat = self.seats.last().map(|s| s.0).ok_or_else(|| Refused::new("it is in no bus"))?;
        let to = self.ports.iter().find(|p| p.bus == seat.bus).map_or(&self.south, |p| &p.slot);
        let pins = line(&to.shape().lines_in, "pins")? + u16::from(seat.device()) * 4;
        for pin in 0..4 {
            self.machine.join(&slot, line(&slot.shape().lines_out, "behind")? + pin, to, pins + pin);
        }
        self.ports.push(Port { bus, slot, link, plugs });
        Ok(number)
    }
    /// Puts a device behind a port with the machine running. Its other functions first and the 0 at the end: then the guest is told of all.
    pub fn plug(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        let bus = Bus::new(options.fitting("bus")?.unwrap_or(0))?;
        let port = self.ports.iter().find(|p| p.bus == bus).ok_or_else(|| Refused::new(format!("{name}: Bus '{}' does not support hotplugging", bus.number())))?;
        if !port.plugs {
            return Err(Refused::new(format!("Hot-plug failed: unsupported by the port device '{}'", port.slot.name())));
        }
        let slot = self.add(name, kind, options)?;
        self.machine.reset(&slot, Reset::On);
        Ok(slot)
    }
    /// Asks the guest to let a device go. True if it did not have to be asked, and it is out. If not, the port says it with `ejected`, and then `remove` takes out all the functions that were behind.
    pub fn unplug(&mut self, slot: &Arc<Slot>) -> Result<bool, Refused> {
        let of = |seats: &[(Seat, Arc<Slot>)], slot: &Arc<Slot>| seats.iter().find(|(_, s)| Arc::ptr_eq(s, slot)).map(|(s, _)| *s);
        let seat = of(&self.seats, slot).ok_or_else(|| Refused::new("it is in no bus"))?;
        let port = self.ports.iter().find(|p| p.bus == seat.bus).ok_or_else(|| Refused::new(format!("Bus '{}' does not support hotplugging", seat.bus.number())))?;
        if !port.plugs {
            return Err(Refused::new(format!("Hot-unplug failed: unsupported by the port device '{}'", port.slot.name())));
        }
        let port = port.slot.clone();
        let at = of(&self.seats, &port).ok_or_else(|| Refused::new("its port is in no bus"))?;
        if !self.seats.iter().any(|(s, _)| s.bus == seat.bus && s.devfn == 0) {
            self.remove(slot);
            return Ok(true);
        }
        let mut registers = [0; 4];
        self.machine.door().read(at.bus.config(), u64::from(at.devfn) << 12 | rootport::SLOT_AT, &mut registers);
        match rootport::slot(u32::from_le_bytes(registers)) {
            rootport::Slot::Locked => Err(Refused::new("slot is electromechanically locked")),
            rootport::Slot::Busy => Err(Refused::new("Hot-unplug failed: guest is busy (power indicator blinking)")),
            rootport::Slot::Off => {
                self.empty(seat.bus);
                Ok(true)
            }
            rootport::Slot::On => {
                let button = line(&port.shape().lines_in, "button")?;
                self.machine.set_line(&port, button, true);
                self.machine.set_line(&port, button, false);
                Ok(false)
            }
        }
    }
    /// Takes out all that is behind a port, whose number is that of its bus.
    pub fn empty(&mut self, bus: Bus) {
        let gone: Vec<_> = self.seats.iter().filter(|(s, _)| s.bus == bus).map(|(_, d)| d.clone()).collect();
        for slot in gone {
            self.remove(&slot);
        }
    }
    /// Takes one out at once, whether the guest agrees or not.
    pub fn remove(&mut self, slot: &Arc<Slot>) {
        let bus = self.seats.iter().find(|(_, s)| Arc::ptr_eq(s, slot)).map(|(s, _)| s.bus);
        self.seats.retain(|(_, s)| !Arc::ptr_eq(s, slot));
        self.machine.remove(slot);
        if let Some(port) = self.ports.iter().find(|p| Some(p.bus) == bus && p.link == Link::Port) {
            // It only fails if it is no port, and then it was not joined.
            let _ = self.there(&port.slot, port.bus);
        }
    }
    /// Who is told that the guest let go what is behind a port: `Sink::message`, with the number of the bus as the line. It is called from inside the machine: whoever hears it does the rest later.
    pub fn ejected(&self, to: &Arc<dyn Sink>) -> Result<(), Refused> {
        for p in self.ports.iter().filter(|p| p.link == Link::Port) {
            self.machine.join_sink(&p.slot, line(&p.slot.shape().lines_out, "ejected")?, to.clone(), p.bus.number());
        }
        Ok(())
    }
    /// The seat of the bridge to the processors.
    pub(crate) fn first(&self) -> Seat {
        self.seats[0].0
    }
    /// The bus that is behind it, and whether things are plugged there.
    pub(crate) fn behind_of(&self, slot: &Arc<Slot>) -> Option<(Bus, bool)> {
        self.ports.iter().find(|p| Arc::ptr_eq(&p.slot, slot)).map(|p| (p.bus, p.plugs))
    }
    /// What is in all the buses, in the order in which it was put.
    pub fn seats(&self) -> impl Iterator<Item = (Seat, &Arc<Slot>)> {
        self.seats.iter().map(|(s, d)| (*s, d))
    }

    /// What a firmware does before anything else, for a kernel that is started without one: after each reset, before the processors run. ACPI is on with its registers at 0x600, the pins of the bus have interrupts 10 and 11,
    /// q35 has its configuration in the memory at 0xB0000000, and from 0xC0000 to 1 MiB there is memory. What the BARs and the bridges have is for the kernel to say.
    pub fn without_firmware(&self) {
        let mut door = self.machine.door();
        let mut set = |devfn: u64, at: u64, bytes: &[u8]| door.write(Bus::ROOT.config(), devfn << 12 | at, bytes);
        let routes = [10, 10, 11, 11];
        let on = if self.seats[0].0.link == Link::Root {
            set(0, 0x64, &[0; 4]);
            set(0, 0x60, &0xb000_0001u32.to_le_bytes());
            set(0, 0x90, &[0x30, 0x33, 0x33, 0x33]);
            set(0, 0x94, &[0x33, 0x33]);
            set(0, 0x96, &[0x33]);
            set(0xf8, 0x40, &0x601u32.to_le_bytes());
            set(0xf8, 0x44, &[0x80]);
            set(0xf8, 0x60, &routes);
            set(0xf8, 0x68, &routes);
            2
        } else {
            set(0, 0x59, &[0x30]);
            set(0, 0x5a, &[0x33, 0x33]);
            set(0, 0x5c, &[0x33; 4]);
            set(0x08, 0x60, &routes);
            set(0x0b, 0x40, &0x601u32.to_le_bytes());
            set(0x0b, 0x80, &[1]);
            0xf1
        };
        door.write(Space::PORTS, 0xb2, &[on]);
        // Those two are of level. With the 8259 in the kernel nobody of ours hears it.
        door.write(Space::PORTS, 0x4d1, &[0x0c]);
    }

    /// Where the interrupts end: lines 0 to 23 of `to`, the first 16 for both controllers.
    pub fn interrupts(&self, to: Arc<dyn Sink>) {
        for (from, out, gsi) in self.lines() {
            self.machine.join_sink(&from, out, to.clone(), gsi);
        }
    }
    /// Several can be of one interrupt.
    pub(crate) fn lines(&self) -> Vec<(Arc<Slot>, u16, u16)> {
        let south = self.south.shape().lines_out.iter().filter(|l| l.name == "gsi").flat_map(|l| (0..l.count).map(|n| (self.south.clone(), l.first + n, n)));
        south.chain(self.feeds.iter().cloned()).collect()
    }
    /// Who is told of each SMI and of the order to suspend: `Sink::message` with line 0 or 1. What the numbers are is in the bridge.
    pub fn orders(&self, to: Arc<dyn Sink>) -> Result<(), Refused> {
        for (n, name) in ["smi", "suspend"].into_iter().enumerate() {
            self.machine.join_sink(&self.power, line(&self.power.shape().lines_out, name)?, to.clone(), n as u16);
        }
        Ok(())
    }
}
