// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `dd`: copies a part of a disk, in blocks.

use super::create::{Format, make};
use super::disk::finish;
use super::getopt::{Id, Long, Options};
use super::{HELP, IMAGE_OPTS, OBJECT, Run, SHARE, Tool};
use crate::aligned::{PAGE, Room};
use crate::error::strerror;
use crate::file::Access;
use crate::open::{FORMATS, Want};

const MOST: u64 = i64::MAX as u64;

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS, SHARE];
    let mut want = Want { backing: true, data: true, ..Want::default() };
    let (mut out_format, mut by_options) = ("raw".to_string(), false);
    let mut options = Options::new(words, "hf:O:U", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('O') => out_format = value,
            Id::Letter('U') => want.access.share = true,
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let (mut block, mut count, mut skip, mut from, mut to) = (512, None, None, None, None);
    for word in options.others() {
        let (key, value) = word.split_once('=').unwrap_or((&word, ""));
        match key {
            _ if !word.contains('=') => return wrong(tool, format_args!("unrecognized operand {word}")),
            "bs" => block = tool.bytes("bs", value, 1, i32::MAX as u64)?,
            "count" => count = Some(tool.bytes("count", value, 0, MOST)?),
            "skip" => skip = Some(tool.bytes("skip", value, 0, MOST)?),
            "if" => from = Some(value.to_string()),
            "of" => to = Some(value.to_string()),
            _ => return wrong(tool, format_args!("unrecognized operand {key}")),
        }
    }
    let (Some(from), Some(to)) = (from, to) else { return wrong(tool, "Must specify both input and output files") };
    let source = tool.open(by_options, &from, &want)?.node;
    if !FORMATS.contains(&out_format.as_str()) {
        // This order does not say which one.
        return wrong(tool, "Unknown file format");
    }
    let format = tool.told(Format::wanted(&out_format, Some(&to)))?;
    let options = format.options(&to);
    let mut set = tool.told(options)?;
    let mut size = source.len();
    if let Some(bytes) = count.and_then(|c| c.checked_mul(block)) {
        size = size.min(bytes);
    }
    let start = skip.map_or(Some(0), |s| s.checked_mul(block)).filter(|&s| s <= size);
    tool.told(set.set("size", &(size - start.unwrap_or(size)).to_string()))?;
    if let Err(e) = make(format, &to, &set) {
        tool.fault(format_args!("{to}: error while creating output image: "), &e);
        return Err(1);
    }
    let target = Want { format: Some(out_format), access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() };
    let target = tool.open(false, &to, &target)?.node;
    if start.is_none() {
        // As the program of that name: it is told, and the image is empty.
        tool.error(format_args!("{from}: cannot skip to specified offset"));
    }
    let start = start.unwrap_or(size);
    let mut buf = Room::new(block.min(size - start) as usize, PAGE);
    let mut at = start;
    while at < size {
        let piece = &mut buf[..block.min(size - at) as usize];
        if let Err(e) = source.read(at, piece) {
            return wrong(tool, format_args!("error while reading from input image file: {}", strerror(e.code)));
        }
        if let Err(e) = target.write(at - start, piece) {
            return wrong(tool, format_args!("error while writing to output image file: {}", strerror(e.code)));
        }
        at += piece.len() as u64;
    }
    match finish(&*target) {
        Ok(()) => Ok(()),
        Err(e) => wrong(tool, format_args!("error while writing to output image file: {}", strerror(e.code))),
    }
}

fn wrong(tool: &mut Tool, text: impl std::fmt::Display) -> Run {
    tool.error(text);
    Err(1)
}
