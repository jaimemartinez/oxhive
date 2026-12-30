// Spec: docs/engine-specs/loongarch-virt.md
// Public: LoongArch Reference Manual, volume 1; Unified Extensible Firmware Interface Specification 2.10, 4.3 and 4.6; Booting Linux/LoongArch (the kernel, Documentation/arch/loongarch/booting.rst)
//! What there is in the memory of the machine of LoongArch when it starts a kernel without a firmware: the kernel, its first disk, its command line, the table by which it finds the rest, and what the other processors do until they are called.
use crate::program;
use oxhive_engine_base::{Order, Refused};
use oxhive_engine_boot::given::Kernel;
use oxhive_engine_tables::aml::uuid_bytes;
use oxhive_engine_tables::machine::Span;
use std::sync::Arc;

/// As an ELF file says it.
const LOONGARCH: u16 = 258;
/// The kernel says its addresses as it sees them: these bits are those of the memory.
const REAL: u64 = (1 << 48) - 1;
/// The command line, with the zero at its end, is under the table.
const LINE: usize = 512;
const TABLE: u64 = LINE as u64;
/// How long the table is, and where what it points at goes.
const TABLE_LEN: usize = 120;
const LIST: u64 = 0x280;
const DISK: u64 = 0x2c0;
const DISK_STEP: u64 = 64 << 10;

pub struct Loaded {
    pub begins: Vec<(u64, Arc<[u8]>)>,
    /// Where the first processor goes, and what it has in its registers 4, 5 and 6.
    pub entry: u64,
    pub registers: [u64; 3],
}

/// `memory` is that of the machine, and `tree` where the tree of devices is, that nobody else can take.
pub fn load(k: &Kernel, memory: &[Span], tree: Span) -> Result<Loaded, Refused> {
    let no = |what: &str, why: String| Refused::new(format!("{what}: {why}"));
    let holds = |at: u64, len: u64| {
        let Some(last) = at.checked_add(len.max(1) - 1) else { return false };
        // Neither the first bytes, that have the command line and the tables, nor the tree.
        memory.iter().any(|m| m.first <= at && last <= m.last) && at >= DISK + 16 && (last < tree.first || at > tree.last)
    };
    let most: u64 = memory.iter().map(|m| m.len()).max().unwrap_or(0);
    let mut begins: Vec<(u64, Arc<[u8]>)> = Vec::new();

    let what = "the kernel";
    let bytes = program::whole(k.kernel.as_ref(), most).map_err(|e| no(what, e.to_string()))?;
    let (entry, end, len);
    if program::is_elf(&bytes) {
        let e = program::elf(&bytes).map_err(|e| no(what, e.to_string()))?;
        if e.machine != LOONGARCH || e.order != Order::Little || !e.wide {
            return Err(no(what, "it is not for a LoongArch of 64 bits".into()));
        }
        // All of them are measured before any one is copied: they could be thousands in the same place.
        let whole = e.pieces.iter().try_fold(0u64, |all, p| all.checked_add(p.len).filter(|all| holds(p.at & REAL, p.len) && *all <= most));
        let last = e.pieces.iter().map(|p| (p.at & REAL) + p.len).max();
        let (Some(whole), Some(last)) = (whole, last) else { return Err(no(what, "its pieces do not fit in the memory".into())) };
        for p in &e.pieces {
            // It fits in the memory, so its length is a small number.
            let mut all = p.bytes.to_vec();
            all.resize(p.len as usize, 0);
            begins.push((p.at & REAL, all.into()));
        }
        (entry, end, len) = (e.entry & REAL, last, whole);
    } else {
        let word = |at: usize| bytes.get(at..at + 8).map(|b| Order::Little.number(b));
        if bytes.get(4..8) == Some(b"zimg") {
            return Err(no(what, "one that is compressed (zboot) is not there yet".into()));
        }
        const LINUX: [u8; 4] = 0x8182_23cdu32.to_le_bytes();
        let (Some(first), Some(at), true) = (word(8), word(24), bytes.starts_with(b"MZ") && bytes.get(56..60) == Some(&LINUX[..])) else {
            return Err(no(what, "it is neither ELF nor an image of Linux".into()));
        };
        let at = at & REAL;
        len = bytes.len() as u64;
        if !holds(at, len) {
            return Err(no(what, format!("its {len} bytes do not fit in the memory at {at:#x}")));
        }
        (entry, end) = (first & REAL, at + len);
        begins.push((at, bytes.into()));
    }

    let mut disk = [0; 2];
    if let Some(file) = &k.disk {
        let what = "the first disk";
        let bytes = program::whole(file.as_ref(), most).map_err(|e| no(what, e.to_string()))?;
        let at = len.checked_mul(4).and_then(|more| end.checked_add(more)).and_then(|at| at.checked_next_multiple_of(DISK_STEP));
        let at = at.filter(|at| holds(*at, bytes.len() as u64)).ok_or_else(|| no(what, format!("its {} bytes do not fit in the memory after the kernel", bytes.len())))?;
        disk = [at, bytes.len() as u64];
        begins.push((at, bytes.into()));
    }

    let line = k.line.as_bytes();
    if line.len() >= LINE || line.contains(&0) {
        return Err(no("the command line", format!("it is longer than {} bytes, or has a zero in it", LINE - 1)));
    }
    let mut first = line.to_vec();
    first.resize(LINE, 0);
    first.extend(table());
    first.resize(LIST as usize, 0);
    for (id, at) in [("5568e427-68fc-4f3d-ac74-ca555231cc68", DISK), ("b1b621d5-f19c-41a5-830b-d9152c69aae0", tree.first)] {
        first.extend(uuid_bytes(id));
        first.extend(at.to_le_bytes());
    }
    first.resize(DISK as usize, 0);
    first.extend(disk.iter().flat_map(|n| n.to_le_bytes()));
    begins.push((0, first.into()));
    Ok(Loaded { begins, entry, registers: [1, 0, TABLE] })
}

/// The table of the system of EFI, that has nothing but its list of two.
fn table() -> [u8; TABLE_LEN] {
    let mut t = [0; TABLE_LEN];
    let mut put = |at: usize, what: &[u8]| t[at..at + what.len()].copy_from_slice(what);
    put(0, b"IBI SYST");
    put(8, &(2u32 << 16 | 100).to_le_bytes());
    put(12, &(TABLE_LEN as u32).to_le_bytes());
    put(104, &2u64.to_le_bytes());
    put(112, &LIST.to_le_bytes());
    let sum = sum(&t);
    t[16..20].copy_from_slice(&sum.to_le_bytes());
    t
}
/// The CRC of 32 bits of EFI.
fn sum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| c >> 1 ^ (0xedb8_8320 & (c & 1).wrapping_neg())))
}

/// What a processor does until another one writes in its first box where it has to go.
pub fn waits() -> Vec<u8> {
    const T0: u32 = 12;
    const T1: u32 = 13;
    const T2: u32 = 14;
    const T3: u32 = 15;
    const CRMD: u32 = 0;
    const ECFG: u32 = 4;
    // One register, another, and a number of 12 bits.
    let three = |code: u32, to: u32, from: u32, n: u32| code | (n & 0xfff) << 10 | from << 5 | to;
    let ori = |to, from, n| three(0x0380_0000, to, from, n);
    let two = |code: u32, value: u32, at: u32| code | at << 5 | value;
    let [read_word, read_long, write_word, write_long] = [0x0648_0800, 0x0648_0c00, 0x0648_1800, 0x0648_1c00];
    // `from` is 1 for all the bits, or the register that says which ones.
    let control = |value: u32, from: u32, which: u32| 0x0400_0000 | which << 10 | from << 5 | value;
    let code = [
        // No interrupts, but that between processors wakes it.
        ori(T0, 0, 1 << 2),
        control(0, T0, CRMD),
        0x1400_0000 | 1 << 5 | T1, // Its registers begin at 0x1000.
        ori(T0, 0, 1),
        0x0040_0000 | 1 << 15 | 12 << 10 | T0 << 5 | T0,
        control(T0, 1, ECFG),
        ori(T2, T1, 0x20),
        two(write_long, 0, T2),
        ori(T3, T1, 4),
        three(0x0280_0000, T0, 0, 0xfff),
        two(write_word, T0, T3),
        // Until the low half is not 0.
        0x0648_8000,
        two(read_word, T0, T2),
        0x4000_0000 | (0u32.wrapping_sub(2) & 0xffff) << 10 | T0 << 5 | 0x1f,
        // What called it is cleared, and it goes.
        two(read_word, T0, T1),
        ori(T3, T1, 0xc),
        two(write_word, T0, T3),
        control(0, 1, ECFG),
        two(read_long, T0, T2),
        0x4c00_0000 | T0 << 5,
    ];
    code.iter().flat_map(|w: &u32| w.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_boot::given::Shared;

    const MEMORY: [Span; 1] = [Span { first: 0, last: (64 << 20) - 1 }];
    const TREE: Span = Span { first: 0x10_0000, last: 0x1f_ffff };

    fn kernel(bytes: Vec<u8>, disk: Option<usize>, line: &str) -> Kernel {
        Kernel { kernel: Arc::new(bytes), disk: disk.map(|n| Arc::new(vec![7u8; n]) as Shared), line: line.into(), tree: None, shim: None }
    }
    fn image(at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len.max(64)];
        b[..2].copy_from_slice(b"MZ");
        b[8..16].copy_from_slice(&(0x9000_0000_0000_0000 | (at + 0x40)).to_le_bytes());
        b[24..32].copy_from_slice(&at.to_le_bytes());
        b[56..60].copy_from_slice(&0x8182_23cdu32.to_le_bytes());
        b
    }
    /// One of 64 bits with a piece: where, how many bytes there are, and its whole length.
    fn elf(machine: u16, at: u64, there: u64, len: u64) -> Vec<u8> {
        let mut b = b"\x7fELF\x02\x01".to_vec();
        b.resize(16, 0);
        for (value, size) in [(2u64, 2), (machine.into(), 2), (1, 4), (at + 8, 8), (64, 8), (0, 8), (0, 4), (64, 2), (56, 2), (1, 2), (0, 2), (0, 2), (0, 2)] {
            b.extend(&value.to_le_bytes()[..size]);
        }
        for (value, size) in [(1u64, 4), (7, 4), (120, 8), (at, 8), (at, 8), (there, 8), (len, 8), (8, 8)] {
            b.extend(&value.to_le_bytes()[..size]);
        }
        b.resize(120 + there as usize, 0x5a);
        b
    }

    #[test]
    fn each_thing_goes_to_its_place() {
        let l = load(&kernel(image(0x20_0000, 0x1_0000), Some(9), "console=ttyS0"), &MEMORY, TREE).unwrap();
        assert_eq!((l.entry, l.registers), (0x20_0040, [1, 0, 0x200]));
        // After the kernel, and four times as much.
        assert_eq!([l.begins[0].0, l.begins[1].0, l.begins[2].0], [0x20_0000, 0x25_0000, 0]);
        let first = &l.begins[2].1;
        let word = |at: usize| u64::from_le_bytes(first[at..at + 8].try_into().unwrap());
        assert!(first.starts_with(b"console=ttyS0\0"));
        assert_eq!((&first[0x200..0x208], word(0x200 + 104)), (&b"IBI SYST"[..], 2));
        let list = word(0x200 + 112) as usize;
        assert_eq!((word(list + 16), word(list + 40)), (0x2c0, 0x10_0000));
        assert_eq!(first[list..list + 4], [0x27, 0xe4, 0x68, 0x55]);
        assert_eq!((word(0x2c0), word(0x2c8)), (0x25_0000, 9));
        // ELF, with addresses as the kernel sees them.
        let l = load(&kernel(elf(LOONGARCH, 0x9000_0000_0020_0000, 4, 0x100), None, ""), &MEMORY, TREE).unwrap();
        assert_eq!((l.entry, l.begins[0].0, l.begins[0].1.len(), l.begins[0].1[3], l.begins[0].1[4]), (0x20_0008, 0x20_0000, 0x100, 0x5a, 0));
    }

    /// The first that does not fit, and the greatest that a file can say.
    #[test]
    fn what_does_not_fit_is_refused() {
        let end = 64 << 20;
        let good = |k: Kernel| load(&k, &MEMORY, TREE).is_ok();
        assert!(good(kernel(image(end - 64, 64), None, "")));
        for at in [end - 63, end, REAL, 0, 0x100, 0x10_0000, 0x1f_ffff, 0x10_0000 - 63] {
            assert!(!good(kernel(image(at, 64), None, "")), "{at:#x}");
        }
        assert!(good(kernel(elf(LOONGARCH, end - 0x100, 4, 0x100), None, "")));
        for (machine, at, len) in [(LOONGARCH, end - 0x100, 0x101), (LOONGARCH, end, 4), (LOONGARCH, 0x20_0000, u64::MAX >> 1), (LOONGARCH, REAL, 4), (243, 0x20_0000, 4)] {
            assert!(!good(kernel(elf(machine, at, 4, len), None, "")), "{at:#x} {len:#x}");
        }
        // The disk: 48 MiB of kernel leave nothing for it.
        assert!(!good(kernel(image(0x20_0000, 13 << 20), Some(1), "")));
        assert!(!good(kernel(image(0x20_0000, 64), Some(63 << 20), "")));
        assert!(good(kernel(image(0x20_0000, 64), None, &"x".repeat(511))));
        assert!(!good(kernel(image(0x20_0000, 64), None, &"x".repeat(512))));
        for bad in [vec![], b"MZ".to_vec(), vec![0; 64], b"MZ\0\0zimg".to_vec()] {
            assert!(!good(kernel(bad, None, "")));
        }
        assert!(load(&kernel(image(0x20_0000, 64), None, ""), &[], TREE).is_err());
    }

    #[test]
    fn the_sum_is_that_of_everybody() {
        assert_eq!(sum(b"123456789"), 0xcbf4_3926);
    }

    /// What it does, by a processor that knows only these instructions.
    #[test]
    fn one_waits_until_it_is_called() {
        let code: Vec<u32> = waits().chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let (mut r, mut pc, mut slept) = ([0u64; 32], 0usize, 0);
        let mut own = std::collections::BTreeMap::from([(0x1020u64, 0xdead_u64), (0x1000, 1)]);
        let mut control = [0xfu64, 0, 0, 0, 0];
        let to = loop {
            let i = code[pc];
            let (rd, rj, n) = ((i & 31) as usize, (i >> 5 & 31) as usize, i >> 10 & 0xfff);
            pc += 1;
            match i {
                i if i >> 22 == 0x0e => r[rd] = r[rj] | u64::from(n),
                i if i >> 22 == 0x0a => r[rd] = r[rj].wrapping_add(((n << 20) as i32 >> 20) as u64),
                i if i >> 15 == 0x81 => r[rd] = r[rj] << (n & 31),
                i if i >> 25 == 0x0a => r[rd] = u64::from(i >> 5 & 0xf_ffff) << 12,
                i if i >> 24 == 4 => {
                    let which = &mut control[(i >> 10 & 0x3fff) as usize];
                    let bits = if rj == 1 { u64::MAX } else { r[rj] };
                    (*which, r[rd]) = (*which & !bits | r[rd] & bits, *which);
                }
                i if i >> 15 == 0xc91 => {
                    slept += 1;
                    assert!(slept < 5 && control[4] == 1 << 12 && control[0] & 4 == 0);
                    if slept == 3 {
                        own.insert(0x1020, 0x9000_0000_0123_4560);
                    }
                }
                i if i >> 10 == 0x19202 => r[rd] = own.get(&r[rj]).copied().unwrap_or(0) & 0xffff_ffff,
                i if i >> 10 == 0x19203 => r[rd] = own.get(&r[rj]).copied().unwrap_or(0),
                i if i >> 10 == 0x19206 => {
                    own.insert(r[rj], r[rd] & 0xffff_ffff);
                }
                i if i >> 10 == 0x19207 => {
                    own.insert(r[rj], r[rd]);
                }
                i if i >> 26 == 0x10 => {
                    let by = ((i & 31) << 16 | i >> 10 & 0xffff) << 11;
                    if r[rj] == 0 {
                        pc = (pc as i64 - 1 + i64::from(by as i32 >> 11)) as usize;
                    }
                }
                i if i >> 26 == 0x13 => break r[rj],
                i => panic!("{i:#x}"),
            }
            r[0] = 0;
        };
        assert_eq!((to, slept, control[4]), (0x9000_0000_0123_4560, 3, 0));
        assert_eq!((own[&0x1004], own[&0x100c]), (0xffff_ffff, 1));
    }
}
