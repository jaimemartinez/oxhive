// Own
//! What goes above a disk and changes how it is written: zeros that are looked for, and clusters that are compressed.

use crate::bytes::{Bytes, Zeros};
use crate::file::Access;
use crate::node::{Node, Preallocation, Status};
use crate::options::Flat;
use crate::{Error, Result};
use std::sync::{Arc, RwLock};

/// The methods of a [`Node`] that only ask the disk below, which is in the field `node`.
macro_rules! ask_below {
    () => {
        fn len(&self) -> u64 {
            self.node.len()
        }
        fn writable(&self) -> bool {
            self.node.writable()
        }
        fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
            self.node.resize(len, preallocation)
        }
        fn reopen(&self, how: Access) -> Result<()> {
            self.node.reopen(how)
        }
        fn let_go(&self, how: crate::door::Leave) -> Result<()> {
            self.node.let_go(how)
        }
        fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
            self.node.read_state(at, into)
        }
        fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
            self.node.write_state(at, from)
        }
        fn state_at(&self) -> Option<u64> {
            self.node.state_at()
        }
        fn backing(&self) -> Option<Arc<dyn Node>> {
            self.node.backing()
        }
        fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
            self.node.set_behind(backing)
        }
        fn set_backing(&self, name: Option<&str>, format: Option<&str>) -> Result<()> {
            self.node.set_backing(name, format)
        }
        fn empty(&self) -> Result<()> {
            self.node.empty()
        }
        fn change(&self, o: &mut Flat) -> Result<()> {
            self.node.change(o)
        }
        fn file(&self) -> &Arc<dyn Bytes> {
            self.node.file()
        }
        fn other_file(&self) -> Option<&Arc<dyn Bytes>> {
            self.node.other_file()
        }
        fn cluster_size(&self) -> Option<u64> {
            self.node.cluster_size()
        }
        fn qcow2(&self) -> Option<&crate::qcow2::Image> {
            self.node.qcow2()
        }
        fn luks(&self) -> Option<&crate::crypto::Luks> {
            self.node.luks()
        }
    };
}
pub(crate) use ask_below;

/// A write that has only zeros says so, and does not write them.
pub struct Detect {
    node: Arc<dyn Node>,
    /// Their room may be given back too.
    unmap: bool,
}

impl Detect {
    pub fn new(node: Arc<dyn Node>, unmap: bool) -> Self {
        Self { node, unmap }
    }
}

impl Node for Detect {
    ask_below!();

    fn format(&self) -> &'static str {
        self.node.format()
    }
    fn again(&self) -> crate::again::Again {
        self.node.again()
    }
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        self.node.below()
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.node.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        // The first bytes say no most of the times.
        if !from.is_empty() && from[0] == 0 && from.chunks(4096).all(|c| c.iter().fold(0, |a, b| a | b) == 0) {
            return self.node.zero(at, from.len() as u64, Zeros { unmap: self.unmap, fast: false });
        }
        self.node.write(at, from)
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.node.write_compressed(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.node.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.node.discard(at, len)
    }
    fn flush(&self) -> Result<()> {
        self.node.flush()
    }
    fn close(&self) -> Result<()> {
        self.node.close()
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.node.status(at, len)
    }
    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.node.debug()
    }
}

/// All that is written goes compressed, in whole clusters.
pub struct Compress {
    node: Arc<dyn Node>,
    cluster: u64,
    /// Who writes a part of a cluster reads the rest of it, and nobody else writes meanwhile.
    whole: RwLock<()>,
}

impl Compress {
    pub fn new(node: Arc<dyn Node>) -> Result<Self> {
        let Some(cluster) = node.cluster_size().filter(|_| node.format() == "qcow2") else {
            return Err(Error::invalid("Compression is not supported for this format"));
        };
        Ok(Self { node, cluster, whole: RwLock::new(()) })
    }
}

impl Node for Compress {
    ask_below!();

    fn format(&self) -> &'static str {
        "compress"
    }
    fn again(&self) -> crate::again::Again {
        crate::again::Again::of_format("compress", crate::options::Object::new(), &self.node.again())
    }
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        Some(("file", &self.node))
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.node.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let (end, size) = (at + from.len() as u64, self.len());
        let whole = |a: u64, b: u64| a.is_multiple_of(self.cluster) && (b.is_multiple_of(self.cluster) || b == size);
        if whole(at, end) {
            let _others = self.whole.read().unwrap_or_else(|e| e.into_inner());
            return from.chunks(self.cluster as usize).zip((at..).step_by(self.cluster as usize)).try_for_each(|(b, at)| self.node.write_compressed(at, b));
        }
        let _alone = self.whole.write().unwrap_or_else(|e| e.into_inner());
        let mut a = at;
        let mut room = Vec::new();
        while a < end {
            let first = a - a % self.cluster;
            let last = (first + self.cluster).min(size);
            let b = last.min(end);
            let part = &from[(a - at) as usize..(b - at) as usize];
            if whole(a, b) {
                self.node.write_compressed(a, part)?;
            } else {
                room.resize((last - first) as usize, 0);
                self.node.read(first, &mut room)?;
                room[(a - first) as usize..(b - first) as usize].copy_from_slice(part);
                self.node.write_compressed(first, &room)?;
            }
            a = b;
        }
        Ok(())
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.write(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.node.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.node.discard(at, len)
    }
    fn flush(&self) -> Result<()> {
        self.node.flush()
    }
    fn close(&self) -> Result<()> {
        self.node.close()
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.node.status(at, len)
    }
    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.node.debug()
    }
}
