// Spec: docs/engine-specs/acpi-tables.md
//! How processors are plugged and taken out, in the DSDT: `\_SB.PCI0.PRES` has the registers, and `\_SB.CPUS` a device for each processor that there may be.

use crate::aml::*;
use crate::machine::*;

/// At the most this many are looked at in one go: a package has no room for more.
const ROUND: u8 = 255;

fn reg(name: &str) -> Aml {
    path(&format!("\\_SB.PCI0.PRES.{name}"))
}
/// `inside`, while nobody else uses the registers.
fn alone(inside: impl IntoIterator<Item = Aml>) -> Aml {
    all([acquire("\\_SB.PCI0.PRES.CPLK", 0xffff), all(inside), release("\\_SB.PCI0.PRES.CPLK")])
}
fn name_of(n: usize) -> String {
    format!("C{n:03X}")
}

pub(crate) fn plugging(pc: &Pc) -> Aml {
    let at = if pc.kind == Kind::Q35 { 0xcd8 } else { 0xaf00 };
    let nothing = nowhere;
    let tell = || store(int(4), path("\\_SB.PCI0.SMI0.SMIC"));
    let registers = device(
        "\\_SB.PCI0.PRES",
        [
            name("_HID", eisa("PNP0A06")),
            name("_UID", text("CPU Hotplug resources")),
            mutex("CPLK", 0),
            name("_CRS", resources([io(at, at, 1, 12)])),
            region("PRST", In::Ports, int(at.into()), int(12)),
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
            alone([store(arg(0), reg("CSEL")), store(int(0), local(0)), if_(equal(reg("CPEN"), int(1)), [store(int(0xf), local(0))])]),
            ret(local(0)),
        ],
    );
    let out = if pc.processor_smi { all([store(int(1), reg("CEJF")), tell()]) } else { store(int(1), reg("CEJ0")) };
    let eject = method("CEJ0", 1, true, [alone([store(arg(0), reg("CSEL")), out])]);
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
        [alone([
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
                        and_also(equal(local(0), int(1)), less(local(3), int(pc.processors.len() as u64))),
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
                    when(pc.processor_smi, || if_(greater(local(1), int(0)), [tell()])),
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
        [alone([
            store(arg(0), reg("CSEL")),
            store(int(1), reg("CCMD")),
            store(arg(1), reg("CDAT")),
            store(int(2), reg("CCMD")),
            store(arg(2), reg("CDAT")),
        ])],
    );
    let tell_one = method("CTFY", 2, false, (0..pc.processors.len()).map(|n| if_(equal(arg(0), int(n as u64)), [notify(path(&name_of(n)), arg(1))])));
    let each = pc.processors.iter().enumerate().map(|(n, p)| one(pc, n, p));
    let container = device("\\_SB.CPUS", [name("_HID", text("ACPI0010")), name("_CID", eisa("PNP0A05")), tell_one, state, eject, look, answer, all(each)]);
    all([scope("_SB", [registers, container]), method("\\_GPE._E02", 0, false, [path("\\_SB.CPUS.CSCN")])])
}

fn one(pc: &Pc, n: usize, p: &Processor) -> Aml {
    let number = || int(n as u64);
    let nodes = !pc.nodes.is_empty();
    let inside = all([
        method("_STA", 0, true, [ret(call("CSTA", [number()]))]),
        // Here always as if it was on: it is read when it has just been plugged.
        name("_MAT", buffer(&local_apic(n, p.apic, true))),
        // The one that starts the machine cannot be taken out.
        when(n > 0, || method("_EJ0", 1, false, [call("CEJ0", [number()])])),
        method("_OST", 3, true, [call("COST", [number(), arg(0), arg(1), arg(2)])]),
        when(nodes, || name("_PXM", int(p.node.into()))),
    ]);
    match u8::try_from(p.apic) {
        Ok(id) if id < 255 => processor(&name_of(n), n as u8, 0, 0, [inside]),
        _ => device(&name_of(n), [name("_HID", text("ACPI0007")), name("_UID", number()), inside]),
    }
}

/// How the MADT speaks of the processor `n`: with one byte up to 254, and from there on as x2APIC.
pub(crate) fn local_apic(n: usize, apic: u32, present: bool) -> Vec<u8> {
    let mark = u32::from(present).to_le_bytes();
    match u8::try_from(apic) {
        Ok(id) if id < 255 => [&[0, 8, n as u8, id][..], &mark].concat(),
        _ => [&[9, 16, 0, 0][..], &apic.to_le_bytes(), &mark, &(n as u32).to_le_bytes()].concat(),
    }
}
