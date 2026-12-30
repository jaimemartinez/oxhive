// Spec: docs/engine-specs/arm-virt.md
// Spec: docs/engine-specs/microvm.md
//! What the machines without the old parts of a PC have in common in their DSDT: roots of PCI Express with fixed lines, and virtio without PCI.

use crate::aml::{self, Aml, Line, Range};
use crate::machine::{Root, Span};

const BY_LEVEL: Line = Line { uses: true, edge: false, low: false, shared: false };

/// The root that the machine has.
pub(crate) struct Host {
    pub config: Span,
    pub last_bus: u8,
    pub low: Span,
    /// The first of its ports, and where port 0 is, or would be, in the memory.
    pub ports: Option<(u32, u32)>,
    pub high: Option<Span>,
    /// The first of its four lines.
    pub line: u32,
}

/// What a device uses: its registers, and its line if it has one.
pub(crate) fn used(at: u32, len: u32, line: Option<u32>) -> Aml {
    use aml::*;
    name("_CRS", resources([memory32(at, len, true), line.map_or(Vec::new(), |n| interrupt(BY_LEVEL, &[n]))]))
}
pub(crate) fn virtio(n: u32, at: u32, len: u32, line: u32) -> Aml {
    use aml::*;
    device(&format!("VR{n:02}"), [name("_HID", text("LNRO0005")), name("_UID", int(n.into())), name("_CCA", int(1)), used(at, len, Some(line))])
}
/// The device of the events of a machine without the old ones: a register says what has happened, a bit for each thing, and `what` is done with each one.
pub(crate) fn events(name_of: &str, at: u32, line: u32, what: Vec<(u64, Aml)>) -> Aml {
    use aml::*;
    let pulse = Line { uses: true, edge: true, low: false, shared: false };
    let each = what.into_iter().map(|(bit, then)| if_(equal(and(local(0), int(bit), nowhere()), int(bit)), [then]));
    device(
        name_of,
        [
            name("_HID", text("ACPI0013")),
            name("_UID", text("GED")),
            name("_CRS", resources([interrupt(pulse, &[line])])),
            region("EREG", In::Memory, int(at.into()), int(4)),
            field("EREG", Wide::Dword, false, Others::Zeros, &[("ESEL", 32)]),
            method("_EVT", 1, true, [store(path("ESEL"), local(0)), all(each)]),
        ],
    )
}
/// The button to turn the machine off: what it does when it is pressed, and itself.
pub(crate) const BUTTON: u64 = 2;
pub(crate) fn pressed() -> Aml {
    aml::notify(aml::path("PWRB"), aml::int(0x80))
}
pub(crate) fn button() -> Aml {
    use aml::*;
    device("PWRB", [name("_HID", text("PNP0C0C")), name("_UID", int(0))])
}
/// All the roots; that of the machine, the last.
pub(crate) fn roots(h: &Host, others: &[Root]) -> Aml {
    aml::all(others.iter().map(|r| another_root(r, h.line)).chain([root(h, others)]))
}

/// Text as `_STR` wants it, of 16 bits.
pub(crate) fn wide(s: &str) -> Aml {
    aml::buffer(&s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>())
}

/// The four links of a root, and which of them each pin of each device goes to. Nobody can change them.
fn links(bus: u8, first: u32) -> (Aml, Aml) {
    use aml::*;
    let link = |n: u8| format!("L{bus:02X}{n}");
    let all_links = all((0..4u8).map(|n| {
        let line = || resources([interrupt(BY_LEVEL, &[first + u32::from(n)])]);
        device(&link(n), [name("_HID", text("PNP0C0F")), name("_UID", int(n.into())), name("_PRS", line()), name("_CRS", line()), method("_SRS", 1, false, [])])
    }));
    let table = (0..128u8).map(|n| {
        let (slot, pin) = (n >> 2, n & 3);
        package([int(u64::from(slot) << 16 | 0xffff), int(pin.into()), path(&link((slot + pin) % 4)), int(0)])
    });
    (all_links, name("_PRT", var_package(int(128), table)))
}

/// `_OSC`, that lets the guest manage the five things, and `_DSM`, that has nothing.
fn methods() -> Aml {
    use aml::*;
    let mark = |bit| or(path("CDW1"), int(bit), path("CDW1"));
    let nothing = || ret(buffer(&[0]));
    all([
        name("SUPP", int(0)),
        name("CTRL", int(0)),
        method(
            "_OSC",
            4,
            false,
            [
                create_dword_field(arg(3), int(0), "CDW1"),
                if_(
                    equal(arg(0), uuid("33db4d5b-1ff7-401c-9657-7441c03dd766")),
                    [
                        create_dword_field(arg(3), int(4), "CDW2"),
                        create_dword_field(arg(3), int(8), "CDW3"),
                        store(path("CDW2"), path("SUPP")),
                        store(path("CDW3"), path("CTRL")),
                        and(path("CTRL"), int(0x1f), path("CTRL")),
                        if_(not_(equal(arg(1), int(1))), [mark(8)]),
                        if_(not_(equal(path("CDW3"), path("CTRL"))), [mark(0x10)]),
                        store(path("CTRL"), path("CDW3")),
                        ret(arg(3)),
                    ],
                ),
                else_([mark(4), ret(arg(3))]),
            ],
        ),
        method("_DSM", 4, false, [if_(equal(arg(0), uuid("e5c937d0-3553-4d7a-9117-ea4d19c3434d")), [if_(equal(arg(2), int(0)), [nothing()])]), nothing()]),
    ])
}
const MEMORY: Range = Range::Memory { kept: false, written: true };

fn root(h: &Host, others: &[Root]) -> Aml {
    use aml::*;
    let (links, table) = links(0, h.line);
    // What the other roots have is not of this one.
    let less = |all: Span, taken: Vec<Span>| taken.iter().fold(vec![all], |left, t| left.into_iter().flat_map(|s| s.without(*t)).collect());
    // The buses from the first of another root on are not of this one.
    let last_bus = others.iter().map(|r| r.buses.0.saturating_sub(1)).fold(h.last_bus, u8::min);
    let low: Vec<Span> = less(h.low, others.iter().flat_map(|r| r.low.iter().copied()).collect());
    let high = h.high.map_or(Vec::new(), |s| less(s, others.iter().flat_map(|r| r.high.iter().copied()).collect()));
    let windows = [
        range16(Range::Bus, 0, last_bus.into()),
        low.iter().flat_map(|s| range32(MEMORY, s.first as u32, s.last as u32)).collect(),
        h.ports.map_or(Vec::new(), |(first, at)| ports_in_memory(first, 0xffff, at)),
        high.iter().flat_map(|s| range64(MEMORY, s.first, s.last)).collect::<Aml>(),
    ];
    let own = device("RES0", [name("_HID", text("PNP0C02")), name("_CRS", resources([range64(MEMORY, h.config.first, h.config.last)]))]);
    let head = ["_SEG", "_BBN", "_UID"].map(|n| name(n, int(0)));
    all([
        links,
        device(
            "PCI0",
            [
                name("_HID", text("PNP0A08")),
                name("_CID", text("PNP0A03")),
                all(head),
                name("_STR", wide("PCIe 0 Device")),
                name("_CCA", int(1)),
                table,
                method("_CBA", 0, false, [ret(int(h.config.first))]),
                name("_CRS", resources(windows)),
                methods(),
                own,
            ],
        ),
    ])
}

/// What is behind a root that is not that of the machine, and which are its buses.
pub(crate) fn behind(r: &Root) -> Aml {
    use aml::*;
    resources([
        joined(&r.ports).iter().flat_map(|s| range32(Range::Ports, s.first as u32, s.last as u32)).collect::<Aml>(),
        joined(&r.low).iter().flat_map(|s| range32(MEMORY, s.first as u32, s.last as u32)).collect(),
        joined(&r.high).iter().flat_map(|s| range64(MEMORY, s.first, s.last)).collect(),
        range16(Range::Bus, r.buses.0.into(), r.buses.1.into()),
    ])
}
/// In order, and those that touch each other in one.
fn joined(spans: &[Span]) -> Vec<Span> {
    let mut all = spans.to_vec();
    all.sort_unstable_by_key(|s| s.first);
    let mut out: Vec<Span> = Vec::new();
    for s in all {
        match out.last_mut() {
            Some(before) if s.first <= before.last.saturating_add(1) => before.last = before.last.max(s.last),
            _ => out.push(s),
        }
    }
    out
}

fn another_root(r: &Root, line: u32) -> Aml {
    use aml::*;
    let bus = r.buses.0;
    let (links, table) = links(bus, line);
    let number = || int(bus.into());
    all([
        links,
        device(
            &format!("PC{bus:02X}"),
            [
                name("_HID", text("PNP0A08")),
                name("_CID", text("PNP0A03")),
                name("_BBN", number()),
                name("_UID", number()),
                name("_STR", wide("pxb Device")),
                name("_CCA", int(1)),
                r.node.map_or(Vec::new(), |n| name("_PXM", int(n.into()))),
                table,
                name("_CRS", behind(r)),
                methods(),
            ],
        ),
    ])
}
