// Own
//! A new image.

use crate::Result;
use crate::bytes::Bytes;
use crate::node::Preallocation;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Options {
    pub size: u64,
    pub version: u32,
    pub cluster_size: u64,
    pub refcount_bits: u32,
    pub lazy_refcounts: bool,
    pub extended_l2: bool,
    pub compression: u8,
    pub preallocation: Preallocation,
    pub backing_file: Option<String>,
    pub backing_format: Option<String>,
    pub data_file: Option<String>,
    pub data_file_raw: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 0,
            version: 3,
            cluster_size: 65536,
            refcount_bits: 16,
            lazy_refcounts: false,
            extended_l2: false,
            compression: 0,
            preallocation: Preallocation::Off,
            backing_file: None,
            backing_format: None,
            data_file: None,
            data_file_raw: false,
        }
    }
}

pub fn create(_file: Arc<dyn Bytes>, _data: Option<Arc<dyn Bytes>>, _options: &Options) -> Result<()> {
    todo!()
}
