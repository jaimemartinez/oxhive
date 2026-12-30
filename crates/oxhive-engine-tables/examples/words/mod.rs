// Own
//! Words that both examples understand. Not all of them are used by each one.
#![allow(dead_code)]

use oxhive_engine_tables::machine::*;
use std::error::Error;

pub fn number(s: &str) -> Result<u64, Box<dyn Error>> {
    Ok(match s.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16)?,
        None => s.parse()?,
    })
}
/// `FIRST-LAST`.
pub fn span(s: &str) -> Result<Span, Box<dyn Error>> {
    let (first, last) = s.split_once('-').ok_or("a range is FIRST-LAST")?;
    Ok(Span { first: number(first)?, last: number(last)? })
}
/// Numbers with commas.
pub fn many<T: TryFrom<u64>>(s: &str) -> Result<Vec<T>, Box<dyn Error>> {
    s.split(',').map(|n| T::try_from(number(n)?).map_err(|_| format!("{n} is too much").into())).collect()
}
pub fn whole<T: TryFrom<u64>>(s: &str) -> Result<T, Box<dyn Error>> {
    many(s)?.pop().ok_or_else(|| "without a number".into())
}
/// `intel:BITS`, `amd:ID` or `virtio:ID:FIRST-LAST...`, and with `:remaps`, `:ports` or `:wide`.
fn iommu(s: &str) -> Result<Iommu, Box<dyn Error>> {
    let p: Vec<&str> = s.split(':').collect();
    let has = |what| p.contains(&what);
    let n = p.get(1).ok_or("without its number")?;
    Ok(match p[0] {
        "intel" => Iommu::Intel { bits: whole(n)?, remaps: has("remaps"), ports: has("ports"), seen: Vec::new() },
        "amd" => Iommu::Amd { device: whole(n)?, remaps: has("remaps"), wide: has("wide"), seen: Vec::new() },
        _ => {
            let buses = p[2..].iter().map(|b| span(b).map(|s| (s.first as u8, s.last as u8))).collect::<Result<_, _>>()?;
            Iommu::Virtio { device: whole(n)?, buses }
        }
    })
}
/// `ID[:port|old,FIRST,LAST]`.
fn seen(s: &str) -> Result<Seen, Box<dyn Error>> {
    let (id, behind) = s.split_once(':').map_or((s, None), |(id, b)| (id, b.split_once(',')));
    let behind = match behind {
        None => Behind::Nothing,
        Some((kind, buses)) => {
            let b: Vec<u8> = many(buses)?;
            if kind == "old" { Behind::Old { first: b[0], last: b[1] } } else { Behind::Port { first: b[0], last: b[1], inside: Vec::new() } }
        }
    };
    Ok(Seen { id: whole(id)?, behind })
}
/// What there is in a PC and in an ARM machine.
#[derive(Default)]
pub struct Parts {
    pub nvdimms: Nvdimms,
    pub iommu: Option<Iommu>,
    pub far: Option<Distances>,
    pub initiators: Vec<Initiator>,
}
/// Words of the memory: `nvdimms=SLOTS[,cpu|memory]`, `module=SLOT:NODE:FIRST-LAST[:unarmed]`, `near=NODE[,NODE]`, `asks=NODES`, `asked=NODES`,
/// `iommu=` and `seen=` as above, `speed=LEVEL,WHAT,BASE,ENTRIES`, `cache=NODE,SIZE,LEVELS,LEVEL,PLACES,WRITES,LINE` and `initiator=NODE,ID`.
pub fn memory(pc: &mut Parts, key: &str, value: &str) -> Result<bool, Box<dyn Error>> {
    match key {
        "nvdimms" => {
            let (slots, kept) = value.split_once(',').map_or((value, None), |(s, k)| (s, Some(if k == "cpu" { Flush::Processor } else { Flush::Memory })));
            pc.nvdimms.slots = whole(slots)?;
            pc.nvdimms.flushed = kept;
        }
        "module" => {
            let p: Vec<&str> = value.split(':').collect();
            pc.nvdimms.modules.push(Nvdimm { slot: whole(p[0])?, node: whole(p[1])?, place: span(p[2])?, unarmed: p.len() > 3 });
        }
        "iommu" => pc.iommu = Some(iommu(value)?),
        "seen" => {
            if let Some(Iommu::Intel { seen: all, .. } | Iommu::Amd { seen: all, .. }) = &mut pc.iommu {
                all.push(seen(value)?);
            }
        }
        "initiator" => {
            let n: Vec<u32> = many(value)?;
            pc.initiators.push(Initiator { node: n[0], who: Who::Pci(n[1] as u16) });
        }
        "near" | "asks" | "asked" | "speed" | "cache" => {
            let far = pc.far.get_or_insert_default();
            let n: Vec<u64> = many(value)?;
            match key {
                "near" => far.memories.push((n[0] as u32, n.get(1).map(|n| *n as u32))),
                "asks" => far.initiators = many(value)?,
                "asked" => far.targets = many(value)?,
                "speed" => far.speeds.push(Speed { level: n[0] as u8, what: n[1] as u8, base: n[2], entries: n[3..].iter().map(|n| *n as u16).collect() }),
                _ => far.caches.push(Cache { node: n[0] as u32, size: n[1], levels: n[2] as u8, level: n[3] as u8, places: n[4] as u8, writes: n[5] as u8, line: n[6] as u16 }),
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
