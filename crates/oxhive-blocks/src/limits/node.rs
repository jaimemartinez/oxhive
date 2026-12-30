// Own
//! A disk with limits above another: `driver=throttle`. It adds nothing but the waiting.

use super::Disk;
use crate::bytes::Bytes;
use crate::door::{Door, Leave};
use crate::error::code::ENOTSUP;
use crate::file::Access;
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::{Error, Result};
use std::sync::Arc;

pub struct Limited {
    below: Arc<dyn Node>,
    disk: Disk,
    door: Door,
}

impl Limited {
    /// `disk` says in which group.
    pub fn new(below: Arc<dyn Node>, disk: Disk) -> Self {
        Self { below, disk, door: Door::default() }
    }

    /// To change its group, or to drain it.
    pub fn disk(&self) -> &Disk {
        &self.disk
    }

    pub fn below(&self) -> &Arc<dyn Node> {
        &self.below
    }
}

impl Node for Limited {
    fn format(&self) -> &'static str {
        "throttle"
    }
    fn len(&self) -> u64 {
        self.below.len()
    }
    fn writable(&self) -> bool {
        self.below.writable()
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.read(into.len() as u64);
        self.below.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.write(from.len() as u64);
        self.below.write(at, from)
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.write(from.len() as u64);
        self.below.write_compressed(at, from)
    }
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.write(from.len() as u64);
        self.below.write_through(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.clear();
        match self.below.zero(at, len, Zeros { fast: true, ..how }) {
            // They have to be written, so they cost what any other bytes do.
            Err(e) if e.code == ENOTSUP && !how.fast => {
                self.disk.rest(len);
                self.below.zero(at, len, how)
            }
            done => done,
        }
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.clear();
        self.below.discard(at, len)
    }
    fn flush(&self) -> Result<()> {
        self.below.flush()
    }
    fn close(&self) -> Result<()> {
        let _free = self.disk.drain();
        self.below.close()
    }
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.below.resize(len, preallocation)
    }
    fn reopen(&self, how: Access) -> Result<()> {
        self.below.reopen(how)
    }
    fn let_go(&self, how: Leave) -> Result<()> {
        // Those that wait for their turn go at once.
        let _free = matches!(how, Leave::Shut(_) | Leave::Wait(_)).then(|| self.disk.drain());
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        self.below.let_go(how)
    }
    fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.read(into.len() as u64);
        self.below.read_state(at, into)
    }
    fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.disk.write(from.len() as u64);
        self.below.write_state(at, from)
    }
    fn state_at(&self) -> Option<u64> {
        self.below.state_at()
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        // Not where it is in the file: who read it there would go round the limits.
        self.below.status(at, len).map(|s| Status { at: None, ..s })
    }
    fn backing(&self) -> Option<Arc<dyn Node>> {
        self.below.backing()
    }
    fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
        self.below.set_behind(backing)
    }
    fn set_backing(&self, name: Option<&str>, format: Option<&str>) -> Result<()> {
        self.below.set_backing(name, format)
    }
    fn empty(&self) -> Result<()> {
        self.below.empty()
    }
    fn again(&self) -> crate::again::Again {
        let mut own = crate::options::Object::new();
        if let Some(group) = self.disk.group() {
            own = own.with("throttle-group", group.name());
        }
        crate::again::Again::of_filter("throttle", own, &self.below.again())
    }
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        self.below.below()
    }
    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.below.debug()
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        self.below.file()
    }
    fn cluster_size(&self) -> Option<u64> {
        self.below.cluster_size()
    }
}

/// `throttle-group=NAME`, of the options of one of these. `free`: they came as text (`-drive`, `--image-opts`), where the words are others.
pub fn group_of(options: &mut crate::options::Flat, free: bool) -> Result<String> {
    options.text("throttle-group")?.ok_or_else(|| {
        Error::invalid(if free { "Please specify a throttle group" } else { "Parameter 'throttle-group' is missing" })
    })
}
