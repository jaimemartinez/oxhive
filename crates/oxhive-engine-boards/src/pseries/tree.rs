// Spec: docs/engine-specs/pseries-machine.md, docs/engine-specs/pseries-calls.md, docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference; IEEE 1275-1994 and its "PCI Bus Binding" 2.1; Devicetree Specification 0.4
//! What a partition tells its firmware of itself: the tree, that is made again after each reset with what there is then.
use super::caps::{Cap, Caps};
use super::cpus::{Level, Model};
use super::rtas::Rtas;
use crate::board::Nodes;
use super::{PIECE, Version, irq};
use oxhive_engine_base::Door;
use oxhive_engine_chips::spapr_drc::Sort;
use oxhive_engine_pci::Bus;
use oxhive_engine_pci::spapr_phb::{self, Setup as BridgeSetup};
use oxhive_engine_tables::fdt::Node;

/// By which the nodes speak of the interrupt controller.
const CONTROLLER: u32 = 0x1111;
/// An interrupt of a level, and one of an edge.
const LEVEL: u32 = 1;
const EDGE: u32 = 0;
/// Room for the tree.
pub const ROOM: u64 = 2 << 20;
/// Where the bytes of chance go, until they are there.
const SEED: [u8; 32] = *b"these are 32 bytes of the chance";

/// A device of the virtual bus: its number, its interrupt, and what it is.
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub reg: u32,
    pub interrupt: u32,
    pub is: Is,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Is {
    Terminal,
    /// With so many bytes.
    Nvram(u32),
}

/// The number by which the guest speaks of the table of translation of a bridge, that of its first window.
pub const fn table(index: u32) -> u32 {
    0x8000_0000 | index << 8
}

/// What does not change while the machine lasts.
pub struct Plan {
    pub version: Version,
    pub model: &'static Model,
    pub caps: Caps,
    /// The numbers of all the processors that there may be, how many are of a core, and how many a socket has.
    pub servers: Vec<u32>,
    pub threads: u32,
    pub per_socket: u32,
    /// How many numbers of processors there may be.
    pub numbers: u32,
    pub memory: u64,
    pub nodes: Nodes,
    /// Of [`places`].
    pub places: Vec<[u32; 4]>,
    /// As text.
    pub uuid: String,
    pub given: bool,
    pub host_model: Option<String>,
    pub host_serial: Option<String>,
    /// It has the two interrupt controllers, for the guest to choose.
    pub both: bool,
    pub units: Vec<Unit>,
}

/// The four numbers of each node. Each one gives to those after it as many as they are near.
pub fn places(nodes: &Nodes) -> Vec<[u32; 4]> {
    let many = nodes.memory.len();
    let mut all: Vec<[u32; 4]> = (0..many as u32).map(|n| [n; 4]).collect();
    for from in 0..many {
        let Some(its) = all.get(from).copied() else { break };
        for (to, place) in all.iter_mut().enumerate().skip(from + 1) {
            let same = match nodes.distance(from, to) {
                ..=10 => 4,
                11..=30 => 3,
                31..=60 => 2,
                61..=120 => 1,
                _ => 0,
            };
            place[..same].copy_from_slice(&its[..same]);
        }
    }
    all
}

/// The memory that a processor without translation reaches.
pub fn real_mode(version: Version, memory: u64) -> u64 {
    let most = if version <= Version(4, 2) { 16 << 30 } else { 1 << 40 };
    (1 << memory.max(1).ilog2()).min(most)
}

/// Those of the version of the architecture that the guest sees: how many bytes, 0, and them.
fn features(level: Level, caps: &Caps) -> Option<Vec<u8>> {
    let len = match level {
        Level::Older => return None,
        Level::V2_06 | Level::V2_06Plus => 6,
        Level::V2_07 => 24,
        Level::V3_0 => 66,
        Level::V3_1 => 74,
    };
    let mut b = vec![0; len];
    // All of them have large pages without cache.
    b[..3].copy_from_slice(&[0xf6, 0x3f, 0xc7]);
    b[5] = 0xc0;
    if level >= Level::V2_07 {
        (b[3], b[5]) = (0xc0, 0xf0);
        [6, 16, 18, 20].into_iter().for_each(|n| b[n] = 0x80);
        if caps.has(Cap::Htm) {
            b[22] = 0x80;
        }
    }
    if level >= Level::V3_0 {
        [24, 26, 28, 32, 40, 42, 44, 46, 48, 50, 52, 54, 56, 58, 60, 62].into_iter().for_each(|n| b[n] = 0x80);
        b[34] = 0xc0;
        if caps.has(Cap::Dawr1) {
            b[64] = 0x80;
        }
    }
    if level >= Level::V3_1 {
        (b[68], b[72]) = (0xce, 0x80);
    }
    b.splice(0..0, [len as u8, 0]);
    Some(b)
}

/// The generic name of what a function of PCI does, by its class. An unknown one is named by who made it.
fn name(class: u32, vendor: u32, device: u32) -> String {
    let [_, base, sub, way] = class.to_be_bytes();
    let known = match (base, sub, way) {
        (0, 1, _) => "display",
        (1, 0, _) => "scsi",
        (1, 1, _) => "ide",
        (1, 2, _) => "fdc",
        (1, 3, _) => "ipi",
        (1, 4, _) => "raid",
        (1, 5, _) => "ata",
        (1, 6, _) => "sata",
        (1, 7, _) => "sas",
        (1, ..) => "mass-storage",
        (2, 0, _) => "ethernet",
        (2, 1, _) => "token-ring",
        (2, 2, _) => "fddi",
        (2, 3, _) => "atm",
        (2, 4, _) => "isdn",
        (2, 5, _) => "worldfip",
        (2, 6, _) => "picmg",
        (2, ..) => "network",
        (3, 0, _) => "vga",
        (3, 1, _) => "xga",
        (3, 2, _) => "3d-controller",
        (3, ..) => "display",
        (4, 0, _) => "video",
        (4, 1, _) => "sound",
        (4, 2, _) => "telephony",
        (4, ..) => "multimedia-device",
        (5, 0, _) => "memory",
        (5, 1, _) => "flash",
        (5, ..) => "memory-controller",
        (6, 0, _) => "host",
        (6, 1, _) => "isa",
        (6, 2, _) => "eisa",
        (6, 3, _) => "mca",
        (6, 4, _) => "pci",
        (6, 5, _) => "pcmcia",
        (6, 6, _) => "nubus",
        (6, 7, _) => "cardbus",
        (6, 8, _) => "raceway",
        (6, 9, _) => "semi-transparent-pci",
        (6, 10, _) => "infiniband",
        (6, ..) => "unknown-bridge",
        (7, 0, _) => "serial",
        (7, 1, _) => "parallel",
        (7, 2, _) => "multiport-serial",
        (7, 3, _) => "modem",
        (7, 4, _) => "gpib",
        (7, 5, _) => "smart-card",
        (7, ..) => "communication-controller",
        (8, 0, _) => "interrupt-controller",
        (8, 1, _) => "dma-controller",
        (8, 2, _) => "timer",
        (8, 3, _) => "rtc",
        (8, 4, _) => "hot-plug-controller",
        (8, 5, _) => "sd-host-controller",
        (8, ..) => "system-peripheral",
        (9, 0, _) => "keyboard",
        (9, 1, _) => "pen",
        (9, 2, _) => "mouse",
        (9, 3, _) => "scanner",
        (9, 4, _) => "gameport",
        (9, ..) => "input-controller",
        (10, ..) => "docking-station",
        (11, ..) => "cpu",
        (12, 0, _) => "firewire",
        (12, 1, _) => "access-bus",
        (12, 2, _) => "ssa",
        (12, 3, 0x00) => "usb-uhci",
        (12, 3, 0x10) => "usb-ohci",
        (12, 3, 0x20) => "usb-ehci",
        (12, 3, 0x30) => "usb-xhci",
        (12, 3, _) => "usb",
        (12, 4, _) => "fibre-channel",
        (12, 5, _) => "smb",
        (12, 6, _) => "infiniband",
        (12, 7, _) => "ipmi",
        (12, 8, _) => "sercos",
        (12, 9, _) => "canbus",
        (12, ..) => "serial-bus",
        (13, 0, _) => "irda",
        (13, 1, _) => "consumer-ir",
        (13, 0x10, _) => "rf-controller",
        (13, 0x11, _) => "bluetooth",
        (13, 0x12, _) => "broadband",
        (13, 0x20, _) => "enet-802.11a",
        (13, 0x21, _) => "enet-802.11b",
        (13, ..) => "wireless-controller",
        (14, ..) => "intelligent-controller",
        (15, 1, _) => "satellite-tv",
        (15, 2, _) => "satellite-audio",
        (15, 3, _) => "satellite-voice",
        (15, 4, _) => "satellite-data",
        (15, ..) => "satellite-device",
        (16, 0, _) => "network-encryption",
        (16, 1, _) => "entertainment-encryption",
        (16, ..) => "encryption",
        (17, 0, _) => "dpio",
        (17, 1, _) => "counter",
        (17, 0x10, _) => "measurement",
        (17, 0x20, _) => "management-card",
        (17, ..) => "data-processing-controller",
        _ => return format!("pci{vendor:x},{device:x}"),
    };
    known.into()
}

/// The configuration of one function, as a firmware reaches it.
struct Function<'a> {
    door: &'a mut Door,
    bus: Bus,
    at: u64,
}
impl Function<'_> {
    fn get(&mut self, register: u64, len: usize) -> u32 {
        let mut b = [0; 4];
        self.door.read(self.bus.config(), self.at + register, &mut b[..len]);
        u32::from_le_bytes(b)
    }
    fn put(&mut self, register: u64, value: u32) {
        self.door.write(self.bus.config(), self.at + register, &value.to_le_bytes());
    }
    /// Where a capability is.
    fn capability(&mut self, id: u32) -> Option<u64> {
        if self.get(6, 2) & 0x10 == 0 {
            return None;
        }
        let mut at = u64::from(self.get(0x34, 1) & 0xfc);
        for _ in 0..48 {
            if at < 0x40 {
                return None;
            }
            let one = self.get(at, 2);
            if one & 0xff == id {
                return Some(at);
            }
            at = u64::from(one >> 8 & 0xfc);
        }
        None
    }
    /// How a BAR is and how many bytes it has, as anybody finds out: by writing ones in it. It is left as it was.
    fn size(&mut self, register: u64, rom: bool) -> Option<(u32, u64)> {
        let was = self.get(register, 4);
        let ones = |f: &mut Self, at: u64, was: u32, all: u32| {
            f.put(at, all);
            let said = f.get(at, 4);
            f.put(at, was);
            said
        };
        if rom {
            // Its lowest bit turns it on.
            let mask = ones(self, register, was, !1) & 0xffff_f800;
            return (mask != 0).then(|| (MEMORY_32, u64::from(mask.wrapping_neg())));
        }
        let low = ones(self, register, was, u32::MAX);
        if low & 1 != 0 {
            let mask = low & !3;
            // Its high half may not be there.
            return (mask != 0).then(|| (PORTS, u64::from((mask | 0xffff_0000).wrapping_neg())));
        }
        if low & 6 != 4 {
            let mask = low & !15;
            return (mask != 0).then(|| (MEMORY_32, u64::from(mask.wrapping_neg())));
        }
        let was = self.get(register + 4, 4);
        let mask = u64::from(ones(self, register + 4, was, u32::MAX)) << 32 | u64::from(low & !15);
        (mask != 0).then(|| (MEMORY_64, mask.wrapping_neg()))
    }
}
/// The spaces of an address of PCI in a tree.
const PORTS: u32 = 0x100_0000;
const MEMORY_32: u32 = 0x200_0000;
const MEMORY_64: u32 = 0x300_0000;

/// The node of a function of PCI, if there is one in that place. `kind` is the name of its device.
pub fn card(door: &mut Door, bus: Bus, index: u32, devfn: u8, kind: &str) -> Option<Node> {
    let mut f = Function { door, bus, at: u64::from(devfn) << 12 };
    let (vendor, device) = (f.get(0, 2), f.get(2, 2));
    if matches!(vendor, 0 | 0xffff) {
        return None;
    }
    let class = f.get(8, 4);
    let (slot, function) = (devfn >> 3, devfn & 7);
    let named = name(class >> 8, vendor, device);
    let mut n = Node::new(if function == 0 { format!("{named}@{slot:x}") } else { format!("{named}@{slot:x},{function:x}") });
    n.cells("vendor-id", &[vendor]).cells("device-id", &[device]).cells("revision-id", &[class & 0xff]).cells("class-code", &[class >> 8]);
    let pin = f.get(0x3d, 1);
    if pin != 0 {
        n.cells("interrupts", &[pin]);
    }
    let is_bridge = f.get(0xe, 1) & 0x7f == 1;
    if !is_bridge {
        for (name, at) in [("subsystem-id", 0x2e), ("subsystem-vendor-id", 0x2c)] {
            let value = f.get(at, 2);
            if value != 0 {
                n.cells(name, &[value]);
            }
        }
    }
    n.cells("cache-line-size", &[f.get(0xc, 1)]);
    let state = f.get(6, 2);
    n.cells("devsel-speed", &[state >> 9 & 3]);
    for (name, bit) in [("fast-back-to-back", 0x80), ("66mhz-capable", 0x20), ("udf-supported", 0x40)] {
        if state & bit != 0 {
            n.mark(name);
        }
    }
    n.texts("ibm,loc-code", &[&format!("qemu_{kind}:{index:04x}:00:{slot:02x}.{function:x}")]);
    n.cells("ibm,my-drc-index", &[Sort::Place.number(index << 16 | u32::from(devfn))]);
    if let Some(at) = f.capability(5) {
        n.cells("ibm,req#msi", &[1 << (f.get(at + 2, 2) >> 1 & 7)]);
    }
    if let Some(at) = f.capability(0x11) {
        n.cells("ibm,req#msi-x", &[(f.get(at + 2, 2) & 0x7ff) + 1]);
    }
    // First its configuration, and then what is in each BAR.
    let place = u32::from(devfn) << 8;
    let mut reg = vec![place, 0, 0, 0, 0];
    let (bars, rom) = if is_bridge { (2, 0x38) } else { (6, 0x30) };
    let mut at = 0x10;
    while at < 0x10 + 4 * bars {
        let found = f.size(at, false);
        if let Some((space, size)) = found {
            reg.extend([space | place | at as u32, 0, 0, (size >> 32) as u32, size as u32]);
        }
        at += if found.is_some_and(|(space, _)| space == MEMORY_64) { 8 } else { 4 };
    }
    if let Some((space, size)) = f.size(rom, true) {
        reg.extend([space | place | rom as u32, 0, 0, 0, size as u32]);
    }
    n.cells("reg", &reg);
    if is_bridge {
        n.cells("#address-cells", &[3]).cells("#size-cells", &[2]);
        return Some(n);
    }
    if f.capability(0x10).is_some() {
        n.cells("ibm,pci-config-space-type", &[1]);
    }
    n.cells("min-grant", &[f.get(0x3e, 1)]).cells("max-latency", &[f.get(0x3f, 1)]);
    Some(n)
}

/// The connectors that a node has: their numbers, and how each one is called.
fn connectors(n: &mut Node, sort: Sort, all: &[u32]) {
    let count = all.len() as u32;
    let list = |each: &dyn Fn(u32) -> String| {
        let mut b = count.to_be_bytes().to_vec();
        for one in all {
            b.extend(each(*one).into_bytes());
            b.push(0);
        }
        b
    };
    let kind = match sort {
        Sort::Core => "CPU",
        Sort::Bridge => "PHB",
        Sort::Place => "28",
        Sort::Memory => "MEM",
        Sort::KeptMemory => "PMEM",
    };
    let name = |n: u32| match sort {
        Sort::Place => format!("C{n}"),
        Sort::Memory => format!("LMB {n}"),
        _ => format!("{kind} {n}"),
    };
    n.cells("ibm,drc-indexes", &[&[count][..], &all.iter().map(|n| sort.number(*n)).collect::<Vec<_>>()].concat());
    n.cells("ibm,drc-power-domains", &[&[count][..], &vec![u32::MAX; all.len()]].concat());
    n.bytes("ibm,drc-names", list(&name));
    n.bytes("ibm,drc-types", list(&|_| kind.into()));
}

fn wide(n: u64) -> [u32; 2] {
    [(n >> 32) as u32, n as u32]
}

impl Plan {
    fn cores(&self) -> Vec<u32> {
        self.servers.iter().step_by(self.threads as usize).copied().collect()
    }
    /// The power of two of the table of pages.
    fn table(&self) -> u32 {
        (self.memory.next_power_of_two().ilog2()).saturating_sub(7).clamp(18, 46)
    }

    /// The node of the core that has the processor with this number. `n` is its place among all.
    pub fn core(&self, n: usize, first: u32) -> Node {
        let (m, caps) = (self.model, &self.caps);
        let mut c = Node::new(format!("PowerPC,{}@{first:x}", m.family));
        c.cells("ibm,my-drc-index", &[Sort::Core.number(first)]).cells("reg", &[first]).texts("device_type", &["cpu"]).cells("cpu-version", &[m.pvr]);
        for name in ["d-cache-block-size", "d-cache-line-size", "i-cache-block-size", "i-cache-line-size"] {
            c.cells(name, &[128]);
        }
        let old = m.level == Level::Older;
        c.cells("d-cache-size", &[0x8000]).cells("i-cache-size", &[if old { 0x1_0000 } else { 0x8000 }]);
        c.cells("timebase-frequency", &[512_000_000]).cells("clock-frequency", &[1_000_000_000]);
        let segments = if old { 64 } else { 32 };
        c.cells("slb-size", &[segments]).cells("ibm,slb-size", &[segments]).texts("status", &["okay"]).mark("64-bit");
        if !old {
            c.cells("ibm,purr", &[1]).cells("ibm,spurr", &[1]).cells("ibm,processor-segment-sizes", &[28, 40, u32::MAX, u32::MAX]);
        }
        if caps.has(Cap::Vsx) {
            c.cells("ibm,vmx", &[2]);
        } else if m.vectors {
            c.cells("ibm,vmx", &[1]);
        }
        if caps.has(Cap::Dfp) {
            c.cells("ibm,dfp", &[1]);
        }
        // Of each size of segment, how it is asked for, and the pages that it may have.
        let largest = caps.get(Cap::HptMaxPageSize);
        let sizes: &[u32] = if old || largest < 16 { &[12, 0, 1, 12, 0] } else { &[12, 0, 1, 12, 0, 16, 0x110, 1, 16, 1] };
        c.cells("ibm,segment-page-sizes", sizes);
        if let Some(b) = features(m.level, caps) {
            c.bytes("ibm,pa-features", b);
        }
        if !old {
            c.bytes("ibm,pi-features", vec![1, 0, 0]);
        }
        if self.nodes.memory.len() > 1 {
            let mut place = self.associativity(self.nodes.of(n as u32 * self.threads)).to_vec();
            place[0] += 1;
            place.push(first);
            c.cells("ibm,associativity", &place);
        }
        c.cells("ibm,chip-id", &[(n * self.threads as usize / self.socket()) as u32]).cells("ibm,pft-size", &[0, self.table()]);
        let its: Vec<u32> = (first..).take(self.threads as usize).collect();
        c.cells("ibm,ppc-interrupt-server#s", &its).cells("ibm,ppc-interrupt-gserver#s", &its.iter().flat_map(|n| [*n, 0]).collect::<Vec<_>>());
        if m.level >= Level::V3_0 {
            // Of pages of 4 KiB, 64 KiB, 2 MiB and 1 GiB.
            c.cells("ibm,processor-radix-AP-encodings", &[0x0000_000c, 0xa000_0010, 0x2000_0015, 0x4000_001e]);
            if caps.has(Cap::LargeDecr) {
                c.cells("ibm,dec-bits", &[56]);
            }
        }
        c
    }
    /// Whether each node says how near it is to the others. Before 5.2 all are the same.
    fn has_distances(&self) -> bool {
        self.version > Version(5, 1) && self.nodes.memory.len() > 1
    }
    /// Where the memory of each node ends, one after another.
    fn ends(&self) -> Vec<(u32, u64)> {
        if self.nodes.memory.is_empty() {
            return vec![(0, self.memory)];
        }
        let mut end = 0;
        (0..).zip(&self.nodes.memory).map(|(n, len)| {
            end += len;
            (n, end)
        }).collect()
    }
    /// The memory that a processor without translation reaches: in the first node that has any.
    fn real_mode(&self) -> u64 {
        real_mode(self.version, self.nodes.memory.iter().copied().find(|len| *len != 0).unwrap_or(self.memory))
    }
    /// Where a node is: how many numbers, and they are. Two that are near share the first ones.
    fn associativity(&self, node: u32) -> [u32; 5] {
        if !self.has_distances() {
            return [4, 0, 0, 0, node];
        }
        let all = &self.places;
        let its = all.get(node as usize).copied().unwrap_or([node; 4]);
        [4, its[0], its[1], its[2], its[3]]
    }
    /// How many processors each socket has.
    fn socket(&self) -> usize {
        self.per_socket.max(1) as usize
    }

    fn bridge(&self, r: &mut Rtas, n: usize) -> Node {
        let super::rtas::Bridge { unit, bus, index } = r.bridges[n];
        let mut b = Node::new(format!("pci@{unit:x}"));
        b.texts("device_type", &["pci"]).texts("compatible", &["IBM,Logical_PHB"]).cells("#interrupt-cells", &[1]).mark("used-by-rtas").cells("bus-range", &[0, 0xff]);
        let spaces = [PORTS, MEMORY_32, MEMORY_64];
        let ranges = spaces.into_iter().zip(BridgeSetup { bus, index }.pieces()).flat_map(|(space, p)| {
            let ([a, b], [c, d], [e, f]) = (wide(p.shows), wide(p.at), wide(p.len));
            [space, a, b, c, d, e, f]
        });
        b.cells("ranges", &ranges.collect::<Vec<_>>());
        let [hi, lo] = wide(unit);
        b.cells("reg", &[hi, lo, 0, 0]).cells("ibm,pci-config-space-type", &[1]);
        b.cells("ibm,pe-total-#msi", &[if self.version == Version(3, 0) { 0x400 } else { 0xd00 }]);
        // Of the device only its number counts, and of the interrupt its pin.
        b.cells("interrupt-map-mask", &[0xf800, 0, 0, u32::MAX]);
        let first = r.lines.get(&index).copied().unwrap_or(0);
        let map = (0..32).flat_map(|slot| (0..4).map(move |pin| [slot << 11, 0, 0, pin + 1, CONTROLLER, first + (pin + slot) % 4, LEVEL]));
        b.cells("interrupt-map", &map.flatten().collect::<Vec<_>>());
        b.cells("ibm,#dma-address-cells", &[2]).cells("ibm,#dma-size-cells", &[2]).cells("ibm,dma-window", &[table(index), 0, 0, 0, 0x4000_0000]);
        if self.plugs_bridges() {
            b.cells("ibm,my-drc-index", &[Sort::Bridge.number(index)]);
        }
        b.cells("qemu,phb-enumerated", &[1]).cells("#address-cells", &[3]).cells("#size-cells", &[2]);
        connectors(&mut b, Sort::Place, &(0..256).map(|n| index << 16 | n).collect::<Vec<_>>());
        for devfn in (0..=255).rev() {
            let Some(kind) = r.cards.get(&Sort::Place.number(index << 16 | u32::from(devfn))).cloned() else { continue };
            if let Some(node) = card(&mut r.door, bus, index, devfn, &kind) {
                b.add(node);
            }
        }
        b
    }
    pub fn plugs_bridges(&self) -> bool {
        self.version >= Version(4, 0)
    }

    /// All of it, with what is plugged now.
    pub fn tree(&self, r: &mut Rtas) -> Node {
        let mut t = Node::new("");
        t.texts("device_type", &["chrp"]).texts("model", &["IBM pSeries (emulated by qemu)"]).texts("compatible", &["qemu,pseries"]).texts("vm,uuid", &[&self.uuid]);
        if self.given {
            t.texts("system-id", &[&self.uuid]);
        }
        for (name, value) in [("host-model", &self.host_model), ("host-serial", &self.host_serial)] {
            if let Some(v) = value {
                t.texts(name, &[v]);
            }
        }
        t.cells("#address-cells", &[2]).cells("#size-cells", &[2]);
        connectors(&mut t, Sort::Bridge, &if self.plugs_bridges() { (0..=spapr_phb::MOST).collect::<Vec<_>>() } else { Vec::new() });

        let c = t.at("interrupt-controller");
        c.texts("device_type", &["PowerPC-External-Interrupt-Presentation"]).texts("compatible", &["IBM,ppc-xicp"]).mark("interrupt-controller");
        c.cells("ibm,interrupt-server-ranges", &[0, self.numbers]).cells("#interrupt-cells", &[2]).cells("linux,phandle", &[CONTROLLER]).cells("phandle", &[CONTROLLER]);

        let mut from = 0;
        // The node of each piece, and where it ends.
        let mut ends = self.ends();
        while let Some(&(node, end)) = ends.first() {
            if from == end {
                ends.remove(0);
                continue;
            }
            let left: u64 = end - from;
            let len = if from == 0 { self.real_mode() } else { (1 << left.ilog2()).min(1 << from.trailing_zeros()) };
            let ([a, b], [c, d]) = (wide(from), wide(len));
            t.at(&format!("memory@{from:x}")).texts("device_type", &["memory"]).cells("reg", &[a, b, c, d]).cells("ibm,associativity", &self.associativity(node));
            from += len;
        }
        self.virtuals(t.at("vdevice"));
        for n in (0..r.bridges.len()).rev() {
            let node = self.bridge(r, n);
            t.add(node);
        }
        let cores = self.cores();
        let all = t.at("cpus");
        all.cells("#address-cells", &[1]).cells("#size-cells", &[0]);
        connectors(all, Sort::Core, &cores);
        for (n, first) in cores.iter().enumerate().rev() {
            if r.is_there(Sort::Core.number(*first)) {
                all.add(self.core(n, *first));
            }
        }
        let e = t.at("event-sources");
        e.at("epow-events").cells("interrupts", &[irq::EVENTS[0], EDGE]);
        e.at("hot-plug-events").cells("interrupts", &[irq::EVENTS[1], EDGE]);
        e.mark("interrupt-controller").cells("#interrupt-cells", &[2]).cells("interrupt-ranges", &irq::EVENTS.map(|n| [n, 1]).concat());
        self.firmware(t.at("rtas"));
        self.chosen(t.at("chosen"), r);
        if self.version >= Version(5, 0) {
            t.at("ibm,persistent-memory").cells("#address-cells", &[1]).cells("#size-cells", &[0]).texts("device_type", &["ibm,persistent-memory"]);
        }
        t
    }

    fn virtuals(&self, v: &mut Node) {
        v.texts("device_type", &["vdevice"]).texts("compatible", &["IBM,vdevice"]).cells("#address-cells", &[1]).cells("#size-cells", &[0]).cells("#interrupt-cells", &[2]).mark("interrupt-controller");
        let mut all = self.units.clone();
        all.sort_by_key(|u| std::cmp::Reverse(u.reg));
        for u in all {
            let (name, kind, compatible) = match u.is {
                Is::Terminal => ("vty", "serial", "hvterm1"),
                Is::Nvram(_) => ("nvram", "nvram", "qemu,spapr-nvram"),
            };
            let n = v.at(&format!("{name}@{:x}", u.reg));
            n.cells("reg", &[u.reg]).texts("device_type", &[kind]).texts("compatible", &[compatible]).cells("interrupts", &[u.interrupt, EDGE]);
            if let Is::Nvram(len) = u.is {
                n.cells("#bytes", &[len]);
            }
        }
    }

    fn firmware(&self, f: &mut Node) {
        let mut calls = vec!["hcall-pft", "hcall-term", "hcall-dabr", "hcall-interrupt", "hcall-tce", "hcall-vio", "hcall-splpar", "hcall-join", "hcall-bulk", "hcall-set-mode", "hcall-sprg0", "hcall-copy", "hcall-debug", "hcall-vphn"];
        if self.caps.has(Cap::RptInvalidate) {
            calls.push("hcall-rpt-invalidate");
        }
        calls.extend(["hcall-multi-tce", "hcall-hpt-resize", "hcall-watchdog"]);
        f.texts("ibm,hypertas-functions", &calls).texts("qemu,hypertas-functions", &["hcall-memop1"]);
        let many = self.nodes.memory.len().max(1) as u32;
        let (points, domains): (&[u32], _) = match self.version {
            _ if self.has_distances() => (&[4, 3, 2, 1], [4, many * 4, many * 4, many * 4, many * 4]),
            Version(..=4, _) | Version(5, 0) => (&[4, 4], [4, 0, 0, 0, many]),
            _ => (&[4, 4, 2], [4, 0, 0, 0, many]),
        };
        f.cells("ibm,associativity-reference-points", points).cells("ibm,max-associativity-domains", &domains);
        f.cells("rtas-size", &[20 + 2048 + 16 * self.servers.len() as u32 + 8]).cells("rtas-error-log-max", &[2048]).cells("rtas-event-scan-rate", &[1]);
        f.mark("ibm,change-msix-capable").mark("ibm,extended-os-term");
        let ([a, b], [c, d]) = (wide(self.memory), wide(PIECE));
        f.cells("ibm,lrdr-capacity", &[a, b, c, d, self.cores().len() as u32]);
        for (name, number) in Rtas::names() {
            f.cells(name, &[number]);
        }
    }

    fn chosen(&self, c: &mut Node, r: &mut Rtas) {
        c.cells("qemu,graphic-width", &[800]).cells("qemu,graphic-height", &[600]).cells("qemu,graphic-depth", &[32]);
        let bridges: Vec<Bus> = r.bridges.iter().map(|b| b.bus).collect();
        let screen = bridges.into_iter().any(|bus| (0..=255u64).any(|devfn| Function { door: &mut r.door, bus, at: devfn << 12 }.get(0xb, 1) == 3));
        let first = self.units.iter().filter(|u| u.is == Is::Terminal).map(|u| u.reg).min().filter(|_| !screen);
        if let Some(reg) = first {
            let path = format!("/vdevice/vty@{reg:x}");
            c.texts("linux,stdout-path", &[&path]).texts("stdout-path", &[&path]);
        }
        if self.version >= Version(4, 2) {
            c.cells("linux,pci-probe-only", &[0]);
        }
        let new = self.model.level >= Level::V3_0;
        let controller = if self.both && new { 0x80 } else { 0 };
        c.bytes("ibm,arch-vec-5-platform-support", vec![23, controller, 24, if new { 0xc0 } else { 0 }, 25, 0, 26, 0x40]);
        c.bytes("rng-seed", SEED.to_vec()).bytes("ibm,architecture-vec-5", vec![0, 0]);
    }

    /// The bytes of the tree, where they go, and where in the memory the bytes of chance have to be.
    pub fn place(&self, r: &mut Rtas) -> Option<(u64, Vec<u8>, (u64, u32))> {
        let bytes = self.tree(r).tree();
        let at = self.real_mode().min(2 << 30).checked_sub(ROOM)?;
        let seed = bytes.windows(SEED.len()).position(|w| w == SEED)?;
        (bytes.len() as u64 <= ROOM).then_some((at, bytes, (at + seed as u64, SEED.len() as u32)))
    }
}
