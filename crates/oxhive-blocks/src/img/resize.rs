// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `resize`: a longer or a shorter disk.

use super::disk::finish;
use super::getopt::{Id, Long, Options};
use super::{HELP, IMAGE_OPTS, OBJECT, Run, Tool};
use crate::file::Access;
use crate::node::Preallocation;
use crate::open::Want;

pub fn run(tool: &mut Tool, mut words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[
        HELP,
        OBJECT,
        IMAGE_OPTS,
        Long { name: "preallocation", value: true, id: Id::Name("preallocation") },
        Long { name: "shrink", value: false, id: Id::Name("shrink") },
    ];
    if words.len() < 3 {
        return tool.usage("Not enough arguments");
    }
    // Before anything else, because one that begins with a minus is not an option.
    let size = words.pop().unwrap_or_default();
    let access = Access { write: true, resize: true, ..Access::default() };
    let mut want = Want { access, backing: true, data: true, ..Want::default() };
    let (mut quiet, mut by_options, mut shrink, mut preallocation) = (false, false, false, Preallocation::Off);
    let mut options = Options::new(words, "f:hq", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('q') => quiet = true,
            Id::Name("object") => tool.object(&value, 1)?,
            Id::Name("image-opts") => by_options = true,
            Id::Name("preallocation") => match Preallocation::parse(&value) {
                Some(p) => preallocation = p,
                None => {
                    tool.error(format_args!("Invalid preallocation mode '{value}'"));
                    return Err(1);
                }
            },
            _ => shrink = true,
        }
    }
    let Ok([name]) = <[String; 1]>::try_from(options.others()) else { return tool.usage("Expecting image file name and size") };
    let (sign, number) = match size.as_bytes().first() {
        Some(b'+') => (1, &size[1..]),
        Some(b'-') => (-1, &size[1..]),
        _ => (0, &size[..]),
    };
    let number = tool.told(crate::options::number::size("size", number))?;
    let node = tool.open(by_options, &name, &want)?.node;
    let now = node.len();
    let total = if sign == 0 { i128::from(number) } else { i128::from(now) + sign * i128::from(number) };
    let total = match u64::try_from(total) {
        Ok(n) if n > 0 && n <= i64::MAX as u64 => n,
        _ => {
            tool.error("New image size must be positive");
            return Err(1);
        }
    };
    if total <= now && preallocation != Preallocation::Off {
        tool.error("Preallocation can only be used for growing images");
        return Err(1);
    }
    if total < now && !shrink {
        tool.error("Use the --shrink option to perform a shrink operation.");
        tool.warn(
            "Shrinking an image will delete all data beyond the shrunken image's end. Before performing such an operation, make sure there is no important \
             data there.",
        );
        return Err(1);
    }
    let done = node.resize(total, preallocation);
    let closed = finish(&*node);
    tool.told(done.and(closed))?;
    if !quiet {
        tool.say("Image resized.\n");
    }
    Ok(())
}
