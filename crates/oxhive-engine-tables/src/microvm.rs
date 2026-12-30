// Spec: docs/engine-specs/microvm.md
// Public: ACPI 6.3; Devicetree Specification 0.4; the bindings of device tree of Linux, Documentation/devicetree/bindings
//! The machine `microvm`: its tables of ACPI and its device tree, in the order of QEMU 10.0 and equal to its own.

use crate::aml::{self, Aml};
use crate::express::{self, Host, used, virtio};
use crate::fdt::Node;
use crate::files::{Files, TABLES};
use crate::machine::{Isa, Processor, Span};
use crate::processors::local_apic;
use crate::tables::Writer;
use crate::{dsdt, erst};

/// Where each thing is, for ever.
pub mod map {
    pub const PCI_MEMORY: u64 = 0xc000_0000;
    pub const PCI_MEMORY_SIZE: u64 = 0x2000_0000;
    pub const PCI_CONFIG: u64 = 0xe000_0000;
    pub const PCI_CONFIG_SIZE: u64 = 0x1000_0000;
    pub const XHCI: u64 = 0xfe90_0000;
    pub const XHCI_SIZE: u32 = 0x4000;
    pub const EVENTS: u64 = 0xfea0_0000;
    /// Sleep, its state and reset, one byte each.
    pub const POWER: u64 = 0xfea0_0200;
    pub const VIRTIO: u64 = 0xfeb0_0000;
    pub const VIRTIO_EACH: u64 = 0x200;
    pub const IOAPIC: u64 = 0xfec0_0000;
    pub const IOAPIC_2: u64 = 0xfec1_0000;
}
/// How many lines an I/O APIC has.
const LINES: u32 = 24;
const EVENTS_LINE: u32 = 9;
const XHCI_LINE: u32 = 10;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Microvm {
    pub maker: [u8; 6],
    pub model: [u8; 8],
    /// With it there are tables, and the lines are others.
    pub acpi: bool,
    pub processors: Vec<Processor>,
    /// In the order in which they were made. Only clocks and serial ports are in the tree.
    pub isa: Vec<Isa>,
    pub second_ioapic: bool,
    /// The places of virtio that have something, from the lowest.
    pub virtio: Vec<u32>,
    pub usb: bool,
    /// It has PCI Express, with this memory above 4 GiB.
    pub pci: Option<Span>,
    pub errors: Option<u64>,
}
impl Microvm {
    pub fn new(processors: u32) -> Microvm {
        let processors = (0..processors).map(|apic| Processor { apic, present: true, node: 0 }).collect();
        Microvm { maker: *b"BOCHS ", model: *b"BXPC    ", acpi: true, processors, isa: vec![Isa::Clock], second_ioapic: true, virtio: Vec::new(), usb: false, pci: None, errors: None }
    }
    /// How many places there are for virtio, and the line of the first.
    pub fn places(&self) -> (u32, u32) {
        match (self.acpi, self.second_ioapic) {
            (false, _) => (8, 5),
            (true, false) => (8, 16),
            (true, true) => (24, LINES),
        }
    }
    /// The first of the four lines of PCI.
    pub fn pci_line(&self) -> u32 {
        if self.second_ioapic { 16 } else { 12 }
    }
    /// The place, the address and the line of each virtio, from the last one, which is how they are told.
    fn virtios(&self) -> impl Iterator<Item = (u32, u64, u32)> {
        let (count, first) = self.places();
        self.virtio.iter().rev().filter(move |n| **n < count).map(move |n| (*n, map::VIRTIO + u64::from(*n) * map::VIRTIO_EACH, first + n))
    }
}

pub fn acpi(m: &Microvm) -> Files {
    let mut w = Writer::new(m.maker, m.model);
    let model = m.model;
    let dsdt = w.table(b"DSDT", 2, &model, &body(m), |_, _| {});
    fadt(&mut w, m, dsdt);
    w.plain(b"APIC", 3, &madt(m));
    if let Some(at) = m.errors {
        w.plain(b"ERST", 1, &erst::body(at));
    }
    let mut files = w.end_long();
    files.round = (false, false);
    files
}

fn fadt(w: &mut Writer, m: &Microvm, dsdt: u32) {
    const HEADER: usize = 36;
    /// It can be reset by a register, and there is no hardware of ACPI.
    const FLAGS: u32 = 1 << 10 | 1 << 20;
    const RESET: u8 = 0x42;
    let mut b = [0; 268 - HEADER];
    let mut put = |at: usize, what: &[u8]| b[at - HEADER..][..what.len()].copy_from_slice(what);
    // A byte of memory.
    let place = |n: u64| [&[0, 8, 0, 0][..], &(map::POWER + n).to_le_bytes()].concat();
    put(109, &[u8::from(m.isa.contains(&Isa::Keyboard)) << 1]);
    put(112, &FLAGS.to_le_bytes());
    put(116, &place(2));
    put(128, &[RESET]);
    put(40, &dsdt.to_le_bytes());
    put(140, &u64::from(dsdt).to_le_bytes());
    put(244, &place(0));
    put(256, &place(1));
    let model = w.model;
    let at = w.table(b"FACP", 5, &model, &b, |files, at| {
        files.point(at + 40, 4, TABLES);
        files.point(at + 140, 8, TABLES);
    });
    w.list.push(at);
}

fn madt(m: &Microvm) -> Vec<u8> {
    let mut b = [0xfee0_0000u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
    m.processors.iter().enumerate().for_each(|(n, p)| b.extend(local_apic(n, p.apic, p.present)));
    let mut ioapic = |id: u8, at: u64, first: u32| b.extend([&[1, 12, id, 0][..], &(at as u32).to_le_bytes(), &first.to_le_bytes()].concat());
    ioapic(0, map::IOAPIC, 0);
    if m.second_ioapic {
        ioapic(1, map::IOAPIC_2, LINES);
    }
    if m.processors.iter().any(|p| p.apic > 254) {
        b.extend([10, 12, 0, 0, 0xff, 0xff, 0xff, 0xff, 1, 0, 0, 0]);
    } else {
        b.extend([4, 6, 0xff, 0, 0, 1]);
    }
    b
}

fn body(m: &Microvm) -> Aml {
    use aml::*;
    let events = express::events("GED", map::EVENTS as u32, EVENTS_LINE, vec![(express::BUTTON, express::pressed())]);
    let config = device("FWCF", [name("_HID", text("QEMU0002")), name("_STA", int(0xb)), name("_CRS", resources([io(0x510, 0x510, 1, 12)]))]);
    all([
        scope(
            "_SB",
            [
                config,
                all(m.isa.iter().rev().map(|d| dsdt::of_isa(d, None))),
                events,
                express::button(),
                all(m.virtios().map(|(n, at, line)| virtio(n, at as u32, 0x200, line))),
                when(m.usb, || device("XHCI", [name("_HID", eisa("PNP0D10")), used(map::XHCI as u32, map::XHCI_SIZE, Some(XHCI_LINE))])),
                m.pci.map_or(Vec::new(), |high| {
                    let of = |first: u64, size: u64| Span { first, last: first + size - 1 };
                    let host = Host {
                        config: of(map::PCI_CONFIG, map::PCI_CONFIG_SIZE),
                        last_bus: 0xff,
                        low: of(map::PCI_MEMORY, map::PCI_MEMORY_SIZE),
                        ports: None,
                        high: Some(high),
                        line: m.pci_line(),
                    };
                    express::roots(&host, &[])
                }),
            ],
        ),
        scope("\\", [name("_S5", package([int(5), int(0), int(0), int(0)]))]),
    ])
}

/// The device tree, that is in the file `etc/fdt` of the configuration of the firmware.
pub fn tree(m: &Microvm) -> Vec<u8> {
    let mut root = Node::new("");
    root.texts("compatible", &["linux,microvm"]).cells("#address-cells", &[2]).cells("#size-cells", &[2]);
    root.at("chosen");
    let mut handle = 0x8000;
    let mut ioapic = |root: &mut Node, n: u32, at: u64| {
        let node = root.at(&format!("ioapic{n}@{at:x}"));
        node.texts("compatible", &["intel,ce4100-ioapic"]).mark("interrupt-controller").cells("#interrupt-cells", &[2]).cells("#address-cells", &[2]);
        node.wide("reg", &[at, 0x1000]).cells("phandle", &[handle]).cells("linux,phandle", &[handle]);
        handle += 1;
        handle - 1
    };
    let second = m.second_ioapic.then(|| ioapic(&mut root, 2, map::IOAPIC_2));
    let first = ioapic(&mut root, 1, map::IOAPIC);
    let wire = |node: &mut Node, line: u32| {
        let (to, line) = match second {
            Some(second) if line >= LINES => (second, line - LINES),
            _ => (first, line),
        };
        node.cells("interrupt-parent", &[to]).cells("interrupts", &[line, 0]);
    };
    if let Some(high) = m.pci {
        const LOW: u32 = 0x0200_0000;
        const HIGH: u32 = 0x0300_0000;
        let node = root.at(&format!("pcie@{:x}", map::PCI_MEMORY));
        node.texts("compatible", &["pci-host-ecam-generic"]).texts("device_type", &["pci"]).cells("#address-cells", &[3]).cells("#size-cells", &[2]);
        node.cells("linux,pci-domain", &[0]).mark("dma-coherent").wide("reg", &[map::PCI_CONFIG, map::PCI_CONFIG_SIZE]);
        // Each address is the same for PCI and for the machine.
        let range = |kind: u32, at: u64, size: u64| [vec![kind], [at, at, size].iter().flat_map(|n| [(n >> 32) as u32, *n as u32]).collect()].concat();
        node.cells("ranges", &[range(LOW, map::PCI_MEMORY, map::PCI_MEMORY_SIZE), range(HIGH, high.first, high.len())].concat()).cells("bus-range", &[0, 0xff]);
    }
    if m.usb {
        let node = root.at(&format!("usb@{:x}", map::XHCI));
        node.texts("compatible", &["generic-xhci"]).wide("reg", &[map::XHCI, map::XHCI_SIZE.into()]).mark("dma-coherent");
        wire(node, XHCI_LINE);
    }
    for (_, at, line) in m.virtios() {
        let node = root.at(&format!("virtio_mmio@{at:x}"));
        node.texts("compatible", &["virtio,mmio"]).wide("reg", &[at, map::VIRTIO_EACH]).mark("dma-coherent");
        wire(node, line);
    }
    for d in m.isa.iter().rev() {
        let (kind, port, line, name) = match d {
            Isa::Serial { port, irq, .. } => ("ns16550", *port, *irq, format!("serial@{port:x}")),
            Isa::Clock => ("motorola,mc146818", 0x70, 8, "rtc@70".to_string()),
            _ => continue,
        };
        let node = root.at(&name);
        node.texts("compatible", &[kind]).wide("reg", &[port.into(), 8]);
        wire(node, line.into());
        if matches!(d, Isa::Serial { number: 1, .. }) {
            root.at("chosen").texts("stdout-path", &[&format!("/{name}")]);
        }
    }
    root.tree()
}
