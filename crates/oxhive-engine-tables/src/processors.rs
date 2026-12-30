// Spec: docs/engine-specs/acpi-tables.md
//! How processors are plugged and taken out, in the DSDT: `PRES` has the registers, and `\_SB.CPUS` a device for each processor that there may be.

use crate::aml::*;
use crate::machine::*;

/// At the most this many are looked at in one go: a package has no room for more.
const ROUND: u8 = 255;

/// One that there may be.
pub(crate) struct One {
    /// What MADT says of it, as if it was on.
    pub told: Vec<u8>,
    pub node: Option<u32>,
    /// It is said as those of before: an object of its own, and not a device.
    pub old: bool,
}
/// The registers with which they are plugged, and which there may be.
pub(crate) struct Plugs<'a> {
    /// Who has the device of the registers in it.
    pub of: &'a str,
    pub place: In,
    pub at: u32,
    /// The firmware is told by a port when something changes.
    pub smi: bool,
    pub all: Vec<One>,
}
/// The method that looks for what has changed.
pub(crate) const LOOK: &str = "\\_SB.CPUS.CSCN";
const LEN: u8 = 12;
fn name_of(n: usize) -> String {
    format!("C{n:03X}")
}

/// In a PC, by ports and with an event of the old ones.
pub(crate) fn plugging(pc: &Pc) -> Aml {
    let at = if pc.kind == Kind::Q35 { 0xcd8 } else { 0xaf00 };
    let nodes = !pc.nodes.is_empty();
    // Here always as if it was on: it is read when it has just been plugged.
    let one = |(n, p): (usize, &Processor)| One { told: local_apic(n, p.apic, true), node: nodes.then_some(p.node), old: p.apic < 255 };
    let plugs = Plugs { of: "\\_SB.PCI0", place: In::Ports, at, smi: pc.processor_smi, all: pc.processors.iter().enumerate().map(one).collect() };
    all([places(&plugs), method("\\_GPE._E02", 0, false, [path(LOOK)])])
}

/// The registers and a device for each one.
pub(crate) fn places(p: &Plugs) -> Aml {
    let registers_at = format!("{}.PRES", p.of);
    let reg = |name: &str| path(&format!("{registers_at}.{name}"));
    let lock = format!("{registers_at}.CPLK");
    // `inside`, while nobody else uses the registers.
    let alone = |inside: Vec<Aml>| all([acquire(&lock, 0xffff), all(inside), release(&lock)]);
    let used = match p.place {
        In::Memory => memory32(p.at, LEN.into(), true),
        _ => io(p.at as u16, p.at as u16, 1, LEN),
    };
    let nothing = nowhere;
    let tell = || store(int(4), path("\\_SB.PCI0.SMI0.SMIC"));
    let registers = device(
        &registers_at,
        [
            name("_HID", eisa("PNP0A06")),
            name("_UID", text("CPU Hotplug resources")),
            mutex("CPLK", 0),
            name("_CRS", resources([used])),
            region("PRST", p.place, int(p.at.into()), int(LEN.into())),
            field("PRST", Wide::Byte, false, Others::Zeros, &[("", 32), ("CPEN", 1), ("CINS", 1), ("CRMV", 1), ("CEJ0", 1), ("CEJF", 1), ("", 3), ("CCMD", 8)]),
            field("PRST", Wide::Dword, false, Others::Kept, &[("CSEL", 32), ("", 32), ("CDAT", 32)]),
            method("_INI", 0, true, [store(int(0), path("CSEL"))]),
        ],
    );
    let state = method(
        "CSTA",
        1,
        true,
        [
            alone(vec![store(arg(0), reg("CSEL")), store(int(0), local(0)), if_(equal(reg("CPEN"), int(1)), [store(int(0xf), local(0))])]),
            ret(local(0)),
        ],
    );
    let out = if p.smi { all([store(int(1), reg("CEJF")), tell()]) } else { store(int(1), reg("CEJ0")) };
    let eject = method("CEJ0", 1, true, [alone(vec![store(arg(0), reg("CSEL")), out])]);
    // One that has something to say goes to a list, and is looked for again from the next one.
    let noted = |mark: &str, list: &str, count: u8| {
        if_(equal(reg(mark), int(1)), [store(local(3), index(path(list), local(count), nothing())), increment(local(count)), store(int(1), local(0))])
    };
    let told = |list: &str, count: u8, what: u64, mark: &str| {
        all([
            store(int(0), local(2)),
            while_(
                less(local(2), local(count)),
                [
                    store(deref(index(path(list), local(2), nothing())), local(3)),
                    call("CTFY", [local(3), int(what)]),
                    when(mark == "CINS", || store(local(3), debug())),
                    store(local(3), reg("CSEL")),
                    store(int(1), reg(mark)),
                    increment(local(2)),
                ],
            ),
        ])
    };
    let full = or_else(equal(local(1), int(ROUND.into())), equal(local(5), int(ROUND.into())));
    let look = method(
        "CSCN",
        0,
        true,
        [alone(vec![
            name("CNEW", package_of(ROUND.into(), [])),
            name("CEJL", package_of(ROUND.into(), [])),
            store(int(0), local(3)),
            store(int(1), local(4)),
            while_(
                equal(local(4), int(1)),
                [
                    store(int(0), local(4)),
                    store(int(1), local(0)),
                    store(int(0), local(1)),
                    store(int(0), local(5)),
                    while_(
                        and_also(equal(local(0), int(1)), less(local(3), int(p.all.len() as u64))),
                        [
                            store(int(0), local(0)),
                            store(local(3), reg("CSEL")),
                            store(int(0), reg("CCMD")),
                            if_(less(reg("CDAT"), local(3)), [break_()]),
                            if_(full, [store(int(1), local(4)), break_()]),
                            store(reg("CDAT"), local(3)),
                            noted("CINS", "CNEW", 1),
                            noted("CRMV", "CEJL", 5),
                            increment(local(3)),
                        ],
                    ),
                    when(p.smi, || if_(greater(local(1), int(0)), [tell()])),
                    told("CNEW", 1, 1, "CINS"),
                    told("CEJL", 5, 3, "CRMV"),
                ],
            ),
        ])],
    );
    let answer = method(
        "COST",
        4,
        true,
        [alone(vec![
            store(arg(0), reg("CSEL")),
            store(int(1), reg("CCMD")),
            store(arg(1), reg("CDAT")),
            store(int(2), reg("CCMD")),
            store(arg(2), reg("CDAT")),
        ])],
    );
    let tell_one = method("CTFY", 2, false, (0..p.all.len()).map(|n| if_(equal(arg(0), int(n as u64)), [notify(path(&name_of(n)), arg(1))])));
    let each = p.all.iter().enumerate().map(|(n, p)| one(n, p));
    let container = device("\\_SB.CPUS", [name("_HID", text("ACPI0010")), name("_CID", eisa("PNP0A05")), tell_one, state, eject, look, answer, all(each)]);
    scope("_SB", [registers, container])
}

fn one(n: usize, p: &One) -> Aml {
    let number = || int(n as u64);
    let inside = all([
        method("_STA", 0, true, [ret(call("CSTA", [number()]))]),
        name("_MAT", buffer(&p.told)),
        // The one that starts the machine cannot be taken out.
        when(n > 0, || method("_EJ0", 1, false, [call("CEJ0", [number()])])),
        method("_OST", 3, true, [call("COST", [number(), arg(0), arg(1), arg(2)])]),
        p.node.map_or(Vec::new(), |node| name("_PXM", int(node.into()))),
    ]);
    if p.old { processor(&name_of(n), n as u8, 0, 0, [inside]) } else { device(&name_of(n), [name("_HID", text("ACPI0007")), name("_UID", number()), inside]) }
}

/// How the MADT speaks of the processor `n`: with one byte up to 254, and from there on as x2APIC.
pub(crate) fn local_apic(n: usize, apic: u32, present: bool) -> Vec<u8> {
    let mark = u32::from(present).to_le_bytes();
    match u8::try_from(apic) {
        Ok(id) if id < 255 => [&[0, 8, n as u8, id][..], &mark].concat(),
        _ => [&[9, 16, 0, 0][..], &apic.to_le_bytes(), &mark, &(n as u32).to_le_bytes()].concat(),
    }
}
