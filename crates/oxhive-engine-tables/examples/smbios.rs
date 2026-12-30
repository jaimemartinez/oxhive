// Own
//! Writes the SMBIOS files of a machine described in words, to compare them with those of another program: `smbios FOLDER [WORD...]`.
//! `packaging/engine/tables.py` has machines written in this way.

use oxhive_engine_tables::machine::Span;
use oxhive_engine_tables::smbios::*;
use std::error::Error;

fn number(s: &str) -> Result<u64, Box<dyn Error>> {
    Ok(match s.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16)?,
        None => s.parse()?,
    })
}
fn read(file: &str) -> Result<Vec<u8>, String> {
    std::fs::read(file).map_err(|e| format!("{file}: {e}"))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut words = std::env::args().skip(1);
    let folder = words.next().ok_or("where?")?;
    let mut about = About {
        maker: "QEMU".into(),
        product: "Standard PC (Q35 + ICH9, 2009)".into(),
        version: "pc-q35-10.0".into(),
        uuid: [0; 16],
        entry: Entry::Auto,
        sockets: 1,
        cores: 1,
        threads: 1,
        processor: [0x60fb1, 0x78b_fbfd],
        memory: 128 << 20,
        module: 2047 << 40,
        areas: Vec::new(),
        ipmi: Vec::new(),
    };
    let mut asked = Asked::default();
    let mut cards: Vec<(String, u8)> = Vec::new();
    for word in words {
        let (key, value) = word.split_once('=').ok_or("a word is KEY=VALUE")?;
        match key {
            // As `-smbios` takes it.
            "type" => {
                let mut parts = value.split(',');
                let kind = parts.next().unwrap_or_default().parse()?;
                let fields = parts.map(|p| p.split_once('=').ok_or("a field is NAME=VALUE")).collect::<Result<Vec<_>, _>>()?;
                asked.fields(kind, &fields, &read)?;
            }
            "file" => asked.file(read(value)?, value)?,
            "product" => about.product = value.into(),
            "version" => about.version = value.into(),
            "entry" => about.entry = if value == "64" { Entry::New } else { Entry::Old },
            "sockets" => about.sockets = value.parse()?,
            "cores" => about.cores = value.parse()?,
            "threads" => about.threads = value.parse()?,
            "signature" => about.processor[0] = number(value)?.try_into()?,
            "features" => about.processor[1] = number(value)?.try_into()?,
            "memory" => about.memory = number(value)? << 20,
            "module" => about.module = number(value)? << 20,
            "uuid" => {
                let digits = value.replace('-', "");
                about.uuid = u128::from_str_radix(&digits, 16)?.to_be_bytes();
            }
            "area" => {
                let (first, last) = value.split_once('-').ok_or("a range is FIRST-LAST")?;
                about.areas.push(Span { first: number(first)?, last: number(last)? });
            }
            // KIND,AT,PORTS,IRQ.
            "ipmi" => {
                let p: Vec<&str> = value.split(',').collect();
                about.ipmi.push(Ipmi { kind: p[0].parse()?, at: number(p[1])?, ports: p[2] == "on", irq: p[3].parse()? });
            }
            // A card: its identifier, and its number and function in one.
            "card" => {
                let (id, devfn) = value.split_once(',').ok_or("a card is ID,PLACE")?;
                cards.push((id.into(), number(devfn)?.try_into()?));
            }
            _ => return Err(format!("{key}?").into()),
        }
    }
    if about.areas.is_empty() {
        about.areas.extend(Span::of(0, about.memory));
    }
    let find = |id: &str| cards.iter().find(|c| c.0 == id).map_or(Seat::None, |c| Seat::Root(c.1));
    let (anchor, tables) = smbios(&about, &asked, &find)?;
    std::fs::create_dir_all(&folder)?;
    std::fs::write(format!("{folder}/etc_smbios_smbios-anchor"), anchor)?;
    std::fs::write(format!("{folder}/etc_smbios_smbios-tables"), tables)?;
    Ok(())
}
