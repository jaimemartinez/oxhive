// From: block/blkdebug.c, block/io.c
// Copyright (C) 2016-2017 Red Hat, Inc.
// Copyright (c) 2010 Kevin Wolf
// Copyright (c) 2003 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Faults on purpose above a format: errors, stops, and requests that are divided and widened as a drive with other limits would want them.

use crate::bytes::{Bytes, Stretch, Zeros};
use crate::debug::{DISCARD, Debug, FLUSH, READ, STATUS, WRITE, ZERO};
use crate::file::Access;
use crate::node::{Node, Preallocation, Status};
use crate::options::Flat;
use crate::{Error, Result};
use std::sync::{Arc, RwLock};

/// The most zeros that are written at once.
const PIECE: u64 = 1 << 20;
static ZEROS: [u8; PIECE as usize] = [0; PIECE as usize];

/// The disk below, for whoever only wants bytes.
struct Inside(Arc<dyn Node>);

impl Bytes for Inside {
    fn len(&self) -> Result<u64> {
        Ok(self.0.len())
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.0.read(at, into)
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
        let s = self.0.status(at, len)?;
        Ok((if s.zero { Stretch::Hole } else { Stretch::Data }, s.len))
    }
    fn stored(&self) -> Option<u64> {
        self.0.file().stored()
    }
    fn name(&self) -> &str {
        self.0.file().name()
    }
}

pub struct Faulty {
    node: Arc<dyn Node>,
    debug: Debug,
    /// Who widens a request reads and writes the same place, and nobody else writes meanwhile.
    whole: RwLock<()>,
}

impl Faulty {
    /// Takes its own options out of `o`.
    pub fn new(node: Arc<dyn Node>, o: &mut Flat) -> Result<Self> {
        let debug = Debug::new(Arc::new(Inside(node.clone())), o)?;
        Ok(Self { node, debug, whole: RwLock::new(()) })
    }

    fn align(&self) -> u64 {
        self.debug.limits.align.max(1)
    }

    /// Reads a whole block to change a part of it.
    fn around(&self, at: u64, into: &mut [u8], events: [&'static str; 2]) -> Result<()> {
        self.debug.event(events[0])?;
        self.debug.check(at, into.len() as u64, READ)?;
        self.node.read(at, into)?;
        self.debug.event(events[1])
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

    fn len(&self) -> u64 {
        self.node.len()
    }

    fn writable(&self) -> bool {
        self.node.writable()
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.debug.check(at, into.len() as u64, READ)?;
        self.node.read(at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let (align, len) = (self.align(), from.len() as u64);
        if at.is_multiple_of(align) && len.is_multiple_of(align) {
            let _others = self.whole.read().unwrap_or_else(|e| e.into_inner());
            return self.write_whole(at, from);
        }
        let _alone = self.whole.write().unwrap_or_else(|e| e.into_inner());
        let first = at - at % align;
        let end = (at + len).next_multiple_of(align).min(self.len());
        let mut all = vec![0; (end - first) as usize];
        if at != first {
            let n = all.len().min(align as usize);
            self.around(first, &mut all[..n], ["pwritev_rmw_head", "pwritev_rmw_after_head"])?;
        }
        if at + len != end {
            let last = (end - 1) / align * align;
            // One block may be both the first and the last, and it is read once.
            if last != first || at == first {
                self.around(last, &mut all[(last - first) as usize..], ["pwritev_rmw_tail", "pwritev_rmw_after_tail"])?;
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
                let _others = self.whole.read().unwrap_or_else(|e| e.into_inner());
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

    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.node.resize(len, preallocation)
    }

    fn reopen(&self, how: Access) -> Result<()> {
        self.node.reopen(how)
    }

    fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.node.read_state(at, into)
    }

    fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
        self.node.write_state(at, from)
    }

    fn state_at(&self) -> Option<u64> {
        self.node.state_at()
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.debug.check(at, len, STATUS)?;
        self.node.status(at, len)
    }

    fn backing(&self) -> Option<Arc<dyn Node>> {
        self.node.backing()
    }

    fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
        self.node.set_behind(backing)
    }

    fn set_backing(&self, name: Option<&str>, format: Option<&str>) -> Result<()> {
        self.node.set_backing(name, format)
    }

    fn empty(&self) -> Result<()> {
        self.node.empty()
    }

    fn debug(&self) -> Option<&Debug> {
        Some(&self.debug)
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        self.node.file()
    }

    fn cluster_size(&self) -> Option<u64> {
        self.node.cluster_size()
    }

    fn qcow2(&self) -> Option<&crate::qcow2::Image> {
        self.node.qcow2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::raw::Raw;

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
