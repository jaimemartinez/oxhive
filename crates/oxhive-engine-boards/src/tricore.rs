// Spec: docs/engine-specs/tricore.md
//! The two boards of TriCore. They have hardly more than memory: no interrupts, no serial port, no buses.
use crate::board::{self, Board, On, Wanted};
use crate::program;
use crate::small::Build;
use oxhive_engine_base::{Order, Refused};

const ON: On = On { program: "tricore", cpu: "tc1796-tricore-cpu", order: Order::Little, usual: false };

pub static TESTBOARD: Board = Board { name: "tricore_testboard", about: "a minimal TriCore board", on: &[ON], models: &["tc1796", "tc1797", "tc27x", "tc37x"], make: testboard, ..Board::PLAIN };
/// Its processor is in the chip, and what a person says of it changes nothing.
pub static TC277: Board = Board { name: "KIT_AURIX_TC277_TRB", about: "Infineon AURIX TriBoard TC277 (D-Step)", on: &[On { cpu: "", ..ON }], make: tc277, ..Board::PLAIN };

/// TriCore, as an ELF file says it.
const TRICORE: u16 = 44;
/// The longest file of a program.
const FILE: u64 = 256 << 20;

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

const TESTBOARD_MEMORY: [(&str, u64, u64); 6] = [
    ("powerlink_ext_c.ram", 0x8000_0000, 2 * MIB),
    ("powerlink_ext_d.ram", 0xa100_0000, 4 * MIB),
    ("powerlink_int_c.ram", 0xd400_0000, 48 * KIB),
    ("powerlink_int_d.ram", 0xd000_0000, 48 * KIB),
    ("powerlink_pcp_data.ram", 0xf005_0000, 16 * KIB),
    ("powerlink_pcp_text.ram", 0xf006_0000, 32 * KIB),
];
/// Seen at one place.
const TC277_MEMORY: [(&str, u64, u64); 16] = [
    ("CPU2.DSPR", 0x5000_0000, 120 * KIB),
    ("CPU2.DCACHE", 0x5001_e000, 8 * KIB),
    ("CPU2.DTAG", 0x500c_0000, 0xc00),
    ("CPU2.PSPR", 0x5010_0000, 32 * KIB),
    ("CPU2.PCACHE", 0x5010_8000, 16 * KIB),
    ("CPU2.PTAG", 0x501c_0000, 0x1800),
    ("CPU1.DSPR", 0x6000_0000, 120 * KIB),
    ("CPU1.DCACHE", 0x6001_e000, 8 * KIB),
    ("CPU1.DTAG", 0x600c_0000, 0xc00),
    ("CPU1.PSPR", 0x6010_0000, 32 * KIB),
    ("CPU1.PCACHE", 0x6010_8000, 16 * KIB),
    ("CPU1.PTAG", 0x601c_0000, 0x1800),
    ("CPU0.PCACHE", 0x7010_6000, 8 * KIB),
    ("CPU0.PTAG", 0x701c_0000, 0xc00),
    ("DF0", 0xaf00_0000, MIB + 16 * KIB),
    ("DF1", 0xaf11_0000, 64 * KIB),
];
/// And at two, with the name that it has at each one.
const TC277_TWICE: [(u64, [(&str, u64); 2]); 8] = [
    (112 * KIB, [("CPU0.DSPR", 0x7000_0000), ("LOCAL.DSPR", 0xd000_0000)]),
    (24 * KIB, [("CPU0.PSPR", 0x7010_0000), ("LOCAL.PSPR", 0xc000_0000)]),
    (2 * MIB, [("PF0", 0x8000_0000), ("PF0.U", 0xa000_0000)]),
    (2 * MIB, [("PF1", 0x8020_0000), ("PF1.U", 0xa020_0000)]),
    (32 * KIB, [("OLDA", 0x8fe7_0000), ("OLDA.U", 0xafe7_0000)]),
    (32 * KIB, [(BROM, 0x8fff_8000), ("BROM.U", 0xafff_8000)]),
    (32 * KIB, [("LMURAM", 0x9000_0000), ("LMURAM.U", 0xb000_0000)]),
    (MIB, [("EMEM", 0x9f00_0000), ("EMEM.U", 0xbf00_0000)]),
];
/// The only one that the guest cannot write: it has zeros.
const BROM: &str = "BROM";

fn testboard(w: &Wanted) -> Result<board::Made, Refused> {
    let mut b = Build::with(&TESTBOARD_MEMORY, w.held)?;
    let model = w.cpu.as_deref().and_then(|c| c.split(',').next()).unwrap_or("tc1796");
    let path = b.next();
    processor(b, &path, model, w)
}
fn tc277(w: &Wanted) -> Result<board::Made, Refused> {
    let mut b = Build::with(&TC277_MEMORY, w.held)?;
    for (size, seen) in TC277_TWICE {
        b.mirrored(size, &seen.map(|(_, at)| at), seen[0].0 == BROM)?;
        seen.iter().for_each(|(name, at)| b.region(crate::small::UNATTACHED, name, *at, size, 0));
    }
    b.on_bus("/machine/soc", "tc277d-soc", Build::device([]));
    processor(b, "/machine/soc/tc27x", "tc27x", w)
}

/// Its processor, with the program that it is given in the memory.
fn processor(mut b: Build, path: &str, model: &str, w: &Wanted) -> Result<board::Made, Refused> {
    b.processor(path, model, "tricore", ("", 0), &[]);
    if let Some(k) = &w.kernel {
        let file = program::whole(k.kernel.as_ref(), FILE)?;
        let e = program::elf(&file)?;
        if e.machine != TRICORE || e.order != Order::Little || e.wide {
            return Err(Refused::new("-kernel: the program is of another processor, and this one is TriCore"));
        }
        b.begins(&e.pieces)?;
        if let Some(p) = b.made.processors.first_mut() {
            p.options.push(("start", e.entry));
        }
    }
    Ok(b.done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::tests::made;
    use oxhive_engine_base::{Machine, Reset, Space};
    use oxhive_engine_boot::given::Kernel;
    use std::sync::Arc;

    fn get(m: &Arc<Machine>, at: u64) -> u8 {
        let mut b = [0xee];
        m.door().read(Space::MEMORY, at, &mut b);
        b[0]
    }

    #[test]
    fn what_is_written_is_seen_where_it_has_to() {
        let w = Wanted { program: "tricore", held: true, ..Wanted::default() };
        let m = TESTBOARD.made(&w).unwrap().machine;
        m.reset_all(Reset::On);
        for (name, at, len) in TESTBOARD_MEMORY {
            for at in [at, at + len - 1] {
                m.door().write(Space::MEMORY, at, &[0x5a]);
                assert_eq!(get(&m, at), 0x5a, "{name}");
            }
            assert_eq!(get(&m, at + len), 0, "{name}");
        }
        let m = TC277.made(&w).unwrap().machine;
        m.reset_all(Reset::On);
        for (len, [(name, one), (_, other)]) in TC277_TWICE {
            let to = if name == BROM { 0 } else { 0x5a };
            m.door().write(Space::MEMORY, one, &[0x5a]);
            m.door().write(Space::MEMORY, other + len - 1, &[0x5a]);
            assert_eq!([get(&m, other), get(&m, one + len - 1)], [to; 2], "{name}");
        }
        for (name, at, len) in TC277_MEMORY {
            m.door().write(Space::MEMORY, at + len - 1, &[0x5a]);
            assert_eq!(get(&m, at + len - 1), 0x5a, "{name}");
        }
    }

    #[test]
    fn a_program_goes_to_the_memory_that_there_is() {
        let with = |board: &Board, file: Vec<u8>| board.made(&Wanted { program: "tricore", held: true, kernel: Some(Kernel { kernel: Arc::new(file), disk: None, line: String::new(), tree: None, shim: None }), ..Wanted::default() });
        let elf = |machine, at| made(Order::Little, machine, 0, 0x8000_0000, &[(at, b"abcd", 6)]);
        for b in [&TESTBOARD, &TC277] {
            let m = with(b, elf(TRICORE, 0x8000_0000)).unwrap();
            assert_eq!(m.begins, [(0x8000_0000, b"abcd\0\0"[..].into())]);
            assert_eq!(m.processors[0].options, [("start", 0x8000_0000)]);
            // Of another processor, where there is nothing, and no program at all.
            for bad in [elf(62, 0x8000_0000), elf(TRICORE, 0x4000_0000), elf(TRICORE, 0x4fff_fffe), b"nothing".to_vec()] {
                assert!(with(b, bad).is_err());
            }
        }
    }
}
