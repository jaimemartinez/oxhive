//! The wrapped key of a disk, inside the disk: an extension of the header of its qcow2 file.
//!
//! QEMU keeps the extensions that it does not know whenever it writes the header again. So the key goes
//! wherever the file goes and is deleted with it, in a folder or in a volume, and there is no second file
//! that could be left behind.
//!
//! The header may have been written by a QEMU that its guest controls: nothing in it is believed.

use crate::{FORMAT, parse};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// "OxHk". QEMU has none that starts like this.
const KIND: u32 = 0x4f78_486b;
const LONGEST: usize = 4096;

/// The key of a disk, wrapped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub(crate) format: u32,
    /// The key of a location, by its id.
    pub(crate) by: String,
    pub(crate) key: String,
}

impl Tag {
    pub(crate) fn new(by: &str, key: String) -> Self {
        Self { format: FORMAT, by: by.into(), key }
    }

    /// The id of the key that opens it.
    pub fn by(&self) -> &str {
        &self.by
    }
}

/// What the header of a disk says.
#[derive(Debug, PartialEq)]
pub struct Head {
    /// Encrypted with LUKS. One that is not may have an old tag all the same.
    pub luks: bool,
    pub tag: Option<Tag>,
}

struct Found {
    luks: bool,
    tag: Option<Vec<u8>>,
    /// Where the tag begins.
    tag_at: usize,
    /// Where the list of extensions ends, and how far it could go.
    end: usize,
    room: usize,
    based: bool,
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(at..at + 4).context("its header is damaged")?.try_into()?))
}

fn walk(mut file: &File) -> Result<Found> {
    file.seek(SeekFrom::Start(0))?;
    let mut b = vec![];
    file.take(64 << 10).read_to_end(&mut b)?;
    ensure!(b.starts_with(b"QFI\xfb"), "it is not a qcow2 disk");
    ensure!(u32_at(&b, 4)? == 3, "its qcow2 format is an old one");
    let (bits, first) = (u32_at(&b, 20)?, u32_at(&b, 100)? as usize);
    ensure!((9..=21).contains(&bits) && first >= 104, "its header is damaged");
    b.truncate(1 << bits);
    let (mut at, mut tag, mut tag_at) = (first, None, 0);
    loop {
        let (kind, len) = (u32_at(&b, at)?, u32_at(&b, at + 4)? as usize);
        if kind == 0 {
            break;
        }
        let data = b.get(at + 8..at + 8 + len).context("its header is damaged")?;
        if kind == KIND {
            ensure!(len <= LONGEST && tag.is_none(), "its wrapped key is damaged");
            (tag, tag_at) = (Some(data.to_vec()), at + 8);
        }
        at += 8 + len.next_multiple_of(8);
    }
    Ok(Found { luks: u32_at(&b, 32)? == 2, tag, tag_at, end: at, room: b.len(), based: b[8..20].iter().any(|b| *b != 0) })
}

/// Also while a machine uses the disk.
pub fn read(disk: &Path) -> Result<Head> {
    read_from(&File::open(disk).with_context(|| format!("cannot open {}", disk.display()))?).with_context(|| disk.display().to_string())
}

/// For whoever has to open it in another way.
pub fn read_from(disk: &File) -> Result<Head> {
    let found = walk(disk)?;
    let tag = found.tag.map(|t| parse(&t, "the wrapped key of the disk")).transpose()?;
    Ok(Head { luks: found.luks, tag })
}

/// On a disk that was just made, before anybody uses it: a QEMU that had it open would write the
/// header that it remembers over this one.
pub fn write(disk: &Path, tag: &Tag) -> Result<()> {
    let at = disk.display();
    write_to(&File::options().read(true).write(true).open(disk).with_context(|| format!("cannot open {at}"))?, tag).with_context(|| at.to_string())
}

/// Open to read and to write.
pub fn write_to(mut file: &File, tag: &Tag) -> Result<()> {
    let found = walk(file)?;
    ensure!(found.luks, "it is not encrypted");
    ensure!(found.tag.is_none(), "it already has a key");
    // Its name would be where this goes.
    ensure!(!found.based, "it is made from another disk");
    let mut data = serde_json::to_vec(tag)?;
    let len = data.len();
    data.resize(len.next_multiple_of(8), 0);
    let new = [&KIND.to_be_bytes()[..], &(len as u32).to_be_bytes(), &data, &[0; 8]].concat();
    ensure!(len <= LONGEST && found.end + new.len() <= found.room, "its header has no room for its key");
    file.seek(SeekFrom::Start(found.end as u64))?;
    file.write_all(&new)?;
    file.sync_all()?;
    ensure!(read_from(file)?.tag.as_ref() == Some(tag), "it did not keep its key");
    Ok(())
}

/// For the same key, wrapped for another location, in a copy that nobody has used yet.
pub fn replace(mut file: &File, tag: &Tag) -> Result<()> {
    let found = walk(file)?;
    let (new, old) = (serde_json::to_vec(tag)?, found.tag.context("it has no key")?);
    // Nothing else of the header moves.
    ensure!(found.luks && new.len() == old.len(), "its wrapped key is not like the ones of this version");
    file.seek(SeekFrom::Start(found.tag_at as u64))?;
    file.write_all(&new)?;
    file.sync_all()?;
    ensure!(read_from(file)?.tag.as_ref() == Some(tag), "it did not keep its key");
    Ok(())
}
