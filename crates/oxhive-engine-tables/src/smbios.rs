// Spec: docs/engine-specs/smbios.md
// Public: DMTF DSP0134, 2.8 and 3.0; the manual of QEMU for the names of `-smbios`
//! SMBIOS: who made the machine, its serial numbers, its processors and its memory, as `dmidecode` reads them.
//!
//! [`Asked`] keeps what the person asked for with `-smbios`, and [`About`] is the machine. The firmware gives the address and the sums.

use crate::machine::Span;
use std::collections::BTreeMap;

/// Which of the two entry points the guest finds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    /// Of 32 bits, version 2.8.
    Old,
    /// Of 64 bits, version 3.0.
    New,
    /// The old one, or the new one if it does not fit.
    Auto,
}

/// A controller of the board, that speaks IPMI.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ipmi {
    /// 1 KCS, 3 BT, 4 SMBus.
    pub kind: u8,
    /// Its port, or its address in SMBus.
    pub at: u64,
    pub ports: bool,
    pub irq: u8,
}

/// The machine that the tables describe.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct About {
    pub maker: String,
    pub product: String,
    pub version: String,
    pub uuid: [u8; 16],
    pub entry: Entry,
    pub sockets: u32,
    /// Of each socket, with those that could be plugged.
    pub cores: u32,
    /// Of each core.
    pub threads: u32,
    /// EAX and EDX of leaf 1 of its processor.
    pub processor: [u32; 2],
    /// What its processors are, by the numbers of SMBIOS, if nobody says it: 1 for those that have none.
    pub family: u16,
    /// The memory of starting.
    pub memory: u64,
    /// The largest module that is told: 16 GiB up to 9.0, and 2047 TiB from there on.
    pub module: u64,
    /// Where that memory is.
    pub areas: Vec<Span>,
    pub ipmi: Vec<Ipmi>,
}

/// Where the card that the person named is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seat {
    None,
    /// Behind a bridge: its bus is not known yet.
    Behind,
    /// In the root bus, with its number and function.
    Root(u8),
}

/// A number that a type takes: its name, the most that it can be, and what it is by itself.
type Number = (&'static str, u64, u64);
/// The fields that each type takes: its texts and its numbers.
const FIELDS: &[(u8, &[&str], &[Number])] = &[
    (0, &["vendor", "version", "date", "release"], &[]),
    (1, &["manufacturer", "product", "version", "serial", "uuid", "sku", "family"], &[]),
    (2, &["manufacturer", "product", "version", "serial", "asset", "location"], &[]),
    (3, &["manufacturer", "version", "serial", "asset", "sku"], &[]),
    (
        4,
        &["sock_pfx", "manufacturer", "version", "serial", "asset", "part"],
        &[("max-speed", u64::MAX, 2000), ("current-speed", u64::MAX, 2000), ("processor-family", 0xffff, 0), ("processor-id", u64::MAX, 0)],
    ),
    (8, &["internal_reference", "external_reference"], &[("connector_type", 0xff, 0), ("port_type", 0xff, 0)]),
    (
        9,
        &["slot_designation", "pci_device", "pcidev"],
        &[
            ("slot_type", 0xff, 0),
            ("slot_data_bus_width", 0xff, 0),
            ("current_usage", 0xff, 0),
            ("slot_length", 0xff, 0),
            ("slot_id", 0xffff, 0),
            ("slot_characteristics1", 0xff, 0),
            ("slot_characteristics2", 0xff, 0),
        ],
    ),
    (11, &["value", "path"], &[]),
    (17, &["loc_pfx", "bank", "manufacturer", "serial", "asset", "part"], &[("speed", 0xffff, 0)]),
    (41, &["designation", "kind", "pcidev"], &[("instance", 0xff, 1)]),
];
const KINDS: [&str; 10] = ["other", "unknown", "video", "scsi", "ethernet", "tokenring", "sound", "pata", "sata", "sas"];

#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct Given {
    texts: BTreeMap<&'static str, String>,
    numbers: BTreeMap<&'static str, u64>,
    uefi: bool,
    /// Those of type 11, which are bytes: they can come from a file.
    strings: Vec<Vec<u8>>,
}

/// What the person asked for, one `-smbios` after another.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Asked {
    files: Vec<Vec<u8>>,
    /// By type; those that can be repeated have several.
    given: BTreeMap<u8, Vec<Given>>,
}

impl Asked {
    /// `-smbios file=X`: a whole structure, with its texts and its two zeros.
    pub fn file(&mut self, bytes: Vec<u8>, name: &str) -> Result<(), String> {
        let bad = || format!("Cannot read SMBIOS file {name}");
        let (&kind, &len) = bytes.first().zip(bytes.get(1)).ok_or_else(bad)?;
        if len < 4 || bytes.len() < usize::from(len) + 2 || !bytes.ends_with(&[0, 0]) {
            return Err(bad());
        }
        if self.given.contains_key(&kind) {
            return Err(format!("can't load type {kind} struct, fields already specified!"));
        }
        self.files.push(bytes);
        Ok(())
    }

    /// `-smbios type=N,...`, already cut in its names and values. `read` brings the file of a text of type 11.
    pub fn fields(&mut self, kind: u8, fields: &[(&str, &str)], read: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<(), String> {
        let Some((_, texts, numbers)) = FIELDS.iter().find(|f| f.0 == kind) else {
            return Err(format!("Don't know how to build fields for SMBIOS type {kind}"));
        };
        if self.files.iter().any(|f| f[0] == kind) {
            return Err("can't add fields, binary file already loaded!".into());
        }
        let mut new = Given::default();
        for (name, value) in fields {
            if kind == 0 && *name == "uefi" {
                new.uefi = match *value {
                    "on" | "yes" | "true" | "y" => true,
                    "off" | "no" | "false" | "n" => false,
                    _ => return Err("Parameter 'uefi' expects 'on' or 'off'".into()),
                };
            } else if let Some((name, most, _)) = numbers.iter().find(|n| n.0 == *name) {
                let n = number(value).ok_or(format!("Parameter '{name}' expects a number"))?;
                if n > *most {
                    return Err("out of range!".into());
                }
                new.numbers.insert(name, n);
            } else if let Some(name) = texts.iter().find(|n| *n == name) {
                match (kind, *name) {
                    (11, "value") => new.strings.push(value.as_bytes().to_vec()),
                    (11, _) => {
                        let bytes = read(value)?;
                        if bytes.contains(&0) {
                            return Err(format!("NUL in OEM strings value in {value}"));
                        }
                        new.strings.push(bytes);
                    }
                    (0, "release") if release(value).is_none() => return Err("Invalid release".into()),
                    (1, "uuid") if uuid(value).is_none() => return Err("Invalid UUID".into()),
                    (41, "kind") if !KINDS.contains(value) => return Err(format!("Invalid parameter 'kind': '{value}'")),
                    _ if value.contains('\0') => return Err(format!("the value of {name} has a zero")),
                    _ => {
                        new.texts.insert(name, value.to_string());
                    }
                }
            } else {
                return Err(format!("Invalid parameter '{name}'"));
            }
        }
        if kind == 4 && ["max-speed", "current-speed"].iter().any(|n| new.numbers.get(n).is_some_and(|v| *v > 0xffff)) {
            return Err("SMBIOS CPU speed is too large (> 65535)".into());
        }
        let all = self.given.entry(kind).or_default();
        match all.last_mut() {
            // Of these there is one: the texts given again change, and the numbers that are not given go back.
            Some(old) if matches!(kind, 0..=4 | 17) => {
                old.texts.append(&mut new.texts);
                old.numbers = new.numbers;
                old.uefi = new.uefi;
            }
            _ => all.push(new),
        }
        Ok(())
    }
    fn one(&self, kind: u8) -> Given {
        self.all(kind).first().cloned().unwrap_or_default()
    }
    fn all(&self, kind: u8) -> &[Given] {
        self.given.get(&kind).map_or(&[], |g| &g[..])
    }
}

fn number(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}
fn release(s: &str) -> Option<[u8; 2]> {
    let (a, b) = s.split_once('.')?;
    Some([a.parse().ok()?, b.parse().ok()?])
}
fn uuid(s: &str) -> Option<[u8; 16]> {
    let dashes = [8, 13, 18, 23];
    if s.len() != 36 || !s.bytes().enumerate().all(|(n, c)| if dashes.contains(&n) { c == b'-' } else { c.is_ascii_hexdigit() }) {
        return None;
    }
    let digits: String = s.chars().filter(|c| *c != '-').collect();
    let mut out = [0; 16];
    for (n, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&digits[2 * n..2 * n + 2], 16).ok()?;
    }
    Some(out)
}

/// A structure that is being written: its numbers, and its texts, that go after and are named by their number.
struct Piece {
    bytes: Vec<u8>,
    texts: Vec<Vec<u8>>,
}
impl Piece {
    fn new(kind: u8, handle: u16) -> Piece {
        let h = handle.to_le_bytes();
        Piece { bytes: vec![kind, 0, h[0], h[1]], texts: Vec::new() }
    }
    fn put(&mut self, bytes: &[u8]) -> &mut Piece {
        self.bytes.extend_from_slice(bytes);
        self
    }
    /// The number of a text, 0 if there is none.
    fn text(&mut self, s: &str) -> &mut Piece {
        if s.is_empty() {
            return self.put(&[0]);
        }
        self.texts.push(s.as_bytes().to_vec());
        let n = self.texts.len() as u8;
        self.put(&[n])
    }
}

#[derive(Default)]
struct Tables {
    bytes: Vec<u8>,
    count: usize,
    longest: usize,
}
impl Tables {
    fn whole(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        self.count += 1;
        self.longest = self.longest.max(bytes.len());
    }
    fn add(&mut self, p: &mut Piece) {
        let mut out = std::mem::take(&mut p.bytes);
        out[1] = out.len() as u8;
        p.texts.iter().for_each(|t| {
            out.extend_from_slice(t);
            out.push(0);
        });
        if p.texts.is_empty() {
            out.push(0);
        }
        out.push(0);
        self.whole(&out);
    }
}

/// `etc/smbios/smbios-anchor` and `etc/smbios/smbios-tables`. `find` says where a card is by its identifier.
pub fn smbios(about: &About, asked: &Asked, find: &dyn Fn(&str) -> Seat) -> Result<(Vec<u8>, Vec<u8>), String> {
    if about.entry != Entry::New {
        let old = build(about, asked, find, false).and_then(|t| anchor_old(&t).map(|a| (a, t.bytes)));
        if old.is_ok() || about.entry == Entry::Old {
            return old;
        }
    }
    let t = build(about, asked, find, true)?;
    // Of 64 bits: how long all of it may be, and its address of 8 bytes.
    Ok(([&b"_SM3_\0\x18\x03\0\0\x01\0"[..], &(t.bytes.len() as u32).to_le_bytes(), &[0; 8]].concat(), t.bytes))
}

/// Both together at `base`, a multiple of 16, for a guest without a firmware: with their address and their sums.
pub fn placed([mut first, rest]: [Vec<u8>; 2], base: u32) -> Vec<u8> {
    first.resize(first.len().next_multiple_of(16), 0);
    let at = base.wrapping_add(first.len() as u32).to_le_bytes();
    // Where each sum goes, and of which bytes it is. That of 32 bits has another one for its second half, that goes first.
    let sums: &[(usize, std::ops::Range<usize>)] = if first.starts_with(b"_SM3_") {
        first[16..20].copy_from_slice(&at);
        &[(5, 0..24)]
    } else {
        first[24..28].copy_from_slice(&at);
        &[(21, 16..31), (4, 0..31)]
    };
    for (to, of) in sums {
        first[*to] = first[of.clone()].iter().fold(0u8, |all, b| all.wrapping_sub(*b));
    }
    first.extend(rest);
    first
}

fn anchor_old(t: &Tables) -> Result<Vec<u8>, String> {
    let len = u16::try_from(t.bytes.len()).map_err(|_| format!("SMBIOS 2.1 table length {} exceeds 65535", t.bytes.len()))?;
    // There are fewer than bytes, and none is longer than all of them.
    let (count, longest) = ((t.count as u16).to_le_bytes(), (t.longest as u16).to_le_bytes());
    Ok([&b"_SM_\0\x1f\x02\x08"[..], &longest, &[0; 6], b"_DMI_\0", &len.to_le_bytes(), &[0; 4], &count, &[0x28]].concat())
}

fn build(about: &About, asked: &Asked, find: &dyn Fn(&str) -> Seat, new: bool) -> Result<Tables, String> {
    let threads = about.cores.saturating_mul(about.threads);
    if !new && (about.cores > 255 || threads > 255) {
        return Err("SMBIOS 2.0 doesn't support number of processor cores/threads more than 255, use -machine smbios-entry-point-type=64 option to enable SMBIOS 3.0 support".into());
    }
    let mut t = Tables::default();
    asked.files.iter().for_each(|f| t.whole(f));
    let in_file = |kind: u8| asked.files.iter().filter(|f| f[0] == kind).count();
    let made = |kind: u8| in_file(kind) == 0;
    // A text of the person, or that of the machine.
    let or = |g: &Given, name: &str, by_itself: &str| g.texts.get(name).cloned().unwrap_or(by_itself.into());
    let text = |g: &Given, name: &str| or(g, name, "");
    let num = |kind: u8, g: &Given, name: &str| {
        let by_itself = || FIELDS.iter().find(|f| f.0 == kind).and_then(|f| f.2.iter().find(|n| n.0 == name)).map_or(0, |n| n.2);
        g.numbers.get(name).copied().unwrap_or_else(by_itself)
    };

    if made(0) && !asked.all(0).is_empty() {
        let g = asked.one(0);
        let mut p = Piece::new(0, 0);
        p.text(&text(&g, "vendor")).text(&text(&g, "version")).put(&[0, 0xe8]).text(&text(&g, "date"));
        // Its characteristics are not said, and it is a virtual machine.
        p.put(&[0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0x14 | u8::from(g.uefi) << 3]);
        p.put(&g.texts.get("release").and_then(|r| release(r)).unwrap_or([0, 0])).put(&[0xff, 0xff]);
        t.add(&mut p);
    }
    if made(1) {
        let g = asked.one(1);
        let mut id = g.texts.get("uuid").and_then(|u| uuid(u)).unwrap_or(about.uuid);
        // The first three groups are numbers, with their lowest byte first (7.2.1).
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
        let mut p = Piece::new(1, 0x100);
        p.text(&or(&g, "manufacturer", &about.maker)).text(&or(&g, "product", &about.product)).text(&or(&g, "version", &about.version));
        p.text(&text(&g, "serial")).put(&id).put(&[6]).text(&text(&g, "sku")).text(&text(&g, "family"));
        t.add(&mut p);
    }
    if made(2) && !asked.all(2).is_empty() {
        let g = asked.one(2);
        let mut p = Piece::new(2, 0x200);
        p.text(&or(&g, "manufacturer", &about.maker)).text(&or(&g, "product", &about.product)).text(&or(&g, "version", &about.version));
        p.text(&text(&g, "serial")).text(&text(&g, "asset")).put(&[1]).text(&text(&g, "location")).put(&[0, 3, 10, 0]);
        t.add(&mut p);
    }
    if made(3) {
        let g = asked.one(3);
        let mut p = Piece::new(3, 0x300);
        p.text(&or(&g, "manufacturer", &about.maker)).put(&[1]).text(&or(&g, "version", &about.version)).text(&text(&g, "serial")).text(&text(&g, "asset"));
        p.put(&[3, 3, 3, 2]).put(&[0; 8]).text(&text(&g, "sku"));
        t.add(&mut p);
    }
    if made(4) {
        let g = asked.one(4);
        let half = |n: u64| (n as u16).to_le_bytes();
        let id = g.numbers.get("processor-id").copied().unwrap_or(u64::from(about.processor[1]) << 32 | u64::from(about.processor[0]));
        for socket in 0..about.sockets {
            let mut p = Piece::new(4, handle(0x400, socket)?);
            p.text(&format!("{}{socket:2x}", or(&g, "sock_pfx", "CPU"))).put(&[3, 0xfe]).text(&or(&g, "manufacturer", &about.maker));
            p.put(&id.to_le_bytes()).text(&or(&g, "version", &about.version));
            p.put(&[0, 0, 0]).put(&half(num(4, &g, "max-speed"))).put(&half(num(4, &g, "current-speed")));
            p.put(&[0x41, 1]).put(&[0xff; 6]).text(&text(&g, "serial")).text(&text(&g, "asset")).text(&text(&g, "part"));
            let small = |n: u32| u8::try_from(n).unwrap_or(0xff);
            p.put(&[small(about.cores), small(about.cores), small(threads), 2, 0]).put(&g.numbers.get("processor-family").map_or(about.family, |n| *n as u16).to_le_bytes());
            if new {
                p.put(&half(about.cores.into())).put(&half(about.cores.into())).put(&half(threads.into()));
            }
            t.add(&mut p);
        }
    } else if in_file(4) != about.sockets as usize {
        return Err(format!("Expected {} SMBIOS Type 4 tables, got {} instead", about.sockets, in_file(4)));
    }
    for (n, g) in asked.all(8).iter().enumerate() {
        let connector = num(8, g, "connector_type") as u8;
        let mut p = Piece::new(8, handle(0, n as u32)?);
        // The original does not write the kind of the inner one, and a guest may have it written down.
        p.text(&text(g, "internal_reference")).put(&[0]).text(&text(g, "external_reference")).put(&[connector, num(8, g, "port_type") as u8]);
        t.add(&mut p);
    }
    for (n, g) in asked.all(9).iter().enumerate() {
        let small = |name| num(9, g, name) as u8;
        let mut p = Piece::new(9, handle(0x900, n as u32)?);
        p.text(&text(g, "slot_designation")).put(&[small("slot_type"), small("slot_data_bus_width"), small("current_usage"), small("slot_length")]);
        p.put(&(num(9, g, "slot_id") as u16).to_le_bytes()).put(&[small("slot_characteristics1"), small("slot_characteristics2")]);
        let who = g.texts.get("pcidev").or(g.texts.get("pci_device"));
        let seat = who.map(|id| place(id, &text(g, "slot_designation"), 9, find)).transpose()?;
        p.put(&seat.map_or([0xff, 0, 0xff, 0xff], |devfn| [0, 0, 0, devfn]));
        t.add(&mut p);
    }
    if made(11) && !asked.all(11).is_empty() {
        let mut p = Piece::new(11, 0xe00);
        p.texts = asked.all(11).iter().flat_map(|g| g.strings.iter().cloned()).collect();
        let count = u8::try_from(p.texts.len()).map_err(|_| "more than 255 OEM strings".to_string())?;
        t.add(p.put(&[count]));
    }
    memory(about, asked, &mut t, &made)?;
    if made(32) {
        t.add(Piece::new(32, 0x2000).put(&[0; 7]));
    }
    for i in &about.ipmi {
        let mut p = Piece::new(38, 0x3000);
        p.put(&[i.kind, 0x20, 0x20, 0]).put(&(i.at | u64::from(i.ports)).to_le_bytes()).put(&[1, i.irq]);
        t.add(&mut p);
    }
    for (n, g) in asked.all(41).iter().enumerate() {
        let kind = KINDS.iter().position(|k| *k == or(g, "kind", KINDS[0])).unwrap_or(0) as u8 + 1;
        let devfn = g.texts.get("pcidev").map(|id| place(id, &text(g, "designation"), 41, find)).transpose()?.unwrap_or(0);
        let mut p = Piece::new(41, handle(0x2900, n as u32)?);
        p.text(&text(g, "designation")).put(&[kind | 0x80, num(41, g, "instance") as u8, 0, 0, 0, devfn]);
        t.add(&mut p);
    }
    if made(127) {
        t.add(&mut Piece::new(127, 0x7f00));
    }
    Ok(t)
}

fn handle(from: u16, n: u32) -> Result<u16, String> {
    u16::try_from(n).ok().and_then(|n| from.checked_add(n)).ok_or("too many SMBIOS tables".into())
}
fn place(id: &str, what: &str, kind: u8, find: &dyn Fn(&str) -> Seat) -> Result<u8, String> {
    match find(id) {
        Seat::Root(devfn) => Ok(devfn),
        Seat::None => Err(format!("No PCI device {id} for SMBIOS type {kind} entry {what}")),
        Seat::Behind => Err(format!("Cannot create type {kind} entry for PCI device {id}: not attached to the root bus")),
    }
}

fn memory(about: &About, asked: &Asked, t: &mut Tables, made: &dyn Fn(u8) -> bool) -> Result<(), String> {
    const MIB: u64 = 1 << 20;
    let module = about.module.max(MIB);
    let count = u16::try_from(about.memory.div_ceil(module)).map_err(|_| "too many modules of memory".to_string())?;
    if made(16) {
        let mut p = Piece::new(16, 0x1000);
        let (short, long) = match u32::try_from(about.memory >> 10) {
            Ok(kib) if kib < 0x8000_0000 => (kib, 0),
            _ => (0x8000_0000, about.memory),
        };
        p.put(&[1, 3, 6]).put(&short.to_le_bytes()).put(&[0xfe, 0xff]).put(&count.to_le_bytes()).put(&long.to_le_bytes());
        t.add(&mut p);
    }
    if made(17) {
        let g = asked.one(17);
        let text = |name: &str| g.texts.get(name).map_or("", |s| &s[..]);
        let speed = (g.numbers.get("speed").copied().unwrap_or(0) as u16).to_le_bytes();
        for n in 0..count {
            let size = (about.memory - u64::from(n) * module).min(module) / MIB;
            let (short, long) = if size < 0x7fff { (size as u16, 0) } else { (0x7fff, size as u32) };
            let mut p = Piece::new(17, handle(0x1100, n.into())?);
            p.put(&[0, 0x10, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff]).put(&short.to_le_bytes()).put(&[9, 0]);
            p.text(&format!("{} {n}", g.texts.get("loc_pfx").map_or("DIMM", |s| s))).text(text("bank")).put(&[7, 2, 0]).put(&speed);
            p.text(g.texts.get("manufacturer").unwrap_or(&about.maker)).text(text("serial")).text(text("asset")).text(text("part")).put(&[0]);
            p.put(&long.to_le_bytes()).put(&speed).put(&[0; 6]);
            t.add(&mut p);
        }
    }
    if made(19) {
        for (n, area) in about.areas.iter().enumerate() {
            let mut p = Piece::new(19, handle(0x1300, n as u32)?);
            // In KiB if both fit, and otherwise in bytes, in the long fields.
            match (u32::try_from(area.first >> 10), u32::try_from(area.last >> 10)) {
                (Ok(first), Ok(last)) => p.put(&first.to_le_bytes()).put(&last.to_le_bytes()).put(&[0, 0x10, 1]).put(&[0; 16]),
                _ => p.put(&[0xff; 8]).put(&[0, 0x10, 1]).put(&area.first.to_le_bytes()).put(&area.last.to_le_bytes()),
            };
            t.add(&mut p);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> About {
        About {
            maker: "QEMU".into(),
            product: "Standard PC (Q35 + ICH9, 2009)".into(),
            version: "pc-q35-10.0".into(),
            uuid: [0; 16],
            entry: Entry::Auto,
            sockets: 2,
            cores: 1,
            threads: 1,
            processor: [0x60fb1, 0x78bfbfd],
            family: 1,
            memory: 1 << 30,
            module: 2047 << 40,
            areas: Span::of(0, 1 << 30).into_iter().collect(),
            ipmi: Vec::new(),
        }
    }
    fn no_file(_: &str) -> Result<Vec<u8>, String> {
        Err("no file".into())
    }
    /// The kind and the texts of each structure.
    fn read(mut b: &[u8]) -> Vec<(u8, Vec<String>)> {
        let mut out = Vec::new();
        while !b.is_empty() {
            let (kind, mut rest) = (b[0], &b[usize::from(b[1])..]);
            let mut texts = Vec::new();
            while rest[0] != 0 {
                let end = rest.iter().position(|c| *c == 0).unwrap();
                texts.push(String::from_utf8(rest[..end].to_vec()).unwrap());
                rest = &rest[end + 1..];
            }
            b = &rest[if texts.is_empty() { 2 } else { 1 }..];
            out.push((kind, texts));
        }
        out
    }

    #[test]
    fn those_that_are_always_there() {
        let (anchor, tables) = smbios(&machine(), &Asked::default(), &|_| Seat::None).unwrap();
        assert_eq!((anchor.len(), &anchor[..4]), (31, &b"_SM_"[..]));
        let got = read(&tables);
        assert_eq!(got.iter().map(|t| t.0).collect::<Vec<_>>(), [1, 3, 4, 4, 16, 17, 19, 32, 127]);
        assert_eq!(u16::from_le_bytes([anchor[28], anchor[29]]), 9);
        assert_eq!(got[3].1, ["CPU 1", "QEMU", "pc-q35-10.0"]);
    }

    #[test]
    fn what_does_not_fit_goes_in_the_new_one_with_all_its_texts() {
        let mut asked = Asked::default();
        asked.fields(11, &[("path", "x")], &|_| Ok(vec![b'a'; 70_000])).unwrap();
        let (anchor, tables) = smbios(&machine(), &asked, &|_| Seat::None).unwrap();
        assert_eq!((anchor.len(), &anchor[..5]), (24, &b"_SM3_"[..]));
        assert_eq!(read(&tables).iter().find(|t| t.0 == 11).unwrap().1[0].len(), 70_000);
        let old = About { entry: Entry::Old, ..machine() };
        assert!(smbios(&old, &asked, &|_| Seat::None).unwrap_err().ends_with("exceeds 65535"));
        let many = About { entry: Entry::Old, cores: 300, ..machine() };
        assert!(smbios(&many, &Asked::default(), &|_| Seat::None).is_err());
    }

    #[test]
    fn without_a_firmware_they_have_their_address_and_their_sums() {
        for (entry, len, at) in [(Entry::Old, 31, 24), (Entry::New, 24, 16)] {
            let both = smbios(&About { entry, ..machine() }, &Asked::default(), &|_| Seat::None).unwrap();
            let rest = both.1.clone();
            let all = placed([both.0, both.1], 0xf_1000);
            let sum = |r: std::ops::Range<usize>| all[r].iter().fold(0u8, |a, b| a.wrapping_add(*b));
            assert_eq!((sum(0..len), if len == 31 { sum(16..31) } else { 0 }), (0, 0));
            let to = u32::from_le_bytes(all[at..at + 4].try_into().unwrap()) - 0xf_1000;
            assert_eq!(all[to as usize..], rest);
        }
    }

    #[test]
    fn what_is_asked_wrong_is_said() {
        let mut asked = Asked::default();
        let mut say = |kind, fields: &[(&str, &str)]| asked.fields(kind, fields, &no_file).unwrap_err();
        assert_eq!(say(5, &[]), "Don't know how to build fields for SMBIOS type 5");
        assert_eq!(say(0, &[("release", "x")]), "Invalid release");
        assert_eq!(say(1, &[("uuid", "\u{e9}")]), "Invalid UUID");
        assert_eq!(say(4, &[("max-speed", "70000")]), "SMBIOS CPU speed is too large (> 65535)");
        asked.fields(1, &[("serial", "S")], &no_file).unwrap();
        assert_eq!(asked.file(vec![1, 4, 0, 0, 0, 0], "f").unwrap_err(), "can't load type 1 struct, fields already specified!");
        assert!(asked.file(vec![1, 200, 0, 0, 0, 0], "f").is_err());
        asked.file(vec![4, 4, 0, 0, 0, 0], "f").unwrap();
        assert_eq!(asked.fields(4, &[], &no_file).unwrap_err(), "can't add fields, binary file already loaded!");
        assert_eq!(smbios(&machine(), &asked, &|_| Seat::None).unwrap_err(), "Expected 2 SMBIOS Type 4 tables, got 1 instead");
        let mut card = Asked::default();
        card.fields(41, &[("designation", "LAN"), ("pcidev", "n")], &no_file).unwrap();
        assert_eq!(smbios(&machine(), &card, &|_| Seat::None).unwrap_err(), "No PCI device n for SMBIOS type 41 entry LAN");
    }

    #[test]
    fn a_field_given_again_changes_and_the_others_stay() {
        let mut asked = Asked::default();
        asked.fields(4, &[("serial", "A"), ("part", "P"), ("max-speed", "3000")], &no_file).unwrap();
        asked.fields(4, &[("serial", "B")], &no_file).unwrap();
        let g = asked.one(4);
        assert_eq!((&g.texts["serial"][..], &g.texts["part"][..], g.numbers.get("max-speed")), ("B", "P", None));
    }
}
