// Own
//! Writes the files of the tables of a machine described in words, to compare them with those of another program: `tables FOLDER q35|pc [WORD...]`.
//! `packaging/engine/tables.py` has machines written in this way.

use oxhive_engine_tables::machine::*;
use std::error::Error;

fn number(s: &str) -> Result<u64, Box<dyn Error>> {
    Ok(match s.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16)?,
        None => s.parse()?,
    })
}
/// `FIRST-LAST`.
fn span(s: &str) -> Result<Span, Box<dyn Error>> {
    let (first, last) = s.split_once('-').ok_or("a range is FIRST-LAST")?;
    Ok(Span { first: number(first)?, last: number(last)? })
}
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
        "bridge" => (bridge(true, false), false),
        "port" => (bridge(true, true), false),
        "oldport" => (bridge(false, true), false),
        kind => return Err(format!("{kind}?").into()),
    };
    bus.devices.push(Device { devfn, role, plugs, index: parts.next().map_or(Ok(0), str::parse)? });
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut words = std::env::args().skip(1);
    let folder = words.next().ok_or("where?")?;
    let kind = if words.next().ok_or("which?")? == "q35" { Kind::Q35 } else { Kind::I440fx };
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
            "generation" => pc.generation = on,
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
            _ => return Err(format!("{key}?").into()),
        }
    }
    std::fs::create_dir_all(&folder)?;
    for file in oxhive_engine_tables::acpi(&pc).for_firmware() {
        std::fs::write(format!("{folder}/{}", file.name.replace('/', "_")), file.bytes)?;
    }
    Ok(())
}
