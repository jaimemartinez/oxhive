// Public: the documentation of mmap(2), and the memory model of Rust
//! The memory of the guest. **The only place of the devices with `unsafe`**, and why each one holds:
//!
//! - It is mapped when `Memory` is made and unmapped when the last one who has it lets go of it, so an address inside of it is good while there is a `Memory` or a `Lent`.
//! - Every access looks first at whether it is whole inside of one part, with sums that cannot go over.
//! - The processors of the guest write in it at the same time, and so may two threads of ours, if the guest gives the same place to two devices. So nobody gets a reference to it, and every access is atomic: a copy goes in
//!   pieces of 1, 2, 4 and 8 bytes, each one as wide as its address lets it, so a number of the guest at a multiple of its size is never seen in halves. There is no order between the pieces of a copy, but there is between
//!   one access and the next one: what was written before is seen by whoever sees what was written after. What is accepted: Rust says nothing yet of two atomic accesses at once of different sizes in the same
//!   place. In the processors that we have they are plain moves, and whoever reads sees some of the bytes of before and some of those of now, as from any other card.
#![allow(unsafe_code)]
use crate::lock;
use crate::words::Refused;
use rustix::mm::{MapFlags, ProtFlags, mmap, mmap_anonymous, munmap};
use rustix::thread::{MembarrierCommand, membarrier};
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering, compiler_fence, fence};

/// A bit for each so many bytes says whether somebody of ours wrote there.
pub(crate) const PAGE: u64 = 4096;

/// What this thread reads of any memory while it is asked to note it: from where, and how much. Only for the trials.
#[cfg(feature = "trials")]
pub(crate) mod notes {
    use std::cell::RefCell;

    thread_local! {
        static READS: RefCell<Option<Vec<(u64, u64)>>> = const { RefCell::new(None) };
    }
    pub fn note(at: u64, len: u64) {
        READS.with_borrow_mut(|r| {
            if let Some(all) = r.as_mut().filter(|_| len > 0) {
                all.push((at, len));
            }
        });
    }
    pub fn reads(call: impl FnOnce()) -> Vec<(u64, u64)> {
        READS.set(Some(Vec::new()));
        call();
        READS.take().unwrap_or_default()
    }
}

/// A part of the memory of a machine, before it is made.
pub struct Part {
    pub start: u64,
    pub len: u64,
    /// The file that it is of, and from where in it; memory without a name if there is none. Nobody may cut it while it is memory: whoever touched what is gone would end the program.
    pub file: Option<(OwnedFd, u64)>,
    /// Devices may not write in it either.
    pub read_only: bool,
}

struct Mapped {
    len: usize,
    base: NonNull<u8>,
    /// Whether what is written is noted, and where. It costs nothing until somebody asks for it.
    noting: AtomicBool,
    notes: OnceLock<Box<[AtomicU64]>>,
    /// In which log it is noted, and whether that one goes on. It may have ended without this part being seen.
    log: Mutex<Option<Arc<AtomicBool>>>,
    /// The file that it is of, by its disk and its number there, or the drive, by its number; and from where in it.
    file: Option<(u64, u64, u64)>,
    #[cfg(feature = "trials")]
    before_mark: Mutex<Option<BeforeMark>>,
}

/// Who is called between a write and its mark, by the thread that writes, with where it began in its part. The mark waits until it returns.
#[cfg(feature = "trials")]
pub type BeforeMark = Arc<dyn Fn(usize) + Send + Sync>;

/// Whoever wrote and did not see yet that it had to be noted has ended writing after this, for whoever reads the memory later.
fn others_wait() -> Result<(), Refused> {
    membarrier(MembarrierCommand::RegisterPrivateExpedited)
        .and_then(|()| membarrier(MembarrierCommand::PrivateExpedited))
        .map_err(|e| Refused::new(format!("the kernel cannot make the other threads wait, and without it a page could be missed: {e}")))
}

#[cfg(feature = "trials")]
thread_local! {
    /// Where this thread has written, by the address where each part begins, while a law wants to know.
    static WRITTEN: std::cell::RefCell<Option<std::collections::BTreeSet<usize>>> = const { std::cell::RefCell::new(None) };
}
/// In which parts this thread writes meanwhile.
#[cfg(feature = "trials")]
pub(crate) fn written_in(does: impl FnOnce()) -> std::collections::BTreeSet<usize> {
    WRITTEN.set(Some(Default::default()));
    does();
    WRITTEN.take().unwrap_or_default()
}

impl Mapped {
    /// Numbers of 64 pages.
    fn words(&self) -> usize {
        (self.len as u64).div_ceil(PAGE).div_ceil(64) as usize
    }
    /// What is written is noted, with nothing at the beginning. `others_wait` goes after.
    fn note_all(&self, log: &Arc<AtomicBool>) {
        let notes = self.notes.get_or_init(|| (0..self.words()).map(|_| AtomicU64::new(0)).collect());
        notes.iter().for_each(|n| n.store(0, Ordering::Relaxed));
        *lock(&self.log) = Some(log.clone());
        self.noting.store(true, Ordering::SeqCst);
    }
    /// Its log, if it goes on.
    fn its_log(&self) -> Option<Arc<AtomicBool>> {
        lock(&self.log).clone().filter(|l| l.load(Ordering::SeqCst) && self.noting.load(Ordering::SeqCst))
    }
    /// After writing, never before: whoever takes the note then finds what was written.
    #[inline]
    fn wrote(&self, from: usize, len: usize) {
        #[cfg(feature = "trials")]
        {
            WRITTEN.with_borrow_mut(|w| w.iter_mut().for_each(|w| _ = w.insert(self.base.as_ptr() as usize)));
            let told = lock(&self.before_mark).clone();
            if let Some(told) = told {
                told(from);
            }
        }
        // The processor may still put this look before the writing. Whoever turns the notes on has every thread wait for its own (`log`), and here only the compiler has to be told.
        compiler_fence(Ordering::SeqCst);
        if self.noting.load(Ordering::Relaxed) && len > 0 {
            self.note(from, len);
        }
    }
    #[cold]
    fn note(&self, from: usize, len: usize) {
        let Some(notes) = self.notes.get() else { return };
        for page in from / PAGE as usize..=(from + (len - 1)) / PAGE as usize {
            if let Some(n) = notes.get(page / 64) {
                n.fetch_or(1 << (page % 64), Ordering::Release);
            }
        }
    }
}

/// Memory that goes together, as it is seen from one place to another.
#[derive(Clone)]
pub(crate) struct Stretch {
    pub start: u64,
    pub len: usize,
    pub read_only: bool,
    part: Arc<Mapped>,
    /// Where in `part` it begins. `from + len` is never more than what the part has.
    from: usize,
}

impl Stretch {
    pub fn last(&self) -> u64 {
        self.start + (self.len - 1) as u64
    }
    /// What there is of it between two addresses, both in it, seen from `start` on.
    pub fn cut(&self, first: u64, last: u64, start: u64, read_only: bool) -> Stretch {
        assert!(self.start <= first && first <= last && last <= self.last());
        Stretch { start, len: (last - first) as usize + 1, read_only: self.read_only || read_only, part: self.part.clone(), from: self.from + (first - self.start) as usize }
    }
    fn goes_on(&self, next: &Stretch) -> bool {
        Arc::ptr_eq(&self.part, &next.part) && self.start + self.len as u64 == next.start && self.from + self.len == next.from && self.read_only == next.read_only
    }
    fn address(&self) -> *mut u8 {
        self.part.base.as_ptr().wrapping_add(self.from)
    }
}
// SAFETY: it is an address and nothing of any thread; all that is done with it goes through atomic accesses.
unsafe impl Send for Mapped {}
// SAFETY: the same.
unsafe impl Sync for Mapped {}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: `base` and `len` are those of the mmap that made it, and whoever could still use it has an Arc of it.
        let _ = unsafe { munmap(self.base.as_ptr().cast(), self.len) };
    }
}

/// What a machine has as memory at one moment. It does not change: another one takes its place, with the parts that stay.
#[derive(Clone, Default)]
pub struct Memory {
    parts: Vec<Stretch>,
}

/// That address is not all of it memory, or may not be written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Beyond;

/// A piece of the memory of the guest that is kept while something outside uses it: the kernel, for a read of a disk. The guest may change it meanwhile.
#[derive(Clone)]
pub struct Lent {
    part: Arc<Mapped>,
    at: usize,
    len: usize,
}

impl Memory {
    pub fn new(parts: Vec<Part>) -> Result<Memory, Refused> {
        let mut memory = Memory::default();
        for p in parts {
            memory.add(p)?;
        }
        Ok(memory)
    }

    pub fn add(&mut self, part: Part) -> Result<(), Refused> {
        let bad = |why: &str| Refused::new(format!("memory of {} bytes at {:#x}: {why}", part.len, part.start));
        let len = usize::try_from(part.len).ok().filter(|l| *l > 0 && *l <= isize::MAX as usize).ok_or_else(|| bad("that is no size"))?;
        let last = part.start.checked_add(part.len - 1).ok_or_else(|| bad("it goes beyond the last address"))?;
        if self.parts.iter().any(|m| part.start <= m.last() && last >= m.start) {
            return Err(bad("there is already some there"));
        }
        if last == u64::MAX {
            return Err(bad("the last address of all is not given"));
        }
        let mut which = None;
        if let Some((file, from)) = &part.file {
            let there = std::fs::File::from(file.try_clone().map_err(|e| bad(&e.to_string()))?).metadata().map_err(|e| bad(&e.to_string()))?;
            if there.is_file() && from.checked_add(part.len).is_none_or(|end| end > there.len()) {
                return Err(bad("its file ends before"));
            }
            // A drive is the same one by any of the names that it has.
            let (disk, number) = if there.file_type().is_block_device() { (u64::MAX, there.rdev()) } else { (there.dev(), there.ino()) };
            which = Some((disk, number, *from));
        }
        let how = ProtFlags::READ | ProtFlags::WRITE;
        // SAFETY: no address is asked for, so nothing that was mapped is replaced.
        let base = match &part.file {
            Some((file, from)) => unsafe { mmap(std::ptr::null_mut(), len, if part.read_only { ProtFlags::READ } else { how }, MapFlags::SHARED, file, *from) },
            None => unsafe { mmap_anonymous(std::ptr::null_mut(), len, how, MapFlags::PRIVATE | MapFlags::NORESERVE) },
        }
        .map_err(|e| bad(&e.to_string()))?;
        let base = NonNull::new(base.cast()).ok_or_else(|| bad("it was given at 0"))?;
        self.parts.push(Stretch { start: part.start, len, read_only: part.read_only, part: Arc::new(Mapped { len, base, noting: AtomicBool::new(false), notes: OnceLock::new(), log: Mutex::default(), file: which, #[cfg(feature = "trials")] before_mark: Mutex::default() }), from: 0 });
        self.parts.sort_by_key(|m| m.start);
        Ok(())
    }

    /// Another one with the same in the same places, that has no file. It takes only the pages where there is something.
    pub fn copied(&self) -> Result<Memory, Refused> {
        let mut to = Memory::default();
        for s in &self.parts {
            to.add(Part { start: s.start, len: s.len as u64, file: None, read_only: false })?;
        }
        let mut page = [0; PAGE as usize];
        for s in &self.parts {
            for at in (0..s.len).step_by(page.len()) {
                let piece = &mut page[..(s.len - at).min(PAGE as usize)];
                let at = s.start + at as u64;
                if self.read(at, piece).is_ok() && piece.iter().any(|b| *b != 0) {
                    to.write(at, piece).map_err(|_| Refused::new("the copy of a memory is not as the first one"))?;
                }
            }
        }
        for s in &mut to.parts {
            s.read_only = self.parts.iter().any(|p| p.start == s.start && p.read_only);
        }
        Ok(to)
    }

    /// The same, where the devices may not write any more. Whoever has the one of before still may.
    pub fn read_only(mut self) -> Memory {
        self.parts.iter_mut().for_each(|s| s.read_only = true);
        self
    }

    /// Where each of its parts begins, as `written_in` says them.
    #[cfg(feature = "trials")]
    pub(crate) fn begins(&self) -> impl Iterator<Item = usize> {
        self.parts.iter().map(|s| s.part.base.as_ptr() as usize)
    }
    pub(crate) fn stretches(&self) -> &[Stretch] {
        &self.parts
    }
    /// From some that are in their order and not one over another.
    pub(crate) fn of(stretches: impl IntoIterator<Item = Stretch>) -> Memory {
        let mut parts: Vec<Stretch> = Vec::new();
        for s in stretches {
            match parts.last_mut() {
                Some(last) if last.goes_on(&s) => last.len += s.len,
                last => {
                    assert!(last.is_none_or(|l| l.last() < s.start));
                    parts.push(s);
                }
            }
        }
        Memory { parts }
    }
    /// All but what is between each two of these addresses, both of them in it.
    pub(crate) fn without(&self, closed: impl Iterator<Item = (u64, u64)>) -> Memory {
        let mut parts = self.parts.clone();
        for (first, last) in closed {
            parts = parts
                .into_iter()
                .flat_map(|s| {
                    let (from, to) = (s.start, s.last());
                    if last < from || to < first {
                        return [Some(s), None];
                    }
                    [(from < first).then(|| s.cut(from, first - 1, from, false)), (last < to).then(|| s.cut(last + 1, to, last + 1, false))]
                })
                .flatten()
                .collect();
        }
        Memory { parts }
    }
    pub(crate) fn same(&self, other: &Memory) -> bool {
        self.parts.len() == other.parts.len()
            && self.parts.iter().zip(&other.parts).all(|(a, b)| Arc::ptr_eq(&a.part, &b.part) && (a.start, a.len, a.from, a.read_only) == (b.start, b.len, b.from, b.read_only))
    }
    /// All that there is, for the kernel: from which address on, the memory, and whether it is only to read.
    pub fn pieces(&self) -> impl Iterator<Item = (u64, Lent, bool)> {
        self.parts.iter().map(|s| (s.start, Lent { part: s.part.clone(), at: s.from, len: s.len }, s.read_only))
    }

    /// Whether some bytes of a file are in two of these that were made apart, and are written by one at least. What is written by one is not noted in the other, so `changed` does not tell all of it.
    /// It does not see that a part of a drive is in the whole of it, nor a file that is in a drive.
    pub fn is_of_a_file_twice<'a>(all: impl IntoIterator<Item = &'a Memory>) -> bool {
        let of_files = all.into_iter().flat_map(|m| &m.parts).filter_map(|s| s.part.file.map(|(disk, number, from)| ((disk, number), from + s.from as u64, s)));
        let of_files: Vec<_> = of_files.collect();
        of_files.iter().enumerate().any(|(n, (file, from, s))| {
            let is_of_both = |at: u64, len: usize| (*from).max(at) < (from + s.len as u64).min(at + len as u64);
            of_files[..n].iter().any(|(other, at, o)| file == other && !Arc::ptr_eq(&s.part, &o.part) && !(s.read_only && o.read_only) && is_of_both(*at, o.len))
        })
    }

    /// Whose it is, and how far from its beginning.
    #[inline]
    fn find(&self, at: u64, len: usize, to_write: bool) -> Result<(&Stretch, usize), Beyond> {
        let part = self.parts[..self.parts.partition_point(|m| m.start <= at)].last().ok_or(Beyond)?;
        let from = usize::try_from(at - part.start).map_err(|_| Beyond)?;
        if from >= part.len || len > part.len - from || (to_write && part.read_only) {
            return Err(Beyond);
        }
        Ok((part, from))
    }

    /// Copies out of the memory. It may go over from one part to the next one. With an error, `out` has nothing to be trusted.
    pub fn read(&self, mut at: u64, mut out: &mut [u8]) -> Result<(), Beyond> {
        #[cfg(feature = "trials")]
        notes::note(at, out.len() as u64);
        while !out.is_empty() {
            let (part, from) = self.find(at, 1, false)?;
            let n = out.len().min(part.len - from);
            let (now, rest) = out.split_at_mut(n);
            // SAFETY: `find` and `n` keep it inside of the part, that lives while `self` does.
            unsafe { copy_out(part.address().add(from), now) };
            out = rest;
            // After the last address of all there is nothing: it does not go round to the first one.
            at = match at.checked_add(n as u64) {
                Some(next) => next,
                None if out.is_empty() => break,
                None => return Err(Beyond),
            };
        }
        Ok(())
    }

    /// Whether all of it is memory, and may be written if that is what is wanted. It may go over from one part to the next one.
    pub fn inside(&self, mut at: u64, mut len: u64, to_write: bool) -> bool {
        while len > 0 {
            let Ok((part, from)) = self.find(at, 1, to_write) else { return false };
            let n = len.min((part.len - from) as u64);
            len -= n;
            match at.checked_add(n) {
                Some(next) => at = next,
                None => return len == 0,
            }
        }
        true
    }

    /// Copies to the memory. If a part of it cannot be written nothing is.
    pub fn write(&self, at: u64, bytes: &[u8]) -> Result<(), Beyond> {
        if at.checked_add((bytes.len() as u64).saturating_sub(1)).is_none() {
            return Err(Beyond);
        }
        // First whether all of it can, then the copy.
        for copy in [false, true] {
            let (mut at, mut left) = (at, bytes);
            while !left.is_empty() {
                let (part, from) = self.find(at, 1, true)?;
                let (now, rest) = left.split_at(left.len().min(part.len - from));
                if copy {
                    // SAFETY: the same as in `read`, and `find` refused what may not be written.
                    unsafe { copy_in(part.address().add(from), now) };
                    part.part.wrote(part.from + from, now.len());
                }
                at = at.wrapping_add(now.len() as u64);
                left = rest;
            }
        }
        Ok(())
    }

    /// From now on it is noted which pages the devices write, with none at the beginning; or it is not any more. What the processors write is known by the kernel.
    pub fn log(&self, on: bool) -> Result<(), Refused> {
        // What was there before ends also for the parts of it that are not seen here.
        for s in &self.parts {
            if let Some(before) = lock(&s.part.log).take() {
                before.store(false, Ordering::SeqCst);
            }
        }
        let log = Arc::new(AtomicBool::new(true));
        for s in &self.parts {
            if on {
                s.part.note_all(&log);
            } else {
                s.part.noting.store(false, Ordering::SeqCst);
            }
        }
        if on { others_wait() } else { Ok(()) }
    }
    /// Notes from here on what is written in the parts that are in no log that goes on, with all of their pages noted already: they came after `log`, or theirs ended.
    fn begin(&self) {
        let mut new: Vec<&Arc<Mapped>> = Vec::new();
        let mut log = None;
        for s in &self.parts {
            match s.part.its_log() {
                Some(its) => log = log.or(Some(its)),
                None if new.iter().any(|p| Arc::ptr_eq(p, &s.part)) => {}
                None => new.push(&s.part),
            }
        }
        if new.is_empty() {
            return;
        }
        let log = log.unwrap_or_else(|| Arc::new(AtomicBool::new(true)));
        for part in &new {
            part.note_all(&log);
            let pages = (part.len as u64).div_ceil(PAGE);
            for (n, word) in (0..).zip(part.notes.get().into_iter().flatten()) {
                word.fetch_or(u64::MAX >> (64 - (pages - n * 64).min(64)), Ordering::Relaxed);
            }
        }
        if others_wait().is_err() {
            // All of them are told the next time too, and none is missed.
            new.iter().for_each(|p| p.noting.store(false, Ordering::SeqCst));
        }
    }
    /// For each word of the notes of a part, the pages that are seen here whole.
    fn seen_whole(&self, part: &Arc<Mapped>) -> Vec<u64> {
        let mut seen = vec![0; part.words()];
        for s in self.parts.iter().filter(|s| Arc::ptr_eq(&s.part, part)) {
            let (first, end) = ((s.from as u64).div_ceil(PAGE), (s.from + s.len) as u64);
            // The last one of the part may be shorter.
            let end = if end == part.len as u64 { end.div_ceil(PAGE) } else { end / PAGE };
            let mut page = first;
            while page < end {
                let now = (64 - page % 64).min(end - page);
                seen[(page / 64) as usize] |= u64::MAX >> (64 - now) << (page % 64);
                page += now;
            }
        }
        seen
    }

    /// The pages of 4 KiB that the devices wrote since the last time, and it forgets them: the address where some of this memory begins, down to its page, and a bit for each page from there on. The
    /// memory is to be read after this. One that is seen in two places is in both. Of a part that is in no log that goes on, all of them the first time, and from then on it is in one. What is not seen here is not forgotten, and waits for whoever sees it; a page
    /// that is seen in half is told each time, as the other half may be of somebody else.
    pub fn changed(&self) -> Vec<(u64, Vec<u64>)> {
        self.begin();
        let mut taken: Vec<(&Arc<Mapped>, Vec<u64>)> = Vec::new();
        for s in &self.parts {
            let Some(notes) = s.part.notes.get().filter(|_| !taken.iter().any(|(p, _)| Arc::ptr_eq(p, &s.part))) else { continue };
            let take = |(n, seen): (&AtomicU64, u64)| if n.load(Ordering::Relaxed) == 0 { 0 } else { n.fetch_and(!seen, Ordering::AcqRel) };
            taken.push((&s.part, notes.iter().zip(self.seen_whole(&s.part)).map(take).collect()));
        }
        let mut out = Vec::new();
        for s in &self.parts {
            let first = s.start / PAGE;
            let mut bits = vec![0u64; ((s.last() / PAGE - first) / 64 + 1) as usize];
            let words = taken.iter().find(|(p, _)| Arc::ptr_eq(p, &s.part)).map_or(&[][..], |(_, w)| &w[..]);
            let (from, to) = (s.from as u64, (s.from + s.len) as u64);
            for (n, word) in words.iter().enumerate().filter(|(_, w)| **w != 0) {
                for bit in (0..64).filter(|b| word >> b & 1 == 1) {
                    let page = (n as u64 * 64 + bit) * PAGE;
                    let (a, b) = (page.max(from), (page + PAGE).min(to));
                    if a < b {
                        // It may be over two of those that are seen, if they do not begin together.
                        for p in (s.start + (a - from)) / PAGE..=(s.start + (b - 1 - from)) / PAGE {
                            bits[((p - first) / 64) as usize] |= 1 << ((p - first) % 64);
                        }
                    }
                }
            }
            out.push((s.start / PAGE * PAGE, bits));
        }
        out
    }

    /// Brings a piece of a file to the memory. A file that ends before is an error, and then some of it may have been written.
    pub fn read_from(&self, file: BorrowedFd<'_>, from: u64, at: u64, len: u64) -> io::Result<()> {
        // By a buffer: the library reads only to where nobody else writes, and the guest may be writing there.
        let mut buffer = vec![0; len.min(1 << 18) as usize];
        let mut done = 0;
        while done < len {
            let now = buffer.len().min(usize::try_from(len - done).unwrap_or(usize::MAX));
            let n = match rustix::io::pread(file, &mut buffer[..now], from.saturating_add(done)) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => n,
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            };
            let to = at.checked_add(done).ok_or(io::ErrorKind::InvalidInput)?;
            self.write(to, &buffer[..n]).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("there is no memory for it at {to:#x}")))?;
            done += n as u64;
        }
        Ok(())
    }

    /// A piece of one part, for whoever goes on using it after the call.
    pub fn lend(&self, at: u64, len: usize, to_write: bool) -> Result<Lent, Beyond> {
        let (part, at) = self.find(at, len, to_write)?;
        Ok(Lent { part: part.part.clone(), at: part.from + at, len })
    }
    /// As `lend`, also if it goes over from one part to the next one: one for each part that it touches, after those that `out` has. With an error `out` stays as it was.
    pub fn lend_all(&self, mut at: u64, mut len: u64, to_write: bool, out: &mut Vec<Lent>) -> Result<(), Beyond> {
        if !self.inside(at, len, to_write) {
            return Err(Beyond);
        }
        while len > 0 {
            let (part, from) = self.find(at, 1, to_write)?;
            let n = len.min((part.len - from) as u64);
            out.push(Lent { part: part.part.clone(), at: part.from + from, len: n as usize });
            len -= n;
            at = at.wrapping_add(n);
        }
        Ok(())
    }
}

#[cfg(feature = "trials")]
impl Memory {
    /// Only for the tests: from now on this one is called between each write here and its mark, or nobody is.
    pub fn before_mark(&self, told: Option<BeforeMark>) {
        self.parts.iter().for_each(|s| *lock(&s.part.before_mark) = told.clone());
    }
}

impl Memory {
    /// What was lent to whoever writes by its address, as the kernel does for a read of a disk, comes back: all of it may have changed, and it is noted so (`Memory::log`). Once for each batch of ends, after the last byte is written and before the guest is told; also of what ended badly, as a part of it may be written. It takes no lock and does not wait.
    ///
    /// Until it is called nobody knows of those writes: whoever stops a machine to copy its memory waits first for all that is lent.
    pub fn take_back(lent: &[Lent]) {
        for l in lent {
            l.part.wrote(l.at, l.len);
        }
    }
}

impl Lent {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Whoever wrote in it by its address says it when it has ended, so that it is noted (`Memory::log`): from where in it, and how much.
    pub fn wrote(&self, from: usize, len: usize) {
        let from = from.min(self.len);
        self.part.wrote(self.at + from, len.min(self.len - from));
    }
    /// For the kernel. It is good while this `Lent` lives, for `len` bytes, and the guest writes there when it wants.
    pub fn address(&self) -> *mut u8 {
        self.part.base.as_ptr().wrapping_add(self.at)
    }
}

macro_rules! ordered {
    ($($load:ident $store:ident $t:ident $atomic:ident)*) => {
        /// Whole and in order against the processors of the guest: what was written before a `store` is seen by whoever sees it. The address has to be a multiple of the size.
        impl Memory { $(
            pub fn $load(&self, at: u64) -> Result<$t, Beyond> {
                #[cfg(feature = "trials")]
                notes::note(at, size_of::<$t>() as u64);
                let (part, from) = self.find(at, size_of::<$t>(), false)?;
                let p = part.address().wrapping_add(from).cast::<$t>();
                if !p.is_aligned() {
                    return Err(Beyond);
                }
                // SAFETY: inside of the part, aligned, and only touched with atomic accesses by us. It may be a page that is only to read, where nothing but a relaxed load is allowed.
                let value = unsafe { $atomic::from_ptr(p) }.load(Ordering::Relaxed);
                fence(Ordering::Acquire);
                Ok($t::from_le(value))
            }
            pub fn $store(&self, at: u64, value: $t) -> Result<(), Beyond> {
                let (part, from) = self.find(at, size_of::<$t>(), true)?;
                let p = part.address().wrapping_add(from).cast::<$t>();
                if !p.is_aligned() {
                    return Err(Beyond);
                }
                // SAFETY: the same.
                unsafe { $atomic::from_ptr(p) }.store(value.to_le(), Ordering::Release);
                part.part.wrote(part.from + from, size_of::<$t>());
                Ok(())
            }
        )* }
    };
}
ordered!(load_u8 store_u8 u8 AtomicU8 load_u16 store_u16 u16 AtomicU16 load_u32 store_u32 u32 AtomicU32 load_u64 store_u64 u64 AtomicU64);

impl Memory {
    /// Sets these bits of a byte, whole against whoever changes others of it at the same time, and says what it had.
    pub fn or_u8(&self, at: u64, bits: u8) -> Result<u8, Beyond> {
        let (part, from) = self.find(at, 1, true)?;
        // SAFETY: inside of the part, and only touched with atomic accesses by us.
        let before = unsafe { AtomicU8::from_ptr(part.address().add(from)) }.fetch_or(bits, Ordering::AcqRel);
        part.part.wrote(part.from + from, 1);
        Ok(before)
    }
}

/// The widest of 4, 2 and 1 bytes that can go at once.
#[inline]
fn few(at: *const u8, left: usize) -> usize {
    match at.addr() {
        a if left >= 4 && a.is_multiple_of(4) => 4,
        a if left >= 2 && a.is_multiple_of(2) => 2,
        _ => 1,
    }
}

/// What is read after it was not read before it.
///
/// # Safety
/// `from` is good for reading as many bytes as `out` has.
unsafe fn copy_out(from: *const u8, out: &mut [u8]) {
    let (first, rest) = out.split_at_mut(from.align_offset(8).min(out.len()));
    let (words, last) = rest.as_chunks_mut::<8>();
    // SAFETY: `p` goes over the bytes that the caller answers for, one piece after another, also in the two below.
    let mut p = unsafe { few_out(from.cast_mut(), first) };
    for w in words {
        // SAFETY: as above; `p` is a multiple of 8. By a relaxed load, as pages that cannot be written want.
        *w = unsafe { AtomicU64::from_ptr(p.cast()) }.load(Ordering::Relaxed).to_ne_bytes();
        p = p.wrapping_add(8);
    }
    // SAFETY: as above.
    unsafe { few_out(p, last) };
    fence(Ordering::Acquire);
}
/// Where it ends.
///
/// # Safety
/// As `copy_out`.
#[inline]
unsafe fn few_out(mut p: *mut u8, mut out: &mut [u8]) -> *mut u8 {
    while !out.is_empty() {
        let n = few(p, out.len());
        let (now, rest) = out.split_at_mut(n);
        // SAFETY: there are `n` bytes, and `p` is a multiple of `n`. By relaxed loads, as above.
        unsafe {
            match n {
                4 => now.copy_from_slice(&AtomicU32::from_ptr(p.cast()).load(Ordering::Relaxed).to_ne_bytes()),
                2 => now.copy_from_slice(&AtomicU16::from_ptr(p.cast()).load(Ordering::Relaxed).to_ne_bytes()),
                _ => now[0] = AtomicU8::from_ptr(p).load(Ordering::Relaxed),
            }
        }
        (p, out) = (p.wrapping_add(n), rest);
    }
    p
}

/// Whoever sees something of it sees what was written before it.
///
/// # Safety
/// `to` is good for writing as many bytes as `bytes` has.
unsafe fn copy_in(to: *mut u8, bytes: &[u8]) {
    fence(Ordering::Release);
    let (first, rest) = bytes.split_at(to.align_offset(8).min(bytes.len()));
    let (words, last) = rest.as_chunks::<8>();
    // SAFETY: `p` goes over the bytes that the caller answers for, one piece after another, also in the two below.
    let mut p = unsafe { few_in(to, first) };
    for w in words {
        // SAFETY: as above; `p` is a multiple of 8.
        unsafe { AtomicU64::from_ptr(p.cast()) }.store(u64::from_ne_bytes(*w), Ordering::Relaxed);
        p = p.wrapping_add(8);
    }
    // SAFETY: as above.
    unsafe { few_in(p, last) };
}
/// Where it ends.
///
/// # Safety
/// As `copy_in`.
#[inline]
unsafe fn few_in(mut p: *mut u8, mut bytes: &[u8]) -> *mut u8 {
    while !bytes.is_empty() {
        let (now, rest) = bytes.split_at(few(p, bytes.len()));
        // SAFETY: there are as many bytes as `now` has, and `p` is a multiple of that.
        unsafe {
            match *now {
                [a, b, c, d] => AtomicU32::from_ptr(p.cast()).store(u32::from_ne_bytes([a, b, c, d]), Ordering::Relaxed),
                [a, b] => AtomicU16::from_ptr(p.cast()).store(u16::from_ne_bytes([a, b]), Ordering::Relaxed),
                _ => AtomicU8::from_ptr(p).store(now[0], Ordering::Relaxed),
            }
        }
        (p, bytes) = (p.wrapping_add(now.len()), rest);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(start: u64, len: u64, read_only: bool) -> Part {
        Part { start, len, file: None, read_only }
    }

    #[test]
    fn it_never_goes_out() {
        let m = Memory::new(vec![part(0x1000, 0x1000, false), part(0x2000, 0x1000, false), part(0x4000, 0x1000, true)]).unwrap();
        let bytes: Vec<u8> = (0..61).collect();
        for at in [0x1000, 0x1003, 0x1fe1, 0x1fff, 0x2000, 0x3000 - 61] {
            m.write(at, &bytes).unwrap();
            let mut back = [0; 61];
            m.read(at, &mut back).unwrap();
            assert_eq!(back, *bytes);
        }
        m.write(0x2ff0, &[7; 16]).unwrap();
        for at in [0, 0xfff, 0x2ff8, 0x3000, 0x3fff, 0x4000, 0x5000, u64::MAX, u64::MAX - 8] {
            assert_eq!(m.write(at, &bytes), Err(Beyond), "{at:#x}");
        }
        let mut back = [0; 16];
        m.read(0x2ff0, &mut back).unwrap();
        assert_eq!(back, [7; 16], "what could not be written whole was not begun");
        assert!(m.read(0x4000, &mut back).is_ok() && m.read(0x4ff8, &mut back).is_err() && m.read(u64::MAX, &mut back).is_err());
        assert!(m.load_u16(0x1001).is_err() && m.load_u64(0x2ffc).is_err() && m.store_u8(0x4000, 1).is_err());
        m.store_u32(0x1010, 0x0102_0304).unwrap();
        assert_eq!((m.load_u8(0x1010), m.load_u16(0x1012), m.load_u32(0x1010)), (Ok(4), Ok(0x0102), Ok(0x0102_0304)));
        assert!(m.lend(0x1ff0, 17, true).is_err() && m.lend(0x4000, 1, true).is_err() && m.lend(0x4000, 0x1000, false).is_ok());
    }

    /// What a guest gives, on each door: the last that fits, one more, one that begins inside and ends outside, the highest that there is, and nothing.
    #[test]
    fn what_a_guest_gives_is_measured_first() {
        let all = Memory::new(vec![part(0, 0x3000, false)]).unwrap();
        // As the window of a card shows it, up to the last address of all; and there is some at the first ones, for whoever goes round.
        let top = 0u64.wrapping_sub(0x1000);
        let m = Memory::of([all.parts[0].cut(0, 0xfff, 0, false), all.parts[0].cut(0x1000, 0x1fff, top, false)]);
        let mut cases = Vec::new();
        for len in [1u64, 2, 4, 8, 16, 0x1000] {
            cases.extend([(0x1000 - len, len, true), (0x1001 - len, len, false), (0xfff, len, len == 1), (top - 1, len, false), (top, len, true)]);
            cases.extend([(len.wrapping_neg(), len, true), (u64::MAX, len, len == 1), (u64::MAX - 1, len, len <= 2)]);
        }
        for (at, len, good) in cases {
            all.write(0, &[0x11; 0x3000]).unwrap();
            let what = vec![0x22; len as usize];
            let mut back = vec![0; len as usize];
            let mut lent = Vec::new();
            let doors = [m.inside(at, len, true), m.lend(at, len as usize, true).is_ok(), m.lend_all(at, len, true, &mut lent).is_ok(), m.read(at, &mut back).is_ok(), m.write(at, &what).is_ok()];
            assert_eq!((doors, lent.len()), ([good; 5], usize::from(good)), "{len:#x} at {at:#x}");
            let whole = match len {
                _ if at % len != 0 => None,
                1 => Some(m.store_u8(at, 0x22)),
                2 => Some(m.store_u16(at, 0x2222)),
                4 => Some(m.store_u32(at, 0x2222_2222)),
                8 => Some(m.store_u64(at, 0x2222_2222_2222_2222)),
                _ => None,
            };
            assert!(whole.is_none_or(|w| w.is_ok() == good), "{len:#x} at {at:#x}");
            let mut now = vec![0; 0x3000];
            all.read(0, &mut now).unwrap();
            assert_eq!(now.iter().filter(|b| **b == 0x22).count() as u64, if good { len } else { 0 }, "{len:#x} at {at:#x}: nothing by halves, nor beside");
        }
        for at in [0, 0x1000, top, u64::MAX] {
            assert!(m.inside(at, 0, true) && m.read(at, &mut []).is_ok() && m.write(at, &[]).is_ok(), "nothing, at {at:#x}");
        }
        assert!(!m.inside(1, u64::MAX, false) && !m.inside(u64::MAX, u64::MAX, false) && m.lend(u64::MAX, usize::MAX, false).is_err() && m.lend(1, usize::MAX, false).is_err());
    }

    #[test]
    fn no_bit_is_lost_between_several() {
        let m = Memory::new(vec![part(0, 0x2000, false), part(0x2000, 0x1000, true)]).unwrap();
        m.log(true).unwrap();
        for round in 0..200 {
            m.store_u8(0x1003, 0).unwrap();
            let all = std::sync::Barrier::new(8);
            std::thread::scope(|s| {
                for bit in 0..8 {
                    let (m, all) = (&m, &all);
                    s.spawn(move || {
                        all.wait();
                        assert_eq!(m.or_u8(0x1003, 1 << bit).unwrap() >> bit & 1, 0);
                    });
                }
            });
            assert_eq!(m.load_u8(0x1003), Ok(0xff), "round {round}");
        }
        m.changed();
        assert_eq!((m.or_u8(0x1003, 1), m.changed()[0].1[0]), (Ok(0xff), 0b10), "it is marked, also when nothing changes");
        assert!(m.or_u8(0x2000, 1).is_err() && m.or_u8(0x3000, 1).is_err() && m.or_u8(u64::MAX, 1).is_err());
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for bad in [vec![part(0, 0, false)], vec![part(u64::MAX - 1, 4096, false)], vec![part(0, 8192, false), part(4096, 4096, false)], vec![part(0, u64::MAX, false)]] {
            assert!(Memory::new(bad).is_err());
        }
    }

    #[test]
    fn the_pages_that_were_written() {
        let m = Memory::new(vec![part(0, 0x100000, false), part(0x200000, 0x3000, false)]).unwrap();
        m.write(0, &[1]).unwrap();
        m.log(true).unwrap();
        assert!(m.changed().iter().all(|(_, b)| b.iter().all(|w| *w == 0)), "what was before is not told");
        m.write(0x1fff, &[1, 2]).unwrap();
        m.store_u8(0xfffff, 1).unwrap();
        m.store_u64(0x201008, 1).unwrap();
        let lent = m.lend(0x40000, 0x3000, true).unwrap();
        lent.wrote(0x1000, 1);
        lent.wrote(0x9000, 1);
        // The same memory, seen half a page before.
        let other = Memory::of([m.parts[0].cut(0x1000, 0x2fff, 0x800, false)]);
        assert_eq!(other.changed(), [(0, vec![0b111])]);
        assert_eq!(m.changed(), [(0, vec![0, 1 << 1, 0, 1 << 63]), (0x200000, vec![0b010])], "what the other one saw is told once, and it forgot nothing else");
        assert!(m.changed().iter().all(|(_, b)| b.iter().all(|w| *w == 0)));
        // Seen in half, it stays for whoever sees the other half.
        m.store_u8(0x3001, 1).unwrap();
        let half = Memory::of([m.parts[0].cut(0x3000, 0x37ff, 0, false)]);
        assert_eq!((half.changed(), half.changed()), (vec![(0, vec![1])], vec![(0, vec![1])]));
        assert_eq!(m.changed()[0].1[0], 1 << 3);
        m.store_u8(0xfffff, 1).unwrap();
        lent.wrote(0x1000, 1);
        assert_eq!(m.changed()[0].1, [0, 1 << 1, 0, 1 << 63]);
        m.log(false).unwrap();
        m.write(0, &[1]).unwrap();
        // Nobody notes anything now, so whoever asks is told all of it.
        assert_eq!(m.changed()[0].1, [u64::MAX; 4]);
        m.log(false).unwrap();
        assert!(!m.parts[0].part.noting.load(Ordering::SeqCst));
    }

    /// One that was not seen when its log ended, or when another one began, has notes that nobody can trust.
    #[test]
    fn a_part_of_a_log_that_ended_is_told_whole() {
        let both = Memory::new(vec![part(0, 0x2000, false), part(0x10000, 0x3000, false)]).unwrap();
        let seen = Memory::of([both.parts[0].clone()]);
        for ended in [true, false] {
            both.log(true).unwrap();
            if ended {
                seen.log(false).unwrap();
            }
            seen.log(true).unwrap();
            both.write(0x11000, &[1]).unwrap();
            assert_eq!(both.changed(), [(0, vec![0]), (0x10000, vec![0b111])], "all of the second one, as nobody knows");
            both.write(0x12000, &[1]).unwrap();
            both.write(0x1000, &[1]).unwrap();
            assert_eq!(both.changed(), [(0, vec![0b10]), (0x10000, vec![0b100])]);
            both.log(false).unwrap();
        }
        // All that is seen now is of a log that ended.
        let hidden = Memory::of([both.parts[1].clone()]);
        assert_eq!((hidden.changed(), hidden.changed()), (vec![(0x10000, vec![0b111])], vec![(0x10000, vec![0])]));
        both.log(false).unwrap();
    }

    /// Every length from every place, against a copy by bytes.
    #[test]
    fn a_copy_is_the_same_wherever_it_begins() {
        let m = Memory::new(vec![part(0, 0x1000, false)]).unwrap();
        let all: Vec<u8> = (1..=40).collect();
        for from in 0..9 {
            for len in 0..=all.len() {
                m.write(0, &[0; 64]).unwrap();
                m.write(from as u64, &all[..len]).unwrap();
                let (mut has, mut same) = (vec![0; 64], vec![0; 64]);
                m.read(0, &mut has).unwrap();
                same[from..from + len].copy_from_slice(&all[..len]);
                assert_eq!(has, same, "{len} from {from}");
                let mut back = vec![0; len];
                m.read(from as u64, &mut back).unwrap();
                assert_eq!(back, all[..len], "{len} from {from}");
            }
        }
    }

    #[test]
    fn what_was_lent_comes_back_written() {
        let m = Memory::new(vec![part(0, 0x100000, false), part(0x100000, 0x3000, false)]).unwrap();
        m.log(true).unwrap();
        let mut lent = Vec::new();
        // Three pieces, one of them over the edge of two parts, and one of no bytes.
        m.lend_all(0x1ff0, 0x20, true, &mut lent).unwrap();
        m.lend_all(0xff000, 0x2000, true, &mut lent).unwrap();
        lent.push(m.lend(0x50000, 0, true).unwrap());
        assert_eq!(lent.len(), 4);
        // SAFETY: inside of what is lent, and nobody else touches this memory.
        unsafe { lent[2].address().write_bytes(7, lent[2].len()) };
        assert!(m.changed().iter().all(|(_, b)| b.iter().all(|w| *w == 0)), "nobody knows of it before it comes back");
        Memory::take_back(&lent);
        assert_eq!(m.changed(), [(0, vec![0b110, 0, 0, 1 << 63]), (0x100000, vec![1])]);
        // It outlives the memory of the machine: what is written late goes to memory that is still there.
        let last = lent.swap_remove(2);
        drop((m, lent));
        // SAFETY: the same, and `last` keeps it.
        unsafe { last.address().write_bytes(9, last.len()) };
        Memory::take_back(&[last]);
    }

    #[test]
    fn a_part_that_comes_later_is_noted_too() {
        let mut m = Memory::new(vec![part(0, 0x2000, false)]).unwrap();
        m.log(true).unwrap();
        m.add(part(0x10000, 0x3000, false)).unwrap();
        // Half of it is seen in another place too.
        m = Memory::of(m.parts.iter().cloned().chain([m.parts[1].cut(0x10000, 0x10fff, 0x20000, false)]));
        m.write(0x10000, &[1]).unwrap();
        assert_eq!(m.changed(), [(0, vec![0]), (0x10000, vec![0b111]), (0x20000, vec![1])], "all of it, as nobody knows");
        m.write(0x11000, &[1]).unwrap();
        m.write(0x1000, &[1]).unwrap();
        assert_eq!(m.changed(), [(0, vec![0b10]), (0x10000, vec![0b10]), (0x20000, vec![0])]);
        // One that was in an earlier log, that ended.
        let before = Memory::new(vec![part(0x50000, 0x1000, false)]).unwrap();
        before.log(true).unwrap();
        before.log(false).unwrap();
        m = Memory::of(m.parts.iter().chain(&before.parts).cloned());
        before.write(0x50000, &[1]).unwrap();
        assert_eq!(m.changed()[3], (0x50000, vec![1]));
        before.write(0x50000, &[2]).unwrap();
        assert_eq!(m.changed()[3], (0x50000, vec![1]));
        assert_eq!(m.changed()[3], (0x50000, vec![0]));
    }

    #[test]
    fn what_is_lent_over_two_parts() {
        let m = Memory::new(vec![part(0, 0x1000, false), part(0x1000, 0x1000, false), part(0x2000, 0x1000, true)]).unwrap();
        assert!(m.inside(0xfff, 0x2001, false) && !m.inside(0xfff, 0x1002, true) && m.inside(0xfff, 0x1001, true));
        assert!(!m.inside(0x2fff, 2, false) && m.inside(0x9000, 0, true) && !m.inside(u64::MAX, u64::MAX, false));
        let mut lent = Vec::new();
        m.lend_all(0xff0, 0x20, true, &mut lent).unwrap();
        assert_eq!(m.lend_all(0x1ff0, 0x20, true, &mut lent), Err(Beyond));
        assert_eq!(lent.iter().map(Lent::len).collect::<Vec<_>>(), [0x10, 0x10]);
        m.log(true).unwrap();
        lent[1].wrote(0, 1);
        assert_eq!(m.changed().iter().map(|c| c.1[0]).collect::<Vec<_>>(), [0, 1, 0]);
    }

    #[test]
    fn a_file_comes_to_the_memory() {
        use std::os::fd::AsFd;
        let path = std::env::temp_dir().join(format!("oxhive-engine-base-{}", std::process::id()));
        let bytes: Vec<u8> = (0..600_000u32).map(|n| (n / 7) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        for (from, len, good) in [(0, 0x92000, true), (0x90000, 0x2000, true), (0x90000, 0x3000, false), (0, 0x93000, false), (!0xfff, 0x1000, false)] {
            let made = Memory::new(vec![Part { start: 0, len, file: Some((file.try_clone().unwrap().into(), from)), read_only: true }]);
            assert_eq!(made.is_ok(), good, "{len:#x} from {from:#x} of a file of 600000 bytes");
        }
        let m = Memory::new(vec![part(0x1000, 0x100000, false)]).unwrap();
        m.read_from(file.as_fd(), 10, 0x1234, 599_990).unwrap();
        let mut back = vec![0; 599_990];
        m.read(0x1234, &mut back).unwrap();
        assert!(back == bytes[10..]);
        assert_eq!(m.read_from(file.as_fd(), 10, 0x1234, 599_991).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(m.read_from(file.as_fd(), 0, 0x100fff, 5).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_file_that_is_there_twice_is_found() {
        let new = |name: &str| {
            let path = std::env::temp_dir().join(format!("oxhive-engine-base-{name}-{}", std::process::id()));
            let file = std::fs::File::options().read(true).write(true).create_new(true).open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            file.set_len(0x4000).unwrap();
            file
        };
        let (one, other) = (new("twice"), new("once"));
        let of = |file: &std::fs::File, from: u64, read_only: bool| Memory::new(vec![Part { start: 0x7000, len: 0x2000, file: Some((file.try_clone().unwrap().into(), from)), read_only }]).unwrap();
        let first = of(&one, 0, false);
        for (what, second) in [(true, of(&one, 0, false)), (true, of(&one, 0x1000, true)), (false, of(&one, 0x2000, false)), (false, of(&other, 0, false)), (false, first.clone()), (false, Memory::new(vec![part(0, 0x2000, false)]).unwrap())] {
            assert_eq!(Memory::is_of_a_file_twice([&first, &second]), what);
            assert_eq!(Memory::is_of_a_file_twice([&second, &first]), what);
        }
        assert!(!Memory::is_of_a_file_twice([&of(&one, 0, true), &of(&one, 0, true)]), "nobody writes there");
        // Only what is seen counts.
        let half = Memory::of([of(&one, 0x1000, false).parts[0].cut(0x8000, 0x8fff, 0, false)]);
        assert!(!Memory::is_of_a_file_twice([&first, &half]));
    }

    /// Two names of the same drive, and then one of another. Only root can make them: `OXHIVE_DRIVES` says where they are.
    #[test]
    fn a_drive_with_two_names_is_one() {
        let Some(names) = std::env::var_os("OXHIVE_DRIVES") else {
            eprintln!("left out: OXHIVE_DRIVES does not say three drives");
            return;
        };
        let all: Vec<_> = std::env::split_paths(&names)
            .map(|p| Memory::new(vec![Part { start: 0, len: 0x2000, file: Some((std::fs::File::options().read(true).write(true).open(p).unwrap().into(), 0)), read_only: false }]).unwrap())
            .collect();
        let [one, again, other] = &all[..] else { panic!("three, with : between them") };
        assert!(Memory::is_of_a_file_twice([one, again]));
        assert!(!Memory::is_of_a_file_twice([one, other]));
    }

    #[test]
    fn a_copy_is_another_one() {
        let m = Memory::new(vec![part(0x1000, 0x3000, false), part(0x8000, 0x800, false)]).unwrap();
        m.write(0x2fff, &[1, 2]).unwrap();
        m.write(0x87ff, &[3]).unwrap();
        let other = m.copied().unwrap();
        m.write(0x2fff, &[9, 9]).unwrap();
        assert_eq!([0x2fff, 0x3000, 0x87ff, 0x1000].map(|at| other.load_u8(at).unwrap()), [1, 2, 3, 0]);
        assert!(other.load_u8(0x4000).is_err() && other.load_u8(0x8800).is_err());
        let closed = Memory::new(vec![part(0, 0x1000, true)]).unwrap().copied().unwrap();
        assert!(closed.load_u8(0).is_ok() && closed.store_u8(0, 1).is_err());
    }

    #[test]
    fn what_is_lent_outlives_the_memory() {
        let m = Memory::new(vec![part(0, 4096, false)]).unwrap();
        m.write(8, &[9]).unwrap();
        let lent = m.lend(8, 1, false).unwrap();
        drop(m);
        // SAFETY: `lent` lives.
        assert_eq!(unsafe { lent.address().read_volatile() }, 9);
    }
}
