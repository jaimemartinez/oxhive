// Own
//! A disk as whoever uses it sees it.

use crate::Result;
use crate::bytes::Bytes;
use std::sync::Arc;

/// What is known of a stretch of a disk, without reading it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// How long, from where it was asked: never 0.
    pub len: u64,
    /// This layer decides what is read there. If not, whatever is behind does, or zeros if there is nothing.
    pub allocated: bool,
    /// Something is stored there.
    pub data: bool,
    /// It reads as zeros.
    pub zero: bool,
    pub compressed: bool,
    /// Where it is in the file, when it can be read there as it is.
    pub at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preallocation {
    #[default]
    Off,
    Metadata,
    Falloc,
    Full,
}

impl Preallocation {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "off" => Self::Off,
            "metadata" => Self::Metadata,
            "falloc" => Self::Falloc,
            "full" => Self::Full,
            _ => return None,
        })
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Metadata => "metadata",
            Self::Falloc => "falloc",
            Self::Full => "full",
        }
    }
}

/// Offsets and lengths are in bytes, of any alignment, and inside of the disk: who calls has checked it. Many threads may call at once.
/// Of two writes under way on the same place, any order may win, and each stretch of 512 bytes is of one of them.
pub trait Node: Send + Sync {
    /// `raw`, `qcow2`...
    fn format(&self) -> &'static str;
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn writable(&self) -> bool;
    /// What a guest reads: also what is behind, where this layer has nothing.
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()>;
    fn write(&self, at: u64, from: &[u8]) -> Result<()>;
    /// One whole cluster, or the end of the disk. ENOTSUP if the format has no compression. EINVAL if something is already written there.
    fn write_compressed(&self, _at: u64, _from: &[u8]) -> Result<()> {
        Err(crate::Error::code(crate::error::code::ENOTSUP))
    }
    fn zero(&self, at: u64, len: u64, unmap: bool) -> Result<()>;
    fn discard(&self, at: u64, len: u64) -> Result<()>;
    /// Everything that was answered before it was called survives a power cut.
    fn flush(&self) -> Result<()>;
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()>;
    /// Of this layer alone.
    fn status(&self, at: u64, len: u64) -> Result<Status>;
    /// The one that is read where this one has nothing.
    fn backing(&self) -> Option<&Arc<dyn Node>> {
        None
    }
    /// The file that `Status::at` speaks of.
    fn file(&self) -> &Arc<dyn Bytes>;
    fn cluster_size(&self) -> Option<u64> {
        None
    }
    /// For the tools, when it is of that format.
    fn qcow2(&self) -> Option<&crate::qcow2::Image> {
        None
    }
}

/// The status over the whole chain down to `base`, which is not counted: the depth of who decides, and what it says. Where nobody has anything, `allocated` is no.
/// A layer that is shorter than the one above reads as zeros beyond its end.
pub fn status_above(top: &Arc<dyn Node>, base: Option<&Arc<dyn Node>>, at: u64, len: u64) -> Result<(usize, Status, Arc<dyn Node>)> {
    let mut len = len;
    let (mut node, mut depth) = (top, 0);
    loop {
        let size = node.len();
        if at >= size {
            // Only below the first one: who asks does not go beyond the end of that.
            let zeros = Status { len, allocated: true, zero: true, ..Status::default() };
            return Ok((depth, zeros, node.clone()));
        }
        let s = node.status(at, len.min(size - at))?;
        let next = node.backing().filter(|b| base.is_none_or(|base| !Arc::ptr_eq(b, base)));
        match next {
            Some(b) if !s.allocated => {
                len = s.len;
                node = b;
                depth += 1;
            }
            _ => return Ok((depth, s, node.clone())),
        }
    }
}
