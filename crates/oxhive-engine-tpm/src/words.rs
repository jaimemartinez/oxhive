// Public: TCG Trusted Platform Module Library, part 1 (Architecture) and part 2 (Structures), family 2.0
//! What an order and an answer say of themselves in their first ten bytes: a mark, the length of all of it, and which order it is or how it ended.
use oxhive_engine_base::Secret;

pub const HEADER: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Version {
    /// 1.2
    Old,
    /// 2.0
    Two,
}

/// How long it says that it is, if so much of it has come that it is known.
pub fn length(bytes: &[u8]) -> Option<u32> {
    let four = bytes.get(2..6)?;
    Some(u32::from_be_bytes(four.try_into().ok()?))
}

/// The whole order that begins there. `None` if it is less than a header or goes out of what there is.
pub fn order(bytes: &[u8]) -> Option<Secret> {
    let len = usize::try_from(length(bytes)?).ok()?;
    if len < HEADER {
        return None;
    }
    bytes.get(..len).map(Secret::of)
}

/// The answer that says that it failed (TPM_FAIL, with the mark of the answers of 1.2, that those of 2.0 take too).
pub const FAILED: [u8; HEADER] = [0, 0xc4, 0, 0, 0, 10, 0, 0, 0, 9];

/// What the guest is given. An answer that does not say its own length, or that does not fit, is one that failed.
pub fn answer(bytes: Option<&[u8]>, room: usize) -> &[u8] {
    let good = |b: &&[u8]| b.len() >= HEADER && b.len() <= room && length(b).is_some_and(|l| usize::try_from(l) == Ok(b.len()));
    bytes.filter(good).unwrap_or(&FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(len: u32, bytes: usize) -> Vec<u8> {
        let mut all = vec![0x80, 1];
        all.extend(len.to_be_bytes());
        all.resize(bytes, 7);
        all
    }

    /// Rules 7, 8 and 12.
    #[test]
    fn every_length() {
        for room in [HEADER, 11, 100] {
            for len in [0, 1, 9, 10, 11, room as u32 - 1, room as u32, room as u32 + 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
                let fits = len as usize >= HEADER && len as usize <= room;
                assert_eq!(order(&of(len, room)).map(|o| o.len()), fits.then_some(len as usize), "{len} in {room}");
                let given = of(len, room);
                assert_eq!(answer(Some(&given), room) == given, len as usize == room, "{len} in {room}");
            }
        }
        for n in 0..HEADER {
            assert!(order(&of(10, 10)[..n]).is_none());
            assert_eq!(answer(Some(&of(n as u32, 10)[..n]), 100), FAILED);
        }
        assert_eq!(answer(Some(&of(101, 101)), 100), FAILED);
        assert_eq!(answer(None, 100), FAILED);
    }
}
