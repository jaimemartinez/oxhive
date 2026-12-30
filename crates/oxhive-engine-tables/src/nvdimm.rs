// Spec: docs/engine-specs/nvdimm.md
// Public: ACPI 6.3, 5.2.25, 6.5.10 and 9.19; QEMU, docs/specs/acpi_nvdimm.rst
//! Persistent memory: `NFIT`, that says which there is, and the `SSDT` with which the guest asks for the rest.

use crate::aml::*;
use crate::machine::{Flush, Nvdimms};
use crate::tables::Writer;

const PAGE: &str = "etc/acpi/nvdimm-mem";
const PAGE_LEN: usize = 0x1000;
/// Who is asked for something by the methods of the root device itself, and not by the guest.
const INTERNAL: u64 = 0x1_0000;
/// Of the root device, of its internal orders, and of each module.
const OF_ROOT: &str = "2f10e7a4-9e91-11e4-89d3-123b93f75cba";
const OF_INTERNAL: &str = "648b9cf2-cda1-4312-8ad9-49c4af32bd62";
const OF_MODULE: &str = "4309ac30-0d11-11e4-9191-0800200c9a66";

/// Both tables. `place` is where the address of the page is written.
pub(crate) fn tables(w: &mut Writer, n: &Nvdimms, place: In, at: u32) {
    if n.slots == 0 {
        return;
    }
    w.files.extra(PAGE, vec![0; PAGE_LEN], PAGE_LEN as u32);
    let body = ssdt(n.slots, place, at);
    let last = 36 + body.len() as u32 - 4;
    let at = w.table(b"SSDT", 1, b"NVDIMM\0\0", &body, |files, at| files.point(at + last, 4, PAGE));
    w.list.push(at);
    if !n.modules.is_empty() {
        w.plain(b"NFIT", 1, &nfit(n));
    }
}

fn nfit(n: &Nvdimms) -> Vec<u8> {
    const KEPT_WRITTEN_BACK: u64 = 0x8008;
    let mut b = vec![0; 4];
    for m in &n.modules {
        let handle = u32::from(m.slot) + 1;
        let (range, control) = ((handle * 2) as u16, (handle * 2 + 1) as u16);
        // Where it is.
        b.extend([&[0, 0, 56, 0][..], &range.to_le_bytes(), &[3, 0, 0, 0, 0, 0], &m.node.to_le_bytes(), &uuid_bytes("66f0d379-b4f3-4074-ac43-0d3318b78cdb")].concat());
        b.extend([m.place.first, m.place.len(), KEPT_WRITTEN_BACK].iter().flat_map(|n| n.to_le_bytes()));
        // Which module gives it: all of it, from its start, without sharing.
        b.extend([&[1, 0, 48, 0][..], &handle.to_le_bytes(), &[0; 4], &range.to_le_bytes(), &control.to_le_bytes(), &m.place.len().to_le_bytes(), &[0; 18]].concat());
        b.extend([1, 0, u8::from(m.unarmed) << 3, 0, 0, 0]);
        // What the module is.
        b.extend([&[4, 0, 80, 0][..], &control.to_le_bytes(), &[0x86, 0x80, 1, 0, 1, 0], &[0; 12]].concat());
        b.extend([&(0x12_3456 + u32::from(m.slot)).to_le_bytes()[..], &[1, 3], &[0; 50]].concat());
    }
    let flushed = match n.flushed {
        None => return b,
        Some(Flush::Memory) => 2,
        Some(Flush::Processor) => 3,
    };
    b.extend([7, 0, 16, 0, 1, 0, 0, 0, flushed, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn ssdt(slots: u8, place: In, at: u32) -> Aml {
    all([
        scope(
            "\\_SB",
            [device(
                "NVDR",
                [
                    name("_HID", text("ACPI0012")),
                    ask(place, at),
                    method("_DSM", 4, false, [ret(asked(0))]),
                    name("RSTA", int(0)),
                    read_part(),
                    read_all(),
                    all((0..slots).map(module)),
                ],
            )],
        ),
        // The firmware puts here the address of the page. It has to be the last of the table.
        name("MEMA", dword(0)),
    ])
}
fn asked(who: u64) -> Aml {
    call("NCAL", [arg(0), arg(1), arg(2), arg(3), int(who)])
}
fn order(id: &str, function: u64, with: Aml, who: u64) -> Aml {
    call("NCAL", [uuid(id), int(1), int(function), with, int(who)])
}

/// `NCAL`: puts a question in the page, writes the address of the page in the port, and gives what is then in the page.
fn ask(place: In, at: u32) -> Aml {
    let page = || local(6);
    let bytes = |b: &[u8]| ret(buffer(b));
    let known = |id: &str| store(uuid(id), local(0));
    method(
        "NCAL",
        5,
        true,
        [
            store(path("MEMA"), page()),
            region("NPIO", place, int(at.into()), int(4)),
            region("NRAM", In::Memory, page(), int(PAGE_LEN as u64)),
            field("NPIO", Wide::Dword, false, Others::Kept, &[("NTFI", 32)]),
            field("NRAM", Wide::Dword, false, Others::Kept, &[("HDLE", 32), ("REVS", 32), ("FUNC", 32), ("FARG", (PAGE_LEN - 12) * 8)]),
            field("NRAM", Wide::Dword, false, Others::Kept, &[("RLEN", 32), ("ODAT", (PAGE_LEN - 4) * 8)]),
            if_(equal(arg(4), int(0)), [known(OF_ROOT)]),
            else_([if_(equal(arg(4), int(INTERNAL)), [known(OF_INTERNAL)]), else_([known(OF_MODULE)])]),
            // Without the page, or for another thing, it answers what one that knows nothing does.
            if_(or_else(equal(page(), int(0)), not_(equal(arg(0), local(0)))), [if_(equal(arg(2), int(0)), [bytes(&[0])]), bytes(&[1])]),
            store(arg(4), path("HDLE")),
            store(arg(1), path("REVS")),
            store(arg(2), path("FUNC")),
            // Its argument is a package with one thing.
            if_(
                and_also(equal(object_type(arg(3)), int(4)), equal(size_of(arg(3)), int(1))),
                [store(index(arg(3), int(0), nowhere()), local(2)), store(deref(local(2)), local(3)), store(local(3), path("FARG"))],
            ),
            store(page(), path("NTFI")),
            subtract(path("RLEN"), int(4), local(1)),
            // A field of 8 bytes or less is a number and not a buffer, so those go one by one.
            if_(
                less(local(1), int(8)),
                [
                    store(int(0), local(2)),
                    name("TBUF", buffer(&[0])),
                    store(buffer(&[]), local(7)),
                    while_(
                        less(local(2), local(1)),
                        [
                            store(deref(index(path("ODAT"), local(2), nowhere())), index(path("TBUF"), int(0), nowhere())),
                            concat(local(7), path("TBUF"), local(7)),
                            increment(local(2)),
                        ],
                    ),
                    ret(local(7)),
                ],
            ),
            store(shift_left(local(1), int(3), nowhere()), local(1)),
            create_field(path("ODAT"), int(0), local(1), "OBUF"),
            ret(path("OBUF")),
        ],
    )
}

/// `RFIT`: the structures of the modules there are now, from an offset.
fn read_part() -> Aml {
    let nothing = || ret(buffer(&[]));
    method(
        "RFIT",
        1,
        true,
        [
            name("OFST", int(0)),
            store(arg(0), path("OFST")),
            store(order(OF_INTERNAL, 1, package([path("OFST")]), INTERNAL), local(0)),
            create_dword_field(local(0), int(0), "STAU"),
            store(path("STAU"), path("RSTA")),
            if_(not_(equal(int(0), path("STAU"))), [nothing()]),
            store(size_of(local(0)), local(1)),
            subtract(local(1), int(4), local(1)),
            if_(equal(local(1), int(0)), [nothing()]),
            create_field(local(0), int(32), shift_left(local(1), int(3), nowhere()), "BUFF"),
            ret(path("BUFF")),
        ],
    )
}
/// `_FIT`: all of them. If they change meanwhile, from the start again.
fn read_all() -> Aml {
    const CHANGED: u64 = 0x100;
    let start = || [store(buffer(&[]), local(2)), store(int(0), local(3))];
    method(
        "_FIT",
        0,
        true,
        [
            all(start()),
            while_(
                int(1),
                [
                    store(call("RFIT", [local(3)]), local(0)),
                    store(size_of(local(0)), local(1)),
                    if_(equal(path("RSTA"), int(CHANGED)), start()),
                    else_([
                        if_(equal(local(1), int(0)), [ret(local(2))]),
                        add(local(3), local(1), local(3)),
                        concat(local(2), local(0), local(2)),
                    ]),
                ],
            ),
        ],
    )
}

/// The device of a place for a module, whether there is one or not, with the methods for its labels.
fn module(slot: u8) -> Aml {
    let who = u64::from(slot) + 1;
    let part = |of: Aml, at: u64, name: &str| create_dword_field(of, int(at), name);
    let input = || name("INPT", buffer(&[0; 8]));
    let place = |len: &str| all([part(path("INPT"), 0, "OFST"), part(path("INPT"), 4, len), store(arg(0), path("OFST")), store(arg(1), path(len))]);
    device(
        &format!("NV{slot:02X}"),
        [
            name("_ADR", int(who)),
            method(
                "_LSI",
                0,
                true,
                [
                    store(order(OF_MODULE, 4, int(0), who), local(0)),
                    part(local(0), 0, "STTS"),
                    part(local(0), 4, "SLSA"),
                    part(local(0), 8, "MAXT"),
                    store(package([path("STTS"), path("SLSA"), path("MAXT")]), local(1)),
                    ret(local(1)),
                ],
            ),
            method(
                "_LSR",
                2,
                true,
                [
                    input(),
                    place("LEN"),
                    store(package([path("INPT")]), local(0)),
                    store(order(OF_MODULE, 5, local(0), who), local(3)),
                    part(local(3), 0, "STTS"),
                    create_field(local(3), int(32), shift_left(path("LEN"), int(3), nowhere()), "LDAT"),
                    name("LSA", buffer(&[])),
                    to_buffer(path("LDAT"), path("LSA")),
                    store(package([path("STTS"), path("LSA")]), local(1)),
                    ret(local(1)),
                ],
            ),
            method(
                "_LSW",
                3,
                true,
                [
                    store(arg(2), local(2)),
                    input(),
                    place("TLEN"),
                    concat(path("INPT"), local(2), path("INPT")),
                    store(package([path("INPT")]), local(0)),
                    store(order(OF_MODULE, 6, local(0), who), local(3)),
                    part(local(3), 0, "STTS"),
                    ret(path("STTS")),
                ],
            ),
            method("_DSM", 4, false, [ret(asked(who))]),
        ],
    )
}
