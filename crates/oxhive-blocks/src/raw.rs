// Own
//! A disk whose bytes are those of its file.

use crate::Result;
use crate::bytes::Bytes;
use crate::node::{Node, Preallocation, Status};
use std::sync::Arc;

pub struct Raw {
    file: Arc<dyn Bytes>,
    writable: bool,
}

impl Raw {
    pub fn new(file: Arc<dyn Bytes>, writable: bool) -> Result<Self> {
        Ok(Self { file, writable })
    }
}

impl Node for Raw {
    fn format(&self) -> &'static str {
        "raw"
    }
    fn len(&self) -> u64 {
        todo!()
    }
    fn writable(&self) -> bool {
        self.writable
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
    fn resize(&self, _len: u64, _preallocation: Preallocation) -> Result<()> {
        todo!()
    }
    fn status(&self, _at: u64, _len: u64) -> Result<Status> {
        todo!()
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }
}
