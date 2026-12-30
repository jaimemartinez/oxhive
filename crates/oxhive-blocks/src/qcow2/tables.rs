// Own
//! The tables of an image in memory, and the order in which they reach the drive.

use super::format::Header;
use super::refs::Refs;
use super::snapshot::Snapshot;
use crate::Result;
use crate::bytes::Bytes;

pub struct Tables {
    pub header: Header,
    pub l1: Vec<u64>,
    pub snapshots: Vec<Snapshot>,
    pub refs: Refs,
}

impl Tables {
    pub fn entry(&mut self, _file: &dyn Bytes, _cluster: u64) -> Result<(u64, u64)> {
        todo!()
    }
    pub fn set_entry(&mut self, _file: &dyn Bytes, _cluster: u64, _entry: u64, _bitmap: u64) -> Result<()> {
        todo!()
    }
    pub fn allocate(&mut self, _file: &dyn Bytes, _count: u64) -> Result<u64> {
        todo!()
    }
    pub fn release(&mut self, _at: u64, _len: u64) {
        todo!()
    }
    pub fn commit(&mut self, _file: &dyn Bytes) -> Result<()> {
        todo!()
    }
    pub fn write_header(&mut self, _file: &dyn Bytes) -> Result<()> {
        todo!()
    }
    pub fn dirty(&mut self, _file: &dyn Bytes) -> Result<()> {
        todo!()
    }
    pub fn clean(&mut self, _file: &dyn Bytes) -> Result<()> {
        todo!()
    }
    pub fn forget(&mut self) {
        todo!()
    }
}
