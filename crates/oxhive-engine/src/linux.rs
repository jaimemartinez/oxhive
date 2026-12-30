// Own
//! A Linux kernel that begins without firmware: `-kernel`, `-initrd` and `-append`. What a firmware would have left done is done here: the first registers of the board (`Pc::without_firmware`), and the tables of ACPI in their place.
use oxhive_engine_base::Refused;
use oxhive_engine_boards::Pc as Board;
use oxhive_engine_boot::given::Kernel;
use oxhive_engine_boot::linux::{self, Start, TABLES};
use oxhive_engine_tables::{acpi, machine::*};

/// Where `Pc::without_firmware` leaves the configuration of PCI Express.
const CONFIG: u64 = 0xb000_0000;
const CONFIG_LEN: u64 = 256 << 20;

/// Puts it in the memory after a reset, and says how the first processor begins. `reserved` is what the kernel of the node takes of the addresses of the guest.
pub fn load(given: &Kernel, pc: &Board, q35: bool, cpus: u32, reserved: (u64, u64)) -> Result<Start, Refused> {
    if given.tree.is_some() || given.shim.is_some() {
        return Err(Refused::new("-dtb and -shim need a firmware"));
    }
    if q35 && pc.below > CONFIG {
        return Err(Refused::new("a kernel without firmware needs that no memory is where the configuration goes"));
    }
    pc.without_firmware();
    let memory = pc.machine.memory();
    let bytes = tables(pc.below, pc.serials.len(), pc.hpet.is_some(), q35, cpus)?;
    memory.write(TABLES, &bytes).map_err(|_| Refused::new("there is no memory for the tables of ACPI"))?;
    let config = q35.then_some((CONFIG, CONFIG_LEN));
    let map = linux::map(pc.below, pc.above, &config.into_iter().chain([reserved]).collect::<Vec<_>>());
    linux::load(&memory, &map, &*given.kernel, given.disk.as_deref(), &given.line, Some(TABLES))
}

/// Their bytes for `TABLES`. The first is the root pointer.
fn tables(below: u64, serials: usize, hpet: bool, q35: bool, cpus: u32) -> Result<Vec<u8>, Refused> {
    let mut it = Pc::new(if q35 { Kind::Q35 } else { Kind::I440fx }, cpus);
    it.low_hole.first = below;
    // Nobody is there to wake it up from sleep, and none of these has its registers here yet.
    (it.s3, it.s4, it.smm, it.fw_cfg, it.pci_plug, it.processor_plug, it.hpet) = (false, None, false, 0, false, false, hpet);
    it.express = Span::of(CONFIG, CONFIG_LEN).filter(|_| q35);
    let ports = [(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)].into_iter().zip(1..).take(serials).map(|((port, irq), number)| Isa::Serial { number, port, irq });
    let south = Role::South([Isa::Clock].into_iter().chain(ports).collect());
    it.root.devices = [(0, Role::Plain), (if q35 { 0xf8 } else { 8 }, south)].map(|(devfn, role)| Device { devfn, role, plugs: false, index: 0 }).into();
    let placed = acpi(&it).placed(TABLES as u32).filter(|p| p.bytes.len() <= 0x1_0000);
    Ok(placed.ok_or_else(|| Refused::new("the tables of ACPI do not fit where a kernel without firmware looks for them"))?.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_fit_and_begin_with_the_root() {
        for (q35, cpus) in [(true, 1), (true, 128), (false, 2)] {
            let bytes = tables(0x8000_0000, 4, true, q35, cpus).unwrap();
            assert!(bytes.starts_with(b"RSD PTR ") && bytes[..20].iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0);
        }
    }
}
