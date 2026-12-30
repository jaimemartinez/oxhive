// Own
//! A Linux kernel that begins without firmware: `-kernel`, `-initrd` and `-append`. What a firmware would have left done is done here: the first registers of the board (`Pc::without_firmware`), and the tables of ACPI in their place.
use crate::boards;
use crate::numa::Nodes;
use oxhive_engine_base::Refused;
use oxhive_engine_boards::Pc as Board;
use oxhive_engine_boot::given::Kernel;
use oxhive_engine_boot::linux::{self, Start, TABLES};
use oxhive_engine_tables::smbios::placed;
use oxhive_engine_tables::{acpi, machine::*};

/// Where `Pc::without_firmware` leaves the configuration of PCI Express.
const CONFIG: u64 = 0xb000_0000;
const CONFIG_LEN: u64 = 256 << 20;
/// For all the tables, from `TABLES` on.
const ROOM: usize = 0x1_0000;

/// Puts it in the memory after a reset, and says how the first processor begins. `reserved` is what the kernel of the node takes of the addresses of the guest.
pub fn load(given: &Kernel, pc: &Board, q35: bool, cpus: &[u32], nodes: &Nodes, reserved: (u64, u64), smbios: [Vec<u8>; 2]) -> Result<Start, Refused> {
    if given.tree.is_some() || given.shim.is_some() {
        return Err(Refused::new("-dtb and -shim need a firmware"));
    }
    if q35 && pc.below > CONFIG {
        return Err(Refused::new("a kernel without firmware needs that no memory is where the configuration goes"));
    }
    pc.without_firmware();
    let memory = pc.machine.memory();
    let bytes = with_smbios(tables(pc, q35, cpus, nodes)?, smbios)?;
    memory.write(TABLES, &bytes).map_err(|_| Refused::new("there is no memory for the tables of ACPI"))?;
    let config = q35.then_some((CONFIG, CONFIG_LEN));
    let map = linux::map(pc.below, pc.above, &config.into_iter().chain([reserved]).collect::<Vec<_>>());
    linux::load(&memory, &map, &*given.kernel, given.disk.as_deref(), &given.line, Some(TABLES))
}

/// And after them those of SMBIOS, whose first bytes a system looks for in the same 64 KiB.
fn with_smbios(mut acpi: Vec<u8>, smbios: [Vec<u8>; 2]) -> Result<Vec<u8>, Refused> {
    acpi.resize(acpi.len().next_multiple_of(16), 0);
    let bytes = placed(smbios, TABLES as u32 + acpi.len() as u32);
    if acpi.len() + bytes.len() > ROOM {
        return Err(Refused::new("the tables of SMBIOS do not fit where a kernel without firmware looks for them"));
    }
    acpi.extend(bytes);
    Ok(acpi)
}

/// Their bytes for `TABLES`. The first is the root pointer.
fn tables(pc: &Board, q35: bool, cpus: &[u32], nodes: &Nodes) -> Result<Vec<u8>, Refused> {
    let mut it = Pc::new(if q35 { Kind::Q35 } else { Kind::I440fx }, cpus.len() as u32);
    it.processors.iter_mut().zip(cpus).for_each(|(p, id)| p.apic = *id);
    it.processors.iter_mut().zip(&nodes.of).for_each(|(p, node)| p.node = *node);
    nodes.tell(&mut it, pc.below);
    it.low_hole.first = pc.below;
    // Nobody is there to wake it up from sleep, and none of these has its registers here yet.
    (it.s3, it.s4, it.smm, it.fw_cfg, it.processor_plug, it.hpet) = (false, None, false, 0, false, pc.hpet.is_some());
    it.express = Span::of(CONFIG, CONFIG_LEN).filter(|_| q35);
    let ports = [(0x3f8, 4), (0x2f8, 3), (0x3e8, 4), (0x2e8, 3)].into_iter().zip(1..).take(pc.serials.len()).map(|((port, irq), number)| Isa::Serial { number, port, irq });
    boards::buses(pc, &pc.found(), [Isa::Clock].into_iter().chain(ports).collect(), &mut it);
    let placed = acpi(&it).placed(TABLES as u32).filter(|p| p.bytes.len() <= ROOM);
    Ok(placed.ok_or_else(|| Refused::new("the tables of ACPI do not fit where a kernel without firmware looks for them"))?.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Part;
    use oxhive_engine_boards::Wanted;

    #[test]
    fn they_fit_and_begin_with_the_root() {
        for (q35, cpus) in [(true, 1), (true, 128), (false, 2)] {
            let make = if q35 { oxhive_engine_boards::q35 } else { oxhive_engine_boards::i440fx };
            let memory = vec![Part { start: 0, len: 1 << 28, file: None, read_only: false }];
            let mut pc = make(Wanted { memory, serials: 4, held: true, acpi_plugs: true, ..Wanted::default() }).unwrap();
            pc.ready().unwrap();
            let bytes = tables(&pc, q35, &(0..cpus).collect::<Vec<_>>(), &Nodes::default()).unwrap();
            let whole = with_smbios(bytes.clone(), [[&b"_SM3_\0\x18\x03\0\0\x01\0"[..], &[0; 12]].concat(), vec![7; 40]]).unwrap();
            let at = whole.chunks(16).position(|c| c.starts_with(b"_SM3_")).unwrap() * 16;
            assert!(at >= bytes.len() && whole.starts_with(&bytes) && whole.ends_with(&[7; 40]));
            assert!(bytes.starts_with(b"RSD PTR ") && bytes[..20].iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0);
        }
    }
}
