//! The entries of the firmware: one for each drive, so that it starts with the other one when the first is gone. They are read and
//! written where the kernel shows them, and only when something is missing: the memory where they are wears out.

use std::path::{Path, PathBuf};

const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// Kept without power, and seen by the firmware and by the system.
const KEPT: u32 = 7;
const ACTIVE: u32 = 1;
pub const LOADER: &str = r"\EFI\debian\shimx64.efi";
/// With what the name of ours begins.
const OURS: &str = "Oxhive";

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Of the partition: its number, where it begins, its size (in sectors of the drive) and its identity, as `/dev/disk/by-partuuid` has it.
    pub part: u32,
    pub begins: u64,
    pub size: u64,
    pub id: String,
    pub file: String,
    pub active: bool,
}

fn guid(id: &str) -> Option<[u8; 16]> {
    let h: Vec<&str> = id.split('-').collect();
    if h.iter().map(|p| p.len()).collect::<Vec<_>>() != [8, 4, 4, 4, 12] {
        return None;
    }
    let all = crate::half::from_uuid(id)?;
    // The first three numbers go the other way round.
    let turn = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    Some(std::array::from_fn(|n| all[turn[n]]))
}

fn guid_text(b: &[u8]) -> String {
    let h = |all: &[usize]| all.iter().map(|n| format!("{:02x}", b[*n])).collect::<String>();
    [h(&[3, 2, 1, 0]), h(&[5, 4]), h(&[7, 6]), h(&[8, 9]), h(&[10, 11, 12, 13, 14, 15])].join("-")
}

fn wide(t: &str) -> Vec<u8> {
    t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Until its zero, and what comes after.
fn narrow(b: &[u8]) -> Option<(String, &[u8])> {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
    let end = units.len() * 2 + 2;
    (b.len() >= end).then(|| (String::from_utf16_lossy(&units), &b[end..]))
}

impl Entry {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        let mut path = vec![4u8, 1, 42, 0];
        path.extend(self.part.to_le_bytes());
        path.extend(self.begins.to_le_bytes());
        path.extend(self.size.to_le_bytes());
        path.extend(guid(&self.id)?);
        path.extend([2, 2]);
        let file = wide(&self.file);
        path.extend([4, 4]);
        path.extend((file.len() as u16 + 4).to_le_bytes());
        path.extend(file);
        path.extend([0x7f, 0xff, 4, 0]);
        let mut out = (if self.active { ACTIVE } else { 0 }).to_le_bytes().to_vec();
        out.extend((path.len() as u16).to_le_bytes());
        out.extend(wide(&self.name));
        out.extend(path);
        Some(out)
    }

    /// None if it is of something else than a file in a partition.
    pub fn read(b: &[u8]) -> Option<Self> {
        let active = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) & ACTIVE != 0;
        let long = u16::from_le_bytes(b.get(4..6)?.try_into().ok()?) as usize;
        let (name, rest) = narrow(&b[6..])?;
        let mut path = rest.get(..long)?;
        let (mut disk, mut file) = (None, String::new());
        while let [kind, sub, a, z, ..] = path {
            let size = u16::from_le_bytes([*a, *z]) as usize;
            if size < 4 || size > path.len() {
                return None;
            }
            let (this, more) = path.split_at(size);
            match (kind, sub) {
                (4, 1) if size == 42 && this[41] == 2 => disk = Some(this),
                (4, 4) => file.push_str(&narrow(&this[4..]).map_or_else(String::new, |n| n.0)),
                (0x7f, _) => break,
                _ => {}
            }
            path = more;
        }
        let d = disk?;
        let n = |at: usize| u64::from_le_bytes(d[at..at + 8].try_into().unwrap());
        Some(Self { name, part: u32::from_le_bytes(d[4..8].try_into().unwrap()), begins: n(8), size: n(16), id: guid_text(&d[24..40]), file, active })
    }

    fn same_way(&self, o: &Self) -> bool {
        self.active && self.id.eq_ignore_ascii_case(&o.id) && self.file.eq_ignore_ascii_case(&o.file) && (self.part, self.begins, self.size) == (o.part, o.begins, o.size)
    }
}

/// What has to be written so that every one of `wanted` can be started with, and `gone` (partitions) can not.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub write: Vec<(u16, Entry)>,
    pub erase: Vec<u16>,
    pub order: Option<Vec<u16>>,
}

pub fn changes(now: &[(u16, Option<Entry>)], order: &[u16], wanted: &[Entry], gone: &[String]) -> Changes {
    let mut out = Changes::default();
    let ours = |e: &Entry| e.name.starts_with(OURS) && e.file.eq_ignore_ascii_case(LOADER);
    let mut used: Vec<u16> = now.iter().map(|n| n.0).collect();
    let mut have = vec![];
    for w in wanted {
        if let Some((n, _)) = now.iter().find(|(_, e)| e.as_ref().is_some_and(|e| e.same_way(w))) {
            have.push(*n);
            continue;
        }
        let Some(free) = (0..=u16::MAX).find(|n| !used.contains(n)) else { continue };
        used.push(free);
        have.push(free);
        out.write.push((free, w.clone()));
    }
    // Of ours, those of a drive that is no longer of the mirror, and those whose partition is another one now.
    out.erase = now.iter().filter(|(n, e)| !have.contains(n) && e.as_ref().is_some_and(|e| ours(e) && (gone.iter().any(|g| g.eq_ignore_ascii_case(&e.id)) || wanted.iter().any(|w| w.id.eq_ignore_ascii_case(&e.id))))).map(|n| n.0).collect();
    // Whoever put another thing first, such as a USB drive, keeps it. The second one of ours goes right after the first.
    let mut new: Vec<u16> = order.iter().copied().filter(|n| !out.erase.contains(n)).collect();
    for n in &have {
        if !new.contains(n) {
            let after = new.iter().rposition(|o| have.contains(o)).map_or(0, |p| p + 1);
            new.insert(after, *n);
        }
    }
    if new != order {
        out.order = Some(new);
    }
    out
}

pub struct Firmware(PathBuf);

impl Firmware {
    /// None in a computer that started with BIOS.
    pub fn of(sys: &Path) -> Option<Self> {
        let at = sys.join("firmware/efi/efivars");
        std::fs::read_dir(&at).is_ok_and(|mut d| d.next().is_some()).then_some(Self(at))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}-{GLOBAL}"))
    }

    fn get(&self, name: &str) -> Option<Vec<u8>> {
        // Each read is one question to the firmware, so in one piece. The first four bytes are how it is kept.
        std::fs::read(self.file(name)).ok().filter(|b| b.len() > 4).map(|b| b[4..].to_vec())
    }

    fn put(&self, name: &str, value: Option<&[u8]>) -> std::io::Result<()> {
        let path = self.file(name);
        open_up(&path);
        let Some(value) = value else { return std::fs::remove_file(path) };
        let mut whole = KEPT.to_le_bytes().to_vec();
        whole.extend(value);
        use std::io::Write;
        // In one write: it is one order to the firmware.
        std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?.write_all(&whole)
    }

    pub fn entries(&self) -> (Vec<(u16, Option<Entry>)>, Vec<u16>) {
        let mut all: Vec<_> = std::fs::read_dir(&self.0).into_iter().flatten().flatten().filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n = name.strip_prefix("Boot")?.strip_suffix(GLOBAL)?.strip_suffix('-')?;
            let n = (n.len() == 4).then(|| u16::from_str_radix(n, 16).ok())??;
            Some((n, self.get(&format!("Boot{n:04X}")).and_then(|b| Entry::read(&b))))
        }).collect();
        all.sort_by_key(|e| e.0);
        let order = self.get("BootOrder").unwrap_or_default().as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        (all, order)
    }

    /// Whether every one of `wanted` is there and in the order, without writing anything.
    pub fn has(&self, wanted: &[Entry]) -> bool {
        let (now, order) = self.entries();
        let c = changes(&now, &order, wanted, &[]);
        c.write.is_empty() && c.order.is_none()
    }

    /// The new ones first: a cut in the middle leaves one too many, never one too few.
    pub fn make(&self, wanted: &[Entry], gone: &[String]) -> Result<bool, String> {
        let (now, order) = self.entries();
        let c = changes(&now, &order, wanted, gone);
        let said = |e: std::io::Error| format!("the firmware did not take the entry to start with: {e}");
        for (n, e) in &c.write {
            self.put(&format!("Boot{n:04X}"), Some(&e.bytes().ok_or("a partition has no identity")?)).map_err(said)?;
        }
        if let Some(o) = &c.order {
            self.put("BootOrder", Some(&o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>())).map_err(said)?;
        }
        for n in &c.erase {
            self.put(&format!("Boot{n:04X}"), None).map_err(said)?;
        }
        if !self.has(wanted) {
            return Err("the firmware said that it kept the entry to start with, and it is not there".into());
        }
        Ok(c != Changes::default())
    }
}

/// The kernel does not let these files be changed by mistake.
#[cfg(target_os = "linux")]
fn open_up(path: &Path) {
    use rustix::fs::{IFlags, ioctl_getflags, ioctl_setflags};
    if let Ok(f) = std::fs::File::open(path)
        && let Ok(flags) = ioctl_getflags(&f)
        && flags.contains(IFlags::IMMUTABLE)
    {
        let _ = ioctl_setflags(&f, flags - IFlags::IMMUTABLE);
    }
}

#[cfg(not(target_os = "linux"))]
fn open_up(_: &Path) {}

/// `end`: the last characters of the serial number, so that a person knows in the menu of the firmware which drive it is.
pub fn wanted(end: &str, part: u32, begins: u64, size: u64, id: &str) -> Entry {
    let name = if end.is_empty() { OURS.to_string() } else { format!("{OURS} on {end}") };
    Entry { name, part, begins, size, id: id.to_lowercase(), file: LOADER.into(), active: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(n: u8) -> Entry {
        wanted(&format!("000{n}"), 2, 4096, 2097152, &format!("0{n}234567-89ab-cdef-0123-456789abcdef"))
    }

    #[test]
    fn an_entry_is_read_as_it_was_written() {
        let b = one(1).bytes().unwrap();
        assert_eq!(Entry::read(&b), Some(one(1)));
        // As efibootmgr writes it.
        let name = 6 + wide("Oxhive on 0001").len();
        assert_eq!(b[name..name + 4], [4, 1, 42, 0]);
        assert_eq!(b[name + 24..name + 34], [0x67, 0x45, 0x23, 0x01, 0xab, 0x89, 0xef, 0xcd, 0x01, 0x23]);
        for n in 0..b.len() {
            let _ = Entry::read(&b[..n]);
        }
        assert_eq!(Entry { id: "nothing".into(), ..one(1) }.bytes(), None);
    }

    #[test]
    fn only_what_is_missing_is_written() {
        let other = Entry { name: "USB".into(), file: r"\EFI\BOOT\BOOTX64.EFI".into(), ..one(9) };
        let now = [(0, Some(other.clone())), (1, None), (3, Some(one(1)))];
        let c = changes(&now, &[0, 3, 1], &[one(1), one(2)], &[]);
        assert_eq!(c, Changes { write: vec![(2, one(2))], erase: vec![], order: Some(vec![0, 3, 2, 1]) });
        let now = [(0, Some(other)), (2, Some(one(2))), (3, Some(one(1)))];
        assert_eq!(changes(&now, &[0, 3, 2], &[one(1), one(2)], &[]), Changes::default());
        // The drive 1 was changed for the 3.
        let c = changes(&now, &[0, 3, 2], &[one(2), one(3)], &[one(1).id]);
        assert_eq!(c, Changes { write: vec![(1, one(3))], erase: vec![3], order: Some(vec![0, 2, 1]) });
        // Nothing of a drive that is only away is erased.
        assert_eq!(changes(&now, &[0, 3, 2], &[one(2)], &[]), Changes::default());
        // The firmware lost them all.
        assert_eq!(changes(&[], &[], &[one(1), one(2)], &[]).order, Some(vec![0, 1]));
        // The partition was made again in another place.
        let moved = Entry { begins: 8192, ..one(1) };
        let c = changes(&[(3, Some(one(1)))], &[3], std::slice::from_ref(&moved), &[]);
        assert_eq!(c, Changes { write: vec![(0, moved)], erase: vec![3], order: Some(vec![0]) });
    }
}
