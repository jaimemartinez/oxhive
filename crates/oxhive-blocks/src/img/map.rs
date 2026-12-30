// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `map`: where each stretch of a disk is.

use super::getopt::{Id, Long, Options};
use super::{FORMAT, HELP, IMAGE_OPTS, OBJECT, OUTPUT, Run, SHARE, Tool, chain};
use crate::node::{Node, Status};
use crate::open::Want;
use crate::Result;
use std::sync::Arc;

struct Entry {
    at: u64,
    depth: usize,
    is: Status,
    file: Option<String>,
}

fn entry(top: &Arc<dyn Node>, at: u64, mut len: u64) -> Result<Entry> {
    let mut node = top.clone();
    let mut depth = 0;
    loop {
        let (mut is, _) = chain::layer(&node, at, len)?;
        // Where it is in the file, if there is another format between.
        let mut low = node.clone();
        while let (Some(at), Some(inner), "raw") = (is.at, low.file().node().cloned(), low.format()) {
            let s = inner.status(at, is.len)?;
            // What a format does not have, and nothing behind it either.
            let zero = s.zero || (!s.allocated && inner.qcow2().is_some() && inner.backing().is_none());
            is = Status { len: s.len.min(is.len), zero, ..s };
            low = inner;
        }
        let name = |low: &dyn Node| low.file().node().map_or_else(|| low.file().name().to_string(), |n| n.again().name);
        len = is.len;
        if is.data || is.zero {
            let file = is.at.map(|_| name(&*low));
            return Ok(Entry { at, depth, is, file });
        }
        let Some(next) = node.backing() else {
            return Ok(Entry { at, depth, is: Status { len, ..Status::default() }, file: None });
        };
        node = next;
        depth += 1;
    }
}

impl Entry {
    fn joins(&self, next: &Self) -> bool {
        let (a, b) = (&self.is, &next.is);
        a.len != 0
            && (a.zero, a.data, a.compressed, a.allocated, self.depth, &self.file) == (b.zero, b.data, b.compressed, b.allocated, next.depth, &next.file)
            && a.at.map(|at| at + a.len) == b.at
    }

    fn print(&self, tool: &mut Tool, json: bool) -> Run {
        let is = &self.is;
        if json {
            tool.say(format_args!(
                "{{ \"start\": {}, \"length\": {}, \"depth\": {}, \"present\": {}, \"zero\": {}, \"data\": {}, \"compressed\": {}",
                self.at, is.len, self.depth, is.allocated, is.zero, is.data, is.compressed
            ));
            if let Some(at) = is.at {
                tool.say(format_args!(", \"offset\": {at}"));
            }
            tool.say("}");
        } else if is.data && is.at.is_none() {
            tool.error("File contains external, encrypted or compressed clusters.");
            return Err(1);
        } else if is.data && !is.zero {
            let hex = |n: u64| if n == 0 { "0".to_string() } else { format!("{n:#x}") };
            tool.say(format_args!(
                "{:<16}{:<16}{:<16}{}\n",
                hex(self.at),
                hex(is.len),
                hex(is.at.unwrap_or(0)),
                self.file.as_deref().unwrap_or("")
            ));
        }
        Ok(())
    }
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[
        HELP,
        FORMAT,
        OUTPUT,
        OBJECT,
        IMAGE_OPTS,
        SHARE,
        Long { name: "start-offset", value: true, id: Id::Letter('s') },
        Long { name: "max-length", value: true, id: Id::Letter('l') },
    ];
    let mut want = Want { backing: true, data: true, ..Want::default() };
    let (mut output, mut by_options, mut from, mut most) = (None, false, 0, None);
    let mut options = Options::new(words, "f:s:l:hU", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('U') => want.access.share = true,
            Id::Letter('s') => from = tool.bytes("start offset", &value, 0, i64::MAX as u64)?,
            Id::Letter('l') => most = Some(tool.bytes("max length", &value, 0, i64::MAX as u64)?),
            Id::Name("output") => output = Some(value),
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    let json = tool.json(output.as_deref())?;
    let node = tool.open(by_options, &name, &want)?.node;
    if json {
        tool.say("[");
    } else {
        tool.say(format_args!("{:<16}{:<16}{:<16}File\n", "Offset", "Length", "Mapped to"));
    }
    let end = most.map_or(u64::MAX, |m| from.saturating_add(m)).min(node.len());
    let mut last = Entry { at: from, depth: 0, is: Status::default(), file: None };
    while last.at + last.is.len < end {
        let at = last.at + last.is.len;
        let mut next = match entry(&node, at, end - at) {
            Ok(next) => next,
            Err(e) => {
                tool.error(format_args!("Could not read file metadata: {}", crate::error::strerror(e.code)));
                return Err(1);
            }
        };
        if last.joins(&next) {
            last.is.len += next.is.len;
            continue;
        }
        if last.is.len != 0 {
            last.print(tool, json)?;
            if json {
                tool.say(",\n");
            } else if !next.is.data || next.is.zero {
                // For a person nothing and zeros are the same.
                next.is.data = false;
                next.is.zero = true;
            }
        }
        last = next;
    }
    last.print(tool, json)?;
    if json {
        tool.say("]\n");
    }
    Ok(())
}
