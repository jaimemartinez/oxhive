// Own
//! `preallocate`: makes the file longer than what is asked for, so that the writes that come next find their room made. What is left over is cut off when nobody
//! writes any more. Written from docs/engine-specs/preallocate.md, which says what is seen of the one of QEMU.

use crate::again::Again;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::debug::Debug;
use crate::door::Leave;
use crate::error::code::ENOTSUP;
use crate::error::{strerror, warn};
use crate::file::Access;
use crate::options::{Flat, Object};
use crate::{Error, Result};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard};

/// The real end of a file that is not written.
const NOBODY: u64 = u64::MAX;
const MOST_SIZE: u64 = 1 << 40;
const MOST_ALIGN: u64 = 1 << 30;

/// How much more is asked for each time, and what the length is then a multiple of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub size: u64,
    pub align: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self { size: 128 << 20, align: 1 << 20 }
    }
}

struct State {
    how: Settings,
    /// How long the file is, as far as is known. It may be longer.
    whole: u64,
    /// The file is not made longer before its real end is there: the last time it could not be.
    next: u64,
}

pub struct Ahead {
    file: Arc<dyn Bytes>,
    /// What was asked for by name.
    own: Mutex<Object>,
    /// Where what was written ends, or [`NOBODY`]. It is only changed with `state` held, and before the write goes down: so nothing that is under way is cut off.
    end: AtomicU64,
    /// From here to the end of the file nobody has written anything but zeros. It goes up before the write goes down.
    zeros: AtomicU64,
    state: Mutex<State>,
}

/// What the options ask for, those that were given and the whole.
fn asked(o: &mut Flat) -> Result<(Object, Settings)> {
    let (size, align) = (o.size("prealloc-size")?, o.size("prealloc-align")?);
    let mut own = Object::new();
    for (key, value) in [("prealloc-align", align), ("prealloc-size", size)] {
        if let Some(v) = value {
            own.set(key, v.into());
        }
    }
    let default = Settings::default();
    Ok((own, Settings { size: size.unwrap_or(default.size), align: align.unwrap_or(default.align) }))
}

impl Ahead {
    /// `file` is of this one alone, if it is written.
    pub fn new(file: Arc<dyn Bytes>, o: &mut Flat, write: bool) -> Result<Self> {
        let (own, how) = asked(o)?;
        let this = Self { file, own: Mutex::new(own), end: AtomicU64::new(NOBODY), zeros: AtomicU64::new(NOBODY), state: Mutex::new(State { how, whole: 0, next: 0 }) };
        this.may_be(how)?;
        if write {
            this.begin()?;
        }
        Ok(this)
    }

    fn may_be(&self, how: Settings) -> Result<()> {
        let block = self.block();
        if !how.align.is_multiple_of(512) {
            Err(Error::invalid("prealloc-align parameter of preallocate filter is not aligned to 512"))
        } else if !how.align.is_multiple_of(block) {
            Err(Error::invalid(format!("prealloc-align parameter of preallocate filter is not aligned to underlying node request alignment ({block})")))
        } else if how.align > MOST_ALIGN || how.size > MOST_SIZE {
            Err(Error::invalid("prealloc-align can be 1 GiB at most, and prealloc-size 1 TiB"))
        } else {
            Ok(())
        }
    }

    /// The same options when the disk is opened again: they are used from the next time on. What was given before has to be given again.
    pub fn reopen(&self, o: &mut Flat) -> Result<()> {
        let (new, how) = asked(o)?;
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = ["prealloc-align", "prealloc-size"].into_iter().find(|k| own.get(k).is_some() && new.get(k).is_none()) {
            return Err(Error::invalid(format!("Option '{key}' cannot be reset to its default value")));
        }
        self.change(how)?;
        *own = new;
        Ok(())
    }

    /// Other settings, from the next time on.
    pub fn change(&self, how: Settings) -> Result<()> {
        self.may_be(how)?;
        let mut s = self.lock();
        (s.how, s.next) = (how, 0);
        Ok(())
    }

    /// What the file wants its requests to be a multiple of.
    fn block(&self) -> u64 {
        #[cfg(target_os = "linux")]
        if let Some((_, block, _)) = self.file.descriptor() {
            return u64::from(block.max(1));
        }
        1
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(&self) -> Result<()> {
        let mut s = self.lock();
        if self.end.load(Acquire) == NOBODY {
            self.now_at(&mut s, self.file.len()?);
        }
        Ok(())
    }

    /// The file ends there, and so does what was written.
    fn now_at(&self, s: &mut State, len: u64) {
        (s.whole, s.next) = (len, 0);
        self.zeros.store(len, Release);
        self.end.store(len, Release);
    }

    /// Before something is written that ends at `to`.
    fn reach(&self, to: u64) {
        if to <= self.end.load(Acquire) {
            return;
        }
        let mut s = self.lock();
        if to <= self.end.load(Acquire) {
            return;
        }
        self.end.store(to, Release);
        if to <= s.whole || to < s.next {
            return;
        }
        // Where it could not be made longer, the writes did it.
        s.whole = s.whole.max(self.file.len().unwrap_or(s.whole));
        if to <= s.whole {
            return;
        }
        let block = self.block();
        let from = s.whole.next_multiple_of(block);
        let align = if s.how.align == 0 { block } else { s.how.align };
        let until = to.max(from).checked_add(s.how.size).and_then(|n| n.checked_next_multiple_of(align)).filter(|&n| n <= i64::MAX as u64 && n > from);
        let Some(until) = until else { return };
        match self.file.zero(from, until - from, Zeros { unmap: false, fast: true }) {
            Ok(()) => s.whole = until,
            // It has no quick way, and will not have one later.
            Err(e) if e.code == ENOTSUP => s.next = NOBODY,
            // There may be no room for so much. What was asked for may fit all the same, and if not it is the write that says so.
            Err(_) => s.next = until,
        }
    }

    /// What nobody wrote is cut off.
    fn cut(&self, s: &mut State) -> Result<()> {
        let end = self.end.load(Acquire);
        if end == NOBODY {
            return Ok(());
        }
        if self.file.len()? > end {
            self.file.set_len(end)?;
        }
        s.whole = end;
        self.zeros.store(end, Release);
        Ok(())
    }

    /// The same, where all that can come of an error is a file that is too long.
    fn cut_or_say(&self) {
        if let Err(e) = self.cut(&mut self.lock()) {
            let name = self.file.name();
            warn(format!("preallocate: the room that was left over in '{name}' could not be given back, so the file is longer than needed: {}", strerror(e.code)));
        }
    }

    /// Data that is going to be written.
    fn before(&self, at: u64, len: u64) {
        if let Some(to) = at.checked_add(len).filter(|_| len > 0) {
            self.zeros.fetch_max(to, AcqRel);
            self.reach(to);
        }
    }
}

const DROP: &str = "preallocate-filter: failed to drop write-zero preallocation: ";

impl Drop for Ahead {
    fn drop(&mut self) {
        self.cut_or_say();
    }
}

impl Bytes for Ahead {
    /// What nobody wrote is not told of.
    fn len(&self) -> Result<u64> {
        match self.end.load(Acquire) {
            NOBODY => self.file.len(),
            end => Ok(end),
        }
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.file.read(at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.before(at, from.len() as u64);
        self.file.write(at, from)
    }

    fn write_all(&self, at: u64, from: &[&[u8]]) -> Result<()> {
        self.before(at, from.iter().map(|p| p.len() as u64).sum());
        self.file.write_all(at, from)
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        if let Some(to) = at.checked_add(len).filter(|_| len > 0) {
            self.reach(to);
            // They are zeros already, and in the file.
            if !how.unmap && at >= self.zeros.load(Acquire) && to <= self.lock().whole {
                return Ok(());
            }
        }
        self.file.zero(at, len, how)
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.file.discard(at, len)
    }

    fn set_len(&self, len: u64) -> Result<()> {
        let mut s = self.lock();
        let end = self.end.load(Acquire);
        if len > end {
            self.cut(&mut s).map_err(|e| e.before(DROP))?;
        }
        self.file.set_len(len)?;
        if end != NOBODY {
            self.now_at(&mut s, len);
        }
        Ok(())
    }

    fn reserve(&self, from: u64, len: u64, written: bool) -> Result<()> {
        let mut s = self.lock();
        let end = self.end.load(Acquire);
        if end == NOBODY {
            return self.file.reserve(from, len, written);
        }
        if written && len > end {
            self.cut(&mut s).map_err(|e| e.before(DROP))?;
        }
        if written || from < end || len > s.whole {
            self.file.reserve(from, len, written)?;
        }
        if len > s.whole {
            self.now_at(&mut s, len);
        } else if len > end {
            // Room that was there already is now of the one that asked for it.
            self.end.store(len, Release);
        }
        Ok(())
    }

    fn sync(&self) -> Result<()> {
        self.file.sync()
    }

    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        let end = self.end.load(Acquire);
        if at >= end { Ok((Stretch::Hole, len)) } else { self.file.stretch(at, len.min(end - at)) }
    }

    fn status(&self, at: u64, len: u64) -> Result<(bool, bool, u64)> {
        let end = self.end.load(Acquire);
        if at >= end { Ok((false, true, len)) } else { self.file.status(at, len.min(end - at)) }
    }

    fn stored(&self) -> Option<u64> {
        self.file.stored()
    }

    fn name(&self) -> &str {
        self.file.name()
    }

    fn protocol(&self) -> &'static str {
        self.file.protocol()
    }

    fn again(&self) -> Again {
        Again::of_filter("preallocate", self.own.lock().unwrap_or_else(|e| e.into_inner()).clone(), &self.file.again())
    }

    fn alone(&self, yes: bool) -> Result<()> {
        self.file.alone(yes)
    }
    fn locks_reach(&self) -> Option<bool> {
        self.file.locks_reach()
    }
    fn lost(&self) -> bool {
        self.file.lost()
    }

    /// The cut goes first, so that if it cannot be made all is as it was.
    fn reopen(&self, how: Access, _tables: bool) -> Result<()> {
        if !how.write {
            self.cut(&mut self.lock()).map_err(|e| e.before("Failed to drop preallocation: "))?;
        }
        self.file.reopen(how, true)?;
        if how.write {
            return self.begin();
        }
        self.end.store(NOBODY, Release);
        Ok(())
    }

    fn let_go(&self, how: Leave) -> Result<()> {
        match how {
            Leave::Wait(_) => self.cut_or_say(),
            Leave::Go => self.end.store(NOBODY, Release),
            Leave::Shut(_) | Leave::Back => {}
        }
        self.file.let_go(how)
    }

    fn debug(&self) -> Option<&Debug> {
        self.file.debug()
    }

    fn event(&self, what: &'static str) -> Result<()> {
        self.file.event(what)
    }

    fn ahead(&self) -> Option<&Ahead> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;

    const M: u64 = 1 << 20;

    fn over(file: &Arc<Memory>, options: &[(&str, &str)]) -> Result<Ahead> {
        let mut o = Flat::new();
        options.iter().for_each(|(k, v)| o.set(k, *v));
        Ahead::new(file.clone(), &mut o, true)
    }

    #[test]
    fn the_file_is_ahead_of_what_is_told() {
        let m = Arc::new(Memory::new());
        let a = over(&m, &[]).unwrap();
        let both = || (a.len().unwrap(), m.len().unwrap());
        a.write(0, &[1; 4096]).unwrap();
        assert_eq!(both(), (4096, 129 * M));
        a.zero(4096, 129 * M - 4096, Zeros::default()).unwrap();
        assert_eq!(both(), (129 * M, 129 * M));
        a.write(129 * M, &[2; 4096]).unwrap();
        assert_eq!(both(), (129 * M + 4096, 258 * M));
        assert_eq!(a.stretch(129 * M, 8192).unwrap().1, 4096);
        assert_eq!(a.stretch(130 * M, 8192).unwrap(), (Stretch::Hole, 8192));
        drop(a);
        assert_eq!(m.len().unwrap(), 129 * M + 4096);
    }

    #[test]
    fn zeros_over_what_was_written_are_written() {
        let m = Arc::new(Memory::new());
        let a = over(&m, &[("prealloc-size", "1M")]).unwrap();
        // The end is moved by zeros, and then somebody writes before it.
        a.zero(0, 65536, Zeros::default()).unwrap();
        a.write(4096, &[1; 4096]).unwrap();
        a.zero(4096, 4096, Zeros::default()).unwrap();
        a.write(65536, &[1; 512]).unwrap();
        a.zero(65536, 512, Zeros { unmap: false, fast: true }).unwrap();
        assert!(m.to_vec().iter().all(|&b| b == 0));
    }

    #[test]
    fn other_sizes() {
        for (len, written) in [(M, None), (3 * M, None), (3 * M, Some(false)), (3 * M, Some(true)), (20 * M, None), (20 * M, Some(false)), (20 * M, Some(true))] {
            let m = Arc::new(Memory::new());
            let a = over(&m, &[("prealloc-size", "8M")]).unwrap();
            a.write(0, &[1; 2 << 20]).unwrap();
            match written {
                None => a.set_len(len).unwrap(),
                Some(written) => a.reserve(2 * M, len, written).unwrap(),
            }
            assert_eq!(a.len().unwrap(), len);
            // What is left over stays only if part of it was what was asked for.
            assert_eq!(m.len().unwrap(), if written == Some(false) && len < 10 * M { 10 * M } else { len }, "{len} {written:?}");
            drop(a);
            let v = m.to_vec();
            let data = len.min(2 * M) as usize;
            assert!(v.len() as u64 == len && v[..data].iter().all(|&b| b == 1) && v[data..].iter().all(|&b| b == 0), "{len} {written:?}");
        }
    }

    #[test]
    fn settings() {
        let m = Arc::new(Memory::new());
        assert_eq!(over(&m, &[("prealloc-align", "513")]).err().unwrap().message(), "prealloc-align parameter of preallocate filter is not aligned to 512");
        assert!(over(&m, &[("prealloc-align", "2G")]).is_err() && over(&m, &[("prealloc-size", "2T")]).is_err());
        let a = over(&m, &[]).unwrap();
        a.change(Settings { size: 20 * M, align: 5 * M }).unwrap();
        a.write(0, &[1; 1 << 20]).unwrap();
        assert_eq!((a.len().unwrap(), m.len().unwrap()), (M, 25 * M));
    }

    #[test]
    fn what_was_given_is_given_again() {
        let options = |all: &[(&str, &str)]| {
            let mut o = Flat::new();
            all.iter().for_each(|(k, v)| o.set(k, *v));
            o
        };
        let a = over(&Arc::new(Memory::new()), &[("prealloc-size", "8M")]).unwrap();
        let e = a.reopen(&mut options(&[("prealloc-align", "1M")])).unwrap_err();
        assert_eq!(e.to_string(), "Option 'prealloc-size' cannot be reset to its default value");
        assert!(a.reopen(&mut options(&[("prealloc-size", "8M"), ("prealloc-align", "100")])).is_err());
        // Nothing of those two was kept.
        a.reopen(&mut options(&[("prealloc-size", "20M")])).unwrap();
        a.reopen(&mut options(&[("prealloc-size", "20M"), ("prealloc-align", "5M")])).unwrap();
        assert!(a.reopen(&mut options(&[("prealloc-size", "20M")])).is_err());
    }

    /// Many at once that pass the end, while the size changes.
    #[test]
    fn nothing_that_was_written_is_cut_off() {
        const ALL: u64 = 800;
        let m = Arc::new(Memory::new());
        let a = over(&m, &[("prealloc-size", "64K"), ("prealloc-align", "4K")]).unwrap();
        std::thread::scope(|s| {
            for t in 0..4u64 {
                let a = &a;
                s.spawn(move || (0..ALL / 4).for_each(|i| a.write((i * 4 + t) * 4096, &[t as u8 + 1; 4096]).unwrap()));
            }
            s.spawn(|| (0..50).for_each(|_| a.set_len(ALL * 4096).unwrap()));
        });
        drop(a);
        let v = m.to_vec();
        assert_eq!(v.len() as u64, ALL * 4096);
        assert!(v.chunks(4096).enumerate().all(|(i, c)| c.iter().all(|&b| b == i as u8 % 4 + 1)));
    }
}
