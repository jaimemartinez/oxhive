// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! Opening the disks that an order names.

use super::{Run, Tool};
use crate::file::Cache;
use crate::node::Node;
use crate::open::{self, Want};
use crate::{Error, Result};
use crate::error::code::{EIO, ENOMEDIUM};
use crate::error::strerror;
use std::sync::Arc;

/// A disk that is open, and how it is written.
pub struct Disk {
    pub node: Arc<dyn Node>,
    pub through: bool,
}

impl Disk {
    pub fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        if self.through { self.node.write_through(at, from) } else { self.node.write(at, from) }
    }
}

impl Tool<'_> {
    pub(super) fn cache(&mut self, text: &str, what: &str) -> Run<Cache> {
        Cache::parse(text).ok_or_else(|| {
            self.error(format_args!("Invalid {what} option: {text}"));
            1
        })
    }

    /// The last thing of an order that writes. What the drive says here is the only sign that something of before was lost.
    pub(super) fn finish(&mut self, done: Run, node: &dyn Node, before: &str) -> Run {
        match finish(node) {
            Ok(()) => done,
            // The error that left it so was told already.
            Err(e) if done.is_err() && matches!(e.code, ENOMEDIUM | EIO) => done,
            Err(e) => {
                self.not_closed(node, &e);
                self.error(format_args!("{before}: {}", strerror(e.code)));
                Err(1)
            }
        }
    }

    /// Which part of a closing has failed.
    pub(super) fn not_closed(&mut self, node: &dyn Node, e: &Error) {
        for line in open::not_closed(node, e, false) {
            self.error(line);
        }
    }

    /// `options`: the name is a list of options of the disk.
    pub(super) fn open(&mut self, options: bool, name: &str, want: &Want) -> Run<Disk> {
        if options && want.format.is_some() {
            self.error("--image-opts and --format are mutually exclusive");
            return Err(1);
        }
        let opened = if options { open_options(self, name, want)? } else { open::open(name, want) };
        match opened {
            Ok(node) => Ok(Disk { node, through: want.access.cache.through() }),
            Err(e) => {
                self.fault(format_args!("Could not open '{name}': "), &e);
                Err(1)
            }
        }
    }
}

/// An image that an error has left unusable closes without a word, and it is the flush that tells.
pub(super) fn finish(node: &dyn Node) -> Result<()> {
    node.flush()?;
    node.close()
}

fn open_options(tool: &mut Tool, text: &str, want: &Want) -> Run<Result<Arc<dyn Node>>> {
    let read = crate::options::Opts::parse(text, Some("file")).map_err(|e| {
        tool.fault("", &e);
        1
    })?;
    for warning in &read.warnings {
        tool.warn(warning);
    }
    if want.access.share && read.get("force-share").is_some_and(|v| v != "on") {
        tool.error("--force-share/-U conflicts with image options");
        return Err(1);
    }
    Ok(open::from_options(crate::options::Flat::from(&read), want))
}
