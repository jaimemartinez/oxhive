// Own
//! An open disk as the exerciser uses it: what is asked is checked before it reaches the disk, and what the way of opening it promises is kept.

use super::command::Opening;
use super::memory::Buffer;
use crate::error::code::{EINVAL, EIO, ENOTSUP, EPERM};
use crate::file::{Access, Cache};
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::{Error, Result};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// The largest piece that is copied at once from what is behind.
const PIECE: u64 = 1 << 20;
/// The largest disk: 2^63 less 2^30.
pub const LARGEST: u64 = (1 << 63) - (1 << 30);

/// What the way of opening it asks for, above what the files do.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keep {
    /// Each write is on the drive before it is answered.
    pub at_once: bool,
    /// Nothing has to be on the drive ever.
    pub never: bool,
    /// What is given back reaches the file.
    pub unmap: bool,
    /// What is read from behind stays in this layer.
    pub copy_on_read: bool,
}

impl Keep {
    pub fn of(how: &Opening) -> Self {
        Self { at_once: how.cache.through(), never: how.cache == Cache::Unsafe, unmap: how.unmap, copy_on_read: how.copy_on_read }
    }
}

/// What is asked of the files. That each write waits for the drive is seen to here, and not by them.
pub fn access(how: &Opening) -> Access {
    Access { write: !how.read_only, resize: !how.read_only, share: how.share, still: false, cache: how.cache, unmap: how.unmap, ..Access::default() }
}

pub struct Disk {
    node: Arc<dyn Node>,
    keep: Keep,
    /// Copying what is behind must not put it over something that is being written: who copies has it alone.
    copying: RwLock<()>,
}

impl Disk {
    pub fn new(node: Arc<dyn Node>, keep: Keep) -> Self {
        Self { node, keep, copying: RwLock::new(()) }
    }

    pub fn node(&self) -> &Arc<dyn Node> {
        &self.node
    }

    pub fn may_write(&self) -> Result<()> {
        if self.node.writable() { Ok(()) } else { Err(Error::new(EPERM, "Block node is read-only")) }
    }

    /// All of it is inside of the disk, or nothing is done.
    pub fn inside(&self, at: u64, len: u64) -> Result<()> {
        match at.checked_add(len) {
            Some(end) if end <= self.node.len() => Ok(()),
            _ => Err(Error::code(EIO)),
        }
    }

    fn shared(&self) -> RwLockReadGuard<'_, ()> {
        self.copying.read().unwrap_or_else(|e| e.into_inner())
    }

    fn alone(&self) -> RwLockWriteGuard<'_, ()> {
        self.copying.write().unwrap_or_else(|e| e.into_inner())
    }

    fn written(&self, kept: bool) -> Result<()> {
        if (kept || self.keep.at_once) && !self.keep.never { self.node.flush() } else { Ok(()) }
    }

    pub fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let len = into.len() as u64;
        self.inside(at, len)?;
        if self.keep.copy_on_read && self.node.writable() {
            let _alone = self.alone();
            self.bring(at, len)?;
            return self.node.read(at, into);
        }
        self.node.read(at, into)
    }

    /// Copies to this layer whatever of that is only behind it, in whole clusters.
    fn bring(&self, at: u64, len: u64) -> Result<()> {
        // Also what is not anywhere stays as zeros, if the format can say it.
        if self.node.cluster_size().is_none() || len == 0 {
            return Ok(());
        }
        let cluster = self.node.cluster_size().unwrap_or(4096).max(1);
        let end = (at + len).next_multiple_of(cluster).min(self.node.len());
        let mut at = at - at % cluster;
        while at < end {
            let status = self.node.status(at, end - at)?;
            let len = status.len.clamp(1, end - at);
            if !status.allocated {
                self.copy(at, len)?;
            }
            at += len;
        }
        Ok(())
    }

    fn copy(&self, mut at: u64, len: u64) -> Result<()> {
        let end = at + len;
        let mut buffer = Buffer::new(PIECE.min(len) as usize, false);
        while at < end {
            let piece = &mut buffer.bytes()[..PIECE.min(end - at) as usize];
            self.node.read(at, piece)?;
            if piece.iter().all(|&b| b == 0) { self.node.zero(at, piece.len() as u64, Zeros::default())? } else { self.node.write(at, piece)? }
            at += piece.len() as u64;
        }
        Ok(())
    }

    /// `kept`: it is on the drive when it is answered.
    pub fn write(&self, at: u64, from: &[u8], kept: bool) -> Result<()> {
        self.inside(at, from.len() as u64)?;
        let _shared = self.shared();
        if (kept || self.keep.at_once) && !self.keep.never { self.node.write_through(at, from) } else { self.node.write(at, from) }
    }

    pub fn write_compressed(&self, mut at: u64, from: &[u8]) -> Result<()> {
        self.inside(at, from.len() as u64)?;
        let _shared = self.shared();
        if from.is_empty() && self.node.cluster_size().is_none() {
            return self.node.write_compressed(at, from);
        }
        // A cluster in each call, as the disks want it.
        let cluster = self.node.cluster_size().and_then(|c| usize::try_from(c).ok()).filter(|&c| c > 0).unwrap_or(from.len().max(1));
        let (whole, end) = (cluster as u64, at + from.len() as u64);
        if self.node.cluster_size().is_some() && (!at.is_multiple_of(whole) || (!end.is_multiple_of(whole) && end != self.node.len())) {
            // Known before the first one is written.
            return Err(Error::code(EINVAL));
        }
        for piece in from.chunks(cluster) {
            self.node.write_compressed(at, piece)?;
            at += piece.len() as u64;
        }
        self.written(false)
    }

    pub fn zero(&self, at: u64, len: u64, how: Zeros, kept: bool) -> Result<()> {
        self.inside(at, len)?;
        let _shared = self.shared();
        self.node.zero(at, len, Zeros { unmap: how.unmap && self.keep.unmap, ..how })?;
        self.written(kept)
    }

    /// Nothing is beyond this, not even of the state.
    fn state_inside(at: u64, len: usize) -> Result<()> {
        if at.checked_add(len as u64).is_some_and(|end| end <= LARGEST) { Ok(()) } else { Err(Error::code(EIO)) }
    }

    pub fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
        Self::state_inside(at, into.len())?;
        self.node.read_state(at, into)
    }

    pub fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
        Self::state_inside(at, from.len())?;
        self.node.write_state(at, from)?;
        self.written(false)
    }

    pub fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.inside(at, len)?;
        let _shared = self.shared();
        if self.keep.unmap { self.node.discard(at, len) } else { Ok(()) }
    }

    pub fn flush(&self) -> Result<()> {
        if self.keep.never { Ok(()) } else { self.node.flush() }
    }

    pub fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        let _alone = self.alone();
        self.node.resize(len, preallocation)?;
        self.written(false)
    }

    /// Stretches of the same kind together, from `at` until `end`: how long, and whether this layer has it.
    pub fn stretch(&self, at: u64, end: u64) -> Result<(u64, bool)> {
        let mut upto = at;
        let mut kind = None;
        while upto < end {
            let Status { len, allocated, .. } = self.node.status(upto, end - upto)?;
            if len == 0 || kind.is_some_and(|k| k != allocated) {
                break;
            }
            kind = Some(allocated);
            upto += len.min(end - upto);
        }
        Ok((upto - at, kind.unwrap_or(false)))
    }

    /// The last of it: what was written is on the drive, and the image says that it was closed well.
    pub fn close(&self) -> Result<()> {
        if !self.node.writable() {
            return Ok(());
        }
        self.node.close()
    }

    /// LATER(zones): there is no `Node::zones` yet, so no disk has them.
    pub fn zones(&self, at: u64, len: u64) -> Result<()> {
        self.inside(at, len)?;
        Err(Error::code(ENOTSUP))
    }
}
