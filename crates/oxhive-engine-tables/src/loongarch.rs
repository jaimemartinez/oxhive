// Spec: docs/engine-specs/loongarch-virt.md, loongarch-virt-more.md
// Public: ACPI 6.5; Microsoft SPCR; the bindings of device tree of Linux, Documentation/devicetree/bindings
//! The machine `virt` of LoongArch: what it is, its device tree and its tables of ACPI.

use crate::aml::{self, Aml, In};
use crate::arm_acpi::pptt;
use crate::express::{self, Host, used};
use crate::fdt::Node;
use crate::files::{Files, TABLES};
use crate::machine::{Distances, Root, Span, Tpm};
use crate::processors::{self, One, Plugs};
use crate::tables::{Writer, tpm_table};
use crate::{numa, slots};

const HEADER: u32 = 36;

/// Where each thing is, for ever.
pub mod map {
    /// The memory that is under the devices, at most, and where the rest begins.
    pub const LOW: u64 = 0x1000_0000;
    pub const HIGH: u64 = 0x8000_0000;
    pub const BRIDGE: u64 = 0x1000_0000;
    pub const BRIDGE_SIZE: u64 = 0x400;
    pub const NOBODY: u64 = 0x1001_041c;
    pub const CLOCK: u64 = 0x100d_0100;
    pub const EVENTS: u64 = 0x100e_0000;
    pub const SLOTS: u64 = 0x100e_0004;
    pub const POWER: u64 = 0x100e_001c;
    pub const PROCESSORS: u64 = 0x100e_001f;
    pub const PLATFORM: u64 = 0x1600_0000;
    pub const PLATFORM_SIZE: u64 = 0x0200_0000;
    /// Where port 0 would be. Those before the first one are not there.
    pub const PCI_PORTS: u64 = 0x1800_0000;
    pub const PCI_FIRST_PORT: u64 = 0x4000;
    pub const PCI_PORTS_SIZE: u64 = 0xc000;
    pub const FLASH: [u64; 2] = [0x1c00_0000, 0x1d00_0000];
    pub const FLASH_SIZE: u64 = 0x0100_0000;
    pub const FW_CFG: u64 = 0x1e02_0000;
    pub const SERIAL: u64 = 0x1fe0_01e0;
    pub const SERIAL_EACH: u64 = 0x100;
    pub const PCI_CONFIG: u64 = 0x2000_0000;
    pub const PCI_CONFIG_SIZE: u64 = 0x0800_0000;
    pub const MESSAGES: u64 = 0x2ff0_0000;
    pub const PCI_MEMORY: u64 = 0x4000_0000;
    pub const PCI_MEMORY_SIZE: u64 = 0x4000_0000;
}
/// The inputs of the controller of the bridge.
pub mod line {
    pub const SERIAL: u32 = 2;
    pub const SERIALS: u32 = 4;
    pub const CLOCK: u32 = 6;
    pub const EVENTS: u32 = 7;
    pub const PLATFORM: u32 = 8;
    pub const PCI: u32 = 16;
    /// The first message, and how many there are.
    pub const MESSAGES: u32 = 32;
    pub const MESSAGES_COUNT: u32 = 224;
}
/// ACPI counts the inputs of the bridge from here.
const FIRST: u32 = 64;
/// What the clock of a serial port goes at.
const SERIAL_HZ: u32 = 100_000_000;
const LEVEL: u32 = 4;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Core {
    /// Its number for the hardware.
    pub number: u32,
    /// Its socket, its core in it and its thread in it.
    pub place: [u32; 3],
    pub node: Option<u32>,
    /// It is there from the start.
    pub there: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Virt {
    /// All those that there may be.
    pub cores: Vec<Core>,
    /// How the tree says its model: `loongarch,Loongson-3A5000`.
    pub model: String,
    /// Each piece of memory, with its node.
    pub memory: Vec<(Span, Option<u32>)>,
    /// From each node to each other, row by row; empty if nobody said it.
    pub distances: Vec<u8>,
    /// How big each flash is.
    pub flashes: [u64; 2],
    /// What is random in each start.
    pub seed: Option<[u8; 32]>,
}

/// What only its tables of ACPI say.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Told {
    pub maker: [u8; 6],
    pub model: [u8; 8],
    /// The other roots, in the order in which they are told.
    pub roots: Vec<Root>,
    pub tpm: Option<(Tpm, u32)>,
    /// Where memory can be plugged, and in how many places.
    pub area: Option<Span>,
    pub slots: u8,
    /// How far each memory is, with `hmat=on`.
    pub far: Option<Distances>,
    /// Those of a person, whole.
    pub others: Vec<Vec<u8>>,
}
impl Default for Told {
    fn default() -> Told {
        Told { maker: *b"BOCHS ", model: *b"BXPC    ", roots: Vec::new(), tpm: None, area: None, slots: 0, far: None, others: Vec::new() }
    }
}

impl Virt {
    fn nodes(&self) -> bool {
        self.cores.iter().any(|c| c.node.is_some())
    }
}

/// The device tree of the machine, as its guest finds it.
pub fn tree(m: &Virt) -> Vec<u8> {
    const CPU: u32 = 0x8000;
    const EXTENDED: u32 = CPU + 1;
    const BRIDGE: u32 = CPU + 2;
    const MESSAGES: u32 = CPU + 3;
    const SYSTEM: u32 = CPU + 4;
    const FIRST_CORE: u32 = CPU + 5;
    let mut root = Node::new("");
    root.texts("compatible", &["linux,dummy-loongson3"]).cells("#address-cells", &[2]).cells("#size-cells", &[2]);
    let chosen = root.at("chosen");
    chosen.texts("stdout-path", &[&format!("/serial@{:x}", map::SERIAL)]);
    if let Some(seed) = m.seed {
        chosen.bytes("rng-seed", seed.to_vec());
    }

    let there = || m.cores.iter().filter(|c| c.there).zip(FIRST_CORE..);
    let cpus = root.at("cpus");
    cpus.cells("#address-cells", &[1]).cells("#size-cells", &[0]);
    // From the last one, so that the first one is found first.
    for (c, handle) in there().collect::<Vec<_>>().into_iter().rev() {
        let node = cpus.at(&format!("cpu@{:x}", c.number));
        node.texts("device_type", &["cpu"]).texts("compatible", &[&m.model]).cells("reg", &[c.number]).cells("phandle", &[handle]);
        if let Some(of) = c.node {
            node.cells("numa-node-id", &[of]);
        }
    }
    let threads = m.cores.iter().any(|c| c.place[2] > 0);
    let places = cpus.at("cpu-map");
    for (c, handle) in there().collect::<Vec<_>>().into_iter().rev() {
        let [socket, core, thread] = c.place;
        let mut at = places.at(&format!("socket{socket}")).at(&format!("core{core}"));
        if threads {
            at = at.at(&format!("thread{thread}"));
        }
        at.cells("cpu", &[handle]);
    }
    for (span, of) in &m.memory {
        let node = root.at(&format!("memory@{:x}", span.first));
        node.texts("device_type", &["memory"]).wide("reg", &[span.first, span.len()]);
        if let Some(of) = of {
            node.cells("numa-node-id", &[*of]);
        }
    }
    if !m.distances.is_empty() {
        let count = m.distances.len().isqrt().max(1);
        let rows = m.distances.iter().enumerate().flat_map(|(n, d)| [(n / count) as u32, (n % count) as u32, u32::from(*d)]);
        root.at("distance-map").texts("compatible", &["numa-distance-map-v1"]).cells("distance-matrix", &rows.collect::<Vec<_>>());
    }

    root.at(&format!("fw_cfg@{:x}", map::FW_CFG)).texts("compatible", &["qemu,fw-cfg-mmio"]).wide("reg", &[map::FW_CFG, 0x18]).mark("dma-coherent");
    let places = [map::FLASH[0], m.flashes[0], map::FLASH[1], m.flashes[1]];
    root.at(&format!("flash@{:x}", map::FLASH[0])).texts("compatible", &["cfi-flash"]).wide("reg", &places).cells("bank-width", &[4]);

    let cpu = root.at("cpuic");
    cpu.texts("compatible", &["loongson,cpu-interrupt-controller"]).mark("interrupt-controller").cells("#interrupt-cells", &[1]).cells("phandle", &[CPU]);
    let extended = root.at("eiointc@1400");
    extended.texts("compatible", &["loongson,ls2k2000-eiointc"]).mark("interrupt-controller").cells("#interrupt-cells", &[1]);
    extended.cells("interrupt-parent", &[CPU]).cells("interrupts", &[3]).wide("reg", &[0x1400, 0x800]).cells("phandle", &[EXTENDED]);
    let bridge = root.at(&format!("platic@{:x}", map::BRIDGE));
    bridge.texts("compatible", &["loongson,pch-pic-1.0"]).mark("interrupt-controller").cells("#interrupt-cells", &[2]);
    bridge.wide("reg", &[map::BRIDGE, map::BRIDGE_SIZE]).cells("interrupt-parent", &[EXTENDED]).cells("loongson,pic-base-vec", &[0]).cells("phandle", &[BRIDGE]);
    let messages = root.at(&format!("msi@{:x}", map::MESSAGES));
    messages.texts("compatible", &["loongson,pch-msi-1.0"]).mark("interrupt-controller").mark("msi-controller").wide("reg", &[map::MESSAGES, 8]);
    messages.cells("interrupt-parent", &[EXTENDED]).cells("loongson,msi-base-vec", &[line::MESSAGES]).cells("loongson,msi-num-vecs", &[line::MESSAGES_COUNT]).cells("phandle", &[MESSAGES]);

    pci(&mut root, BRIDGE, MESSAGES);
    for n in (0..line::SERIALS).rev() {
        let at = map::SERIAL + u64::from(n) * map::SERIAL_EACH;
        let node = root.at(&format!("serial@{at:x}"));
        node.texts("compatible", &["ns16550a"]).wide("reg", &[at, map::SERIAL_EACH]).cells("clock-frequency", &[SERIAL_HZ]);
        node.cells("interrupts", &[line::SERIAL + n, LEVEL]).cells("interrupt-parent", &[BRIDGE]);
    }
    let clock = root.at(&format!("rtc@{:x}", map::CLOCK));
    clock.texts("compatible", &["loongson,ls7a-rtc"]).wide("reg", &[map::CLOCK, 0x100]).cells("interrupts", &[line::CLOCK, LEVEL]).cells("interrupt-parent", &[BRIDGE]);

    let power = root.at(&format!("ged@{:x}", map::POWER));
    power.texts("compatible", &["syscon"]).wide("reg", &[map::POWER, 3]).cells("reg-shift", &[0]).cells("reg-io-width", &[1]).cells("phandle", &[SYSTEM]);
    for (name, what, at, value) in [("reboot", "syscon-reboot", 2, 0x42), ("poweroff", "syscon-poweroff", 0, 0x34)] {
        root.at(name).texts("compatible", &[what]).cells("regmap", &[SYSTEM]).cells("offset", &[at]).cells("value", &[value]);
    }
    let bus = root.at(&format!("platform-bus@{:x}", map::PLATFORM));
    bus.texts("compatible", &["qemu,platform", "simple-bus"]).cells("#size-cells", &[1]).cells("#address-cells", &[1]);
    bus.cells("ranges", &[0, 0, map::PLATFORM as u32, map::PLATFORM_SIZE as u32]).cells("interrupt-parent", &[BRIDGE]);
    root.tree()
}

fn pci(root: &mut Node, lines: u32, messages: u32) {
    let node = root.at(&format!("pcie@{:x}", map::PCI_CONFIG));
    node.texts("compatible", &["pci-host-ecam-generic"]).texts("device_type", &["pci"]).cells("#address-cells", &[3]).cells("#size-cells", &[2]);
    let last = (map::PCI_CONFIG_SIZE >> 20) as u32 - 1;
    node.cells("linux,pci-domain", &[0]).cells("bus-range", &[0, last]).mark("dma-coherent").cells("msi-map", &[0, messages, 0, 0x1_0000]);
    node.wide("reg", &[map::PCI_CONFIG, map::PCI_CONFIG_SIZE]);
    // Its kind (ports, memory of 32 bits), its address there, that of the processor, and how much.
    let range = |kind: u32, there: u64, here: u64, len: u64| [vec![kind], [there, here, len].iter().flat_map(|n| [(n >> 32) as u32, *n as u32]).collect()].concat();
    let ports = range(0x0100_0000, map::PCI_FIRST_PORT, map::PCI_PORTS + map::PCI_FIRST_PORT, map::PCI_PORTS_SIZE);
    node.cells("ranges", &[ports, range(0x0200_0000, map::PCI_MEMORY, map::PCI_MEMORY, map::PCI_MEMORY_SIZE)].concat()).cells("#interrupt-cells", &[1]);
    let each = (0..4u32).flat_map(|slot| (0..4u32).flat_map(move |pin| [slot << 11, 0, 0, pin + 1, lines, line::PCI + (slot + pin) % 4, LEVEL]));
    node.cells("interrupt-map", &each.collect::<Vec<_>>()).cells("interrupt-map-mask", &[3 << 11, 0, 0, 7]);
}

/// All the tables of ACPI.
pub fn acpi(m: &Virt, told: &Told) -> Files {
    let mut w = Writer::new(told.maker, told.model);
    let model = told.model;
    let dsdt = w.table(b"DSDT", 1, &model, &dsdt(m, told), |_, _| {});
    fadt(&mut w, dsdt);
    w.plain(b"APIC", 1, &madt(m));
    w.plain(b"PPTT", 2, &pptt(&m.cores.iter().map(|c| [c.place[0], 0, c.place[1], c.place[2]]).collect::<Vec<_>>(), false));
    w.plain(b"SRAT", 1, &srat(m, told));
    w.plain(b"SPCR", 2, &spcr());
    if m.nodes() {
        if !m.distances.is_empty() {
            let count = m.distances.len().isqrt() as u64;
            w.plain(b"SLIT", 1, &[&count.to_le_bytes()[..], &m.distances].concat());
        }
        if let Some(far) = &told.far {
            w.plain(b"HMAT", 2, &numa::hmat(far));
        }
    }
    let last = (map::PCI_CONFIG_SIZE >> 20) as u8 - 1;
    w.plain(b"MCFG", 1, &[&[0; 8][..], &map::PCI_CONFIG.to_le_bytes(), &[0, 0, 0, last], &[0; 4]].concat());
    if let Some((t, _)) = told.tpm {
        tpm_table(&mut w, t);
    }
    for t in &told.others {
        w.list.push(w.files.here());
        w.files.put(t);
    }
    w.end()
}

/// There is no old hardware of ACPI: it is turned off, and started again, by the registers of the events.
fn fadt(w: &mut Writer, dsdt: u32) {
    const RESETS: u32 = 1 << 10;
    const REDUCED: u32 = 1 << 20;
    let mut b = [0; 268 - HEADER as usize];
    let mut put = |at: usize, what: &[u8]| b[at - HEADER as usize..][..what.len()].copy_from_slice(what);
    let byte = |at: u64| [&[0, 8, 0, 1][..], &at.to_le_bytes()].concat();
    put(112, &(RESETS | REDUCED).to_le_bytes());
    put(116, &byte(map::POWER + 2));
    put(128, &[0x42]);
    put(140, &u64::from(dsdt).to_le_bytes());
    put(244, &byte(map::POWER));
    put(256, &byte(map::POWER + 1));
    let model = w.model;
    let at = w.table(b"FACP", 5, &model, &b, |files, at| files.point(at + 140, 8, TABLES));
    w.list.push(at);
}

/// How a processor is told: its place in the list, its number, and whether it is on.
fn core(n: usize, number: u32, on: bool) -> Vec<u8> {
    [&[17, 15, 1][..], &(n as u32).to_le_bytes(), &number.to_le_bytes(), &u32::from(on).to_le_bytes()].concat()
}
fn madt(m: &Virt) -> Vec<u8> {
    const EXTENDED_INPUT: u8 = 3;
    let mut b = [0u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
    m.cores.iter().enumerate().for_each(|(n, c)| b.extend(core(n, c.number, c.there)));
    b.extend([&[20, 13, 1, EXTENDED_INPUT, 0][..], &0xffffu64.to_le_bytes()].concat());
    b.extend([&[21, 19, 1][..], &map::MESSAGES.to_le_bytes(), &FIRST.to_le_bytes(), &(256 - FIRST).to_le_bytes()].concat());
    b.extend([&[22, 17, 1][..], &map::BRIDGE.to_le_bytes(), &0x1000u16.to_le_bytes(), &0u16.to_le_bytes(), &(FIRST as u16).to_le_bytes()].concat());
    b
}

fn srat(m: &Virt, told: &Told) -> Vec<u8> {
    let mut b = [&1u32.to_le_bytes()[..], &[0; 8]].concat();
    m.cores.iter().for_each(|c| b.extend(numa::processor(c.node.unwrap_or(0), c.number)));
    m.memory.iter().for_each(|(s, node)| b.extend(numa::memory(node.unwrap_or(0), s.first, s.len(), numa::ON)));
    if let Some(area) = told.area {
        let last = m.memory.iter().filter_map(|(_, n)| *n).chain(m.cores.iter().filter_map(|c| c.node)).max().unwrap_or(0);
        b.extend(numa::plugs(last, area));
    }
    b
}

/// The first serial port: a 16550 in the memory, by bytes.
fn spcr() -> Vec<u8> {
    let mut b = [&[0; 4][..], &[0, 8, 0, 1], &map::SERIAL.to_le_bytes(), &[0, 0], &(FIRST + line::SERIAL).to_le_bytes()].concat();
    // 115200, without parity, one bit of stop, and no control of flow; ANSI; and it is not of PCI.
    b.extend([7, 0, 1, 0, 3, 0, 0xff, 0xff, 0xff, 0xff]);
    b.extend([0; 12]);
    b
}

fn dsdt(m: &Virt, told: &Told) -> Aml {
    use aml::*;
    let place = |at: u64, len: u64, line: Option<u32>| used(at as u32, len as u32, line.map(|n| n + FIRST));
    let serial = |n: u32| {
        let known = package([text("clock-frequency"), int(SERIAL_HZ.into())]);
        device(
            &format!("COM{n}"),
            [
                name("_HID", text("PNP0501")),
                name("_UID", int(n.into())),
                name("_CCA", int(1)),
                place(map::SERIAL + u64::from(n) * map::SERIAL_EACH, map::SERIAL_EACH, Some(line::SERIAL + n)),
                name("_DSD", package([uuid("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"), package([known])])),
            ],
        )
    };
    let pci = Host {
        config: Span { first: map::PCI_CONFIG, last: map::PCI_CONFIG + map::PCI_CONFIG_SIZE - 1 },
        last_bus: (map::PCI_CONFIG_SIZE >> 20) as u8 - 1,
        low: Span { first: map::PCI_MEMORY, last: map::PCI_MEMORY + map::PCI_MEMORY_SIZE - 1 },
        ports: Some((map::PCI_FIRST_PORT as u32, map::PCI_PORTS as u32)),
        high: None,
        line: line::PCI + FIRST,
    };
    let nodes = m.nodes();
    let one = |(n, c): (usize, &Core)| One { told: core(n, c.number, true), node: c.node.filter(|_| nodes), old: false };
    let plugs = Plugs { of: "\\_SB", place: In::Memory, at: map::PROCESSORS as u32, smi: false, all: m.cores.iter().enumerate().map(one).collect() };
    let mut what = Vec::new();
    if told.slots > 0 {
        what.push((1, path(slots::LOOK)));
    }
    what.push((express::BUTTON, express::pressed()));
    what.push((8, path(processors::LOOK)));
    let flash = |n: usize| device(&format!("FLS{n}"), [name("_HID", text("LNRO0015")), name("_UID", int(n as u64)), place(map::FLASH[n], m.flashes[n], None)]);
    all([
        scope(
            "\\_SB",
            [
                all((0..line::SERIALS).map(serial)),
                express::roots(&pci, &told.roots),
                express::events("\\_SB.GED", map::EVENTS as u32, line::EVENTS + FIRST, what),
                when(told.slots > 0, || slots::plugging_in_memory(told.slots, map::SLOTS as u32)),
                express::button(),
                all([0, 1].map(flash)),
                told.tpm.map_or(Vec::new(), |(_, at)| {
                    device("TPM0", [name("_HID", text("MSFT0101")), name("_STR", text("TPM 2.0 Device")), name("_UID", int(0)), place(at.into(), 0x5000, None)])
                }),
            ],
        ),
        processors::places(&plugs),
        scope("\\", [name("_S5", package([int(5), int(0), int(0), int(0)]))]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Virt {
        let core = |number: u32, there| Core { number, place: [number / 2, number % 2, 0], node: Some(number / 2), there };
        Virt {
            cores: vec![core(0, true), core(1, true), core(2, true), core(3, false)],
            model: "loongarch,Loongson-3A5000".into(),
            memory: vec![(Span { first: 0, last: map::LOW - 1 }, Some(0)), (Span { first: map::HIGH, last: map::HIGH + map::LOW - 1 }, Some(1))],
            distances: vec![10, 20, 20, 10],
            flashes: [map::FLASH_SIZE; 2],
            seed: Some([7; 32]),
        }
    }
    fn number(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// As a guest does it: from the root to each table, with its sums.
    #[test]
    fn a_guest_finds_the_tables() {
        const BASE: u32 = 0x10_0000;
        let told = Told { slots: 2, area: Span::of(0x1_0000_0000, 1 << 30), others: vec![[&b"TEST"[..], &36u32.to_le_bytes(), &[0; 28]].concat()], ..Told::default() };
        let placed = acpi(&machine(), &told).placed(BASE).unwrap();
        let table = |at: u32| {
            let from = (at - BASE) as usize;
            placed.bytes[from..from + number(&placed.bytes, from + 4) as usize].to_vec()
        };
        let sum = |b: &[u8]| b.iter().fold(0u8, |s, n| s.wrapping_add(*n));
        let list = table(number(&placed.bytes, 16));
        assert_eq!((&list[..4], sum(&list), sum(&placed.bytes[..20])), (&b"RSDT"[..], 0, 0));
        let all: Vec<Vec<u8>> = list[36..].chunks(4).map(|c| table(number(c, 0))).collect();
        let names: Vec<&[u8]> = all.iter().map(|t| &t[..4]).collect();
        assert_eq!(names, [&b"FACP"[..], b"APIC", b"PPTT", b"SRAT", b"SPCR", b"SLIT", b"MCFG", b"TEST"]);
        let told_by = &all[..all.len() - 1];
        told_by.iter().for_each(|t| assert_eq!(sum(t), 0));
        let fadt = &all[0];
        assert_eq!((fadt.len(), fadt[8], number(fadt, 112), number(fadt, 120), fadt[128], number(fadt, 248)), (268, 5, 0x10_0400, 0x100e_001e, 0x42, 0x100e_001c));
        let dsdt = table(number(fadt, 140));
        assert_eq!((&dsdt[..4], sum(&dsdt)), (&b"DSDT"[..], 0));
        for word in [&b"PNP0501"[..], b"ACPI0013", b"MHPC", b"CSCN", b"LNRO0015", b"C003", b"clock-frequency"] {
            assert!(dsdt.windows(word.len()).any(|w| w == word), "{}", String::from_utf8_lossy(word));
        }
        // Each structure of MADT, by its kind and its length.
        let (madt, mut at, mut kinds) = (&all[1], 44, Vec::new());
        while at < madt.len() {
            kinds.push((madt[at], madt[at + 1]));
            at += usize::from(madt[at + 1]);
        }
        assert_eq!(kinds, [(17, 15), (17, 15), (17, 15), (17, 15), (20, 13), (21, 19), (22, 17)]);
        // The third is on, and the fourth is not.
        assert_eq!((number(madt, 44 + 2 * 15 + 11), number(madt, 44 + 3 * 15 + 11)), (1, 0));
        assert_eq!(all[4].len(), 80);
        // Four processors, two pieces of memory, and where it can be plugged.
        assert_eq!(all[3].len(), 48 + 4 * 16 + 3 * 40);
    }

    #[test]
    fn what_is_not_there_is_not_told() {
        let mut m = machine();
        m.cores.iter_mut().for_each(|c| c.node = None);
        m.distances.clear();
        let bytes = acpi(&m, &Told::default()).placed(0).unwrap().bytes;
        let has = |word: &[u8]| bytes.windows(word.len()).any(|w| w == word);
        assert!(has(b"PWRB") && !has(b"MHPC") && !has(b"SLIT") && !has(b"_PXM") && !has(b"TPM0"));
    }

    #[test]
    fn the_tree_says_where_each_thing_is() {
        let t = tree(&machine());
        let has = |word: &[u8]| t.windows(word.len()).any(|w| w == word);
        for word in ["cpu@0", "cpu@2", "socket1", "memory@80000000", "distance-map", "fw_cfg@1e020000", "flash@1c000000", "eiointc@1400", "platic@10000000", "msi@2ff00000", "pcie@20000000", "serial@1fe001e0", "serial@1fe004e0", "rtc@100d0100", "ged@100e001c"] {
            assert!(has(format!("{word}\0").as_bytes()), "{word}");
        }
        // One that is not there from the start is not told, and there are no threads.
        assert!(!has(b"cpu@3\0") && !has(b"thread0"));
        // Ports, from the first one.
        let ports = [0x0100_0000u32, 0, 0x4000, 0, 0x1800_4000, 0, 0xc000].map(u32::to_be_bytes).concat();
        assert!(has(&ports));
    }
}
