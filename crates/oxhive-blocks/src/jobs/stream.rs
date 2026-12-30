// Spec: docs/engine-specs/JOBS.md, section 2
//! Brings up to a disk what it reads from the images behind it, while the guest uses it.
//!
//! What the guest reads is the same at every moment. What is copied is what was already read there, and each piece is looked at again when no write of the
//! guest is in its place, so nothing that the guest wrote is ever written over.

use super::copy::{DATA, Pass, Piece, What};
use super::front::Front;
use super::{Control, End, Side, alone};
use crate::node::{Node, Zeros, status_above};
use crate::{Error, Result};
use std::sync::Arc;

pub struct Stream<'a> {
    /// The guest has to write through it from before this begins until after it ends.
    pub top: &'a Front,
    /// What stays behind. `None`: nothing.
    pub base: Option<&'a Arc<dyn Node>>,
    pub workers: usize,
}

/// After `Done` nothing between the two is needed, and that survives a power cut. What the image says is behind it is changed with [`relink`].
pub fn stream(what: &Stream, control: &dyn Control) -> Result<End> {
    let &Stream { top, base, workers } = what;
    let disk = &top.disk;
    let mut behind = disk.backing();
    while let Some(b) = behind.take_if(|b| base.is_some_and(|base| !Arc::ptr_eq(b, base))) {
        behind = b.backing();
    }
    if base.is_some() && behind.is_none() {
        return Err(Error::invalid("The base is not in the backing chain of the disk"));
    }
    let len = disk.len();
    let find = |at| {
        let (depth, s, _) = status_above(disk, base, at, len - at)?;
        let what = match (depth > 0 && s.allocated, s.zero) {
            (false, _) => What::Nothing,
            (true, true) => What::Zeros,
            (true, false) => What::Data,
        };
        Ok((s.len, what))
    };
    let carry = |p: Piece, room: &mut [u8]| {
        let _alone = top.alone(p.at, p.len);
        let mut done = 0;
        while done < p.len {
            let at = p.at + done;
            let s = disk.status(at, p.len - done).map_err(|e| (Side::Read, e))?;
            let n = s.len.clamp(1, p.len - done);
            if !s.allocated {
                if p.what == What::Zeros {
                    disk.zero(at, n, Zeros { unmap: true, fast: false }).map_err(|e| (Side::Read, e))?;
                } else {
                    let part = &mut room[done as usize..(done + n) as usize];
                    disk.read(at, part).map_err(|e| (Side::Read, e))?;
                    // Its errors have always been told as those of reading.
                    disk.write(at, part).map_err(|e| (Side::Read, e))?;
                }
            }
            done += n;
        }
        Ok(())
    };
    let chunk = disk.cluster_size().unwrap_or(1).max(DATA);
    if (Pass { len, chunk, workers, control, find: &find, carry: &carry }).run()? == End::Stopped {
        return Ok(End::Stopped);
    }
    alone(control, || disk.flush())
}

/// `node` is over `behind` from now on, instead of over something from which it reads the same. The file goes first: if it fails nothing has changed, and if
/// the power goes in the middle, what the file says is good either way.
pub fn relink(node: &dyn Node, behind: Option<Arc<dyn Node>>, name: Option<&str>, format: Option<&str>) -> Result<()> {
    // What the guest wrote over the old one, and has not been flushed, may be what hides the difference.
    node.flush()?;
    node.set_backing(name, format)?;
    node.set_behind(behind)
}
