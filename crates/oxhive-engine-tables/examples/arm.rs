// Own
//! Writes the device tree of an ARM machine described in words, and with `tables=FOLDER` its tables of ACPI, to compare them with those of another program: `arm FILE [WORD...]`.
//! `packaging/engine/tables.py` has machines written in this way.

mod words;

use oxhive_engine_tables::arm::*;
use oxhive_engine_tables::arm_acpi::{Told, acpi};
use oxhive_engine_tables::machine::{Root, Span, Tpm, TpmKind};
use std::error::Error;
use words::{Parts, memory, number};

/// `AT+SIZE`.
fn span(s: &str) -> Result<Span, Box<dyn Error>> {
    let (at, len) = s.split_once('+').ok_or("a place is AT+SIZE")?;
    Ok(Span::of(number(at)?, number(len)?).ok_or("that place cannot be")?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut words = std::env::args().skip(1);
    let file = words.next().ok_or("where?")?;
    let seeds = Seeds { place: [1; 8], random: [2; 32] };
    let mut told = Told::default();
    let mut parts = Parts::default();
    let mut tables = None;
    let mut m = Virt {
        cores: Vec::new(),
        model: "arm,cortex-a15".into(),
        wide: false,
        counters: true,
        topology: true,
        gic: Gic::V2 { messages: true },
        hypervisor: false,
        secure: false,
        second_timer: false,
        edges: false,
        calls: Some(Calls::Hvc),
        untold: false,
        memory: Vec::new(),
        distances: Vec::new(),
        config: span("0x4010000000+0x10000000")?,
        high: Some(span("0x8000000000+0x8000000000")?),
        smmu: false,
        guarded: vec![(0, 0xff)],
        iommu: None,
        events: false,
        second_serial: false,
        start: None,
        seeds: Some([seeds; 2]),
    };
    let words: Vec<String> = words.collect();
    for word in &words {
        let (key, value) = word.split_once('=').ok_or("a word is KEY=VALUE")?;
        let on = value == "on";
        match key {
            // AFFINITY:SOCKET.CLUSTER.CORE.THREAD[:NODE]
            "cpu" => {
                let mut parts = value.split(':');
                let affinity = number(parts.next().ok_or("an affinity")?)?;
                let place: Vec<u32> = parts.next().ok_or("a place")?.split('.').map(str::parse).collect::<Result<_, _>>()?;
                let place = place.try_into().map_err(|_| "a place has four numbers")?;
                m.cores.push(Core { affinity, place, node: parts.next().map(str::parse).transpose()? });
            }
            "model" => (m.model, m.wide) = (value.into(), value != "arm,cortex-a15"),
            "counters" => m.counters = on,
            "topology" => m.topology = on,
            "untold" => m.untold = on,
            // `2`, `2-` without messages, `3` or `4`, `3-` without ITS.
            "gic" => {
                m.gic = if value.starts_with('2') {
                    Gic::V2 { messages: value == "2" }
                } else {
                    Gic::V3 { redistributors: vec![span("0x80a0000+0xf60000")?], its: !value.ends_with('-'), fourth: value.starts_with('4') }
                }
            }
            "redistributors" => {
                if let Gic::V3 { redistributors, .. } = &mut m.gic {
                    redistributors.push(span(value)?);
                }
            }
            "hypervisor" => m.hypervisor = on,
            "secure" => m.secure = on,
            "timer" => m.second_timer = on,
            "edges" => m.edges = on,
            "calls" => {
                m.calls = match value {
                    "hvc" => Some(Calls::Hvc),
                    "smc" => Some(Calls::Smc),
                    _ => None,
                }
            }
            // AT+SIZE[:NODE]
            "memory" => {
                let (at, node) = value.split_once(':').map_or((value, None), |(a, n)| (a, Some(n)));
                m.memory.push((span(at)?, node.map(str::parse).transpose()?));
            }
            "distances" => m.distances = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "config" => m.config = span(value)?,
            "high" => m.high = if value == "off" { None } else { Some(span(value)?) },
            // What follows is only for the tables.
            "tables" => tables = Some(value),
            "clusters" => told.clusters = on,
            "area" => told.area = Some(span(value)?),
            "tpm" => told.tpm = Some((Tpm { kind: TpmKind::Tis, asks: false }, number(value)? as u32)),
            "events" => m.events = on,
            "flash" => told.flash = on,
            "routes" => told.routes = on,
            "errors" => told.errors = on,
            // The identifier of the device; and the buses that go by it, `FIRST-LAST,...`.
            "iommu" => m.iommu = Some(number(value)? as u16),
            "behind" => told.behind = value.split(',').map(|s| words::span(s).map(|s| (s.first as u8, s.last as u8))).collect::<Result<_, _>>()?,
            "slots" => told.slots = value.parse()?,
            "maker" => told.maker = value.as_bytes().try_into()?,
            "table" => told.model = value.as_bytes().try_into()?,
            // The identifiers that go by the SMMU, `FIRST-LAST,...`.
            "guarded" => m.guarded = value.split(',').map(|s| words::span(s).map(|s| (s.first as u32, s.last as u32))).collect::<Result<_, _>>()?,
            // FIRST-LAST[:NODE], its buses.
            "root" => {
                let (buses, node) = value.split_once(':').map_or((value, None), |(b, n)| (b, Some(n)));
                let (first, last) = buses.split_once('-').ok_or("two buses")?;
                told.roots.push(Root { buses: (first.parse()?, last.parse()?), node: node.map(str::parse).transpose()?, ..Root::default() });
            }
            "smmu" => m.smmu = on,
            "serial" => m.second_serial = on,
            "line" => m.start.get_or_insert_default().line = value.into(),
            "initrd" => m.start.get_or_insert_default().initrd = Some(span(value)?),
            _ if memory(&mut parts, key, value)? => {}
            _ => return Err(format!("{key}?").into()),
        }
    }
    (told.nvdimms, told.far, told.initiators) = (parts.nvdimms, parts.far, parts.initiators);
    if m.cores.is_empty() {
        m.cores.push(Core { affinity: 0, place: [0; 4], node: None });
    }
    if m.memory.is_empty() {
        m.memory.push((span("0x40000000+0x8000000")?, None));
    }
    std::fs::write(file, tree(&m))?;
    if let Some(folder) = tables {
        std::fs::create_dir_all(folder)?;
        for file in acpi(&m, &told).for_firmware() {
            std::fs::write(format!("{folder}/{}", file.name.replace('/', "_")), file.bytes)?;
        }
    }
    Ok(())
}
