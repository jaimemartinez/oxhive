// Own
//! How many use each cluster of the file.

use crate::Result;
use crate::bytes::Bytes;

pub struct Refs {
    pub(crate) table: Vec<u64>,
}

impl Refs {
    pub fn get(&mut self, _file: &dyn Bytes, _cluster: u64) -> Result<u64> {
        todo!()
    }
    pub fn change(&mut self, _file: &dyn Bytes, _cluster: u64, _by: i64) -> Result<()> {
        todo!()
    }
    pub fn table(&self) -> &[u64] {
        &self.table
    }
}
