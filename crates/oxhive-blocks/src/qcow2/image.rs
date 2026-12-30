// Own
//! An image of qcow2 as a disk.

use super::format::Header;
use super::tables::Tables;
use crate::Result;
use crate::bytes::Bytes;
use crate::node::{Node, Preallocation, Status};
use std::sync::{Arc, Mutex, RwLock, RwLockWriteGuard};

#[derive(Clone, Copy, Debug)]
pub struct Open {
    pub write: bool,
    pub check: bool,
    /// Bytes of tables in memory.
    pub cache: usize,
    pub unmap: bool,
}

#[derive(Default)]
pub struct Parts {
    pub backing: Option<Arc<dyn Node>>,
    pub data: Option<Arc<dyn Bytes>>,
}

pub struct Image {
    pub(crate) file: Arc<dyn Bytes>,
    pub(crate) data: Option<Arc<dyn Bytes>>,
    pub(crate) backing: Option<Arc<dyn Node>>,
    pub(crate) tables: Mutex<Tables>,
    pub(crate) guard: RwLock<()>,
}

/// Nothing reads or writes the image while it lives.
pub struct Quiet<'a>(#[allow(dead_code)] RwLockWriteGuard<'a, ()>);

impl Image {
    pub fn open(_file: Arc<dyn Bytes>, _how: Open, _parts: &dyn Fn(&Header) -> Result<Parts>) -> Result<Self> {
        todo!()
    }
    pub(crate) fn quiet(&self) -> Quiet<'_> {
        Quiet(self.guard.write().unwrap_or_else(|e| e.into_inner()))
    }
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn header(&self) -> Header {
        self.lock().header.clone()
    }
    pub fn close(&self) -> Result<()> {
        todo!()
    }
}

impl Node for Image {
    fn format(&self) -> &'static str {
        "qcow2"
    }
    fn len(&self) -> u64 {
        self.lock().header.size
    }
    fn writable(&self) -> bool {
        todo!()
    }
    fn read(&self, _at: u64, _into: &mut [u8]) -> Result<()> {
        todo!()
    }
    fn write(&self, _at: u64, _from: &[u8]) -> Result<()> {
        todo!()
    }
    fn zero(&self, _at: u64, _len: u64, _unmap: bool) -> Result<()> {
        todo!()
    }
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        todo!()
    }
    fn flush(&self) -> Result<()> {
        todo!()
    }
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.resize_to(len, preallocation)
    }
    fn status(&self, _at: u64, _len: u64) -> Result<Status> {
        todo!()
    }
    fn backing(&self) -> Option<&Arc<dyn Node>> {
        self.backing.as_ref()
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        self.data.as_ref().unwrap_or(&self.file)
    }
    fn qcow2(&self) -> Option<&Image> {
        Some(self)
    }
}
