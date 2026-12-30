// Spec: docs/engine-specs/arm-boot.md
// Public: Booting AArch64 Linux and Booting ARM Linux (the kernel, Documentation/arch/arm64/booting.rst and Documentation/arch/arm/booting.rst); the header of an image of U-Boot, as its documentation of mkimage says it
//! What there is in the memory of a board of ARM when it starts a kernel without a firmware, and how its first processor begins.
use crate::board::First;
use crate::{program, unpack};
use oxhive_engine_base::{Order, Refused};
use oxhive_engine_boot::given::Kernel;
use std::sync::Arc;

/// As an ELF file says them: of 64 bits and of 32.
const ELF: [u16; 2] = [183, 40];
/// Of the memory from its beginning.
const RAW_64: u64 = 0x8_0000;
const RAW_32: u64 = 0x1_0000;
const ANYWHERE: u64 = 0x200_0000;
/// Under it there is no room for whoever starts the kernel.
const LEAST: u64 = 0x1000;
const MORE: u64 = 2 << 20;
const DISK_AFTER: u64 = 128 << 20;
const DISK_STEP: u64 = 0x1000;

/// The memory of a board.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub at: u64,
    pub len: u64,
    /// Its processors are of 64 bits.
    pub wide: bool,
    /// The highest level that they have.
    pub level: u8,
}

#[derive(Debug)]
pub struct Loaded {
    pub begins: Vec<(u64, Arc<[u8]>)>,
    pub first: First,
    /// The first disk: its first byte, and the one after the last one.
    pub disk: Option<(u64, u64)>,
    /// It is a Linux, that is told where the tree is. If not, the tree goes at the beginning of the memory if there is room under this.
    linux: bool,
    /// From here on there is nothing; or, if it is no Linux, up to here.
    free: u64,
}

/// One before it is put.
struct Image {
    bytes: Vec<u8>,
    at: u64,
    entry: u64,
    /// With what it needs after its bytes.
    len: u64,
}

fn no(what: &str, why: impl std::fmt::Display) -> Refused {
    Refused::new(format!("{what}: {why}"))
}

/// The header of an image of U-Boot.
struct Header {
    len: usize,
    at: u64,
    entry: u64,
    kind: u8,
    packed: u8,
}
const HEADER: usize = 64;
impl Header {
    const KERNEL: u8 = 2;
    const DISK: u8 = 3;
    const KERNEL_ANYWHERE: u8 = 14;
    fn read(bytes: &[u8]) -> Option<Header> {
        let h = bytes.get(..HEADER)?;
        let word = |at: usize| Order::Big.number(&h[at..at + 4]);
        (word(0) == 0x2705_1956).then(|| Header { len: word(12) as usize, at: word(16), entry: word(20), kind: h[30], packed: h[31] })
    }
    /// What it has after it.
    fn inside<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8], Refused> {
        HEADER.checked_add(self.len).and_then(|end| bytes.get(HEADER..end)).ok_or_else(|| Refused::new("it is shorter than its header says"))
    }
}

impl Room {
    fn holds(&self, at: u64, len: u64) -> bool {
        at.checked_sub(self.at).and_then(|from| self.len.checked_sub(from)).is_some_and(|left| len <= left)
    }

    pub fn load(&self, k: &Kernel) -> Result<Loaded, Refused> {
        let what = "could not load the kernel";
        let bytes = program::whole(k.kernel.as_ref(), self.len).map_err(|e| no(what, e))?;
        if program::is_elf(&bytes) {
            return self.elf(k, &bytes).map_err(|e| no(what, e));
        }
        let image = self.image(bytes).map_err(|e| no(what, e))?;
        if !self.holds(image.at, image.len) {
            return Err(Refused::new(format!("kernel is too large to fit in RAM (kernel size {}, RAM size {})", image.len, self.len)));
        }
        let end = image.at + image.len;
        let level = self.level.min(2);
        let mut l = Loaded { begins: vec![(image.at, image.bytes.into())], first: First { at: image.entry, registers: [0; 4], level }, disk: None, linux: true, free: 0 };
        self.disk(k, end, &mut l)?;
        Ok(l)
    }

    /// Where one that is no ELF goes.
    fn image(&self, bytes: Vec<u8>) -> Result<Image, Refused> {
        let mut bytes = bytes;
        if let Some(h) = Header::read(&bytes) {
            let inside = h.inside(&bytes)?;
            bytes = match h.packed {
                0 => inside.to_vec(),
                1 => unpack::open(inside.to_vec(), self.len)?,
                other => return Err(Refused::new(format!("it is compressed in a way ({other}) that is not known here"))),
            };
            let (at, entry) = match h.kind {
                Header::KERNEL => (h.at, h.entry),
                // Its entry is how far it is from its beginning.
                Header::KERNEL_ANYWHERE => (self.at + ANYWHERE, (self.at + ANYWHERE).saturating_add(h.entry)),
                other => return Err(Refused::new(format!("it is an image of another kind ({other})"))),
            };
            let len = bytes.len() as u64;
            return Ok(Image { bytes, at, entry, len });
        }
        if !self.wide {
            let (at, len) = (self.at + RAW_32, bytes.len() as u64);
            return Ok(Image { bytes, at, entry: at, len });
        }
        let bytes = unpack::open(bytes, self.len)?;
        let word = |at: usize| bytes.get(at..at + 8).map_or(0, |b| Order::Little.number(b));
        let mut len = bytes.len() as u64;
        let mut from = RAW_64;
        if bytes.get(56..60) == Some(b"ARM\x64") && word(16) != 0 {
            from = word(8);
            len = len.max(word(16));
            if from < LEAST {
                from += MORE;
            }
        }
        let at = self.at.checked_add(from).ok_or_else(|| Refused::new("its place is beyond the last address"))?;
        Ok(Image { bytes, at, entry: at, len })
    }

    /// One that says where each of its pieces goes. It is told nothing.
    fn elf(&self, k: &Kernel, bytes: &[u8]) -> Result<Loaded, Refused> {
        let e = program::elf(bytes)?;
        if e.machine != ELF[usize::from(!self.wide)] || e.order != Order::Little || e.wide != self.wide {
            return Err(Refused::new(format!("it is not for an ARM of {} bits", if self.wide { 64 } else { 32 })));
        }
        // All of them are measured before any one is copied: they could be thousands in the same place.
        let whole = e.pieces.iter().try_fold(0u64, |all, p| all.checked_add(p.len).filter(|all| self.holds(p.at, p.len) && *all <= self.len));
        let first = e.pieces.iter().map(|p| p.at).min();
        let (Some(_), Some(first)) = (whole, first) else { return Err(Refused::new("its pieces do not fit in the memory")) };
        let mut l = Loaded { begins: Vec::new(), first: First { at: e.entry, registers: [0; 4], level: self.level }, disk: None, linux: false, free: first };
        for p in &e.pieces {
            // It fits in the memory, so its length is a small number.
            let mut all = p.bytes.to_vec();
            all.resize(p.len as usize, 0);
            l.begins.push((p.at, all.into()));
        }
        if k.disk.is_some() {
            eprintln!("the kernel is a program that is told nothing: it will not know of its first disk");
        }
        Ok(l)
    }

    fn disk(&self, k: &Kernel, end: u64, l: &mut Loaded) -> Result<(), Refused> {
        // Also without a disk: the tree goes where it would end.
        let at = (self.at + (self.len / 2).min(DISK_AFTER)).max(end).next_multiple_of(DISK_STEP);
        l.free = at;
        let Some(file) = &k.disk else { return Ok(()) };
        let what = "could not load initrd";
        let mut bytes = program::whole(file.as_ref(), self.len).map_err(|e| no(what, e))?;
        if let Some(h) = Header::read(&bytes).filter(|h| h.kind == Header::DISK) {
            bytes = h.inside(&bytes).map_err(|e| no(what, e))?.to_vec();
        }
        if !self.holds(at, bytes.len() as u64) {
            return Err(no(what, "too big to fit into RAM after the kernel"));
        }
        l.free = at + bytes.len() as u64;
        l.disk = Some((at, l.free));
        l.begins.push((at, bytes.into()));
        Ok(())
    }

    /// Puts the tree of devices, and says where. `None` if a program that is no Linux leaves no room for it.
    pub fn tree(&self, l: &mut Loaded, tree: Vec<u8>) -> Result<Option<u64>, Refused> {
        let len = tree.len() as u64;
        let at = if l.linux {
            let at = l.free.next_multiple_of(if self.wide { 2 << 20 } else { 0x1000 });
            if !self.holds(at, len) {
                return Err(Refused::new("Not enough space for DTB after kernel/initrd"));
            }
            l.first.registers = if self.wide { [at, 0, 0, 0] } else { [0, u32::MAX.into(), at, 0] };
            at
        } else if l.free - self.at >= len {
            self.at
        } else {
            eprintln!("there is no room for the tree of devices before the program: it will not have it");
            return Ok(None);
        };
        l.begins.push((at, tree.into()));
        Ok(Some(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::tests::made;
    use crate::unpack::tests::{packed, within};
    use oxhive_engine_boot::given::Shared;

    const AT: u64 = 0x4000_0000;
    const ROOM: Room = Room { at: AT, len: 512 << 20, wide: true, level: 1 };
    const NARROW: Room = Room { wide: false, ..ROOM };

    fn kernel(bytes: Vec<u8>, disk: Option<Vec<u8>>) -> Kernel {
        Kernel { kernel: Arc::new(bytes), disk: disk.map(|d| Arc::new(d) as Shared), line: String::new(), tree: None, shim: None }
    }
    /// One of 64 bits: how far it wants to be, and how long it says that it is.
    fn image(from: u64, len: u64) -> Vec<u8> {
        let mut b = vec![0x5a; 100];
        b[8..16].copy_from_slice(&from.to_le_bytes());
        b[16..24].copy_from_slice(&len.to_le_bytes());
        b[56..60].copy_from_slice(b"ARM\x64");
        b
    }
    fn uboot(kind: u8, packed: u8, at: u32, entry: u32, inside: &[u8]) -> Vec<u8> {
        let mut b = 0x2705_1956u32.to_be_bytes().to_vec();
        b.extend([0; 8]);
        b.extend([inside.len() as u32, at, entry, 0].map(u32::to_be_bytes).concat());
        b.extend([5, 2, kind, packed]);
        b.resize(HEADER, 0);
        b.extend(inside);
        b
    }

    #[test]
    fn a_linux_of_64_bits() {
        let mut l = ROOM.load(&kernel(image(0, 0x200_0000), Some(vec![1; 5]))).unwrap();
        assert_eq!((l.begins[0].0, l.first), (AT + (2 << 20), First { at: AT + (2 << 20), registers: [0; 4], level: 1 }));
        assert_eq!(l.disk, Some((AT + (128 << 20), AT + (128 << 20) + 5)));
        assert_eq!(ROOM.tree(&mut l, vec![0; 9]).unwrap(), Some(AT + (130 << 20)));
        assert_eq!(l.first.registers, [AT + (130 << 20), 0, 0, 0]);
        // Without a disk the tree goes in its place; with a level more it begins there, but not at the highest one.
        let two = Room { level: 3, ..ROOM };
        let mut l = two.load(&kernel(image(0x8_0000, 0), None)).unwrap();
        assert_eq!((l.first.at, l.first.level), (AT + 0x8_0000, 2));
        assert_eq!(two.tree(&mut l, vec![0; 9]).unwrap(), Some(AT + (128 << 20)));
        // Compressed in each way, and one without a header.
        for bytes in [packed(&image(0x10_0000, 200)), within(b"gzip", &packed(&image(0x10_0000, 200)))] {
            let l = ROOM.load(&kernel(bytes, None)).unwrap();
            assert_eq!((l.first.at, l.begins[0].1.len()), (AT + 0x10_0000, 100));
        }
        assert_eq!(ROOM.load(&kernel(vec![0; 8], None)).unwrap().first.at, AT + 0x8_0000);
        // Longer in the memory than in its file: the disk goes after all of it.
        let l = ROOM.load(&kernel(image(0x20_0000, 300 << 20), Some(vec![1]))).unwrap();
        assert_eq!(l.disk, Some((AT + (302 << 20), AT + (302 << 20) + 1)));
    }

    #[test]
    fn one_of_32_bits() {
        let mut l = NARROW.load(&kernel(vec![1; 9], Some(uboot(3, 0, 0, 0, &[2; 7])))).unwrap();
        let disk = AT + (128 << 20);
        assert_eq!((l.first.at, l.disk), (AT + 0x1_0000, Some((disk, disk + 7))));
        assert_eq!(NARROW.tree(&mut l, vec![0; 9]).unwrap(), Some(disk + 0x1000));
        assert_eq!(l.first.registers, [0, 0xffff_ffff, disk + 0x1000, 0]);
    }

    #[test]
    fn those_of_uboot() {
        let load = |b| ROOM.load(&kernel(b, None)).map(|l| (l.begins[0].0, l.first.at, l.begins[0].1.len()));
        assert_eq!(load(uboot(2, 0, 0x4100_0000, 0x4100_0040, &[1; 80])).unwrap(), (0x4100_0000, 0x4100_0040, 80));
        assert_eq!(load(uboot(14, 1, 0, 0, &packed(&[1; 80]))).unwrap(), (AT + 0x200_0000, AT + 0x200_0000, 80));
        for bad in [uboot(2, 0, 0, 0, &[1]), uboot(2, 0, u32::MAX, 0, &[1]), uboot(2, 9, 0x4100_0000, 0, &[1]), uboot(5, 0, 0x4100_0000, 0, &[1]), uboot(2, 0, 0x4100_0000, 0, &[1; 80])[..100].to_vec()] {
            assert!(load(bad).is_err());
        }
    }

    #[test]
    fn a_program_is_told_nothing() {
        let elf = |pieces: &[(u32, &[u8], u32)]| made(Order::Little, 40, 0, 0x4000_2001, pieces);
        let room = Room { level: 2, ..NARROW };
        let mut l = room.load(&kernel(elf(&[(0x4100_0000, b"b", 3), (0x4000_2000, b"a", 1)]), None)).unwrap();
        assert_eq!(l.first, First { at: 0x4000_2001, registers: [0; 4], level: 2 });
        assert_eq!(l.begins, [(0x4100_0000, b"b\0\0"[..].into()), (0x4000_2000, b"a"[..].into())]);
        assert_eq!(room.tree(&mut l, vec![0; 0x2001]).unwrap(), None);
        assert_eq!(room.tree(&mut l, vec![0; 0x2000]).unwrap(), Some(AT));
        assert_eq!(l.first.registers, [0; 4]);
    }

    /// The first that does not fit, and the greatest that a file can say.
    #[test]
    fn what_does_not_fit_is_refused() {
        let good = |b: Vec<u8>, d: Option<Vec<u8>>| ROOM.load(&kernel(b, d)).is_ok();
        let end = ROOM.len;
        assert!(good(image(end - 100, 100), None) && !good(image(end - 99, 100), None));
        assert!(good(image(0x20_0000, end - 0x20_0000), None) && !good(image(0x20_0000, end - 0x1f_ffff), None));
        for (from, len) in [(u64::MAX, 1), (u64::MAX - AT, 1), (0x20_0000, u64::MAX), (0, u64::MAX)] {
            assert!(!good(image(from, len), None), "{from:#x} {len:#x}");
        }
        let half = vec![0; 384 << 20];
        assert!(good(image(0, 1), Some(half.clone())) && !good(image(0x20_0000, 127 << 20), Some(half)));
        // It fills the memory, and there is no place for the tree.
        let mut l = ROOM.load(&kernel(image(0x20_0000, end - 0x20_0000), None)).unwrap();
        assert!(ROOM.tree(&mut l, vec![0]).is_err());
        let elf = |machine, order, pieces: &[(u32, &[u8], u32)]| NARROW.load(&kernel(made(order, machine, 0, 0, pieces), None)).is_ok();
        let top = 0x6000_0000u32;
        assert!(elf(40, Order::Little, &[(top - 1, b"a", 1)]));
        for bad in [&[(top - 1, &b"a"[..], 2)][..], &[(top, b"a", 1)], &[(0x3fff_ffff, b"ab", 2)], &[], &[(0x4000_0000, &b""[..], 0x1000_0001); 2]] {
            assert!(!elf(40, Order::Little, bad));
        }
        assert!(!elf(183, Order::Little, &[(top - 1, b"a", 1)]) && !elf(40, Order::Big, &[(top - 1, b"a", 1)]));
    }
}
