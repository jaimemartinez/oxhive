// Own
//! A disk that keeps nothing: what is written is lost, and it reads as zeros.

use crate::bytes::{Bytes, Stretch, Zeros};
use crate::file::Access;
use crate::options::flat::json_name;
use crate::options::{Flat, Object};
use crate::{Error, Result};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::time::Duration;

pub struct Null {
    len: AtomicU64,
    delay: Duration,
    /// Whoever asks may count on the zeros.
    zeros: bool,
    name: String,
    kind: &'static str,
}

impl Null {
    /// Takes its own options out of `o`.
    pub fn new(kind: &'static str, o: &mut Flat) -> Result<Self> {
        // With what changes what is read, a plain name does not say it all.
        let mut said: Object = o.iter().filter(|(k, _)| ["size", "read-zeroes"].contains(k)).map(|(k, v)| (k, v.clone())).collect();
        let name = if said.is_empty() {
            format!("{kind}://")
        } else {
            said.set("driver", kind.into());
            json_name(&said)
        };
        let len = o.size("size")?.unwrap_or(1 << 30);
        let delay = o.number("latency-ns")?.unwrap_or(0);
        if delay > i64::MAX as u64 {
            return Err(Error::invalid("latency-ns is invalid"));
        }
        Ok(Self { len: AtomicU64::new(len), delay: Duration::from_nanos(delay), zeros: o.switch("read-zeroes")?.unwrap_or(false), name, kind })
    }

    fn wait(&self) -> Result<()> {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Ok(())
    }
}

impl Bytes for Null {
    fn len(&self) -> Result<u64> {
        Ok(self.len.load(Acquire))
    }
    fn read(&self, _at: u64, into: &mut [u8]) -> Result<()> {
        into.fill(0);
        self.wait()
    }
    fn write(&self, _at: u64, _from: &[u8]) -> Result<()> {
        self.wait()
    }
    fn write_all(&self, _at: u64, _from: &[&[u8]]) -> Result<()> {
        self.wait()
    }
    fn zero(&self, _at: u64, _len: u64, _how: Zeros) -> Result<()> {
        self.wait()
    }
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        self.wait()
    }
    fn set_len(&self, _len: u64) -> Result<()> {
        Err(Error::new(crate::error::code::ENOTSUP, "Image format driver does not support resize"))
    }
    fn reserve(&self, _from: u64, len: u64, _written: bool) -> Result<()> {
        self.set_len(len)
    }
    fn sync(&self) -> Result<()> {
        self.wait()
    }
    fn stretch(&self, _at: u64, len: u64) -> Result<(Stretch, u64)> {
        Ok((if self.zeros { Stretch::Hole } else { Stretch::Data }, len))
    }
    fn locks_reach(&self) -> Option<bool> {
        Some(false)
    }
    fn keeps_nothing(&self) -> bool {
        self.delay.is_zero()
    }
    fn stored(&self) -> Option<u64> {
        Some(0)
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn protocol(&self) -> &'static str {
        self.kind
    }
    /// Nothing is stored, and only who asked for them may count on the zeros.
    fn status(&self, _at: u64, len: u64) -> Result<(bool, bool, u64)> {
        Ok((false, self.zeros, len))
    }
    fn reopen(&self, _how: Access, _tables: bool) -> Result<()> {
        Ok(())
    }
    fn let_go(&self, _how: crate::door::Leave) -> Result<()> {
        Ok(())
    }
}
