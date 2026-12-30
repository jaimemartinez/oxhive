// Spec: docs/engine-specs/riscv-virt.md
// Public: OpenSBI, docs/firmware/fw_dynamic.md (BSD-2-Clause); The RISC-V Instruction Set Manual, volumes I and II
//! What there is in the memory of a board of RISC-V when its processors start: the firmware, the program that it starts, its first disk and the tree of devices.
use crate::board::Firmware;
use crate::program;
use oxhive_engine_base::{Order, Refused};
use oxhive_engine_boot::given::{Kernel, Shared};
use std::sync::Arc;

/// As an ELF file says it.
const RISCV: u16 = 243;
const TREE_STEP: u64 = 2 << 20;
/// The tree of devices of 32 bits is seen by Linux only below here.
const TREE_MOST_OF_32: u64 = 3 << 30;
const DISK_AFTER: u64 = 512 << 20;

/// The memory of a board.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub at: u64,
    pub len: u64,
    /// Its processors are of 64 bits.
    pub wide: bool,
}

#[derive(Default)]
pub struct Loaded {
    pub begins: Vec<(u64, Arc<[u8]>)>,
    /// Where the processors go, if there is something for them.
    pub first: Option<u64>,
    /// Where the firmware ends, or where it would begin.
    pub after: u64,
    /// The program that the firmware starts.
    pub kernel: Option<u64>,
    /// The first byte and the one after the last one.
    pub disk: Option<(u64, u64)>,
    /// The last of all that was put.
    end: u64,
}

/// Where one was put: where it begins and where it ends, and where it wants to start.
struct Put {
    at: u64,
    end: u64,
    entry: u64,
}

impl Room {
    fn holds(&self, at: u64, len: u64) -> bool {
        at.checked_sub(self.at).and_then(|from| self.len.checked_sub(from)).is_some_and(|left| len <= left)
    }
    fn put(&self, what: &str, file: &Shared, at: u64, begins: &mut Vec<(u64, Arc<[u8]>)>) -> Result<Put, Refused> {
        let bytes = program::whole(file.as_ref(), self.len).map_err(|e| Refused::new(format!("{what}: {e}")))?;
        let no = |why: String| Refused::new(format!("{what}: {why}"));
        if !program::is_elf(&bytes) {
            let len = bytes.len() as u64;
            if !self.holds(at, len) {
                return Err(no(format!("its {len} bytes do not fit in the memory at {at:#x}")));
            }
            begins.push((at, bytes.into()));
            return Ok(Put { at, end: at + len, entry: at });
        }
        let e = program::elf(&bytes).map_err(|e| no(e.to_string()))?;
        if e.machine != RISCV || e.order != Order::Little || e.wide != self.wide {
            return Err(no(format!("it is not for a RISC-V of {} bits", if self.wide { 64 } else { 32 })));
        }
        // All of them are measured before any one is copied: they could be thousands in the same place.
        let whole = e.pieces.iter().try_fold(0u64, |all, p| all.checked_add(p.len).filter(|all| self.holds(p.at, p.len) && *all <= self.len));
        let first = e.pieces.iter().map(|p| p.at).min();
        let (Some(_), Some(first)) = (whole, first) else {
            return Err(no("its pieces do not fit in the memory".into()));
        };
        let mut end = first;
        for p in &e.pieces {
            // It fits in the memory, so its length is a small number.
            let mut all = p.bytes.to_vec();
            all.resize(p.len as usize, 0);
            end = end.max(p.at + p.len);
            begins.push((p.at, all.into()));
        }
        Ok(Put { at: first, end, entry: e.entry })
    }

    /// `flash` is where the first flash is, if a person gave one.
    pub fn load(&self, firmware: &Firmware, kernel: Option<&Kernel>, flash: Option<u64>) -> Result<Loaded, Refused> {
        let mut l = Loaded { after: self.at, end: self.at, ..Loaded::default() };
        if let Firmware::Given(file) = firmware {
            let put = self.put("the firmware", file, self.at, &mut l.begins)?;
            (l.first, l.after, l.end) = (Some(put.entry), put.end, put.end);
        }
        if let Some(k) = kernel {
            let step = if self.wide { 2 << 20 } else { 4 << 20 };
            let put = self.put("the kernel", &k.kernel, l.after.next_multiple_of(step), &mut l.begins)?;
            // It is known only where it begins: the entry of a Linux that is ELF is an address of its own tables.
            l.kernel = Some(put.at);
            l.end = l.end.max(put.end);
            if let Some(disk) = &k.disk {
                let at = put.at + (self.len / 2).min(DISK_AFTER);
                let bytes = program::whole(disk.as_ref(), self.len).map_err(|e| Refused::new(format!("the first disk: {e}")))?;
                if at < l.end || !self.holds(at, bytes.len() as u64) {
                    return Err(Refused::new(format!("the first disk: its {} bytes do not fit in the memory at {at:#x}", bytes.len())));
                }
                l.end = at + bytes.len() as u64;
                l.disk = Some((at, l.end));
                l.begins.push((at, bytes.into()));
            }
        } else if l.first.is_some() {
            l.kernel = flash;
        }
        l.first = l.first.or(l.kernel).or(flash);
        Ok(l)
    }

    /// Puts the tree of devices as high as it can be, and says where.
    pub fn tree(&self, l: &mut Loaded, tree: Vec<u8>) -> Result<u64, Refused> {
        let len = tree.len() as u64;
        let mut top = self.at + self.len;
        if !self.wide && self.at < TREE_MOST_OF_32 {
            top = top.min(TREE_MOST_OF_32);
        }
        let at = top.checked_sub(len).map(|at| at / TREE_STEP * TREE_STEP);
        let at = at.filter(|at| *at >= l.end).ok_or_else(|| Refused::new("there is no place in the memory for the tree of devices after the kernel and its disk"))?;
        l.begins.push((at, tree.into()));
        Ok(at)
    }

    /// The first instructions of all the processors, for a memory that is only read. They tell the firmware which processor it is, where the tree is, and what it has to start.
    pub fn first(&self, l: &Loaded, tree: u64) -> Vec<u8> {
        const A0: u32 = 10;
        const A1: u32 = 11;
        const A2: u32 = 12;
        const T1: u32 = 6;
        const MHARTID: u32 = 0xf14;
        // From the second instruction, that takes its own address, to each word.
        let load = |to: u32, from: u32| (from - 4) << 20 | A2 << 15 | if self.wide { 3 } else { 2 } << 12 | to << 7 | 0x03;
        let code = [
            MHARTID << 20 | 2 << 12 | A0 << 7 | 0x73,
            A2 << 7 | 0x17,
            load(A1, WORDS),
            load(T1, WORDS + 8),
            (WORDS + 16 - 4) << 20 | A2 << 15 | A2 << 7 | 0x13,
            T1 << 15 | 0x67,
        ];
        const WORDS: u32 = 0x20;
        let mut out: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.resize(WORDS as usize, 0);
        out.extend(tree.to_le_bytes());
        out.extend(l.first.unwrap_or(self.at).to_le_bytes());
        // Its mark and its version; the address and the mode of what is next, that is supervisor; no options; and the processor that starts, if there are no others.
        let table = [0x4942_534f, 2, l.kernel.unwrap_or(0), 1, 0, 0];
        out.extend(table.iter().flat_map(|w: &u64| w.to_le_bytes()[..if self.wide { 8 } else { 4 }].to_vec()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::tests::made;

    const ROOM: Room = Room { at: 0x8000_0000, len: 64 << 20, wide: true };
    const NARROW: Room = Room { wide: false, ..ROOM };
    fn file(bytes: &[u8]) -> Shared {
        Arc::new(bytes.to_vec())
    }
    fn kernel(bytes: &[u8], disk: Option<&[u8]>) -> Kernel {
        Kernel { kernel: file(bytes), disk: disk.map(file), line: String::new(), tree: None, shim: None }
    }

    #[test]
    fn each_thing_after_the_one_before() {
        let firmware = Firmware::Given(file(&[1; 5]));
        let l = ROOM.load(&firmware, Some(&kernel(&[2; 7], Some(&[3; 9]))), None).unwrap();
        assert_eq!((l.first, l.after, l.kernel, l.disk), (Some(0x8000_0000), 0x8000_0005, Some(0x8020_0000), Some((0x8220_0000, 0x8220_0009))));
        assert_eq!(NARROW.load(&firmware, Some(&kernel(&[2; 7], None)), None).unwrap().kernel, Some(0x8040_0000));
        // Alone, it is at the beginning; and a flash is started by the firmware, or by nobody.
        let nothing = Firmware::Nothing;
        assert_eq!(ROOM.load(&nothing, Some(&kernel(&[2], None)), None).unwrap().first, Some(0x8000_0000));
        let l = ROOM.load(&firmware, None, Some(0x2000_0000)).unwrap();
        assert_eq!((l.first, l.kernel), (Some(0x8000_0000), Some(0x2000_0000)));
        let l = ROOM.load(&nothing, None, Some(0x2000_0000)).unwrap();
        assert_eq!((l.first, l.kernel), (Some(0x2000_0000), None));
        assert!(ROOM.load(&Firmware::Usual, None, None).unwrap().first.is_none());
    }

    #[test]
    fn a_program_goes_where_it_says_or_nowhere() {
        let elf = |pieces: &[(u32, &[u8], u32)]| made(Order::Little, RISCV, 0, 0xc000_0000, pieces);
        let l = NARROW.load(&Firmware::Nothing, Some(&kernel(&elf(&[(0x8100_0000, b"b", 3), (0x8000_1000, b"a", 1)]), None)), None).unwrap();
        assert_eq!(l.kernel, Some(0x8000_1000));
        assert_eq!(l.begins, [(0x8100_0000, b"b\0\0"[..].into()), (0x8000_1000, b"a"[..].into())]);
        let end = 0x8400_0000u32;
        let load = |bytes: Vec<u8>, room: Room| room.load(&Firmware::Given(file(&bytes)), None, None);
        assert!(load(elf(&[(end - 2, b"ab", 2)]), NARROW).is_ok());
        for bad in [elf(&[(end - 2, b"ab", 3)]), elf(&[(end, b"a", 1)]), elf(&[(0x7fff_ffff, b"ab", 2)]), elf(&[]), elf(&[(0x8000_0000, &b""[..], 0x200_0001); 2]), made(Order::Big, RISCV, 0, 0, &[(end - 8, b"a", 1)]), made(Order::Little, 62, 0, 0, &[(end - 8, b"a", 1)])] {
            assert!(load(bad, NARROW).is_err());
        }
        // One of 32 bits in a machine of 64.
        assert!(load(elf(&[(end - 2, b"ab", 2)]), ROOM).is_err());
        assert!(load(vec![0; 64 << 20], ROOM).is_ok() && load(vec![0; (64 << 20) + 1], ROOM).is_err());
    }

    #[test]
    fn the_tree_is_as_high_as_it_can() {
        let at = |room: Room, len| room.tree(&mut room.load(&Firmware::Nothing, None, None).unwrap(), vec![0; len]);
        assert_eq!(at(ROOM, 100).unwrap(), 0x83e0_0000);
        assert_eq!(at(ROOM, 2 << 20).unwrap(), 0x83e0_0000);
        assert_eq!(at(ROOM, (2 << 20) + 1).unwrap(), 0x83c0_0000);
        assert_eq!(at(Room { len: 4 << 30, ..NARROW }, 100).unwrap(), 0xbfe0_0000);
        assert_eq!(at(Room { len: 4 << 30, ..ROOM }, 100).unwrap(), 0x1_7fe0_0000);
        let mut l = ROOM.load(&Firmware::Given(file(&vec![0; 62 << 20])), None, None).unwrap();
        assert!(ROOM.tree(&mut l, vec![0; 100]).is_ok());
        let mut l = ROOM.load(&Firmware::Given(file(&vec![0; (62 << 20) + 1])), None, None).unwrap();
        assert!(ROOM.tree(&mut l, vec![0; 100]).is_err());
    }

    #[test]
    fn a_disk_that_does_not_fit_is_refused() {
        let load = |kernel_len: usize, disk: usize| ROOM.load(&Firmware::Nothing, Some(&kernel(&vec![0; kernel_len], Some(&vec![0; disk]))), None);
        assert!(load(32 << 20, 32 << 20).is_ok());
        assert!(load((32 << 20) + 1, 1).is_err() && load(1, (32 << 20) + 1).is_err());
    }

    /// What it does, by a processor that knows only these instructions.
    #[test]
    fn the_first_instructions() {
        for room in [ROOM, NARROW] {
            let l = Loaded { first: Some(0x8000_0040), kernel: Some(0x8020_0000), ..Loaded::default() };
            let rom = room.first(&l, 0x83e0_0000);
            let word = |at: usize, wide: bool| u64::from(u32::from_le_bytes(rom[at..at + 4].try_into().unwrap())) | if wide { u64::from(u32::from_le_bytes(rom[at + 4..at + 8].try_into().unwrap())) << 32 } else { 0 };
            let mut r = [0u64; 32];
            let mut pc = 0;
            loop {
                let i = word(pc, false) as u32;
                let (to, from, imm) = ((i >> 7 & 31) as usize, (i >> 15 & 31) as usize, i >> 20);
                match (i & 0x7f, i >> 12 & 7) {
                    (0x73, 2) => {
                        assert_eq!((imm, from), (0xf14, 0));
                        r[to] = 7;
                    }
                    (0x17, 0) => r[to] = pc as u64,
                    (0x03, n) => {
                        assert_eq!(n, if room.wide { 3 } else { 2 });
                        let at = r[from] as usize + imm as usize;
                        assert_eq!(at % 8, 0);
                        r[to] = word(at, room.wide);
                    }
                    (0x13, 0) => r[to] = r[from] + u64::from(imm),
                    (0x67, 0) => break assert_eq!((r[from], to, imm), (0x8000_0040, 0, 0)),
                    other => panic!("{other:?}"),
                }
                pc += 4;
            }
            assert_eq!((r[10], r[11]), (7, 0x83e0_0000));
            let each = if room.wide { 8 } else { 4 };
            assert_eq!([0, 1, 2, 3, 4, 5].map(|n| word(r[12] as usize + n * each, room.wide)), [0x4942_534f, 2, 0x8020_0000, 1, 0, 0]);
        }
    }
}
