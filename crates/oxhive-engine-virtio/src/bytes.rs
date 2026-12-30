// Own
//! Small things that are copied from and to the pieces of a buffer.
use crate::queue::Fault;
use oxhive_engine_base::Memory;

/// Takes the first bytes out of those pieces, as many as `out` has. False if there are not so many, and then the pieces are not to be used.
pub fn front(m: &Memory, pieces: &mut Vec<(u64, u32)>, mut out: &mut [u8]) -> Result<bool, Fault> {
    let mut whole = 0;
    for (at, len) in pieces.iter_mut() {
        let n = out.len().min(*len as usize);
        let (now, rest) = out.split_at_mut(n);
        m.read(*at, now).map_err(|_| Fault::Buffer)?;
        out = rest;
        if n < *len as usize {
            (*at, *len) = (*at + n as u64, *len - n as u32);
            break;
        }
        whole += 1;
    }
    pieces.drain(..whole);
    Ok(out.is_empty())
}

/// Leaves out the first bytes. False if there are not so many.
pub fn skip(pieces: &mut Vec<(u64, u32)>, mut len: u64) -> bool {
    let whole = pieces.iter().take_while(|p| len >= u64::from(p.1) && { len -= u64::from(p.1); true }).count();
    pieces.drain(..whole);
    if len == 0 {
        return true;
    }
    let Some((at, n)) = pieces.first_mut() else { return false };
    (*at, *n) = (*at + len, *n - len as u32);
    true
}

/// Takes the last byte out of those pieces, and says where it is.
pub fn last(pieces: &mut Vec<(u64, u32)>) -> Option<u64> {
    let (at, len) = pieces.last_mut()?;
    *len = len.checked_sub(1)?;
    let last = *at + u64::from(*len);
    if *len == 0 {
        pieces.pop();
    }
    Some(last)
}

/// Writes as many of `bytes` as there is room for, and says how many.
pub fn scatter(m: &Memory, pieces: &[(u64, u32)], mut bytes: &[u8]) -> Result<u32, Fault> {
    let mut done = 0;
    for (at, len) in pieces {
        let n = bytes.len().min(*len as usize);
        let (now, rest) = bytes.split_at(n);
        m.write(*at, now).map_err(|_| Fault::Buffer)?;
        bytes = rest;
        done += n as u32;
    }
    Ok(done)
}
