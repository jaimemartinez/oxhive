// Spec: docs/engine-specs/arm-virt.md
// Public: ACPI 6.3; ARM DEN 0049, IORT; ARM DEN 0093, ACPI for ARM; Microsoft SPCR and DBG2; TCG ACPI 1.3
//! The tables of ACPI of the machine `virt` of ARM, in the order of QEMU 10.0 and equal to its own, except where README.md says it.

use crate::aml::{self, Aml};
use crate::arm::{Calls, Gic, Virt, line, map};
use crate::express::{self, Host, used, virtio};
use crate::files::{Files, TABLES};
use crate::machine::{Distances, Initiator, Nvdimms, Root, Span, Tpm};
use crate::tables::{Writer, tpm_table};
use crate::{iommu, numa, nvdimm, slots};

const HEADER: u32 = 36;
/// The lines of each processor, and those of all, have a number of their own in ACPI.
const OF_EACH: u32 = 16;
const OF_ALL: u32 = 32;

/// What only these tables say of the machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Told {
    pub maker: [u8; 6],
    pub model: [u8; 8],
    /// The groups of processors inside of a socket are told: somebody asked for them.
    pub clusters: bool,
    /// In the order in which they are told.
    pub roots: Vec<Root>,
    pub tpm: Option<(Tpm, u32)>,
    /// Where memory can be plugged.
    pub area: Option<Span>,
    /// How many places there are for memory that is plugged. They are told if there are events.
    pub slots: u8,
    /// The two flash memories are told: there is a firmware, and the version is 4.1 or earlier.
    pub flash: bool,
    /// Who takes the messages is told: from 2.8 on.
    pub routes: bool,
    /// The firmware passes the errors of the memory to the guest (`ras`).
    pub errors: bool,
    pub nvdimms: Nvdimms,
    /// The first bus and the last one of each root that goes by the `virtio-iommu` of the machine.
    pub behind: Vec<(u8, u8)>,
    /// How far each memory is, with `hmat=on`.
    pub far: Option<Distances>,
    pub initiators: Vec<Initiator>,
}
impl Default for Told {
    fn default() -> Told {
        Told {
            maker: *b"BOCHS ",
            model: *b"BXPC    ",
            clusters: false,
            roots: Vec::new(),
            tpm: None,
            area: None,
            slots: 0,
            flash: false,
            routes: true,
            errors: false,
            nvdimms: Nvdimms::default(),
            behind: vec![(0, 0)],
            far: None,
            initiators: Vec::new(),
        }
    }
}

/// All the tables of the machine.
pub fn acpi(m: &Virt, told: &Told) -> Files {
    let mut w = Writer::new(told.maker, told.model);
    let model = told.model;
    let dsdt = w.table(b"DSDT", 2, &model, &dsdt(m, told), |_, _| {});
    let calls = match m.calls {
        None => 0,
        Some(Calls::Smc) => 1,
        Some(Calls::Hvc) => 3,
    };
    fadt(&mut w, 3, calls, dsdt);
    w.plain(b"APIC", 4, &madt(m));
    if m.topology {
        w.plain(b"PPTT", 2, &pptt(&m.cores.iter().map(|c| c.place).collect::<Vec<_>>(), told.clusters));
    }
    w.plain(b"GTDT", 3, &gtdt(m));
    let last = (m.config.len() >> 20).clamp(1, 256) - 1;
    w.plain(b"MCFG", 1, &[&[0; 8][..], &m.config.first.to_le_bytes(), &[0, 0, 0, last as u8], &[0; 4]].concat());
    w.plain(b"SPCR", 2, &spcr());
    w.plain(b"DBG2", 0, &dbg2());
    if told.errors {
        hest(&mut w);
    }
    if m.cores.iter().any(|c| c.node.is_some()) {
        w.plain(b"SRAT", 3, &srat(m, told));
        if !m.distances.is_empty() {
            let count = m.distances.len().isqrt() as u64;
            w.plain(b"SLIT", 1, &[&count.to_le_bytes()[..], &m.distances].concat());
        }
        if let Some(far) = &told.far {
            w.plain(b"HMAT", 2, &numa::hmat(far));
        }
    }
    nvdimm::tables(&mut w, &told.nvdimms, aml::In::Memory, map::NVDIMM as u32);
    if told.routes {
        w.plain(b"IORT", 3, &iort(m, &m.guarded));
    }
    if let Some((t, _)) = told.tpm {
        tpm_table(&mut w, t);
    }
    if let Some(device) = m.iommu {
        w.plain(b"VIOT", 0, &iommu::viot(device, &told.behind));
    }
    let mut files = w.end_long();
    files.round = (true, false);
    files
}

/// There is no hardware of ACPI, of revision 6 and what is said here. `calls` says how PSCI, that turns off the machine, is asked for.
pub(crate) fn fadt(w: &mut Writer, minor: u8, calls: u16, dsdt: u32) {
    const REDUCED: u32 = 1 << 20;
    let mut b = [0; 276 - HEADER as usize];
    let mut put = |at: usize, what: &[u8]| b[at - HEADER as usize..][..what.len()].copy_from_slice(what);
    put(112, &REDUCED.to_le_bytes());
    put(129, &calls.to_le_bytes());
    put(131, &[minor]);
    put(140, &u64::from(dsdt).to_le_bytes());
    put(268, b"QEMU");
    let model = w.model;
    let at = w.table(b"FACP", 6, &model, &b, |files, at| files.point(at + 140, 8, TABLES));
    w.list.push(at);
}

fn madt(m: &Virt) -> Vec<u8> {
    const COUNTERS: u32 = 7;
    const MAINTENANCE: u32 = 9;
    let old = matches!(m.gic, Gic::V2 { .. });
    let version = match m.gic {
        Gic::V2 { .. } => 2,
        Gic::V3 { fourth, .. } => 3 + u8::from(fourth),
    };
    let mut b = vec![0; 8];
    b.extend([&[0x0c, 24, 0, 0, 0, 0, 0, 0][..], &map::DISTRIBUTOR.to_le_bytes(), &[0; 4], &[version, 0, 0, 0]].concat());
    for (n, c) in m.cores.iter().enumerate() {
        let n = (n as u32).to_le_bytes();
        let line = |on: bool, line: u32| if on { line + OF_EACH } else { 0 }.to_le_bytes();
        let places = if old { [map::GIC_CPU, map::GIC_VIRTUAL, map::GIC_HYP] } else { [0; 3] };
        b.extend([&[0x0b, 80, 0, 0][..], &n, &n, &1u32.to_le_bytes(), &[0; 4], &line(m.counters, COUNTERS), &[0; 8]].concat());
        b.extend(places.iter().flat_map(|p| p.to_le_bytes()));
        b.extend([&line(m.hypervisor, MAINTENANCE)[..], &[0; 8], &c.affinity.to_le_bytes(), &[0; 4]].concat());
    }
    match &m.gic {
        Gic::V2 { messages: false } => {}
        Gic::V2 { messages: true } => {
            let first = (line::MESSAGES + OF_ALL) as u16;
            b.extend([&[0x0d, 24, 0, 0, 0, 0, 0, 0][..], &map::GIC_MESSAGES.to_le_bytes(), &1u32.to_le_bytes(), &64u16.to_le_bytes(), &first.to_le_bytes()].concat());
        }
        Gic::V3 { redistributors, its, .. } => {
            for r in redistributors {
                b.extend([&[0x0e, 16, 0, 0][..], &r.first.to_le_bytes(), &(r.len() as u32).to_le_bytes()].concat());
            }
            if *its {
                b.extend([&[0x0f, 20, 0, 0, 0, 0, 0, 0][..], &map::ITS.to_le_bytes(), &[0; 4]].concat());
            }
        }
    }
    b
}

/// Sockets, groups, cores and threads, each one after the one that has it.
pub(crate) fn pptt(places: &[[u32; 4]], clusters: bool) -> Vec<u8> {
    const SOCKET: u32 = 1;
    const KNOWN: u32 = 1 << 1;
    const THREAD: u32 = 1 << 2;
    const LAST: u32 = 1 << 3;
    let mut b: Vec<u8> = Vec::new();
    let mut put = |flags: u32, parent: u32, id: u32| {
        let at = HEADER + b.len() as u32;
        b.extend([0, 20, 0, 0]);
        b.extend([flags, parent, id, 0].iter().flat_map(|n| n.to_le_bytes()));
        at
    };
    let threads = places.iter().any(|p| p[3] != 0);
    let (mut last, mut socket, mut cluster, mut core) = (None, 0, 0, 0);
    for (n, place) in places.iter().enumerate() {
        let n = n as u32;
        let [s, l, k, _] = *place;
        let new = |many: usize| last.is_none_or(|p: [u32; 4]| p[..many] != place[..many]);
        if new(1) {
            socket = put(SOCKET, 0, s);
        }
        if new(2) {
            cluster = if clusters { put(0, socket, l) } else { socket };
        }
        if !threads {
            put(KNOWN | LAST, cluster, n);
        } else {
            if new(3) {
                core = put(0, cluster, k);
            }
            put(KNOWN | THREAD | LAST, core, n);
        }
        last = Some(*place);
    }
    b
}

fn gtdt(m: &Virt) -> Vec<u8> {
    const ALWAYS: u32 = 1 << 2;
    let kind = u32::from(m.edges);
    // Of the secure world, of the other, the virtual one and that of EL2.
    let lines = [(13, kind), (14, kind | ALWAYS), (11, kind), (10, kind)];
    let mut b = [&u64::MAX.to_le_bytes()[..], &[0; 4]].concat();
    b.extend(lines.iter().flat_map(|(n, flags)| [n + OF_EACH, *flags]).flat_map(u32::to_le_bytes));
    b.extend([&u64::MAX.to_le_bytes()[..], &[0; 8]].concat());
    b.extend([if m.second_timer { 12 + OF_EACH } else { 0 }, 0].iter().flat_map(|n: &u32| n.to_le_bytes()));
    b
}

/// The registers of the first serial port, for both tables that tell it: memory, 32 bits, by words of 32.
fn serial_place() -> Vec<u8> {
    [&[0, 32, 0, 3][..], &map::SERIAL.to_le_bytes()].concat()
}
fn spcr() -> Vec<u8> {
    const PL011: u8 = 3;
    const BY_GIC: u8 = 1 << 3;
    let mut b = [&[PL011, 0, 0, 0][..], &serial_place(), &[BY_GIC, 0], &(line::SERIAL + OF_ALL).to_le_bytes()].concat();
    // 9600, without parity, one bit of stop, RTS and CTS; and it is not of PCI.
    b.extend([3, 0, 1, 2, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    b.extend([0; 12]);
    b
}
fn dbg2() -> Vec<u8> {
    const NAME: &[u8] = b"COM0\0";
    let [place, size, name] = [22u16, 34, 38];
    let mut b = [&44u32.to_le_bytes()[..], &1u32.to_le_bytes(), &[0], &(name + NAME.len() as u16).to_le_bytes(), &[1, NAME.len() as u8, 0]].concat();
    b.extend([&name.to_le_bytes()[..], &[0; 4], &0x8000u16.to_le_bytes(), &3u16.to_le_bytes(), &[0; 2], &place.to_le_bytes(), &size.to_le_bytes()].concat());
    b.extend([&serial_place()[..], &0x1000u32.to_le_bytes(), NAME].concat());
    b
}

fn srat(m: &Virt, told: &Told) -> Vec<u8> {
    let mut b = [&1u32.to_le_bytes()[..], &[0; 8]].concat();
    for (n, c) in m.cores.iter().enumerate() {
        b.extend([&[3, 18][..], &c.node.unwrap_or(0).to_le_bytes(), &(n as u32).to_le_bytes(), &numa::ON.to_le_bytes(), &[0; 4]].concat());
    }
    m.memory.iter().for_each(|(s, node)| b.extend(numa::memory(node.unwrap_or(0), s.first, s.len(), numa::ON)));
    told.nvdimms.modules.iter().for_each(|n| b.extend(numa::memory(n.node, n.place.first, n.place.len(), numa::ON | numa::KEPT)));
    b.extend(numa::initiators(&told.initiators));
    if let Some(area) = told.area {
        let last = m.memory.iter().filter_map(|(_, n)| *n).chain(m.cores.iter().filter_map(|c| c.node)).max().unwrap_or(0);
        b.extend(numa::plugs(last, area));
    }
    b
}

/// From where the guest reads what was wrong in its memory: a block that is written here, whose address the firmware gives back.
fn hest(w: &mut Writer) {
    const FILE: &str = "etc/hardware_errors";
    const BLOCK: u32 = 0x400;
    const BY_CALL: u8 = 8;
    // First the address of the block, then whether the guest has read it, and the block.
    let file = [&16u64.to_le_bytes()[..], &1u64.to_le_bytes(), &[0; BLOCK as usize]].concat();
    w.files.extra(FILE, file, 8);
    // A word of 64 bits of the memory.
    let place = |at: u64| [&[0, 64, 0, 4][..], &at.to_le_bytes()].concat();
    let mut b = [&1u32.to_le_bytes()[..], &[10, 0, 0, 0, 0xff, 0xff, 0, 1], &1u32.to_le_bytes(), &1u32.to_le_bytes(), &BLOCK.to_le_bytes()].concat();
    b.extend([&place(0)[..], &[BY_CALL, 28], &[0; 26], &BLOCK.to_le_bytes()].concat());
    // Of the mark, only its first bit is changed.
    b.extend([&place(8)[..], &(u64::MAX - 1).to_le_bytes(), &1u64.to_le_bytes()].concat());
    let model = w.model;
    let at = w.table(b"HEST", 1, &model, &b, |files, at| {
        files.point_in(FILE, 0, 8, FILE);
        files.back("etc/hardware_errors_addr", FILE, 0);
        files.point(at + 64, 8, FILE);
        files.point(at + 108, 8, FILE);
    });
    w.list.push(at);
}

/// Who is asked for each identifier of PCI: the SMMU, or who takes the messages.
fn iort(m: &Virt, guarded: &[(u32, u32)]) -> Vec<u8> {
    const ITS: u32 = 48;
    const SMMU: u32 = ITS + 24;
    const ALL: u32 = 0xffff;
    let mapping = |(first, last): (u32, u32), to: u32| [first, last - first, first, to, 0].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
    let maps = if m.smmu {
        let mut by: Vec<(u32, u32)> = guarded.iter().copied().filter(|(a, b)| a <= b && *b <= ALL).collect();
        by.sort_unstable();
        // What is left between them goes without it.
        let mut rest = Vec::new();
        let mut at = 0;
        for (first, last) in &by {
            if *first > at {
                rest.push((at, first - 1));
            }
            at = at.max(last + 1);
        }
        if at <= ALL {
            rest.push((at, ALL));
        }
        by.into_iter().map(|r| (r, SMMU)).chain(rest.into_iter().map(|r| (r, ITS))).collect()
    } else {
        vec![((0, ALL), ITS)]
    };
    let mut b = [&(2 + u32::from(m.smmu)).to_le_bytes()[..], &ITS.to_le_bytes(), &[0; 4]].concat();
    b.extend([&[0, 24, 0, 1][..], &[0; 12], &1u32.to_le_bytes(), &[0; 4]].concat());
    if m.smmu {
        b.extend([&[4, 88, 0, 4][..], &1u32.to_le_bytes(), &1u32.to_le_bytes(), &68u32.to_le_bytes(), &map::SMMU.to_le_bytes(), &1u32.to_le_bytes(), &[0; 16]].concat());
        // Events, requests of pages, errors and orders done: by edge.
        b.extend([0, 1, 3, 2].iter().flat_map(|n| (line::SMMU + n + OF_ALL).to_le_bytes()));
        b.extend([0; 8]);
        b.extend(mapping((0, ALL), ITS));
    }
    let len = 36 + 20 * maps.len() as u16;
    b.extend([&[2][..], &len.to_le_bytes(), &[3], &(1 + u32::from(m.smmu)).to_le_bytes(), &(maps.len() as u32).to_le_bytes(), &36u32.to_le_bytes()].concat());
    // Coherent, 64 bits of address, and no ATS.
    b.extend([1, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0]);
    maps.into_iter().for_each(|(r, to)| b.extend(mapping(r, to)));
    b
}

fn dsdt(m: &Virt, told: &Told) -> Aml {
    use aml::*;
    let place = |at: u64, len: u32, line: Option<u32>| used(at as u32, len, line.map(|n| n + OF_ALL));
    let last = (m.config.len() >> 20).clamp(1, 256) - 1;
    let pci = Host {
        config: m.config,
        last_bus: last as u8,
        low: Span { first: map::PCI_MEMORY, last: map::PCI_MEMORY + map::PCI_MEMORY_SIZE - 1 },
        ports: Some((0, map::PCI_PORTS as u32)),
        high: m.high,
        line: line::PCI + OF_ALL,
    };
    let id = |what: &str, n: u32| all([name("_HID", text(what)), name("_UID", int(n.into()))]);
    let serial = |n: u32, at: u64, line: u32| device(&format!("COM{n}"), [id("ARMH0011", n), place(at, 0x1000, Some(line))]);
    let coherent = || name("_CCA", int(1));
    let pin = || device("GPO0", [id("ARMH0061", 0), place(map::PINS, 0x1000, Some(line::PINS)), name("_AEI", resources([pin_event("GPO0", 3)])), method("_E03", 0, false, [express::pressed()])]);
    let flash = |n: u32| device(&format!("FLS{n}"), [id("LNRO0015", n), place(u64::from(n) * map::FLASH_SIZE, map::FLASH_SIZE as u32, None)]);
    let events = || {
        let mut what = Vec::new();
        if told.slots > 0 {
            what.push((1, path(slots::LOOK)));
        }
        what.push((express::BUTTON, express::pressed()));
        if told.nvdimms.slots > 0 {
            what.push((4, notify(path("\\_SB.NVDR"), int(0x80))));
        }
        let register = express::events("\\_SB.GED", map::EVENTS as u32, line::EVENTS + OF_ALL, what);
        all([register, when(told.slots > 0, || slots::plugging_in_memory(told.slots, map::SLOTS as u32))])
    };
    scope(
        "\\_SB",
        [
            all((0..m.cores.len() as u32).map(|n| device(&format!("C{n:03X}"), [id("ACPI0007", n)]))),
            serial(0, map::SERIAL, line::SERIAL),
            when(m.second_serial && !m.secure, || serial(1, map::SERIAL_2, line::SERIAL_2)),
            when(told.flash, || all([0, 1].map(flash))),
            device("FWCF", [name("_HID", text("QEMU0002")), name("_STA", int(0xb)), coherent(), place(map::FW_CFG, 0x18, None)]),
            all((0..map::VIRTIO_COUNT).map(|n| virtio(n, (map::VIRTIO + u64::from(n) * map::VIRTIO_EACH) as u32, map::VIRTIO_EACH as u32, line::VIRTIO + OF_ALL + n))),
            express::roots(&pci, &told.roots),
            if m.events { events() } else { pin() },
            express::button(),
            told.tpm.map_or(Vec::new(), |(_, at)| {
                device("TPM0", [name("_HID", text("MSFT0101")), name("_STR", text("TPM 2.0 Device")), name("_UID", int(0)), place(at.into(), 0x5000, None)])
            }),
        ],
    )
}
