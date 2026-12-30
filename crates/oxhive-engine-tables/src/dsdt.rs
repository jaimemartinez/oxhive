// Spec: docs/engine-specs/acpi-tables.md
//! The DSDT of a PC: what the guest reads to know its buses, its interrupts and how things are plugged.
//!
//! Its order and its names are those of QEMU 10.0, byte by byte: a guest already installed has seen them. The names have meaning only in it, except those of `_` that the specification of ACPI gives.

use crate::aml::*;
use crate::machine::*;
use crate::{express, pci, processors, slots, tpm};

/// A line of the I/O APIC as PCI wants them: by level, high here, and of several.
const SHARED: Line = Line { uses: true, edge: false, low: false, shared: true };

pub(crate) fn body(pc: &Pc) -> Aml {
    let q35 = pc.kind == Kind::Q35;
    let port = if q35 { 0xcc0 } else { 0xae00 };
    let buses = if pc.pci_plug { pci::plug_buses(&pc.root) } else { Vec::new() };
    let way = pci::Way::new();
    let inside = pci::inside(&pc.root, &way, &buses, &|isa| south(pc, isa));
    let crb = pc.tpm.filter(|t| t.kind == TpmKind::Crb).map(tpm::device_of);
    let look = [acquire("\\_SB.PCI0.BLCK", 0xffff), path("\\_SB.PCI0.PCNT"), release("\\_SB.PCI0.BLCK")];
    all([
        letters(),
        scope("_SB", [root(pc), when(q35, || pc.express.map(reserved).unwrap_or_default()), when(pc.processor_smi && pc.processor_plug, smi_port)]),
        when(pc.pci_plug, || pci::plugging(port)),
        if q35 { lines_q35() } else { lines_pc() },
        when(pc.hpet, || scope("_SB", [hpet()])),
        pc.vmbus.map(vmbus).unwrap_or_default(),
        scope(
            "_GPE",
            [name("_HID", text("ACPI0006")), when(pc.nvdimms.slots > 0, || method("_E04", 0, false, [notify(path("\\_SB.NVDR"), int(0x80))]))],
        ),
        when(pc.processor_plug, || processors::plugging(pc)),
        when(pc.memory_slots > 0, || slots::plugging(pc.memory_slots)),
        all(pc.roots.iter().map(|r| another_root(pc, r))),
        when(pc.cxl.is_some(), windows_of_cxl),
        scope("\\_SB.PCI0", [name("_CRS", ranges(pc)), held(pc, port)]),
        scope("\\", [when(pc.s3, || sleep_kind("_S3", 1)), pc.s4.map(|n| sleep_kind("_S4", n)).unwrap_or_default(), sleep_kind("_S5", 0)]),
        when(pc.fw_cfg > 0, || {
            let used = resources([io(0x510, 0x510, 1, pc.fw_cfg)]);
            scope("\\_SB.PCI0", [device("FWCF", [name("_HID", text("QEMU0002")), name("_STA", int(0xb)), name("_CRS", used)])])
        }),
        scope("\\_SB", [scope("PCI0", [inside]), enclaves(&pc.enclaves), crb.unwrap_or_default()]),
        when(!buses.is_empty(), || scope("\\_SB.PCI0", [pci::news(&pc.root, &way, &buses)])),
        when(pc.pci_plug, || scope("_GPE", [method("_E01", 0, false, [when(!buses.is_empty(), || all(look))])])),
    ])
}

/// `DBUG`, that writes a number in the port of the firmware's messages.
fn letters() -> Aml {
    scope(
        "\\",
        [
            region("DBG", In::Ports, int(0x402), int(1)),
            field("DBG", Wide::Byte, false, Others::Kept, &[("DBGB", 8)]),
            method(
                "DBUG",
                1,
                false,
                [
                    to_hex(arg(0), local(0)),
                    to_buffer(local(0), local(0)),
                    subtract(size_of(local(0)), int(1), local(1)),
                    store(int(0), local(2)),
                    while_(less(local(2), local(1)), [store(deref(index(local(0), local(2), nowhere())), path("DBGB")), increment(local(2))]),
                    store(int(0xa), path("DBGB")),
                ],
            ),
        ],
    )
}

fn root(pc: &Pc) -> Aml {
    let q35 = pc.kind == Kind::Q35;
    // Power events, errors and the rest are the guest's; the plugging of PCI Express, only if it is not done here.
    let allowed = if pc.pci_plug { 0x1e } else { 0x1f };
    device(
        "PCI0",
        [
            when(q35, || all([name("_HID", eisa("PNP0A08")), name("_CID", eisa("PNP0A03"))])),
            when(!q35, || name("_HID", eisa("PNP0A03"))),
            name("_UID", int(pc.root_id.into())),
            when(q35, || pci::control(allowed)),
            pci::fixed_names(),
        ],
    )
}
/// A root of `pxb-pcie`, or of `pxb` in an old machine.
fn another_root(pc: &Pc, r: &Root) -> Aml {
    let number = || int(r.buses.0.into());
    let q35 = pc.kind == Kind::Q35;
    scope(
        "\\_SB",
        [device(
            &format!("{}{:02X}", if r.cxl { "CL" } else { "PC" }, r.buses.0),
            [
                name("_UID", number()),
                name("_BBN", number()),
                when(r.cxl, || {
                    let like = package([eisa("PNP0A08"), eisa("PNP0A03")]);
                    all([name("_HID", text("ACPI0016")), name("_CID", like), pci::control_cxl()])
                }),
                when(q35 && !r.cxl, || all([name("_HID", eisa("PNP0A08")), name("_CID", eisa("PNP0A03")), pci::control(0x1f)])),
                when(!q35, || name("_HID", eisa("PNP0A03"))),
                r.node.map_or(Vec::new(), |n| name("_PXM", int(n.into()))),
                method("_PRT", 0, false, [ret(pci::lines(around))]),
                name("_CRS", express::behind(r)),
            ],
        )],
    )
}
/// The one that says that there are windows for CXL, and that each has a class of quality.
fn windows_of_cxl() -> Aml {
    let asked = |n: u64, answer: Aml| if_(equal(arg(2), int(n)), [ret(answer)]);
    let mine = [asked(0, buffer(&[1])), asked(1, package([int(1), package([int(0), int(1)])]))];
    let about = method("_DSM", 4, true, [if_(equal(arg(0), uuid("f365f9a6-a7de-4071-a66a-b40c0b4f8e52")), mine)]);
    scope("_SB", [device("CXLM", [name("_HID", text("ACPI0017")), method("_STA", 0, false, [ret(int(0xb))]), about])])
}
/// The bus of Hyper-V, that can be turned off and on.
fn vmbus(line: u8) -> Aml {
    let to = |value: Aml| store(value, path("STA"));
    scope(
        "_SB",
        [device(
            "VMBS",
            [
                name("STA", int(0xf)),
                name("_HID", text("VMBus")),
                name("_UID", int(0)),
                name("_DDN", text("VMBUS")),
                method("_DIS", 0, false, [to(and(path("STA"), int(0xd), nowhere()))]),
                method("_PS0", 0, false, [to(or(path("STA"), int(0xf), nowhere()))]),
                method("_STA", 0, false, [ret(path("STA"))]),
                name("_PS3", int(0)),
                name("_CRS", resources([irq(&[line])])),
            ],
        )],
    )
}
/// The memory for enclaves of SGX, in one range. Not tried on hardware.
fn enclaves(all: &[(u32, Span)]) -> Aml {
    let (Some(first), Some(last)) = (all.iter().map(|s| s.1.first).min(), all.iter().map(|s| s.1.last).max()) else { return Aml::new() };
    let range = range64_fixed(Range::Memory { kept: false, written: true }, first, last);
    let what = [name("_HID", text("INT0E0C")), name("_STR", express::wide("Enclave Page Cache 1.0")), name("_CRS", resources([range])), method("_STA", 0, false, [ret(int(0xf))])];
    device("EPC", what)
}
/// The port with which the firmware is called, so that it receives the processors.
fn smi_port() -> Aml {
    device(
        "PCI0.SMI0",
        [
            name("_HID", eisa("PNP0A06")),
            name("_UID", text("SMI resources")),
            name("_CRS", resources([io(0xb2, 0xb2, 1, 2)])),
            region("SMIR", In::Ports, int(0xb2), int(2)),
            field("SMIR", Wide::Byte, false, Others::Zeros, &[("SMIC", 8), ("", 8)]),
        ],
    )
}
fn reserved(window: Span) -> Aml {
    let range = low_range(Range::Memory { kept: false, written: true }, window);
    device("DRAC", [name("_HID", text("PNP0C01")), name("_CRS", resources([range]))])
}

/// A range under 4 GiB. One that goes over is nobody's, and is not said.
fn low_range(what: Range, s: Span) -> Aml {
    match (u32::try_from(s.first), u32::try_from(s.last)) {
        (Ok(first), Ok(last)) if first <= last => range32(what, first, last),
        _ => Aml::new(),
    }
}

fn ranges(pc: &Pc) -> Aml {
    let registers = Range::Memory { kept: false, written: true };
    let memory = Range::Memory { kept: true, written: true };
    // What is of the other roots is not of this one.
    let less = |all: Vec<Span>, taken: fn(&Root) -> &[Span]| {
        pc.roots.iter().flat_map(taken).fold(all, |left, t| left.into_iter().flat_map(|s| s.without(*t)).collect())
    };
    let ports = less(vec![Span { first: 0, last: 0xcf7 }, Span { first: 0xd00, last: 0xffff }], |r| &r.ports);
    let last_bus = pc.roots.iter().map(|r| r.buses.0).min().map_or(0xff, |first| first.saturating_sub(1));
    let low: Vec<Span> = match pc.express.filter(|_| pc.kind == Kind::Q35) {
        Some(window) => pc.low_hole.without(window).collect(),
        None => vec![pc.low_hole],
    };
    resources([
        range16(Range::Bus, 0, last_bus.into()),
        io(0xcf8, 0xcf8, 1, 8),
        ports.iter().flat_map(|s| range16(Range::Ports, s.first as u16, s.last as u16)).collect(),
        range32(memory, 0xa_0000, 0xb_ffff),
        all(less(low, |r| &r.low).into_iter().map(|s| low_range(registers, s))),
        less(pc.high_hole.into_iter().collect(), |r| &r.high).iter().flat_map(|s| range64(memory, s.first, s.last)).collect(),
        when(pc.isa().contains(&Isa::Tpm), || memory32(tpm::REGISTERS, 0x5000, true)),
    ])
}

/// What the machine uses, so that the guest gives it to nobody.
fn held(pc: &Pc, port: u16) -> Aml {
    let one = |at: &str, what: &str, from: u16, len: u8| {
        let used = resources([io(from, from, 1, len)]);
        device(at, [name("_HID", text("PNP0A06")), name("_UID", text(what)), name("_STA", int(0xb)), name("_CRS", used)])
    };
    let (events, len) = events(pc);
    all([one("GPE0", "GPE0 resources", events, len), when(pc.pci_plug, || one("PHPR", "PCI Hotplug resources", port, 0x18))])
}
/// The ports of the general events, and how many.
pub(crate) fn events(pc: &Pc) -> (u16, u8) {
    match pc.kind {
        Kind::Q35 => (pc.power.wrapping_add(0x20), 0x10),
        Kind::I440fx => (0xafe0, 4),
    }
}
fn sleep_kind(at: &str, n: u8) -> Aml {
    name(at, package([int(n.into()), int(n.into()), int(0), int(0)]))
}

fn hpet() -> Aml {
    const AT: u32 = 0xfed0_0000;
    let wrong = |n: u8, limit: Aml| if_(or_else(equal(local(n), int(0)), limit), [ret(int(0))]);
    device(
        "HPET",
        [
            name("_HID", eisa("PNP0103")),
            name("_UID", int(0)),
            region("HPTM", In::Memory, int(AT.into()), int(0x400)),
            field("HPTM", Wide::Dword, true, Others::Kept, &[("VEND", 32), ("PRD", 32)]),
            method(
                "_STA",
                0,
                false,
                [
                    store(path("VEND"), local(0)),
                    store(path("PRD"), local(1)),
                    shift_right(local(0), int(16), local(0)),
                    wrong(0, equal(local(0), int(0xffff))),
                    // More than 100 ns, in femtoseconds.
                    wrong(1, greater(local(1), int(100_000_000))),
                    ret(int(0xf)),
                ],
            ),
            name("_CRS", resources([memory32(AT, 0x400, false)])),
        ],
    )
}

// Interrupts of PCI.

/// A link that the guest puts in one of three lines, by the register `of` of the south bridge.
fn link(at: &str, id: u8, of: &str) -> Aml {
    let state = |by: &str| ret(call(by, [path(of)]));
    device(
        at,
        [
            name("_HID", eisa("PNP0C0F")),
            name("_UID", int(id.into())),
            name("_PRS", resources([interrupt(SHARED, &[5, 10, 11])])),
            method("_STA", 0, false, [state("IQST")]),
            method("_DIS", 0, false, [or(path(of), int(0x80), path(of))]),
            method("_CRS", 0, false, [state("IQCR")]),
            method("_SRS", 1, false, [create_dword_field(arg(0), int(5), "PRRI"), store(path("PRRI"), path(of))]),
        ],
    )
}
/// The two methods that all the links use: whether it is on, and in which line.
fn link_methods(line: Aml) -> Aml {
    all([
        method("IQST", 1, false, [if_(and(int(0x80), arg(0), nowhere()), [ret(int(9))]), ret(int(0xb))]),
        method(
            "IQCR",
            1,
            true,
            [name("PRR0", resources([interrupt(SHARED, &[0])])), create_dword_field(path("PRR0"), int(5), "PRRI"), line, ret(path("PRR0"))],
        ),
    ])
}

fn lines_pc() -> Aml {
    // Pin A of the first device is of the power, which has its own link.
    let to = |slot: u8, pin: u8| if (slot, pin) == (1, 0) { "LNKS".into() } else { around(slot, pin) };
    let power = device(
        "LNKS",
        [
            name("_HID", eisa("PNP0C0F")),
            name("_UID", int(4)),
            name("_PRS", resources([interrupt(SHARED, &[9])])),
            method("_STA", 0, false, [ret(int(0xb))]),
            method("_DIS", 0, false, []),
            method("_CRS", 0, false, [ret(path("_PRS"))]),
            method("_SRS", 1, false, []),
        ],
    );
    let links = (0..4u8).map(|n| link(&format!("LNK{}", letter(n)), n, &format!("PRQ{n}")));
    scope(
        "_SB",
        [
            scope("PCI0", [method("_PRT", 0, false, [ret(pci::lines(to))])]),
            link_methods(if_(less(arg(0), int(0x80)), [store(arg(0), path("PRRI"))])),
            all(links),
            power,
        ],
    )
}
fn letter(n: u8) -> char {
    char::from(b'A' + n)
}
/// D, A, B, C, one more for each device.
fn around(slot: u8, pin: u8) -> String {
    format!("LNK{}", letter((slot + pin + 3) & 3))
}

fn lines_q35() -> Aml {
    let to = |slot: u8, pin: u8| match slot {
        0..=23 => letter(4 + ((slot + pin) & 3)),
        24 | 30 => letter(4 + pin),
        _ => letter(pin),
    };
    let fixed = (0..8u8).map(|n| {
        let line = || resources([interrupt(SHARED, &[16 + u32::from(n)])]);
        device(
            &format!("GSI{}", letter(n)),
            [
                name("_HID", eisa("PNP0C0F")),
                name("_UID", int(0x10 + u64::from(n))),
                name("_PRS", line()),
                name("_CRS", line()),
                method("_DIS", 0, false, []),
                method("_SRS", 1, false, []),
            ],
        )
    });
    let links = (0..8u8).map(|n| link(&format!("LNK{}", letter(n)), n, &format!("PRQ{}", letter(n))));
    all([
        name("PICF", int(0)),
        method("_PIC", 1, false, [store(arg(0), path("PICF"))]),
        scope(
            "_SB",
            [
                scope(
                    "PCI0",
                    [
                        name("PRTP", pci::lines(|slot, pin| format!("LNK{}", to(slot, pin)))),
                        name("PRTA", pci::lines(|slot, pin| format!("GSI{}", to(slot, pin)))),
                        method("_PRT", 0, false, [if_(equal(path("PICF"), int(0)), [ret(path("PRTP"))]), else_([ret(path("PRTA"))])]),
                    ],
                ),
                link_methods(store(and(arg(0), int(0xf), nowhere()), path("PRRI"))),
                all(links),
                all(fixed),
            ],
        ),
    ])
}

// The south bridge.

fn south(pc: &Pc, isa: &[Isa]) -> Aml {
    let registers = match pc.kind {
        Kind::Q35 => all([
            region("PIRQ", In::PciConfig, int(0x60), int(0xc)),
            scope(
                "\\_SB",
                [field(
                    "PCI0.SF8.PIRQ",
                    Wide::Byte,
                    false,
                    Others::Kept,
                    &[("PRQA", 8), ("PRQB", 8), ("PRQC", 8), ("PRQD", 8), ("", 32), ("PRQE", 8), ("PRQF", 8), ("PRQG", 8), ("PRQH", 8)],
                )],
            ),
        ]),
        Kind::I440fx => all([
            region("P40C", In::PciConfig, int(0x60), int(4)),
            scope("\\_SB", [field("PCI0.S08.P40C", Wide::Byte, false, Others::Kept, &[("PRQ0", 8), ("PRQ1", 8), ("PRQ2", 8), ("PRQ3", 8)])]),
        ]),
    };
    all([registers, all(isa.iter().rev().map(|d| of_isa(d, pc.tpm)))])
}

pub(crate) fn of_isa(d: &Isa, tpm: Option<Tpm>) -> Aml {
    let on = || name("_STA", int(0xf));
    let used = |r: &[Aml]| name("_CRS", resources(r.iter().cloned()));
    let kind = |id: &str| name("_HID", eisa(id));
    let numbered = |at: &str, id: &str, n: u8, port: u16, align: u8, line: u8| {
        device(&format!("{at}{n}"), [kind(id), name("_UID", int(n.into())), on(), used(&[io(port, port, align, 8), irq(&[line])])])
    };
    match d {
        Isa::Clock => device("RTC", [kind("PNP0B00"), used(&[io(0x70, 0x70, 1, 8), irq(&[8])])]),
        Isa::Keyboard => all([
            device("KBD", [kind("PNP0303"), on(), used(&[io(0x60, 0x60, 1, 1), io(0x64, 0x64, 1, 1), irq(&[1])])]),
            device("MOU", [kind("PNP0F13"), on(), used(&[irq(&[12])])]),
        ]),
        Isa::Serial { number, port, irq } => numbered("COM", "PNP0501", *number, *port, 0, *irq),
        Isa::Parallel { number, port, irq } => numbered("LPT", "PNP0400", *number, *port, 8, *irq),
        Isa::Floppy(drives) => floppy(drives),
        Isa::Panic { port } => device(
            "PEVT",
            [
                name("_HID", text("QEMU0001")),
                used(&[io(*port, *port, 1, 1)]),
                region("PEOR", In::Ports, int((*port).into()), int(1)),
                field("PEOR", Wide::Byte, false, Others::Kept, &[("PEPT", 8)]),
                on(),
                method("RDPT", 0, false, [store(path("PEPT"), local(0)), ret(local(0))]),
                method("WRPT", 1, false, [store(arg(0), path("PEPT"))]),
            ],
        ),
        Isa::Tpm => tpm.map(tpm::device_of).unwrap_or_default(),
        Isa::Ipmi { how, port, irq: line } => {
            let (what, kind, len) = match how {
                Ipmi::Kcs => ("ipmi_kcs", 1, 2),
                Ipmi::Bt => ("ipmi_bt", 3, 3),
            };
            ipmi(what, kind, all([io(*port, port.saturating_add(u16::from(len) - 1), 1, len), line.map(|n| irq(&[n])).unwrap_or_default()]))
        }
        Isa::Smc { port, irq: line } => device("SMC", [kind("APP0001"), name("_STA", int(0xb)), used(&[io(*port, *port, 1, 0x20), irq(&[*line])])]),
    }
}

/// `kind` as `_IFT` has it. The version of IPMI is 2.0.
fn ipmi(what: &str, kind: u64, used: Aml) -> Aml {
    device(
        "MI1",
        [
            name("_HID", eisa("IPI0001")),
            name("_STR", text(what)),
            name("_UID", int(1)),
            name("_CRS", resources([used])),
            name("_IFT", int(kind)),
            name("_SRV", int(0x200)),
        ],
    )
}
pub(crate) fn ipmi_smbus(at: u16) -> Aml {
    const HZ: u32 = 100_000;
    ipmi("ipmi_smbus", 4, i2c("^", at, HZ))
}

fn floppy(drives: &[Option<Drive>; 2]) -> Aml {
    let each = drives.iter().enumerate().filter_map(|(n, d)| d.map(|d| (n as u64, d))).map(|(n, d)| {
        // The last cylinder, the sectors of a track, and the last head: the most that each kind reads, over what a normal disk has.
        let (cylinder, sectors) = match d {
            Drive::K1200 => (82, 20),
            Drive::K1440 => (82, 24),
            Drive::K2880 => (79, 48),
        };
        let shape = [n, d as u64, cylinder, sectors, 1, 0xaf, 2, 0x25, 2, 0x12, 0x1b, 0xff, 0x6c, 0xf6, 0xf, 8];
        device(if n == 0 { "FLPA" } else { "FLPB" }, [name("_ADR", int(n)), name("_FDI", package(shape.map(int)))])
    });
    // Which of four drives there are, and that there is no tape.
    let mut there = [0u8; 20];
    (0..2).for_each(|n| there[4 * n] = u8::from(drives[n].is_some()));
    there[16] = 2;
    device(
        "FDC0",
        [
            name("_HID", eisa("PNP0700")),
            name("_CRS", resources([io(0x3f2, 0x3f2, 0, 4), io(0x3f7, 0x3f7, 0, 1), irq(&[6]), dma(&[2], 0)])),
            all(each),
            name("_FDE", buffer(&there)),
        ],
    )
}
