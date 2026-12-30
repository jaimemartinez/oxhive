// Own
//! The machines that can be asked for: those of `oxhive_engine_boards::BOARDS`, where one more is one more line, and before them the empty one and the PCs, whose processors are those of the kernel.
use crate::boot::Boot;
use crate::clock;
use crate::flash::Firmware;
use crate::cpu;
use crate::numa::Nodes;
use crate::orders::architecture;
use crate::{ide, small, smbios};
use oxhive_engine_base::{Machine, Made as New, Memory, Options, Order, Part, Refused, Reset, Setup, Sink, Slot, Space};
use oxhive_engine_boards::board::{self as all, Buses, On};
use oxhive_engine_boards::versions::Listed;
use oxhive_engine_boards::{Device, Found, Pc, Version};
use oxhive_engine_boot::fw_cfg::{self, FwCfg, Item};
use oxhive_engine_boot::{given, pc as told};
use crate::ide::Cables;
use oxhive_engine_drives::ata;
use oxhive_engine_pci::{Bus, Link, erst, host, plugging};
use oxhive_engine_tables::{Extra, machine as about};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};

/// What a person asks of any machine.
#[derive(Clone, Default)]
pub struct Wanted {
    /// In bytes. `None` if nothing was said.
    pub memory: Option<u64>,
    /// What tells it from any other, for the guest too.
    pub uuid: [u8; 16],
    /// Its clock is moved by a test.
    pub held: bool,
    /// How many processors.
    pub cpus: u32,
    /// How many there may be. 0 is as many as there are.
    pub most: u32,
    pub shape: cpu::Shape,
    /// The tables say how far each memory is.
    pub hmat: bool,
    /// Those of a board that is no PC.
    pub nodes: all::Nodes,
    /// What changes when the machine goes back in time (`vmgenid`), if there is one.
    pub generation: Option<[u8; 16]>,
    /// What `-cpu` says.
    pub cpu: Option<String>,
    /// What `-rtc` says of the clock with battery, and of its date.
    pub clock: Option<oxhive_engine_chips::rtc::Setup>,
    pub dates: clock::Dated,
    /// The program that is run first.
    pub firmware: Firmware,
    /// How many serial ports.
    pub serials: Option<usize>,
    /// Which of the parallel ports there are.
    pub parallels: Vec<bool>,
    pub smm: Option<bool>,
    pub hpet: Option<bool>,
    /// What `-boot` says.
    pub boot: Boot,
    /// Whose the tables of ACPI say that they are.
    pub maker: Option<[u8; 6]>,
    pub model: Option<[u8; 8]>,
    /// No more memory than this under 4 GiB.
    pub most_below: Option<u64>,
    /// A Linux for the firmware to start. Without firmware it begins by itself (`linux`).
    pub kernel: Option<given::Kernel>,
    /// Files for the firmware, by name.
    pub files: BTreeMap<String, Item>,
    /// The port where the firmware tells what it does.
    pub debug: Option<u16>,
    /// The drives of the controller of the board, each one in its place.
    pub drives: Vec<Option<ata::Setup>>,
    /// What `-smbios` says.
    pub smbios: smbios::Wanted,
    /// Of the board, if it has them.
    pub version: Option<Version>,
    /// What `-global` says: type, name and value.
    pub globals: Vec<(String, String, String)>,
    /// Of a board that is no PC: its options, and `-bios`.
    pub options: Options,
    pub bios: all::Firmware,
    /// What only `microvm` has.
    pub small: small::Small,
    /// What the tables say of its TPM.
    pub tpm: Option<about::Tpm>,
}

impl Wanted {
    pub fn most(&self) -> u32 {
        self.most.max(self.cpus).max(1)
    }
}

/// A machine as its board leaves it.
pub struct Made {
    /// What every board gives.
    pub all: all::Made,
    /// If it is a PC, that takes more devices.
    pub pc: Option<Pc>,
    /// The kernel uses these places of the memory: from where on, and how much.
    pub taken: Vec<(u64, u64)>,
}
/// Where the engine keeps its PC.
///
/// **Who takes it.** The orders that change the machine, and what the guest lets go, all of them with the state of the engine (`Engine::now`) in the hand; and a processor that reads the tables, inside `fw_cfg` and with nothing
/// else. So whoever stops the processors never waits for one that waits for this. And with this in the hand nobody comes to `fw_cfg`: only the devices of the buses are spoken to, and none of them takes it.
/// While the memory changes its places the processors are kept out of the guest, but one that is in a device is already out.
pub type Kept = OnceLock<Mutex<Pc>>;
impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        all::Made::from(machine).into()
    }
}
impl From<all::Made> for Made {
    fn from(all: all::Made) -> Made {
        Made { all, pc: None, taken: Vec::new() }
    }
}
impl Made {
    /// Where the devices of `-device` go, if it has a bus for them.
    pub fn buses(&mut self) -> Option<&mut dyn Buses> {
        match (&mut self.pc, &mut self.all.buses) {
            (Some(pc), _) => Some(pc),
            (None, Some(b)) => Some(&mut **b),
            _ => None,
        }
    }
}

/// Where the lines of a board go when the kernel has the controllers.
pub struct Joined {
    /// The interrupts, each one by its number.
    pub lines: Arc<dyn Sink>,
    /// The line 0: a message for each SMI, as `oxhive_engine_pci::lpc` says.
    pub orders: Arc<dyn Sink>,
    /// High while the 8254 has to be quiet.
    pub quiet: Arc<dyn Sink>,
    /// The kernel uses these places of the memory: from where on, and how much.
    pub taken: Vec<(u64, u64)>,
}

/// When the kernel has the controllers of interrupts: asked for with the machine that has just been made, and with what a processor sees in SMM if it has it, it gives where the lines go. Without it the board puts controllers of ours.
pub type Kernel<'a> = Option<&'a dyn Fn(&Arc<Machine>, Option<Space>) -> Result<Joined, Refused>>;

type Make = fn(&Wanted, Kernel<'_>) -> Result<Made, Refused>;

pub struct Board {
    /// What is known of it without making it.
    about: &'static all::Board,
    /// For the ones of here, that take the controllers of the kernel.
    own: Option<Make>,
    pub version: Option<Version>,
    /// The controller of drives that it has.
    pub ide: Cables,
}
impl Deref for Board {
    type Target = all::Board;
    fn deref(&self) -> &all::Board {
        self.about
    }
}

impl Board {
    pub const fn own(about: &'static all::Board, make: Make) -> Board {
        Board { own: Some(make), ..Board::of(about) }
    }
    const fn of(about: &'static all::Board) -> Board {
        Board { about, own: None, version: None, ide: Cables { cables: 0, each: 0, path: "" } }
    }
    /// It has nothing but its memory, and any architecture has it.
    pub fn is_bare(&self) -> bool {
        self.name == "none"
    }
    /// One of those that are made here, with the processors of the kernel.
    pub fn is_pc(&self) -> bool {
        self.own.is_some() && !self.is_bare()
    }
    /// The one without a chipset.
    pub fn is_small(&self) -> bool {
        self.name == "microvm"
    }
    /// The PC of before PCI, that has no tables of ACPI either.
    pub fn is_old(&self) -> bool {
        self.name == "isapc"
    }
    /// Whether this program, with the name that it was called by, makes it.
    pub fn is_here(&self) -> bool {
        self.is_of(architecture())
    }
    /// The one that this program makes if nobody says which.
    pub fn is_usual(&self) -> bool {
        self.on(architecture()).is_some_and(|o| o.usual)
    }
    pub fn order_here(&self) -> Order {
        self.order(architecture())
    }
    /// How much memory it has, with what was asked for.
    pub fn memory_of(&self, w: &Wanted) -> u64 {
        w.memory.unwrap_or(self.memory)
    }
    /// The machine with its devices joined and in their places. The first reset and the processors come after it.
    pub fn build(&self, w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
        if let Some(own) = self.own {
            return own(w, kernel);
        }
        let lacks = |what: &str| Err(Refused::new(format!("the machine '{}' {what}", self.name)));
        if kernel.is_some() {
            return lacks("does not run with the processors of KVM yet");
        }
        if w.debug.is_some() || w.smm.is_some() || w.most_below.is_some() {
            return lacks("has no SMM and no port of debugcon");
        }
        if w.firmware.secure {
            return lacks("has no flash that only SMM writes");
        }
        if w.most() > w.cpus.max(1) && !self.hotplugs_cpus {
            return lacks("does not take processors that come later yet");
        }
        if (w.shape.sockets > 1 || w.shape.places.threads > 1) && !self.hotplugs_cpus {
            return lacks("has only one socket yet, with one thread in each core");
        }
        // If nobody said it, that is of the board.
        let p = &w.shape.places;
        let shape = all::Shape { sockets: w.shape.sockets, cores: p.cores.saturating_mul(p.modules).saturating_mul(p.dies), threads: p.threads, most: w.most() };
        let whole = [shape.sockets, shape.cores, shape.threads].iter().fold(1u32, |all, n| all.saturating_mul(*n)) == shape.most;
        let wanted = all::Wanted {
            program: architecture(),
            memory: self.memory_of(w),
            cpus: w.cpus,
            shape: whole.then_some(shape),
            nodes: w.nodes.clone(),
            cpu: w.cpu.clone(),
            options: w.options.clone(),
            uuid: w.uuid,
            firmware: w.bios.clone(),
            kernel: w.kernel.clone(),
            boot: w.boot.turns(),
            files: w.boot.files().chain(w.files.clone()).collect(),
            serials: w.serials,
            flashes: w.firmware.all(),
            clock: w.clock.clone(),
            held: w.held,
        };
        let made = self.made(&wanted)?;
        // One without a flash says nothing of the drive that it was given.
        if made.flashes.len() < wanted.flashes.len() {
            return lacks(&format!("has {} flashes, and {} drives were given for them", made.flashes.len(), wanted.flashes.len()));
        }
        w.firmware.join(&made);
        Ok(made.into())
    }
}

/// The two that make a PC, with the processors that it has if nobody chooses.
const PCS: [On; 2] = [On { program: "x86_64", cpu: "qemu64-x86_64-cpu", order: Order::Little, usual: false }, On { program: "i386", cpu: "qemu32-i386-cpu", order: Order::Little, usual: false }];
const USUAL: [On; 2] = [On { usual: true, ..PCS[0] }, On { usual: true, ..PCS[1] }];
pub const PC: all::Board = all::Board { on: &PCS, ram: Some("pc.ram"), acpi: true, ..all::Board::PLAIN };
static NONE: all::Board = all::Board { name: "none", about: "empty machine", memory: 0, ram: Some("ram"), ..all::Board::PLAIN };
static SMALL: all::Board = all::Board { name: "microvm", about: "microvm (i386)", cpus: if 288 < MOST { 288 } else { MOST }, ram: Some("microvm.ram"), ..PC };
static OLD: all::Board = all::Board { name: "isapc", about: "ISA-only PC", cpus: 1, acpi: false, on: &OLDS, ..PC };
const OLDS: [On; 2] = [On { cpu: "486-x86_64-cpu", ..PCS[0] }, On { cpu: "486-i386-cpu", ..PCS[1] }];
const Q35: all::Board = all::Board { about: "Standard PC (Q35 + ICH9, 2009)", ..PC };
const I440FX: all::Board = all::Board { about: "Standard PC (i440FX + PIIX, 1996)", ..PC };

/// The most processors that the controllers of interrupts of a PC can tell from each other here.
const MOST: u32 = 255;

pub static BOARDS: LazyLock<Vec<Board>> = LazyLock::new(|| {
    let pc = |l: Listed| {
        let (of, make): (_, Make) = if l.version.q35 { (Q35, q35) } else { (I440FX, i440fx) };
        let alias: Option<&'static str> = l.alias();
        // They live as long as the program.
        let about = Box::leak(Box::new(all::Board {
            name: l.version.to_string().leak(),
            aliases: Vec::from_iter(alias).leak(),
            deprecated: l.deprecated,
            cpus: l.most_cpus.min(MOST),
            on: if alias == Some("pc") { &USUAL } else { &PCS },
            ..of
        }));
        let ide = if l.version.q35 { Cables { cables: 6, each: 1, path: "/pci@i0cf8/pci8086,2922@1f,2" } } else { Cables { cables: 2, each: 2, path: "/pci@i0cf8/ide@1,1" } };
        Board { version: Some(l.version), ide, ..Board::own(about, make) }
    };
    let mut list = vec![Board::own(&NONE, none), Board::own(&SMALL, small::make), Board { ide: Cables { cables: 2, each: 2, path: ide::OLD }, ..Board::own(&OLD, isapc) }];
    list.extend(Version::all().map(pc));
    list.extend(oxhive_engine_boards::BOARDS.iter().map(|about| Board::of(about)));
    #[cfg(test)]
    list.extend([Board::of(&tests::TINY), Board::of(&tests::PLUGS)]);
    list
});

/// The one that there is without `-machine`: by the name with which QEMU is called, that of QEMU.
pub fn by_itself() -> Option<&'static Board> {
    std::env::args().next().filter(|me| me.contains("qemu-system-"))?;
    BOARDS.iter().find(|b| b.is_usual())
}

/// The two PCs.
fn q35(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::q35, w, kernel)
}
fn i440fx(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::i440fx, w, kernel)
}
/// The one of before them. What the kernel tells of SMM and of the HPET is of nobody here.
fn isapc(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    if w.firmware.has_flash() {
        return Err(Refused::new("machine type does not support if=pflash,bus=0,unit=0"));
    }
    if kernel.is_some() && w.firmware.is_empty() {
        return Err(Refused::new("there is no firmware: this machine needs -bios"));
    }
    let wanted = oxhive_engine_boards::Wanted {
        memory: vec![Part { start: 0, len: w.memory.unwrap_or(PC.memory), file: None, read_only: false }],
        most_below: w.most_below,
        serials: w.serials.unwrap_or(1),
        cpus: w.most(),
        clock: w.clock.clone(),
        kernel: kernel.is_some(),
        held: w.held,
        globals: w.globals.clone(),
        drives: w.drives.clone(),
        ..Default::default()
    };
    let pc = oxhive_engine_boards::isapc(wanted, w.firmware.low()?)?;
    w.firmware.put(&pc, false)?;
    let mut taken = Vec::new();
    if let Some(kernel) = kernel {
        let to = kernel(&pc.machine, None)?;
        pc.interrupts(to.lines);
        taken = to.taken;
    }
    old_ports(&pc, w)?;
    Ok(Made { all: pc.machine.clone().into(), pc: Some(pc), taken })
}
/// Those of the old bus that were asked for.
fn old_ports(pc: &Pc, w: &Wanted) -> Result<(), Refused> {
    for (n, port, irq) in parallels(w) {
        pc.chip(&format!("parallel{n}"), &oxhive_engine_chips::parallel::KIND, &Options::default(), &[(0, port.into())], &[("sysbus-irq", irq.into())])?;
    }
    if let Some(port) = w.debug {
        pc.chip("debugcon", &oxhive_engine_chips::debugcon::KIND, &Options::default(), &[(0, port.into())], &[])?;
    }
    Ok(())
}
fn pc(make: fn(oxhive_engine_boards::Wanted) -> Result<Pc, Refused>, w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    let part = Part { start: 0, len: w.memory.unwrap_or(PC.memory), file: None, read_only: false };
    let smm = w.smm.unwrap_or(true);
    let mut wanted = oxhive_engine_boards::Wanted {
        memory: vec![part],
        most_below: w.most_below,
        firmware: Vec::new(),
        serials: w.serials.unwrap_or(1),
        smm,
        cpus: w.most(),
        clock: w.clock.clone(),
        kernel: kernel.is_some(),
        held: w.held,
        version: w.version,
        globals: w.globals.clone(),
        acpi_plugs: false,
        drives: w.drives.clone(),
        no_hpet: w.hpet == Some(false),
        ..Default::default()
    };
    wanted.acpi_plugs = wanted.plugs_by_acpi(w.version.is_some_and(|v| v.q35))?;
    let pc = make(wanted)?;
    w.firmware.put(&pc, smm)?;
    let mut taken = Vec::new();
    if let Some(kernel) = kernel {
        if w.firmware.is_empty() && w.kernel.is_none() {
            return Err(Refused::new("there is no firmware: -bios or a flash has to be given, or a -kernel that begins without it"));
        }
        let to = kernel(&pc.machine, smm.then_some(host::SMM))?;
        pc.interrupts(to.lines);
        pc.orders(to.orders)?;
        if let Some(hpet) = &pc.hpet
            && let Some(l) = hpet.shape().lines_out.iter().find(|l| l.name == "replaces")
        {
            pc.machine.join_sink(hpet, l.first, to.quiet, 0);
        }
        taken = to.taken;
    }
    old_ports(&pc, w)?;
    Ok(Made { all: pc.machine.clone().into(), pc: Some(pc), taken })
}

/// The places of the parallel ports, and their interrupt.
pub const PARALLELS: [(u16, u8); 3] = [(0x378, 7), (0x278, 7), (0x3bc, 7)];
fn parallels(w: &Wanted) -> impl Iterator<Item = (usize, u16, u8)> {
    w.parallels.iter().zip(PARALLELS).enumerate().filter(|(_, (is, _))| **is).map(|(n, (_, (port, irq)))| (n, port, irq))
}

/// What the firmware reads of the machine, if there is one. When it has all its devices; `kept` is where it will be then.
pub fn tell(pc: &Pc, w: &Wanted, nodes: &Nodes, about: &cpu::About, taken: Vec<(u64, u64)>, kept: Weak<Kept>) -> Result<(), Refused> {
    // A test reads what a firmware would.
    if w.firmware.is_empty() && !w.held {
        if w.generation.is_some() {
            return Err(Refused::new("vmgenid needs a firmware, which puts it in the memory"));
        }
        return Ok(());
    }
    let mut door = pc.machine.door();
    let hpet = pc.hpet.is_some().then(|| {
        let mut can = [0; 4];
        door.read(Space::MEMORY, HPET, &mut can);
        (u32::from_le_bytes(can), HPET)
    });
    let guest = Guest { ids: w.shape.ids(w.most()).map_err(Refused::new)?, there: w.cpus.max(1) as usize, smm: w.smm.unwrap_or(true), nodes: nodes.clone(), maker: w.maker, model: w.model, generation: w.generation.map(in_guest), tpm: w.tpm };
    let most = guest.ids.last().map_or(1, |n| n + 1) as u16;
    let node_of = guest.ids.iter().zip(&nodes.of).map(|(id, node)| (*id as u16, *node)).collect();
    let told = told::Told { nodes: nodes.memory.clone(), node_of, ids: most, below: pc.below, above: pc.above, taken, uuid: w.uuid, cpus: w.cpus.max(1).try_into().map_err(|_| Refused::new("there are too many processors"))?, hpet, ..Default::default() };
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..Default::default() };
    told::tell(&mut items, &told);
    w.boot.tell(&mut items);
    if w.generation.is_some() {
        // Here the firmware says where it put it.
        items.files.insert("etc/vmgenid_addr".into(), Item::Writable(vec![0; 8]));
    }
    let tables_of_pci = pc.seats().next().is_some() && pc.small.is_none();
    if pc.small.is_some() {
        small::tell(pc, w, &guest.ids, about, &mut items);
    } else if tables_of_pci || w.smbios.is_asked() {
        items.files.extend(smbios::FILES.map(String::from).into_iter().zip(smbios::made(pc, &w.smbios, w.version, w.uuid, about)?.map(Item::bytes)));
    }
    if let Some(kernel) = &w.kernel {
        // Under 4 GiB, so it fits.
        let kernel = given::Kernel { line: small::line(pc, w, &kernel.line), ..kernel.clone() };
        given::give(&mut items, &kernel, pc.below.saturating_sub(told::FOR_TABLES) as u32)?;
    }
    if let Some(control) = about.control {
        items.files.insert("etc/msr_feature_control".into(), Item::bytes(control.to_le_bytes()));
    }
    let its = guest.clone();
    let make = move || {
        let kept = kept.upgrade();
        let pc = kept.as_ref().and_then(|k| k.get()).map(|p| p.lock().unwrap_or_else(|e| e.into_inner()));
        pc.map(|pc| tables(&pc, &its).into_iter().map(|f| f.bytes).collect()).unwrap_or_default()
    };
    if tables_of_pci {
        items.later = Some(fw_cfg::Later { files: tables(pc, &guest).into_iter().map(|f| (f.name.to_string(), f.bytes.len() as u32)).collect(), make: Arc::new(make) });
    }
    let slot = pc.machine.add("fw_cfg", New::of::<FwCfg>(items)?)?;
    for (area, port) in told::PORTS {
        pc.machine.place(&slot, area, Some((Space::PORTS, port)));
    }
    // The memory of the clock lasts over a reset, also the first one.
    if let Some(clock) = pc.machine.slot("rtc") {
        pc.machine.reset(&clock, Reset::On);
        told::write_clock(&told, &mut pc.machine.door());
        w.boot.first(&mut pc.machine.door()).map_err(Refused::new)?;
    }
    Ok(())
}
const HPET: u64 = 0xfed0_0000;

/// Its first three numbers have the lowest byte first.
fn in_guest(mut id: [u8; 16]) -> [u8; 16] {
    id[..4].reverse();
    id[4..6].reverse();
    id[6..8].reverse();
    id
}

/// What the tables have to know besides what there is in the machine.
#[derive(Clone)]
struct Guest {
    /// Of all the processors that there may be; only the first ones are there.
    ids: Vec<u32>,
    there: usize,
    smm: bool,
    nodes: Nodes,
    /// Whose the tables say that they are, if it was asked.
    maker: Option<[u8; 6]>,
    model: Option<[u8; 8]>,
    generation: Option<[u8; 16]>,
    tpm: Option<about::Tpm>,
}

/// The tables of ACPI, with the registers where the firmware has put them by now.
fn tables(pc: &Pc, guest: &Guest) -> Vec<Extra> {
    oxhive_engine_tables::acpi(&told_of(pc, guest)).for_firmware()
}
fn told_of(pc: &Pc, guest: &Guest) -> about::Pc {
    let found = pc.found();
    let express = pc.seats().next().is_some_and(|(s, _)| s.link == Link::Root);
    let mut has = about::Pc::new(if express { about::Kind::Q35 } else { about::Kind::I440fx }, guest.ids.len() as u32);
    for (n, (p, id)) in has.processors.iter_mut().zip(&guest.ids).enumerate() {
        *p = about::Processor { apic: *id, present: n < guest.there, node: guest.nodes.of.get(n).copied().unwrap_or(0) };
    }
    guest.nodes.tell(&mut has, pc.below);
    (has.generation, has.tpm) = (guest.generation, guest.tpm);
    // The first one that keeps errors is told, also before the firmware gives it a place.
    has.errors = errors(&found).map(|at| at.unwrap_or(u64::MAX));
    (has.smm, has.hpet) = (guest.smm, pc.hpet.is_some());
    has.processor_plug = false;
    (has.maker, has.model) = (guest.maker.unwrap_or(has.maker), guest.model.unwrap_or(has.model));
    let span = |(first, last)| about::Span { first, last };
    (has.power, has.express, has.low_hole, has.high_hole) = (found.power.unwrap_or(0), found.express.map(span), span(found.low), Some(span(found.high)));
    let mut isa = vec![about::Isa::Clock, about::Isa::Keyboard];
    isa.extend((1..).zip([(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)]).take(pc.serials.len()).map(|(number, (port, irq))| about::Isa::Serial { number, port, irq }));
    let there = PARALLELS.into_iter().enumerate().filter(|(n, _)| pc.machine.slot(&format!("parallel{n}")).is_some());
    isa.extend(there.map(|(n, (port, irq))| about::Isa::Parallel { number: n as u8 + 1, port, irq }));
    if guest.tpm.is_some_and(|t| t.kind != about::TpmKind::Crb) {
        isa.push(about::Isa::Tpm);
    }
    buses(pc, &found, isa, &mut has);
    has
}
/// Where the registers of the first one that keeps errors are, if they have a place.
pub fn errors(found: &Found) -> Option<Option<u64>> {
    found.devices.iter().find_map(|d| {
        let n = d.slot.shape().areas.iter().position(|a| a.name == erst::REGISTERS)?;
        Some(d.slot.places().0.get(n).copied().flatten().map(|(_, at)| at))
    })
}
/// The buses with their devices, and whether ACPI plugs in them.
pub fn buses(pc: &Pc, found: &Found, isa: Vec<about::Isa>, to: &mut about::Pc) {
    // The registers are there or not, and that is all: the tables cannot say another thing.
    to.pci_plug = pc.machine.slot(plugging::KIND.name).is_some();
    to.root = bus(found, Bus::ROOT, false, &pc.south, &isa);
}
/// A bus, with what is behind each device of it. It has a bridge that was there before it, so this ends.
fn bus(all: &Found, this: Bus, express: bool, south: &Arc<Slot>, isa: &[about::Isa]) -> about::Bus {
    let plug = all.buses.contains(&this);
    let role = |d: &Device| match d.behind {
        Some(behind) => about::Role::Bridge(bus(all, behind, d.is_port, south, isa)),
        None if Arc::ptr_eq(&d.slot, south) => about::Role::South(isa.to_vec()),
        None if d.class == 0x03_00_00 => about::Role::Screen,
        None => about::Role::Plain,
    };
    let devices = all.devices.iter().filter(|d| d.seat.bus == this).map(|d| about::Device { devfn: d.seat.devfn, role: role(d), plugs: plug && d.goes, index: d.index });
    about::Bus { plug, express, devices: devices.collect() }
}

/// Memory if it is asked for, and nothing else.
fn none(w: &Wanted, _: Kernel<'_>) -> Result<Made, Refused> {
    if w.cpus > 1 {
        return Err(Refused::new(format!("Invalid SMP CPUs {}. The max CPUs supported by machine 'none' is 1", w.cpus)));
    }
    let parts = w.memory.filter(|m| *m > 0).map(|len| Part { start: 0, len, file: None, read_only: false });
    Ok(Machine::new(Setup { memory: Memory::new(parts.into_iter().collect())?, held: w.held, nobody_in_ports: 0xff, nobody: 0 }).into())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::line;
    use oxhive_engine_base::{Cx, Device as Chip, Lines, Opt, Place, Shape, Size, state};
    use oxhive_engine_boards::Root;
    use oxhive_engine_boards::board::{Thing, Value};
    use oxhive_engine_talk::json::{Json, object, parse};
    use oxhive_engine_talk::qmp::Channel;

    state! {
        struct BridgeState: "tiny-bridge", version 1 {
            pins: [u32; 4],
        }
    }
    /// It only has pins.
    struct Bridge(BridgeState);
    impl Chip for Bridge {
        const NAME: &'static str = "tiny-bridge";
        type Setup = ();
        type State = BridgeState;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(Bridge(BridgeState { pins: [0; 4] }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![], lines_in: vec![Lines { name: "pins", first: 0, count: 128 }], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut BridgeState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {
            self.0.pins = [0; 4];
        }
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    }

    const ON: On = On { program: "x86_64", cpu: "tiny-cpu", order: Order::Big, usual: false };
    pub static TINY: all::Board = all::Board {
        name: "tiny",
        aliases: &["least"],
        about: "a board of the tests",
        on: &[ON, On { program: "aarch64", ..ON }],
        cpus: 2,
        memory: 1 << 20,
        ram: Some("tiny.ram"),
        options: &[Opt { name: "colour", kind: "number", about: "what it has at 0x10" }],
        make: tiny,
        ..all::Board::PLAIN
    };
    fn tiny(w: &all::Wanted) -> Result<all::Made, Refused> {
        let memory = Memory::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }])?;
        let machine = Machine::new(Setup { memory, held: w.held, nobody_in_ports: 0, nobody: 0 });
        let bridge = machine.add("bridge", New::of::<Bridge>(())?)?;
        let mut made = all::Made::from(machine.clone());
        made.buses = Some(Box::new(Root::new(&machine, &bridge, Link::Pci)?));
        let colour: u8 = w.options.fitting("colour")?.unwrap_or(1);
        made.begins.push((0x10, [colour].into()));
        made.chance.push((0x20, 16));
        let thing = |path: &str, kind: &str, values, slot| Thing { path: path.into(), kind: kind.into(), values, slot };
        made.things.push(thing("/machine/box", "container", Vec::new(), None));
        made.things.push(thing("/machine/box/bridge", "tiny-bridge", vec![("colour".into(), Value::Number("uint8", colour.into()))], Some(bridge)));
        Ok(made)
    }

    fn asked(words: &[&str]) -> Result<Engine, String> {
        let words = ["-accel", "qtest"].iter().chain(words).map(|w| w.to_string());
        crate::read(line::options(words)?).map(|a| a.engine)
    }
    fn answers(e: &Engine, orders: &[&str]) -> Vec<Json> {
        lines(e, orders).iter().map(|l| l.get("return").cloned().unwrap_or_else(|| panic!("{l:?}"))).collect()
    }
    /// All that is said, events too.
    fn lines(e: &Engine, orders: &[&str]) -> Vec<Json> {
        #[derive(Clone, Default)]
        struct Said(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Said {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let said = Said::default();
        Channel::serve(e, &e.events, format!("{{'execute': 'qmp_capabilities'}}{}", orders.concat()).as_bytes(), said.clone(), false).unwrap();
        let text = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
        text.lines().skip(2).map(|l| parse(l.as_bytes()).unwrap()).collect()
    }

    #[test]
    fn a_board_that_is_no_pc() {
        let e = asked(&["-machine", "least,colour=7", "-device", "pci-sample,id=one,messages=2", "-device", "pci-sample"]).unwrap();
        e.make().unwrap();
        let get = |path: &str, what: &str| format!("{{'execute': 'qom-get', 'arguments': {{'path': '{path}', 'property': '{what}'}}}}");
        let all = answers(&e, &[
            "{'execute': 'query-machines'}",
            &get("/machine", "type"),
            &get("/machine/box/bridge", "colour"),
            &get("/machine/peripheral/one", "type"),
            &get("/machine/peripheral/one", "messages"),
            &get("/machine/peripheral-anon/device[0]", "realized"),
            "{'execute': 'query-memory-size-summary'}",
        ]);
        let list = all[0].list().unwrap();
        let it = list.iter().find(|m| m.get("name").and_then(Json::text) == Some("tiny")).unwrap();
        let text = |k: &str| it.get(k).and_then(Json::text).map(String::from);
        assert_eq!([text("alias"), text("default-cpu-type"), text("default-ram-id")], ["least", "tiny-cpu", "tiny.ram"].map(|t| Some(t.to_string())));
        assert_eq!(it.get("cpu-max"), Some(&2.into()));
        assert_eq!(all[1..6], ["tiny-machine".into(), Json::from(7u64), "pci-sample".into(), Json::from(2u64), true.into()]);
        assert_eq!(all[6].get("base-memory"), Some(&Json::from(1u64 << 20)));

        // The two are in the bus, one after another.
        let m = e.machine().unwrap();
        let mut door = m.door();
        let mut id = |device: u64| {
            let mut b = [0; 4];
            door.read(Bus::ROOT.config(), device << 15, &mut b);
            u32::from_le_bytes(b)
        };
        assert!(id(0) != 0 && id(0) == id(1) && id(2) != id(0));
        // What the board leaves in the memory is there again after a reset.
        let mut b = [0];
        let chance = || {
            let mut b = [0; 16];
            m.memory().read(0x20, &mut b).unwrap();
            b
        };
        let before = chance();
        m.memory().write(0x10, &[0]).unwrap();
        e.restart(e.now(), false, "host-qmp-system-reset").unwrap();
        m.memory().read(0x10, &mut b).unwrap();
        assert_eq!((b, e.board.order_here()), ([7], Order::Big));
        assert!(before != [0; 16] && chance() != before);
    }

    /// The board of pseries, whichever program this is.
    pub static PLUGS: all::Board = all::Board {
        name: "plugs",
        on: &[ON],
        cpus: 8,
        memory: 256 << 20,
        hotplugs_cpus: true,
        make: |w| oxhive_engine_boards::BOARDS.iter().find(|b| b.name == "pseries-10.0").ok_or_else(|| Refused::new("there is no pseries"))?.made(w),
        ..all::Board::PLAIN
    };
    #[test]
    fn a_board_whose_cores_and_cards_come_and_go() {
        let e = asked(&["-machine", "plugs", "-smp", "1,sockets=2,cores=3,threads=1,maxcpus=6", "-device", "pci-sample,id=first"]).unwrap();
        e.make().unwrap();
        // What it says to each order, and what it tells meanwhile: the names of those that have gone.
        let say = |order: &str| {
            let lines = lines(&e, &[order]);
            let gone = |l: &Json| (l.get("event").and_then(Json::text) == Some("DEVICE_DELETED")).then(|| l.get("data").and_then(|d| d.get("device")).and_then(Json::text).unwrap_or("?").to_string());
            (lines.iter().filter_map(gone).collect::<Vec<_>>(), lines.iter().find_map(|l| l.get("return").or(l.get("error")).cloned()).unwrap())
        };
        let add = |what: &str| say(&format!("{{'execute': 'device_add', 'arguments': {{{what}}}}}"));
        let del = |id: &str| say(&format!("{{'execute': 'device_del', 'arguments': {{'id': '{id}'}}}}"));
        let there = || say("{'execute': 'query-hotpluggable-cpus'}").1.list().unwrap().iter().filter(|c| c.get("qom-path").is_some()).count();
        let all = say("{'execute': 'query-hotpluggable-cpus'}").1;
        let kind = all.list().unwrap()[0].get("type").and_then(Json::text).unwrap().to_string();
        assert_eq!((all.list().unwrap().len(), there(), kind.as_str()), (6, 1, "power10_v2.0-spapr-cpu-core"));
        for n in 1..6 {
            assert_eq!(add(&format!("'driver': '{kind}', 'core-id': {n}, 'id': 'core-{n}'")), (vec![], object([])));
        }
        assert_eq!((there(), say("{'execute': 'query-cpus-fast'}").1.list().unwrap().len()), (6, 6));
        // The place and the name are taken, and a card may not have it either.
        assert!(add(&format!("'driver': '{kind}', 'core-id': 5, 'id': 'more'")).1.get("class").is_some());
        assert!(add("'driver': 'pci-sample', 'id': 'core-5'").1.get("class").is_some());
        // The guest has not looked at it, and its place is free again.
        assert_eq!(del("core-5"), (vec!["core-5".into()], object([])));
        assert!(del("core-5").1.get("class").is_some());
        assert_eq!((there(), add(&format!("'driver': '{kind}', 'core-id': 5, 'id': 'core-5'")).1), (6, object([])));
        assert_eq!(add("'driver': 'pci-sample', 'id': 'second'"), (vec![], object([])));
        assert_eq!(del("second").0, ["second"]);
        // The first card was there when the guest began, so that it is asked; a reset finishes it, and it is told only once.
        assert_eq!(del("first"), (vec![], object([])));
        assert_eq!(say("{'execute': 'system_reset'}").0, ["first"]);
        assert_eq!(say("{'execute': 'system_reset'}").0, Vec::<String>::new());
        assert!(e.machine().unwrap().slot("first").is_none() && del("first").1.get("class").is_some());
    }

    #[test]
    fn each_name_is_of_one() {
        for (n, b) in BOARDS.iter().enumerate() {
            assert!(!BOARDS[..n].iter().any(|o| o.is(b.name) || b.aliases.iter().any(|a| o.is(a))), "{}", b.name);
            assert_eq!(b.is_pc() && !b.is_small() && !b.is_old(), b.version.is_some(), "{}", b.name);
        }
        let name = |short: &str| BOARDS.iter().find(|b| b.is(short)).map(|b| b.name);
        assert_eq!((name("q35"), name("pc"), name("none"), name("pc-q35-1.0")), (Some("pc-q35-10.0"), Some("pc-i440fx-10.0"), Some("none"), None));
        // Each program makes one of them if nobody says which.
        for program in ["x86_64", "i386"] {
            let usual: Vec<_> = BOARDS.iter().filter(|b| b.on(program).is_some_and(|o| o.usual)).map(|b| b.name).collect();
            assert_eq!(usual, ["pc-i440fx-10.0"], "{program}");
        }
    }

    #[test]
    fn what_is_plugged_is_told_as_the_registers_have_it() {
        let options = |all: &[(&str, &str)]| Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
        let told = |name: &str, off: Option<&str>| {
            let b = BOARDS.iter().find(|b| b.is(name)).unwrap();
            let globals = off.iter().map(|chip| (chip.to_string(), "acpi-pci-hotplug-with-bridge-support".into(), "off".into())).collect();
            let mut pc = b.build(&Wanted { held: true, cpus: 1, version: b.version, globals, ..Wanted::default() }, None).unwrap().pc.unwrap();
            if name == "q35" {
                pc.port("a", options(&[("chassis", "1")])).unwrap();
                pc.port("b", options(&[("chassis", "2")])).unwrap();
            } else {
                pc.bridge("a", options(&[("chassis_nr", "1")])).unwrap();
            }
            pc.ready().unwrap();
            let guest = Guest { ids: vec![0], there: 1, smm: true, nodes: Nodes::default(), maker: None, model: None, generation: None, tpm: None };
            let has = told_of(&pc, &guest);
            let behind: Vec<_> = has.root.devices.iter().filter_map(|d| if let about::Role::Bridge(b) = &d.role { Some((b.plug, b.express, d.plugs)) } else { None }).collect();
            (has.pci_plug, has.root.plug, behind)
        };
        assert_eq!(told("pc", None), (true, true, vec![(true, false, false)]));
        assert_eq!(told("q35", None), (true, false, vec![(true, true, false); 2]));
        assert_eq!(told("pc", Some("PIIX4_PM")), (false, false, vec![(false, false, false)]));
        assert_eq!(told("q35", Some("ICH9-LPC")), (false, false, vec![(false, true, false); 2]));
    }

    #[test]
    fn what_a_version_or_a_global_changes_reaches_the_board() {
        let make = |name: &str, globals: &[(&str, &str, &str)]| {
            let b = BOARDS.iter().find(|b| b.is(name)).unwrap();
            let globals = globals.iter().map(|g| (g.0.into(), g.1.into(), g.2.into())).collect();
            b.build(&Wanted { held: true, cpus: 1, version: b.version, globals, ..Wanted::default() }, None).map(|m| m.pc.is_some())
        };
        for b in BOARDS.iter().filter(|b| b.is_bare() || b.is_pc()) {
            assert_eq!(make(b.name, &[]).unwrap(), b.is_pc(), "{}", b.name);
        }
        assert!(make("q35", &[("ICH9-LPC", "noreboot", "off")]).unwrap());
        assert!(make("q35", &[("ICH9-LPC", "noreboot", "perhaps")]).is_err());
    }

    #[test]
    fn what_a_board_does_not_take() {
        let no = |words: &[&str]| asked(words).err().unwrap_or_default();
        assert!(no(&["-machine", "tiny,shape=1"]).ends_with("Invalid parameter 'shape'"));
        assert!(no(&["-machine", "none,colour=1"]).ends_with("Invalid parameter 'colour'"));
        let made = |words: &[&str]| asked(words).unwrap().make().err().unwrap_or_default();
        assert_eq!(made(&["-machine", "tiny", "-smp", "3"]), "Invalid SMP CPUs 3. The max CPUs supported by machine 'tiny' is 2");
        assert!(made(&["-machine", "tiny,colour=300"]).contains("colour=300"));
        assert!(made(&["-machine", "tiny", "-device", "pci-sample,addr=2", "-device", "pci-sample,addr=2"]).contains("02.0 is taken"));
    }
}
