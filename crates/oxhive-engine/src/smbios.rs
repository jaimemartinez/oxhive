// Spec: docs/engine-specs/smbios.md
//! What the machine says of itself in SMBIOS (`dmidecode`): what is asked for with `-smbios`, and the two files that a firmware reads, or the same in memory for a kernel without firmware.
use crate::cpu;
use crate::line::Values;
use oxhive_engine_base::Refused;
use oxhive_engine_boards::board::Smbios;
use oxhive_engine_boards::{Pc, Version};
use oxhive_engine_pci::{Bus, Link};
use oxhive_engine_tables::machine::Span;
use oxhive_engine_tables::smbios::{About, Asked, Entry, Seat, smbios};

/// Their names in fw_cfg: where the guest looks first, and the rest.
pub const FILES: [&str; 2] = ["etc/smbios/smbios-anchor", "etc/smbios/smbios-tables"];
/// The largest module of memory that is told, as in the boards of now.
const MODULE: u64 = 2047 << 40;

#[derive(Clone, Default)]
pub struct Wanted {
    asked: Asked,
    entry: Option<Entry>,
    said: bool,
}

impl Wanted {
    /// Whether there was any.
    pub fn is_asked(&self) -> bool {
        self.said
    }
    /// One `-smbios`.
    pub fn read(&mut self, v: &Values) -> Result<(), String> {
        self.said = true;
        let read = |path: &str| std::fs::read(path).map_err(|e| format!("{path}: {}", crate::chars::plain(&e)));
        let rest = |but: &str| v.0.iter().filter(|(k, _)| k != but).map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>();
        if let Some(path) = v.get("file") {
            if let Some((k, _)) = rest("file").first() {
                return Err(format!("Invalid parameter '{k}'"));
            }
            return self.asked.file(std::fs::read(path).map_err(|_| format!("Cannot read SMBIOS file {path}"))?, path);
        }
        let kind = v.get("type").ok_or("Must specify type= or file=")?;
        let kind = kind.parse::<u64>().map_err(|_| "Parameter 'type' expects a number")?;
        self.asked.fields(u8::try_from(kind).map_err(|_| "out of range!")?, &rest("type"), &read)
    }
    /// `-machine smbios-entry-point-type=`.
    pub fn entry(&mut self, text: &str) -> Result<(), String> {
        self.entry = Some(match text {
            "32" => Entry::Old,
            "64" => Entry::New,
            "auto" => Entry::Auto,
            _ => return Err(format!("Parameter 'smbios-entry-point-type' does not accept value '{text}'")),
        });
        Ok(())
    }
}

/// Where the guest looks first, and the rest. When the machine has all its devices.
pub fn made(pc: &Pc, wanted: &Wanted, version: Option<Version>, uuid: [u8; 16], cpus: &cpu::About) -> Result<[Vec<u8>; 2], Refused> {
    let express = pc.seats().next().is_some_and(|(s, _)| s.link == Link::Root);
    // A guest has them written down, and a system ties its licence to them: they are those of the machine that it takes this one for.
    let product = if express { "Standard PC (Q35 + ICH9, 2009)" } else { "Standard PC (i440FX + PIIX, 1996)" };
    let version = version.unwrap_or(if express { Version::LAST_Q35 } else { Version::LAST_PC });
    let entry = match version.smbios() {
        Some(32) => Entry::Old,
        Some(64) => Entry::New,
        _ => Entry::Auto,
    };
    let [sockets, cores, threads] = cpus.shape;
    let about = About {
        maker: "QEMU".into(),
        product: product.into(),
        version: version.to_string(),
        uuid,
        entry: wanted.entry.unwrap_or(entry),
        sockets,
        cores,
        threads,
        processor: cpus.says,
        family: 1,
        memory: pc.below + pc.above,
        module: version.smbios_piece().unwrap_or(MODULE),
        areas: [Span::of(0, pc.below), Span::of(1 << 32, pc.above)].into_iter().flatten().collect(),
        ipmi: Vec::new(),
    };
    let find = |id: &str| match pc.seats().find(|(_, slot)| slot.name() == id) {
        None => Seat::None,
        Some((s, _)) if s.bus == Bus::ROOT => Seat::Root(s.devfn),
        Some(_) => Seat::Behind,
    };
    smbios(&about, &wanted.asked, &find).map(|(first, rest)| [first, rest]).map_err(Refused::new)
}

/// The same of a board that is no PC, by what it says of itself.
pub fn of_board(says: &Smbios, name: &str, w: &crate::boards::Wanted, memory: u64) -> Result<[Vec<u8>; 2], Refused> {
    let [sockets, cores, threads] = w.shape.three();
    let program = crate::orders::architecture();
    let about = About {
        maker: "QEMU".into(),
        product: "QEMU Virtual Machine".into(),
        version: if says.version.is_empty() { name } else { says.version }.into(),
        uuid: w.uuid,
        entry: w.smbios.entry.unwrap_or(Entry::New),
        sockets,
        cores,
        threads,
        processor: [0; 2],
        family: says.family.iter().find(|(p, _)| *p == program).map_or(1, |(_, n)| *n),
        memory,
        module: says.module,
        areas: Span::of(says.memory, memory).into_iter().collect(),
        ipmi: Vec::new(),
    };
    // The cards come later than this.
    smbios(&about, &w.smbios.asked, &|_| Seat::None).map(|(first, rest)| [first, rest]).map_err(Refused::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_is_said() {
        let mut w = Wanted::default();
        let mut one = |t: &str| w.read(&Values::of(t, None));
        assert_eq!(one("type=1,manufacturer=A,,B,serial=7"), Ok(()));
        assert_eq!(one("type=0,uefi=on"), Ok(()));
        for (text, why) in [
            ("serial=7", "Must specify type= or file="),
            ("type=x", "Parameter 'type' expects a number"),
            ("type=300", "out of range!"),
            ("type=7,a=b", "Don't know how to build fields for SMBIOS type 7"),
            ("type=1,colour=red", "Invalid parameter 'colour'"),
            ("file=/x,type=1", "Invalid parameter 'type'"),
        ] {
            assert_eq!(one(text), Err(why.into()), "{text}");
        }
        assert_eq!(one("file=/no/such"), Err("Cannot read SMBIOS file /no/such".into()));
        assert!(w.entry("16").is_err() && w.entry("64").is_ok());
    }
}
