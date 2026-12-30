// Own
//! The machines that can be asked for. One more is one more in `BOARDS`.
use crate::flash::Firmware;
use crate::smbios::{self, Processors};
use oxhive_engine_base::{Machine, Made as New, Memory, Options, Order, Part, Refused, Reset, Setup, Sink, Slot, Space};
use oxhive_engine_boards::{Device, Pc, Version};
use oxhive_engine_boot::fw_cfg::{self, FwCfg, Item};
use oxhive_engine_boot::{given, pc as told};
use crate::ide::Cables;
use oxhive_engine_drives::ata;
use oxhive_engine_pci::{Bus, Link, host};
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
    /// What `-rtc` says.
    pub clock: Option<oxhive_engine_chips::rtc::Setup>,
    /// The program that is run first.
    pub firmware: Firmware,
    /// How many serial ports.
    pub serials: Option<usize>,
    pub smm: Option<bool>,
    pub boot: crate::boot::Boot,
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
    [Board::PLAIN].into_iter().chain(Version::all().map(pc)).collect()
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
fn pc(make: fn(oxhive_engine_boards::Wanted) -> Result<Pc, Refused>, w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    let part = Part { start: 0, len: w.memory.unwrap_or(MEMORY), file: None, read_only: false };
    let smm = w.smm.unwrap_or(true);
    let pc = make(oxhive_engine_boards::Wanted {
        memory: vec![part],
        most_below: w.most_below,
        firmware: Vec::new(),
        serials: w.serials.unwrap_or(1),
        smm,
        cpus: w.cpus,
        clock: w.clock.clone(),
        kernel: kernel.is_some(),
        held: w.held,
        version: w.version,
        globals: w.globals.clone(),
        // The tables do not say it yet.
        acpi_plugs: false,
        drives: w.drives.clone(),
    })?;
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
    if let Some(port) = w.debug {
        pc.chip("debugcon", &oxhive_engine_chips::debugcon::KIND, &Options::default(), &[(0, port.into())], &[])?;
    }
    Ok(Made { machine: pc.machine.clone(), pc: Some(pc), taken })
}

/// What the firmware reads of the machine, if there is one. When it has all its devices; `kept` is where it will be then.
pub fn tell(pc: &Pc, w: &Wanted, about: &Processors, taken: Vec<(u64, u64)>, kept: Weak<Kept>) -> Result<(), Refused> {
    if w.firmware.is_empty() {
        return Ok(());
    }
    let mut door = pc.machine.door();
    let hpet = pc.hpet.is_some().then(|| {
        let mut can = [0; 4];
        door.read(Space::MEMORY, HPET, &mut can);
        (u32::from_le_bytes(can), HPET)
    });
    let told = told::Told { below: pc.below, above: pc.above, taken, uuid: w.uuid, cpus: w.cpus.max(1).try_into().map_err(|_| Refused::new("there are too many processors"))?, hpet, ..Default::default() };
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..Default::default() };
    told::tell(&mut items, &told);
    w.boot.tell(&mut items);
    items.files.extend(smbios::FILES.map(String::from).into_iter().zip(smbios::made(pc, &w.smbios, w.uuid, about)?.map(Item::bytes)));
    if let Some(kernel) = &w.kernel {
        // Under 4 GiB, so it fits.
        given::give(&mut items, kernel, pc.below.saturating_sub(told::FOR_TABLES) as u32)?;
    }
    let (cpus, smm, of) = (w.cpus.max(1), w.smm.unwrap_or(true), (w.maker, w.model));
    let make = move || {
        let kept = kept.upgrade();
        let pc = kept.as_ref().and_then(|k| k.get()).map(|p| p.lock().unwrap_or_else(|e| e.into_inner()));
        pc.map(|pc| tables(&pc, cpus, smm, of).into_iter().map(|f| f.bytes).collect()).unwrap_or_default()
    };
    items.later = Some(fw_cfg::Later { files: tables(pc, cpus, smm, of).into_iter().map(|f| (f.name.to_string(), f.bytes.len() as u32)).collect(), make: Arc::new(make) });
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

/// The tables of ACPI, with the registers where the firmware has put them by now.
fn tables(pc: &Pc, cpus: u32, smm: bool, of: (Option<[u8; 6]>, Option<[u8; 8]>)) -> Vec<Extra> {
    let found = pc.found();
    let express = pc.seats().next().is_some_and(|(s, _)| s.link == Link::Root);
    let mut has = about::Pc::new(if express { about::Kind::Q35 } else { about::Kind::I440fx }, cpus);
    (has.smm, has.hpet) = (smm, pc.hpet.is_some());
    (has.maker, has.model) = (of.0.unwrap_or(has.maker), of.1.unwrap_or(has.model));
    // Nothing is plugged with the help of the tables: the ports of PCI Express do it by themselves.
    (has.pci_plug, has.processor_plug) = (false, false);
    let span = |(first, last)| about::Span { first, last };
    (has.power, has.express, has.low_hole, has.high_hole) = (found.power.unwrap_or(0), found.express.map(span), span(found.low), Some(span(found.high)));
    let mut isa = vec![about::Isa::Clock, about::Isa::Keyboard];
    isa.extend((1..).zip([(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)]).take(pc.serials.len()).map(|(number, (port, irq))| about::Isa::Serial { number, port, irq }));
    has.root.devices = devices(&found.devices, Bus::ROOT, &pc.south, &isa);
    oxhive_engine_tables::acpi(&has).for_firmware()
}
/// Those of a bus, with what is behind each one. A bus has a bridge that was there before it, so this ends.
fn devices(all: &[Device], bus: Bus, south: &Arc<Slot>, isa: &[about::Isa]) -> Vec<about::Device> {
    let role = |d: &Device| match d.behind {
        Some(behind) => about::Role::Bridge(about::Bus { plug: false, express: d.plugs, devices: devices(all, behind, south, isa) }),
        None if Arc::ptr_eq(&d.slot, south) => about::Role::South(isa.to_vec()),
        None if d.class == 0x03_00_00 => about::Role::Screen,
        None => about::Role::Plain,
    };
    all.iter().filter(|d| d.seat.bus == bus).map(|d| about::Device { devfn: d.seat.devfn, role: role(d), plugs: false, index: 0 }).collect()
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
            assert_eq!(b.is_bare(), b.version.is_none(), "{}", b.name);
        }
        let name = |short: &str| BOARDS.iter().find(|b| b.is(short)).map(|b| b.name);
        assert_eq!((name("q35"), name("pc"), name("none"), name("pc-q35-1.0")), (Some("pc-q35-10.0"), Some("pc-i440fx-10.0"), Some("none"), None));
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
