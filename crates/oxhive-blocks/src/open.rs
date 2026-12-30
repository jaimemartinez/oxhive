// Own
//! Puts a disk together from its name: the file, its format and what is behind it.

use crate::Result;
use crate::file::Access;
use crate::node::Node;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Want {
    pub format: Option<String>,
    pub access: Access,
    /// Also what is behind it.
    pub backing: bool,
    /// To check it: what a check can repair does not stop it.
    pub check: bool,
    /// No: only the tables will be looked at.
    pub data: bool,
}

pub fn open(_name: &str, _want: &Want) -> Result<Arc<dyn Node>> {
    todo!()
}

/// The format of an image from its first bytes: `raw` if no other is known in them.
pub fn probe(_first: &[u8], _name: &str) -> &'static str {
    todo!()
}

pub fn full_backing_name(_of: &str, _backing: &str) -> Result<String> {
    todo!()
}
