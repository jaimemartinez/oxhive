// From: block/io.c, block.c
// Copyright (c) 2003 Fabrice Bellard
//! What a stretch of a disk is, with all that is behind it.

use crate::bytes::Bytes;
use crate::error::code::EIO;
use crate::file::has_protocol;
use crate::node::{Node, Status};
use crate::open::full_backing_name_in;
use crate::{Error, Result};
use std::sync::Arc;

/// Of one layer, which reads as zeros where it has nothing and there is nothing behind either. Only if it can have something behind: the others say
/// that they have nothing at a place when another server said so, as with `x-dirty-bitmap`. The second: it goes up to the end of the layer.
pub fn layer(node: &Arc<dyn Node>, at: u64, len: u64) -> Result<(Status, bool)> {
    let size = node.len();
    let len = len.min(size.saturating_sub(at));
    let mut s = node.status(at, len)?;
    if s.len == 0 {
        return Err(Error::code(EIO));
    }
    s.len = s.len.min(len);
    if s.data || s.zero {
        s.allocated = true;
    } else if node.qcow2().is_some() && node.backing().is_none_or(|b| at >= b.len()) {
        s.zero = true;
    }
    Ok((s, at + s.len == size))
}

/// Of the chain down to `base`, which is not counted. The second: it goes up to the end of the disk.
pub fn above(top: &Arc<dyn Node>, base: Option<&Arc<dyn Node>>, at: u64, len: u64) -> Result<(Status, bool)> {
    let (mut s, ends) = layer(top, at, len)?;
    let end = if ends { at + s.len } else { u64::MAX };
    let mut next = top.backing();
    while !s.allocated {
        let Some(node) = next.filter(|n| base.is_none_or(|b| !Arc::ptr_eq(b, n))) else { break };
        if at >= node.len() {
            // It is this layer, by being short, who decides that they are zeros.
            s = Status { len: s.len, allocated: true, zero: true, ..Status::default() };
            break;
        }
        s = layer(&node, at, s.len)?.0;
        next = node.backing();
    }
    Ok((s, at + s.len == end))
}

/// Of the file that has the image, not of another one with its data.
pub fn file_of(node: &dyn Node) -> &dyn Bytes {
    node.qcow2().map_or_else(|| &**node.file(), |q| &*q.file)
}

/// The one of those behind `top` that `name` speaks of, seen from the image that says it is behind.
pub fn find_behind(top: &Arc<dyn Node>, name: &str) -> Option<Arc<dyn Node>> {
    let mut node = top.clone();
    loop {
        let next = node.backing()?;
        let own = file_of(&*node);
        let said = node.qcow2().and_then(|q| q.header().backing_file.clone())?;
        let full = full_backing_name_in(own, &said).ok();
        let found = if has_protocol(name) || has_protocol(&said) {
            name == said || full.is_some_and(|f| f == name)
        } else {
            let real = |n: Option<String>| n.and_then(|n| std::fs::canonicalize(n).ok());
            real(full_backing_name_in(own, name).ok()).is_some_and(|a| real(full).is_some_and(|b| a == b))
        };
        if found {
            return Some(next);
        }
        node = next;
    }
}
