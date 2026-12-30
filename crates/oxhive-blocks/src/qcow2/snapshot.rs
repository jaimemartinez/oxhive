// Own
//! Snapshots inside of the image.

use super::Image;
use super::format::Header;
use crate::Result;
use crate::bytes::Bytes;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub l1_at: u64,
    pub l1_size: u32,
    pub seconds: u32,
    pub nanoseconds: u32,
    pub clock: u64,
    pub state_size: u64,
    pub disk_size: u64,
    pub icount: Option<u64>,
    /// What comes in its extra data after the fields above. It is kept as it is.
    pub extra: Vec<u8>,
}

pub(crate) fn read(_header: &Header, _file: &dyn Bytes) -> Result<Vec<Snapshot>> {
    todo!()
}

impl Image {
    pub fn snapshots(&self) -> Vec<Snapshot> {
        self.lock().snapshots.clone()
    }
    pub fn snapshot_create(&self, _name: &str, _seconds: u32, _nanoseconds: u32) -> Result<()> {
        todo!()
    }
    pub fn snapshot_apply(&self, _id_or_name: &str) -> Result<()> {
        todo!()
    }
    pub fn snapshot_delete(&self, _id: &str, _name: &str) -> Result<()> {
        todo!()
    }
    pub fn snapshot_open(&self, _id_or_name: &str) -> Result<()> {
        todo!()
    }
}
