// Own
//! A Linux kernel that begins without firmware: `-kernel`, `-initrd` and `-append`. What a firmware would have left done is done here: the first registers of the board, and the tables of ACPI.
//!
//! **The tables are written by hand and are the least with which a Linux begins**; those of the crate of tables, that say all that the board has, take their place when they are there.
use acpi_tables::aml::{self, AddressSpace, AddressSpaceCacheable::NotCacheable, EISAName, IO, Name, Package, ResourceTemplate};
use acpi_tables::fadt::{FADTBuilder, Flags};
use acpi_tables::gas::{AccessSize, AddressSpace as Of, GAS};
use acpi_tables::{Aml, mcfg::MCFG, rsdp::Rsdp, sdt::Sdt, xsdt::XSDT};
use oxhive_engine_base::Refused;
use oxhive_engine_boards::Pc;
use oxhive_engine_boot::linux::{self, Start, TABLES, Use};
use std::fs::File;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Linux {
    pub kernel: Arc<File>,
    pub disk: Option<Arc<File>>,
    pub line: String,
}

const WHO: [u8; 6] = *b"OXHIVE";
const WHAT: [u8; 8] = *b"DIRECT  ";
/// Where `Pc::without_firmware` leaves them.
const POWER: u32 = 0x600;
const CONFIG: u64 = 0xb000_0000;
const CONFIG_LEN: u64 = 256 << 20;
/// From the end of the configuration to the first chip.
const HOLE: (u32, u32) = (0xc000_0000, 0xfebf_ffff);

impl Linux {
    /// Puts it in the memory after a reset, and says how the first processor begins. `reserved` is what the kernel of the node takes of the addresses of the guest.
    pub fn load(&self, pc: &Pc, cpus: u32, reserved: (u64, u64)) -> Result<Start, Refused> {
        if pc.below > CONFIG {
            return Err(Refused::new("a kernel without firmware needs that no memory is where the configuration goes"));
        }
        pc.without_firmware();
        let memory = pc.machine.memory();
        let (bytes, first) = tables(u8::try_from(cpus).map_err(|_| Refused::new("a kernel without firmware takes up to 255 processors for now"))?, pc.serials.len());
        memory.write(TABLES, &bytes).map_err(|_| Refused::new("there is no memory for the tables of ACPI"))?;
        let map = linux::map(pc.below, pc.above, &[(CONFIG, CONFIG_LEN), reserved]);
        debug_assert!(map.iter().any(|p| p.kind == Use::Reserved));
        linux::load(&memory, &map, &*self.kernel, self.disk.as_deref(), &self.line, Some(first))
    }
}

fn port(at: u32, bits: u8, access: AccessSize) -> GAS {
    GAS::new(Of::SystemIo, bits, 0, access, at.into())
}

/// Which line of the I/O APIC each pin of the first bus has: the bridge says it with what it has after a reset.
fn line(device: u32, pin: u32) -> u32 {
    16 + if (25..=31).contains(&device) && device != 30 { pin } else if device == 30 { pin + 4 } else { (device + pin) % 4 + 4 }
}

fn device(code: &mut Vec<u8>, name: &str, id: &dyn Aml, more: &[&dyn Aml]) {
    let id = Name::new("_HID".into(), id);
    let mut all: Vec<&dyn Aml> = vec![&id];
    all.extend(more);
    aml::Scope::new("\\_SB_".into(), vec![&aml::Device::new(name.into(), all)]).to_aml_bytes(code);
}

/// Their bytes for `TABLES`, and where the first one is.
fn tables(cpus: u8, serials: usize) -> (Vec<u8>, u64) {
    let mut out = vec![0; 64];
    let mut add = |t: &dyn Aml| {
        out.resize(out.len().next_multiple_of(16), 0);
        let at = TABLES + out.len() as u64;
        t.to_aml_bytes(&mut out);
        at
    };

    let mut code = Vec::new();
    // To turn it off: the kind of sleep 0.
    Name::new("\\_S5_".into(), &Package::new(vec![&0u8, &0u8, &0u8, &0u8])).to_aml_bytes(&mut code);
    let routes: Vec<[u32; 4]> = (0..32).flat_map(|d| (0..4).map(move |p| [d << 16 | 0xffff, p, 0, line(d, p)])).collect();
    let routes: Vec<Package> = routes.iter().map(|r| Package::new(r.iter().map(|n| n as &dyn Aml).collect())).collect();
    let mut routed = aml::PackageBuilder::new();
    routes.iter().for_each(|r| routed.add_element(r));
    let (buses, config) = (AddressSpace::new_bus_number(0u16, 255), IO::new(0xcf8, 0xcf8, 1, 8));
    let (low, high) = (AddressSpace::new_io(0u16, 0xcf7, None), AddressSpace::new_io(0xd00u16, 0xffff, None));
    let (screen, hole) = (AddressSpace::new_memory(NotCacheable, true, 0xa_0000u32, 0xb_ffff, None), AddressSpace::new_memory(NotCacheable, true, HOLE.0, HOLE.1, None));
    let has = ResourceTemplate::new(vec![&buses, &config, &low, &high, &screen, &hole]);
    let old = EISAName::new("PNP0A03");
    let (also, number, one, uses, pins) = (Name::new("_CID".into(), &old), Name::new("_BBN".into(), &0u8), Name::new("_UID".into(), &0u8), Name::new("_CRS".into(), &has), Name::new("_PRT".into(), &routed));
    device(&mut code, "PCI0", &EISAName::new("PNP0A08"), &[&also, &number, &one, &uses, &pins]);
    // Linux only believes the window of the configuration if a device has it.
    let window = aml::Memory32Fixed::new(true, CONFIG as u32, CONFIG_LEN as u32);
    let has = ResourceTemplate::new(vec![&window]);
    device(&mut code, "MCFG", &EISAName::new("PNP0C02"), &[&Name::new("_CRS".into(), &has)]);
    for (n, (at, irq)) in [(0x3f8u16, 4u32), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)].into_iter().take(serials).enumerate() {
        let (ports, irq) = (IO::new(at, at, 1, 8), aml::Interrupt::new(true, true, false, false, irq));
        let has = ResourceTemplate::new(vec![&ports, &irq]);
        device(&mut code, &format!("COM{}", n + 1), &EISAName::new("PNP0501"), &[&Name::new("_UID".into(), &(n as u8 + 1)), &Name::new("_CRS".into(), &has)]);
    }
    let mut d = Sdt::new(*b"DSDT", 36, 2, WHO, WHAT, 1);
    d.append_slice(&code);
    let dsdt = add(&d);

    let mut f = FADTBuilder::new(WHO, WHAT, 1).dsdt_32(dsdt as u32).dsdt_64(dsdt).flag(Flags::Wbinvd).flag(Flags::ProcC1).flag(Flags::SlpButton).flag(Flags::ResetRegSup);
    (f.sci_int, f.pm1a_evt_blk, f.pm1a_cnt_blk, f.pm_tmr_blk, f.gpe0_blk) = (9.into(), POWER.into(), (POWER + 4).into(), (POWER + 8).into(), (POWER + 0x20).into());
    (f.pm1_evt_len, f.pm1_cnt_len, f.pm_tmr_len, f.gpe0_blk_len) = (4, 2, 4, 16);
    (f.x_pm1a_evt_blk, f.x_pm1a_cnt_blk) = (port(POWER, 32, AccessSize::WordAccess), port(POWER + 4, 16, AccessSize::WordAccess));
    (f.x_pm_tmr_blk, f.x_gpe0_blk) = (port(POWER + 8, 32, AccessSize::DwordAccess), port(POWER + 0x20, 128, AccessSize::ByteAccess));
    (f.reset_reg, f.reset_value) = (port(0xcf9, 8, AccessSize::ByteAccess), 0x0f);
    (f.p_lvl2_lat, f.p_lvl3_lat, f.century) = (0xffff.into(), 0xffff.into(), 0x32);
    // There are chips of a PC and a controller of the keyboard; no VGA.
    f.iapc_boot_arch = 0x07.into();
    let fadt = add(&f.finalize());

    let mut m = Sdt::new(*b"APIC", 36, 4, WHO, WHAT, 1);
    m.append_slice(&[0xfee0_0000u32.to_le_bytes(), 1u32.to_le_bytes()].concat());
    for id in 0..cpus {
        m.append_slice(&[0, 8, id, id, 1, 0, 0, 0]);
    }
    // The I/O APIC, from line 0 on; line 0 goes to pin 2, line 9 is of level and high, and an NMI comes by LINT1 of all.
    m.append_slice(&[1, 12, 0, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0]);
    m.append_slice(&[2, 10, 0, 0, 2, 0, 0, 0, 0, 0]);
    m.append_slice(&[2, 10, 0, 9, 9, 0, 0, 0, 0x0d, 0]);
    m.append_slice(&[4, 6, 0xff, 0, 0, 1]);
    let madt = add(&m);

    let mut c = MCFG::new(WHO, WHAT, 1);
    c.add_ecam(CONFIG, 0, 0, 255);
    let mcfg = add(&c);

    let mut all = XSDT::new(WHO, WHAT, 1);
    [fadt, madt, mcfg].into_iter().for_each(|t| all.add_entry(t));
    let all = add(&all);
    let mut first = Vec::new();
    Rsdp::new(WHO, all).to_aml_bytes(&mut first);
    out[..first.len()].copy_from_slice(&first);
    (out, TABLES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_table_adds_up_and_fits() {
        let (bytes, first) = tables(255, 4);
        assert!(first == TABLES && bytes.len() < 0x1_0000, "{}", bytes.len());
        let mut found = Vec::new();
        for at in (64..bytes.len()).step_by(16) {
            let name = &bytes[at..at + 4];
            if [b"DSDT", b"FACP", b"APIC", b"MCFG", b"XSDT"].iter().any(|n| *n == name) {
                let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
                assert_eq!(bytes[at..at + len].iter().fold(0u8, |a, b| a.wrapping_add(*b)), 0, "{name:?}");
                found.push(name.to_vec());
            }
        }
        assert_eq!(found, [b"DSDT", b"FACP", b"APIC", b"MCFG", b"XSDT"]);
    }
}
