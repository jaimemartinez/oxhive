// Own
//! A longer or a shorter disk.

use super::Image;
use crate::Result;
use crate::node::Preallocation;

impl Image {
    pub(crate) fn resize_to(&self, _len: u64, _preallocation: Preallocation) -> Result<()> {
        todo!()
    }
}
