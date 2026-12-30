// Own
//! A disk in memory that can be slow or fail on purpose.

use crate::bytes::{Bytes, Zeros};
use crate::memory::Memory;
use crate::node::{Node, Preallocation, Status};
use crate::raw::Raw;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Read,
    Write,
    Flush,
    Status,
}

/// Where, and what there was.
type Changes = Vec<(u64, Vec<u8>)>;

pub struct Disk {
    raw: Raw,
    counts: Mutex<HashMap<Op, u64>>,
    delays: Mutex<HashMap<Op, Duration>>,
    /// How many of them fail from now on.
    fails: Mutex<HashMap<Op, u64>>,
    /// Reads that touch this place fail.
    pub bad: AtomicU64,
    /// Writes that ended and no flush began after them.
    unflushed: AtomicU64,
    /// What there was before each change that no flush covers, if somebody wants to take the current away.
    before: Mutex<Option<Changes>>,
}

impl Disk {
    pub fn new(len: u64) -> Arc<Self> {
        let m = Memory::new();
        m.set_len(len).unwrap();
        Arc::new(Self {
            raw: Raw::new(Arc::new(m), true).unwrap(),
            counts: Mutex::default(),
            delays: Mutex::default(),
            fails: Mutex::default(),
            bad: AtomicU64::new(u64::MAX),
            unflushed: AtomicU64::new(0),
            before: Mutex::default(),
        })
    }
    /// Like [`Disk::new`], and [`Disk::fall`] can be used.
    pub fn that_falls(len: u64) -> Arc<Self> {
        let d = Self::new(len);
        *d.before.lock().unwrap() = Some(Vec::new());
        d
    }
    /// Its computer loses the current: all that no flush has covered goes.
    pub fn fall(&self) {
        let mut before = self.before.lock().unwrap();
        for (at, old) in std::mem::take(before.as_mut().unwrap()).into_iter().rev() {
            self.raw.write(at, &old).unwrap();
        }
        self.unflushed.store(0, SeqCst);
    }
    /// A change, with what there was if it is wanted.
    fn change(&self, at: u64, len: u64, f: impl FnOnce() -> Result<()>) -> Result<()> {
        let mut before = self.before.lock().unwrap();
        let Some(all) = &mut *before else {
            drop(before);
            return f();
        };
        let mut old = vec![0; len as usize];
        self.raw.read(at, &mut old)?;
        all.push((at, old));
        f()
    }
    pub fn delay(&self, op: Op, time: Duration) {
        self.delays.lock().unwrap().insert(op, time);
    }
    pub fn fail(&self, op: Op, times: u64) {
        self.fails.lock().unwrap().insert(op, times);
    }
    pub fn count(&self, op: Op) -> u64 {
        self.counts.lock().unwrap().get(&op).copied().unwrap_or(0)
    }
    pub fn unflushed(&self) -> u64 {
        self.unflushed.load(SeqCst)
    }
    fn enter(&self, op: Op) -> Result<()> {
        *self.counts.lock().unwrap().entry(op).or_default() += 1;
        let delay = self.delays.lock().unwrap().get(&op).copied();
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        match self.fails.lock().unwrap().get_mut(&op) {
            Some(n) if *n > 0 => {
                *n -= 1;
                Err(Error::code(crate::error::code::EIO))
            }
            _ => Ok(()),
        }
    }
}

impl Node for Disk {
    fn format(&self) -> &'static str {
        "raw"
    }
    fn len(&self) -> u64 {
        self.raw.len()
    }
    fn writable(&self) -> bool {
        true
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.enter(Op::Read)?;
        let bad = self.bad.load(SeqCst);
        if at <= bad && bad - at < into.len() as u64 {
            return Err(Error::code(crate::error::code::EIO));
        }
        self.raw.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.enter(Op::Write)?;
        self.change(at, from.len() as u64, || self.raw.write(at, from))?;
        self.unflushed.fetch_add(1, SeqCst);
        Ok(())
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.change(at, len, || self.raw.zero(at, len, how))
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.change(at, len, || self.raw.discard(at, len))
    }
    fn flush(&self) -> Result<()> {
        let before = self.unflushed();
        let changes = self.before.lock().unwrap().as_ref().map_or(0, Vec::len);
        self.enter(Op::Flush)?;
        self.raw.flush()?;
        if let Some(all) = &mut *self.before.lock().unwrap() {
            all.drain(..changes);
        }
        self.unflushed.fetch_sub(before, SeqCst);
        Ok(())
    }
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.raw.resize(len, preallocation)
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.enter(Op::Status)?;
        self.raw.status(at, len)
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        self.raw.file()
    }
}
