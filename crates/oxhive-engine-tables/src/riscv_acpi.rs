// Spec: docs/engine-specs/acpi-riscv.md
// Public: ACPI 6.5 and 6.6; Microsoft SPCR, revision 4; RISC-V BRS, the names of its devices
//! The tables of ACPI of the machine `virt` of RISC-V, in the order of QEMU 10.0 and equal to its own, except where README.md says it.
use crate::aml::{self, Aml};
use crate::arm_acpi::fadt;
use crate::express::{self, Host, used, virtio};
use crate::files::Files;
use crate::machine::Span;
use crate::numa;
use crate::riscv::{Controller, NUMBERS, SERIAL_CLOCK, Virt, bits, files_len, irq, map};
use crate::tables::Writer;

const SOURCES: u32 = irq::ALL as u32;

/// All the tables of the machine.
pub fn acpi(m: &Virt) -> Files {
    let mut w = Writer::new(*b"BOCHS ", *b"BXPC    ");
    let model = w.model;
    let dsdt = w.table(b"DSDT", 2, &model, &dsdt(m), |_, _| {});
    fadt(&mut w, 5, 0, dsdt);
    w.plain(b"APIC", 6, &madt(m));
    w.plain(b"RHCT", 1, &rhct(m));
    w.plain(b"SPCR", 4, &spcr());
    w.plain(b"MCFG", 1, &[&[0; 8][..], &map::CONFIG.0.to_le_bytes(), &[0, 0, 0, 255], &[0; 4]].concat());
    if m.nodes {
        w.plain(b"SRAT", 3, &srat(m));
        if !m.distances.is_empty() {
            let count = m.distances.len().isqrt() as u64;
            w.plain(b"SLIT", 1, &[&count.to_le_bytes()[..], &m.distances].concat());
        }
    }
    let mut files = w.end_long();
    files.round = (true, false);
    files
}

/// The group and the place in it of each processor, and its number.
fn harts(m: &Virt) -> impl Iterator<Item = (usize, u32, u32)> {
    m.groups.iter().enumerate().flat_map(|(n, g)| (0..u32::from(g.harts)).map(move |h| (n, h, g.first + h)))
}
/// Where the controller that takes the lines of a group is, and how long.
fn controller(m: &Virt, group: usize) -> (u64, u64) {
    let (at, len) = if m.controller == Controller::Plic { map::PLIC } else { (map::APLIC[1], map::APLIC_LEN) };
    (at + group as u64 * len, len)
}

/// What the MADT says of a processor, and its own device too.
fn listens(m: &Virt, (group, place, hart): (usize, u32, u32)) -> Vec<u8> {
    let context = match m.controller {
        Controller::Plic => 2 * place + 1,
        Controller::Aplic => place,
        Controller::Messages { .. } => 0,
    };
    let id = if matches!(m.controller, Controller::Messages { .. }) { 0 } else { (group as u32) << 24 | context };
    let (at, len) = match m.controller {
        Controller::Messages { guests } => (map::MESSAGES[1] + group as u64 * map::MESSAGES_STEP + u64::from(place) * files_len(guests), files_len(guests)),
        _ => (0, 0),
    };
    [&[0x18, 36, 1, 0, 1, 0, 0, 0][..], &u64::from(hart).to_le_bytes(), &hart.to_le_bytes(), &id.to_le_bytes(), &at.to_le_bytes(), &(len as u32).to_le_bytes()].concat()
}

fn madt(m: &Virt) -> Vec<u8> {
    let mut b = vec![0; 8];
    b.extend(harts(m).flat_map(|h| listens(m, h)));
    if let Controller::Messages { guests } = m.controller {
        let most = m.groups.iter().map(|g| u64::from(g.harts)).max().unwrap_or(1);
        let apart = [bits(u64::from(guests) + 1), bits(most), bits(m.groups.len() as u64), map::MESSAGES_STEP.trailing_zeros()].map(|n| n as u8);
        b.extend([&[0x19, 16, 1, 0, 0, 0, 0, 0][..], &NUMBERS.to_le_bytes(), &NUMBERS.to_le_bytes(), &apart].concat());
    }
    for (n, g) in m.groups.iter().enumerate() {
        let ((at, len), first) = (controller(m, n), n as u32 * SOURCES);
        let (at, len) = (at.to_le_bytes(), (len as u32).to_le_bytes());
        b.extend(if m.controller == Controller::Plic {
            [&[0x1b, 36, 1, n as u8][..], &[0; 8], &(irq::ALL - 1).to_le_bytes(), &[0; 6], &len, &at, &first.to_le_bytes()].concat()
        } else {
            // How many it interrupts by itself.
            let direct = if m.controller == Controller::Aplic { g.harts } else { 0 };
            [&[0x1a, 36, 1, n as u8][..], &[0; 12], &direct.to_le_bytes(), &irq::ALL.to_le_bytes(), &first.to_le_bytes(), &at, &len].concat()
        });
    }
    b
}

/// What the processors have.
fn rhct(m: &Virt) -> Vec<u8> {
    const FIRST: u32 = 56;
    let name = m.model.name();
    let mut nodes: Vec<Vec<u8>> = Vec::new();
    let len = (name.len() + 1) as u16;
    let mut one = [&0u16.to_le_bytes()[..], &(8 + len).next_multiple_of(2).to_le_bytes(), &[1, 0], &len.to_le_bytes(), name.as_bytes(), &[0]].concat();
    one.resize(one.len().next_multiple_of(2), 0);
    nodes.push(one);
    if m.model.blocks.iter().any(Option::is_some) {
        // To keep, to bring and to clean.
        let [keep, clean, bring] = m.model.blocks.map(|b| b.map_or(0, u32::trailing_zeros) as u8);
        nodes.push(vec![1, 0, 10, 0, 1, 0, 0, keep, bring, clean]);
    }
    // Those of 32 bits have no number here.
    if let Some(n) = ["sv39", "sv48", "sv57"].iter().position(|s| m.model.pages == Some(s)) {
        nodes.push(vec![2, 0, 8, 0, 1, 0, 0, n as u8]);
    }
    let mut at = FIRST;
    let mut places = Vec::new();
    for n in &nodes {
        places.extend(at.to_le_bytes());
        at += n.len() as u32;
    }
    let each = nodes.len() as u16;
    let count = nodes.len() as u32 + harts(m).count() as u32;
    let mut b = [&[0; 4][..], &u64::from(crate::riscv::COUNTS).to_le_bytes(), &count.to_le_bytes(), &FIRST.to_le_bytes()].concat();
    b.extend(nodes.concat());
    for (_, _, hart) in harts(m) {
        b.extend([&[0xff, 0xff][..], &(12 + 4 * each).to_le_bytes(), &1u16.to_le_bytes(), &each.to_le_bytes(), &hart.to_le_bytes(), &places].concat());
    }
    b
}

fn spcr() -> Vec<u8> {
    const LIKE_16550: u8 = 0x12;
    const BY_CONTROLLER: u8 = 1 << 4;
    let mut b = [&[LIKE_16550, 0, 0, 0, 0, 32, 0, 1][..], &map::SERIAL.to_le_bytes(), &[BY_CONTROLLER, 0], &u32::from(irq::SERIAL).to_le_bytes()].concat();
    // 115200, without parity, one bit of stop, ANSI; and it is not of PCI.
    b.extend([7, 0, 1, 0, 0, 3, 0xff, 0xff, 0xff, 0xff]);
    b.extend([0; 12]);
    // Its clock and its speed are not said. Its name has two bytes, at 88.
    b.extend([&[0; 8][..], &[2, 0, 88, 0], b".\0"].concat());
    b
}

fn srat(m: &Virt) -> Vec<u8> {
    let mut b = [&1u32.to_le_bytes()[..], &[0; 8]].concat();
    for (group, _, hart) in harts(m) {
        b.extend([&[7, 20, 0, 0][..], &(group as u32).to_le_bytes(), &hart.to_le_bytes(), &numa::ON.to_le_bytes(), &[0; 4]].concat());
    }
    (0..).zip(&m.memory).for_each(|(n, s)| b.extend(numa::memory(n, s.first, s.len(), numa::ON)));
    b
}

fn dsdt(m: &Virt) -> Aml {
    use aml::*;
    let last = m.groups.len().saturating_sub(1) as u32;
    // The numbers of a group go after those of the one before.
    let first = |group: u32| SOURCES * group.min(last);
    let pci = Host {
        config: Span { first: map::CONFIG.0, last: map::CONFIG.0 + map::CONFIG.1 - 1 },
        last_bus: 255,
        low: Span { first: map::PCI.0, last: map::PCI.0 + map::PCI.1 - 1 },
        ports: Some((0, map::PORTS.0 as u32)),
        high: Some(m.high),
        line: first(2) + u32::from(irq::PCI),
    };
    let id = |what: &str, n: u32| all([name("_HID", text(what)), name("_UID", int(n.into()))]);
    let who = if m.controller == Controller::Plic { "RSCV0001" } else { "RSCV0002" };
    let clock = package([text("clock-frequency"), int(SERIAL_CLOCK.into())]);
    scope(
        "\\_SB",
        [
            all(harts(m).map(|h| device(&format!("C{:03X}", h.2), [id("ACPI0007", h.2), name("_MAT", buffer(&listens(m, h)))]))),
            device("FWCF", [name("_HID", text("QEMU0002")), name("_STA", int(0xb)), name("_CCA", int(1)), used(map::FW_CFG as u32, 0x18, None)]),
            all((0..=last).map(|n| {
                let (at, len) = controller(m, n as usize);
                device(&format!("IC{n:02X}"), [id(who, n), name("_GSB", int(first(n).into())), used(at as u32, len as u32, None)])
            })),
            device(
                "COM0",
                [id("RSCV0003", 0), used(map::SERIAL as u32, 0x100, Some(irq::SERIAL.into())), name("_DSD", package([uuid("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"), package([clock])]))],
            ),
            all((0..map::VIRTIO_COUNT).map(|n| virtio(n, (map::VIRTIO.0 + u64::from(n) * map::VIRTIO.1) as u32, map::VIRTIO.1 as u32, first(1) + u32::from(irq::VIRTIO) + n))),
            express::roots(&pci, &[]),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::riscv::tests::{CASES, machine};

    /// Asked of the original, of 10.0.16: how long each table is, and the sum of its bytes without the one of its sum.
    #[test]
    fn each_table_is_that_of_the_original() {
        #[rustfmt::skip]
        let asked: [(&str, &[(&str, usize, u64)]); 9] = [
            ("64 plain", &[("DSDT", 3576, 0x07be4066189777d2), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 116, 0xe2381c03f4e96a55), ("RHCT", 410, 0xfd3606241848de6a), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x3544a5a101b8160f)]),
            ("64 m3g", &[("DSDT", 3576, 0x07be4066189777d2), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 116, 0xe2381c03f4e96a55), ("RHCT", 410, 0xfd3606241848de6a), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x3544a5a101b8160f)]),
            ("64 smp4", &[("DSDT", 3800, 0xd4ecaf8c006dbd77), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 224, 0x6ef7a08dfb90f934), ("RHCT", 482, 0x5b87c1efae93712b), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x575c84b8a5d90d94)]),
            ("64 aclint", &[("DSDT", 3576, 0x07be4066189777d2), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 116, 0xe2381c03f4e96a55), ("RHCT", 410, 0xfd3606241848de6a), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x3544a5a101b8160f)]),
            ("64 aplic", &[("DSDT", 3576, 0x20bab5b5009fa8cd), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 116, 0x80c1a35013d7aea8), ("RHCT", 410, 0xfd3606241848de6a), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x3544a5a101b8160f)]),
            ("64 tests", &[("DSDT", 3576, 0x898b8ea7d8634c75), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 132, 0xb1ee9329d22f06bd), ("RHCT", 422, 0xcb59ee633bfe9b2c), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0x338dbd7f551ea257)]),
            ("64 guests", &[("DSDT", 3650, 0x025c0220614eacd5), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 168, 0x79673de6367c1b70), ("RHCT", 446, 0xfeb5a3a0a8c982ca), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("XSDT", 76, 0xc55c91083abad75d)]),
            ("64 numa", &[("DSDT", 3858, 0x5d37c95633d19f06), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 260, 0x33b4ef72586a63e5), ("RHCT", 482, 0x5b87c1efae93712b), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("SRAT", 208, 0xa015951892118e6d), ("XSDT", 84, 0xc83b30f6c8aac3a3)]),
            ("64 numa-msi", &[("DSDT", 3858, 0xce560a1a18350c66), ("FACP", 276, 0xc7f9d94db6e680a2), ("APIC", 276, 0xbc9d875c8c44db3f), ("RHCT", 494, 0xe43eae3ca12ab36d), ("SPCR", 90, 0x7b0446db407eb5c0), ("MCFG", 60, 0xaf4d28ba82a9f935), ("SRAT", 208, 0xa015951892118e6d), ("XSDT", 84, 0x5b35c6240de3587f)]),
        ];
        let mut bad = Vec::new();
        for (case, tables) in asked {
            assert!(CASES.iter().any(|c| c.0 == case));
            let files = acpi(&machine(case)).for_firmware();
            let all = &files[0].bytes;
            assert_eq!((files.len(), all.len(), files[1].bytes.len()), (3, 0x2_0000, 36));
            let mut at = 0;
            for (sign, len, sum) in tables {
                let long = u32::from_le_bytes(all[at + 4..at + 8].try_into().unwrap()) as usize;
                let mut table = all[at..at + long].to_vec();
                table[9] = 0;
                if *sign == "RHCT" {
                    // The original says that what is brought at once is one byte. Here it is told as it is.
                    let own = table.windows(10).position(|w| w == [1, 0, 10, 0, 1, 0, 0, 6, 6, 6]).unwrap();
                    table[own + 8] = 0;
                }
                let of = table.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
                if (&table[..4], long, of) != (sign.as_bytes(), *len, *sum) {
                    bad.push(format!("{case} {sign}: {long} and not {len}\n{}", table.escape_ascii()));
                }
                at += long;
            }
            assert!(all[at..].iter().all(|b| *b == 0), "{case}: there is more after the last one");
        }
        assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    }

    #[test]
    fn one_of_32_bits_has_no_number_for_its_pages() {
        let b = rhct(&machine("32 plain"));
        assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 3);
        assert_eq!(b.len() % 2, 0);
    }
}
