// Own
//! The machines that can be asked for. One more is one more in `BOARDS`.
use crate::boot::Boot;
use crate::clock;
use crate::flash::Firmware;
use crate::cpu;
use crate::numa::Nodes;
use crate::{ide, small, smbios};
use oxhive_engine_base::{Machine, Made as New, Memory, Options, Order, Part, Refused, Reset, Setup, Sink, Slot, Space};
use oxhive_engine_boards::{Device, Found, Pc, Version};
use oxhive_engine_boot::fw_cfg::{self, FwCfg, Item};
use oxhive_engine_boot::{given, pc as told};
use crate::ide::Cables;
use oxhive_engine_drives::ata;
use oxhive_engine_pci::{Bus, Link, erst, host, plugging};
use oxhive_engine_tables::{Extra, machine as about};
use std::collections::BTreeMap;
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
    /// Nobody looks at a screen: the firmware uses the terminal.
    pub headless: bool,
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
    pub machine: Arc<Machine>,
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
        Made { machine, pc: None, taken: Vec::new() }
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

pub struct Board {
    pub name: &'static str,
    /// A short name for the newest one of its kind.
    pub alias: Option<&'static str>,
    pub version: Option<Version>,
    pub deprecated: bool,
    /// How many processors it can have.
    pub cpus: u32,
    pub order: Order,
    /// The controller of drives that it has.
    pub ide: Cables,
    /// The machine with its devices joined and in their places. The first reset and the processors come after it.
    pub make: fn(&Wanted, Kernel<'_>) -> Result<Made, Refused>,
}

impl Board {
    /// What a board is if nothing else is said of it.
    pub const PLAIN: Board = Board { name: "none", alias: None, version: None, deprecated: false, cpus: 1, order: Order::Little, ide: Cables { cables: 0, each: 0, path: "" }, make: none };

    pub fn is(&self, name: &str) -> bool {
        self.name == name || self.alias == Some(name)
    }
    /// It has nothing but its memory, and any architecture has it.
    pub fn is_bare(&self) -> bool {
        self.name == "none"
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
        self.is_bare() || matches!(crate::orders::architecture(), "x86_64" | "i386")
    }
}

/// What a PC has if nobody says how much.
pub const MEMORY: u64 = 128 << 20;

/// The most processors that the controllers of interrupts of a PC can tell from each other here.
const MOST: u32 = 255;

pub static BOARDS: LazyLock<Vec<Board>> = LazyLock::new(|| {
    let pc = |l: oxhive_engine_boards::versions::Listed| Board {
        // They live as long as the program.
        name: l.version.to_string().leak(),
        alias: l.alias(),
        version: Some(l.version),
        deprecated: l.deprecated,
        cpus: l.most_cpus.min(MOST),
        ide: if l.version.q35 { Cables { cables: 6, each: 1, path: "/pci@i0cf8/pci8086,2922@1f,2" } } else { Cables { cables: 2, each: 2, path: "/pci@i0cf8/ide@1,1" } },
        make: if l.version.q35 { q35 } else { i440fx },
        ..Board::PLAIN
    };
    let small = Board { name: "microvm", cpus: 288.min(MOST), make: small::make, ..Board::PLAIN };
    let old = Board { name: "isapc", ide: Cables { cables: 2, each: 2, path: ide::OLD }, make: isapc, ..Board::PLAIN };
    [Board::PLAIN, small, old].into_iter().chain(Version::all().map(pc)).collect()
});

/// The one that there is without `-machine`: by the name with which QEMU starts a PC, that of QEMU.
pub fn by_itself() -> Option<&'static Board> {
    std::env::args().next().filter(|me| me.ends_with("qemu-system-x86_64") || me.ends_with("qemu-system-i386"))?;
    BOARDS.iter().find(|b| b.is("pc"))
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
        memory: vec![Part { start: 0, len: w.memory.unwrap_or(MEMORY), file: None, read_only: false }],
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
    Ok(Made { machine: pc.machine.clone(), pc: Some(pc), taken })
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
    let part = Part { start: 0, len: w.memory.unwrap_or(MEMORY), file: None, read_only: false };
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
    Ok(Made { machine: pc.machine.clone(), pc: Some(pc), taken })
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
    items.number(fw_cfg::key::NOGRAPHIC, u16::from(w.headless).to_le_bytes());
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
mod tests {
    use super::*;

    #[test]
    fn each_name_is_of_one() {
        for (n, b) in BOARDS.iter().enumerate() {
            assert!(!BOARDS[..n].iter().any(|o| o.is(b.name) || b.alias.is_some_and(|a| o.is(a))), "{}", b.name);
            assert_eq!(b.is_bare() || b.is_small() || b.is_old(), b.version.is_none(), "{}", b.name);
        }
        let name = |short: &str| BOARDS.iter().find(|b| b.is(short)).map(|b| b.name);
        assert_eq!((name("q35"), name("pc"), name("none"), name("pc-q35-1.0")), (Some("pc-q35-10.0"), Some("pc-i440fx-10.0"), Some("none"), None));
    }

    #[test]
    fn what_is_plugged_is_told_as_the_registers_have_it() {
        let options = |all: &[(&str, &str)]| Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
        let told = |name: &str, off: Option<&str>| {
            let b = BOARDS.iter().find(|b| b.is(name)).unwrap();
            let globals = off.iter().map(|chip| (chip.to_string(), "acpi-pci-hotplug-with-bridge-support".into(), "off".into())).collect();
            let mut pc = (b.make)(&Wanted { held: true, cpus: 1, version: b.version, globals, ..Wanted::default() }, None).unwrap().pc.unwrap();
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
            (b.make)(&Wanted { held: true, cpus: 1, version: b.version, globals, ..Wanted::default() }, None).map(|m| m.pc.is_some())
        };
        for b in BOARDS.iter() {
            assert_eq!(make(b.name, &[]).unwrap(), !b.is_bare(), "{}", b.name);
        }
        assert!(make("q35", &[("ICH9-LPC", "noreboot", "off")]).unwrap());
        assert!(make("q35", &[("ICH9-LPC", "noreboot", "perhaps")]).is_err());
    }
}
