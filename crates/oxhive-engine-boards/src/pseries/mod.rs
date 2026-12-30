// Spec: docs/engine-specs/pseries-machine.md, docs/engine-specs/ppc64-first.md
// Public: Linux on Power Architecture Reference
//! `pseries`: a partition of a POWER server, as its guests see it. Its devices are reached by calls to the hypervisor and to the firmware, and by a bridge of PCI. Each of its versions is a machine of its own, that does not change.
use crate::board::{self, Board, Buses, By, Firmware, On, Outside, Value, Wanted};
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Door, Kind, Machine, Made, Opt, Options, Order, Part, Refused, Reset, Sink, Slot, Space};
use oxhive_engine_chips::spapr::{self, Spapr};
use oxhive_engine_chips::spapr_drc::{self, Act, Sort, SpaprDrc, connector};
use oxhive_engine_chips::spapr_nvram::{self, Contents, SpaprNvram};
use oxhive_engine_chips::spapr_tce::{self, Sight, SpaprTce};
use oxhive_engine_chips::xics::{self, Xics, XicsSetup};
use oxhive_engine_chips::{spapr_rtc, spapr_vty};
use oxhive_engine_pci::spapr_phb::{self, Setup as BridgeSetup, SpaprPhb};
use oxhive_engine_pci::{Bus, Link, Seat};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

mod calls;
mod caps;
mod cpus;
mod plug;
mod rtas;
mod tree;

#[cfg(test)]
mod tests;

use calls::{TABLE_REGISTERS, TABLES_LEN, Table};
use caps::Caps;
use cpus::Model;
use plug::Plugs;
use rtas::{About, Bridge, Piece, Rtas};
use tree::{Is, Plan, Unit};

/// 10.0 is (10, 0).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(pub u32, pub u32);

const OWN: [Opt; 10] = [
    Opt { name: "host-model", kind: "text", about: "the model of the computer that the guest is told that it is in" },
    Opt { name: "host-serial", kind: "text", about: "the serial number of that computer" },
    Opt { name: "ic-mode", kind: "text", about: "the interrupt controller mode: xics, xive or dual" },
    Opt { name: "kernel-addr", kind: "number", about: "where the kernel is put" },
    Opt { name: "kvm-type", kind: "text", about: "which virtualization of the processor: hv, pr or auto" },
    Opt { name: "max-cpu-compat", kind: "text", about: "the newest processor that the guest may be told that it has" },
    Opt { name: "modern-hotplug-events", kind: "yes", about: "the guest is told of what is plugged with the newer events" },
    Opt { name: "resize-hpt", kind: "text", about: "whether the guest can change the size of its hash table: enabled, disabled or required" },
    Opt { name: "vsmt", kind: "number", about: "how many numbers of processor there are for each core" },
    Opt { name: "x-vof", kind: "yes", about: "the small firmware, that asks the machine for what it needs" },
];
const OPTIONS: [Opt; OWN.len() + caps::HOW_MANY] = {
    let mut all = [OWN[0]; OWN.len() + caps::HOW_MANY];
    let mut n = 0;
    while n < all.len() {
        all[n] = if n < OWN.len() { OWN[n] } else { caps::OPTIONS[n - OWN.len()] };
        n += 1;
    }
    all
};

const fn on(cpu: &'static str, usual: bool) -> On {
    On { program: "ppc64", cpu, order: Order::Big, usual }
}
/// By what a version has if nobody chooses.
const ON: [&[On]; 4] = [&[on("power8_v2.0-powerpc64-cpu", false)], &[on("power9_v2.2-powerpc64-cpu", false)], &[on("power10_v2.0-powerpc64-cpu", false)], &[on("power10_v2.0-powerpc64-cpu", true)]];

const fn version<const MAJOR: u32, const MINOR: u32>(name: &'static str) -> Board {
    let newest = MAJOR == 10;
    let on = match MAJOR {
        3 => ON[0],
        4..=8 => ON[1],
        9 => ON[2],
        _ => ON[3],
    };
    Board {
        name,
        aliases: if newest { &["pseries"] } else { &[] },
        about: "pSeries Logical Partition (PAPR compliant)",
        on,
        cpus: xics::MOST_SERVERS as u32,
        memory: 512 << 20,
        ram: Some("ppc_spapr.ram"),
        options: &OPTIONS,
        numa: MAJOR < 5 || MAJOR == 5 && MINOR == 0,
        nodes: Some(By::Cores),
        deprecated: MAJOR < 7 || MAJOR == 7 && MINOR == 0,
        hotplugs_cpus: true,
        make: make::<MAJOR, MINOR>,
        ..Board::PLAIN
    }
}

pub static VERSIONS: [Board; 21] = [
    version::<10, 0>("pseries-10.0"),
    version::<9, 2>("pseries-9.2"),
    version::<9, 1>("pseries-9.1"),
    version::<9, 0>("pseries-9.0"),
    version::<8, 2>("pseries-8.2"),
    version::<8, 1>("pseries-8.1"),
    version::<8, 0>("pseries-8.0"),
    version::<7, 2>("pseries-7.2"),
    version::<7, 1>("pseries-7.1"),
    version::<7, 0>("pseries-7.0"),
    version::<6, 2>("pseries-6.2"),
    version::<6, 1>("pseries-6.1"),
    version::<6, 0>("pseries-6.0"),
    version::<5, 2>("pseries-5.2"),
    version::<5, 1>("pseries-5.1"),
    version::<5, 0>("pseries-5.0"),
    version::<4, 2>("pseries-4.2"),
    version::<4, 1>("pseries-4.1"),
    version::<4, 0>("pseries-4.0"),
    version::<3, 1>("pseries-3.1"),
    version::<3, 0>("pseries-3.0"),
];

pub(crate) fn bad<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::new(why.into()))
}

/// The numbers of the interrupts.
mod irq {
    pub const FIRST: u32 = 0x1000;
    /// What happens to the machine: the power, and what is plugged.
    pub const EVENTS: [u32; 2] = [0x1000, 0x1001];
    pub const VIRTUAL: u32 = 0x1100;
    pub const PCI: u32 = 0x1200;
    pub const ALL: u16 = 0x1000;
}
/// The number of the first unit of the virtual bus, and what each one takes in [`rtas::SPACE`].
const UNIT: u32 = 0x7100_0000;
const UNIT_LEN: u64 = 0x1000;
const PIECE: u64 = 256 << 20;
/// The firmware is at 0, and is no longer than this.
const FIRMWARE: u64 = 4 << 20;

fn make<const MAJOR: u32, const MINOR: u32>(w: &Wanted) -> Result<board::Made, Refused> {
    Partition::new(Version(MAJOR, MINOR), w)?.make(w)
}

/// What is known of one before it is made.
struct Partition {
    version: Version,
    model: &'static Model,
    caps: Caps,
    /// The numbers of all its processors, those that may come later too.
    servers: Vec<u32>,
    threads: u32,
    /// How far apart the numbers of two cores are.
    step: u32,
    /// How many processors a socket has.
    per_socket: u32,
}

impl Partition {
    fn new(version: Version, w: &Wanted) -> Result<Partition, Refused> {
        let usual = match version.0 {
            ..=3 => "power8_v2.0",
            4..=8 => "power9_v2.2",
            _ => "power10_v2.0",
        };
        let model = Model::of(w.cpu.as_deref().unwrap_or(usual).split(',').next().unwrap_or(usual))?;
        let caps = Caps::of(version, model).with(&w.options, model)?;
        if w.memory == 0 || !w.memory.is_multiple_of(PIECE) {
            return bad(format!("Memory size 0x{:x} is not aligned to {} MiB", w.memory, PIECE >> 20));
        }
        if let Some(n) = w.nodes.memory.iter().position(|len| !len.is_multiple_of(PIECE)) {
            return bad(format!("the memory of the node {n} is not a multiple of {} MiB", PIECE >> 20));
        }
        let shape = w.shape();
        let threads = shape.threads;
        if threads > 1 && model.level < cpus::Level::V2_07 {
            return bad("Cannot support more than 1 thread/core on a processor older than POWER8 without KVM");
        }
        if !threads.is_power_of_two() || threads > 8 {
            return bad(format!("Cannot support {threads} threads/core: it is a power of 2, and 8 at most"));
        }
        if !w.cpus.is_multiple_of(threads) || !shape.most.is_multiple_of(threads) {
            return bad(format!("the processors ({} and at most {}) must be a multiple of the threads of a core ({threads})", w.cpus, shape.most));
        }
        let usual = if version <= Version(4, 1) { threads.max(8) } else { threads };
        let step = match w.options.fitting::<u32>("vsmt")? {
            None | Some(0) => usual,
            Some(n) if n < threads => return bad(format!("Cannot support VSMT mode {n}, must be >= threads/core ({threads})")),
            Some(n) if n > 8 => return bad(format!("Cannot support VSMT mode {n}: it is 8 at most")),
            Some(n) => n,
        };
        // 4.0 and older have no other; and the one that is not here yet cannot be asked for alone.
        match w.options.text("ic-mode") {
            None | Some("xics") => {}
            Some("dual") if version > Version(3, 0) => {}
            Some("xive") if model.level < cpus::Level::V3_0 => return bad("XIVE-only machines require a POWER9 CPU"),
            Some("xive") => return bad("ic-mode=xive is not there yet"),
            Some(_) => return bad("Bad value for \"ic-mode\" property"),
        }
        if !matches!(w.options.text("kvm-type").map(str::to_ascii_lowercase).as_deref(), None | Some("auto" | "hv" | "pr")) {
            return bad("Unknown kvm-type specified");
        }
        // A test does not run it.
        if w.options.yes("x-vof")? == Some(true) && !w.held {
            return bad("x-vof=on is not there yet");
        }
        if shape.most > xics::MOST_SERVERS.into() {
            return bad(format!("there may be {} processors at most", xics::MOST_SERVERS));
        }
        let servers = (0..shape.most).map(|n| n / threads * step + n % threads).collect();
        Ok(Partition { version, model, caps, servers, threads, step, per_socket: (shape.cores * threads).max(1) })
    }

    fn make(self, w: &Wanted) -> Result<board::Made, Refused> {
        let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
        let cores = self.processors(&mut b, w)?;
        let taken = irq::EVENTS.map(|n| (n, xics::source::MESSAGE)).to_vec();
        let setup = XicsSetup { servers: self.servers.clone(), first: irq::FIRST, sources: irq::ALL, taken };
        let ics = b.chip("/machine/ics", Made::of::<Xics>(setup)?, "ics-spapr", &[], [("nr-irqs", Value::Number("uint32", irq::ALL.into()))])?;
        let machine = b.made.machine.clone();
        machine.place(&ics, xics::ICP, Some((rtas::SPACE, rtas::PROCESSORS)));
        machine.place(&ics, xics::ICS, Some((rtas::SPACE, rtas::SOURCES)));
        let messages = crate::pc::line(&ics.shape().lines_in, "messages")?;
        machine.signals_to(&ics, messages);
        for n in 0..w.cpus {
            b.interrupt(&ics, n as u16, n as usize, enters::INTERRUPT);
        }

        let clock = b.plain("/machine/rtc", &spapr_rtc::KIND, &[], [])?;
        machine.place(&clock, 0, Some((rtas::SPACE, rtas::CLOCK)));
        let mut unit = UNIT;
        let mut claims = Claims { door: machine.door(), ics: ics.clone(), next: (self.version == Version(3, 0)).then_some(irq::EVENTS[1] + 1) };
        let mut units = Vec::new();
        for _ in 0..w.serials.unwrap_or(1) {
            let (slot, interrupt) = virtual_one(&mut b, &mut claims, &mut unit, spapr_vty::KIND.make(&Options::default())?, "spapr-vty")?;
            units.push(Unit { reg: unit - 1, interrupt, is: Is::Terminal });
            b.made.serials.push(slot);
        }
        let nvram = Made::of::<SpaprNvram>(Contents::with(spapr_nvram::USUAL, &[])?)?;
        let (slot, interrupt) = virtual_one(&mut b, &mut claims, &mut unit, nvram, "spapr-nvram")?;
        units.push(Unit { reg: unit - 1, interrupt, is: Is::Nvram(spapr_nvram::USUAL as u32) });
        machine.place(&slot, 0, Some((rtas::SPACE, rtas::NVRAM)));

        let own = machine.add("spapr", Made::of::<Spapr>(())?)?;
        machine.place(&own, 0, Some((rtas::SPACE, rtas::PARTITION)));
        for (line, number) in [spapr::line::POWER, spapr::line::PLUGS].into_iter().zip(irq::EVENTS) {
            machine.join(&own, line, &ics, (number - irq::FIRST) as u16);
        }
        let mut calls = Rtas {
            door: machine.door(),
            bridges: Vec::new(),
            lines: BTreeMap::new(),
            cards: BTreeMap::new(),
            terminals: units.iter().filter(|u| matches!(u.is, Is::Terminal)).map(|u| (u.reg, rtas::VIRTUAL + u64::from(u.reg - UNIT) * UNIT_LEN)).collect(),
            tables: BTreeMap::new(),
            nvram: spapr_nvram::USUAL as u64,
            servers: self.servers.clone(),
            sources: (irq::FIRST, irq::ALL.into()),
            connectors: BTreeMap::new(),
            pieces: BTreeMap::new(),
            hears: None,
            kept: Vec::new(),
            about: About { processors: w.cpus, most: self.servers.len() as u32, memory: w.memory, uuid: if w.uuid == [0; 16] { Vec::new() } else { w.uuid.to_vec() } },
        };
        // One for each core that there may be, and for each bridge but the first one.
        let numbers = self.servers.iter().step_by(self.threads as usize).map(|n| Sort::Core.number(*n));
        let phbs = if self.version >= Version(4, 0) { 0..spapr_phb::MOST + 1 } else { 0..0 };
        connectors(&machine, &mut calls, "spapr-drc", 0, numbers.chain(phbs.map(|n| Sort::Bridge.number(n))).collect())?;
        for server in self.servers.iter().step_by(self.threads as usize).take((w.cpus / self.threads) as usize) {
            fill(&mut calls, Sort::Core.number(*server))?;
        }
        let mut bridges = Bridges { machine, claims, calls: Arc::new(Mutex::new(calls)), all: Vec::new() };
        let path = b.unnamed();
        let first = bridges.bridge("spapr-pci-host-bridge.0", 0)?;
        b.thing(&path, spapr_phb::KIND.name, Build::device([("index", Value::Number("uint32", 0))]));
        if let Some(last) = b.made.things.last_mut() {
            last.slot = Some(first);
        }
        let calls = bridges.calls.clone();
        let text = |name: &str| w.options.text(name).map(str::to_string);
        let plan = Arc::new(Plan {
            version: self.version,
            model: self.model,
            caps: self.caps,
            threads: self.threads,
            per_socket: self.per_socket,
            numbers: self.servers.len() as u32 / self.threads * self.step,
            servers: self.servers,
            memory: w.memory,
            places: tree::places(&w.nodes),
            nodes: w.nodes.clone(),
            uuid: uuid(&w.uuid),
            given: w.uuid != [0; 16],
            host_model: text("host-model"),
            host_serial: text("host-serial"),
            both: w.options.text("ic-mode") != Some("xics") && self.version > Version(4, 0),
            units,
        });
        let model = w.cpu.clone().unwrap_or_else(|| self.model.name.into());
        b.made.cores = Some(Box::new(Plugs { calls: calls.clone(), plan: plan.clone(), ics, model, all: cores }));
        b.made.again = Some(Box::new(move |machine| {
            let mut calls = lock(&calls);
            let (at, bytes, chance) = plan.place(&mut calls).ok_or_else(|| Refused::new("the tree does not fit in the memory of the machine"))?;
            machine.memory().write(at, &bytes).map_err(|_| Refused::new("the tree does not fit in the memory of the machine"))?;
            Ok(vec![chance])
        }));
        let calls = bridges.calls.clone();
        b.made.calls = Some(Box::new(move |server, number, registers| calls::call(&mut lock(&calls), server, number, registers)));
        let calls = bridges.calls.clone();
        b.made.orders = Some(Box::new(move |words| rtas::order(&mut lock(&calls), words)));
        b.made.buses = Some(Box::new(bridges));

        if let Firmware::Given(file) = &w.firmware {
            let bytes = crate::program::whole(file.as_ref(), FIRMWARE.min(w.memory))?;
            b.made.begins.push((0, bytes.into()));
        }
        Ok(b.made)
    }

    /// Those of the start: where each core is seen, by the place that it has among all.
    fn processors(&self, b: &mut Build, w: &Wanted) -> Result<BTreeMap<u32, String>, Refused> {
        let model = w.cpu.clone().unwrap_or_else(|| self.model.name.into());
        let mut cores = BTreeMap::new();
        for (core, servers) in (0..w.cpus / self.threads).zip(self.servers.chunks(self.threads as usize)) {
            let path = b.unnamed();
            for thing in plug::things(self.model, &path, (core * self.threads, w.nodes.of(core * self.threads)), servers, false) {
                b.thing(thing.path, thing.kind, thing.values);
            }
            b.made.processors.extend(plug::processors(&model, &path, servers));
            cores.insert(core, path);
        }
        Ok(cores)
    }
}

/// Puts a device in the virtual bus, at the next number that is free.
fn virtual_one(b: &mut Build, claims: &mut Claims, unit: &mut u32, made: Made, kind: &str) -> Result<(Arc<Slot>, u32), Refused> {
    let reg = *unit;
    *unit += 1;
    let number = claims.number(irq::VIRTUAL + (reg & 0xff), 1);
    let path = b.unnamed();
    let slot = b.chip(&path, made, kind, &[], [("reg", Value::Number("uint32", reg.into())), ("irq", Value::Number("uint32", number.into()))])?;
    b.made.machine.place(&slot, 0, Some((rtas::SPACE, rtas::VIRTUAL + u64::from(reg - UNIT) * UNIT_LEN)));
    claims.claim(number, xics::source::MESSAGE)?;
    if !slot.shape().lines_out.is_empty() {
        let ics = claims.ics.clone();
        b.join(&slot, 0, &ics, (number - irq::FIRST) as u16);
    }
    Ok((slot, number))
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Those of an owner: 0 is the machine, and from 1 on each bridge.
fn connectors(machine: &Arc<Machine>, calls: &mut Rtas, name: &str, owner: u64, numbers: Vec<u32>) -> Result<(), Refused> {
    let first = rtas::CONNECTORS + owner * rtas::CONNECTORS_LEN;
    calls.connectors.extend(numbers.iter().copied().zip((first..).step_by(connector::LEN)));
    let slot = machine.add(name, Made::of::<SpaprDrc>(spapr_drc::Setup { numbers })?)?;
    machine.place(&slot, 0, Some((rtas::SPACE, first)));
    Ok(())
}
const _: () = assert!((spapr_drc::MOST * connector::LEN) as u64 <= rtas::CONNECTORS_LEN);
/// It is there from the beginning.
fn fill(calls: &mut Rtas, number: u32) -> Result<(), Refused> {
    calls.act(number, Act::Fill).map(|_| ()).map_err(|_| Refused::new(format!("there is no free connector {number:#x}")))
}

fn uuid(b: &[u8; 16]) -> String {
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    [&b[..4], &b[4..6], &b[6..8], &b[8..10], &b[10..]].map(hex).join("-")
}

/// The interrupts of a processor.
pub mod enters {
    /// That of outside.
    pub const INTERRUPT: u16 = 0;
}

/// Who gives out the interrupts.
struct Claims {
    door: Door,
    ics: Arc<Slot>,
    /// In 3.0 they are given one after another, and not each one by what it is of.
    next: Option<u32>,
}
impl Claims {
    /// The first of so many: this one, or the next that is free.
    fn number(&mut self, own: u32, count: u32) -> u32 {
        let Some(next) = &mut self.next else { return own };
        let first = *next;
        *next = first.saturating_add(count);
        first
    }
    fn claim(&mut self, number: u32, kind: u8) -> Result<(), Refused> {
        let n = number.checked_sub(irq::FIRST).filter(|n| *n < irq::ALL.into()).ok_or_else(|| Refused::new(format!("there is no interrupt {number:#x}")))?;
        let at = rtas::SOURCES + u64::from(n) * xics::source::LEN as u64 + xics::source::KIND as u64;
        let mut had = [0];
        self.door.read(rtas::SPACE, at, &mut had);
        if had != [0] {
            return bad(format!("IRQ {number} is not free"));
        }
        self.door.write(rtas::SPACE, at, &[kind]);
        Ok(())
    }
}

/// Its bridges of PCI, each one with a bus of its own.
struct Bridges {
    machine: Arc<Machine>,
    claims: Claims,
    calls: Arc<Mutex<Rtas>>,
    /// By its index.
    all: Vec<(u32, Root)>,
}
impl Bridges {
    /// The bus of the first one is that of the machine; those of the others are after all those that `-device` may number.
    fn bus(index: u32) -> Result<Bus, Refused> {
        if index == 0 { Ok(Bus::ROOT) } else { Bus::new(OTHERS + index as u16) }
    }
    fn bridge(&mut self, name: &str, index: u32) -> Result<Arc<Slot>, Refused> {
        if self.all.iter().any(|(n, _)| *n == index) {
            return bad("PCI host bridges must have unique indexes");
        }
        let made = |bus| Made::of::<SpaprPhb>(BridgeSetup { bus, index });
        // Looked at before its bus, that is by its index.
        made(Bus::ROOT)?;
        let bus = Bridges::bus(index)?;
        let slot = self.machine.add(name, made(bus)?)?;
        let lines = u32::from(spapr_phb::LINES);
        let first = self.claims.number(irq::PCI + index * lines, lines);
        for n in 0..spapr_phb::LINES {
            let number = first + u32::from(n);
            self.claims.claim(number, xics::source::LEVEL)?;
            self.machine.join(&slot, n, &self.claims.ics, (number - irq::FIRST) as u16);
        }
        let sight = Sight::new(spapr_tce::USUAL)?;
        let table = self.machine.add(&format!("{name}.tce"), Made::of::<SpaprTce>(sight.clone())?)?;
        let at = rtas::TABLES + u64::from(index) * TABLES_LEN;
        self.machine.place(&table, spapr_tce::ENTRIES, Some((rtas::SPACE, at)));
        self.machine.place(&table, spapr_tce::REGISTERS, Some((rtas::SPACE, at + TABLE_REGISTERS)));
        self.all.push((index, Root::new(&self.machine, &slot, Link::Pci)?.of(bus).with_zero().seeing(move || sight.behind())));
        let unit = BridgeSetup { bus, index }.unit();
        let mut calls = lock(&self.calls);
        calls.bridges.push(Bridge { unit, bus, index });
        calls.lines.insert(index, first);
        calls.tables.insert(tree::table(index).into(), Table { at, entries: spapr_tce::USUAL as u64 });
        connectors(&self.machine, &mut calls, &format!("{name}.drc"), u64::from(index) + 1, (0..256).map(|n| Sort::Place.number(index << 16 | n)).collect())?;
        if calls.connectors.contains_key(&Sort::Bridge.number(index)) {
            fill(&mut calls, Sort::Bridge.number(index))?;
        }
        Ok(slot)
    }
}
/// The bridges after the first one have the buses from here on.
const OTHERS: u16 = 0x800;

impl Bridges {
    /// A card, or a bridge with its bus. `late` is of one that comes while the guest runs, that is told of it: what has to be done before, as in [`Buses::plug`].
    fn put(&mut self, name: &str, kind: &Kind, options: Options, late: Option<&mut Outside<'_>>) -> Result<Arc<Slot>, Refused> {
        if kind.name == spapr_phb::KIND.name {
            if late.is_some() {
                return bad("a bridge of PCI cannot be put in while the machine runs yet");
            }
            let index = options.fitting("index")?.ok_or_else(|| Refused::new("\"index\" for PAPR PHB is mandatory"))?;
            return self.bridge(name, index);
        }
        let bus: u16 = options.fitting("bus")?.unwrap_or(0);
        let root = self.all.iter_mut().find(|(index, _)| Bridges::bus(*index).is_ok_and(|b| b.number() == bus));
        let (index, root) = root.ok_or_else(|| Refused::new(format!("{name}: there is no such bus")))?;
        let slot = root.add(name, kind, options)?;
        let Some((seat, _)) = root.seats().iter().find(|(_, s)| Arc::ptr_eq(s, &slot)).cloned() else { return Ok(slot) };
        let is_late = late.is_some();
        if let Some(outside) = late {
            if let Err(why) = outside(&slot) {
                root.take(&slot);
                return Err(why);
            }
            self.machine.reset(&slot, Reset::On);
        }
        let mut calls = lock(&self.calls);
        let number = Sort::Place.number(*index << 16 | u32::from(seat.devfn));
        if is_late {
            if calls.act(number, Act::Plug).is_err() {
                root.take(&slot);
                return bad(format!("{name}: there is no free connector {number:#x}"));
            }
            if let Some(node) = tree::card(&mut calls.door, seat.bus, *index, seat.devfn, kind.name) {
                calls.pieces.insert(number, Piece::new(&node));
            }
            calls.plugged(number);
        } else {
            fill(&mut calls, number)?;
        }
        calls.cards.insert(number, kind.name.into());
        Ok(slot)
    }
    /// The connector of a card.
    fn connector(&self, slot: &Arc<Slot>) -> Option<u32> {
        self.all.iter().find_map(|(index, root)| {
            let (seat, _) = root.seats().iter().find(|(_, s)| Arc::ptr_eq(s, slot))?;
            Some(Sort::Place.number(index << 16 | u32::from(seat.devfn)))
        })
    }
}
impl Buses for Bridges {
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        self.put(name, kind, options, None)
    }
    fn plug(&mut self, name: &str, kind: &Kind, options: Options, outside: &mut Outside<'_>) -> Result<Arc<Slot>, Refused> {
        self.put(name, kind, options, Some(outside))
    }
    fn unplug(&mut self, slot: &Arc<Slot>) -> Result<bool, Refused> {
        let number = self.connector(slot).ok_or_else(|| Refused::new("that device cannot be taken out of this machine"))?;
        lock(&self.calls).ask(number)
    }
    fn hear(&mut self, to: &Arc<dyn Sink>) -> Result<(), Refused> {
        lock(&self.calls).hears = Some(to.clone());
        Ok(())
    }
    fn gone(&mut self) -> Vec<Arc<Slot>> {
        let mut calls = lock(&self.calls);
        let mut out = Vec::new();
        for (index, root) in &mut self.all {
            let number = |seat: &Seat| Sort::Place.number(*index << 16 | u32::from(seat.devfn));
            let gone: Vec<Arc<Slot>> = root.seats().iter().filter(|(seat, _)| !calls.is_there(number(seat))).map(|(_, s)| s.clone()).collect();
            for slot in gone {
                if let Some(seat) = root.take(&slot) {
                    calls.cards.remove(&number(&seat));
                    calls.pieces.remove(&number(&seat));
                }
                out.push(slot);
            }
        }
        out
    }
}

/// The space where the calls of the hypervisor find their devices.
pub const CALLS: Space = rtas::SPACE;
