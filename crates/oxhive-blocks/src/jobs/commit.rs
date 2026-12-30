// Spec: docs/engine-specs/JOBS.md, sections 3 and 4
//! Takes down to an image what those above it have. Nobody writes in any of them meanwhile: it is the one of the tool, and that of images in the
//! middle of a chain, where the guest writes further up.
//!
//! What is read from the top is the same at every moment, also after a power cut: the base changes only where something above hides it, and what is above
//! is emptied only once the base is safe. **The images in between are no longer good by themselves from the first write on**, however it ends.

use super::copy::{DATA, Pass, Piece, What};
use super::{Control, End, Side, alone};
use crate::error::code::EACCES;
use crate::node::{Node, Preallocation, Zeros, status_above};
use crate::{Error, Result};
use std::sync::Arc;

pub struct Commit<'a> {
    pub top: &'a Arc<dyn Node>,
    /// One of those behind `top`, open for writing.
    pub base: &'a Arc<dyn Node>,
    /// Pieces at once, each with its memory of 1 MiB, or of a cluster if that is more.
    pub workers: usize,
    /// Leaves `top`, that has to be open for writing, with nothing of its own. Only if `base` is the next one: what is in between would hide it.
    pub empty: bool,
}

pub fn commit(what: &Commit, control: &dyn Control) -> Result<End> {
    let &Commit { top, base, workers, empty } = what;
    if Arc::ptr_eq(top, base) {
        return Err(Error::invalid("cannot commit an image into itself"));
    }
    let next = top.backing();
    if empty && !next.as_ref().is_some_and(|b| Arc::ptr_eq(b, base)) {
        return Err(Error::invalid("Only an image right over the base can be emptied"));
    }
    let mut behind = next;
    while let Some(b) = behind.take_if(|b| !Arc::ptr_eq(b, base)) {
        behind = b.backing();
    }
    if behind.is_none() {
        return Err(Error::invalid("The base is not in the backing chain of the top"));
    }
    if !base.writable() || empty && !top.writable() {
        return Err(Error::new(EACCES, "An image that has to be changed is open for reading only"));
    }
    let len = top.len();
    if base.len() < len && alone(control, || base.resize(len, Preallocation::Off))? == End::Stopped {
        return Ok(End::Stopped);
    }
    let find = |at| {
        let (_, s, _) = status_above(top, Some(base), at, len - at)?;
        let what = match (s.allocated, s.zero) {
            (false, _) => What::Nothing,
            (true, true) => What::Zeros,
            (true, false) => What::Data,
        };
        Ok((s.len, what))
    };
    let carry = |p: Piece, room: &mut [u8]| {
        if p.what == What::Zeros {
            return base.zero(p.at, p.len, Zeros { unmap: true, fast: false }).map_err(|e| (Side::Write, e));
        }
        top.read(p.at, room).map_err(|e| (Side::Read, e))?;
        base.write(p.at, room).map_err(|e| (Side::Write, e))
    };
    let chunk = base.cluster_size().unwrap_or(1).max(DATA);
    if (Pass { len, chunk, workers, control, find: &find, carry: &carry }).run()? == End::Stopped {
        return Ok(End::Stopped);
    }
    alone(control, || {
        base.flush()?;
        if empty { top.empty() } else { Ok(()) }
    })
}
