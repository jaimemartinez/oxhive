// Spec: docs/engine-specs/acpi-tables.md
// Public: PCI Firmware Specification 3.1, 4.6.7 (_DSM); ACPI 6.5, 6.3.3 (_EJ0)
//! The devices of the PCI buses in the DSDT, and how they are plugged. Each one is `S` and its number and function in hexadecimal.
//!
//! The buses with plugging have a number, `BSEL`, that the guest writes in a register to choose one. [`plug_buses`] says which is which to who makes that register.

use crate::aml::*;
use crate::machine::*;

/// A bus with plugging: the devfn of each bridge from the root to it.
pub type Way = Vec<u8>;

/// The buses with plugging by their number: the last that was made goes first, and before those that hang from it.
pub fn plug_buses(root: &Bus) -> Vec<Way> {
    fn go(bus: &Bus, way: &Way, out: &mut Vec<Way>) {
        if bus.plug {
            out.push(way.clone());
        }
        for (devfn, inner) in bridges(bus) {
            let mut way = way.clone();
            way.push(devfn);
            go(inner, &way, out);
        }
    }
    let mut out = Vec::new();
    go(root, &Way::new(), &mut out);
    out
}

fn bridges(bus: &Bus) -> impl Iterator<Item = (u8, &Bus)> {
    bus.devices.iter().rev().filter_map(|d| if let Role::Bridge(inner) = &d.role { Some((d.devfn, inner)) } else { None })
}
pub(crate) fn name_of(devfn: u8) -> String {
    format!("S{devfn:02X}")
}
fn address(devfn: u8) -> Aml {
    name("_ADR", int(u64::from(devfn >> 3) << 16 | u64::from(devfn & 7)))
}

/// Passes to another method the question that `_DSM` has been asked, with something more.
fn pass(method_name: &str) -> Aml {
    ret(call(method_name, [arg(0), arg(1), arg(2), arg(3), local(0)]))
}

/// What there is in a bus. `south` writes the inside of the south bridge.
pub(crate) fn inside(bus: &Bus, way: &Way, buses: &[Way], south: &dyn Fn(&[Isa]) -> Aml) -> Aml {
    let mut devices: Vec<&Device> = bus.devices.iter().collect();
    devices.sort_by_key(|d| d.devfn);
    let each = devices.iter().map(|d| {
        let more = match &d.role {
            Role::Plain => Aml::new(),
            Role::Screen => all(["_S1D", "_S2D", "_S3D"].map(|n| method(n, 0, false, [ret(int(0))]))),
            Role::South(isa) => south(isa),
            Role::Smbus(at) => crate::dsdt::ipmi_smbus(*at),
            Role::Bridge(inner) => {
                let mut way = way.clone();
                way.push(d.devfn);
                self::inside(inner, &way, buses, south)
            }
        };
        // In a bus with plugging, those that can be plugged say their number by the register, and the bridges do not say it.
        let named = d.index != 0 && !(bus.plug && (d.plugs || matches!(d.role, Role::Bridge(_))));
        let named = when(named, || method("_DSM", 4, true, [store(package([int(d.index.into())]), local(0)), pass("EDSM")]));
        device(&name_of(d.devfn), [address(d.devfn), more, named])
    });
    let mut out = all(each);
    let Some(number) = buses.iter().position(|b| b == way) else { return out };

    out.extend(name("BSEL", int(number as u64)));
    let places = if bus.express { 1 } else { 32 };
    let mut told = Aml::new();
    for devfn in 0..=(places * 8 - 1) as u8 {
        let slot = devfn >> 3;
        let there = devices.iter().find(|d| d.devfn == devfn);
        let block = || {
            all([
                name("ASUN", int(slot.into())),
                method(
                    "_DSM",
                    4,
                    true,
                    [
                        store(package([int(0), int(0)]), local(0)),
                        store(path("BSEL"), index(local(0), int(0), nowhere())),
                        store(path("ASUN"), index(local(0), int(1), nowhere())),
                        pass("PDSM"),
                    ],
                ),
                name("_SUN", int(slot.into())),
                method("_EJ0", 1, false, [call("PCEJ", [path("BSEL"), path("_SUN")])]),
            ])
        };
        out.extend(match there {
            Some(d) if d.plugs => scope(&name_of(devfn), [block()]),
            Some(_) => continue,
            None if devfn & 7 == 0 => device(&name_of(devfn), [address(devfn), block()]),
            None => continue,
        });
        told.extend(if_(and(arg(0), int(1 << slot), nowhere()), [notify(path(&name_of(slot << 3)), arg(1))]));
    }
    out.extend(method("DVNT", 2, false, [told]));
    out
}

/// `PCNT` of a bus and of those under it: it tells their devices what has been plugged.
pub(crate) fn news(bus: &Bus, way: &Way, buses: &[Way]) -> Aml {
    let mut out = Aml::new();
    let mut after = Aml::new();
    for (devfn, inner) in bridges(bus) {
        let mut way = way.clone();
        way.push(devfn);
        out.extend(scope(&name_of(devfn), [news(inner, &way, buses)]));
        after.extend(path(&format!("^{}.PCNT", name_of(devfn))));
    }
    let own = buses.iter().position(|b| b == way);
    let own = own.map(|n| all([store(int(n as u64), path("BNUM")), call("DVNT", [path("PCIU"), int(1)]), call("DVNT", [path("PCID"), int(3)])]));
    out.extend(method("PCNT", 0, false, [own.unwrap_or_default(), after]));
    out
}

const NAMING: &str = "e5c937d0-3553-4d7a-9117-ea4d19c3434d";

fn unknown(id: &str) -> Aml {
    if_(not_(equal(arg(0), uuid(id))), [ret(local(0))])
}

/// `EDSM`: the number of a card that cannot be plugged, which comes written in the fifth argument.
pub(crate) fn fixed_names() -> Aml {
    method(
        "EDSM",
        5,
        true,
        [
            if_(
                equal(arg(2), int(0)),
                [
                    store(buffer(&[0]), local(0)),
                    unknown(NAMING),
                    if_(less(arg(1), int(2)), [ret(local(0))]),
                    store(int(0x81), index(local(0), int(0), nowhere())),
                    ret(local(0)),
                ],
            ),
            if_(
                equal(arg(2), int(7)),
                [
                    store(package([int(0), text("")]), local(0)),
                    store(deref(index(arg(4), int(0), nowhere())), local(1)),
                    store(local(1), index(local(0), int(0), nowhere())),
                    ret(local(0)),
                ],
            ),
        ],
    )
}

/// The registers of plugging, `PCEJ` that takes a device out, and `PDSM` that asks for the number of a card.
pub(crate) fn plugging(port: u16) -> Aml {
    let registers = [("PCST", 0, 8, ["PCIU", "PCID"]), ("SEJ", 8, 4, ["B0EJ", ""]), ("BNMR", 16, 8, ["BNUM", "PIDX"])];
    let registers = registers.map(|(at, from, len, names)| {
        let bits: Vec<_> = names.into_iter().filter(|n| !n.is_empty()).map(|n| (n, 32)).collect();
        all([region(at, In::Ports, int(u64::from(port) + from), int(len)), field(at, Wide::Dword, false, Others::Zeros, &bits)])
    });
    let nothing = nowhere;
    let bit = || shift_left(int(1), arg(1), nothing());
    let asked = || {
        let part = |n| deref(index(arg(4), int(n), nothing()));
        store(call("AIDX", [part(0), part(1)]), local(2))
    };
    let missing = || (equal(local(2), int(0)), equal(local(2), int(0xffff_ffff)));
    let (a, b) = missing();
    let which = if_(
        equal(arg(2), int(0)),
        [
            store(buffer(&[0]), local(0)),
            unknown(NAMING),
            if_(less(arg(1), int(2)), [ret(local(0))]),
            store(int(0), local(1)),
            asked(),
            if_(not_(or(a, b, nothing())), [or(local(1), int(1), local(1)), or(local(1), shift_left(int(1), int(7), nothing()), local(1))]),
            store(local(1), index(local(0), int(0), nothing())),
            ret(local(0)),
        ],
    );
    let (a, b) = missing();
    let what = if_(
        equal(arg(2), int(7)),
        [
            asked(),
            store(package_of(2, []), local(0)),
            if_(not_(or_else(a, b)), [store(local(2), index(local(0), int(0), nothing())), store(text(""), index(local(0), int(1), nothing()))]),
            ret(local(0)),
        ],
    );
    scope(
        "_SB.PCI0",
        [
            all(registers),
            mutex("BLCK", 0),
            method("PCEJ", 2, false, [acquire("BLCK", 0xffff), store(arg(0), path("BNUM")), store(bit(), path("B0EJ")), release("BLCK"), ret(int(0))]),
            method(
                "AIDX",
                2,
                false,
                [acquire("BLCK", 0xffff), store(arg(0), path("BNUM")), store(bit(), path("PIDX")), store(path("PIDX"), local(0)), release("BLCK"), ret(local(0))],
            ),
            method("PDSM", 5, true, [which, what]),
        ],
    )
}

/// `_OSC`: what the guest may manage by itself.
pub(crate) fn control(allowed: u64) -> Aml {
    let mark = |bit| or(path("CDW1"), int(bit), path("CDW1"));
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
                    store(path("CDW3"), local(0)),
                    and(local(0), int(allowed), local(0)),
                    if_(not_(equal(arg(1), int(1))), [mark(8)]),
                    if_(not_(equal(path("CDW3"), local(0))), [mark(0x10)]),
                    store(local(0), path("CDW3")),
                ],
            ),
            else_([mark(4)]),
            ret(arg(3)),
        ],
    )
}

/// `_OSC` of a root of CXL, that has besides what is asked of CXL. It gives all that there is of PCI.
pub(crate) fn control_cxl() -> Aml {
    const OF_CXL: &str = "68f2d50b-c469-4d8a-bd3d-941a103fd3fc";
    let mark = |bit| or(path("CDW1"), int(bit), path("CDW1"));
    let part = |n: u64| create_dword_field(arg(3), int(4 * n - 4), &format!("CDW{n}"));
    let put = |from: &str, to: &str| store(path(from), path(to));
    let known = [
        part(2),
        part(3),
        store(path("CDW3"), local(0)),
        and(local(0), int(0x1f), local(0)),
        if_(not_(equal(arg(1), int(1))), [mark(8)]),
        if_(not_(equal(path("CDW3"), local(0))), [mark(0x10)]),
        put("CDW2", "SUPP"),
        put("CDW3", "CTRL"),
        store(local(0), path("CDW3")),
        if_(equal(arg(0), uuid(OF_CXL)), [part(4), part(5), put("CDW4", "SUPC"), put("CDW5", "CTRC"), or(path("CDW5"), int(1), path("CDW5"))]),
        ret(arg(3)),
    ];
    let mine = or_else(equal(arg(0), uuid("33db4d5b-1ff7-401c-9657-7441c03dd766")), equal(arg(0), uuid(OF_CXL)));
    all([all(["SUPP", "CTRL", "SUPC", "CTRC"].map(|n| name(n, int(0)))), method("_OSC", 4, false, [part(1), if_(mine, known), else_([mark(4), ret(arg(3))])])])
}

/// The table that says which link each pin of each device goes to: 32 devices, 4 pins.
pub(crate) fn lines(to: impl Fn(u8, u8) -> String) -> Aml {
    let each = (0..128u8).map(|n| {
        let (slot, pin) = (n >> 2, n & 3);
        package([int(u64::from(slot) << 16 | 0xffff), int(pin.into()), path(&to(slot, pin)), int(0)])
    });
    package(each)
}
