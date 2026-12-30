// Own
//! What the guest uses in place of its disk while something is copied into it: a write waits while its place is being filled.

use super::ranges::{Guard, Ranges};
use crate::bytes::Bytes;
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::Result;
use std::sync::Arc;

pub struct Front {
    pub(super) disk: Arc<dyn Node>,
    pub(super) ranges: Ranges,
    unit: u64,
}

impl Front {
    pub fn new(disk: Arc<dyn Node>) -> Arc<Self> {
        let unit = disk.cluster_size().unwrap_or(1).max(1);
        Arc::new(Self { disk, ranges: Ranges::default(), unit })
    }

    fn enter(&self, at: u64, len: u64) -> Guard<'_> {
        self.ranges.together(at, len, self.unit)
    }

    /// No write of the guest is there while the guard lives.
    pub(super) fn alone(&self, at: u64, len: u64) -> Guard<'_> {
        self.ranges.alone(at, len, self.unit)
    }

    #[cfg(test)]
    pub(super) fn would_wait(&self, at: u64, len: u64) -> bool {
        self.ranges.would_wait(at, len, self.unit)
    }
}

impl Node for Front {
    as_the_disk!();
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _here = self.enter(at, from.len() as u64);
        self.disk.write(at, from)
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        let _here = self.enter(at, from.len() as u64);
        self.disk.write_compressed(at, from)
    }
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        let _here = self.enter(at, from.len() as u64);
        self.disk.write_through(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        let _here = self.enter(at, len);
        self.disk.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        let _here = self.enter(at, len);
        self.disk.discard(at, len)
    }
}
