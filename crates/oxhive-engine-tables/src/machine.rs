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
    pub(crate) fn len(self) -> u64 {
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
    /// The identifier that changes when the machine goes back in time.
    pub generation: bool,
    /// Where the page of the clock of the machine is (`vmclock`).
    pub clock_page: Option<u64>,
    /// Tables of the user, already whole.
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
            generation: false,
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
