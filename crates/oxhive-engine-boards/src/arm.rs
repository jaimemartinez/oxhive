// Spec: docs/engine-specs/arm-virt.md, arm-boot.md
// Public: ARM IHI 0048B, GIC version 2; ARM DEN 0094, Base System Architecture; the technical manuals of each Cortex and Neoverse, for what each model has
//! `virt` of ARM, of 32 and 64 bits: a machine that is of nobody, with devices that a guest finds in a tree or in the tables of ACPI, and the versions that it has had. docs/ARM-PROCESSOR.md says what goes between it and its processors.
use crate::board::{self, Board, Contents, Firmware, On, Processor, Seen, Smbios, Topology, Value, Wanted};
use crate::generic::{self, FlashPlace, Platform, asked};
use crate::places::Places;
use crate::program;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Opt, Options, Order, Part, Refused, Slot, Space};
use oxhive_engine_boot::fw_cfg::{self, Item, key};
use oxhive_engine_chips::acpi_ged::{self, Ged, GedSetup};
use oxhive_engine_chips::arm_gic::{Gic, GicSetup, Out, What};
use oxhive_engine_chips::arm_gicv2m::{self, Frame, FrameSetup};
use oxhive_engine_chips::arm_gicv3 as v3;
use oxhive_engine_chips::arm_timer::{self, Timer, TimerSetup, Which};
use oxhive_engine_chips::msi_ways::{Ways, WaysSetup};
use oxhive_engine_chips::pl011::{Pl011, Pl011Setup};
use oxhive_engine_chips::pl031::Pl031;
use oxhive_engine_chips::pl061::{self, Pl061, Pl061Setup};
use oxhive_engine_chips::{gpio_key, virtio_place};
use oxhive_engine_pci::gpex::{Piece, Setup as BridgeSetup};
use oxhive_engine_tables::arm::{self as told, Calls, Core, Seeds, Start, line, map};
use oxhive_engine_tables::arm_acpi::{self, Told};
use oxhive_engine_tables::fdt;
use oxhive_engine_tables::machine::Span;
use std::sync::Arc;

mod start;

/// Major and minor.
type Version = (u32, u32);

const NEWEST: Board = Board {
    name: "virt-10.0",
    aliases: &["virt"],
    about: "QEMU 10.0 ARM Virtual Machine",
    on: &[On { program: "aarch64", cpu: "cortex-a15-arm-cpu", order: Order::Little, usual: false }, On { program: "arm", cpu: "cortex-a15-arm-cpu", order: Order::Little, usual: false }],
    cpus: 512,
    ram: Some("mach-virt.ram"),
    card: Some("virtio-net-pci"),
    drives_by_virtio: true,
    options: &[
        Opt { name: "acpi", kind: "OnOffAuto", about: "Enable ACPI" },
        Opt { name: "secure", kind: "yes", about: "Set on/off to enable/disable the ARM Security Extensions (TrustZone)" },
        Opt { name: "virtualization", kind: "yes", about: "Set on/off to enable/disable emulating a guest CPU which implements the ARM Virtualization Extensions" },
        Opt { name: "highmem", kind: "yes", about: "Set on/off to enable/disable using physical address space above 32 bits" },
        Opt { name: "compact-highmem", kind: "yes", about: "Set on/off to enable/disable compact layout for high memory regions" },
        Opt { name: "highmem-redists", kind: "yes", about: "Set on/off to enable/disable high memory region for GICv3 or GICv4 redistributor" },
        Opt { name: "highmem-ecam", kind: "yes", about: "Set on/off to enable/disable high memory region for PCI ECAM" },
        Opt { name: "highmem-mmio", kind: "yes", about: "Set on/off to enable/disable high memory region for PCI MMIO" },
        Opt { name: "highmem-mmio-size", kind: "size", about: "Set the high memory region size for PCI MMIO" },
        Opt { name: "gic-version", kind: "text", about: "Set GIC version. Valid values are 2, 3, 4, host and max" },
        Opt { name: "iommu", kind: "text", about: "Set the IOMMU type. Valid values are none and smmuv3" },
        Opt { name: "default-bus-bypass-iommu", kind: "yes", about: "Set on/off to enable/disable bypass_iommu for default root bus" },
        Opt { name: "ras", kind: "yes", about: "Set on/off to enable/disable reporting host memory errors to a KVM guest using ACPI and guest external abort exceptions" },
        Opt { name: "mte", kind: "yes", about: "Set on/off to enable/disable emulating a guest CPU which implements the ARM Memory Tagging Extension" },
        Opt { name: "its", kind: "yes", about: "Set on/off to enable/disable ITS instantiation" },
        Opt { name: "dtb-randomness", kind: "yes", about: "Set off to disable passing random or non-deterministic dtb nodes to guest" },
        Opt { name: "dtb-kaslr-seed", kind: "yes", about: "Deprecated synonym of dtb-randomness" },
        Opt { name: "x-oem-id", kind: "text", about: "Override the default value of field OEMID in ACPI table header.The string may be up to 6 bytes in size" },
        Opt { name: "x-oem-table-id", kind: "text", about: "Override the default value of field OEM Table ID in ACPI table header.The string may be up to 8 bytes in size" },
    ],
    acpi: true,
    levels: &["sockets", "clusters", "cores", "threads"],
    places: true,
    smbios: Some(Smbios { memory: MEMORY, ..Smbios::PLAIN }),
    make: make::<10, 0>,
    ..Board::PLAIN
};

macro_rules! versions {
    ($($major:literal $minor:literal $kept:literal),*) => {
        [NEWEST, $(Board {
            name: concat!("virt-", $major, ".", $minor),
            aliases: &[],
            about: concat!("QEMU ", $major, ".", $minor, " ARM Virtual Machine"),
            // Six years after it came out one is told to be old.
            deprecated: !$kept,
            cpus: if $major == 2 { 255 } else { 512 },
            numa: $major < 5 || $major == 5 && $minor == 0,
            sockets_first: $major < 6 || $major == 6 && $minor < 2,
            smbios: Some(Smbios {
                version: if $major == 2 && $minor < 12 { "1.0" } else { "" },
                module: if $major < 9 || $major == 9 && $minor == 0 { 16 << 30 } else { 2047 << 40 },
                memory: MEMORY,
                ..Smbios::PLAIN
            }),
            make: make::<$major, $minor>,
            ..NEWEST
        }),*]
    };
}
/// All of them, the newest first.
#[rustfmt::skip]
pub static VIRT: [Board; 28] = versions!(
    9 2 true, 9 1 true, 9 0 true, 8 2 true, 8 1 true, 8 0 true, 7 2 true, 7 1 true, 7 0 false, 6 2 false, 6 1 false, 6 0 false, 5 2 false, 5 1 false, 5 0 false, 4 2 false, 4 1 false, 4 0 false,
    3 1 false, 3 0 false, 2 12 false, 2 11 false, 2 10 false, 2 9 false, 2 8 false, 2 7 false, 2 6 false
);

const MEMORY: u64 = 0x4000_0000;
const GIB: u64 = 1 << 30;
/// What is above of all, whatever memory there is, begins here or after.
const HIGH: u64 = 256 * GIB;
const FLASHES: [Space; 2] = [Space(6), Space(7)];
/// The interrupts of the controller, with the 32 of each processor.
const INTERRUPTS: u16 = 288;
const FROM_CARDS: u16 = 64;
const PLATFORM_LINES: u16 = 64;
/// Of the input of the PL061 that turns the machine off.
const BUTTON: u16 = 3;
/// Of those that are added without a bus.
const ALONE: &[&str] = &["ramfb", "uefi-vars-sysbus", "tpm-tis-device"];

/// The interrupts of a processor, by their numbers.
pub mod enters {
    pub const IRQ: u16 = 0;
    pub const FIQ: u16 = 1;
    pub const VIRTUAL_IRQ: u16 = 2;
    pub const VIRTUAL_FIQ: u16 = 3;
}
/// Those of each processor in the controller, besides the timers.
const COUNTERS: u16 = 23;
const MAINTENANCE: u16 = 25;

/// How many redistributors there is room for below the memory, and how many above it.
const REDISTRIBUTORS: Span = Span { first: 0x080a_0000, last: 0x08ff_ffff };
const NEAR: u32 = 123;
const FAR: u32 = 512;

/// Where a processor finds the registers that a device keeps for it: docs/ARM-PROCESSOR.md says how.
pub mod registers {
    use oxhive_engine_base::Space;
    pub const SPACE: Space = Space(4);
    pub const PROCESSOR: u32 = 22;
    pub const SIDE: u32 = 20;
    /// After the registers of a side, the pieces of the memory that are others for this processor, each one with room for 64 KiB.
    pub const PIECES: u64 = 1 << 19;
    pub const PIECE: u32 = 16;
}

/// What a board has to know of a model before there is any processor.
#[derive(Clone, Copy, Debug)]
struct Model {
    name: &'static str,
    /// How the tree says it.
    tree: &'static str,
    /// It runs instructions of 64 bits.
    wide: bool,
    /// How many bits an address of the memory has.
    bits: u32,
    /// Its EL2 can have a whole system, so that it has a virtual timer too: from 8.1 of the architecture on.
    hosts: bool,
    /// Its count goes at 1 GHz, but in the machines of 9.0 and before. The rest go at 62.5 MHz.
    fast: bool,
}
const MODELS: [Model; 14] = [
    model("cortex-a7", "arm,cortex-a7", false, 40, false),
    model("cortex-a15", "arm,cortex-a15", false, 40, false),
    model("cortex-a35", "arm,cortex-a35", true, 40, false),
    model("cortex-a53", "arm,cortex-a53", true, 40, false),
    model("cortex-a55", "arm,cortex-a55", true, 40, true),
    model("cortex-a57", "arm,cortex-a57", true, 44, false),
    model("cortex-a72", "arm,cortex-a72", true, 44, false),
    model("cortex-a76", "arm,cortex-a76", true, 40, true),
    model("cortex-a710", "arm,cortex-a710", true, 40, true),
    model("a64fx", "arm,a64fx", true, 48, true),
    model("neoverse-n1", "arm,neoverse-n1", true, 48, true),
    model("neoverse-n2", "arm,neoverse-n2", true, 48, true),
    model("neoverse-v1", "arm,neoverse-v1", true, 48, true),
    Model { fast: true, ..model("max", "arm,armv8", true, 52, true) },
];
const fn model(name: &'static str, tree: &'static str, wide: bool, bits: u32, hosts: bool) -> Model {
    Model { name, tree, wide, bits, hosts, fast: false }
}

/// What was asked for, once it is known that it makes sense.
struct How {
    version: Version,
    model: Model,
    acpi: bool,
    hypervisor: bool,
    /// There is a program in the first flash.
    firmware: bool,
    seeds: bool,
    errors: bool,
    maker: [u8; 6],
    named: [u8; 8],
    high: High,
    /// For the clock of the processors.
    frequency: u32,
    /// The controller is of version 3, with these regions of redistributors.
    third: Option<Vec<Span>>,
}

/// Where the things that are above of the memory go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct High {
    redistributors: Option<Span>,
    config: Span,
    memory: Option<Span>,
}

fn text<const N: usize>(o: &Options, name: &str, which: &str, usual: [u8; N]) -> Result<[u8; N], Refused> {
    let Some(text) = o.text(name) else { return Ok(usual) };
    let mut out = [b' '; N];
    let place = out.get_mut(..text.len()).ok_or_else(|| Refused::new(format!("User specified {which} value is bigger than {N} bytes in size")))?;
    place.copy_from_slice(text.as_bytes());
    Ok(out)
}
/// Bytes, or with a letter after them.
fn size(o: &Options, name: &str) -> Result<Option<u64>, Refused> {
    let Some(text) = o.text(name) else { return Ok(None) };
    let (digits, shift) = match text.char_indices().last() {
        Some((n, letter)) if !letter.is_ascii_digit() => (&text[..n], "BKMGTPE".find(letter.to_ascii_uppercase()).map(|n| 10 * n as u32)),
        _ => (text, Some(0)),
    };
    let number = digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse::<u64>().ok()).flatten();
    number.zip(shift).and_then(|(n, s)| n.checked_mul(1 << s)).map(Some).ok_or_else(|| Refused::new(format!("{name}={text}: that is not a size")))
}

impl How {
    fn read(w: &Wanted, version: Version) -> Result<How, Refused> {
        let o = &w.options;
        let yes = |name: &str, usual: bool| Ok::<bool, Refused>(o.yes(name)?.unwrap_or(usual));
        let lacks = |what: &str| Err(Refused::new(format!("{what} is not there yet in this machine")));
        let program = w.firmware_given();
        let model = Model::of(w)?;

        let hypervisor = yes("virtualization", false)?;
        let third = match o.text("gic-version") {
            None => w.cpus > 8,
            Some("2") => false,
            Some("3") => true,
            Some("max") if !hypervisor => true,
            Some("4") if !hypervisor => return Err(Refused::new("TCG does not support GICv4 emulation, is virtualization=on?")),
            Some("4" | "max") => return lacks("a GICv4"),
            Some("host") => return Err(Refused::new("gic-version=host requires KVM")),
            Some(_) => return Err(Refused::new("Invalid gic-version value\nValid values are 3, 2, host, max.")),
        };
        // In the old ones there was none, or it was only with KVM.
        if yes("its", true)? && third && version >= (6, 2) {
            return lacks("the ITS of a GICv3, that is left out with its=off,");
        }
        match o.text("iommu") {
            None | Some("none") => {}
            Some("smmuv3") => return lacks("the SMMU"),
            Some(_) => return Err(Refused::new("Invalid iommu value\nValid values are none, smmuv3.")),
        }
        if yes("secure", false)? {
            return lacks("the secure world");
        }
        if yes("mte", false)? {
            return lacks("the memory of tags");
        }
        // Looked at also when they change nothing here.
        yes("default-bus-bypass-iommu", false)?;

        let above = yes("highmem", true)?;
        let bits = if above { model.bits } else { 32 };
        let beyond = (MEMORY.saturating_add(w.memory)).saturating_sub(1 << bits);
        if beyond > 0 {
            return Err(Refused::new(format!("Addressing limited to {bits} bits, but memory exceeds it by {beyond} bytes")));
        }
        let largest = size(o, "highmem-mmio-size")?.unwrap_or(512 * GIB);
        if !largest.is_power_of_two() {
            return Err(Refused::new("highmem-mmio-size is not a power of 2"));
        }
        if largest < 512 * GIB {
            return Err(Refused::new("highmem-mmio-size cannot be set to a lower value than the default (512 GiB)"));
        }
        let redistributors = above && yes("highmem-redists", true)?;
        // A guest of 32 bits with a firmware never looks above, and before 3.0 nobody did.
        let config = above && yes("highmem-ecam", true)? && version >= (3, 0) && (model.wide || !program);
        let cards = above && yes("highmem-mmio", true)?;
        let compact = yes("compact-highmem", version >= (7, 2))?;
        let high = High::placed(MEMORY + w.memory, bits, compact, [(64 << 20, redistributors), (256 << 20, config), (largest, cards)]);
        let more = high.redistributors.filter(|_| w.cpus > NEAR);
        let most = if !third {
            8
        } else if high.redistributors.is_some() {
            FAR
        } else {
            NEAR
        };
        if w.cpus > most {
            let help = if third && !redistributors { "\nTry 'highmem-redists=on' for more CPUs" } else { "" };
            return Err(Refused::new(format!("Number of SMP CPUs requested ({}) exceeds max CPUs supported by machine 'mach-virt' ({most}){help}", w.cpus)));
        }
        Ok(How {
            third: third.then(|| [REDISTRIBUTORS].into_iter().chain(more).collect()),
            version,
            model,
            acpi: asked(o, "acpi", true)?,
            hypervisor,
            firmware: program,
            seeds: yes("dtb-randomness", yes("dtb-kaslr-seed", true)?)?,
            errors: yes("ras", false)?,
            maker: text(o, "x-oem-id", "oem-id", *b"BOCHS ")?,
            named: text(o, "x-oem-table-id", "oem-table-id", *b"BXPC    ")?,
            high,
            frequency: if model.fast && version >= (9, 1) { 1_000_000_000 } else { 62_500_000 },
        })
    }
    /// The device of events is there, and not the pin.
    fn events(&self) -> bool {
        self.firmware && self.acpi && self.model.wide && self.version >= (4, 2)
    }
}

impl Model {
    fn of(w: &Wanted) -> Result<Model, Refused> {
        let asked = w.cpu.as_deref().unwrap_or("cortex-a15");
        let name = asked.split(',').next().unwrap_or_default().trim_end_matches("-arm-cpu");
        let mut model = MODELS.into_iter().find(|m| m.name == name).ok_or_else(|| Refused::new(format!("mach-virt: CPU type {name} not supported")))?;
        if w.program == "arm" {
            if name == "max" {
                (model.wide, model.tree, model.bits, model.hosts) = (false, "arm,cortex-a15", 40, false);
            }
            if model.wide {
                return Err(Refused::new(format!("unable to find CPU model '{name}'")));
            }
        }
        Ok(model)
    }
}

impl Wanted {
    /// Somebody gave what the processors run first.
    fn firmware_given(&self) -> bool {
        matches!(self.firmware, Firmware::Given(_)) || self.flashes.first().is_some_and(Option::is_some)
    }
}

impl High {
    /// The regions are those of more redistributors, of the configuration of PCI and of its memory: how long each one is, and whether it is wanted. One that does not fit in the addresses is not there.
    fn placed(end: u64, bits: u32, compact: bool, regions: [(u64, bool); 3]) -> High {
        let mut next = end.next_multiple_of(GIB).max(HIGH);
        let [redistributors, config, memory] = regions.map(|(len, on)| {
            // The longest one is of 2^63, and before it there is not much more than the memory.
            let place = next.checked_next_multiple_of(len).and_then(|at| at.checked_add(len).map(|end| (at, end)));
            let fits = place.filter(|(_, end)| on && *end <= 1 << bits);
            if let Some((_, end)) = fits.or(place.filter(|_| !compact)) {
                next = end;
            }
            if on && fits.is_none() && bits > 32 {
                eprintln!("a region of {} MiB does not fit in the {bits} bits of address of these processors: it is not there", len >> 20);
            }
            fits.and_then(|(at, _)| Span::of(at, len))
        });
        High { redistributors, config: config.unwrap_or(LOW_CONFIG), memory }
    }
}
const LOW_CONFIG: Span = Span { first: map::PCI_CONFIG, last: map::PCI_CONFIG + 0xff_ffff };

fn make<const MAJOR: u32, const MINOR: u32>(w: &Wanted) -> Result<board::Made, Refused> {
    let how = How::read(w, (MAJOR, MINOR))?;
    let mut b = Build::new(vec![Part { start: MEMORY, len: w.memory, file: None, read_only: false }], w.held)?;
    // Eight in each group is all that a GICv2 has, and sixteen what one of version 3 calls at once. That has nothing to do with the places that are told.
    let group = if how.third.is_some() && how.version >= (2, 7) { 16 } else { 8 };
    let places = w.topology.unwrap_or(Topology { sockets: 1, clusters: None, cores: w.cpus, threads: 1 });
    let one = |n: u32| Core { affinity: u64::from(((n / group) << 8) | (n % group)), place: places.place(n), node: None };
    let cores: Vec<Core> = (0..w.cpus).map(one).collect();
    let calls = if how.hypervisor { Calls::Smc } else { Calls::Hvc };

    processors(&mut b, w, &how, &cores, calls);
    flashes(&mut b, w)?;
    let gic = interrupts(&mut b, &how, &cores)?;
    let second = w.serials.is_some_and(|n| n > 1);
    let ports = [(map::SERIAL_2, line::SERIAL_2), (map::SERIAL, line::SERIAL)];
    for (at, line) in &ports[usize::from(!second)..] {
        let path = b.unnamed();
        let slot = b.chip(&path, Made::of::<Pl011>(Pl011Setup::default())?, "pl011", &[Some(*at)], [])?;
        b.join(&slot, 0, &gic, *line as u16);
        b.made.serials.insert(0, slot);
    }
    let path = b.unnamed();
    let slot = b.chip(&path, Made::of::<Pl031>(w.clock.clone().unwrap_or_default())?, "pl031", &[Some(map::CLOCK)], [])?;
    b.join(&slot, 0, &gic, line::CLOCK as u16);
    let root = bridge(&mut b, &how.high, &gic)?;
    button(&mut b, &how, &gic)?;
    let mut places = Places::new(&b.made.machine);
    for n in 0..map::VIRTIO_COUNT {
        let (at, line) = (map::VIRTIO + u64::from(n) * map::VIRTIO_EACH, (line::VIRTIO + n) as u16);
        let path = b.unnamed();
        let slot = b.plain(&path, &virtio_place::KIND, &[Some(at)], [("force-legacy", Value::Yes(true)), ("format_transport_address", Value::Yes(true))])?;
        b.join(&slot, 0, &gic, line);
        places.place(at, &gic, line);
    }
    let platform = Platform::new(&mut b, (map::PLATFORM, map::PLATFORM_SIZE), (&gic, line::PLATFORM as u16, PLATFORM_LINES), ALONE, root);
    b.made.buses = Some(Box::new(places.beside(platform)));

    // With a firmware it is the firmware that starts the kernel.
    let alone = w.kernel.as_ref().filter(|_| !how.firmware);
    let room = start::Room { at: MEMORY, len: w.memory, wide: how.model.wide, level: if how.hypervisor { 2 } else { 1 } };
    let mut loaded = alone.map(|k| room.load(k)).transpose()?;
    let what = told::Virt {
        cores,
        model: how.model.tree.into(),
        wide: how.model.wide,
        counters: how.version >= (2, 7),
        topology: how.version >= (6, 2),
        gic: match &how.third {
            None => told::Gic::V2 { messages: true },
            Some(all) => told::Gic::V3 { redistributors: all.clone(), its: false, fourth: false },
        },
        hypervisor: how.hypervisor,
        secure: false,
        second_timer: how.version >= (9, 0) && how.hypervisor && how.model.hosts,
        edges: how.version <= (2, 8),
        calls: Some(calls),
        untold: false,
        memory: Span::of(MEMORY, w.memory).map(|s| (s, None)).into_iter().collect(),
        distances: Vec::new(),
        config: how.high.config,
        high: how.high.memory,
        smmu: false,
        guarded: Vec::new(),
        iommu: None,
        events: how.events(),
        second_serial: second,
        start: alone.zip(loaded.as_ref()).map(|(k, l)| Start { line: k.line.clone(), initrd: l.disk.and_then(|(at, end)| Span::of(at, end - at)) }),
        seeds: how.seeds.then_some(MARKS),
    };
    files(&mut b, w, &how, &what)?;

    let tree = match alone.and_then(|k| k.tree.as_ref()) {
        Some(file) => told::given(&program::whole(&**file, fdt::LONGEST)?, &what).map_err(Refused::new)?,
        None => told::tree(&what),
    };
    let chance = chance(&tree);
    let at = match &mut loaded {
        Some(l) => room.tree(l, tree)?,
        None if tree.len() as u64 <= w.memory => {
            b.made.begins.push((MEMORY, tree.into()));
            Some(MEMORY)
        }
        None => None,
    };
    if let Some(at) = at {
        b.made.chance.extend(chance.iter().map(|(from, len)| (at + from, *len)));
    }
    if let Some(l) = loaded {
        b.made.begins.extend(l.begins);
        if let Some(first) = b.made.processors.first_mut() {
            first.first = Some(l.first);
        }
    }
    Ok(b.made)
}

/// What is in the place of the bytes of chance until each start puts them.
const MARKS: [Seeds; 2] = [Seeds { place: *b"8 random", random: *b"here go thirty-two bytes by luck" }; 2];
/// Where they are in the tree.
fn chance(tree: &[u8]) -> Vec<(u64, u32)> {
    let find = |mark: &[u8]| tree.windows(mark.len()).position(|w| w == mark).map(|at| (at as u64, mark.len() as u32));
    [find(&MARKS[0].place), find(&MARKS[0].random)].into_iter().flatten().collect()
}

fn processors(b: &mut Build, w: &Wanted, how: &How, cores: &[Core], calls: Calls) {
    let model = w.cpu.clone().unwrap_or_else(|| how.model.name.into());
    let kind = format!("{}-arm-cpu", how.model.name);
    let conduit = if calls == Calls::Smc { 1 } else { 2 };
    for (n, c) in cores.iter().enumerate() {
        let path = b.unnamed();
        let number = |n: u32| Value::Number("int32", n.into());
        let [socket, cluster, core, thread] = c.place;
        let values = [
            ("mp-affinity", Value::Number("uint64", c.affinity)),
            ("start-powered-off", Value::Yes(n > 0)),
            ("psci-conduit", Value::Number("uint32", conduit)),
            ("cntfrq", Value::Number("uint64", how.frequency.into())),
            ("socket-id", number(socket)),
            ("cluster-id", number(cluster)),
            ("core-id", number(core)),
            ("thread-id", number(thread)),
            ("node-id", number(0)),
        ];
        b.thing(&path, &kind, Build::device(values));
        for enters in 0..6 {
            b.thing(format!("{path}/unnamed-gpio-in[{enters}]"), "irq", Vec::new());
        }
        let options = vec![
            ("mp-affinity", c.affinity),
            ("has_el2", how.hypervisor.into()),
            ("has_el3", 0),
            ("psci-conduit", conduit),
            ("start-powered-off", u64::from(n > 0)),
            ("rvbar", 0),
            ("cntfrq", how.frequency.into()),
        ];
        b.made.processors.push(Processor { path, model: model.clone(), options, ..Processor::default() });
    }
}

fn flashes(b: &mut Build, w: &Wanted) -> Result<(), Refused> {
    let mut program = None;
    if let Firmware::Given(file) = &w.firmware {
        if w.flashes.first().is_some_and(Option::is_some) {
            return Err(Refused::new("The contents of the first flash device may be specified with -bios or with -drive if=pflash... but you cannot use both options at once"));
        }
        let memory = Memory::new(vec![Part { start: 0, len: map::FLASH_SIZE, file: None, read_only: false }])?;
        memory.write(0, &program::whole(file.as_ref(), map::FLASH_SIZE)?).map_err(|_| Refused::new("the firmware does not fit in its flash"))?;
        program = Some(Contents { memory, len: map::FLASH_SIZE, writable: false });
    }
    for (n, space) in FLASHES.into_iter().enumerate() {
        let place = FlashPlace { at: map::FLASH + n as u64 * map::FLASH_SIZE, len: map::FLASH_SIZE, space, as_drive: false };
        let given = w.flashes.get(n).and_then(Option::as_ref);
        let (slot, _) = generic::flash(b, n, &place, given.or(program.as_ref().filter(|_| n == 0)))?;
        if given.is_some() {
            b.made.flashes.push(slot);
        }
    }
    Ok(())
}

/// The two controllers, for what is joined to them. The common lines have the same numbers in both.
enum Controller {
    Second(GicSetup),
    Third(v3::GicSetup),
}
impl Controller {
    /// The line in of an interrupt of a processor. A GICv2 has eight at most.
    fn line(&self, irq: u16, cpu: u16) -> u16 {
        match self {
            Controller::Second(s) => s.line(irq, cpu as u8),
            Controller::Third(s) => s.line(irq, cpu),
        }
    }
    /// Its line out of each kind: those that enter in a processor, and that of the hypervisor.
    fn out(&self, cpu: u16) -> ([u16; 4], u16) {
        match self {
            Controller::Second(s) => ([Out::Irq, Out::Fiq, Out::VirtualIrq, Out::VirtualFiq].map(|o| s.out(o) + cpu), s.out(Out::Maintenance) + cpu),
            Controller::Third(s) => ([v3::Out::Irq, v3::Out::Fiq, v3::Out::VirtualIrq, v3::Out::VirtualFiq].map(|o| s.out(o, cpu)), s.out(v3::Out::Maintenance, cpu)),
        }
    }
}

/// The controller with its messages, and the timers of each processor, that nobody else sees.
fn interrupts(b: &mut Build, how: &How, cores: &[Core]) -> Result<Arc<Slot>, Refused> {
    let machine = b.made.machine.clone();
    let (setup, gic) = match &how.third {
        None => second(b, how, cores)?,
        Some(regions) => third(b, how, cores, regions)?,
    };
    for cpu in 0..cores.len() as u16 {
        let (enter, maintenance) = setup.out(cpu);
        for (out, enters) in enter.into_iter().zip([enters::IRQ, enters::FIQ, enters::VIRTUAL_IRQ, enters::VIRTUAL_FIQ]).take(if how.hypervisor { 4 } else { 2 }) {
            b.interrupt(&gic, out, cpu.into(), enters);
        }
        if how.hypervisor {
            b.join(&gic, maintenance, &gic, setup.line(MAINTENANCE, cpu));
        }
        let timer = machine.add(&format!("timers/{cpu}"), Made::of::<Timer>(TimerSetup(how.frequency))?)?;
        for (area, at) in (0..).zip(arm_timer::AREAS) {
            machine.place(&timer, area, Some((registers::SPACE, u64::from(cpu) << registers::PROCESSOR | at)));
        }
        for which in Which::ALL {
            machine.join(&timer, which as u16, &gic, setup.line(which.interrupt(), cpu));
        }
        if let Some(p) = b.made.processors.get_mut(usize::from(cpu)) {
            p.out.push((gic.clone(), setup.line(COUNTERS, cpu)));
        }
    }
    if how.third.is_none() {
        messages(b, &gic)?;
    }
    Ok(gic)
}

/// Version 2: a part of what is in the memory is another one for each processor.
fn second(b: &mut Build, how: &How, cores: &[Core]) -> Result<(Controller, Arc<Slot>), Refused> {
    let machine = b.made.machine.clone();
    let cpus = u8::try_from(cores.len()).map_err(|_| Refused::new("there are too many processors"))?;
    let setup = GicSetup { cpus, irqs: INTERRUPTS, revision: 2, virtualization: how.hypervisor, ..GicSetup::default() };
    let values = [
        ("num-cpu", number(cpus.into())),
        ("num-irq", number(INTERRUPTS.into())),
        ("revision", number(2)),
        ("has-security-extensions", Value::Yes(false)),
        ("has-virtualization-extensions", Value::Yes(how.hypervisor)),
        ("num-priority-bits", number(setup.priority_bits.into())),
    ];
    let at = |what: What| match what {
        What::Distributor => map::DISTRIBUTOR,
        What::Interface => map::GIC_CPU,
        What::Hypervisor => map::GIC_HYP,
        What::Virtual => map::GIC_VIRTUAL,
    };
    let all = [map::DISTRIBUTOR, map::GIC_CPU, map::GIC_HYP, map::GIC_VIRTUAL].map(Some);
    let path = b.unnamed();
    let gic = b.chip(&path, Made::of::<Gic>(setup)?, "arm_gic", &all[..if how.hypervisor { 4 } else { 2 }], values)?;
    // What each processor sees in the place of those.
    for (area, view) in (0..).zip(setup.views()).filter(|(_, v)| v.own) {
        let side = u64::from(view.secure) << registers::SIDE;
        let own = u64::from(view.cpu) << registers::PROCESSOR | side | registers::PIECES | (view.what as u64) << registers::PIECE;
        machine.place(&gic, area, Some((registers::SPACE, own)));
        if let Some(p) = b.made.processors.get_mut(usize::from(view.cpu)) {
            p.sees.push(Seen { at: at(view.what), len: view.len, to: (registers::SPACE, own), secure: setup.security.then_some(view.secure) });
        }
    }
    Ok((Controller::Second(setup), gic))
}

/// Version 3: in the memory all see the same, and each processor has its interface in its registers.
fn third(b: &mut Build, how: &How, cores: &[Core], regions: &[Span]) -> Result<(Controller, Arc<Slot>), Refused> {
    let machine = b.made.machine.clone();
    let cpus = cores.len() as u16;
    let near = cpus.min(NEAR as u16);
    let setup = v3::GicSetup {
        cpus: cores.iter().map(|c| c.affinity).collect(),
        irqs: INTERRUPTS,
        regions: [near, cpus - near].into_iter().filter(|n| *n > 0).collect(),
        virtualization: how.hypervisor,
        priority_bits: if how.version <= (7, 0) { 8 } else { 5 },
        ..v3::GicSetup::default()
    };
    let values = [
        ("num-cpu", number(cpus.into())),
        ("num-irq", number(INTERRUPTS.into())),
        ("revision", number(3)),
        ("has-lpi", Value::Yes(false)),
        ("has-nmi", Value::Yes(false)),
        ("has-security-extensions", Value::Yes(false)),
        ("force-8-bit-prio", Value::Yes(how.version <= (7, 0))),
    ];
    let at: Vec<_> = [map::DISTRIBUTOR].into_iter().chain(regions.iter().map(|r| r.first)).map(Some).collect();
    let path = b.unnamed();
    let gic = b.chip(&path, Made::of::<v3::Gic>(setup.clone())?, "arm-gicv3", &at, values)?;
    for cpu in 0..cpus {
        // The timers have theirs in the middle of these.
        machine.rank(&gic, setup.registers(cpu), -1);
        machine.place(&gic, setup.registers(cpu), Some((registers::SPACE, u64::from(cpu) << registers::PROCESSOR)));
    }
    Ok((Controller::Third(setup), gic))
}

fn number(n: u32) -> Value {
    Value::Number("uint32", n.into())
}

/// Those of the cards, that a GICv2 takes as common interrupts.
fn messages(b: &mut Build, gic: &Arc<Slot>) -> Result<(), Refused> {
    let machine = b.made.machine.clone();
    let first = line::MESSAGES as u16;
    let values = [("base-spi", number(first.into())), ("num-spi", number(FROM_CARDS.into()))];
    let path = b.unnamed();
    let made = Made::of::<Frame>(FrameSetup { base: first, count: FROM_CARDS })?;
    let frame = b.chip(&path, made, "arm-gicv2m", &[Some(map::GIC_MESSAGES)], values)?;
    for n in 0..FROM_CARDS {
        b.join(&frame, n, gic, first + n);
    }
    // A message of a card that is written in another place goes to the memory.
    let ways = machine.add("msi-ways", Made::of::<Ways>(WaysSetup(vec![(map::GIC_MESSAGES, arm_gicv2m::LEN)]))?)?;
    machine.signals_to(&ways, 0);
    machine.join(&ways, 0, &frame, 0);
    Ok(())
}

fn bridge(b: &mut Build, high: &High, gic: &Arc<Slot>) -> Result<crate::Root, Refused> {
    let mut memory = vec![Piece { at: map::PCI_MEMORY, len: map::PCI_MEMORY_SIZE, shows: map::PCI_MEMORY }];
    memory.extend(high.memory.map(|s| Piece { at: s.first, len: s.len(), shows: s.first }));
    let setup = BridgeSetup { config: Some((high.config.first, high.config.len())), memory, ports: Some(Piece { at: map::PCI_PORTS, len: 0x1_0000, shows: 0 }) };
    generic::bridge(b, setup, gic, line::PCI as u16)
}

/// By which the machine is turned off: the device of events, or a pin that a key moves.
fn button(b: &mut Build, how: &How, gic: &Arc<Slot>) -> Result<(), Refused> {
    let path = b.unnamed();
    if how.events() {
        let values = [("ged-event", Value::Number("uint32", acpi_ged::event::BUTTON.into()))];
        let slot = b.chip(&path, Made::of::<Ged>(GedSetup::default())?, "acpi-ged", &[Some(map::EVENTS)], values)?;
        b.join(&slot, acpi_ged::leaves::EVENT, gic, line::EVENTS as u16);
        b.made.button = Some((slot, acpi_ged::enters::BUTTON));
        return Ok(());
    }
    // Its pins are 0 when nobody moves them.
    let made = Made::of::<Pl061>(Pl061Setup { up: 0, down: 0xff, ..Pl061Setup::default() })?;
    let pins = b.chip(&path, made, "pl061", &[Some(map::PINS)], [("pullups", Value::Number("uint8", 0)), ("pulldowns", Value::Number("uint8", 0xff))])?;
    b.join(&pins, pl061::IRQ, gic, line::PINS as u16);
    let path = b.unnamed();
    let key = b.plain(&path, &gpio_key::KIND, &[], [])?;
    b.join(&key, 0, &pins, BUTTON);
    b.made.button = Some((key, 0));
    Ok(())
}

/// What the firmware reads.
fn files(b: &mut Build, w: &Wanted, how: &How, what: &told::Virt) -> Result<(), Refused> {
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..fw_cfg::Setup::default() };
    items.number(key::NB_CPUS, (w.cpus as u16).to_le_bytes());
    if let Some(k) = w.kernel.as_ref().filter(|_| how.firmware) {
        generic::kernel(&mut items, k)?;
    }
    if how.acpi {
        let told = Told { maker: how.maker, model: how.named, flash: how.firmware && how.version <= (4, 1), routes: how.version >= (2, 8), errors: how.errors, clusters: w.topology.is_some_and(|t| t.clusters.is_some()), ..Told::default() };
        for file in arm_acpi::acpi(what, &told).for_firmware() {
            items.files.insert(file.name.into(), Item::bytes(file.bytes));
        }
        if how.errors {
            // Where the firmware says where it has put the file of the errors.
            items.files.insert("etc/hardware_errors_addr".into(), Item::Writable(vec![0; 8]));
        }
    }
    generic::files(b, map::FW_CFG, items)?;
    Ok(())
}

#[cfg(test)]
mod tests;
