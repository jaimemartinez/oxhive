// Spec: docs/engine-specs/LUKS.md
//! LUKS as the format of a disk: a header, and after it the disk, encrypted. The header may be in a file of its own.

use super::change::Change;
use super::cipher::{Key, SECTOR};
use super::coder::Coder;
use super::luks::Header;
use super::options::{Wanted, missing};
use super::secret;
use super::slots::{Made, Place, Stop};
use crate::bytes::Bytes;
use crate::door::{Door, Leave};
use crate::error::code::*;
use crate::file::Access;
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::options::Object;
use crate::{Error, Result};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, RwLock};

/// As many zeros as are encrypted at once.
static ZEROS: [u8; 1 << 16] = [0; 1 << 16];

pub struct Luks {
    file: Arc<dyn Bytes>,
    /// The file of the header, if it is another.
    apart: Option<Arc<dyn Bytes>>,
    header: Mutex<Header>,
    /// Where the disk begins in its file.
    payload: u64,
    size: AtomicU64,
    writable: AtomicBool,
    door: Door,
    /// None: it was opened only to look at it.
    coder: Option<Coder>,
    /// Who writes a part of a sector reads and writes it, and nobody else writes meanwhile.
    whole: RwLock<()>,
    /// The name of its secret.
    secret: Option<String>,
}

/// From the key that a password opens, or none if only the header is wanted.
fn key(p: &Place, header: &Header, secret: Option<&str>, prefix: &str, stop: &Stop) -> Result<Key> {
    let password = secret::password(secret.ok_or_else(|| missing(prefix))?)?;
    header.unlock(p, &password, stop)
}

/// The same for a header that is inside of another format.
pub(super) fn inside(file: &dyn Bytes, at: u64, len: u64, secret: Option<&str>, stop: &Stop) -> Result<Key> {
    let p = Place { file, base: at, len };
    if secret.is_none() {
        return Err(missing("encrypt."));
    }
    key(&p, &p.header(false)?, secret, "encrypt.", stop)
}

impl Luks {
    /// `apart`: the file of the header, if it is not at the beginning of `file`. `data`: no, if only the header will be looked at, for which no secret is
    /// needed. `stop`: to leave the work of the password.
    pub fn open(file: Arc<dyn Bytes>, apart: Option<Arc<dyn Bytes>>, secret: Option<&str>, data: bool, write: bool, stop: &Stop) -> Result<Self> {
        if data && secret.is_none() {
            return Err(missing(""));
        }
        let place = Place { file: apart.as_deref().unwrap_or(&*file), base: 0, len: u64::MAX };
        let header = place.header(apart.is_some())?;
        let payload = if apart.is_some() { 0 } else { header.payload_at() };
        let coder = if data { Some(Coder::new(Arc::new(key(&place, &header, secret, "", stop)?))) } else { None };
        let size = file.len()?.saturating_sub(payload) / SECTOR as u64 * SECTOR as u64;
        Ok(Self { file, apart, payload, size: size.into(), writable: write.into(), door: Door::default(), coder, header: Mutex::new(header), whole: RwLock::new(()), secret: secret.map(String::from) })
    }

    pub fn header(&self) -> Header {
        self.header.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The options without which it would not open again.
    pub fn asked(&self) -> Object {
        let Some(secret) = &self.secret else { return Object::new() };
        let all = Object::new().with("key-secret", secret.as_str());
        match &self.apart {
            Some(header) => all.with("header", header.again().options),
            None => all,
        }
    }

    /// The file of the header, if it is another.
    pub fn apart(&self) -> Option<&dyn Bytes> {
        self.apart.as_deref()
    }

    /// Another password, or one less.
    pub fn change_keys(&self, change: &Change, force: bool, stop: &Stop) -> Result<()> {
        let _in = self.door.enter()?;
        let key = self.may_write()?.key();
        let mut header = self.header.lock().unwrap_or_else(|e| e.into_inner());
        let len = if self.apart.is_some() { u64::MAX } else { self.payload };
        change.apply(&mut header, &Place { file: self.apart.as_deref().unwrap_or(&*self.file), base: 0, len }, key, force, stop)
    }

    #[cfg(test)]
    pub(super) fn coder_of_test(&self) -> &Coder {
        self.coder.as_ref().unwrap()
    }

    fn coder(&self) -> Result<&Coder> {
        self.coder.as_ref().ok_or(Error::code(EIO))
    }

    fn may_write(&self) -> Result<&Coder> {
        if self.writable() { self.coder() } else { Err(Error::code(EPERM)) }
    }

    // Those that are in already ask here, and not of the disk.

    fn get(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.coder()?.read(&*self.file, self.payload + at, at, into)
    }

    fn put_any(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write()?;
        if at.is_multiple_of(SECTOR as u64) && from.len().is_multiple_of(SECTOR) {
            let _others = self.whole.read().unwrap_or_else(|e| e.into_inner());
            return self.put(at, &[from]);
        }
        let _alone = self.whole.write().unwrap_or_else(|e| e.into_inner());
        widened(at, from, &mut |at, b| self.get(at, b), &mut |at, all| self.put(at, all))
    }

    fn keep(&self) -> Result<()> {
        if self.writable() { self.file.sync() } else { Ok(()) }
    }

    /// `all` together make whole sectors. Whoever calls holds `whole`.
    fn put(&self, at: u64, all: &[&[u8]]) -> Result<()> {
        self.may_write()?.write(&*self.file, self.payload + at, at, all)
    }
}

impl fmt::Debug for Luks {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Luks")
    }
}

impl Node for Luks {
    fn format(&self) -> &'static str {
        "luks"
    }

    fn again(&self) -> crate::again::Again {
        crate::again::Again::of_format("luks", self.asked(), &self.file.again())
    }

    fn len(&self) -> u64 {
        self.size.load(Acquire)
    }

    fn writable(&self) -> bool {
        self.writable.load(Acquire)
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.get(at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.put_any(at, from)
    }

    /// There is no other way to say zeros here: what is not written reads as noise.
    fn zero(&self, mut at: u64, mut len: u64, how: Zeros) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write()?;
        if how.fast {
            return Err(Error::code(ENOTSUP));
        }
        while len > 0 {
            // Up to a whole sector first, so that the rest goes in large pieces.
            let part = (at % SECTOR as u64) as usize;
            let most = if part == 0 { 16 * ZEROS.len() } else { SECTOR - part };
            let mut n = (len.min(most as u64)) as usize;
            if part == 0 && n > SECTOR {
                n -= n % SECTOR;
            }
            if part == 0 && n.is_multiple_of(SECTOR) {
                let all: Vec<&[u8]> = (0..n).step_by(ZEROS.len()).map(|i| &ZEROS[..(n - i).min(ZEROS.len())]).collect();
                let _others = self.whole.read().unwrap_or_else(|e| e.into_inner());
                self.put(at, &all)?;
            } else {
                self.put_any(at, &ZEROS[..n])?;
            }
            at += n as u64;
            len -= n as u64;
        }
        Ok(())
    }

    /// Nothing: what the drive let go would read as noise, and who has the drive would know what is in use.
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write().map(drop)
    }

    fn flush(&self) -> Result<()> {
        let _in = self.door.enter()?;
        self.keep()
    }

    /// What is new reads as noise, and not as zeros.
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        let _in = self.door.enter()?;
        self.may_write()?;
        let _alone = self.whole.write().unwrap_or_else(|e| e.into_inner());
        let end = end(self.payload, len)?;
        room(&*self.file, end, preallocation)?;
        self.size.store(len / SECTOR as u64 * SECTOR as u64, Release);
        Ok(())
    }

    fn change(&self, _o: &mut crate::options::Flat) -> Result<()> {
        self.door.enter().map(drop)
    }

    fn reopen(&self, how: Access) -> Result<()> {
        let _in = self.door.enter()?;
        if how.write && self.coder.is_none() {
            return Err(Error::code(EPERM));
        }
        if !how.write {
            self.keep()?;
        }
        self.file.reopen(how, false)?;
        self.writable.store(how.write, Release);
        Ok(())
    }

    fn status(&self, _at: u64, len: u64) -> Result<Status> {
        let _in = self.door.enter()?;
        Ok(Status { len, allocated: true, data: true, zero: false, compressed: false, at: None })
    }

    fn let_go(&self, how: Leave) -> Result<()> {
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        if matches!(how, Leave::Wait(_)) {
            self.keep()?;
        }
        self.apart.as_ref().map_or(Ok(()), |h| h.let_go(how)).and(self.file.let_go(how))
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }
    fn other_file(&self) -> Option<&Arc<dyn Bytes>> {
        self.apart.as_ref()
    }

    fn luks(&self) -> Option<&Luks> {
        Some(self)
    }
}

/// All the parts, one after another.
type Put<'a> = &'a mut dyn FnMut(u64, &[&[u8]]) -> Result<()>;
type Get<'a> = &'a mut dyn FnMut(u64, &mut [u8]) -> Result<()>;

/// A write of parts of sectors: reads the ones at both ends, and writes all of them whole. Nobody else writes there meanwhile.
pub(crate) fn widened(at: u64, from: &[u8], read: Get, write: Put) -> Result<()> {
    let small = SECTOR as u64;
    let (first, end) = (at - at % small, at + from.len() as u64);
    let skip = (at - first) as usize;
    let mut head = [0; SECTOR];
    if skip != 0 {
        read(first, &mut head)?;
    }
    if end <= first + small {
        if skip == 0 && from.len() != SECTOR {
            read(first, &mut head)?;
        }
        head[skip..skip + from.len()].copy_from_slice(from);
        return write(first, &[&head]);
    }
    let n = (SECTOR - skip) % SECTOR;
    head[SECTOR - n..].copy_from_slice(&from[..n]);
    let last = (end % small) as usize;
    let mut tail = [0; SECTOR];
    if last != 0 {
        read(end - last as u64, &mut tail)?;
        tail[..last].copy_from_slice(&from[from.len() - last..]);
    }
    let middle = &from[n..from.len() - last];
    let (head, tail): (&[u8], &[u8]) = (if skip != 0 { &head } else { &[] }, if last != 0 { &tail } else { &[] });
    write(first, &[head, middle, tail])
}

fn end(payload: u64, len: u64) -> Result<u64> {
    payload.checked_add(len).filter(|&e| e <= i64::MAX as u64).ok_or(Error::new(EFBIG, "The requested file size is too large"))
}

/// The file has that length from now on.
fn room(file: &dyn Bytes, end: u64, preallocation: Preallocation) -> Result<()> {
    match preallocation {
        Preallocation::Off | Preallocation::Metadata => file.set_len(end),
        mode => {
            let old = file.len()?;
            if end < old {
                return Err(Error::new(ENOTSUP, "Preallocation can only be used for growing"));
            }
            file.reserve(old, end, mode == Preallocation::Full)
        }
    }
}

/// A new disk of `size` bytes in `file`, which is empty. `made` before anything is touched, as it takes long and may fail. The file has its length before the
/// header is there, and all is on the drive when it returns.
pub fn create(file: &dyn Bytes, made: &Made, size: u64, preallocation: Preallocation) -> Result<()> {
    room(file, end(made.before(), size)?, preallocation)?;
    made.write(file, 0)
}

/// Only the header, for a disk whose data is in another file. `file` is empty.
pub fn create_apart(file: &dyn Bytes, made: &Made) -> Result<()> {
    file.set_len(made.before())?;
    made.write(file, 0)
}

/// As much as a file needs for a disk of that size.
pub fn whole_size(wanted: &Wanted, size: u64) -> Result<u64> {
    end(wanted.before(), size)
}
