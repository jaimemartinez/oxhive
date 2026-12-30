// Own
//! A file or a drive of the system.

use crate::Result;
use crate::bytes::{Bytes, Stretch};
use crate::node::Preallocation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cache {
    #[default]
    Writeback,
    None,
    Writethrough,
    Directsync,
    Unsafe,
}

impl Cache {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "writeback" => Self::Writeback,
            "none" | "off" => Self::None,
            "writethrough" => Self::Writethrough,
            "directsync" => Self::Directsync,
            "unsafe" => Self::Unsafe,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Access {
    pub write: bool,
    pub resize: bool,
    /// Others may be writing in it.
    pub share: bool,
    pub cache: Cache,
    pub unmap: bool,
}

pub struct FileBytes {}

impl FileBytes {
    pub fn open(_name: &str, _how: Access) -> Result<Self> {
        todo!()
    }
    pub fn create(_name: &str, _len: u64, _preallocation: Preallocation) -> Result<()> {
        todo!()
    }
}

impl Bytes for FileBytes {
    fn len(&self) -> Result<u64> {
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
    fn set_len(&self, _len: u64) -> Result<()> {
        todo!()
    }
    fn reserve(&self, _from: u64, _len: u64, _written: bool) -> Result<()> {
        todo!()
    }
    fn sync(&self) -> Result<()> {
        todo!()
    }
    fn stretch(&self, _at: u64, _len: u64) -> Result<(Stretch, u64)> {
        todo!()
    }
    fn stored(&self) -> Option<u64> {
        todo!()
    }
    fn name(&self) -> &str {
        todo!()
    }
}
