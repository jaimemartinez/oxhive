// Spec: docs/engine-specs/linux-user.md
// Public: elf(5); System V Application Binary Interface, chapters 4 and 5
//! Puts a program in memory, with its interpreter if it asks for one.
#![allow(unsafe_code)]
use crate::maps::{Maps, PAGE, of_node};
use crate::sys;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;

pub struct Loaded {
    pub entry: u64,
    /// Where the program says that it begins, without its interpreter.
    pub own_entry: u64,
    pub headers: u64,
    pub count: u64,
    /// Where the interpreter is, or 0.
    pub interpreter: u64,
    pub end: u64,
    /// What is added to its addresses.
    pub add: u64,
    pub stack_runs: bool,
    /// From where to where what can be executed is, and where it begins.
    pub code: [u64; 3],
}

struct Segment {
    kind: u32,
    flags: u32,
    offset: u64,
    address: u64,
    in_file: u64,
    in_memory: u64,
}

struct Elf {
    file: File,
    place_is_free: bool,
    entry: u64,
    headers_at: u64,
    segments: Vec<Segment>,
}

fn no(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

/// Those of 64 bits with the low byte first, for this machine.
fn open(path: &OsStr, machine: u16) -> io::Result<Elf> {
    let file = File::open(path)?;
    let about = file.metadata()?;
    if !about.is_file() || std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 == 0 {
        return Err(no(libc::EACCES));
    }
    let mut h = [0; 64];
    file.read_exact_at(&mut h, 0).map_err(|_| no(libc::ENOEXEC))?;
    let half = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let long = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let kind = half(&h, 16);
    let count = half(&h, 56) as usize;
    if h[..6] != *b"\x7fELF\x02\x01" || half(&h, 18) != machine || !matches!(kind, 2 | 3) || half(&h, 54) != 56 || count == 0 || count > 1024 {
        return Err(no(libc::ENOEXEC));
    }
    let mut table = vec![0; count * 56];
    file.read_exact_at(&mut table, long(&h, 32)).map_err(|_| no(libc::ENOEXEC))?;
    let segments = table
        .chunks(56)
        .map(|p| Segment { kind: word(p, 0), flags: word(p, 4), offset: long(p, 8), address: long(p, 16), in_file: long(p, 32), in_memory: long(p, 40) })
        .collect();
    Ok(Elf { file, place_is_free: kind == 3, entry: long(&h, 24), headers_at: long(&h, 32), segments })
}

/// Maps it, and says what is added to its addresses and where it ends.
fn map(elf: &Elf, maps: &Maps) -> io::Result<(u64, u64, u64)> {
    let loads = || elf.segments.iter().filter(|s| s.kind == 1 && s.in_memory != 0);
    let up = |a: u64| a.checked_add(PAGE - 1).map(|a| a & !(PAGE - 1)).ok_or(no(libc::ENOEXEC));
    let down = |a: u64| a & !(PAGE - 1);
    let first = loads().map(|s| down(s.address)).min().ok_or(no(libc::ENOEXEC))?;
    let mut last = 0;
    for s in loads() {
        last = last.max(up(s.address.checked_add(s.in_memory).ok_or(no(libc::ENOEXEC))?)?);
        if s.in_file > s.in_memory || s.address % PAGE != s.offset % PAGE {
            return Err(no(libc::ENOEXEC));
        }
    }
    // First all of its place, and then each piece in it.
    let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
    // SAFETY: a place that nobody has: `MAP_FIXED_NOREPLACE` refuses the others.
    let at = unsafe { sys::map(if elf.place_is_free { 0 } else { first }, last - first, libc::PROT_NONE, if elf.place_is_free { flags } else { flags | libc::MAP_FIXED_NOREPLACE }, -1, 0) };
    if at < 0 {
        return Err(no(-at as i32));
    }
    let add = (at as u64).wrapping_sub(first);
    let mut m = maps.lock();
    for s in loads() {
        let prot = [(1, libc::PROT_EXEC), (2, libc::PROT_WRITE), (4, libc::PROT_READ)].iter().fold(0, |p, (f, b)| if s.flags & f != 0 { p | b } else { p });
        let from = add.wrapping_add(down(s.address));
        let file_end = add.wrapping_add(s.address + s.in_file);
        let end = up(add.wrapping_add(s.address + s.in_memory))?;
        let zeros = up(file_end)?;
        let fixed = libc::MAP_PRIVATE | libc::MAP_FIXED;
        if s.in_file != 0 {
            // SAFETY: inside of the place that was taken above.
            let r = unsafe { sys::map(from, zeros - from, of_node(prot), fixed, elf.file.as_raw_fd(), down(s.offset)) };
            if r < 0 {
                return Err(no(-r as i32));
            }
            if s.in_memory > s.in_file && prot & libc::PROT_WRITE != 0 {
                sys::write_bytes(file_end, &vec![0; (zeros - file_end) as usize]);
            }
        }
        let from_zeros = if s.in_file == 0 { from } else { zeros };
        if end > from_zeros {
            // SAFETY: the same.
            let r = unsafe { sys::map(from_zeros, end - from_zeros, of_node(prot), fixed | libc::MAP_ANONYMOUS, -1, 0) };
            if r < 0 {
                return Err(no(-r as i32));
            }
        }
        m.put(from, end, prot);
    }
    Ok((add, first.wrapping_add(add), last.wrapping_add(add)))
}

pub fn load(path: &OsStr, machine: u16, prefix: Option<&OsStr>, maps: &Maps) -> io::Result<Loaded> {
    let elf = open(path, machine)?;
    let (add, first, end) = map(&elf, maps)?;
    // Where its headers are, that the C library looks at: what they say of themselves, or the beginning of the file.
    let own = elf.segments.iter().find(|s| s.kind == 6).map(|s| s.address.wrapping_add(add));
    let headers = own.or_else(|| elf.segments.iter().find(|s| s.kind == 1 && (s.offset..s.offset + s.in_file).contains(&elf.headers_at)).map(|s| elf.headers_at - s.offset + s.address.wrapping_add(add))).unwrap_or(first + elf.headers_at);
    let own_entry = elf.entry.wrapping_add(add);
    let runs = || elf.segments.iter().filter(|s| s.kind == 1 && s.flags & 1 != 0);
    let from = runs().map(|s| s.address).min().unwrap_or(0).wrapping_add(add);
    let to = runs().map(|s| s.address.wrapping_add(s.in_file)).max().unwrap_or(0).wrapping_add(add);
    let mut l = Loaded { code: [from, to, own_entry], entry: own_entry, own_entry, headers, count: elf.segments.len() as u64, interpreter: 0, end, add, stack_runs: !elf.segments.iter().any(|s| s.kind == 0x6474_e551 && s.flags & 1 == 0) };
    if let Some(i) = elf.segments.iter().find(|s| s.kind == 3) {
        if i.in_file == 0 || i.in_file > 4096 {
            return Err(no(libc::ENOEXEC));
        }
        let mut name = vec![0; i.in_file as usize];
        elf.file.read_exact_at(&mut name, i.offset)?;
        name.truncate(name.iter().position(|b| *b == 0).unwrap_or(name.len()));
        let under = under(prefix, OsStr::from_bytes(&name));
        let other = open(&under, machine)?;
        let (add, first, _) = map(&other, maps)?;
        l.entry = other.entry.wrapping_add(add);
        l.interpreter = first;
    }
    Ok(l)
}

/// The functions that it says that it has, in order: where each one begins, how long it is, and its name.
pub fn functions(path: &OsStr, add: u64) -> Vec<(u64, u64, CString)> {
    let read = || -> Option<Vec<(u64, u64, CString)>> {
        let file = File::open(path).ok()?;
        let most = file.metadata().ok()?.len();
        let part = |at: u64, len: u64| {
            let end = at.checked_add(len)?;
            let mut v = vec![0; usize::try_from(len).ok().filter(|_| end <= most)?];
            file.read_exact_at(&mut v, at).ok()?;
            Some(v)
        };
        let half = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let long = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        let h = part(0, 64)?;
        if half(&h, 58) != 64 {
            return None;
        }
        let table = part(long(&h, 40), half(&h, 60) as u64 * 64)?;
        let sections: Vec<&[u8]> = table.chunks_exact(64).collect();
        // The whole list, or that of those that others use.
        let list = [2, 11].iter().find_map(|k| sections.iter().find(|s| word(s, 4) == *k))?;
        let texts = sections.get(word(list, 40) as usize)?;
        let texts = part(long(texts, 24), long(texts, 32))?;
        let mut all = Vec::new();
        for s in part(long(list, 24), long(list, 32))?.chunks_exact(24) {
            if s[4] & 15 != 2 || half(s, 6) == 0 {
                continue;
            }
            let Some(name) = texts.get(word(s, 0) as usize..) else { continue };
            let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
            all.push((long(s, 8).wrapping_add(add), long(s, 16), CString::new(name).ok()?));
        }
        all.sort_by_key(|f| f.0);
        Some(all)
    };
    read().unwrap_or_default()
}

/// An absolute path is looked for first under that of `-L`.
pub fn under(prefix: Option<&OsStr>, path: &OsStr) -> OsString {
    if let (Some(p), true) = (prefix, path.as_bytes().first() == Some(&b'/')) {
        let mut whole = p.to_os_string();
        whole.push(path);
        if std::path::Path::new(&whole).exists() {
            return whole;
        }
    }
    path.to_os_string()
}
