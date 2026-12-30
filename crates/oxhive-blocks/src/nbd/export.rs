// Spec: docs/engine-specs/NBD.md
//! A disk that is served, the same for all its connections.

use super::proto::{self, ALLOCATION, BITMAP, DEPTH, MAX_DATA, STATE_HOLE, STATE_ZERO, can};
use crate::error::code;
use crate::node::{Node, Zeros, status_above};
use crate::{Error, Result};
use std::sync::atomic::{AtomicU64};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

/// Which parts of a disk have changed.
pub trait Dirty: Send + Sync {
    /// Whether what is at `at` is dirty, and for how long, at least 1 and at most `len`.
    fn stretch(&self, at: u64, len: u64) -> Result<(bool, u64)>;
}

/// How a disk is served. `new` gives what a server does if nobody says anything.
pub struct Setup {
    pub name: String,
    pub description: String,
    pub node: Arc<dyn Node>,
    pub writable: bool,
    /// Where it begins in the disk.
    pub offset: u64,
    /// The least that a request should have, a power of 2.
    pub align: u32,
    /// What is no longer wanted is given back.
    pub discard: bool,
    /// Every write is on the drive before it is answered.
    pub through: bool,
    pub depth: bool,
    pub bitmaps: Vec<(String, Arc<dyn Dirty>)>,
}

impl Setup {
    pub fn new(name: impl Into<String>, node: Arc<dyn Node>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            writable: node.writable(),
            node,
            offset: 0,
            align: 1,
            discard: true,
            through: false,
            depth: false,
            bitmaps: Vec::new(),
        }
    }
}

pub struct Export {
    how: Setup,
    size: u64,
    flusher: Flusher,
    /// Requests answered, for whoever watches.
    pub served: AtomicU64,
}

/// A stretch and its flags.
pub type Extent = (u64, u32);

impl Export {
    pub fn new(how: Setup) -> Result<Self> {
        for (what, text) in [("name", &how.name), ("description", &how.description)] {
            if text.len() > proto::MAX_TEXT {
                return Err(Error::invalid(format!("export {what} '{text}' too long")));
            }
        }
        let len = how.node.len();
        if how.offset > len {
            return Err(Error::invalid(format!("Offset ({}) cannot be greater than size of the containing file ({len})", how.offset)));
        }
        let size = (len - how.offset) / 512 * 512;
        Ok(Self { size, flusher: Flusher::default(), served: AtomicU64::new(0), how })
    }

    pub fn name(&self) -> &str {
        &self.how.name
    }
    pub fn description(&self) -> &str {
        &self.how.description
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn writable(&self) -> bool {
        self.how.writable
    }
    pub fn align(&self) -> u32 {
        self.how.align
    }

    pub fn flags(&self, multi: bool) -> u16 {
        let mut f = can::HAS_FLAGS | can::FLUSH | can::FUA | can::CACHE;
        f |= if self.how.writable { can::TRIM | can::ZEROES | can::FAST_ZERO } else { can::READ_ONLY };
        if multi { f | can::MULTI } else { f }
    }

    /// The least, the preferred and the largest size of a request.
    pub fn blocks(&self) -> [u32; 3] {
        let least = self.how.align;
        [least, least.max(4096), MAX_DATA / least * least]
    }

    /// The contexts that it has, with their numbers.
    pub fn contexts(&self) -> impl Iterator<Item = (u32, String)> {
        let depth = self.how.depth.then(|| (1, DEPTH.to_string()));
        let bitmaps = self.how.bitmaps.iter().zip(2..).map(|((name, _), n)| (n, format!("{BITMAP}{name}")));
        std::iter::once((0, ALLOCATION.to_string())).chain(depth).chain(bitmaps)
    }

    fn place(&self, at: u64) -> u64 {
        self.how.offset + at
    }

    // Whoever calls the ones that follow has checked that `at` and `len` are inside.

    pub fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.how.node.read(self.place(at), into)
    }

    pub fn write(&self, at: u64, from: &[u8], fua: bool) -> Result<()> {
        self.how.node.write(self.place(at), from)?;
        self.settle(fua)
    }

    pub fn zero(&self, at: u64, len: u64, how: Zeros, fua: bool) -> Result<()> {
        self.how.node.zero(self.place(at), len, how)?;
        self.settle(fua)
    }

    pub fn discard(&self, at: u64, len: u64, fua: bool) -> Result<()> {
        if self.how.discard {
            self.how.node.discard(self.place(at), len)?;
        }
        self.settle(fua)
    }

    /// What has been answered in any connection is on the drive.
    pub fn flush(&self) -> Result<()> {
        self.flusher.flush(&*self.how.node)
    }

    fn settle(&self, fua: bool) -> Result<()> {
        if fua || self.how.through { self.flush() } else { Ok(()) }
    }

    /// Whether it is known without reading that zeros are at `at`, and for how long that or the opposite holds.
    pub fn zeros(&self, at: u64, len: u64) -> Result<(bool, u64)> {
        let (_, s, _) = status_above(&self.how.node, None, self.place(at), len)?;
        // A layer that nobody has reads as zeros.
        Ok((s.zero || !s.allocated, s.len.clamp(1, len)))
    }

    fn stretch(&self, context: u32, at: u64, len: u64) -> Result<Extent> {
        match context {
            0 => {
                let (_, s, _) = status_above(&self.how.node, None, self.place(at), len)?;
                let hole = if s.data { 0 } else { STATE_HOLE };
                let zero = if s.zero || !s.allocated { STATE_ZERO } else { 0 };
                Ok((s.len, hole | zero))
            }
            1 => {
                let (depth, s, _) = status_above(&self.how.node, None, self.place(at), len)?;
                Ok((s.len, if s.allocated { u32::try_from(depth + 1).unwrap_or(u32::MAX) } else { 0 }))
            }
            n => {
                let (_, map) = self.how.bitmaps.get(n as usize - 2).ok_or_else(|| Error::code(code::EINVAL))?;
                let (dirty, len) = map.stretch(self.place(at), len)?;
                Ok((len, dirty as u32))
            }
        }
    }

    /// The stretches of a context from `at`, no more than `most`. They may end before `len`, but there is always one.
    pub fn extents(&self, context: u32, at: u64, len: u64, most: usize, put: &mut dyn FnMut(Extent)) -> Result<()> {
        let (mut done, mut count) = (0, 0);
        let mut last: Option<Extent> = None;
        // A disk that tells very little each time does not keep a thread for hours.
        for _ in 0..4 * proto::MAX_EXTENTS {
            if done == len {
                break;
            }
            let (n, flags) = self.stretch(context, at + done, len - done)?;
            let n = n.clamp(1, len - done);
            match &mut last {
                Some(l) if l.1 == flags => l.0 += n,
                _ => {
                    if count == most {
                        break;
                    }
                    count += 1;
                    if let Some(l) = last.replace((n, flags)) {
                        put(l);
                    }
                }
            }
            done += n;
        }
        if let Some(l) = last {
            put(l);
        }
        Ok(())
    }
}

/// One flush of the disk serves all those who asked before it began, from any connection.
#[derive(Default)]
struct Flusher {
    state: Mutex<Flushes>,
    ended: Condvar,
}

#[derive(Default)]
struct Flushes {
    /// How many have begun, and the last one that ended well.
    begun: u64,
    kept: u64,
    running: bool,
    /// What failed once is not known to be on the drive, whatever a later flush says.
    failed: Option<Error>,
}

impl Flusher {
    fn flush(&self, node: &dyn Node) -> Result<()> {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // The one that is running may have passed already over what this one needs.
        let need = s.begun + 1;
        loop {
            if let Some(e) = &s.failed {
                return Err(e.clone());
            }
            if s.kept >= need {
                return Ok(());
            }
            if s.running {
                s = self.ended.wait(s).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            s.running = true;
            s.begun += 1;
            let mine = s.begun;
            drop(s);
            let end = Ending { flusher: self, mine, result: Err(Error::code(code::EIO)) }.run(node);
            s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            end?;
        }
    }
}

/// Tells the others how it ended, also if the disk panics.
struct Ending<'a> {
    flusher: &'a Flusher,
    mine: u64,
    result: Result<()>,
}

impl Ending<'_> {
    fn run(mut self, node: &dyn Node) -> Result<()> {
        self.result = node.flush();
        self.result.clone()
    }
}

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        let mut s = self.flusher.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.running = false;
        match &self.result {
            Ok(()) => s.kept = self.mine,
            Err(e) => s.failed = Some(e.clone()),
        }
        self.flusher.ended.notify_all();
    }
}

/// It ends at the first byte that is not zero, so for data it costs nothing.
pub fn is_zero(b: &[u8]) -> bool {
    let (words, rest) = b.as_chunks::<64>();
    words.iter().all(|w| w.iter().fold(0, |a, &b| a | b) == 0) && rest.iter().all(|&b| b == 0)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Disk, Op};
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_flush_serves_only_those_who_asked_before_it_began() {
        let disk = Disk::new(1 << 20);
        disk.delay(Op::Flush, Duration::from_millis(50));
        let e = Arc::new(Export::new(Setup::new("", disk.clone())).unwrap());
        std::thread::scope(|s| {
            for i in 0..16 {
                let e = &e;
                s.spawn(move || e.write(i * 512, &[1; 512], true).unwrap());
            }
        });
        let n = disk.count(Op::Flush);
        assert!((2..=8).contains(&n), "{n} flushes for 16 writes");
        assert_eq!(disk.unflushed(), 0);
    }

    #[test]
    fn a_flush_that_failed_is_not_forgotten() {
        let disk = Disk::new(1 << 20);
        let e = Export::new(Setup::new("", disk.clone())).unwrap();
        e.write(0, &[1; 512], false).unwrap();
        disk.fail(Op::Flush, 1);
        assert_eq!(e.flush().unwrap_err().code, code::EIO);
        assert_eq!(e.flush().unwrap_err().code, code::EIO, "the drive says yes now, but what it lost is lost");
        assert!(e.write(0, &[1; 512], true).is_err());
        assert!(e.write(0, &[1; 512], false).is_ok());
    }

    #[test]
    fn stretches_of_the_same_kind_are_joined_and_a_limit_is_kept() {
        let disk = Disk::new(1 << 20);
        disk.write(4096, &[1; 1024]).unwrap();
        disk.write(8192, &[1; 512]).unwrap();
        let e = Export::new(Setup::new("", disk)).unwrap();
        let ask = |at, len, most| {
            let mut v = Vec::new();
            e.extents(0, at, len, most, &mut |x| v.push(x)).unwrap();
            v
        };
        assert_eq!(ask(0, 1 << 20, 100), [(4096, 3), (1024, 0), (3072, 3), (512, 0), ((1 << 20) - 8704, 3)]);
        assert_eq!(ask(0, 1 << 20, 2), [(4096, 3), (1024, 0)]);
        assert_eq!(ask(4100, 10, 1), [(10, 0)]);
    }

    #[test]
    fn zeros_are_seen_wherever_the_other_byte_is() {
        assert!(is_zero(&[]) && is_zero(&[0; 1000]));
        for at in [0, 63, 64, 500, 959, 960, 999] {
            let mut b = [0; 1000];
            b[at] = 1;
            assert!(!is_zero(&b), "{at}");
        }
    }
}
