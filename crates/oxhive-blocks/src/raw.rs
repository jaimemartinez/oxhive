// From: block/raw-format.c
// Copyright (C) 2010-2016 Red Hat, Inc.
// Copyright (C) 2010, Blue Swirl
// Copyright (C) 2009, Anthony Liguori
// Author: Laszlo Ersek
// The whole notices are in NOTICES.md.
//! A disk whose bytes are those of its file.

use crate::bytes::{Bytes, Stretch};
use crate::error::code::*;
use crate::file::Access;
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::options::Flat;
use crate::{Error, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

pub struct Raw {
    file: Arc<dyn Bytes>,
    writable: AtomicBool,
    size: AtomicU64,
    /// Where the disk begins in the file.
    offset: AtomicU64,
    /// Its size was given, so it does not change.
    fixed: AtomicBool,
    guessed: bool,
}

impl Raw {
    pub fn new(file: Arc<dyn Bytes>, writable: bool) -> Result<Self> {
        let size = file.len()?.checked_next_multiple_of(512).ok_or(Error::code(EFBIG))?;
        Ok(Self { file, writable: AtomicBool::new(writable), size: AtomicU64::new(size), offset: AtomicU64::new(0), fixed: AtomicBool::new(false), guessed: false })
    }

    /// Only a part of the file.
    pub fn part(self, offset: u64, size: Option<u64>) -> Result<Self> {
        self.use_part(offset, size)?;
        Ok(self)
    }

    fn use_part(&self, offset: u64, size: Option<u64>) -> Result<()> {
        let there = self.file.len()?;
        if offset > there {
            return Err(Error::invalid(format!("Offset ({offset}) cannot be greater than size of the containing file ({there})")));
        }
        if let Some(size) = size {
            if there - offset < size {
                return Err(Error::invalid(format!(
                    "The sum of offset ({offset}) and size ({size}) has to be smaller or equal to the  actual size of the containing file ({there})"
                )));
            }
            if !size.is_multiple_of(512) {
                return Err(Error::invalid("Specified size is not multiple of 512"));
            }
        }
        self.size.store(size.unwrap_or((there - offset).next_multiple_of(512)), Release);
        self.offset.store(offset, Release);
        self.fixed.store(size.is_some(), Release);
        Ok(())
    }

    fn offset(&self) -> u64 {
        self.offset.load(Acquire)
    }

    /// Nobody said that it was raw. A guest must not write what the next one that guesses would take for another format, with the names of files in it.
    pub fn guessed(mut self) -> Self {
        self.guessed = true;
        self
    }

    fn may_begin_with(&self, at: u64, from: &[u8]) -> Result<()> {
        let mut first = [0; 512];
        self.file.read(0, &mut first)?;
        let at = at as usize;
        let n = from.len().min(512 - at);
        first[at..at + n].copy_from_slice(&from[..n]);
        if crate::open::probe(&first, "") == "raw" { Ok(()) } else { Err(Error::code(EPERM)) }
    }

    fn may_write(&self) -> Result<()> {
        if self.writable() { Ok(()) } else { Err(Error::code(EPERM)) }
    }
}

impl Node for Raw {
    fn format(&self) -> &'static str {
        "raw"
    }

    fn len(&self) -> u64 {
        self.size.load(Acquire)
    }

    fn writable(&self) -> bool {
        self.writable.load(Acquire)
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.file.event("read_aio")?;
        self.file.read(self.offset() + at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write()?;
        if self.guessed && at < 512 && !from.is_empty() {
            self.may_begin_with(at, from)?;
        }
        self.file.event("write_aio")?;
        self.file.write(self.offset() + at, from)
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.may_write()?;
        self.file.zero(self.offset() + at, len, how)
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.may_write()?;
        self.file.discard(self.offset() + at, len)
    }

    fn flush(&self) -> Result<()> {
        if self.writable() { self.file.sync() } else { Ok(()) }
    }

    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.may_write()?;
        if self.fixed.load(Acquire) {
            return Err(Error::new(ENOTSUP, "Cannot resize fixed-size raw disks"));
        }
        let end = self.offset().checked_add(len).filter(|&e| e <= i64::MAX as u64).ok_or(Error::invalid("Disk size too large for the chosen offset"))?;
        match preallocation {
            Preallocation::Off => self.file.set_len(end)?,
            Preallocation::Metadata => return Err(Error::new(ENOTSUP, "Unsupported preallocation mode: metadata")),
            mode => {
                let old = self.file.len()?;
                if end < old {
                    return Err(Error::new(ENOTSUP, "Preallocation can only be used for growing"));
                }
                self.file.reserve(old, end, mode == Preallocation::Full)?;
            }
        }
        self.size.store(len.next_multiple_of(512), Release);
        Ok(())
    }

    fn reopen(&self, how: Access) -> Result<()> {
        if !how.write {
            self.flush()?;
        }
        self.file.reopen(how, false)?;
        self.writable.store(how.write, Release);
        Ok(())
    }

    /// Another part of the file. Nobody reads or writes meanwhile. Without any of the two it stays as it was.
    fn change(&self, o: &mut Flat) -> Result<()> {
        let (offset, size) = (o.size("offset")?, o.size("size")?);
        if o.is_empty() && (offset, size) != (None, None) {
            self.use_part(offset.unwrap_or(0), size)?;
        }
        Ok(())
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        let first = self.offset() + at;
        let (stretch, mut found) = self.file.stretch(first, len)?;
        let data = stretch == Stretch::Data;
        if data {
            // A sector that has any data is data, also where the file ends inside of it.
            found = ((first + found).next_multiple_of(512) - first).min(len);
        }
        let len = found;
        Ok(Status { len, allocated: true, data, zero: !data, compressed: false, at: Some(self.offset() + at) })
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }
}
