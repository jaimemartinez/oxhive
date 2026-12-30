// Public: Documentation/arch/x86/boot.rst and Documentation/arch/x86/zero-page.rst of Linux (the boot protocol, 2.15); Intel SDM volume 3
//! A Linux kernel started without firmware, by the 64-bit way of its boot protocol: the kernel, its first disk, its line and the description of the memory are put in their places, and [`Start`] says how the first processor
//! has to begin.
use oxhive_engine_base::{Memory, Refused};
use std::io;

/// Something of which pieces are read: a file, or bytes.
pub trait Source {
    fn len(&self) -> io::Result<u64>;
    fn is_empty(&self) -> io::Result<bool> {
        Ok(self.len()? == 0)
    }
    /// All of `out`, or an error.
    fn read(&self, at: u64, out: &mut [u8]) -> io::Result<()>;
}

impl Source for std::fs::File {
    fn len(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }
    #[cfg(unix)]
    fn read(&self, at: u64, out: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, out, at)
    }
    #[cfg(not(unix))]
    fn read(&self, _: u64, _: &mut [u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl Source for [u8] {
    fn len(&self) -> io::Result<u64> {
        Ok(self.len() as u64)
    }
    fn read(&self, at: u64, out: &mut [u8]) -> io::Result<()> {
        let from = usize::try_from(at).ok().and_then(|at| self.get(at..)?.get(..out.len()));
        out.copy_from_slice(from.ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

impl Source for Vec<u8> {
    fn len(&self) -> io::Result<u64> {
        Ok(self.len() as u64)
    }
    fn read(&self, at: u64, out: &mut [u8]) -> io::Result<()> {
        Source::read(&self[..], at, out)
    }
}

/// A piece of what there is, as a firmware would tell it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub at: u64,
    pub len: u64,
    pub kind: Use,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Use {
    Memory = 1,
    Reserved = 2,
}

/// The map of a machine without firmware: its memory below 4 GiB, that from 4 GiB on, and what else is `reserved`. The tables of the machine go in the last 64 KiB of the first MiB.
pub fn map(below: u64, above: u64, reserved: &[(u64, u64)]) -> Vec<Piece> {
    let piece = |at, len, kind| Piece { at, len, kind };
    let mut out = vec![piece(0, LOW_END, Use::Memory), piece(TABLES, HIGH - TABLES, Use::Reserved)];
    out.extend(below.checked_sub(HIGH).filter(|l| *l > 0).map(|l| piece(HIGH, l, Use::Memory)));
    out.extend(reserved.iter().map(|(at, len)| piece(*at, *len, Use::Reserved)));
    out.extend((above > 0).then_some(piece(1 << 32, above, Use::Memory)));
    out
}

/// Where the tables that a system looks for are.
pub const TABLES: u64 = 0xf_0000;
const LOW_END: u64 = 0x9_fc00;
const HIGH: u64 = 0x10_0000;
const GDT: u64 = 0x500;
const ZERO_PAGE: u64 = 0x7000;
/// One page, one for each 512 GiB, and four for each 1 GiB.
const PAGES: u64 = 0x9000;
const LINE: u64 = 0x2_0000;

/// Where things are in the header of a kernel, and in the page that it is given.
mod at {
    pub const EXT_DISK: usize = 0xc0;
    pub const EXT_DISK_LEN: usize = 0xc4;
    pub const RSDP: usize = 0x70;
    pub const PIECES: usize = 0x1e8;
    pub const HEADER: usize = 0x1f1;
    pub const MAGIC: usize = 0x202;
    pub const VERSION: usize = 0x206;
    pub const LOADER: usize = 0x210;
    pub const DISK: usize = 0x218;
    pub const DISK_LEN: usize = 0x21c;
    pub const LINE: usize = 0x228;
    pub const DISK_MOST: usize = 0x22c;
    pub const ALIGNMENT: usize = 0x230;
    pub const MOVES: usize = 0x234;
    pub const FLAGS: usize = 0x236;
    pub const LINE_MOST: usize = 0x238;
    pub const WANTS: usize = 0x258;
    pub const NEEDS: usize = 0x260;
    pub const MAP: usize = 0x2d0;
}
/// The most pieces of memory that fit in the page.
const PIECES: usize = 128;

/// How the first processor begins: in 64 bits, with interrupts off, and with these registers. The selectors are those of the protocol: code 0x10 and data 0x18.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Start {
    pub rip: u64,
    pub rsi: u64,
    pub cr3: u64,
    pub gdt: (u64, u16),
}

fn no(why: impl std::fmt::Display) -> Refused {
    Refused::new(format!("that kernel cannot be started: {why}"))
}
fn number(h: &[u8], at: usize, len: usize) -> u64 {
    h[at..at + len].iter().rev().fold(0, |n, b| n << 8 | u64::from(*b))
}

/// Puts it all in the memory. `rsdp` is where the tables of ACPI begin, if they are there.
pub fn load<K: Source + ?Sized, D: Source + ?Sized>(memory: &Memory, map: &[Piece], kernel: &K, disk: Option<&D>, line: &str, rsdp: Option<u64>) -> Result<Start, Refused> {
    let whole = kernel.len().map_err(no)?;
    let mut h = [0; 0x1000];
    if whole < h.len() as u64 {
        return Err(no("it is too short"));
    }
    kernel.read(0, &mut h).map_err(no)?;
    if h[at::MAGIC..at::MAGIC + 4] != *b"HdrS" {
        return Err(no("it is not a bzImage"));
    }
    if number(&h, at::VERSION, 2) < 0x20c || h[at::FLAGS] & 1 == 0 {
        return Err(no("it has no way in for 64 bits"));
    }
    let sectors = match h[at::HEADER] {
        0 => 4,
        n => u64::from(n),
    };
    let from = (sectors + 1) * 512;
    let len = whole.checked_sub(from).filter(|l| *l > 0x200).ok_or_else(|| no("it is cut"))?;
    let needs = number(&h, at::NEEDS, 4).max(len);
    let fits = |at: u64, len: u64| map.iter().any(|p| p.kind == Use::Memory && at >= p.at && len <= p.len && at - p.at <= p.len - len);
    // Where it wants to be: then it does not have to move. If there is no room, where the first MiB ends.
    let to = number(&h, at::WANTS, 8);
    let step = number(&h, at::ALIGNMENT, 4).max(0x1000);
    let to = if fits(to, needs) {
        to
    } else {
        Some(HIGH.next_multiple_of(step)).filter(|to| h[at::MOVES] != 0 && fits(*to, needs)).ok_or_else(|| no(format!("it needs {} MiB of memory in one piece", needs >> 20)))?
    };
    copy(memory, kernel, from, to, len)?;

    let mut page = [0u8; 0x1000];
    let mut put = |at: usize, len: usize, n: u64| page[at..at + len].copy_from_slice(&n.to_le_bytes()[..len]);
    // The header goes as far as its jump says.
    let end = (at::MAGIC + usize::from(h[0x201])).clamp(at::NEEDS + 4, at::MAP);
    for (n, b) in h[at::HEADER..end].iter().enumerate() {
        put(at::HEADER + n, 1, (*b).into());
    }
    // A loader without a number of its own.
    put(at::LOADER, 1, 0xff);
    if let Some(disk) = disk {
        let len = disk.len().map_err(no)?;
        let most = number(&h, at::DISK_MOST, 4) + 1;
        // As high as it can be: the kernel takes what is after it when it grows.
        let place = map
            .iter()
            .filter(|p| p.kind == Use::Memory && p.at < most)
            .filter_map(|p| {
                let end = (p.at + p.len).min(most);
                let at = end.checked_sub(len)? & !0xfff;
                (at >= p.at && (at >= to + needs || at + len <= to) && at >= HIGH).then_some(at)
            })
            .max()
            .ok_or_else(|| no(format!("its first disk, of {} MiB, does not fit", len >> 20)))?;
        copy(memory, disk, 0, place, len)?;
        put(at::DISK, 4, place);
        put(at::DISK_LEN, 4, len);
        put(at::EXT_DISK, 4, place >> 32);
        put(at::EXT_DISK_LEN, 4, len >> 32);
    }
    if line.len() as u64 > number(&h, at::LINE_MOST, 4).min(LOW_END - LINE - 1) || line.contains('\0') {
        return Err(no(format!("its line has {} letters, and that is not taken", line.len())));
    }
    let beyond = |_| no("the machine has too little memory");
    memory.write(LINE, line.as_bytes()).map_err(beyond)?;
    memory.write(LINE + line.len() as u64, &[0]).map_err(beyond)?;
    put(at::LINE, 4, LINE);
    put(at::RSDP, 8, rsdp.unwrap_or(0));
    if map.len() > PIECES {
        return Err(no("the memory is in too many pieces"));
    }
    put(at::PIECES, 1, map.len() as u64);
    for (n, p) in map.iter().enumerate() {
        let to = at::MAP + n * 20;
        put(to, 8, p.at);
        put(to + 8, 8, p.len);
        put(to + 16, 4, p.kind as u64);
    }
    memory.write(ZERO_PAGE, &page).map_err(beyond)?;

    // The first 4 GiB, each address at itself, in pages of 2 MiB: present, writable, and in the last table, big.
    for n in 0..4 {
        memory.store_u64(PAGES + 0x1000 + n * 8, (PAGES + (2 + n) * 0x1000) | 3).map_err(beyond)?;
    }
    memory.store_u64(PAGES, (PAGES + 0x1000) | 3).map_err(beyond)?;
    let big: Vec<u8> = (0..2048u64).flat_map(|n| (n << 21 | 0x83).to_le_bytes()).collect();
    memory.write(PAGES + 0x2000, &big).map_err(beyond)?;
    // Nothing, nothing, code of 64 bits, data.
    let gdt: Vec<u8> = [0, 0, 0x00af_9b00_0000_ffffu64, 0x00cf_9300_0000_ffff].iter().flat_map(|d| d.to_le_bytes()).collect();
    memory.write(GDT, &gdt).map_err(beyond)?;
    Ok(Start { rip: to + 0x200, rsi: ZERO_PAGE, cr3: PAGES, gdt: (GDT, gdt.len() as u16 - 1) })
}

/// By pieces, so that nothing big is held by the engine.
fn copy<S: Source + ?Sized>(memory: &Memory, from: &S, mut at: u64, mut to: u64, mut len: u64) -> Result<(), Refused> {
    let mut piece = vec![0; len.min(256 << 10) as usize];
    while len > 0 {
        let n = len.min(piece.len() as u64);
        from.read(at, &mut piece[..n as usize]).map_err(no)?;
        memory.write(to, &piece[..n as usize]).map_err(|_| no("it does not fit in the memory"))?;
        (at, to, len) = (at + n, to + n, len - n);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Part;

    fn memory(mib: u64) -> Memory {
        Memory::new(vec![Part { start: 0, len: mib << 20, file: None, read_only: false }]).unwrap()
    }
    /// A kernel with nothing in it but its header and a mark at its beginning.
    fn kernel() -> Vec<u8> {
        let mut k = vec![0; 0x3000];
        let mut put = |at: usize, b: &[u8]| k[at..at + b.len()].copy_from_slice(b);
        put(at::HEADER, &[1]);
        put(0x200, &[0xeb, 0x6a]);
        put(at::MAGIC, b"HdrS");
        put(at::VERSION, &[0x0f, 2]);
        put(at::DISK_MOST, &0x7fff_ffffu32.to_le_bytes());
        put(at::ALIGNMENT, &0x20_0000u32.to_le_bytes());
        put(at::MOVES, &[1]);
        put(at::FLAGS, &[1]);
        put(at::LINE_MOST, &2047u32.to_le_bytes());
        put(at::WANTS, &0x100_0000u64.to_le_bytes());
        put(at::NEEDS, &0x40_0000u32.to_le_bytes());
        put(0x400, b"begins here");
        k
    }

    #[test]
    fn everything_is_where_the_protocol_says() {
        let m = memory(64);
        let pieces = map(64 << 20, 0, &[(0xfeff_c000, 0x4000)]);
        let disk = vec![7u8; 5000];
        let s = load(&m, &pieces, &kernel()[..], Some(&disk[..]), "console=ttyS0", Some(0xf0010)).unwrap();
        assert_eq!((s.rip, s.gdt.1), (0x100_0200, 31));
        let mut b = [0; 11];
        m.read(0x100_0000, &mut b).unwrap();
        assert_eq!(&b, b"begins here");
        let at = u64::from(m.load_u32(s.rsi + 0x218).unwrap());
        assert_eq!((at, m.load_u32(s.rsi + 0x21c)), ((64 << 20) - 0x2000, Ok(5000)));
        assert_eq!((m.load_u8(at + 4999), m.load_u8(at + 5000)), (Ok(7), Ok(0)));
        let line = u64::from(m.load_u32(s.rsi + 0x228).unwrap());
        let mut b = [0; 14];
        m.read(line, &mut b).unwrap();
        assert_eq!(&b, b"console=ttyS0\0");
        assert_eq!((m.load_u8(s.rsi + 0x1e8), m.load_u32(s.rsi + 0x2d0 + 16), m.load_u64(s.rsi + 0x70)), (Ok(4), Ok(1), Ok(0xf0010)));
        // Its own way through the tables finds 0x12345678 at itself.
        let next = |t: u64, n: u64| m.load_u64((t & !0xfff) + n * 8).unwrap();
        assert_eq!(next(next(next(s.cr3, 0), 0x1234_5678 >> 30), 0x1234_5678 >> 21 & 511), 0x1220_0083);
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let line = "x".repeat(2048);
        let go = |k: &[u8], mib: u64, disk: usize, line: &str| load(&memory(mib), &map(mib << 20, 0, &[]), k, Some(&vec![0u8; disk][..]), line, None);
        let k = kernel();
        assert!(go(&k, 64, 10, "").is_ok());
        assert_eq!(go(&k, 16, 10, "").unwrap().rip, 0x20_0200, "without room where it wants, it goes lower");
        assert!(go(&k, 4, 10, "").is_err() && go(&k, 64, 60 << 20, "").is_err() && go(&k, 64, 10, &line).is_err() && go(&k[..100], 64, 10, "").is_err());
        for (at, with) in [(at::MAGIC, 0), (at::VERSION, 0x0b), (at::FLAGS, 0), (at::HEADER, 200)] {
            let mut bad = k.clone();
            bad[at] = with;
            assert!(go(&bad, 64, 10, "").is_err(), "{at:#x}");
        }
    }

    #[test]
    fn a_header_that_lies_ends_nothing() {
        let k = kernel();
        let m = memory(64);
        for at in at::HEADER..0x268 {
            for with in [0, 1, 0x7f, 0xff] {
                let mut bad = k.clone();
                bad[at] = with;
                let _ = load(&m, &map(64 << 20, 1 << 30, &[]), &bad[..], Some(&[1u8; 100][..]), "quiet", None);
            }
        }
    }
}
