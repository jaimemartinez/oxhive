// Own
use crate::machine::*;
use crate::*;

fn device(devfn: u8, role: Role, plugs: bool) -> Device {
    Device { devfn, role, plugs, index: 0 }
}
fn q35(processors: u32) -> Pc {
    let mut pc = Pc::new(Kind::Q35, processors);
    let south = Role::South(vec![Isa::Clock, Isa::Serial { number: 1, port: 0x3f8, irq: 4 }, Isa::Keyboard]);
    pc.root.devices = vec![device(0, Role::Plain, false), device(0xf8, south, false)];
    pc
}
fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |s, b| s.wrapping_add(*b))
}
fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// As a guest does it: from the root to each table, with its sums.
fn walk(placed: &Placed, base: u32) -> Vec<(String, Vec<u8>)> {
    let table = |at: u32| {
        let start = (at - base) as usize;
        let len = dword(&placed.bytes, start + 4) as usize;
        placed.bytes[start..start + len].to_vec()
    };
    let root = &placed.bytes[..20];
    assert_eq!((&root[..8], sum(root)), (&b"RSD PTR "[..], 0));
    let rsdt = table(dword(root, 16));
    assert_eq!((&rsdt[..4], sum(&rsdt)), (&b"RSDT"[..], 0));
    let mut out: Vec<Vec<u8>> = rsdt[36..].chunks(4).map(|c| table(dword(c, 0))).collect();
    assert_eq!(&out[0][..4], b"FACP");
    out.push(table(dword(&out[0], 40)));
    out.iter().for_each(|t| assert_eq!(sum(t), 0));
    assert_eq!(&table(dword(&out[0], 36))[..4], b"FACS");
    out.into_iter().map(|t| (String::from_utf8(t[..4].to_vec()).unwrap(), t)).collect()
}

#[test]
fn without_firmware_a_guest_finds_them() {
    let mut pc = q35(2);
    pc.express = Span::of(0xb000_0000, 1 << 28);
    let placed = acpi(&pc).placed(0xf_0000).unwrap();
    let tables = walk(&placed, 0xf_0000);
    let names: Vec<&str> = tables.iter().map(|t| &t.0[..]).collect();
    assert_eq!(names, ["FACP", "APIC", "HPET", "MCFG", "WAET", "DSDT"]);
    assert!(placed.bytes.len() < 0x1_0000);
    let fadt = &tables[0].1;
    assert_eq!((dword(fadt, 56), dword(fadt, 64), dword(fadt, 76), dword(fadt, 80)), (0x600, 0x604, 0x608, 0x620));
    assert_eq!(&fadt[116..129], [1, 8, 0, 0, 0xf9, 0x0c, 0, 0, 0, 0, 0, 0, 0x0f]);
    // The long form points to the same DSDT.
    assert_eq!(fadt[40..44], fadt[140..144]);
    // Window of buses 0 to 255.
    assert_eq!(&tables[3].1[44..56], [0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 0, 0, 0xff]);
}

fn body_of(pc: &Pc, name: &str) -> Vec<u8> {
    let placed = acpi(pc).placed(0xf_0000).unwrap();
    walk(&placed, 0xf_0000).into_iter().find(|t| t.0 == name).unwrap().1
}

#[test]
fn what_nobody_has_turned_on_is_not_said() {
    let placed = acpi(&q35(1)).placed(0xf_0000).unwrap();
    assert!(walk(&placed, 0xf_0000).iter().all(|t| t.0 != "MCFG"));
    assert!(acpi(&q35(1)).placed(0xffff_fff0).is_none());
}

#[test]
fn a_tpm_and_a_generation_bring_their_files() {
    let mut pc = q35(1);
    pc.tpm = Some(Tpm { kind: TpmKind::Crb, asks: true });
    pc.generation = Some([0; 16]);
    let files = acpi(&pc);
    let names: Vec<&str> = files.for_firmware().iter().map(|f| f.name).collect();
    assert_eq!(names, ["etc/acpi/tables", "etc/acpi/rsdp", "etc/table-loader", "etc/tpm/log", "etc/vmgenid_guid"]);
    let placed = files.placed(0x10_0000).unwrap();
    let tables = walk(&placed, 0x10_0000);
    let tpm = &tables.iter().find(|t| t.0 == "TPM2").unwrap().1;
    assert_eq!(dword(tpm, 68), placed.extras[0].1);
    let ssdt = &tables.iter().find(|t| t.0 == "SSDT").unwrap().1;
    assert_eq!((dword(ssdt, 42), placed.extras[1].1 % 0x1000), (placed.extras[1].1, 0));
}

#[test]
fn buses_are_numbered_from_the_last_one() {
    let bus = |devices| Bus { plug: true, express: false, devices };
    let port = |devfn, inner| device(devfn, Role::Bridge(inner), false);
    let root = Bus { plug: false, express: false, devices: vec![port(0x10, bus(vec![])), port(0x18, bus(vec![port(0, bus(vec![]))]))] };
    assert_eq!(plug_buses(&root), [vec![0x18], vec![0x18, 0], vec![0x10]]);
}

#[test]
fn many_processors_change_of_form() {
    let mut pc = q35(300);
    pc.nodes = vec![vec![Span::of(0, 1 << 30).unwrap()]];
    let tables = walk(&acpi(&pc).placed(0x10_0000).unwrap(), 0x10_0000);
    let madt = &tables[1].1;
    assert_eq!(madt.len(), 44 + 255 * 8 + 45 * 16 + 12 + 50 + 12);
    let srat = &tables.iter().find(|t| t.0 == "SRAT").unwrap().1;
    assert_eq!(srat.len(), 48 + 255 * 16 + 45 * 24 + 3 * 40);
}

/// Not tried on hardware.
#[test]
fn the_memory_of_enclaves_is_one_device() {
    let mut pc = q35(1);
    let none = body_of(&pc, "DSDT");
    pc.nodes = vec![vec![Span { first: 0, last: 0x7fff_ffff }]];
    pc.enclaves = vec![(0, Span { first: 0x1_8000_0000, last: 0x1_83ff_ffff }), (0, Span { first: 0x1_8400_0000, last: 0x1_85bf_ffff })];
    let with = body_of(&pc, "DSDT");
    let has = |b: &[u8], what: &[u8]| b.windows(what.len()).any(|w| w == what);
    assert!(has(&with, b"INT0E0C") && !has(&none, b"INT0E0C") && has(&with, &[&0x1_8000_0000u64.to_le_bytes()[..], &0x1_85bf_ffffu64.to_le_bytes()].concat()));
    assert!(has(&body_of(&pc, "SRAT"), &0x1_8400_0000u64.to_le_bytes()));
}
