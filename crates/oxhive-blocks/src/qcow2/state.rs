// Own
//! The state of a machine, which is kept in the image after the end of its disk, where no guest can come.

use super::Image;
use super::format::*;
use super::snapshot::switch;
use crate::error::code::*;
use crate::{Error, Result};

impl Image {
    /// Where it begins: the first cluster of the first table after those of the disk.
    pub(super) fn state_begins(&self) -> u64 {
        let t = self.lock();
        t.header.l1_needed(t.header.size) * t.header.l2_entries() * t.header.cluster()
    }

    pub(super) fn state_place(&self, at: u64, len: u64) -> Result<u64> {
        let place = self.state_begins().checked_add(at).ok_or(Error::code(EFBIG))?;
        place.checked_add(len).filter(|&e| e <= i64::MAX as u64).ok_or(Error::code(EFBIG))?;
        Ok(place)
    }

    /// Makes L1 long enough.
    pub(super) fn state_room(&self, end: u64) -> Result<()> {
        let short = {
            let t = self.lock();
            t.header.l1_needed(end) > t.l1.len() as u64
        };
        if !short {
            return Ok(());
        }
        self.alone(|t, file| {
            let needed = t.header.l1_needed(end);
            // Room for more, that it is not moved for each piece.
            let n = needed.next_multiple_of(t.header.cluster() / 8).min(MAX_L1_BYTES / 8).max(needed);
            if n > MAX_L1_BYTES / 8 {
                return Err(Error::code(EFBIG));
            }
            t.commit(file)?;
            let mut l1 = t.l1.clone();
            l1.resize(n as usize, 0);
            let size = t.header.size;
            let (old, at) = switch(t, file, &l1, size).map_err(|(_, e)| e)?;
            t.release(at, old.len() as u64 * 8);
            t.commit(file)
        })
    }
}
