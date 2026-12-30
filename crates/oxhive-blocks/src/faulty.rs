// From: block/blkdebug.c, block/io.c
// Copyright (C) 2016-2017 Red Hat, Inc.
// Copyright (c) 2010 Kevin Wolf
// Copyright (c) 2003 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Faults on purpose above a format: errors, stops, and requests that are divided and widened as a drive with other limits would want them.

use crate::above::ask_below;
use crate::again::Again;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::debug::{DISCARD, Debug, FLUSH, READ, STATUS, WRITE, ZERO};
use crate::file::Access;
use crate::node::{Node, Preallocation, Status, status_above};
use crate::options::Flat;
use crate::{Error, Result};
use std::sync::{Arc, Condvar, Mutex};

/// The most zeros that are written at once.
const PIECE: u64 = 1 << 20;
static ZEROS: [u8; PIECE as usize] = [0; PIECE as usize];

/// A disk, for whoever only wants bytes.
pub(crate) struct Inside(pub Arc<dyn Node>);

impl Bytes for Inside {
    fn len(&self) -> Result<u64> {
        Ok(self.0.len())
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let there = self.0.len().saturating_sub(at);
        match self.0.read(at, into) {
            // Past the end of a disk is an error, and past that of a file there are zeros.
            Err(e) if e.code == crate::error::code::EINVAL && there < into.len() as u64 => {
                let (some, none) = into.split_at_mut(there as usize);
                none.fill(0);
                if some.is_empty() { Ok(()) } else { self.0.read(at, some) }
            }
            done => done,
        }
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.0.write(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.0.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.0.discard(at, len)
    }
    fn set_len(&self, len: u64) -> Result<()> {
        self.0.resize(len, Preallocation::Off)
    }
    fn reserve(&self, _from: u64, len: u64, written: bool) -> Result<()> {
        self.0.resize(len, if written { Preallocation::Full } else { Preallocation::Falloc })
    }
    fn sync(&self) -> Result<()> {
        self.0.flush()
    }
    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        // With all that is behind it: who is above reads that too.
        let (_, s, who) = status_above(&self.0, None, at, len)?;
        let none = !s.allocated && who.qcow2().is_some();
        Ok((if s.zero || none { Stretch::Hole } else { Stretch::Data }, s.len))
    }
    fn reopen(&self, how: Access, _tables: bool) -> Result<()> {
        self.0.reopen(how)
    }
    fn alone(&self, yes: bool) -> Result<()> {
        self.0.file().alone(yes)
    }
    fn locks_reach(&self) -> Option<bool> {
        self.0.file().locks_reach()
    }
    fn lost(&self) -> bool {
        self.0.lost()
    }
    fn let_go(&self, how: crate::door::Leave) -> Result<()> {
        self.0.let_go(how)
    }
    fn debug(&self) -> Option<&Debug> {
        self.0.debug()
    }
    fn event(&self, what: &'static str) -> Result<()> {
        self.0.debug().map_or(Ok(()), |d| d.event(what))
    }
    fn stored(&self) -> Option<u64> {
        self.0.file().stored()
    }
    fn name(&self) -> &str {
        self.0.file().name()
    }
    fn protocol(&self) -> &'static str {
        self.0.file().protocol()
    }
    fn again(&self) -> Again {
        self.0.again()
    }
    fn node(&self) -> Option<&Arc<dyn Node>> {
        Some(&self.0)
    }
}

/// The places that are being written: (first, end, somebody reads there too to widen it).
#[derive(Default)]
pub(crate) struct Places {
    list: Mutex<Vec<(u64, u64, bool)>>,
    changed: Condvar,
}

impl Places {
    /// Who widens a request reads and writes the same blocks, and nobody else writes in them meanwhile.
    pub(crate) fn take(&self, first: u64, end: u64, alone: bool) -> Place<'_> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        while list.iter().any(|&(a, b, other)| (alone || other) && a < end && first < b) {
            list = self.changed.wait(list).unwrap_or_else(|e| e.into_inner());
        }
        list.push((first, end, alone));
        Place { places: self, is: (first, end, alone) }
    }
}

pub(crate) struct Place<'a> {
    places: &'a Places,
    is: (u64, u64, bool),
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut list = self.places.list.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = list.iter().position(|p| *p == self.is) {
            list.swap_remove(i);
        }
        self.places.changed.notify_all();
    }
}

pub struct Faulty {
    node: Arc<dyn Node>,
    debug: Debug,
    places: Places,
}

impl Faulty {
    /// Takes its own options out of `o`.
    pub fn new(node: Arc<dyn Node>, o: &mut Flat) -> Result<Self> {
        let debug = Debug::new(Arc::new(Inside(node.clone())), o)?;
        Ok(Self { node, debug, places: Places::default() })
    }

    fn align(&self) -> u64 {
        self.debug.limits.align.max(1)
    }

    /// Reads a whole block to change a part of it.
    fn around(&self, at: u64, into: &mut [u8], head: bool, tail: bool) -> Result<()> {
        let tell = |of_head, of_tail| {
            if head {
                self.debug.event(of_head)?;
            }
            if tail { self.debug.event(of_tail) } else { Ok(()) }
        };
        tell("pwritev_rmw_head", "pwritev_rmw_tail")?;
        self.debug.check(at, into.len() as u64, READ)?;
        self.node.read(at, into)?;
        tell("pwritev_rmw_after_head", "pwritev_rmw_after_tail")
    }

    fn write_whole(&self, at: u64, from: &[u8]) -> Result<()> {
        self.debug.event("pwritev")?;
        self.debug.check(at, from.len() as u64, WRITE)?;
        self.node.write(at, from)?;
        self.debug.event("pwritev_done")
    }

    fn write_zeros(&self, mut at: u64, mut len: u64) -> Result<()> {
        while len > 0 {
            let n = len.min(PIECE);
            self.write(at, &ZEROS[..n as usize])?;
            at += n;
            len -= n;
        }
        Ok(())
    }
}

/// The next piece of `at..end`: up to where `align` begins, then whole ones and at most `most`, then what is left.
fn piece(at: u64, end: u64, align: u64, most: u64) -> u64 {
    let len = end - at;
    let head = at % align;
    let most = if most == 0 { u64::MAX } else { (most - most % align).max(align) };
    if head != 0 {
        len.min(align - head)
    } else if len > align {
        (len - len % align).min(most)
    } else {
        len
    }
}

impl Node for Faulty {
    fn format(&self) -> &'static str {
        "blkdebug"
    }
    fn again(&self) -> Again {
        Again::of_faults(self.debug.own.clone(), &self.node.again())
    }
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        Some(("image", &self.node))
    }

    ask_below!();

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.debug.check(at, into.len() as u64, READ)?;
        self.node.read(at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let (align, len) = (self.align(), from.len() as u64);
        if at.is_multiple_of(align) && len.is_multiple_of(align) {
            let _place = self.places.take(at, at + len, false);
            return self.write_whole(at, from);
        }
        let first = at - at % align;
        let _place = self.places.take(first, (at + len).next_multiple_of(align), true);
        let end = (at + len).next_multiple_of(align).min(self.len());
        let mut all = vec![0; (end - first) as usize];
        let (head, tail) = (at != first, !(at + len).is_multiple_of(align));
        let last = (end - 1) / align * align;
        // What is one block, or two with something of others in both, is read once.
        if last == first || (head && tail && last == first + align) {
            self.around(first, &mut all, head, tail)?;
        } else {
            if head {
                self.around(first, &mut all[..align as usize], true, false)?;
            }
            if tail {
                self.around(last, &mut all[(last - first) as usize..], false, true)?;
            }
        }
        let skip = (at - first) as usize;
        all[skip..skip + from.len()].copy_from_slice(from);
        self.write_whole(first, &all)
    }

    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.debug.check(at, from.len() as u64, WRITE)?;
        self.node.write_compressed(at, from)
    }

    fn zero(&self, mut at: u64, len: u64, how: Zeros) -> Result<()> {
        let end = at + len;
        let limits = self.debug.limits;
        let align = limits.zero_align.max(self.align());
        if how.fast && !(at.is_multiple_of(align) && (end.is_multiple_of(align) || end == self.len())) {
            return Err(Error::code(crate::error::code::ENOTSUP));
        }
        while at < end {
            let n = piece(at, end, align, limits.most_zeros);
            // Whoever wants larger ones does not take these, and then they are written.
            if n < align {
                self.write_zeros(at, n)?;
            } else {
                let _place = self.places.take(at, at + n, false);
                self.debug.event("pwritev_zero")?;
                self.debug.check(at, n, ZERO)?;
                self.node.zero(at, n, how)?;
                self.debug.event("pwritev_done")?;
            }
            at += n;
        }
        Ok(())
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        // It is only a wish: what is less than a block is left.
        let align = self.align();
        let (mut at, end) = (at.next_multiple_of(align), (at + len) / align * align);
        let limits = self.debug.limits;
        while at < end {
            let n = piece(at, end, limits.discard_align.max(align), limits.most_discard);
            self.debug.check(at, n, DISCARD)?;
            self.node.discard(at, n)?;
            at += n;
        }
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        self.debug.event("flush_to_os")?;
        self.debug.event("flush_to_disk")?;
        self.debug.check(0, 0, FLUSH)?;
        self.node.flush()
    }

    fn close(&self) -> Result<()> {
        let flushed = if self.writable() { self.flush() } else { Ok(()) };
        flushed.and(self.node.close())
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.debug.check(at, len, STATUS)?;
        self.node.status(at, len)
    }

    fn debug(&self) -> Option<&Debug> {
        Some(&self.debug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::raw::Raw;
    use std::sync::atomic::{AtomicBool, Ordering::*};

    fn with(options: &[(&str, &str)]) -> (Arc<Memory>, Faulty) {
        let mut o = Flat::new();
        for (k, v) in options {
            o.set(k, *v);
        }
        let m = Arc::new(Memory::new());
        m.write(0, &[7; 65536]).unwrap();
        let raw = Raw::new(m.clone(), true).unwrap();
        (m, Faulty::new(Arc::new(raw), &mut o).unwrap())
    }

    /// One that is stopped in the middle keeps its own blocks and no others.
    #[test]
    fn a_stopped_write_stops_only_its_block() {
        let (_, d) = with(&[("align", "4096")]);
        let place = d.places.take(4096, 8192, true);
        d.write(100, &[1; 10]).unwrap();
        d.write(8192, &[2; 4096]).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                d.write(5000, &[3; 10]).unwrap();
                done.store(true, SeqCst);
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!done.load(SeqCst));
            drop(place);
        });
        assert!(done.load(SeqCst));
    }

    /// Who waits for any of its moments is told, also when both ends are in one block.
    #[test]
    fn every_moment_of_a_widened_write() {
        for (at, len, moments) in [(100, 10, "htHTw"), (0, 10, "tTw"), (4090, 6, "hHw"), (100, 8000, "htHTw"), (100, 12000, "hHtTw")] {
            let all = [("h", "pwritev_rmw_head"), ("t", "pwritev_rmw_tail"), ("H", "pwritev_rmw_after_head"), ("T", "pwritev_rmw_after_tail"), ("w", "pwritev")];
            let (_, d) = with(&[("align", "4096")]);
            let said = Arc::new(Mutex::new(String::new()));
            let told = said.clone();
            d.debug.tell(Box::new(move |what: &str| {
                if what.contains("Suspended") {
                    told.lock().unwrap().push_str(what.split('\'').nth(1).unwrap());
                }
            }));
            for (tag, event) in all {
                d.debug.stop_at(event, tag).unwrap();
            }
            std::thread::scope(|s| {
                s.spawn(|| d.write(at, &vec![1; len]).unwrap());
                for m in moments.chars() {
                    d.debug.wait_stopped(&m.to_string());
                    d.debug.resume(&m.to_string()).unwrap();
                }
            });
            assert_eq!(*said.lock().unwrap(), moments, "{at} {len}");
        }
    }

    #[test]
    fn what_is_around_stays() {
        let (m, d) = with(&[("align", "4096"), ("opt-write-zero", "8192"), ("max-write-zero", "16384")]);
        d.write(4000, &[1; 200]).unwrap();
        d.write(9000, &[2; 10]).unwrap();
        d.zero(20000, 30000, Zeros::default()).unwrap();
        let mut b = vec![0; 65536];
        m.read(0, &mut b).unwrap();
        let mut right = vec![7; 65536];
        right[4000..4200].fill(1);
        right[9000..9010].fill(2);
        right[20000..50000].fill(0);
        assert!(b == right);
    }

    #[test]
    fn pieces_reach_the_end() {
        for (at, end) in [(0, 100), (3, 4), (3, 100), (16, 17), (15, 97), (16, 96)] {
            for most in [0, 16, 40] {
                let mut p = at;
                while p < end {
                    let n = piece(p, end, 16, most);
                    assert!(n > 0 && p + n <= end);
                    assert!(n < 16 || (p.is_multiple_of(16_u64) && n.is_multiple_of(16)));
                    p += n;
                }
            }
        }
    }
}
