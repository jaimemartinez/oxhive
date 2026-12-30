// Spec: docs/engine-specs/s390x-machine.md
// Public: Linux on s390, "Boot parameters" (the kernel, Documentation/arch/s390); ELF for z/Architecture, the supplement of its ABI
//! What there is in the memory of the machine of s390x when it starts: its firmware, near the end of the memory, and the kernel that was asked for, if there is one, with its first disk and its command line.
use crate::board::Firmware;
use crate::program;
use oxhive_engine_base::{Order, Refused};
use oxhive_engine_boot::given::Kernel;
use std::sync::Arc;

/// As an ELF file says it.
const S390: u16 = 22;
const MIB: u64 = 1 << 20;
/// The firmware begins so far from the end of the memory, or of 2 GiB if there is more, in a multiple of `STEP`.
const FROM_END: u64 = 3 * MIB;
const STEP: u64 = 0x1_0000;
/// One that is no ELF goes here, up to so many bytes.
const SMALL: u64 = 0x9000;
const SMALL_LEN: usize = 4096;
/// Where a kernel of Linux begins, and what it has near there: its name, the most letters of its line, the line, and the first disk.
const LINUX: u64 = 0x1_0000;
const LINUX_OLD: u64 = 0x800;
const NAME: u64 = 0x1_0008;
const LINE_MOST: u64 = 0x1_0430;
const LINE: u64 = 0x1_0480;
const LINE_USUAL: u64 = 896;
const DISK: u64 = 0x1_0408;
const DISK_LEAST: u64 = 8 * MIB;

#[derive(Default)]
pub struct Loaded {
    /// In their order: what comes later is over what came before.
    pub begins: Vec<(u64, Arc<[u8]>)>,
    /// Where the first processor goes. Without anything to start there is nowhere.
    pub entry: Option<u64>,
}

/// All that there is to load, in a machine with so much memory.
pub fn load(firmware: &Firmware, kernel: Option<&Kernel>, memory: u64) -> Result<Loaded, Refused> {
    let mut l = Loaded::default();
    // The firmware comes before, so that a kernel that goes over it is seen.
    let mut end = memory;
    if let Firmware::Given(file) = firmware {
        end = bios(&mut l, &program::whole(file.as_ref(), memory)?, memory)?;
    }
    if let Some(k) = kernel {
        linux(&mut l, k, end, memory)?;
    }
    Ok(l)
}

/// Gives where it begins.
fn bios(l: &mut Loaded, bytes: &[u8], memory: u64) -> Result<u64, Refused> {
    let no = || Refused::new("could not load the firmware: it is not for s390x, or does not fit in its place");
    if !program::is_elf(bytes) {
        if bytes.len() > SMALL_LEN || SMALL + SMALL_LEN as u64 > memory {
            return Err(no());
        }
        l.begins.push((SMALL, bytes.into()));
        l.entry = Some(SMALL);
        return Ok(memory);
    }
    let from = memory.min(1 << 31).checked_sub(FROM_END).ok_or_else(|| Refused::new("not enough RAM to load the BIOS file"))? & !(STEP - 1);
    let e = program::elf(bytes).map_err(|_| no())?;
    // It is linked at 0.
    let fits = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= memory.min(1 << 31) - from);
    pieces(l, &e, from, &fits).ok_or_else(no)?;
    l.entry = Some(from + e.entry);
    Ok(from)
}
/// Its pieces, moved by `from`. Gives where the last one ends, before it is moved.
fn pieces(l: &mut Loaded, e: &program::Elf<'_>, from: u64, fits: &dyn Fn(u64, u64) -> bool) -> Option<u64> {
    if e.machine != S390 || e.order != Order::Big || !e.wide || !fits(e.entry, 1) {
        return None;
    }
    // All of them are measured before any one is copied: they could be thousands in the same place.
    let whole = e.pieces.iter().try_fold(0u64, |all, p| all.checked_add(p.len).filter(|_| fits(p.at, p.len)))?;
    if !fits(0, whole) {
        return None;
    }
    for p in &e.pieces {
        let mut all = p.bytes.to_vec();
        all.resize(p.len as usize, 0);
        l.begins.push((from + p.at, all.into()));
    }
    e.pieces.iter().map(|p| p.at + p.len).max()
}

/// The kernel, that has to end before `end`.
fn linux(l: &mut Loaded, k: &Kernel, end: u64, memory: u64) -> Result<(), Refused> {
    let no = |what: &str, why: String| Refused::new(format!("could not load {what}: {why}"));
    let what = "the kernel";
    let bytes = program::whole(k.kernel.as_ref(), memory).map_err(|e| no(what, e.to_string()))?;
    let first = l.begins.len();
    let (mut entry, last);
    let is_linux;
    if program::is_elf(&bytes) {
        let e = program::elf(&bytes).map_err(|e| no(what, e.to_string()))?;
        last = pieces(l, &e, 0, &|at, len| at.checked_add(len).is_some_and(|last| last <= end)).ok_or_else(|| no(what, "it is not for s390x, or does not fit in the memory".into()))?;
        entry = e.entry;
        is_linux = [LINUX, LINUX_OLD].contains(&entry);
    } else {
        last = bytes.len() as u64;
        if last > end {
            return Err(no(what, format!("its {last} bytes do not fit in the memory")));
        }
        // The word of a start of long ago says it, in its low bits.
        let word = bytes.get(4..8).ok_or_else(|| no(what, "it is too short".into()))?;
        entry = Order::Big.number(word) & 0x7fff_ffff;
        is_linux = bytes.get(NAME as usize..).is_some_and(|b| b.starts_with(b"S390EP"));
        l.begins.push((0, bytes.into()));
    }
    // What is loaded so far, without the firmware.
    let loaded = |at: u64| {
        let found = l.begins[first..].iter().rev().find_map(|(from, b)| b.get(usize::try_from(at.checked_sub(*from)?).ok()?..)?.get(..8).map(|b| Order::Big.number(b)));
        found.unwrap_or(0)
    };
    if !is_linux {
        l.entry = Some(entry);
        return Ok(());
    }
    entry = LINUX;
    let most = match loaded(LINE_MOST) {
        0 => LINE_USUAL,
        n => n,
    };
    let line = [k.line.as_bytes(), &[0]].concat();
    if line.len() as u64 > most {
        return Err(Refused::new(format!("kernel command line exceeds maximum size: {} > {most}", line.len())));
    }
    if LINE.checked_add(line.len() as u64).is_none_or(|last| last > end) {
        return Err(no(what, "its command line does not fit in the memory".into()));
    }
    l.begins.push((LINE, line.into()));
    if let Some(file) = &k.disk {
        let what = "the first disk";
        let bytes = program::whole(file.as_ref(), memory).map_err(|e| no(what, e.to_string()))?;
        // After the kernel, with 1 MiB between them.
        let at = last.max(LINE).saturating_add(MIB).next_multiple_of(MIB).max(DISK_LEAST);
        if at.checked_add(bytes.len() as u64).is_none_or(|last| last > end) {
            return Err(no(what, format!("its {} bytes do not fit in the memory after the kernel", bytes.len())));
        }
        l.begins.push((DISK, [at, bytes.len() as u64].map(u64::to_be_bytes).concat().into()));
        l.begins.push((at, bytes.into()));
    }
    l.entry = Some(entry);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_boot::given::Shared;

    const MEMORY: u64 = 64 * MIB;

    fn elf(order: Order, machine: u16, entry: u64, at: u64, bytes: &[u8], len: u64) -> Vec<u8> {
        let mut b = b"\x7fELF\x02".to_vec();
        b.push(if order == Order::Big { 2 } else { 1 });
        b.resize(16, 0);
        let mut put = |value: u64, size: usize| match order {
            Order::Big => b.extend(&value.to_be_bytes()[8 - size..]),
            Order::Little => b.extend(&value.to_le_bytes()[..size]),
        };
        for (value, size) in [(2u64, 2), (machine.into(), 2), (1, 4), (entry, 8), (64, 8), (0, 8), (0, 4), (64, 2), (56, 2), (1, 2), (0, 2), (0, 2), (0, 2)] {
            put(value, size);
        }
        for (value, size) in [(1u64, 4), (7, 4), (120, 8), (at, 8), (at, 8), (bytes.len() as u64, 8), (len, 8), (8, 8)] {
            put(value, size);
        }
        b.extend(bytes);
        b
    }
    fn given(bytes: Vec<u8>) -> Firmware {
        Firmware::Given(Arc::new(bytes))
    }
    fn kernel(bytes: Vec<u8>, disk: Option<usize>, line: &str) -> Kernel {
        Kernel { kernel: Arc::new(bytes), disk: disk.map(|n| Arc::new(vec![7u8; n]) as Shared), line: line.into(), tree: None, shim: None }
    }
    /// One of Linux that takes a line of so many bytes.
    fn image(len: usize, line: u64) -> Vec<u8> {
        let mut b = vec![0; len];
        b[4..8].copy_from_slice(&0x8000_1234u32.to_be_bytes());
        b[NAME as usize..][..6].copy_from_slice(b"S390EP");
        b[LINE_MOST as usize..][..8].copy_from_slice(&line.to_be_bytes());
        b
    }

    #[test]
    fn a_firmware() {
        let l = load(&given(elf(Order::Big, S390, 0x100, 0x20, b"code", 16)), None, 128 * MIB + MIB).unwrap();
        let from = 126 * MIB;
        assert_eq!((l.entry, l.begins.len(), l.begins[0].0), (Some(from + 0x100), 1, from + 0x20));
        assert_eq!(&l.begins[0].1[..], b"code\0\0\0\0\0\0\0\0\0\0\0\0");
        // Over 2 GiB it is under them.
        let l = load(&given(elf(Order::Big, S390, 0, 0, b"code", 4)), None, 1 << 40).unwrap();
        assert_eq!(l.entry, Some((1 << 31) - 3 * MIB));
        let l = load(&given(vec![1; 4096]), None, MEMORY).unwrap();
        assert_eq!((l.entry, l.begins[0].0), (Some(0x9000), 0x9000));
        for (bad, memory) in [
            (vec![1; 4097], MEMORY),
            (elf(Order::Big, S390, 0, 0, b"code", 4), 2 * MIB),
            (elf(Order::Little, S390, 0, 0, b"code", 4), MEMORY),
            (elf(Order::Big, 21, 0, 0, b"code", 4), MEMORY),
            (elf(Order::Big, S390, 0, 3 * MIB - 3, b"code", 4), MEMORY),
            (elf(Order::Big, S390, 3 * MIB, 0, b"code", 4), MEMORY),
            (elf(Order::Big, S390, 0, u64::MAX - 8, b"code", 4), MEMORY),
            (elf(Order::Big, S390, 0, 0, b"code", u64::MAX >> 1), MEMORY),
        ] {
            assert!(load(&given(bad), None, memory).is_err());
        }
        assert!(load(&given(elf(Order::Big, S390, 0, 3 * MIB - 4, b"code", 4)), None, MEMORY).is_ok());
        assert_eq!(load(&Firmware::Usual, None, MEMORY).unwrap().entry, None);
    }

    #[test]
    fn a_kernel_of_linux() {
        let l = load(&Firmware::Usual, Some(&kernel(image(0x2_0000, 0), Some(5), "root=/dev/vda")), MEMORY).unwrap();
        assert_eq!((l.entry, l.begins.iter().map(|b| b.0).collect::<Vec<_>>()), (Some(LINUX), vec![0, LINE, DISK, 8 * MIB]));
        assert_eq!(&l.begins[1].1[..], b"root=/dev/vda\0");
        assert_eq!(&l.begins[2].1[..], [8 * MIB, 5].map(u64::to_be_bytes).concat());
        // A big one, with 1 MiB free after it.
        let l = load(&Firmware::Usual, Some(&kernel(image(8 * MIB as usize + 1, 0), Some(5), "")), MEMORY).unwrap();
        assert_eq!(l.begins[3].0, 10 * MIB);
        let line = |most: u64, len: usize| load(&Firmware::Usual, Some(&kernel(image(0x2_0000, most), None, &"x".repeat(len))), MEMORY).err().map(|e| e.to_string());
        assert_eq!((line(0, 895), line(0, 896).as_deref()), (None, Some("kernel command line exceeds maximum size: 897 > 896")));
        assert_eq!((line(4096, 4095), line(4096, 4096).is_some()), (None, true));
        // One that says that it takes any line, and a line that is not of the memory.
        assert!(line(u64::MAX, 63 << 20).is_none() && line(u64::MAX, 64 << 20).is_some());
    }

    #[test]
    fn another_program() {
        let mut b = vec![0; 16];
        b[4..8].copy_from_slice(&0x8000_1234u32.to_be_bytes());
        assert_eq!(load(&Firmware::Usual, Some(&kernel(b.clone(), None, "")), MEMORY).unwrap().entry, Some(0x1234));
        assert!(load(&Firmware::Usual, Some(&kernel(b[..7].to_vec(), None, "")), MEMORY).is_err());
        let l = load(&Firmware::Usual, Some(&kernel(elf(Order::Big, S390, 0x3000, 0x3000, b"x", 1), None, "ignored")), MEMORY).unwrap();
        assert_eq!((l.entry, l.begins.len()), (Some(0x3000), 1));
        // An ELF of Linux has its line too.
        let l = load(&Firmware::Usual, Some(&kernel(elf(Order::Big, S390, LINUX, LINUX, b"x", 1), None, "a")), MEMORY).unwrap();
        assert_eq!((l.entry, l.begins.len()), (Some(LINUX), 2));
        // With a firmware the kernel begins, and may not be over it.
        let bios = given(elf(Order::Big, S390, 0, 0, b"code", 4));
        assert_eq!(load(&bios, Some(&kernel(b, None, "")), MEMORY).unwrap().entry, Some(0x1234));
        assert!(load(&bios, Some(&kernel(vec![0; 62 << 20], None, "")), MEMORY).is_err());
        assert!(load(&bios, Some(&kernel(image(0x2_0000, 0), Some(60 << 20), "")), MEMORY).is_err());
    }
}
