// Own
//! What has to be known of a PC to write its tables. Who makes the machine fills it; nothing here comes from the guest, except the places that its firmware chose, which are numbers and cannot be wrong for us.

/// The two PC, by their chipset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// `pc`: i440FX and PIIX3.
    I440fx,
    /// `q35`: Q35 and ICH9.
    Q35,
}

/// Memory from the first address to the last one, both in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub first: u64,
    pub last: u64,
}
impl Span {
    pub fn of(at: u64, len: u64) -> Option<Span> {
        Some(Span { first: at, last: at.checked_add(len.checked_sub(1)?)? })
    }
    #[allow(clippy::len_without_is_empty)] // It has a byte at least.
    pub fn len(self) -> u64 {
        self.last.saturating_sub(self.first).saturating_add(1)
    }
    /// What is left of it without `hole`, in order.
    pub(crate) fn without(self, hole: Span) -> impl Iterator<Item = Span> {
        let below = (self.first < hole.first).then(|| Span { first: self.first, last: self.last.min(hole.first - 1) });
        let above = (self.last > hole.last).then(|| Span { first: self.first.max(hole.last + 1), last: self.last });
        below.into_iter().chain(above)
    }
}

/// One of the processors that the machine has or may have.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Processor {
    /// The number of its local APIC.
    pub apic: u32,
    pub present: bool,
    /// Its node of NUMA.
    pub node: u32,
}

/// Something in the ISA bus that the guest cannot find by itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Isa {
    Clock,
    /// The 8042, with its keyboard and its mouse.
    Keyboard,
    /// `number` from 1.
    Serial { number: u8, port: u16, irq: u8 },
    Parallel { number: u8, port: u16, irq: u8 },
    /// The controller in its place of always, with its two drives.
    Floppy([Option<Drive>; 2]),
    /// The one that is told that the guest has died.
    Panic { port: u16 },
    /// The place of a TPM by TIS; what it is, in [`Pc::tpm`].
    Tpm,
    /// The one with which the guest speaks to who looks after the computer.
    Ipmi { how: Ipmi, port: u16, irq: Option<u8> },
    /// The controller of the machines of Apple.
    Smc { port: u16, irq: u8 },
}
/// How IPMI is spoken by ISA.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ipmi {
    Kcs,
    Bt,
}
/// What fits in a floppy drive, by its number in the clock's memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drive {
    K1200 = 2,
    K1440 = 4,
    K2880 = 5,
}

/// What a PCI device has to say here besides being there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Role {
    Plain,
    /// A VGA that wants to be kept on during sleep.
    Screen,
    /// The south bridge, with what hangs from its ISA bus, in the order in which it was made.
    South(Vec<Isa>),
    /// The SMBus of the south bridge with an IPMI in it, and its address there.
    Smbus(u16),
    Bridge(Bus),
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Device {
    /// Its number, in the five high bits, and its function.
    pub devfn: u8,
    pub role: Role,
    /// It can be taken out while the machine runs.
    pub plugs: bool,
    /// The number that the guest puts in the name of a card (`acpi-index`), or 0.
    pub index: u32,
}
/// A PCI bus.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Bus {
    /// Devices are put in and taken out with the help of these tables.
    pub plug: bool,
    /// Of PCI Express behind a port: it only has the place 0.
    pub express: bool,
    /// In the order in which they were made: the numbers of the buses depend on it.
    pub devices: Vec<Device>,
}

/// Another root of PCI, besides that of the machine.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Root {
    /// Its first bus and its last one.
    pub buses: (u8, u8),
    pub node: Option<u32>,
    /// It is of CXL.
    pub cxl: bool,
    /// What the devices and the bridges behind it use when the tables are made: ports, memory under 4 GiB, and above.
    pub ports: Vec<Span>,
    pub low: Vec<Span>,
    pub high: Vec<Span>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TpmKind {
    /// TPM 1.2 by TIS.
    Old,
    /// TPM 2.0 by TIS.
    Tis,
    /// TPM 2.0 by CRB.
    Crb,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Tpm {
    pub kind: TpmKind,
    /// The guest can ask the firmware for changes in it (`ppi`).
    pub asks: bool,
}

/// Persistent memory, plugged by the same places as the other.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Nvdimms {
    /// How many places there are, used or not. Without any there are no tables.
    pub slots: u8,
    pub modules: Vec<Nvdimm>,
    /// What gets to the memory by itself when the power goes.
    pub flushed: Option<Flush>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Nvdimm {
    pub slot: u8,
    pub node: u32,
    pub place: Span,
    /// What is written in it is not kept.
    pub unarmed: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flush {
    /// What the controller of the memory has.
    Memory,
    /// And what the caches of the processors have.
    Processor,
}

/// Who stands between the devices and the memory.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Iommu {
    /// `bits` of address; it remaps interrupts; all the ports let devices keep translations.
    Intel { bits: u8, remaps: bool, ports: bool, seen: Vec<Seen> },
    /// `device` is its own identifier; `wide`, that it takes numbers of APIC of 32 bits.
    Amd { device: u16, remaps: bool, wide: bool, seen: Vec<Seen> },
    /// With the first bus and the last one of each root that goes by it.
    Virtio { device: u16, buses: Vec<(u8, u8)> },
}
/// A device in the bus of a root that goes by the IOMMU, in the order of the buses and of their places.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Seen {
    /// Its identifier: its bus in the high half and its place in the low one.
    pub id: u16,
    pub behind: Behind,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Behind {
    Nothing,
    /// The buses behind a bridge of PCI Express. If there is only one, who is `inside` is not told.
    Port { first: u8, last: u8, inside: Vec<Seen> },
    /// Behind a bridge of the old PCI all of them are seen as one.
    Old { first: u8, last: u8 },
}

/// What `-numa hmat-lb` and `hmat-cache` say.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Distances {
    /// Each node that has memory, and the node of the processors that are next to it if somebody said it.
    pub memories: Vec<(u32, Option<u32>)>,
    /// The nodes that ask, and all the nodes.
    pub initiators: Vec<u32>,
    pub targets: Vec<u32>,
    pub speeds: Vec<Speed>,
    pub caches: Vec<Cache>,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Speed {
    /// 0 is the memory, and the others its caches.
    pub level: u8,
    /// Latency or bandwidth, of reading or writing, by its number in the table.
    pub what: u8,
    /// Picoseconds, or MiB each second.
    pub base: u64,
    /// By rows: each initiator to all the targets.
    pub entries: Vec<u16>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cache {
    pub node: u32,
    pub size: u64,
    /// How many there are, and which this one is.
    pub levels: u8,
    pub level: u8,
    /// Where each thing can go and how it is written, by their numbers in the table.
    pub places: u8,
    pub writes: u8,
    pub line: u16,
}
/// A device or a bridge that has a node of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Initiator {
    pub node: u32,
    pub who: Who,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    /// By its identifier.
    Pci(u16),
    /// A root of CXL, by its `_UID`: it is a port, and not an initiator.
    Cxl(u32),
}

/// The memory of CXL.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Cxl {
    /// The `_UID` of each root and where its registers are.
    pub bridges: Vec<(u32, u64)>,
    pub windows: Vec<Window>,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Window {
    pub place: Span,
    /// How many bytes go to a root before the next one.
    pub step: u32,
    /// The `_UID` of the roots, in their order.
    pub targets: Vec<u32>,
}

/// A PC, `pc` or `q35`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pc {
    pub kind: Kind,
    /// The names of its maker in all the tables.
    pub maker: [u8; 6],
    pub model: [u8; 8],
    /// `_UID` of the root of PCI: 0, and 1 in the machines up to 5.1.
    pub root_id: u8,
    /// All that there may be, in order.
    pub processors: Vec<Processor>,
    /// There are registers to plug processors.
    pub processor_plug: bool,
    /// How many places there are for memory that is plugged.
    pub memory_slots: u8,
    /// Where that memory goes.
    pub memory_area: Option<Span>,
    /// The memory of each node of NUMA; without nodes, empty.
    pub nodes: Vec<Vec<Span>>,
    /// From each node to each one, by rows, or empty.
    pub distances: Vec<u8>,
    /// Where the firmware put the registers of power, 0 while it has not.
    pub power: u16,
    /// There is SMM, and with it the port that turns ACPI on.
    pub smm: bool,
    /// The firmware wants to know by SMI when a processor is plugged.
    pub processor_smi: bool,
    /// There are two 8259.
    pub pic: bool,
    pub hpet: bool,
    /// The number that `_S3` is there.
    pub s3: bool,
    /// What is written to sleep in S4, if it can be.
    pub s4: Option<u8>,
    /// Ports of fw_cfg: 12 with DMA, 2 without, 0 if there is none.
    pub fw_cfg: u8,
    /// The window of PCI Express, once somebody has turned it on. At the most 256 MiB.
    pub express: Option<Span>,
    /// The holes for the memory of the devices, under 4 GiB and over.
    pub low_hole: Span,
    pub high_hole: Option<Span>,
    /// There are the registers with which devices are plugged in PCI.
    pub pci_plug: bool,
    pub root: Bus,
    pub tpm: Option<Tpm>,
    /// The identifier that changes when the machine goes back in time, with its bytes in the order of the guest.
    pub generation: Option<[u8; 16]>,
    /// Where the page of the clock of the machine is (`vmclock`).
    pub clock_page: Option<u64>,
    /// The roots of `pxb` and `pxb-pcie`, in the order in which they are told.
    pub roots: Vec<Root>,
    /// Where the registers of the device that keeps errors are, if there is one.
    pub errors: Option<u64>,
    pub nvdimms: Nvdimms,
    pub iommu: Option<Iommu>,
    /// How far each memory is, with `hmat=on`.
    pub far: Option<Distances>,
    pub initiators: Vec<Initiator>,
    /// The machine has CXL, with roots or without them.
    pub cxl: Option<Cxl>,
    /// The line of the bus of Hyper-V.
    pub vmbus: Option<u8>,
    /// The memory for enclaves of SGX, one after another: of which node each one is, and where.
    pub enclaves: Vec<(u32, Span)>,
    /// Tables of the user, as [`crate::own::Own`] gives them.
    pub others: Vec<Vec<u8>>,
}
impl Pc {
    /// The machine without devices: `processors` of them, and nothing that is not in every one.
    pub fn new(kind: Kind, processors: u32) -> Pc {
        Pc {
            kind,
            maker: *b"BOCHS ",
            model: *b"BXPC    ",
            root_id: 0,
            processors: (0..processors).map(|apic| Processor { apic, present: true, node: 0 }).collect(),
            processor_plug: true,
            memory_slots: 0,
            memory_area: None,
            roots: Vec::new(),
            errors: None,
            nvdimms: Nvdimms::default(),
            iommu: None,
            far: None,
            initiators: Vec::new(),
            cxl: None,
            vmbus: None,
            enclaves: Vec::new(),
            nodes: Vec::new(),
            distances: Vec::new(),
            power: 0x600,
            smm: true,
            processor_smi: false,
            pic: true,
            hpet: true,
            s3: true,
            s4: Some(2),
            fw_cfg: 12,
            express: None,
            low_hole: Span { first: 0x8000_0000, last: 0xfebf_ffff },
            high_hole: None,
            pci_plug: true,
            root: Bus::default(),
            tpm: None,
            generation: None,
            clock_page: None,
            others: Vec::new(),
        }
    }
    /// What hangs from the south bridge.
    pub(crate) fn isa(&self) -> &[Isa] {
        let south = self.root.devices.iter().find_map(|d| if let Role::South(isa) = &d.role { Some(&isa[..]) } else { None });
        south.unwrap_or_default()
    }
}
