// Spec: docs/engine-specs/BLKVERIFY.md
//! `blkverify`: all goes to two disks, one that is trusted and one that is tried, and the program ends at the first difference.
//!
//! What it does is in `docs/engine-specs/BLKVERIFY.md`. What is not as in the original, on purpose: after an error nothing is compared, where data is comes
//! from the disk that is tried, a change of size goes to both, and so does a flush.

use crate::again::Again;
use crate::bytes::{Bytes, Zeros};
use crate::door::{Door, Leave};
use crate::error::code::ENOTSUP;
use crate::error::end;
use crate::faulty::Places;
use crate::node::{Node, Preallocation, Status, status_above};
use crate::quorum::{differs, together};
use crate::{Error, Result};
use std::sync::Arc;

/// The most zeros that are written at once.
const PIECE: u64 = 1 << 20;
static ZEROS: [u8; PIECE as usize] = [0; PIECE as usize];

pub struct Verify {
    /// The one that is trusted.
    raw: Arc<dyn Node>,
    test: Arc<dyn Node>,
    places: Places,
    door: Door,
}

impl Verify {
    pub fn new(raw: Arc<dyn Node>, test: Arc<dyn Node>) -> Self {
        Self { raw, test, places: Places::default(), door: Door::default() }
    }

    /// Of a request that is in already.
    fn put(&self, at: u64, from: &[u8]) -> Result<()> {
        let _place = self.places.take(at, at + from.len() as u64, true);
        let done = together(vec![&self.test, &self.raw], |_, n| n.write(at, from));
        self.both("write", at, from.len(), done)
    }

    /// What of both is told to who asked, if both say the same.
    fn both(&self, what: &str, at: u64, len: usize, mut done: Vec<Result<()>>) -> Result<()> {
        let code = |r: &Result<()>| r.as_ref().err().map_or(0, |e| -e.code);
        let (test, raw) = (code(&done[0]), code(&done[1]));
        if test != raw {
            end(format!("blkverify: {what} offset={at} bytes={len} return value mismatch {test} != {raw}"));
        }
        done.swap_remove(0)
    }
}

impl Node for Verify {
    fn format(&self) -> &'static str {
        "blkverify"
    }
    fn len(&self) -> u64 {
        self.test.len()
    }
    fn writable(&self) -> bool {
        self.test.writable()
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        let _place = self.places.take(at, at + into.len() as u64, false);
        let mut right = vec![0; into.len()];
        let len = into.len();
        let done = together(vec![(&self.test, &mut *into), (&self.raw, &mut right[..])], |_, (n, b)| n.read(at, b));
        self.both("read", at, len, done)?;
        if let Some(x) = differs(into, &right) {
            end(format!("blkverify: read offset={at} bytes={len} contents mismatch at offset {}", at + x as u64));
        }
        Ok(())
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.put(at, from)
    }

    fn zero(&self, mut at: u64, mut len: u64, how: Zeros) -> Result<()> {
        let _in = self.door.enter()?;
        if how.fast {
            return Err(Error::code(ENOTSUP));
        }
        while len > 0 {
            let n = len.min(PIECE);
            self.put(at, &ZEROS[..n as usize])?;
            at += n;
            len -= n;
        }
        Ok(())
    }

    /// Only a wish, and after it they could read as different things.
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        let _in = self.door.enter()?;
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        let _in = self.door.enter()?;
        self.test.flush().and(self.raw.flush())
    }

    fn close(&self) -> Result<()> {
        let (test, raw) = (self.test.close(), self.raw.close());
        test.and(raw)
    }

    /// A request that found one of them open and the other shut would be a difference, so nobody is let in here before either is asked.
    fn let_go(&self, how: Leave) -> Result<()> {
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        self.test.let_go(how).and(self.raw.let_go(how))
    }

    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        let _in = self.door.enter()?;
        self.test.resize(len, preallocation)?;
        self.raw.resize(len, preallocation)
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        let _in = self.door.enter()?;
        let (depth, s, _) = status_above(&self.test, None, at, len)?;
        // Of one that is behind it, the place is in another file.
        let place = s.at.filter(|_| depth == 0 && s.allocated);
        Ok(Status { len: s.len, allocated: true, data: s.data && s.allocated, zero: s.zero || !s.allocated, at: place, ..Status::default() })
    }

    fn again(&self) -> Again {
        Again::of_verify(&self.raw.again(), &self.test.again())
    }

    fn several(&self) -> Vec<(String, Arc<dyn Node>)> {
        vec![("raw".to_string(), self.raw.clone()), ("test".to_string(), self.test.clone())]
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        self.test.file()
    }

    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.test.debug()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::raw::Raw;

    /// What ends the program is tried by the iotest 071.
    #[test]
    fn both_have_it_all() {
        let all = [0, 1].map(|_| Arc::new(Memory::from_vec(&[5; 65536])));
        let [raw, test] = all.clone().map(|m| Arc::new(Raw::new(m, true).unwrap()) as Arc<dyn Node>);
        let v = Verify::new(raw, test);
        v.write(100, &[1; 1000]).unwrap();
        v.zero(5000, 3000, Zeros::default()).unwrap();
        v.discard(0, 65536).unwrap();
        v.resize(131072, Preallocation::Off).unwrap();
        v.write(130000, &[2; 1072]).unwrap();
        let mut b = vec![9; 131072];
        v.read(0, &mut b).unwrap();
        v.close().unwrap();
        let mut right = vec![5; 65536];
        right.resize(131072, 0);
        right[100..1100].fill(1);
        right[5000..8000].fill(0);
        right[130000..131072].fill(2);
        assert!(b == right && all.iter().all(|m| m.to_vec() == right));
        assert_eq!(v.zero(0, 512, Zeros { fast: true, unmap: false }).unwrap_err().code, ENOTSUP);
    }
}
