//! What a machine starts from, taken from the memory of another UEFI firmware.
//!
//! Only the entries `Boot####` and `BootOrder`, and never its keys: what decides whether Secure Boot
//! protects is always of this node. The other memory comes from outside, so what does not make sense in it is left out.
//! It is laid out as `VariableFormat.h` of EDK II says, for authenticated variables.

use std::collections::BTreeMap;

/// Where the store begins, after the header of the volume.
const STORE: usize = 0x48;
pub(super) const FIRST: usize = STORE + 28;
pub(super) const HEAD: usize = 60;
const MOST_ENTRY: usize = 4 << 10;
const MOST_ENTRIES: usize = 64;
/// Always free for the firmware and the system.
pub(super) const KEEP: usize = 64 << 10;
const KIND: [u8; 16] = [0x78, 0x2c, 0xf3, 0xaa, 0x7b, 0x94, 0x9a, 0x43, 0xa1, 0x80, 0x2e, 0x14, 0x4e, 0xc3, 0x77, 0x92];
/// EFI_GLOBAL_VARIABLE.
pub(super) const GLOBAL: [u8; 16] = [0x61, 0xdf, 0xe4, 0x8b, 0xca, 0x93, 0xd2, 0x11, 0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c];
pub(super) const ADDED: u8 = 0x3f;
pub(super) const LEAVING: u8 = 0x3e;

struct Var {
    at: usize,
    state: u8,
    name: String,
    data: Vec<u8>,
}

fn is_ours(name: &str) -> bool {
    name == "BootOrder" || name.strip_prefix("Boot").is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))
}

pub(super) fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// Where the store of variables ends, if it is one of these.
pub(super) fn bounds(b: &[u8]) -> Option<usize> {
    if b.get(0x28..0x2c)? != b"_FVH" || b.get(STORE..STORE + 16)? != KIND {
        return None;
    }
    STORE.checked_add(u32_at(b, STORE + 16)?).filter(|e| *e <= b.len())
}

/// The entries that there are, and where what is free begins and ends.
fn look(b: &[u8]) -> Option<(Vec<Var>, usize, usize)> {
    let end = bounds(b)?;
    let (mut at, mut out) = (FIRST, vec![]);
    while at + HEAD <= end && b[at..at + 2] == [0xaa, 0x55] {
        let (name, data) = (u32_at(b, at + 36)?, u32_at(b, at + 40)?);
        let (from, middle) = (at + HEAD, (at + HEAD).checked_add(name)?);
        let last = middle.checked_add(data).filter(|e| *e <= end)?;
        let state = b[at + 2];
        if b[at + 44..at + HEAD] == GLOBAL && [ADDED, LEAVING].contains(&state) && name <= 32 && data <= MOST_ENTRY {
            let units: Vec<u16> = b[from..middle].as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
            let name = String::from_utf16_lossy(&units);
            if is_ours(&name) {
                out.push(Var { at, state, name, data: b[middle..last].to_vec() });
            }
        }
        at = last.next_multiple_of(4);
    }
    Some((out, at, end))
}

/// Puts those of `from` in `to`, instead of the ones it had. False if there are none or they do not fit, and then it does not change.
pub(super) fn carry(from: &[u8], to: &mut [u8]) -> bool {
    let (Some((theirs, ..)), Some((old, mut at, end))) = (look(from), look(to)) else { return false };
    let mut new: BTreeMap<String, Var> = BTreeMap::new();
    for v in theirs {
        if v.state == ADDED || !new.contains_key(&v.name) {
            new.insert(v.name.clone(), v);
        }
    }
    let entries = new.len();
    if !(2..=MOST_ENTRIES).contains(&entries) || new.get("BootOrder").is_none_or(|o| o.data.is_empty() || o.data.len() % 2 == 1) {
        return false;
    }
    let mut all = vec![];
    for (name, v) in &new {
        let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // Kept without power, and seen by the firmware and by the system.
        all.extend([0xaa, 0x55, ADDED, 0, 7, 0, 0, 0]);
        all.extend([0; 28]);
        all.extend((name.len() as u32).to_le_bytes());
        all.extend((v.data.len() as u32).to_le_bytes());
        all.extend(GLOBAL);
        all.extend(name);
        all.extend(&v.data);
        all.resize(all.len().next_multiple_of(4), 0xff);
    }
    if at + all.len() + KEEP > end || to[at..at + all.len()].iter().any(|b| *b != 0xff) {
        return false;
    }
    for v in old {
        // As deleted: a bit less, which is all that this memory can do.
        to[v.at + 2] &= 0xfd;
    }
    to[at..at + all.len()].copy_from_slice(&all);
    at += all.len();
    debug_assert!(at < end);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, u8, &[u8], bool)]) -> Vec<u8> {
        let mut b = crate::qemu::template(std::path::Path::new("/there/is/none")).unwrap();
        let mut at = FIRST;
        for (name, state, data, global) in vars {
            let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            let mut v = vec![0xaa, 0x55, *state, 0, 7, 0, 0, 0];
            v.extend([0; 28]);
            v.extend((name.len() as u32).to_le_bytes());
            v.extend((data.len() as u32).to_le_bytes());
            v.extend(if *global { GLOBAL } else { [9; 16] });
            v.extend(name);
            v.extend(*data);
            b[at..at + v.len()].copy_from_slice(&v);
            at = (at + v.len()).next_multiple_of(4);
        }
        b
    }

    fn live(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        look(b).unwrap().0.into_iter().filter(|v| v.state == ADDED).map(|v| (v.name, v.data)).collect()
    }

    #[test]
    fn brings_what_it_starts_from_and_nothing_else() {
        let from = with(&[
            ("PK", ADDED, b"their key", true), ("Boot0000", 0x3d, b"deleted", true), ("Boot0004", LEAVING, b"before", true),
            ("Boot0004", ADDED, b"debian", true), ("BootOrder", ADDED, &[4, 0], true), ("Boot0005", ADDED, b"of another", false), ("BootNext", ADDED, &[4, 0], true),
        ]);
        let mut to = with(&[("PK", ADDED, b"our key", true), ("BootOrder", ADDED, &[1, 0], true), ("Boot0001", ADDED, b"ours", true)]);
        let before = to.clone();
        assert!(carry(&from, &mut to));
        assert_eq!(live(&to), [("Boot0004".into(), b"debian".to_vec()), ("BootOrder".into(), vec![4, 0])]);
        let text = |b: &[u8], t: &[u8]| b.windows(t.len()).any(|w| w == t);
        assert!(text(&to, b"our key") && !text(&to, b"their key") && !text(&to, b"of another"));
        assert_eq!(to.len(), before.len());
        // Again over what it left.
        assert!(carry(&from, &mut to) && live(&to).len() == 2);
    }

    #[test]
    fn leaves_what_makes_no_sense() {
        let good = with(&[("Boot0004", ADDED, b"debian", true), ("BootOrder", ADDED, &[4, 0], true)]);
        let empty = with(&[]);
        for from in [vec![], vec![0; 9], vec![0xff; 540_672], empty.clone(), good[..200].to_vec(), with(&[("BootOrder", ADDED, &[4, 0], true)]), with(&[("Boot0004", ADDED, b"x", true)]), with(&[("Boot0004", ADDED, b"x", true), ("BootOrder", ADDED, &[4], true)])] {
            let mut to = empty.clone();
            assert!(!carry(&from, &mut to) && to == empty);
        }
        assert!(!carry(&good, &mut vec![0xff; 1000]));
        let mut seed = 7u64;
        for _ in 0..20_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let mut from = good.clone();
            from[0x28 + (seed >> 33) as usize % 300] = (seed >> 24) as u8;
            let mut to = empty.clone();
            carry(&from, &mut to);
            assert!(look(&to).is_some());
        }
    }
}
