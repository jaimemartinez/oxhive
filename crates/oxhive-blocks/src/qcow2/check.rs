// Own
//! Looks whether the tables of an image agree, and repairs them.

use super::{Image, Tables};
use crate::Result;
use crate::bytes::Bytes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    No,
    Leaks,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub check_errors: u64,
    pub corruptions: u64,
    pub leaks: u64,
    pub corruptions_fixed: u64,
    pub leaks_fixed: u64,
    pub end: u64,
    pub total: u64,
    pub allocated: u64,
    pub fragmented: u64,
    pub compressed: u64,
}

impl Image {
    pub fn check(&self, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report> {
        let _quiet = self.quiet();
        check_tables(&mut self.lock(), &*self.file, fix, say)
    }
}

pub(crate) fn check_tables(_tables: &mut Tables, _file: &dyn Bytes, _fix: Fix, _say: &mut dyn FnMut(&str)) -> Result<Report> {
    todo!()
}
