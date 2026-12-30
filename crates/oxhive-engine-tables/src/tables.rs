// Spec: docs/engine-specs/acpi-tables.md
// Public: ACPI 1.0b, 2.0, 3.0 and 6.3; IA-PC HPET 1.0a; PCI Firmware 3.1 (MCFG); TCG ACPI 1.3; Microsoft WAET 1.0
//! The tables of a PC, in the order of QEMU 10.0 and equal to its own.

use crate::aml::{self, Aml};
use crate::files::{Files, TABLES};
use crate::machine::*;
use crate::processors::local_apic;
use crate::{dsdt, erst, iommu, numa, nvdimm, own, tpm};

const HEADER: u32 = 36;
const LOG: &str = "etc/tpm/log";
const LOG_LEN: u32 = 0x1_0000;
const GENERATION: &str = "etc/vmgenid_guid";

pub(crate) struct Writer {
    pub maker: [u8; 6],
    pub model: [u8; 8],
    pub files: Files,
    /// Where each table of the list begins.
    pub list: Vec<u32>,
}
impl Writer {
    pub fn new(maker: [u8; 6], model: [u8; 8]) -> Writer {
        Writer { maker, model, files: Files::new(), list: Vec::new() }
    }

    /// Puts a table, with its header. `fix` is given where it begins, to say which of its numbers are addresses.
    pub fn table(&mut self, sign: &[u8; 4], revision: u8, model: &[u8; 8], body: &[u8], fix: impl FnOnce(&mut Files, u32)) -> u32 {
        let at = self.files.here();
        self.files.put(&[&sign[..], &(HEADER + body.len() as u32).to_le_bytes(), &[revision, 0], &self.maker, model].concat());
        self.files.put(&[&1u32.to_le_bytes()[..], b"BXPC", &1u32.to_le_bytes(), body].concat());
        fix(&mut self.files, at);
        self.files.sum(at + 9, at);
        at
    }
    pub fn plain(&mut self, sign: &[u8; 4], revision: u8, body: &[u8]) {
        let model = self.model;
        let at = self.table(sign, revision, &model, body, |_, _| {});
        self.list.push(at);
    }
    /// The list of all of them with addresses of 32 bits, and the root that leads to it.
    pub fn end(mut self) -> Files {
        let body: Vec<u8> = self.list.iter().flat_map(|at| at.to_le_bytes()).collect();
        let (model, count) = (self.model, self.list.len() as u32);
        let rsdt = self.table(b"RSDT", 1, &model, &body, |files, at| (0..count).for_each(|n| files.point(at + HEADER + 4 * n, 4, TABLES)));
        self.files.root(&self.maker, rsdt);
        self.files
    }
    /// The list of all of them with addresses of 64 bits, and the root that leads to it.
    pub fn end_long(mut self) -> Files {
        let body: Vec<u8> = self.list.iter().flat_map(|at| u64::from(*at).to_le_bytes()).collect();
        let (model, count) = (self.model, self.list.len() as u32);
        let xsdt = self.table(b"XSDT", 1, &model, &body, |files, at| (0..count).for_each(|n| files.point(at + HEADER + 8 * n, 8, TABLES)));
        self.files.root_long(&self.maker, xsdt);
        self.files
    }
}

/// All the tables of a PC.
pub fn acpi(pc: &Pc) -> Files {
    let mut w = Writer::new(pc.maker, pc.model);
    let model = pc.model;
    // FACS: 64 bytes, that the firmware and the guest use to sleep.
    w.files.put(&[&b"FACS"[..], &64u32.to_le_bytes(), &[0; 56]].concat());
    let dsdt = w.table(b"DSDT", 1, &model, &dsdt::body(pc), |_, _| {});
    // Only two tables take the names of a SLIC.
    let normal = (w.maker, w.model);
    let of_slic = own::names(&pc.others).unwrap_or(normal);
    (w.maker, w.model) = of_slic;
    fadt(&mut w, pc, dsdt);
    (w.maker, w.model) = normal;
    w.plain(b"APIC", 3, &madt(pc));
    if let Some(id) = &pc.generation {
        generation(&mut w, id);
    }
    if let Some(page) = pc.clock_page {
        let at = w.table(b"SSDT", 1, b"VMCLOCK\0", &clock_page(page), |_, _| {});
        w.list.push(at);
    }
    if let Some(at) = pc.errors {
        w.plain(b"ERST", 1, &erst::body(at));
    }
    if pc.hpet {
        // Who made it and its shape, then its address: memory, and least tick 0.
        w.plain(b"HPET", 1, &[&0x8086_a201u32.to_le_bytes()[..], &[0; 4], &0xfed0_0000u64.to_le_bytes(), &[0; 4]].concat());
    }
    if let Some(t) = pc.tpm {
        tpm_table(&mut w, t);
    }
    if !pc.nodes.is_empty() {
        w.plain(b"SRAT", 1, &srat(pc));
        if !pc.distances.is_empty() {
            w.plain(b"SLIT", 1, &[&(pc.nodes.len() as u64).to_le_bytes()[..], &pc.distances].concat());
        }
        if let Some(far) = &pc.far {
            w.plain(b"HMAT", 2, &numa::hmat(far));
        }
    }
    if let Some(window) = pc.express.filter(|_| pc.kind == Kind::Q35) {
        let last = (window.len() >> 20).clamp(1, 256) - 1;
        w.plain(b"MCFG", 1, &[&[0; 8][..], &window.first.to_le_bytes(), &[0, 0, 0, last as u8], &[0; 4]].concat());
    }
    if let Some(i) = &pc.iommu {
        iommu::table(&mut w, i);
    }
    nvdimm::tables(&mut w, &pc.nvdimms, aml::In::Ports, 0xa18);
    if let Some(c) = &pc.cxl {
        w.plain(b"CEDT", 1, &numa::cedt(c));
    }
    // The clock of ACPI can be read once.
    w.plain(b"WAET", 1, &2u32.to_le_bytes());
    for t in &pc.others {
        w.list.push(w.files.here());
        w.files.put(t);
    }

    let list = std::mem::take(&mut w.list);
    let body: Vec<u8> = list.iter().flat_map(|at| at.to_le_bytes()).collect();
    w.maker = of_slic.0;
    let rsdt = w.table(b"RSDT", 1, &of_slic.1, &body, |files, at| {
        (0..list.len() as u32).for_each(|n| files.point(at + HEADER + 4 * n, 4, TABLES));
    });
    w.files.root(&pc.maker, rsdt);
    w.files
}

/// Ports, as the long form says them: how many bits, and where.
fn ports(bits: u8, at: u16) -> [u8; 12] {
    let mut out = [0; 12];
    out[..2].copy_from_slice(&[1, bits]);
    out[4..6].copy_from_slice(&at.to_le_bytes());
    out
}

fn fadt(w: &mut Writer, pc: &Pc, dsdt: u32) {
    let q35 = pc.kind == Kind::Q35;
    let (events, events_len) = dsdt::events(pc);
    let (control, clock) = (pc.power.wrapping_add(4), pc.power.wrapping_add(8));
    let long = |at: u16| u32::from(at).to_le_bytes();
    let (port, on, off) = match (pc.smm, q35) {
        (false, _) => (0u32, 0, 0),
        (true, true) => (0xb2, 2, 3),
        (true, false) => (0xb2, 0xf1, 0xf0),
    };
    // WBINVD works, C1 is in all, the button of sleep is a method, the clock wakes from S4, and the clock of the machine is better than that of the processor.
    let mut flags: u32 = 1 | 1 << 2 | 1 << 5 | 1 << 7 | 1 << 15;
    if q35 {
        // It can be reset by a register.
        flags |= 1 << 10;
    }
    if pc.processors.len() > 8 {
        // Their interrupts go by groups.
        flags |= 1 << 18;
    }
    let old_keyboard = q35 && pc.isa().contains(&Isa::Keyboard);
    let mut b = Vec::new();
    b.extend(0u32.to_le_bytes()); // FACS, the first of the file.
    b.extend(dsdt.to_le_bytes());
    b.extend([1, 0, 9, 0]); // With I/O APIC; no profile; the line of ACPI.
    b.extend(port.to_le_bytes());
    b.extend([on, off, 0, 0]);
    b.extend([long(pc.power), [0; 4], long(control), [0; 4], [0; 4], long(clock), long(events), [0; 4]].concat());
    b.extend([4, 2, 0, 4, events_len, 0, 0, 0]);
    b.extend([0xff, 0x0f, 0xff, 0x0f]); // C2 and C3 are so slow that there are none.
    b.extend([0; 8]);
    b.extend([0x32, u8::from(old_keyboard) << 1, 0, 0]); // The century in the clock's memory.
    b.extend(flags.to_le_bytes());
    if q35 {
        b.extend(ports(8, 0xcf9));
        b.extend([0x0f, 0, 0, 0]);
        b.extend([0; 8]); // The FACS is only said in the short form.
        b.extend(u64::from(dsdt).to_le_bytes());
        let none = [0; 12];
        b.extend([ports(32, pc.power), none, ports(16, control), none, none, ports(32, clock), ports(events_len * 8, events), none].concat());
    }
    let model = w.model;
    let at = w.table(b"FACP", if q35 { 3 } else { 1 }, &model, &b, |files, at| {
        files.point(at + 36, 4, TABLES);
        files.point(at + 40, 4, TABLES);
        if q35 {
            files.point(at + 140, 8, TABLES);
        }
    });
    w.list.push(at);
}

fn madt(pc: &Pc) -> Vec<u8> {
    let mut b = [0xfee0_0000u32.to_le_bytes(), u32::from(pc.pic).to_le_bytes()].concat();
    pc.processors.iter().enumerate().for_each(|(n, p)| b.extend(local_apic(n, p.apic, p.present)));
    b.extend([1, 12, 0, 0]);
    b.extend(0xfec0_0000u32.to_le_bytes());
    b.extend([0; 4]);
    let mut change = |from: u8, to: u8, how: u8| b.extend([2, 10, 0, from, to, 0, 0, 0, how, 0]);
    change(0, 2, 0);
    // Those that PCI shares go by level and high.
    [5, 9, 10, 11].into_iter().for_each(|n| change(n, n, 0xd));
    if pc.processors.iter().any(|p| p.apic > 254) {
        b.extend([10, 12, 0, 0, 0xff, 0xff, 0xff, 0xff, 1, 0, 0, 0]);
    } else {
        b.extend([4, 6, 0xff, 0, 0, 1]);
    }
    b
}

fn srat(pc: &Pc) -> Vec<u8> {
    let mut b = [&1u32.to_le_bytes()[..], &[0; 8]].concat();
    for p in &pc.processors {
        b.extend(numa::processor(p.node, p.apic));
    }
    let old = Span { first: 0xa_0000, last: 0xf_ffff };
    let mut said = 0;
    for (n, spans) in pc.nodes.iter().enumerate() {
        for s in spans.iter().flat_map(|s| s.without(old)) {
            b.extend(numa::memory(n as u32, s.first, s.len(), numa::ON));
            said += 1;
        }
    }
    for m in &pc.nvdimms.modules {
        b.extend(numa::memory(m.node, m.place.first, m.place.len(), numa::ON | numa::KEPT));
        said += 1;
    }
    for (node, s) in &pc.enclaves {
        b.extend(numa::memory(*node, s.first, s.len(), numa::ON));
        said += 1;
    }
    // Entries of nobody, that old systems want.
    (said..pc.nodes.len() + 2).for_each(|_| b.extend(numa::memory(0, 0, 0, 0)));
    b.extend(numa::initiators(&pc.initiators));
    if let Some(area) = pc.memory_area {
        b.extend(numa::plugs(pc.nodes.len() as u32 - 1, area));
    }
    b
}

pub(crate) fn tpm_table(w: &mut Writer, t: Tpm) {
    w.files.extra(LOG, vec![0; LOG_LEN as usize], 1);
    let model = w.model;
    let (sign, revision, body) = if t.kind == TpmKind::Old {
        (b"TCPA", 2, [&[0; 2][..], &LOG_LEN.to_le_bytes(), &[0; 8]].concat())
    } else {
        let crb = t.kind == TpmKind::Crb;
        let (control, start) = if crb { (u64::from(tpm::REGISTERS) + 0x40, 7u32) } else { (0, 6) };
        (b"TPM2", 4, [&[0; 4][..], &control.to_le_bytes(), &start.to_le_bytes(), &[0; 12], &LOG_LEN.to_le_bytes(), &[0; 8]].concat())
    };
    // The address of the log is the last of both.
    let last = HEADER + body.len() as u32 - 8;
    let at = w.table(sign, revision, &model, &body, |files, at| files.point(at + last, 8, LOG));
    w.list.push(at);
}

/// The table of the identifier of generation: its address is in a number that the firmware fills, and the same address comes back to us.
fn generation(w: &mut Writer, id: &[u8; 16]) {
    use aml::*;
    const ID: u32 = 40; // Where it is in its page, so that a firmware that looks for tables does not take it for one.
    let mut page = vec![0; 0x1000];
    page[ID as usize..][..id.len()].copy_from_slice(id);
    w.files.extra(GENERATION, page, 0x1000);
    let body = all([
        name("VGIA", dword(0)),
        scope(
            "\\_SB",
            [device(
                "VGEN",
                [
                    name("_HID", text("QEMUVGID")),
                    name("_CID", text("VM_Gen_Counter")),
                    name("_DDN", text("VM_Gen_Counter")),
                    method("_STA", 0, false, [store(int(0xf), local(0)), if_(equal(path("VGIA"), int(0)), [store(int(0), local(0))]), ret(local(0))]),
                    method(
                        "ADDR",
                        0,
                        false,
                        [
                            store(package_of(2, []), local(0)),
                            store(add(path("VGIA"), int(ID.into()), nowhere()), index(local(0), int(0), nowhere())),
                            store(int(0), index(local(0), int(1), nowhere())),
                            ret(local(0)),
                        ],
                    ),
                ],
            )],
        ),
        method("\\_GPE._E05", 0, false, [notify(path("\\_SB.VGEN"), int(0x80))]),
    ]);
    // After the name (1 and 4 bytes) and the code of a number of 4.
    let at = w.table(b"SSDT", 1, b"VMGENID\0", &body, |files, at| {
        files.back("etc/vmgenid_addr", GENERATION, ID);
        files.point(at + HEADER + 6, 4, GENERATION);
    });
    w.list.push(at);
}

fn clock_page(page: u64) -> Aml {
    use aml::*;
    let place = range64_fixed(Range::Memory { kept: true, written: false }, page, page | 0xfff);
    scope(
        "\\_SB",
        [device(
            "VCLK",
            [name("_HID", text("AMZNC10C")), name("_CID", text("VMCLOCK")), name("_DDN", text("VMCLOCK")), name("_STA", int(0xf)), name("_CRS", resources([place]))],
        )],
    )
}
