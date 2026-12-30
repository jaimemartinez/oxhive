// From: qemu-img.c, block.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `rebase`: another disk behind an image, that goes on reading the same.

use super::chain::{find_behind, name_of};
use super::getopt::{Id, Long, Options};
use super::progress::Progress;
use super::sparse::differ;
use super::{HELP, IMAGE_OPTS, OBJECT, Run, SHARE, Tool};
use crate::error::code::{EINVAL, ENOSPC};
use crate::error::strerror;
use crate::file::Access;
use crate::node::{Node, Zeros, status_above};
use crate::open::{Want, full_backing_name, open};
use std::sync::Arc;

const PIECE: u64 = 2 << 20;

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS, SHARE, Long { name: "compress", value: false, id: Id::Letter('c') }];
    let (mut format, mut backing, mut backing_format) = (None, None, None);
    let (mut cache, mut source_cache) = ("writeback".to_string(), "writeback".to_string());
    let (mut unsafely, mut shown, mut quiet, mut by_options, mut share, mut compress) = (false, false, false, false, false, false);
    let mut options = Options::new(words, "hf:F:b:upt:T:qUc", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => format = Some(value),
            Id::Letter('F') => backing_format = Some(value),
            Id::Letter('b') => backing = Some(value),
            Id::Letter('u') => unsafely = true,
            Id::Letter('p') => shown = true,
            Id::Letter('t') => cache = value,
            Id::Letter('T') => source_cache = value,
            Id::Letter('q') => quiet = true,
            Id::Letter('U') => share = true,
            Id::Letter('c') => compress = true,
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    if !unsafely && backing.is_none() {
        return tool.usage("Must specify backing file (-b) or use unsafe mode (-u)");
    }
    let mut progress = Progress::new(shown && !quiet, 2.0);
    progress.set(tool, 0.0);
    let done = (|| {
        let cache = tool.cache(&cache, "cache")?;
        let source_cache = tool.cache(&source_cache, "source cache")?;
        let access = Access { write: true, cache, ..Access::default() };
        let disk = tool.open(by_options, &name, &Want { format, access, backing: !unsafely, data: true, ..Want::default() })?;
        let node = &disk.node;
        if compress && node.qcow2().is_none() {
            tool.error("Compression not supported for this file format");
            return Err(1);
        }
        if let Some(f) = &backing_format
            && super::create::Format::find(f).is_none()
        {
            tool.error(format_args!("Invalid format name: '{f}'"));
            return Err(1);
        }
        if !unsafely {
            let access = Access { share, cache: source_cache, ..Access::default() };
            let want = Want { format: backing_format.clone(), access, backing: true, data: true, ..Want::default() };
            let new = behind(tool, node, backing.as_deref().unwrap_or_default(), &want)?;
            keep(tool, &mut progress, node, new, compress)?;
        }
        let to = backing.as_deref().filter(|b| !b.is_empty());
        let changed = if to.is_some() && backing_format.is_none() {
            Err(crate::Error::code(EINVAL))
        } else {
            // What was copied has to be there before nobody reads it from the old one.
            node.flush().and_then(|()| node.set_backing(to, backing_format.as_deref()))
        };
        let changed = changed.map_err(|e| {
            let text = match e.code {
                ENOSPC => "No space left in the file header".to_string(),
                EINVAL if backing.is_some() && backing_format.is_none() => "backing format must be specified".to_string(),
                code => strerror(code).to_string(),
            };
            tool.error(format_args!("Could not change the backing file to '{}': {text}", backing.as_deref().unwrap_or("(null)")));
            1
        });
        progress.set(tool, 100.0);
        let closed = node.close().map_err(|e| {
            tool.error(format_args!("Error while closing the image: {}", strerror(e.code)));
            1
        });
        changed.and(closed)
    })();
    progress.end(tool);
    done
}

/// The new disk behind it, and whether it is one of those that were there.
type New = Option<(Arc<dyn Node>, bool)>;

fn behind(tool: &mut Tool, node: &Arc<dyn Node>, backing: &str, want: &Want) -> Run<New> {
    if backing.is_empty() {
        return Ok(None);
    }
    let full = full_backing_name(name_of(&**node), backing).map_err(|e| {
        tool.fault("Could not resolve backing filename: ", &e);
        1
    })?;
    if let Some(found) = find_behind(node, &full) {
        return Ok(Some((found, true)));
    }
    match open(&full, want) {
        Ok(new) => Ok(Some((new, false))),
        Err(e) => {
            tool.fault(format_args!("Could not open new backing file '{backing}': "), &e);
            Err(1)
        }
    }
}

fn failed(tool: &mut Tool, text: &str) -> i32 {
    tool.error(text);
    1
}

/// Copies to the image what it reads from the old one and would not read from the new one. If it stops in the middle the image reads the same.
fn keep(tool: &mut Tool, progress: &mut Progress, node: &Arc<dyn Node>, new: New, compress: bool) -> Run {
    let old = node.backing();
    let size = node.len();
    let old_len = old.as_ref().map_or(0, |b| b.len());
    let new_len = new.as_ref().map_or(0, |n| n.0.len());
    let cluster = node.cluster_size().unwrap_or(1);
    // The least that can be written without reading the rest of it from behind.
    let piece = if !compress && node.qcow2().is_some_and(|q| q.header().extended_l2()) { cluster / 32 } else { cluster };
    let step = if size == 0 { 0.0 } else { 100.0 / (size / size.min(PIECE)) as f32 };
    let metadata = |tool: &mut Tool, e: crate::Error| failed(tool, &format!("error while reading image metadata: {}", strerror(e.code)));
    let (mut was, mut will) = (vec![0; PIECE as usize], vec![0; PIECE as usize]);
    let mut at = 0;
    while at < size {
        let s = node.status(at, PIECE.min(size - at)).map_err(|e| metadata(tool, e))?;
        let mut n = s.len;
        if n == 0 {
            return Err(failed(tool, "error while reading image metadata: Input/output error"));
        }
        if s.allocated {
            at += n;
            continue;
        }
        if let (Some(old), Some((new, true))) = (&old, &new)
            && at < old_len
        {
            if Arc::ptr_eq(old, new) {
                at += n.min(old_len - at);
                continue;
            }
            let (_, s, _) = status_above(old, Some(new), at, n.min(old_len - at)).map_err(|e| metadata(tool, e))?;
            n = s.len;
            if !s.allocated && n != 0 {
                at += n;
                continue;
            }
        }
        // Layers may have smaller clusters. All of the one of this image is free, or it would not be free here.
        let end = (at + n).next_multiple_of(piece);
        at -= at % piece;
        n = (end - at).min(size - at).min(PIECE);

        let was = &mut was[..n as usize];
        let will = &mut will[..n as usize];
        for (from, len, into, which) in [(old.as_ref(), old_len, &mut *was, "old"), (new.as_ref().map(|n| &n.0), new_len, &mut *will, "new")] {
            let has = n.min(len.saturating_sub(at)) as usize;
            into[has..].fill(0);
            if let Some(from) = from
                && has > 0
                && from.read(at, &mut into[..has]).is_err()
            {
                return Err(failed(tool, &format!("error while reading from {which} backing file")));
            }
        }
        let mut done = 0;
        while done < n {
            let (different, len) = differ(&was[done as usize..], &will[done as usize..], piece as usize);
            if different {
                let place = at + done;
                let data = &was[done as usize..done as usize + len];
                let written = if place >= old_len {
                    node.zero(place, len as u64, Zeros::default())
                } else if compress {
                    let mut parts = data.chunks(piece as usize).enumerate();
                    parts.try_for_each(|(i, c)| node.write_compressed(place + i as u64 * piece, c))
                } else {
                    node.write(place, data)
                };
                written.map_err(|e| failed(tool, &format!("Error while writing to COW image: {}", strerror(e.code))))?;
            }
            done += len as u64;
        }
        at += n;
        progress.add(tool, step);
    }
    Ok(())
}
