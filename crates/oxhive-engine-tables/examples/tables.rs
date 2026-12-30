// Own
//! Writes the files of the tables of a machine described in words, to compare them with those of another program: `tables FOLDER q35|pc|microvm [WORD...]`.
//! `packaging/engine/tables.py` has machines written in this way.

mod words;

use oxhive_engine_tables::machine::*;
use oxhive_engine_tables::microvm::{self, Microvm};
use oxhive_engine_tables::own::Own;
use std::error::Error;
use words::*;

fn isa(s: &str) -> Result<Isa, Box<dyn Error>> {
    let drive = |s| match s {
        '4' => Some(Drive::K1440),
        '2' => Some(Drive::K1200),
        '8' => Some(Drive::K2880),
        _ => None,
    };
    Ok(match s {
        "clock" => Isa::Clock,
        "keyboard" => Isa::Keyboard,
        "serial1" => Isa::Serial { number: 1, port: 0x3f8, irq: 4 },
        "serial2" => Isa::Serial { number: 2, port: 0x2f8, irq: 3 },
        "serial3" => Isa::Serial { number: 3, port: 0x3e8, irq: 4 },
        "serial4" => Isa::Serial { number: 4, port: 0x2e8, irq: 3 },
        "parallel" => Isa::Parallel { number: 1, port: 0x378, irq: 7 },
        "panic" => Isa::Panic { port: 0x505 },
        "tpm" => Isa::Tpm,
        "kcs" => Isa::Ipmi { how: Ipmi::Kcs, port: 0xca2, irq: Some(5) },
        "bt" => Isa::Ipmi { how: Ipmi::Bt, port: 0xe4, irq: None },
        "smc" => Isa::Smc { port: 0x300, irq: 6 },
        _ => {
            let mut drives = s.strip_prefix("floppy").ok_or(format!("{s}?"))?.chars().map(drive);
            Isa::Floppy([drives.next().flatten(), drives.next().flatten()])
        }
    })
}
/// `[BRIDGE/...]SLOT.FUNCTION:KIND[:INDEX]`.
fn device(root: &mut Bus, s: &str) -> Result<(), Box<dyn Error>> {
    let mut parts = s.split(':');
    let place = |s: &str| -> Result<u8, Box<dyn Error>> {
        let (slot, function) = s.split_once('.').ok_or("a place is SLOT.FUNCTION")?;
        Ok(slot.parse::<u8>()? << 3 | function.parse::<u8>()?)
    };
    let mut way: Vec<u8> = parts.next().unwrap_or_default().split('/').map(place).collect::<Result<_, _>>()?;
    let devfn = way.pop().ok_or("without a place")?;
    let mut bus = root;
    for step in way {
        bus = bus.devices.iter_mut().find_map(|d| if let (true, Role::Bridge(b)) = (d.devfn == step, &mut d.role) { Some(b) } else { None }).ok_or("no such bridge")?;
    }
    let bridge = |plug, express| Role::Bridge(Bus { plug, express, devices: Vec::new() });
    let (role, plugs) = match parts.next().unwrap_or_default() {
        "plugs" => (Role::Plain, true),
        "fixed" => (Role::Plain, false),
        "vga" => (Role::Screen, false),
        "ipmi" => (Role::Smbus(0), false),
        "bridge" => (bridge(true, false), false),
        "port" => (bridge(true, true), false),
        "oldport" => (bridge(false, true), false),
        kind => return Err(format!("{kind}?").into()),
    };
    bus.devices.push(Device { devfn, role, plugs, index: parts.next().map_or(Ok(0), str::parse)? });
    Ok(())
}

/// The machine without the old parts of a PC.
fn small(folder: &str, words: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let mut m = Microvm::new(1);
    for word in words {
        let (key, value) = word.split_once('=').ok_or("a word is KEY=VALUE")?;
        let on = value == "on";
        match key {
            "cpus" => m.processors = Microvm::new(value.parse()?).processors,
            "acpi" => m.acpi = on,
            "ioapic2" => m.second_ioapic = on,
            "usb" => m.usb = on,
            "pci" => m.pci = Some(span(value)?),
            "errors" => m.errors = Some(number(value)?),
            "virtio" => m.virtio = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "isa" => m.isa = value.split(',').map(isa).collect::<Result<_, _>>()?,
            _ => return Err(format!("{key}?").into()),
        }
    }
    std::fs::create_dir_all(folder)?;
    std::fs::write(format!("{folder}/etc_fdt"), microvm::tree(&m))?;
    if m.acpi {
        for file in microvm::acpi(&m).for_firmware() {
            std::fs::write(format!("{folder}/{}", file.name.replace('/', "_")), file.bytes)?;
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut words = std::env::args().skip(1);
    let folder = words.next().ok_or("where?")?;
    let kind = words.next().ok_or("which?")?;
    if kind == "microvm" {
        return small(&folder, words);
    }
    let kind = if kind == "q35" { Kind::Q35 } else { Kind::I440fx };
    let mut pc = Pc::new(kind, 1);
    let fixed = |devfn, role| Device { devfn, role, plugs: false, index: 0 };
    // As the original without anything else, before its firmware has run, with 128 MiB.
    pc.power = 0;
    pc.low_hole.first = 0x800_0000;
    if kind == Kind::Q35 {
        pc.express = Span::of(0xb000_0000, 1 << 28);
        pc.high_hole = Span::of(1 << 32, 32 << 30);
        pc.root.devices = vec![fixed(0, Role::Plain), fixed(0xf8, Role::South(vec![Isa::Clock, Isa::Keyboard])), fixed(0xfa, Role::Plain), fixed(0xfb, Role::Plain)];
    } else {
        pc.high_hole = Span::of(1 << 32, 2 << 30);
        let isa = vec![Isa::Clock, Isa::Floppy([None; 2]), Isa::Keyboard];
        pc.root.devices = vec![fixed(0, Role::Plain), fixed(8, Role::South(isa)), fixed(9, Role::Plain), fixed(0xb, Role::Plain)];
        pc.root.plug = true;
    }
    let mut parts = Parts::default();
    for word in words {
        let (key, value) = word.split_once('=').ok_or("a word is KEY=VALUE")?;
        let on = value == "on";
        match key {
            "cpus" => pc.processors = Pc::new(kind, value.parse()?).processors,
            // APIC, node, and whether it is there.
            "cpu" => {
                let p: Vec<&str> = value.split(',').collect();
                pc.processors.push(Processor { apic: p[0].parse()?, node: p[1].parse()?, present: p[2] == "on" });
            }
            "slots" => pc.memory_slots = value.parse()?,
            // FILE[:FIELD:VALUE...]; with `whole` first if it has its header.
            "table" => {
                let mut p = value.split(':');
                let mut own = Own::default();
                while let Some(field) = p.next() {
                    if field == "whole" {
                        own.whole = true;
                        continue;
                    }
                    let what = p.next().ok_or("a field and its value")?;
                    match field {
                        "from" => own.content = std::fs::read(what)?,
                        "sig" => own.sign = Some(what.into()),
                        "rev" => own.revision = Some(what.parse()?),
                        "oem_id" => own.maker = Some(what.into()),
                        "oem_table_id" => own.model = Some(what.into()),
                        "oem_rev" => own.model_revision = Some(what.parse()?),
                        "asl_compiler_id" => own.compiler = Some(what.into()),
                        _ => own.compiler_revision = Some(what.parse()?),
                    }
                }
                let (table, warning) = own.table()?;
                warning.iter().for_each(|w| eprintln!("{w}"));
                pc.others.push(table);
            }
            "vmbus" => pc.vmbus = Some(value.parse()?),
            // The root of CXL and where its registers are, and FIRST-LAST:STEP:TARGETS.
            "bridge" => {
                let (id, at) = value.split_once(',').ok_or("two numbers")?;
                pc.cxl.get_or_insert_default().bridges.push((whole(id)?, number(at)?));
                pc.roots.push(Root { buses: (whole(id)?, whole(id)?), cxl: true, ..Root::default() });
            }
            "window" => {
                let p: Vec<&str> = value.split(':').collect();
                pc.cxl.get_or_insert_default().windows.push(Window { place: span(p[0])?, step: whole(p[1])?, targets: many(p[2])? });
            }
            // FIRST-LAST[:NODE], its buses.
            "root" => {
                let (buses, node) = value.split_once(':').map_or((value, None), |(b, n)| (b, Some(n)));
                let (first, last) = buses.split_once('-').ok_or("two buses")?;
                pc.roots.push(Root { buses: (first.parse()?, last.parse()?), node: node.map(str::parse).transpose()?, ..Root::default() });
            }
            "errors" => pc.errors = Some(number(value)?),
            "area" => pc.memory_area = Some(span(value)?),
            "node" => pc.nodes.push(value.split(',').filter(|s| !s.is_empty()).map(span).collect::<Result<_, _>>()?),
            "distances" => pc.distances = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "power" => pc.power = number(value)?.try_into()?,
            "smm" => pc.smm = on,
            "smi" => pc.processor_smi = on,
            "pic" => pc.pic = on,
            "hpet" => pc.hpet = on,
            "s3" => pc.s3 = on,
            "s4" => pc.s4 = on.then_some(2),
            "uid" => pc.root_id = value.parse()?,
            "low" => pc.low_hole = span(value)?,
            "high" => pc.high_hole = Some(span(value)?),
            "plug" => pc.pci_plug = on,
            "rootplug" => pc.root.plug = on,
            "fwcfg" => pc.fw_cfg = value.parse()?,
            "maker" => pc.maker = value.as_bytes().try_into()?,
            "model" => pc.model = value.as_bytes().try_into()?,
            "generation" => pc.generation = on.then_some([0; 16]),
            "clock" => pc.clock_page = Some(number(value)?),
            "ppi" => pc.tpm = pc.tpm.map(|t| Tpm { asks: on, ..t }),
            "tpm" => {
                let kind = match value {
                    "old" => TpmKind::Old,
                    "tis" => TpmKind::Tis,
                    _ => TpmKind::Crb,
                };
                pc.tpm = Some(Tpm { kind, asks: true });
            }
            "isa" => {
                let new = value.split(',').map(isa).collect::<Result<Vec<_>, _>>()?;
                pc.root.devices.iter_mut().for_each(|d| if let Role::South(isa) = &mut d.role { *isa = new.clone() });
            }
            "without" => pc.root.devices.retain(|d| !value.split(',').any(|v| v == format!("{:x}", d.devfn))),
            "dev" => device(&mut pc.root, value)?,
            _ if memory(&mut parts, key, value)? => {}
            _ => return Err(format!("{key}?").into()),
        }
    }
    (pc.nvdimms, pc.iommu, pc.far, pc.initiators) = (parts.nvdimms, parts.iommu, parts.far, parts.initiators);
    std::fs::create_dir_all(&folder)?;
    for file in oxhive_engine_tables::acpi(&pc).for_firmware() {
        std::fs::write(format!("{folder}/{}", file.name.replace('/', "_")), file.bytes)?;
    }
    Ok(())
}
