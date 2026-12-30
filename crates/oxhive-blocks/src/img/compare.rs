// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `compare`: whether a guest would read the same in two disks.
//!
//! It ends with 0 if they are the same, 1 if they are not, and more if it could not be known.

use super::getopt::{Id, Long, Options};
use super::progress::Progress;
use super::{HELP, IMAGE_OPTS, OBJECT, Run, SHARE, Tool, chain, sparse};
use crate::aligned::{PAGE, Room};
use crate::error::strerror;
use crate::node::{Node, Status};
use crate::open::Want;
use std::sync::Arc;

/// The most that is read at once.
const PIECE: u64 = 2 << 20;

struct Side {
    name: String,
    node: Arc<dyn Node>,
    buf: Room,
}

impl Side {
    fn status(&self, tool: &mut Tool, at: u64) -> Run<(Status, bool)> {
        chain::above(&self.node, None, at, self.node.len() - at).map_err(|_| {
            tool.error(format_args!("Sector allocation test failed for {}", self.name));
            3
        })
    }

    fn read(&mut self, tool: &mut Tool, at: u64, len: u64) -> Run<&[u8]> {
        let into = &mut self.buf[..len as usize];
        if let Err(e) = self.node.read(at, into) {
            tool.error(format_args!("Error while reading offset {at} of {}: {}", self.name, strerror(e.code)));
            return Err(4);
        }
        Ok(into)
    }

    fn only_zeros(&mut self, tool: &mut Tool, quiet: bool, at: u64, len: u64) -> Run {
        match sparse::first_data(self.read(tool, at, len)?) {
            None => Ok(()),
            Some(n) => mismatch(tool, quiet, at + n as u64),
        }
    }
}

fn mismatch(tool: &mut Tool, quiet: bool, at: u64) -> Run {
    if !quiet {
        tool.say(format_args!("Content mismatch at offset {at}!\n"));
    }
    Err(1)
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS, SHARE];
    let mut options = Options::new(words, "hf:F:T:pqsU", LONGS);
    let (mut formats, mut cache) = ([None, None], "writeback".to_string());
    let (mut shown, mut quiet, mut strict, mut by_options, mut share) = (false, false, false, false, false);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => formats[0] = Some(value),
            Id::Letter('F') => formats[1] = Some(value),
            Id::Letter('T') => cache = value,
            Id::Letter('p') => shown = true,
            Id::Letter('q') => quiet = true,
            Id::Letter('s') => strict = true,
            Id::Letter('U') => share = true,
            Id::Name("object") => tool.object(&value, 2)?,
            _ => by_options = true,
        }
    }
    let Ok(names) = <[String; 2]>::try_from(options.others()) else { return tool.usage("Expecting two image file names") };
    let mut progress = Progress::new(shown && !quiet, 2.0);
    let done = (|| {
        let cache = tool.cache(&cache, "source cache").map_err(|_| 2)?;
        let mut sides = Vec::with_capacity(2);
        for (name, format) in names.into_iter().zip(formats) {
            let access = crate::file::Access { share, cache, ..Default::default() };
            let want = Want { format, access, backing: true, data: true, ..Want::default() };
            let node = tool.open(by_options, &name, &want).map_err(|_| 2)?.node;
            sides.push(Side { name, node, buf: Room::new(PIECE as usize, PAGE) });
        }
        let Ok(mut sides) = <[Side; 2]>::try_from(sides) else { return Err(2) };
        compare(tool, &mut progress, &mut sides, quiet, strict)
    })();
    progress.end(tool);
    done
}

fn compare(tool: &mut Tool, progress: &mut Progress, sides: &mut [Side; 2], quiet: bool, strict: bool) -> Run {
    let [a, b] = sides;
    let (short, long) = (a.node.len().min(b.node.len()), a.node.len().max(b.node.len()));
    progress.set(tool, 0.0);
    if strict && short != long {
        if !quiet {
            tool.say("Strict mode: Image size mismatch!\n");
        }
        return Err(1);
    }
    let mut at = 0;
    while at < short {
        let (x, x_ends) = a.status(tool, at)?;
        let (y, y_ends) = b.status(tool, at)?;
        let mut len = x.len.min(y.len);
        let all = |s: &Status, ends: bool| (s.allocated, s.data, s.zero, s.compressed, s.at.is_some(), ends);
        if strict && all(&x, x_ends) != all(&y, y_ends) {
            if !quiet {
                tool.say(format_args!("Strict mode: Offset {at} block status mismatch!\n"));
            }
            return Err(1);
        }
        if !(x.zero && y.zero) && (x.allocated || y.allocated) {
            len = len.min(PIECE);
            if !y.allocated {
                a.only_zeros(tool, quiet, at, len)?;
            } else if !x.allocated {
                b.only_zeros(tool, quiet, at, len)?;
            } else {
                let (differ, same) = sparse::differ(a.read(tool, at, len)?, b.read(tool, at, len)?, sparse::SECTOR);
                if differ || same as u64 != len {
                    return mismatch(tool, quiet, at + if differ { 0 } else { same as u64 });
                }
            }
        }
        at += len;
        progress.add(tool, len as f32 / long as f32 * 100.0);
    }
    if short != long {
        if !quiet {
            tool.say("Warning: Image size mismatch!\n");
        }
        let over = if a.node.len() == long { a } else { b };
        while at < long {
            let (s, _) = over.status(tool, at)?;
            let mut len = s.len;
            if s.allocated && !s.zero {
                len = len.min(PIECE);
                over.only_zeros(tool, quiet, at, len)?;
            }
            at += len;
            progress.add(tool, len as f32 / long as f32 * 100.0);
        }
    }
    if !quiet {
        tool.say("Images are identical.\n");
    }
    Ok(())
}
