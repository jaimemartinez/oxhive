// Spec: docs/engine-specs/JOBS.md, section 6
//! The bitmaps of an open disk, by their names. [`Noted`] stands before a disk for as long as it is open, so whoever writes in it, whichever way, is written down in each of them.

use super::bitmap::{Bits, Track};
use crate::again::Again;
use crate::bytes::Bytes;
use crate::error::code::{EBUSY, EINVAL};
use crate::file::Access;
use crate::nbd::Dirty;
use crate::node::{Fix, Node, Preallocation, Report, Status, Zeros};
use crate::options::Flat;
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};

/// The smallest piece that one may speak of.
const LEAST: u64 = 512;
/// The most that there may be in a disk: each one costs something in every write.
const MOST: usize = 65535;

pub struct Bitmap {
    pub name: String,
    pub track: Track,
    on: AtomicBool,
    /// How many read it from outside.
    lent: AtomicU32,
}

impl Bitmap {
    pub fn is_on(&self) -> bool {
        self.on.load(SeqCst)
    }
    /// Gives how it was.
    pub fn turn(&self, on: bool) -> bool {
        self.on.swap(on, SeqCst)
    }
    pub fn is_busy(&self) -> bool {
        self.lent.load(SeqCst) > 0 || self.track.is_busy()
    }
    /// It cannot go nor change meanwhile, except by what is written.
    pub fn lend(self: &Arc<Self>) -> Lent {
        self.lent.fetch_add(1, SeqCst);
        Lent(self.clone())
    }
}

/// One that somebody reads.
pub struct Lent(Arc<Bitmap>);
impl Drop for Lent {
    fn drop(&mut self) {
        self.0.lent.fetch_sub(1, SeqCst);
    }
}
impl Dirty for Lent {
    fn stretch(&self, at: u64, len: u64) -> Result<(bool, u64)> {
        Ok(self.0.track.stretch(at, len))
    }
}

#[derive(Default)]
pub struct Notes {
    all: Mutex<Vec<Arc<Bitmap>>>,
    /// Without any there is nothing to look at.
    any: AtomicBool,
}

impl Notes {
    fn lock(&self) -> MutexGuard<'_, Vec<Arc<Bitmap>>> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn all(&self) -> Vec<Arc<Bitmap>> {
        self.lock().clone()
    }
    pub fn find(&self, name: &str) -> Option<Arc<Bitmap>> {
        self.lock().iter().find(|b| b.name == name).cloned()
    }
    /// `len`: of the disk. What goes straight to the file from now on has to come this way: who calls has seen to it.
    pub fn add(&self, name: &str, len: u64, unit: u64, on: bool) -> Result<()> {
        if !unit.is_power_of_two() || unit < LEAST {
            return Err(Error::new(EINVAL, format!("the granularity has to be a power of 2, and {LEAST} at least")));
        }
        self.put(Arc::new(Bitmap { name: name.into(), track: Track::new(Bits::new(len, unit)?), on: AtomicBool::new(on), lent: AtomicU32::new(0) }))
    }
    /// One that was here already, too.
    pub fn put(&self, one: Arc<Bitmap>) -> Result<()> {
        let mut all = self.lock();
        if all.iter().any(|b| b.name == one.name) {
            return Err(Error::new(EINVAL, format!("there is a bitmap '{}' already", one.name)));
        }
        if all.len() >= MOST {
            return Err(Error::new(EINVAL, "there are too many bitmaps"));
        }
        all.push(one);
        self.any.store(true, SeqCst);
        Ok(())
    }
    pub fn take(&self, name: &str) -> Option<Arc<Bitmap>> {
        let mut all = self.lock();
        let at = all.iter().position(|b| b.name == name)?;
        let one = all.remove(at);
        self.any.store(!all.is_empty(), SeqCst);
        Some(one)
    }
    pub fn is_empty(&self) -> bool {
        !self.any.load(SeqCst)
    }
    fn mark(&self, at: u64, len: u64) {
        if !self.is_empty() {
            self.lock().iter().filter(|b| b.is_on()).for_each(|b| b.track.mark(at, len));
        }
    }
}

pub struct Noted {
    disk: Arc<dyn Node>,
    notes: Notes,
}

impl Noted {
    pub fn over(disk: Arc<dyn Node>) -> Arc<dyn Node> {
        Arc::new(Self { disk, notes: Notes::default() })
    }
    /// Also when it failed: something may have been written. And after it, so that what ends once somebody has begun to look is seen.
    fn marked<R>(&self, at: u64, len: u64, write: impl FnOnce() -> R) -> R {
        let done = write();
        self.notes.mark(at, len);
        done
    }
}

impl Node for Noted {
    fn format(&self) -> &'static str {
        self.disk.format()
    }
    fn len(&self) -> u64 {
        self.disk.len()
    }
    fn writable(&self) -> bool {
        self.disk.writable()
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.disk.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write(at, from))
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write_compressed(at, from))
    }
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write_through(at, from))
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.marked(at, len, || self.disk.zero(at, len, how))
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.marked(at, len, || self.disk.discard(at, len))
    }
    fn flush(&self) -> Result<()> {
        self.disk.flush()
    }
    fn close(&self) -> Result<()> {
        self.disk.close()
    }
    /// The bitmaps go with it, and what is new in the disk is new for them.
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        let all = self.notes.all();
        if let Some(b) = all.iter().find(|b| b.is_busy()) {
            return Err(Error::new(EBUSY, format!("the bitmap '{}' is in use", b.name)));
        }
        let room: Vec<_> = all.iter().map(|b| b.track.room(len)).collect::<Result<_>>()?;
        self.disk.resize(len, preallocation)?;
        all.iter().zip(room).for_each(|(b, room)| b.track.grow(room));
        Ok(())
    }
    fn reopen(&self, how: Access) -> Result<()> {
        self.disk.reopen(how)
    }
    fn change(&self, o: &mut Flat) -> Result<()> {
        self.disk.change(o)
    }
    fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.disk.read_state(at, into)
    }
    fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
        self.disk.write_state(at, from)
    }
    fn state_at(&self) -> Option<u64> {
        self.disk.state_at()
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.disk.status(at, len)
    }
    fn backing(&self) -> Option<Arc<dyn Node>> {
        self.disk.backing()
    }
    fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
        self.disk.set_behind(backing)
    }
    fn set_backing(&self, name: Option<&str>, format: Option<&str>) -> Result<()> {
        self.disk.set_backing(name, format)
    }
    fn empty(&self) -> Result<()> {
        self.marked(0, self.len(), || self.disk.empty())
    }
    fn check(&self, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report> {
        self.disk.check(fix, say)
    }
    fn again(&self) -> Again {
        self.disk.again()
    }
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        self.disk.below()
    }
    fn several(&self) -> Vec<(String, Arc<dyn Node>)> {
        self.disk.several()
    }
    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.disk.debug()
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        self.disk.file()
    }
    /// The bitmaps stay here: whoever moves the machine sends them.
    fn let_go(&self, how: crate::door::Leave) -> Result<()> {
        self.disk.let_go(how)
    }
    fn pass(&self) -> Option<crate::door::Pass> {
        self.disk.pass()
    }
    #[cfg(target_os = "linux")]
    fn goes_straight(&self) -> bool {
        self.disk.goes_straight()
    }
    /// What is only read is not written down, and with no bitmap there is nowhere to do it.
    #[cfg(target_os = "linux")]
    fn straight(&self, at: u64, len: u64, write: bool) -> crate::node::Way {
        if write && !self.notes.is_empty() { crate::node::Way::Usual } else { self.disk.straight(at, len, write) }
    }
    /// With a bitmap nobody may go around this.
    #[cfg(target_os = "linux")]
    fn plain(&self) -> Option<crate::node::Plain> {
        if self.notes.is_empty() { self.disk.plain() } else { None }
    }
    fn cluster_size(&self) -> Option<u64> {
        self.disk.cluster_size()
    }
    fn qcow2(&self) -> Option<&crate::qcow2::Image> {
        self.disk.qcow2()
    }
    fn luks(&self) -> Option<&crate::crypto::Luks> {
        self.disk.luks()
    }
    fn shield(&self) -> Option<&Arc<super::Shield>> {
        self.disk.shield()
    }
    fn notes(&self) -> Option<&Notes> {
        Some(&self.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::raw::Raw;

    #[test]
    fn whoever_writes_is_written_down() {
        let n = Noted::over(Arc::new(Raw::new(Arc::new(Memory::from_vec(&[1; 8192])), true).unwrap()));
        let notes = n.notes().unwrap();
        n.write(0, &[2; 512]).unwrap();
        notes.add("a", 8192, 512, true).unwrap();
        notes.add("off", 8192, 1024, false).unwrap();
        assert!(notes.add("a", 8192, 512, true).is_err() && notes.add("b", 8192, 256, true).is_err() && notes.add("b", 8192, 1000, true).is_err());
        n.write(1000, &[2; 100]).unwrap();
        n.zero(4096, 512, Zeros { unmap: false, fast: false }).unwrap();
        let a = notes.find("a").unwrap();
        assert_eq!(a.track.now().runs().collect::<Vec<_>>(), [(512, 1024), (4096, 512)]);
        assert!(notes.find("off").unwrap().track.now().is_empty());
        // What a reader outside sees, and that it holds it.
        let lent = a.lend();
        assert_eq!([lent.stretch(0, 8192).unwrap(), lent.stretch(512, 7680).unwrap(), lent.stretch(600, 10).unwrap()], [(false, 512), (true, 1024), (true, 10)]);
        assert!(a.is_busy());
        drop(lent);
        assert!(!a.is_busy());
        // What an order did and undid, with somebody writing meanwhile.
        let before = a.track.remember().unwrap();
        a.track.clear();
        n.write(7680, &[3; 512]).unwrap();
        assert_eq!(a.track.now().count(), 512);
        a.track.back(before);
        assert_eq!(a.track.now().runs().collect::<Vec<_>>(), [(512, 1024), (4096, 512), (7680, 512)]);
        notes.take("a").unwrap();
        notes.take("off").unwrap();
        assert!(notes.is_empty() && notes.take("a").is_none());
    }

    #[test]
    fn they_grow_with_the_disk() {
        let t = Track::new(Bits::new(1000, 512).unwrap());
        t.mark(0, 1);
        t.grow(t.room(3000).unwrap());
        assert_eq!(t.now().runs().collect::<Vec<_>>(), [(0, 3000)]);
        t.grow(t.room(512).unwrap());
        t.grow(t.room(600).unwrap());
        assert_eq!((t.now().len(), t.now().count()), (600, 1024));
    }
}
