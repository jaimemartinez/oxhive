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
use crate::board::{Buses, Outside, bus_of};
use crate::versions::{self, Version};
use oxhive_engine_base::{Kind, Lines, Machine, Made, Memory, Options, Part, Refused, Reset, Sink, Slot, Space, Window};
use oxhive_engine_chips::serial;
use oxhive_engine_drives::ata;
use oxhive_engine_pci::host::{self, RAM};
use oxhive_engine_pci::{Bus, FunctionLines, Link, Seat, pcibridge, plugging, rootport};
use std::sync::{Arc, OnceLock};

const GIB: u64 = 1 << 30;
const TOP: u64 = 4 * GIB;
/// The memory where the firmware is.
const FIRMWARE: Space = Space(11);
const EMPTY: u64 = 128 << 10;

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
    /// What is plugged is told by the tables of ACPI, with `Pc::ready`: in the first bus of `pc`, in every bridge and behind every port. Without it, only the ports tell it, by themselves.
    pub acpi_plugs: bool,
    /// The version of the machine; without one, the last.
    pub version: Option<Version>,
    /// Options for all the devices of a type, also those that the board puts, as type, name and value (`-global`): they count over what the version says, and under what is said of one device.
    pub globals: Vec<(String, String, String)>,
    /// The drives of the controller that the board has: of `q35`, one in each of its 6 ports; of `pc` and `isapc`, the two of each of its 2 cables.
    pub drives: Vec<Option<ata::Setup>>,
    /// The controller of floppies, and what each of its two drives takes. Without it there is none.
    pub floppy: Option<oxhive_engine_chips::floppy::Setup>,
    /// The port of VMware and its mouse, in the space `VMWARE`: only if whoever has the processors attends to it.
    pub vmware: Option<oxhive_engine_chips::vmport::Setup>,
    /// The clock goes on only with `Machine::step`: for tests.
    pub held: bool,
    /// Without the HPET (`hpet=off`).
    pub no_hpet: bool,
}

impl Wanted {
    /// Whether what is plugged is told by ACPI if nobody says otherwise, for `acpi_plugs`: by the version, and by the globals of the chip that has the power.
    pub fn plugs_by_acpi(&self, q35: bool) -> Result<bool, Refused> {
        let (last, chip) = if q35 { (Version::LAST_Q35, "ICH9-LPC") } else { (Version::LAST_PC, "PIIX4_PM") };
        Ok(self.says(last, &[chip]).yes("acpi-pci-hotplug-with-bridge-support")?.unwrap_or(true))
    }
    /// What the version and the globals say of these types. The last one counts.
    pub(crate) fn says(&self, last: Version, types: &[&str]) -> Options {
        says(self.version.unwrap_or(last), &self.globals, types)
    }
    /// The drives, for a controller with so many places.
    pub(crate) fn drives(&self, places: usize) -> Result<Vec<Option<ata::Setup>>, Refused> {
        let mut all = self.drives.clone();
        if all.len() > places {
            return Err(Refused::new(format!("there are places for {places} drives")));
        }
        all.resize(places, None);
        Ok(all)
    }
}
fn says(version: Version, globals: &[(String, String, String)], types: &[&str]) -> Options {
    let theirs = globals.iter().filter(|g| types.contains(&g.0.as_str())).map(|g| (g.1.clone(), g.2.clone()));
    Options(version.changes(types).map(|(n, v)| (n.to_string(), v.to_string())).chain(theirs).collect())
}

/// A PC with its first bus. What it lacks is put with `add`; then `machine.reset_all(Reset::On)`, and it can begin.
pub struct Pc {
    pub machine: Arc<Machine>,
    pub version: Version,
    globals: Vec<(String, String, String)>,
    /// How much of the memory is under 4 GiB, and how much from there on.
    pub below: u64,
    pub above: u64,
    /// The bridge to the slow chips, that has the interrupts.
    pub south: Arc<Slot>,
    /// Who has the power: the registers of ACPI, the button and what is plugged.
    pub power: Arc<Slot>,
    pub serials: Vec<Arc<Slot>>,
    /// The controllers of `Wanted::drives`, each one with as many places: it asks for each drive by its place in it.
    pub disks: Vec<Arc<Slot>>,
    /// It asks for its two drives by their number.
    pub floppy: Option<Arc<Slot>>,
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
    /// The registers with which ACPI plugs, and the buses by the number that they have there: from `ready` on.
    plugging: Option<Arc<Slot>>,
    numbers: Arc<OnceLock<Vec<Bus>>>,
    /// Those that never go.
    fixed: Vec<Arc<Slot>>,
    /// The number of some cards for the guest (`acpi-index`).
    cards: Vec<(Arc<Slot>, u32)>,
    /// Who is told of what the guest lets go.
    hears: Option<Arc<dyn Sink>>,
    /// What has been taken out since somebody asked.
    out: Vec<Arc<Slot>>,
    /// What only the small machine has.
    pub small: Option<crate::microvm::Small>,
}

/// The guest lets go a place of a bus by the number of the tables, and here it is said with that of the machine.
struct Named {
    to: Arc<dyn Sink>,
    numbers: Arc<OnceLock<Vec<Bus>>>,
}
impl Sink for Named {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        let bus = self.numbers.get().zip(usize::try_from(at).ok()).and_then(|(all, n)| all.get(n));
        bus.is_some_and(|bus| self.to.message(bus.number(), data, 0))
    }
}

struct Port {
    /// The one behind it.
    bus: Bus,
    slot: Arc<Slot>,
    /// What kind of bus it is.
    link: Link,
    /// Its device can be put and taken out with the machine running.
    plugs: bool,
    /// Of a slot of PCI Express, its chassis and its number.
    place: Option<(u8, u16)>,
    /// Where its registers are in the configuration.
    at: Option<u64>,
}

impl Port {
    fn closed(&self, what: &str) -> Refused {
        match self.link {
            Link::Pci => Refused::new("standard hotplug controller has been disabled for this pci-bridge"),
            _ => Refused::new(format!("{what} failed: unsupported by the port device '{}'", self.slot.name())),
        }
    }
}

fn unsupported() -> Refused {
    Refused::new("Unsupported bus. Bus doesn't have property 'acpi-pcihp-bsel' set")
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

    // The firmware, and after it the 128 KiB of a ROM that is empty, at 0xC0000.
    let rom = wanted.firmware.len() as u64;
    let memory = Memory::new(vec![Part { start: 0, len: rom.min(16 << 20) + EMPTY, file: None, read_only: false }])?;
    let seen = |at, len, from| Some(Window { space: Bus::ROOT.memory(), at, len, rank: host::OVER, shows: (FIRMWARE, from), read_only: true, written: None });
    machine.window(5, seen(0xc0000, EMPTY, rom));
    if rom != 0 {
        if !rom.is_multiple_of(0x10000) || rom > 16 << 20 {
            return Err(Refused::new(format!("a firmware of {rom} bytes: it has to be a multiple of 64 KiB, up to 16 MiB")));
        }
        memory.write(0, &wanted.firmware).map_err(|_| Refused::new("the firmware does not fit"))?;
        // It ends at 4 GiB, and its last 128 KiB are also seen under 1 MiB.
        let low = rom.min(0x20000);
        for (n, at, len, from) in [(3, TOP - rom, rom, 0), (4, 0x100000 - low, low, rom - low)] {
            machine.window(n, seen(at, len, from));
        }
    }
    machine.set_memory_of(FIRMWARE, memory);
    Ok((machine, below, above))
}

impl Pc {
    pub(crate) fn new((machine, below, above): (Arc<Machine>, u64, u64), wanted: &Wanted, north: (Seat, Made), south: (Seat, Made)) -> Result<Pc, Refused> {
        let first = machine.add("north", north.1)?;
        let second = machine.add("south", south.1)?;
        let last = if north.0.link == Link::Root { Version::LAST_Q35 } else { Version::LAST_PC };
        let version = wanted.version.unwrap_or(last);
        if version.q35 != last.q35 {
            return Err(Refused::new(format!("{version} is of the other board")));
        }
        let mut pc = Pc { machine, version, globals: wanted.globals.clone(), below, above, power: second.clone(), south: second.clone(), serials: Vec::new(), disks: Vec::new(), floppy: None, hpet: None, apic: None, feeds: Vec::new(), seats: vec![(north.0, first), (south.0, second)], ports: Vec::new(), plugging: None, numbers: Arc::default(), fixed: Vec::new(), cards: Vec::new(), hears: None, out: Vec::new(), small: None };
        pc.serial_ports(wanted.serials)?;
        Ok(pc)
    }
    pub(crate) fn serial_ports(&mut self, count: usize) -> Result<(), Refused> {
        if count > 4 {
            return Err(Refused::new("a PC has 4 serial ports at most"));
        }
        for (n, (port, irq)) in [(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)].into_iter().take(count).enumerate() {
            let slot = self.chip(&format!("serial{n}"), &serial::KIND, &Options::default(), &[(0, port)], &[("irq", irq)])?;
            self.serials.push(slot);
        }
        Ok(())
    }

    /// Without PCI, if there is no `north`: only chips are put in it then.
    pub(crate) fn small(machine: Arc<Machine>, (below, above): (u64, u64), wanted: &Wanted, north: Option<(Seat, Made)>, south: Arc<Slot>, power: Arc<Slot>) -> Result<Pc, Refused> {
        let seats = north.map(|(seat, made)| Ok((seat, machine.add("north", made)?))).transpose()?;
        // It has no versions of its own.
        Ok(Pc { machine, version: Version::LAST_Q35, globals: wanted.globals.clone(), below, above, power, south, serials: Vec::new(), disks: Vec::new(), hpet: None, apic: None, floppy: None, feeds: Vec::new(), seats: seats.into_iter().collect(), ports: Vec::new(), plugging: None, numbers: Arc::default(), fixed: Vec::new(), cards: Vec::new(), hears: None, out: Vec::new(), small: None })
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

    /// Puts a device of PCI in its `bus`, the first one if nothing is said: at its `addr`, or in the first device that is free. A bus is said by the name of the bridge or port that it is behind, by its number, or as `pcie.0`
    /// and `pci.0`, the first. A bridge or a port brings its own bus. Before the machine begins; then, `plug`.
    pub fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        let slot = self.quiet(name, kind, options)?;
        self.there(&slot);
        Ok(slot)
    }
    /// The same, and the port that it is behind does not know yet.
    fn quiet(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        if kind.options.iter().any(|o| o.name == "behind") { self.behind(name, kind, options).map(|b| b.1) } else { self.alone(name, kind, options) }
    }
    /// The name of a bus: that of what it is behind.
    fn name_of(&self, bus: Bus) -> &str {
        let first = if self.first().link == Link::Root { "pcie.0" } else { "pci.0" };
        self.ports.iter().find(|p| p.bus == bus).map_or(first, |p| p.slot.name())
    }
    fn no_plugs(&self, bus: Bus) -> Refused {
        Refused::new(format!("Bus '{}' does not support hotplugging", self.name_of(bus)))
    }
    /// The bus that the options say.
    fn bus(&self, name: &str, options: &Options) -> Result<Bus, Refused> {
        if self.seats.is_empty() {
            return Err(Refused::new(format!("{name}: there is no bus of PCI")));
        }
        let first = self.name_of(Bus::ROOT);
        match options.text("bus") {
            None => Ok(Bus::ROOT),
            Some(b) if b == first => Ok(Bus::ROOT),
            Some(b) => match self.ports.iter().find(|p| p.slot.name() == b) {
                Some(p) => Ok(p.bus),
                None => match b.parse().ok().and_then(|n| Bus::new(n).ok()).filter(|n| *n == Bus::ROOT || self.ports.iter().any(|p| p.bus == *n)) {
                    Some(n) => Ok(n),
                    None => Err(Refused::new(format!("{name}: Bus '{b}' not found"))),
                },
            },
        }
    }
    /// What the version of the machine changes in this kind of device, but for what a person said.
    pub(crate) fn older(&self, kind: &Kind, options: &mut Options) {
        let types = versions::types(kind.name);
        let types: Vec<_> = types.iter().map(String::as_str).collect();
        let mut all = says(self.version, &self.globals, &types).0;
        all.retain(|(n, _)| options.text(n).is_none() && kind.options.iter().any(|o| o.name == n));
        options.0.extend(all);
    }
    fn alone(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        let index = options.fitting("acpi-index")?.unwrap_or(0);
        if index != 0 && self.cards.iter().any(|(_, n)| *n == index) {
            return Err(Refused::new(format!("{name}: there is another card with acpi-index={index}")));
        }
        options.0.retain(|(n, _)| n != "acpi-index");
        let bus = self.bus(name, &options)?;
        options.0.retain(|(n, _)| n != "bus" && n != "link");
        options.0.push(("bus".into(), bus.number().to_string()));
        let link = self.ports.iter().find(|p| p.bus == bus).map_or(self.first().link, |p| p.link);
        if options.text("addr").is_none() {
            // A port has one device, the first.
            let most = if link == Link::Port { 1 } else { 32 };
            let least = u8::from(self.counts_from_1(bus));
            let free = (least..most).find(|d| !self.seats.iter().any(|(s, _)| s.bus == bus && s.device() == *d)).ok_or_else(|| Refused::new(format!("{name}: there is no place left in the bus")))?;
            options.0.push(("addr".into(), format!("{free:x}")));
        }
        self.older(kind, &mut options);
        let link = match link {
            Link::Pci => "pci",
            Link::Root => "root",
            Link::Port => "port",
            Link::Switch => "switch",
        };
        options.0.push(("link".into(), link.into()));
        let seat = Seat::of(&options)?;
        if seat.link == Link::Port && seat.device() != 0 {
            return Err(Refused::new(format!("{name}: behind a port there is only the device 0")));
        }
        if seat.device() == 0 && self.plugging.is_none() && self.counts_from_1(bus) {
            return Err(Refused::new("Unsupported PCI slot 0 for standard hotplug controller. Valid slots are between 1 and 31."));
        }
        if self.seats.iter().any(|(s, _)| (s.bus, s.devfn) == (seat.bus, seat.devfn)) {
            return Err(Refused::new(format!("{name}: {:02x}.{} is taken", seat.device(), seat.function())));
        }
        let slot = self.put(name, seat, kind.make(&options)?)?;
        if index != 0 {
            self.cards.push((slot.clone(), index));
            self.tell_index(&slot)?;
        }
        Ok(slot)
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
            }
        }
        Ok(slot)
    }
    /// Tells the port or the bridge that a device is behind that it is there.
    fn there(&self, slot: &Arc<Slot>) {
        if let Some((seat, port)) = self.seat_of(slot).and_then(|s| self.ports.iter().find(|p| p.bus == s.bus).map(|p| (s, p))) {
            self.tell_there(&port.slot, seat);
        }
    }
    /// Tells a port or a bridge whether it has a device in that place: once its function 0 is there, for all of them.
    fn tell_there(&self, port: &Arc<Slot>, seat: Seat) {
        let there = self.seats.iter().any(|(s, _)| s.bus == seat.bus && s.device() == seat.device() && s.function() == 0);
        // Those that plug nothing have no such line.
        if let Ok(first) = line(&port.shape().lines_in, "there") {
            self.machine.set_line(port, first + u16::from(seat.device()), there);
        }
    }

    /// Puts a port of PCI Express in the first bus, and gives the number of the bus behind it, for the `bus` of others. Its options are those of `rootport`.
    pub fn port(&mut self, name: &str, options: Options) -> Result<u16, Refused> {
        let (number, slot) = self.behind(name, &rootport::KIND, options)?;
        self.there(&slot);
        Ok(number)
    }
    /// The same with a bridge to a bus of PCI, with 32 places. Its options are those of `pcibridge`.
    pub fn bridge(&mut self, name: &str, options: Options) -> Result<u16, Refused> {
        let (number, slot) = self.behind(name, &pcibridge::KIND, options)?;
        self.there(&slot);
        Ok(number)
    }
    /// One that has a bus behind.
    fn behind(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<(u16, Arc<Slot>), Refused> {
        let refused = |why: String| Err(Refused::new(why));
        let at = self.bus(name, &options)?;
        let before = self.ports.iter().find(|p| p.bus == at).map_or(self.first().link, |p| p.link);
        // What there is behind, and where it can be.
        let (link, what) = match kind.name {
            "pcie-root-port" | "ioh3420" if before == Link::Root => (Link::Port, "hotplug"),
            "xio3130-downstream" if before == Link::Switch => (Link::Port, "hotplug"),
            "x3130-upstream" if matches!(before, Link::Root | Link::Port) => (Link::Switch, ""),
            "pcie-pci-bridge" if before != Link::Pci => (Link::Pci, "shpc"),
            "pci-bridge" => (Link::Pci, "shpc"),
            "i82801b11-bridge" => (Link::Pci, ""),
            _ => return refused(format!("{name}: {} cannot be in that bus", kind.name)),
        };
        let number = (1..).find(|n| Bus::new(*n).is_ok_and(|b| !self.ports.iter().any(|p| p.bus == b))).unwrap_or(u16::MAX);
        let bus = Bus::new(number)?;
        self.older(kind, &mut options);
        options.0.retain(|(n, _)| n != "behind");
        options.0.push(("behind".into(), number.to_string()));
        let plugs = !what.is_empty() && options.yes(what)?.unwrap_or(true);
        // The slots of all the ports are of different numbers, for people.
        let place = (link == Link::Port).then_some((options.fitting::<u8>("chassis")?.unwrap_or(0), options.fitting::<u16>("slot")?.unwrap_or(0)));
        if place.is_some() && self.ports.iter().any(|p| p.place == place) {
            return refused("Can't add chassis slot, error -16".into());
        }
        if self.plugging.is_some() && !what.is_empty() {
            options.0.push(("quiet".into(), "on".into()));
        }
        let slot = self.alone(name, kind, options)?;
        let seat = self.seats.last().map(|s| s.0).ok_or_else(|| Refused::new("it is in no bus"))?;
        let to = self.ports.iter().find(|p| p.bus == seat.bus).map_or(&self.south, |p| &p.slot);
        let pins = line(&to.shape().lines_in, "pins")? + u16::from(seat.device()) * 4;
        for pin in 0..4 {
            self.machine.join(&slot, line(&slot.shape().lines_out, "behind")? + pin, to, pins + pin);
        }
        self.ports.push(Port { bus, slot: slot.clone(), link, plugs, place, at: rootport::slot_at(kind.name) });
        self.hear_port(self.ports.len() - 1);
        Ok((number, slot))
    }
    /// It is behind a bridge with its own controller, that has no place 0.
    fn counts_from_1(&self, bus: Bus) -> bool {
        self.ports.iter().any(|p| p.bus == bus && p.link == Link::Pci && p.plugs)
    }
    /// Once all that the machine begins with is there, before its first reset: with `acpi_plugs` the buses get the number that they have in the tables, for ever. One that is put later has none.
    pub fn ready(&mut self) -> Result<(), Refused> {
        let Some(registers) = self.plugging.clone().filter(|_| self.numbers.get().is_none()) else { return Ok(()) };
        let mut buses = Vec::new();
        self.number(Bus::ROOT, self.first().link != Link::Root, &mut buses);
        if buses.len() > plugging::BUSES {
            return Err(Refused::new(format!("there are more than {} buses where devices are plugged", plugging::BUSES)));
        }
        self.fixed.extend(self.ports.iter().map(|p| p.slot.clone()));
        let may = line(&registers.shape().lines_in, "may")?;
        for (n, bus) in (0..).zip(&buses) {
            let stay = self.seats.iter().filter(|(s, d)| s.bus == *bus && self.stays(d)).fold(0u32, |all, (s, _)| all | 1 << s.device());
            self.machine.message(&registers, may, n, (!stay).into());
        }
        let _ = self.numbers.set(buses);
        for (slot, _) in &self.cards {
            self.tell_index(slot)?;
        }
        Ok(())
    }
    /// The last bridge that was put goes first, and each bus before those behind it.
    fn number(&self, bus: Bus, plugs: bool, out: &mut Vec<Bus>) {
        if plugs {
            out.push(bus);
        }
        for p in self.ports.iter().rev().filter(|p| self.seat_of(&p.slot).is_some_and(|s| s.bus == bus)) {
            // A bridge without its own controller is plugged by ACPI all the same.
            self.number(p.bus, p.link == Link::Pci || p.plugs, out);
        }
    }
    pub(crate) fn numbers(&self) -> Vec<Bus> {
        self.numbers.get().cloned().unwrap_or_default()
    }
    /// Never taken out: what makes the machine, and the bridges that it began with.
    pub(crate) fn stays(&self, slot: &Arc<Slot>) -> bool {
        self.fixed.iter().any(|f| Arc::ptr_eq(f, slot))
    }
    pub(crate) fn index_of(&self, slot: &Arc<Slot>) -> u32 {
        self.cards.iter().find(|(c, _)| Arc::ptr_eq(c, slot)).map_or(0, |c| c.1)
    }
    fn seat_of(&self, slot: &Arc<Slot>) -> Option<Seat> {
        self.seats.iter().find(|(_, s)| Arc::ptr_eq(s, slot)).map(|(s, _)| *s)
    }
    /// Where a card is, bridge after bridge, as whoever names something by its place says it: `0000:00:02.0:00.0`.
    pub fn path_of(&self, slot: &Arc<Slot>) -> Option<String> {
        let mut seat = self.seat_of(slot)?;
        let mut path = String::new();
        // No bridge is behind itself, but nobody has to believe it.
        for _ in 0..=self.ports.len() {
            path = format!(":{:02x}.{:x}{path}", seat.device(), seat.function());
            match self.ports.iter().find(|p| p.bus == seat.bus) {
                Some(p) => seat = self.seat_of(&p.slot)?,
                None => break,
            }
        }
        Some(format!("0000:00{path}"))
    }
    /// The registers of ACPI, and the number that they give to this bus.
    fn registers(&self, bus: Bus) -> Option<(&Arc<Slot>, u64)> {
        let n = self.numbers.get()?.iter().position(|b| *b == bus)?;
        self.plugging.as_ref().map(|r| (r, n as u64))
    }
    fn tell_index(&self, slot: &Arc<Slot>) -> Result<(), Refused> {
        if let Some(seat) = self.seat_of(slot).filter(|s| s.function() == 0)
            && let Some((registers, bus)) = self.registers(seat.bus)
        {
            let index = line(&registers.shape().lines_in, "index")?;
            self.machine.message(registers, index, bus, u64::from(self.index_of(slot)) << 32 | u64::from(seat.device()));
        }
        Ok(())
    }
    /// The end of the making of a machine: what there is stays. `port` is where the registers of ACPI go.
    pub(crate) fn made(&mut self, wanted: &Wanted, port: u64) -> Result<(), Refused> {
        self.fixed = self.seats.iter().map(|(_, s)| s.clone()).collect();
        if wanted.acpi_plugs {
            let slot = self.machine.add("acpi-pci-hotplug", plugging::KIND.make(&Options::default())?)?;
            self.machine.place(&slot, 0, Some((Space::PORTS, port)));
            // Among the events of ACPI, that of PCI is the 1.
            self.machine.join(&slot, line(&slot.shape().lines_out, "event")?, &self.power, line(&self.power.shape().lines_in, "gpe")? + 1);
            self.plugging = Some(slot);
        }
        Ok(())
    }

    /// Puts a device with the machine running, behind a port or, with `acpi_plugs`, in any bus with a number. Its other functions first and the 0 at the end: then the guest is told of all.
    pub fn plug(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        self.plug_with(name, kind, options, |_| Ok(()))
    }
    /// The same, with what has to be done once it is in its place and before it is turned on and the guest is told: whatever is outside of it. If that fails nothing of it is left.
    pub fn plug_with(&mut self, name: &str, kind: &Kind, options: Options, outside: impl FnOnce(&Arc<Slot>) -> Result<(), Refused>) -> Result<Arc<Slot>, Refused> {
        let bus = self.bus(name, &options)?;
        let port = self.ports.iter().find(|p| p.bus == bus);
        if port.is_none() && self.first().link == Link::Root {
            return Err(self.no_plugs(bus));
        }
        let put = match (&self.plugging, port) {
            (Some(_), _) => {
                let (registers, n) = self.registers(bus).ok_or_else(unsupported)?;
                Some((registers.clone(), line(&registers.shape().lines_in, "put")?, n))
            }
            (None, None) => return Err(self.no_plugs(bus)),
            (None, Some(port)) if !port.plugs => return Err(port.closed("Hot-plug")),
            (None, Some(_)) => None,
        };
        let slot = self.quiet(name, kind, options)?;
        if let Err(why) = outside(&slot) {
            self.remove(&slot);
            // It never was of the machine.
            self.out.retain(|s| !Arc::ptr_eq(s, &slot));
            return Err(why);
        }
        self.machine.reset(&slot, Reset::On);
        self.there(&slot);
        if let (Some((registers, put, n)), Some(seat)) = (put, self.seat_of(&slot).filter(|s| s.function() == 0)) {
            self.machine.message(&registers, put, n, seat.device().into());
        }
        Ok(slot)
    }
    /// Whether the guest has some seconds to answer, in which it is not asked again: behind a port of PCI Express that is not plugged by ACPI.
    pub fn has_time(&self, slot: &Arc<Slot>) -> bool {
        self.plugging.is_none() && self.seat_of(slot).is_some_and(|s| s.link == Link::Port)
    }
    /// The buses that ACPI knows, in the order of their numbers. One that was put later is not there, though it would be if the machine had begun with it.
    pub fn plugged_by_acpi(&self) -> Vec<u16> {
        self.numbers().iter().map(|b| b.number()).collect()
    }
    /// Asks the guest to let a device go. True if it did not have to be asked, and it is out. If not, it is said by `ejected`, and then `let_go` takes it out with all the functions of its place.
    pub fn unplug(&mut self, slot: &Arc<Slot>) -> Result<bool, Refused> {
        let seat = self.seat_of(slot).ok_or_else(|| Refused::new("it is in no bus"))?;
        if self.stays(slot) {
            return Err(Refused::new(format!("{}: it cannot be taken out while the machine runs", slot.name())));
        }
        if seat.bus == Bus::ROOT && self.first().link == Link::Root {
            return Err(self.no_plugs(seat.bus));
        }
        if self.plugging.is_some() {
            let (registers, n) = self.registers(seat.bus).ok_or_else(unsupported)?;
            self.machine.message(registers, line(&registers.shape().lines_in, "ask")?, n, seat.device().into());
            return Ok(false);
        }
        let port = self.ports.iter().find(|p| p.bus == seat.bus).ok_or_else(|| self.no_plugs(seat.bus))?;
        if !port.plugs {
            return Err(port.closed("Hot-unplug"));
        }
        let (port, link, at_slot) = (port.slot.clone(), port.link, port.at);
        let at = self.seat_of(&port).ok_or_else(|| Refused::new("its port is in no bus"))?;
        if !self.seats.iter().any(|(s, _)| s.bus == seat.bus && s.device() == seat.device() && s.function() == 0) {
            self.remove(slot);
            return Ok(true);
        }
        let press = |device: u8| -> Result<(), Refused> {
            let button = line(&port.shape().lines_in, "button")? + u16::from(device);
            self.machine.set_line(&port, button, true);
            self.machine.set_line(&port, button, false);
            Ok(())
        };
        if link == Link::Pci {
            // Its controller looks at how the place is: if it is off already it lets it go at once.
            press(seat.device())?;
            return Ok(false);
        }
        let mut registers = [0; 4];
        let at_slot = at_slot.ok_or_else(unsupported)?;
        self.machine.door().read(at.bus.config(), u64::from(at.devfn) << 12 | at_slot, &mut registers);
        match rootport::slot(u32::from_le_bytes(registers)) {
            rootport::Slot::Locked => Err(Refused::new("slot is electromechanically locked")),
            rootport::Slot::Busy => Err(Refused::new("Hot-unplug failed: guest is busy (power indicator blinking)")),
            rootport::Slot::Off => {
                self.empty(seat.bus);
                Ok(true)
            }
            rootport::Slot::On => {
                press(0)?;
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
    /// Does what `ejected` said: takes out all the functions of that place, but those that stay. The guest can say it as many times as it wants, also when there is nothing.
    pub fn let_go(&mut self, bus: u16, device: u8) {
        let gone: Vec<_> = self.seats.iter().filter(|(s, d)| s.bus.number() == bus && s.device() == device && !self.stays(d)).map(|(_, d)| d.clone()).collect();
        for slot in gone {
            self.remove(&slot);
        }
    }
    /// Takes one out at once, whether the guest agrees or not, and with a bridge all that is behind it.
    pub fn remove(&mut self, slot: &Arc<Slot>) {
        if let Some((behind, ..)) = self.behind_of(slot) {
            self.empty(behind);
            self.ports.retain(|p| !Arc::ptr_eq(&p.slot, slot));
        }
        let seat = self.seat_of(slot);
        if self.index_of(slot) != 0 {
            self.cards.iter_mut().filter(|(c, _)| Arc::ptr_eq(c, slot)).for_each(|c| c.1 = 0);
            // It only fails without that line, and the registers have it.
            let _ = self.tell_index(slot);
            self.cards.retain(|(c, _)| !Arc::ptr_eq(c, slot));
        }
        self.seats.retain(|(_, s)| !Arc::ptr_eq(s, slot));
        self.machine.remove(slot);
        self.out.push(slot.clone());
        if let Some((seat, port)) = seat.and_then(|s| self.ports.iter().find(|p| p.bus == s.bus).map(|p| (s, p))) {
            self.tell_there(&port.slot, seat);
        }
    }
    /// Who is told that the guest let go what is in a place: `Sink::message`, with the number of the bus as the line and the device as `at`, for `let_go`. It is said once; the bridges that are plugged later tell it too. It is called from inside the machine: whoever hears it does the
    /// rest later. A reset of the machine also lets go what the guest had been asked for by ACPI.
    pub fn ejected(&mut self, to: &Arc<dyn Sink>) -> Result<(), Refused> {
        if let Some(registers) = &self.plugging {
            self.machine.join_sink(registers, line(&registers.shape().lines_out, "out")?, Arc::new(Named { to: to.clone(), numbers: self.numbers.clone() }), 0);
        }
        self.hears = Some(to.clone());
        (0..self.ports.len()).for_each(|n| self.hear_port(n));
        Ok(())
    }
    /// The same of one port.
    fn hear_port(&self, port: usize) {
        if let (Some(to), Some(p)) = (&self.hears, self.ports.get(port))
            && let Ok(line) = line(&p.slot.shape().lines_out, "ejected")
        {
            self.machine.join_sink(&p.slot, line, to.clone(), p.bus.number());
        }
    }
    /// The seat of the bridge to the processors.
    pub(crate) fn first(&self) -> Seat {
        self.seats.first().map_or(Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 0, 0) }, |s| s.0)
    }
    /// The bus that is behind it, and whether things are plugged there.
    pub(crate) fn behind_of(&self, slot: &Arc<Slot>) -> Option<(Bus, bool, Link)> {
        self.ports.iter().find(|p| Arc::ptr_eq(&p.slot, slot)).map(|p| (p.bus, p.plugs, p.link))
    }
    /// What is in all the buses, in the order in which it was put.
    pub fn seats(&self) -> impl Iterator<Item = (Seat, &Arc<Slot>)> {
        self.seats.iter().map(|(s, d)| (*s, d))
    }

    /// What a firmware does before anything else, for a kernel that is started without one: after each reset, before the processors run. ACPI is on with its registers at 0x600, the pins of the bus have interrupts 10 and 11,
    /// q35 has its configuration in the memory at 0xB0000000 and the registers of the bridge to the slow chips at 0xFED1C000, and from 0xC0000 to 1 MiB there is memory. What the BARs and the bridges have is for the kernel to say.
    pub fn without_firmware(&self) {
        if self.small.is_some() || self.seats.is_empty() {
            return;
        }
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
            // Without its registers in the memory no system finds its watchdog.
            set(0xf8, 0xf0, &0xfed1_c001u32.to_le_bytes());
            2
        } else {
            set(0, 0x59, &[0x30]);
            set(0, 0x5a, &[0x33, 0x33]);
            set(0, 0x5c, &[0x33; 4]);
            set(0x08, 0x60, &routes);
            // Both cables of IDE answer in their ports.
            set(0x09, 0x40, &[0, 0x80, 0, 0x80]);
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
    /// Who is told of the line 20 of the addresses, in its line 0. Two devices move it, and it is as the last one that moved it left it. Only a processor that is not of a kernel hears it: with KVM nothing changes, as in QEMU.
    pub fn line_20(&self, to: Arc<dyn Sink>) -> Result<(), Refused> {
        for name in ["i8042", "port92"] {
            let slot = self.machine.slot(name).ok_or_else(|| Refused::new(format!("there is no {name}")))?;
            self.machine.join_sink(&slot, line(&slot.shape().lines_out, "a20")?, to.clone(), 0);
        }
        Ok(())
    }
    /// Who is told of each SMI and of the order to suspend: `Sink::message` with line 0 or 1. What the numbers are is in the bridge.
    pub fn orders(&self, to: Arc<dyn Sink>) -> Result<(), Refused> {
        for (n, name) in ["smi", "suspend"].into_iter().enumerate() {
            self.machine.join_sink(&self.power, line(&self.power.shape().lines_out, name)?, to.clone(), n as u16);
        }
        Ok(())
    }
}

/// A controller of IDE in the slow bus: where its registers are, and its interrupt.
fn slow_ide(pc: &Pc, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
    if let Some(bus) = options.text("bus").filter(|b| *b != "isa.0") {
        return Err(Refused::new(format!("Bus '{bus}' not found")));
    }
    let number = |key: &str, own: u16| options.fitting::<u16>(key).map(|n| n.unwrap_or(own)).map_err(|_| Refused::new(format!("Parameter '{key}' expects a number up to 65535")));
    let (registers, control, irq) = (number("iobase", 0x1f0)?, number("iobase2", 0x3f6)?, number("irq", 14)?);
    options.0.retain(|(k, _)| !matches!(k.as_str(), "bus" | "iobase" | "iobase2" | "irq"));
    if let Some((k, _)) = options.0.iter().find(|(k, _)| k != "drives") {
        return Err(Refused::new(format!("Property '{}.{k}' not found", kind.name)));
    }
    pc.chip(name, kind, &options, &[(0, registers.into()), (1, control.into())], &[("irq", irq)])
}
/// A card in the old bus.
fn old_card(pc: &Pc, name: &str, kind: &Kind, options: &Options) -> Result<Arc<Slot>, Refused> {
    let port = options.fitting::<u16>("iobase")?.unwrap_or(0x300);
    let interrupt = options.fitting::<u16>("irq")?.unwrap_or(9);
    pc.chip(name, kind, options, &[(0, port.into())], &[("sysbus-irq", interrupt)])
}

impl Buses for Pc {
    fn takes(&self, kind: &Kind) -> bool {
        let bus = bus_of(kind);
        self.small.as_ref().is_none_or(|s| s.pcie || bus == "virtio-bus") && (bus != "PCI" || !self.seats.is_empty())
    }
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        match (bus_of(kind), kind.name) {
            ("ISA", "isa-ide") => slow_ide(self, name, kind, options),
            ("ISA", _) => old_card(self, name, kind, &options),
            ("virtio-bus", _) => self.virtio(name, kind, options),
            _ => Pc::add(self, name, kind, options),
        }
    }
    fn plug(&mut self, name: &str, kind: &Kind, options: Options, outside: &mut Outside<'_>) -> Result<Arc<Slot>, Refused> {
        match bus_of(kind) {
            "ISA" => Err(Refused::new("Bus 'isa.0' does not support hotplugging")),
            "virtio-bus" => Err(Refused::new(format!("No 'virtio-bus' bus found for device '{}'", kind.name))),
            // That of before PCI.
            _ if self.seats.is_empty() && self.small.is_none() => Err(Refused::new(format!("No 'PCI' bus found for device '{}'", kind.name))),
            _ => self.plug_with(name, kind, options, outside),
        }
    }
    fn unplug(&mut self, slot: &Arc<Slot>) -> Result<bool, Refused> {
        Pc::unplug(self, slot)
    }
    fn gone(&mut self) -> Vec<Arc<Slot>> {
        std::mem::take(&mut self.out)
    }
    fn hear(&mut self, to: &Arc<dyn Sink>) -> Result<(), Refused> {
        self.ejected(to)
    }
    fn let_go(&mut self, bus: u16, device: u8) {
        Pc::let_go(self, bus, device);
    }
    fn begins(&mut self, asked: &[Arc<Slot>]) {
        // With all the functions of its place.
        let places: Vec<Seat> = asked.iter().filter_map(|s| self.seat_of(s)).collect();
        for seat in places {
            Pc::let_go(self, seat.bus.number(), seat.device());
        }
    }
    fn has_time(&self, slot: &Arc<Slot>) -> bool {
        Pc::has_time(self, slot)
    }
    fn path_of(&self, slot: &Arc<Slot>) -> Option<String> {
        Pc::path_of(self, slot)
    }
}
