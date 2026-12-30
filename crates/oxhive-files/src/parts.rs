//! What a set of disks has inside: partitions (MBR, GPT), logical volumes (LVM) and file systems.

use crate::disk::{Area, Bytes, Joined, Slice, le32, le64, slice, take};
use crate::fs::Fs;
use crate::{ext, fat, ntfs, xfs};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::rc::Rc;

const SECTOR: u64 = 512;
/// More than any system makes, and less than what would take long to look at.
const MOST_PARTS: usize = 256;

pub struct Volume {
    /// `disk 0, partition 2` or `vg/root`.
    pub place: String,
    pub size: u64,
    /// `ext4`, `NTFS`… or what was recognised and is not read.
    pub kind: String,
    pub label: String,
    /// Why it cannot be opened, if it cannot.
    pub problem: Option<String>,
    pub fs: Option<Box<dyn Fs>>,
}

fn guid(b: &[u8]) -> Result<bool> {
    Ok(slice(b, 0, 16)?.iter().any(|x| *x != 0))
}

fn gpt(disk: &Area, sector: u64) -> Result<Option<Vec<(usize, u64, u64)>>> {
    // The first copy, and if it is damaged the one at the end.
    for at in [sector, disk.len().saturating_sub(sector)] {
        let Ok(h) = take(&**disk, at, 512) else { continue };
        if !h.starts_with(b"EFI PART") {
            continue;
        }
        let (table, count, size) = (le64(&h, 72)?, le32(&h, 80)? as usize, le32(&h, 84)? as usize);
        if !(128..=4096).contains(&size) {
            continue;
        }
        let (count, mut out) = (count.min(MOST_PARTS), vec![]);
        let Some(Ok(t)) = table.checked_mul(sector).map(|at| take(&**disk, at, count * size)) else { continue };
        for (i, e) in t.chunks_exact(size).enumerate() {
            let (first, last) = (le64(e, 32)?, le64(e, 40)?);
            if guid(e)? && last >= first && let (Some(start), Some(len)) = (first.checked_mul(sector), (last - first + 1).checked_mul(sector)) {
                out.push((i + 1, start, len));
            }
        }
        return Ok(Some(out));
    }
    Ok(None)
}

fn mbr(disk: &Area) -> Result<Option<Vec<(usize, u64, u64)>>> {
    let b = take(&**disk, 0, 512)?;
    // A file system may begin in the first sector, and it also ends in these two bytes.
    if b[510..] != [0x55, 0xaa] || b[446..510].as_chunks::<16>().0.iter().any(|e| e[0] & 0x7f != 0) {
        return Ok(None);
    }
    let entry = |b: &[u8], i: usize| -> Result<(u8, u64, u64)> {
        let e = slice(b, 446 + i * 16, 16)?;
        Ok((e[4], u64::from(le32(e, 8)?) * SECTOR, u64::from(le32(e, 12)?) * SECTOR))
    };
    let (mut out, mut extended) = (vec![], None);
    for i in 0..4 {
        match entry(&b, i)? {
            (0, ..) | (_, _, 0) => {}
            (5 | 15 | 0x85, start, _) => extended = Some(start),
            (_, start, len) => out.push((i + 1, start, len)),
        }
    }
    if let Some(base) = extended {
        // A chain of tables, each with a partition and the way to the next one.
        let mut at = base;
        for n in 5..5 + 128 {
            let Ok(t) = take(&**disk, at, 512) else { break };
            if t[510..] != [0x55, 0xaa] {
                break;
            }
            let ((kind, start, len), (next, to, _)) = (entry(&t, 0)?, entry(&t, 1)?);
            if kind != 0 && len > 0 {
                out.push((n, at + start, len));
            }
            if next == 0 || to == 0 {
                break;
            }
            at = base + to;
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

// ---- LVM ----

/// The text in which LVM describes a group: names with a value, a list or more names inside.
#[derive(Debug)]
enum Item {
    Text(String),
    List(Vec<Item>),
    Group(HashMap<String, Item>),
}

struct Words<'a>(&'a str);

impl<'a> Words<'a> {
    fn next(&mut self) -> Option<&'a str> {
        loop {
            self.0 = self.0.trim_start();
            if !self.0.starts_with('#') {
                break;
            }
            self.0 = self.0.split_once('\n').map_or("", |s| s.1);
        }
        let first = self.0.chars().next()?;
        let len = match first {
            '"' => self.0[1..].find('"')? + 2,
            '{' | '}' | '[' | ']' | '=' | ',' => 1,
            _ => self.0.find(|c: char| c.is_whitespace() || "{}[]=,\"#".contains(c)).unwrap_or(self.0.len()),
        };
        let (word, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(word)
    }

    fn group(&mut self, depth: usize) -> Result<HashMap<String, Item>> {
        ensure!(depth < 8, "the description of the volumes is too deep");
        let mut out = HashMap::new();
        while let Some(name) = self.next() {
            if name == "}" {
                break;
            }
            let value = match self.next().context("the description of the volumes is cut short")? {
                "{" => Item::Group(self.group(depth + 1)?),
                "=" => match self.next().context("the description of the volumes is cut short")? {
                    "[" => {
                        let mut list = vec![];
                        while let Some(w) = self.next().filter(|w| *w != "]") {
                            if w != "," {
                                list.push(Item::Text(w.trim_matches('"').into()));
                            }
                        }
                        Item::List(list)
                    }
                    w => Item::Text(w.trim_matches('"').into()),
                },
                w => anyhow::bail!("the description of the volumes has {w:?} where it should not"),
            };
            out.insert(name.to_string(), value);
        }
        Ok(out)
    }
}

trait Look {
    fn group(&self, name: &str) -> Result<&HashMap<String, Item>>;
    fn text(&self, name: &str) -> Result<&str>;
    fn number(&self, name: &str) -> Result<u64>;
}

impl Look for HashMap<String, Item> {
    fn group(&self, name: &str) -> Result<&HashMap<String, Item>> {
        match self.get(name) {
            Some(Item::Group(g)) => Ok(g),
            _ => anyhow::bail!("the description of the volumes has no {name}"),
        }
    }
    fn text(&self, name: &str) -> Result<&str> {
        match self.get(name) {
            Some(Item::Text(t)) => Ok(t),
            _ => anyhow::bail!("the description of the volumes has no {name}"),
        }
    }
    fn number(&self, name: &str) -> Result<u64> {
        self.text(name)?.parse().with_context(|| format!("the description of the volumes has a wrong {name}"))
    }
}

/// Identity of a physical volume and the description it carries, if the area is one.
fn physical(a: &Area) -> Result<Option<(String, String)>> {
    for sector in 0..4 {
        let Ok(b) = take(&**a, sector * SECTOR, 512) else { return Ok(None) };
        if !b.starts_with(b"LABELONE") || &b[24..32] != b"LVM2 001" {
            continue;
        }
        let head = le32(&b, 20)? as usize;
        let id = String::from_utf8_lossy(slice(&b, head, 32)?).into_owned();
        // Two lists of places, each one ending in zeros: the data and the descriptions.
        let mut at = head + 40;
        while le64(&b, at)? != 0 {
            at += 16;
        }
        at += 16;
        let (start, size) = (le64(&b, at)?, le64(&b, at + 8)?);
        if start == 0 {
            // Another physical volume of the group has it.
            return Ok(Some((id, String::new())));
        }
        let h = take(&**a, start, 512)?;
        ensure!(&h[4..20] == b" LVM2 x[5A%r0N*>", "the description of the volumes is damaged");
        let (offset, len) = (le64(&h, 40)?, le64(&h, 48)?);
        ensure!(size > 512 && offset < size && len <= 4 << 20 && len <= size, "the description of the volumes is damaged");
        // It is a ring: what does not fit at the end goes on after its header.
        let first = len.min(size - offset);
        let mut text = take(&**a, start.checked_add(offset).context("damaged")?, first as usize)?;
        text.extend(take(&**a, start + 512, (len - first) as usize)?);
        while text.last() == Some(&0) {
            text.pop();
        }
        return Ok(Some((id, String::from_utf8_lossy(&text).into_owned())));
    }
    Ok(None)
}

/// The volumes of the groups that these areas make up; an error for each one that cannot be read.
fn logical(found: Vec<(String, String, Area)>) -> Vec<(String, Result<Area>)> {
    let mut out: Vec<(String, Result<Area>)> = vec![];
    let mut seen: HashMap<String, u64> = HashMap::new();
    let mut texts: Vec<(u64, String, HashMap<String, Item>)> = vec![];
    for (_, text, _) in found.iter().filter(|f| !f.1.is_empty()) {
        let Ok(all) = Words(text).group(0) else {
            out.push(("LVM".into(), Err(anyhow::anyhow!("its description is damaged"))));
            continue;
        };
        for (name, item) in all {
            if let Item::Group(g) = item && let Ok(n) = g.number("seqno") {
                texts.push((n, name, g));
            }
        }
    }
    // Every disk of a group has the description. The newest is the good one.
    texts.sort_by_key(|t| std::cmp::Reverse(t.0));
    let known = |id: &str| found.iter().find(|f| f.0 == id.replace('-', "")).map(|f| f.2.clone());
    for (seq, name, g) in texts {
        if *seen.entry(name.clone()).or_insert(seq) != seq || out.iter().any(|o| o.0.starts_with(&format!("{name}/"))) {
            continue;
        }
        let Ok(volumes) = g.group("logical_volumes") else { continue };
        let mut names: Vec<&String> = volumes.keys().collect();
        names.sort();
        for lv in names.into_iter().take(MOST_PARTS) {
            let Ok(v) = volumes.group(lv) else { continue };
            // The parts of others are not for people.
            if !matches!(v.get("status"), Some(Item::List(l)) if l.iter().any(|s| matches!(s, Item::Text(t) if t == "VISIBLE"))) {
                continue;
            }
            out.push((format!("{name}/{lv}"), mapped(&g, v, &known)));
        }
    }
    out
}

fn mapped(g: &HashMap<String, Item>, v: &HashMap<String, Item>, known: &dyn Fn(&str) -> Option<Area>) -> Result<Area> {
    let extent = g.number("extent_size")?.checked_mul(SECTOR).filter(|e| *e > 0).context("wrong extent size")?;
    let mut parts = vec![];
    for i in 1..=v.number("segment_count")?.min(100_000) {
        let s = v.group(&format!("segment{i}"))?;
        let (from, count, kind) = (s.number("start_extent")?, s.number("extent_count")?, s.text("type")?);
        ensure!(kind == "striped", "it is of the type {kind}, which is not read here. Restore the whole disk to see it");
        let Some(Item::List(stripes)) = s.get("stripes") else { anyhow::bail!("a volume has no place") };
        let stripes: Vec<(&str, u64)> = stripes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| match p {
                [Item::Text(pv), Item::Text(at)] => Ok((pv.as_str(), at.parse::<u64>()?)),
                _ => anyhow::bail!("a volume has a wrong place"),
            })
            .collect::<Result<_>>()?;
        let place = |(pv, at): (&str, u64)| -> Result<(Area, u64)> {
            let p = g.group("physical_volumes")?.group(pv)?;
            let area = known(p.text("id")?).context("part of it is in a disk that is not in this backup")?;
            let start = p.number("pe_start")?.checked_mul(SECTOR).and_then(|s| s.checked_add(at.checked_mul(extent)?)).context("wrong place")?;
            Ok((area, start))
        };
        let bytes = |n: u64| n.checked_mul(extent).filter(|b| *b < 1 << 60).context("wrong size");
        let (from, len) = (bytes(from)?, bytes(count)?);
        if let [one] = stripes[..] {
            let (area, start) = place(one)?;
            parts.push((from, len, area, start));
            continue;
        }
        ensure!(!stripes.is_empty() && stripes.len() <= 128, "a volume has no place");
        let places: Vec<(Area, u64)> = stripes.into_iter().map(place).collect::<Result<_>>()?;
        let stripe = s.number("stripe_size")?.checked_mul(SECTOR).filter(|s| *s >= 4096).context("wrong stripe size")?;
        parts.push((from, len, Rc::new(Striped { places, stripe, len }), 0));
    }
    parts.sort_by_key(|p| p.0);
    let mut end = 0;
    for p in &parts {
        ensure!(p.0 == end, "the volume has a gap");
        end = p.0 + p.1;
    }
    Ok(Rc::new(Joined { parts }))
}

struct Striped {
    places: Vec<(Area, u64)>,
    stripe: u64,
    len: u64,
}

impl Bytes for Striped {
    fn len(&self) -> u64 {
        self.len
    }

    fn read(&self, mut at: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let (n, skip, wide) = (at / self.stripe, at % self.stripe, self.places.len() as u64);
            let (area, start) = &self.places[(n % wide) as usize];
            let len = buf.len().min((self.stripe - skip) as usize);
            let (now, rest) = buf.split_at_mut(len);
            area.read(start + n / wide * self.stripe + skip, now)?;
            (at, buf) = (at + len as u64, rest);
        }
        Ok(())
    }
}

// ---- File systems ----

/// What it is, whether it can be read or not.
fn recognise(place: String, area: Area) -> Option<Volume> {
    let size = area.len();
    let head = match take(&*area, 0, size.min(72 << 10) as usize) {
        Ok(h) => h,
        // One that is not there for whoever looks would seem empty.
        Err(e) => return Some(Volume { place, size, kind: "Unknown".into(), label: String::new(), problem: Some(format!("its beginning cannot be read: {e:#}")), fs: None }),
    };
    let has = |at: usize, what: &[u8]| head.get(at..at + what.len()) == Some(what);
    let done = |kind: &str, opened: Result<(Box<dyn Fs>, String)>| {
        let (fs, label, problem) = match opened {
            Ok((fs, label)) => (Some(fs), label, None),
            Err(e) => (None, String::new(), Some(format!("{e:#}"))),
        };
        Some(Volume { place: place.clone(), size, kind: kind.into(), label, problem, fs })
    };
    let no = |kind: &str, why: &str| done(kind, Err(anyhow::anyhow!("{why}")));
    if has(1080, &[0x53, 0xef]) {
        return done(ext::kind(&head), ext::open(area.clone()));
    }
    if has(0, b"XFSB") {
        return done("XFS", xfs::open(area.clone()));
    }
    if has(3, b"NTFS    ") {
        return done("NTFS", ntfs::open(area.clone()));
    }
    let whole = "Files cannot be taken out of it one by one. Restore the whole disk or the machine to see it";
    for (at, mark, kind) in [
        (3, &b"-FVE-FS-"[..], "BitLocker"), (0, b"LUKS\xba\xbe", "LUKS"),
    ] {
        if has(at, mark) {
            return no(kind, "it is encrypted, and its key is only known by whoever uses the machine. Restore the machine to see it");
        }
    }
    for (at, mark, kind) in [
        (65600, &b"_BHRfS_M"[..], "Btrfs"), (3, b"EXFAT   ", "exFAT"), (3, b"ReFS\0", "ReFS"), (1024, b"\x10\x20\xf5\xf2", "F2FS"),
        (4096, b"\xfc\x4e\x2b\xa9", "RAID"), (0, b"\xfc\x4e\x2b\xa9", "RAID"), (0, b"hsqs", "SquashFS"),
    ] {
        if has(at, mark) {
            return no(kind, whole);
        }
    }
    for page in [4096, 8192, 16384, 65536] {
        if has(page - 10, b"SWAPSPACE2") {
            return None;
        }
    }
    if fat::looks(&head) {
        return done("FAT", fat::open(area.clone()));
    }
    None
}

/// Everything of interest in the disks of a machine, in order.
pub fn volumes(disks: &[Area]) -> Vec<Volume> {
    let (mut out, mut physicals) = (vec![], vec![]);
    let mut look = |place: String, area: Area, out: &mut Vec<Volume>| match physical(&area) {
        Ok(Some((id, text))) => physicals.push((id, text, area)),
        Err(e) => out.push(Volume { place, size: area.len(), kind: "LVM".into(), label: String::new(), problem: Some(format!("{e:#}")), fs: None }),
        Ok(None) => out.extend(recognise(place, area)),
    };
    for (n, disk) in disks.iter().enumerate() {
        if disk.len() < 4096 {
            continue;
        }
        let table = match gpt(disk, SECTOR) {
            Ok(None) => gpt(disk, 4096).ok().flatten().or_else(|| mbr(disk).ok().flatten()),
            found => found.ok().flatten(),
        };
        match table {
            None => look(format!("Disk {n}"), disk.clone(), &mut out),
            Some(parts) => {
                for (i, start, len) in parts {
                    // One that says that it is longer than its disk: what there is.
                    let len = len.min(disk.len().saturating_sub(start));
                    if len >= 4096 && let Ok(area) = Slice::area(disk, start, len) {
                        look(format!("Disk {n}, partition {i}"), area, &mut out);
                    }
                }
            }
        }
    }
    for (name, area) in logical(physicals) {
        match area {
            Ok(a) => out.extend(recognise(name, a)),
            Err(e) => out.push(Volume { place: name, size: 0, kind: "LVM".into(), label: String::new(), problem: Some(format!("{e:#}")), fs: None }),
        }
    }
    out
}

/// The names of FAT and NTFS.
pub fn utf16(b: &[u8]) -> String {
    let units = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// Text that ends at its first zero.
pub fn text(b: &[u8]) -> String {
    let end = b.iter().position(|x| *x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}
