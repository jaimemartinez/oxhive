//! What every file system offers here: looking, and reading files from beginning to end.

use crate::disk::{Area, take};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Folder,
    Link,
    /// Devices, sockets and pipes.
    Other,
}

/// A name in a folder. `node` finds the file again without looking at names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub name: String,
    pub node: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub size: u64,
    /// Unix seconds; 0 if it is not known.
    pub modified: i64,
    /// Permissions of Unix, if the file system has them.
    pub mode: Option<u32>,
    /// Why its contents cannot be read, if it is known before trying.
    pub refused: Option<&'static str>,
}

pub type Each<'a> = &'a mut dyn FnMut(Name) -> Result<()>;
pub type Out<'a> = &'a mut dyn FnMut(&[u8]) -> Result<()>;

pub trait Fs {
    fn root(&self) -> u64;
    fn stat(&self, node: u64) -> Result<Stat>;
    /// Without `.` nor `..`, in any order.
    fn list(&self, folder: u64, each: Each) -> Result<()>;
    /// Exactly the bytes that `stat` says, or an error.
    fn read(&self, file: u64, out: Out) -> Result<()>;
    /// Where a link leads, as text to be shown.
    fn target(&self, link: u64) -> Result<String>;
    /// What whoever looks should know, such as that it was not closed properly.
    fn notes(&self) -> Vec<String> {
        vec![]
    }
}

/// A piece of a file: where it is in the volume, or `None` for zeros. Lengths in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub from: u64,
    pub len: u64,
    pub at: Option<u64>,
}

pub static ZEROS: [u8; 64 << 10] = [0; 64 << 10];
const PIECE: usize = 1 << 20;

pub fn zeros(mut n: u64, out: Out) -> Result<()> {
    while n > 0 {
        let now = n.min(ZEROS.len() as u64);
        out(&ZEROS[..now as usize])?;
        n -= now;
    }
    Ok(())
}

/// Hands over `size` bytes made of these pieces, in order. What no piece covers is zeros.
pub fn copy(area: &Area, extents: &[Extent], size: u64, out: Out) -> Result<()> {
    let mut done = 0;
    for e in extents {
        if done >= size {
            break;
        }
        ensure!(e.from >= done || e.from + e.len <= done, "two pieces of the file overlap");
        if e.from + e.len <= done {
            continue;
        }
        let gap = e.from.min(size) - done;
        zeros(gap, out)?;
        done += gap;
        let mut left = e.len.min(size - done);
        done += left;
        let Some(mut at) = e.at else {
            zeros(left, out)?;
            continue;
        };
        while left > 0 {
            let n = left.min(PIECE as u64);
            out(&take(&**area, at, n as usize)?)?;
            (at, left) = (at + n, left - n);
        }
    }
    zeros(size.saturating_sub(done), out)
}
