// Public: Tool Interface Standard (TIS) Executable and Linking Format (ELF) Specification, version 1.2; ELF-64 Object File Format, version 1.5
//! A program in a file, as those that are given to the smaller boards to run: ELF of 32 and 64 bits, of either order of bytes.
use oxhive_engine_base::{Order, Refused};
use oxhive_engine_boot::linux::Source;

/// Where each piece of it goes.
#[derive(Debug, PartialEq)]
pub struct Elf<'a> {
    /// Which processor it is for (`e_machine`), and what else it says of it (`e_flags`).
    pub machine: u16,
    pub flags: u32,
    /// It is of 64 bits.
    pub wide: bool,
    pub order: Order,
    pub entry: u64,
    pub pieces: Vec<Piece<'a>>,
}
#[derive(Debug, PartialEq)]
pub struct Piece<'a> {
    /// Where it is put (`p_paddr`), and where the program sees it.
    pub at: u64,
    pub seen: u64,
    pub bytes: &'a [u8],
    /// With the zeros after its bytes.
    pub len: u64,
}

/// All that a file has, if it is not longer than `most`.
pub fn whole(file: &dyn Source, most: u64) -> Result<Vec<u8>, Refused> {
    let bad = |e: std::io::Error| Refused::new(format!("the program cannot be read: {e}"));
    let len = file.len().map_err(bad)?;
    if len > most {
        return Err(Refused::new(format!("the program has {len} bytes, and there is no room for more than {most}")));
    }
    let mut all = vec![0; len as usize];
    file.read(0, &mut all).map_err(bad)?;
    Ok(all)
}

pub fn is_elf(file: &[u8]) -> bool {
    file.starts_with(b"\x7fELF")
}

/// Takes one apart. Nothing in it is believed: each piece is inside of the file, and ends before the last address.
pub fn elf(file: &[u8]) -> Result<Elf<'_>, Refused> {
    let bad = |why: &str| Refused::new(format!("it is not a program that can be loaded: {why}"));
    if !is_elf(file) {
        return Err(bad("it is not ELF"));
    }
    let wide = match file.get(4) {
        Some(1) => false,
        Some(2) => true,
        _ => return Err(bad("it is neither of 32 nor of 64 bits")),
    };
    let order = match file.get(5) {
        Some(1) => Order::Little,
        Some(2) => Order::Big,
        _ => return Err(bad("it does not say the order of its bytes")),
    };
    let piece = |at: u64, len: u64| -> Option<&[u8]> {
        let at = usize::try_from(at).ok()?;
        file.get(at..at.checked_add(usize::try_from(len).ok()?)?)
    };
    let get = |at: u64, len: u64| piece(at, len).map(|b| order.number(b)).ok_or_else(|| bad("it is cut short"));
    // Of the head: where its table of pieces is said, and its flags.
    let (word, table_at, flags_at, least) = if wide { (8, 32, 48, 56) } else { (4, 28, 36, 32) };
    let (entry, table, flags) = (get(24, word)?, get(table_at, word)?, get(flags_at, 4)? as u32);
    let (each, many) = (get(flags_at + 6, 2)?, get(flags_at + 8, 2)?);
    if many > 0 && each < least {
        return Err(bad("the table of its pieces has entries that are too short"));
    }
    let mut pieces = Vec::new();
    for n in 0..many {
        // Whole or not at all.
        let one = table.checked_add(n * each).and_then(|at| piece(at, least)).ok_or_else(|| bad("the table of its pieces is beyond its end"))?;
        let of = |narrow: usize, wider: usize| {
            let from = if wide { wider } else { narrow };
            order.number(&one[from..from + word as usize])
        };
        const LOAD: u64 = 1;
        if order.number(&one[..4]) != LOAD {
            continue;
        }
        let (from, seen, at, there, len) = (of(4, 8), of(8, 16), of(12, 24), of(16, 32), of(20, 40));
        if len < there || at.checked_add(len).is_none() {
            return Err(bad("one of its pieces makes no sense"));
        }
        let bytes = piece(from, there).ok_or_else(|| bad("one of its pieces is beyond its end"))?;
        if len > 0 {
            pieces.push(Piece { at, seen, bytes, len });
        }
    }
    Ok(Elf { machine: get(18, 2)? as u16, flags, wide, order, entry, pieces })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// One of 32 bits with these pieces: where, its bytes, and its whole length.
    pub fn made(order: Order, machine: u16, flags: u32, entry: u32, pieces: &[(u32, &[u8], u32)]) -> Vec<u8> {
        let put = |out: &mut Vec<u8>, value: u32, len: usize| {
            let mut b = vec![0; len];
            order.bytes(value.into(), &mut b);
            out.extend(b);
        };
        let mut out = b"\x7fELF\x01".to_vec();
        out.push(if order == Order::Little { 1 } else { 2 });
        out.resize(16, 0);
        for (value, len) in [(2, 2), (machine.into(), 2), (1, 4), (entry, 4), (52, 4), (0, 4), (flags, 4), (52, 2), (32, 2), (pieces.len() as u32, 2), (0, 2), (0, 2), (0, 2)] {
            put(&mut out, value, len);
        }
        let mut from = 52 + 32 * pieces.len() as u32;
        for (at, bytes, len) in pieces {
            for value in [1, from, *at, *at, bytes.len() as u32, *len, 7, 1] {
                put(&mut out, value, 4);
            }
            from += bytes.len() as u32;
        }
        pieces.iter().for_each(|(_, b, _)| out.extend(*b));
        out
    }

    #[test]
    fn it_says_where_each_piece_goes() {
        for order in [Order::Little, Order::Big] {
            let file = made(order, 83, 0x85, 0x10, &[(0, b"abcd", 4), (0x80_0100, b"xy", 10)]);
            let e = elf(&file).unwrap();
            assert_eq!((e.machine, e.flags, e.entry, e.order, e.wide), (83, 0x85, 0x10, order, false));
            assert_eq!(e.pieces, [Piece { at: 0, seen: 0, bytes: b"abcd", len: 4 }, Piece { at: 0x80_0100, seen: 0x80_0100, bytes: b"xy", len: 10 }]);
        }
    }

    #[test]
    fn a_bad_one_is_refused_and_ends_nothing() {
        let good = made(Order::Little, 83, 5, 0, &[(0, b"abcd", 4), (16, b"xy", 2)]);
        for cut in 0..good.len() {
            assert!(elf(&good[..cut]).is_err(), "cut at {cut}");
        }
        for at in 0..116 {
            for value in [0, 1, 2, 0x7f, 0x80, 0xff] {
                let mut other = good.clone();
                other[at] = value;
                // Whatever it says, what is given is of the file and has an end.
                if let Ok(e) = elf(&other) {
                    assert!(e.pieces.iter().all(|p| p.len >= p.bytes.len() as u64 && p.at.checked_add(p.len).is_some()));
                }
            }
        }
        assert!(elf(b"").is_err() && !is_elf(b"\x7fEL"));
    }
}
