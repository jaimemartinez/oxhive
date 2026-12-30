// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `bitmap`: the bitmaps that an image keeps.

use super::getopt::{Id, Long, Options};
use super::{HELP, IMAGE_OPTS, OBJECT, Run, Tool};
use crate::error::code::ENOTSUP;
use crate::error::strerror;
use crate::node::Node;
use crate::open::Want;
use crate::qcow2::bitmaps::Change;
use crate::{Error, Result};

/// Disks have no names here, but whoever reads these messages looks for one.
const NODE: &str = "#block001";

const fn flag(name: &'static str) -> Long {
    Long { name, value: false, id: Id::Name(name) }
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[
        HELP,
        OBJECT,
        IMAGE_OPTS,
        flag("add"),
        flag("remove"),
        flag("clear"),
        flag("enable"),
        flag("disable"),
        Long { name: "merge", value: true, id: Id::Name("merge") },
        Long { name: "granularity", value: true, id: Id::Letter('g') },
        Long { name: "source-file", value: true, id: Id::Letter('b') },
        Long { name: "source-format", value: true, id: Id::Letter('F') },
    ];
    let (mut source, mut format, mut source_format, mut granularity, mut by_options) = (None, None, None, 0, false);
    let mut changes: Vec<(&str, String)> = Vec::new();
    let mut options = Options::new(words, "b:f:F:g:h", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('b') => source = Some(value),
            Id::Letter('f') => format = Some(value),
            Id::Letter('F') => source_format = Some(value),
            Id::Letter(_) => granularity = tool.bytes("granularity", &value, 0, i64::MAX as u64)?,
            Id::Name("object") => tool.object(&value, 1)?,
            Id::Name("image-opts") => by_options = true,
            Id::Name(what) => changes.push((what, value)),
        }
    }
    let has = |what: &str| changes.iter().any(|c| c.0 == what);
    let wrong = [
        (changes.is_empty(), "Need at least one of --add, --remove, --clear, --enable, --disable, or --merge"),
        (granularity != 0 && !has("add"), "granularity only supported with --add"),
        (source_format.is_some() && source.is_none(), "-F only supported with -b"),
        (source.is_some() && !has("merge"), "Merge bitmap source file only supported with --merge"),
    ];
    if let Some((_, text)) = wrong.into_iter().find(|w| w.0) {
        tool.error(text);
        return Err(1);
    }
    let Ok([name, bitmap]) = <[String; 2]>::try_from(options.others()) else {
        tool.error("Expecting filename and bitmap name");
        return Err(1);
    };
    let mut want = Want { format, ..Want::default() };
    want.access.write = true;
    let node = tool.open(by_options, &name, &want)?.node;
    let other = match &source {
        Some(source) => Some(tool.open(false, source, &Want { format: source_format, ..Want::default() })?.node),
        None => None,
    };
    let mut done = Ok(());
    for (what, value) in changes {
        if let Err(e) = change(&*node, other.as_deref(), &bitmap, what, value, granularity) {
            tool.fault(format_args!("Operation {what} on bitmap {bitmap} failed: "), &e);
            done = Err(1);
            break;
        }
    }
    tool.finish(done, &*node, "Error while closing the image")
}

fn change(node: &dyn Node, other: Option<&dyn Node>, bitmap: &str, what: &str, value: String, granularity: u64) -> Result<()> {
    let Some(image) = node.qcow2() else {
        return Err(match what {
            "add" => Error::new(ENOTSUP, format!("Can't store persistent bitmaps to {NODE}: {}", strerror(ENOTSUP))),
            _ => Error::invalid(format!("Dirty bitmap '{bitmap}' not found")),
        });
    };
    let what = match (what, other) {
        ("add", _) => Change::Add { granularity: Some(granularity).filter(|&g| g != 0) },
        ("remove", _) => Change::Remove,
        ("clear", _) => Change::Clear,
        ("enable", _) => Change::Enable,
        ("disable", _) => Change::Disable,
        (_, None) => Change::Merge(value),
        (_, Some(other)) => {
            let from = other.qcow2().ok_or_else(|| Error::invalid(format!("Dirty bitmap '{value}' not found")))?;
            let sizes = (image.header().size, from.header().size);
            let there = |image: &crate::qcow2::Image, name: &str| Ok::<_, Error>(image.bitmaps()?.iter().any(|b| b.name == name));
            if sizes.0 != sizes.1 && there(image, bitmap)? && there(from, &value)? {
                return Err(Error::invalid(format!(
                    "Bitmaps are of different sizes (destination size is {}, source size is {}) and can't be merged",
                    sizes.0, sizes.1
                )));
            }
            return image.bitmap_merge(bitmap, from, &value);
        }
    };
    let adds = matches!(what, Change::Add { .. });
    let refused = image.header().version < 3 || bitmap.len() > 1023;
    image.bitmap_change(bitmap, &what).map_err(|e| if adds && refused { e.before(format!("Can't make bitmap '{bitmap}' persistent in '{NODE}': ")) } else { e })
}
