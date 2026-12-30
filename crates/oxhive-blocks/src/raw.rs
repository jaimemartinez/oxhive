// From: block/raw-format.c
// Copyright (C) 2010-2016 Red Hat, Inc.
// Copyright (C) 2010, Blue Swirl
// Copyright (C) 2009, Anthony Liguori
// Author: Laszlo Ersek
// The whole notices are in NOTICES.md.
//! A disk whose bytes are those of its file.

use crate::bytes::Bytes;
use crate::error::code::*;
use crate::file::Access;
use crate::again::Again;
use crate::node::{Node, Preallocation, Status, Zeros};
#[cfg(target_os = "linux")]
use crate::node::{Straight, Way};
use crate::options::{Flat, Object};
use crate::{Error, Result};
use crate::door::{Door, Leave};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

pub struct Raw {
    file: Arc<dyn Bytes>,
    writable: AtomicBool,
    door: Arc<Door>,
    size: AtomicU64,
    /// Where the disk begins in the file.
    offset: AtomicU64,
    /// Its size was given, so it does not change.
    fixed: AtomicBool,
    guessed: bool,
    /// The driver, when it is the file itself that is the disk.
    kind: &'static str,
    /// The options that say which part of the file it is.
    own: Object,
}

impl Raw {
    pub fn new(file: Arc<dyn Bytes>, writable: bool) -> Result<Self> {
        let size = file.len()?.checked_next_multiple_of(512).ok_or(Error::code(EFBIG))?;
        Ok(Self { file, writable: AtomicBool::new(writable), door: Arc::default(), size: AtomicU64::new(size), offset: AtomicU64::new(0), fixed: AtomicBool::new(false), guessed: false, kind: "raw", own: Object::new() })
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

    /// The file itself, by the name of its driver.
    pub(crate) fn kind(mut self, kind: &'static str) -> Self {
        self.kind = kind;
        self
    }

    pub(crate) fn with_options(mut self, own: Object) -> Self {
        self.own = own;
        self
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

    /// Where that is in the file. What is after a part of given size is of somebody else.
    fn place(&self, at: u64, len: u64, code: i32) -> Result<u64> {
        if self.fixed.load(Acquire) && at.checked_add(len).is_none_or(|end| end > self.len()) {
            return Err(Error::code(code));
        }
        self.offset().checked_add(at).ok_or(Error::code(EINVAL))
    }

    /// All that was written is on the drive.
    fn keep(&self) -> Result<()> {
        if !self.writable() {
            return Ok(());
        }
        self.file.event("flush_to_os")?;
        self.file.event("flush_to_disk")?;
        self.file.sync()
    }

    fn may_write(&self) -> Result<()> {
        if self.writable() { Ok(()) } else { Err(Error::code(EPERM)) }
    }
}

impl Node for Raw {
    fn format(&self) -> &'static str {
        self.kind
    }
    fn again(&self) -> Again {
        let file = self.file.again();
        if self.kind == "raw" { Again::of_format("raw", self.own.clone(), &file) } else { file }
    }
    fn cluster_size(&self) -> Option<u64> {
        self.file.node().and_then(|n| n.cluster_size())
    }
    fn state_at(&self) -> Option<u64> {
        self.file.node().and_then(|n| n.state_at())
    }

    fn len(&self) -> u64 {
        self.size.load(Acquire)
    }

    fn writable(&self) -> bool {
        self.writable.load(Acquire)
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.file.event("read_aio")?;
        self.file.read(self.place(at, into.len() as u64, EINVAL)?, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write()?;
        if self.guessed && at < 512 && !from.is_empty() {
            self.may_begin_with(at, from)?;
        }
        self.file.event("write_aio")?;
        self.file.write(self.place(at, from.len() as u64, ENOSPC)?, from)
    }

    fn pass(&self) -> Option<crate::door::Pass> {
        self.door.pass()
    }
    #[cfg(target_os = "linux")]
    fn goes_straight(&self) -> bool {
        self.file.keeps_nothing() || self.file.descriptor().is_some_and(|d| d.1 > 1)
    }

    #[cfg(target_os = "linux")]
    fn straight(&self, at: u64, len: u64, write: bool) -> Way {
        let usual = write && (self.guessed || !self.writable());
        if usual || at.checked_add(len).is_none_or(|end| end > self.len()) || !self.door.try_begin(1) {
            return Way::Usual;
        }
        if self.file.keeps_nothing() {
            self.door.end(1);
            return if write { Way::Nothing } else { Way::Zeros };
        }
        Straight::begin(&self.file, &self.door, None, self.offset() + at, write)
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write()?;
        self.file.zero(self.place(at, len, ENOSPC)?, len, how)
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write()?;
        self.file.discard(self.place(at, len, ENOSPC)?, len)
    }

    fn flush(&self) -> Result<()> {
        let _in = self.door.enter()?;
        self.keep()
    }

    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        let _in = self.door.enter()?;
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

    fn let_go(&self, how: Leave) -> Result<()> {
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        if matches!(how, Leave::Wait(_)) {
            self.keep()?;
        }
        self.file.let_go(how)
    }

    fn reopen(&self, how: Access) -> Result<()> {
        let _in = self.door.enter()?;
        if !how.write {
            self.keep()?;
        }
        self.file.reopen(how, false)?;
        self.writable.store(how.write, Release);
        Ok(())
    }

    /// Another part of the file. Nobody reads or writes meanwhile. Without any of the two it stays as it was.
    fn change(&self, o: &mut Flat) -> Result<()> {
        let _in = self.door.enter()?;
        let (offset, size) = (o.size("offset")?, o.size("size")?);
        if o.is_empty() && (offset, size) != (None, None) {
            self.use_part(offset.unwrap_or(0), size)?;
        }
        Ok(())
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        let _in = self.door.enter()?;
        let first = self.offset() + at;
        let (data, zero, len) = self.file.status(first, len)?;
        Ok(Status { len, allocated: data || zero, data, zero, compressed: false, at: Some(self.offset() + at) })
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }

    #[cfg(target_os = "linux")]
    fn plain(&self) -> Option<crate::node::Plain> {
        // The end of the disk may be after that of the file, which reads as zeros by here only.
        let ends = self.file.len().ok()?.checked_sub(self.offset())? >= self.len();
        if self.guessed || !ends { None } else { crate::node::Plain::new(&self.file, &self.door, self.offset(), self.len(), self.writable()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;

    #[test]
    fn nobody_leaves_a_part_of_given_size() {
        let m = Arc::new(Memory::from_vec(&[7; 8192]));
        let raw = Raw::new(m.clone(), true).unwrap().part(1024, Some(2048)).unwrap();
        let how = Zeros { unmap: true, fast: false };
        for (at, len) in [(2048, 512), (1536, 1024), (0, 4096), (u64::MAX - 511, 512)] {
            assert_eq!(raw.write(at, &vec![1; len]).unwrap_err().code, ENOSPC);
            assert_eq!(raw.zero(at, len as u64, how).unwrap_err().code, ENOSPC);
            assert_eq!(raw.discard(at, len as u64).unwrap_err().code, ENOSPC);
            assert!(raw.read(at, &mut vec![0; len]).is_err());
        }
        assert!(m.to_vec() == [7; 8192]);
        raw.write(0, &[1; 2048]).unwrap();
        let v = m.to_vec();
        assert!(v[..1024] == [7; 1024] && v[1024..3072] == [1; 2048] && v[3072..] == [7; 5120]);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_flush_waits_for_what_was_written_by_the_descriptor() {
        use crate::file::{Driver, FileBytes};
        use std::os::unix::fs::FileExt;
        let path = std::env::temp_dir().join(format!("oxhive-plain-{}", std::process::id()));
        std::fs::write(&path, [7; 8192]).unwrap();
        let open = || Arc::new(FileBytes::open_unlocked(path.to_str().unwrap(), Driver::File, Access { write: true, ..Access::default() }).unwrap());
        let file = open();
        let raw = Raw::new(file.clone(), true).unwrap().part(1024, Some(2048)).unwrap();
        let plain = raw.plain().unwrap();
        assert_eq!((plain.at, plain.len, plain.align_offset, plain.writable), (1024, 2048, 1, true));
        raw.flush().unwrap();
        assert!(file.kept());
        let other = std::fs::File::from(plain.fd().unwrap().try_clone_to_owned().unwrap());
        other.write_all_at(&[1; 512], plain.at).unwrap();
        plain.wrote();
        assert!(!file.kept(), "a flush would not ask the drive");
        raw.flush().unwrap();
        assert!(file.kept());
        let mut b = [0; 1024];
        raw.read(0, &mut b).unwrap();
        assert!(b[..512] == [1; 512] && b[512..] == [7; 512]);
        // Nobody goes around what stands between.
        assert!(Raw::new(open(), true).unwrap().guessed().plain().is_none());
        assert!(Raw::new(Arc::new(Memory::from_vec(&[0; 512])), true).unwrap().plain().is_none());
        std::fs::remove_file(path).unwrap();
    }
}
