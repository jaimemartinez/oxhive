// Own
//! The bitmaps that an image keeps.

use super::Image;
use super::format::Header;
use crate::Result;
use crate::bytes::Bytes;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitmapInfo {
    pub name: String,
    pub granularity: u64,
    pub in_use: bool,
    pub auto: bool,
}

impl Image {
    pub fn bitmaps(&self) -> Result<Vec<BitmapInfo>> {
        todo!()
    }
}

/// What they take in the file: (offset, length).
pub(crate) fn places(_header: &Header, _file: &dyn Bytes) -> Result<Vec<(u64, u64)>> {
    todo!()
}
