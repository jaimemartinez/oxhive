// From: qemu-img.c, block/qcow2.c, block/qcow2-refcount.c, block/raw-format.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2004-2006 Fabrice Bellard
//! `measure`: how much room an image will need, before it is made.

use super::create::{Format, wanted};
use super::getopt::{Got, Id, Long, Options};
use super::{HELP, IMAGE_OPTS, OBJECT, OUTPUT, Run, SHARE, Tool, chain, help};
use crate::error::code::ENOTSUP;
use crate::node::{Node, Preallocation};
use crate::open::Want;
use crate::options::create::Set;
use crate::options::{Object, json};
use crate::{Error, Result};
use std::sync::Arc;

struct Room {
    required: u64,
    full: u64,
    bitmaps: Option<u64>,
}

fn too_large() -> Error {
    Error::invalid("The image size is too large (try using a larger cluster size)")
}

fn up(n: u64, to: u64) -> Result<u64> {
    n.checked_next_multiple_of(to).filter(|&n| n <= i64::MAX as u64).ok_or_else(too_large)
}

/// Bytes of the tables that count who uses each cluster, and they are in clusters that are counted too.
fn refcounts(clusters: u64, cluster: u64, bits: u64) -> u64 {
    let (mut blocks, mut table) = (0, 0);
    loop {
        let last = blocks + table;
        blocks = (clusters + table + blocks).div_ceil(cluster * 8 / bits);
        table = blocks.div_ceil(cluster / 8);
        if blocks + table == last {
            return last * cluster;
        }
    }
}

/// Of an image with all its clusters. `size` is of whole clusters.
fn whole(size: u64, cluster: u64, bits: u64, entry: u64) -> u64 {
    let entries = (size / cluster).next_multiple_of(cluster / entry);
    let l2 = entries * entry;
    let l1 = (l2 / cluster).next_multiple_of(cluster / 8) * 8;
    let tables = cluster + l2 + l1;
    size + tables + refcounts((tables + size) / cluster, cluster, bits)
}

fn qcow2(set: &Set, source: Option<&Arc<dyn Node>>) -> Result<Room> {
    let extended = set.switch("extended_l2") == Some(true);
    let cluster = set.number("cluster_size").unwrap_or(65536);
    if !cluster.is_power_of_two() || !(512..=2 << 20).contains(&cluster) {
        return Err(Error::invalid("Cluster size must be a power of two between 512 and 2048k"));
    }
    if extended && cluster < 512 * 32 {
        return Err(Error::invalid("Extended L2 entries are only supported with cluster sizes of at least 16384 bytes"));
    }
    let version = match set.text("compat") {
        Some("0.10") => 2,
        None | Some("1.1") => 3,
        Some(other) => return Err(Error::invalid(format!("Invalid compatibility level: '{other}'"))),
    };
    let bits = set.number("refcount_bits").unwrap_or(16);
    if bits > 64 || !bits.is_power_of_two() {
        return Err(Error::invalid("Refcount width must be a power of two and may not exceed 64 bits"));
    }
    if version < 3 && bits != 16 {
        return Err(Error::invalid(
            "Different refcount widths than 16 bits require compatibility level 1.1 or above (use compat=1.1 or greater)",
        ));
    }
    let preallocation = match set.text("preallocation") {
        None => Preallocation::Off,
        Some(p) => Preallocation::parse(p).ok_or_else(|| Error::invalid(format!("invalid parameter value: {p}")))?,
    };
    // Any other takes no room, so the original does not look at whether there is such a thing.
    let keys = if set.text("encrypt.format") == Some("luks") {
        let wanted = wanted(set, "encrypt.")?;
        wanted.check()?;
        up(wanted.before(), cluster)?
    } else {
        0
    };
    let entry = if extended { 16 } else { 8 };
    let check = |size: u64| {
        let size = up(size, cluster)?;
        let tables = (size / cluster).div_ceil(cluster / entry);
        if tables * 8 > crate::qcow2::format::MAX_L1_BYTES { Err(too_large()) } else { Ok(size) }
    };
    let mut size = check(set.number("size").unwrap_or(0))?;
    let mut required = 0;
    if let Some(node) = source {
        let len = node.len();
        size = check(len)?;
        if set.given("backing_file") {
            // What is shared with it is not known, so nothing is taken off.
            required = size;
        } else {
            let mut at = 0;
            while at < len {
                let (s, _) = chain::above(node, None, at, len - at).map_err(|e| e.before("Unable to get block status: "))?;
                if s.len == 0 {
                    return Err(Error::code(crate::error::code::EIO));
                }
                let mut n = s.len;
                if !s.zero && s.data && s.allocated {
                    n = up(at + n, cluster)? - at;
                    required += at % cluster + n;
                }
                at += n;
            }
        }
    }
    if matches!(preallocation, Preallocation::Full | Preallocation::Falloc) {
        required = size;
    }
    let full = whole(size, cluster, bits, entry) + keys;
    let bitmaps = match source.filter(|n| n.format() == "qcow2").and_then(|n| n.qcow2()).filter(|q| version >= 3 && q.header().version >= 3) {
        None => None,
        Some(q) => Some(bitmaps(&q.bitmaps()?, q.header().size, cluster)),
    };
    Ok(Room { required: full - size + required, full, bitmaps })
}

/// From the description of the format: the bits, the table with the places of their clusters, and one directory with an entry for each bitmap.
fn bitmaps(all: &[crate::qcow2::bitmaps::BitmapInfo], size: u64, cluster: u64) -> u64 {
    let (mut room, mut directory) = (0, 0u64);
    for b in all {
        let clusters = size.div_ceil(b.granularity.max(1)).div_ceil(8).div_ceil(cluster);
        room += clusters * cluster + (clusters * 8).next_multiple_of(cluster);
        directory += (24u64 + b.name.len() as u64).next_multiple_of(8);
    }
    room + directory.next_multiple_of(cluster)
}

fn raw(set: &Set, source: Option<&dyn Node>) -> Result<Room> {
    let size = match source {
        Some(node) => node.len(),
        None => up(set.number("size").unwrap_or(0), 512)?,
    };
    Ok(Room { required: size, full: size, bitmaps: None })
}

/// The header, and as much as a raw one.
fn luks(set: &Set, source: Option<&dyn Node>) -> Result<Room> {
    let wanted = wanted(set, "")?;
    wanted.check()?;
    let size = crate::crypto::whole_size(&wanted, raw(set, source)?.full)?;
    Ok(Room { required: size, full: size, bitmaps: None })
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, IMAGE_OPTS, OBJECT, OUTPUT, Long { name: "size", value: true, id: Id::Name("size") }, SHARE];
    let order = words.first().cloned().unwrap_or_default();
    let mut want = Want { backing: true, data: true, ..Want::default() };
    let (mut format, mut given, mut snapshot, mut size) = ("raw".to_string(), Vec::new(), None, None);
    let (mut by_options, mut json) = (false, false);
    let mut options = Options::new(words, "hf:O:o:l:U", LONGS);
    while let Some(got) = options.next() {
        let (id, value) = match got {
            Got::Option(id, value) => (id, value),
            // This order leaves it to the library of C, and then shows the help as if it had been asked for.
            Got::Unknown(_, text) | Got::Missing(_, text) => {
                let _ = writeln!(tool.err, "{order}: {text}");
                help::print(tool);
                return Ok(());
            }
        };
        match id {
            Id::Letter('h') => {
                help::print(tool);
                return Ok(());
            }
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('O') => format = value,
            Id::Letter('o') => {
                given.push(value);
                tool.joined(&given)?;
            }
            Id::Letter('l') => snapshot = Some(super::convert::which_snapshot(tool, value)?),
            Id::Letter('U') => want.access.share = true,
            Id::Name("object") => tool.object(&value, 1)?,
            Id::Name("image-opts") => by_options = true,
            Id::Name("output") => json = tool.json(Some(&value))?,
            _ => size = Some(tool.bytes("image size", &value, 0, i64::MAX as u64)?),
        }
    }
    let mut names = options.others();
    let name = names.pop();
    let wrong = [
        (!names.is_empty(), "At most one filename argument is allowed."),
        (name.is_none() && (by_options || want.format.is_some() || snapshot.is_some()), "--image-opts, -f, and -l require a filename argument."),
        (name.is_some() && size.is_some(), "--size N cannot be used together with a filename."),
        (name.is_none() && size.is_none(), "Either --size N or one filename must be specified."),
    ];
    if let Some((_, text)) = wrong.into_iter().find(|w| w.0) {
        tool.error(text);
        return Err(1);
    }
    let node = match &name {
        Some(name) => Some(tool.open(by_options, name, &want)?.node),
        None => None,
    };
    if let (Some(node), Some(which)) = (&node, &snapshot)
        && let Err(e) = super::convert::snapshot(&**node, which)
    {
        tool.fault("Failed to load snapshot: ", &e);
        return Err(1);
    }
    let found = tool.told(Format::wanted(&format, None))?;
    // The room does not depend on the name, only on it being a file.
    let options = found.options("x");
    let mut set = tool.told(options)?;
    let read = match tool.joined(&given)? {
        Some(text) => set.parse(&text),
        None => Ok(()),
    };
    if let Err(e) = read {
        tool.fault("", &e);
        tool.error(format_args!("Invalid options for file format '{format}'"));
        return Err(1);
    }
    if let Some(size) = size {
        tool.told(set.set("size", &size.to_string()))?;
    }
    let room = match found {
        Format::File => Err(Error::new(ENOTSUP, "Block driver 'file' does not support size measurement")),
        Format::Raw => raw(&set, node.as_deref()),
        Format::Luks => luks(&set, node.as_deref()),
        Format::Qcow2 => qcow2(&set, node.as_ref()),
    };
    let room = tool.told(room)?;
    if json {
        let mut o = Object::new().with("required", room.required).with("fully-allocated", room.full);
        if let Some(b) = room.bitmaps {
            o.set("bitmaps", b.into());
        }
        tool.say(json::lines(&o.into()) + "\n");
    } else {
        tool.say(format_args!("required size: {}\nfully allocated size: {}\n", room.required, room.full));
        if let Some(b) = room.bitmaps {
            tool.say(format_args!("bitmaps size: {b}\n"));
        }
    }
    Ok(())
}
