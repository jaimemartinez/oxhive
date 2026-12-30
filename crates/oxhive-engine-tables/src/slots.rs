// Spec: docs/engine-specs/acpi-tables.md
//! How memory is plugged, in the DSDT: `MHPD` has the registers, and `\_SB.MHPC` a device for each place.

use crate::aml::*;

fn alone(inside: impl IntoIterator<Item = Aml>) -> Aml {
    all([acquire("MLCK", 0xffff), all(inside), release("MLCK")])
}
fn choose() -> Aml {
    store(to_integer(arg(0), nowhere()), path("MSEL"))
}
fn put(from: &str, to: &str) -> Aml {
    store(path(from), path(to))
}

const LEN: u8 = 0x18;

/// In a PC, by ports and with an event of the old ones.
pub(crate) fn plugging(count: u8) -> Aml {
    const PORT: u16 = 0xa00;
    let places = places(count, "\\_SB.PCI0.MHPD", io(PORT, PORT, 0, LEN), In::Ports, PORT.into());
    all([places, method("\\_GPE._E03", 0, false, [path(LOOK)])])
}
/// By memory; who calls [`LOOK`] is the device of the events.
pub(crate) fn plugging_in_memory(count: u8, at: u32) -> Aml {
    places(count, "\\_SB.MHPD", memory32(at, LEN.into(), true), In::Memory, at)
}
/// The method that looks for what has changed.
pub(crate) const LOOK: &str = "\\_SB.MHPC.MSCN";

fn places(count: u8, registers_at: &str, used: Aml, place_of: In, at: u32) -> Aml {
    let block = &format!("{registers_at}.HPMR");
    let registers = device(
        registers_at,
        [
            name("_HID", text("PNP0A06")),
            name("_UID", text("Memory hotplug resources")),
            name("_CRS", resources([used])),
            region("HPMR", place_of, int(at.into()), int(LEN.into())),
        ],
    );
    let none = || equal(path("MDNR"), int(0));
    let told = |mark: &str, what: u64| if_(equal(path(mark), int(1)), [call("MTFY", [local(0), int(what)]), store(int(1), path(mark))]);
    let look = method(
        "MSCN",
        0,
        false,
        [
            if_(none(), [ret(int(0))]),
            store(int(0), local(0)),
            alone([while_(
                less(local(0), path("MDNR")),
                [store(local(0), path("MSEL")), told("MINS", 1), else_([told("MRMV", 3)]), add(local(0), int(1), local(0))],
            )]),
            ret(int(1)),
        ],
    );
    let state = method("MRST", 1, false, [store(int(0), local(0)), alone([choose(), if_(equal(path("MES"), int(1)), [store(int(0xf), local(0))])]), ret(local(0))]);
    let part = |of: &str, at: u64, new: &str| create_dword_field(path(of), int(at), new);
    let ram = Range::Memory { kept: true, written: true };
    // The end is the start and the length less one, in two halves of 32 bits: the arithmetic of the old tables has no more.
    let place = method(
        "MCRS",
        1,
        true,
        [
            acquire("MLCK", 0xffff),
            choose(),
            name("MR64", resources([range64(ram, 0, u64::MAX - 1)])),
            part("MR64", 0xe, "MINL"),
            part("MR64", 0x12, "MINH"),
            part("MR64", 0x26, "LENL"),
            part("MR64", 0x2a, "LENH"),
            part("MR64", 0x16, "MAXL"),
            part("MR64", 0x1a, "MAXH"),
            put("MRBH", "MINH"),
            put("MRBL", "MINL"),
            put("MRLH", "LENH"),
            put("MRLL", "LENL"),
            add(path("MINL"), path("LENL"), path("MAXL")),
            add(path("MINH"), path("LENH"), path("MAXH")),
            if_(less(path("MAXL"), path("MINL")), [add(path("MAXH"), int(1), path("MAXH"))]),
            if_(less(path("MAXL"), int(1)), [subtract(path("MAXH"), int(1), path("MAXH"))]),
            subtract(path("MAXL"), int(1), path("MAXL")),
            if_(
                equal(path("MAXH"), int(0)),
                [
                    name("MR32", resources([range32(ram, 0, u32::MAX - 1)])),
                    part("MR32", 0xa, "MIN"),
                    part("MR32", 0xe, "MAX"),
                    part("MR32", 0x16, "LEN"),
                    put("MINL", "MIN"),
                    put("MAXL", "MAX"),
                    put("LENL", "LEN"),
                    release("MLCK"),
                    ret(path("MR32")),
                ],
            ),
            release("MLCK"),
            ret(path("MR64")),
        ],
    );
    let node = method("MPXM", 1, false, [alone([choose(), store(path("MPX"), local(0))]), ret(local(0))]);
    let answer = method("MOST", 4, false, [alone([choose(), store(arg(1), path("MOEV")), store(arg(2), path("MOSC"))])]);
    let eject = method("MEJ0", 2, false, [alone([choose(), store(int(1), path("MEJ"))])]);
    let name_of = |n: u8| format!("MP{n:02X}");
    let each = (0..count).map(|n| {
        let mine = |what: &str| ret(call(what, [path("_UID")]));
        device(
            &name_of(n),
            [
                name("_UID", text(&format!("0x{n:02X}"))),
                name("_HID", eisa("PNP0C80")),
                method("_CRS", 0, false, [mine("MCRS")]),
                method("_STA", 0, false, [mine("MRST")]),
                method("_PXM", 0, false, [mine("MPXM")]),
                method("_OST", 3, false, [call("MOST", [path("_UID"), arg(0), arg(1), arg(2)])]),
                method("_EJ0", 1, false, [call("MEJ0", [path("_UID"), arg(0)])]),
            ],
        )
    });
    let tell_one = method("MTFY", 2, false, (0..count).map(|n| if_(equal(arg(0), int(n.into())), [notify(path(&name_of(n)), arg(1))])));
    let places = device(
        "\\_SB.MHPC",
        [
            name("_HID", text("PNP0A06")),
            name("_UID", text("DIMM devices")),
            name("MDNR", int(count.into())),
            field(block, Wide::Dword, false, Others::Kept, &[("MRBL", 32), ("MRBH", 32), ("MRLL", 32), ("MRLH", 32), ("MPX", 32)]),
            field(block, Wide::Byte, false, Others::Zeros, &[("", 160), ("MES", 1), ("MINS", 1), ("MRMV", 1), ("MEJ", 1)]),
            field(block, Wide::Dword, false, Others::Kept, &[("MSEL", 32), ("MOEV", 32), ("MOSC", 32)]),
            method("_STA", 0, false, [if_(none(), [ret(int(0))]), ret(int(0xb))]),
            mutex("MLCK", 0),
            look,
            state,
            place,
            node,
            answer,
            eject,
            all(each),
            tell_one,
        ],
    );
    all([registers, places])
}
