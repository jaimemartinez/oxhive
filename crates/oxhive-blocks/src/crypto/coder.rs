// Own
//! Encrypted bytes between a file and whoever reads and writes them. They never are in the memory of whoever asked: a machine could see them, or change them
//! halfway. They pass through some buffers that are used again and again.

use super::cipher::{Key, SECTOR};
use crate::Result;
use crate::bytes::Bytes;
use std::sync::{Arc, Mutex};

/// The most that is read or written at once.
const PIECE: usize = 1 << 20;
const KEPT: usize = 8;
const SMALL: u64 = SECTOR as u64;

pub(super) struct Coder {
    key: Arc<Key>,
    free: Mutex<Vec<Vec<u8>>>,
}

impl Coder {
    pub fn new(key: Arc<Key>) -> Self {
        Self { key, free: Mutex::new(Vec::new()) }
    }

    pub fn key(&self) -> &Key {
        &self.key
    }

    /// To see when nobody has the key any more.
    #[cfg(test)]
    pub fn watched(&self) -> std::sync::Weak<Key> {
        Arc::downgrade(&self.key)
    }

    #[cfg(test)]
    pub fn kept(&self) -> usize {
        self.free.lock().unwrap().len()
    }

    fn with<T>(&self, len: usize, f: impl FnOnce(&mut [u8]) -> Result<T>) -> Result<T> {
        let len = len.min(PIECE);
        let mut b = self.free.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
        if b.len() < len {
            b.resize(len, 0);
        }
        let done = f(&mut b[..len]);
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        if free.len() < KEPT {
            free.push(b);
        }
        done
    }

    /// Any bytes of the file. `place`: what the first of them is for the vectors, as an offset; both have the same place in their sector.
    pub fn read(&self, file: &dyn Bytes, at: u64, place: u64, into: &mut [u8]) -> Result<()> {
        if !at.is_multiple_of(SMALL) || !into.len().is_multiple_of(SECTOR) {
            return self.read_part(file, at, place, into);
        }
        self.with(into.len(), |b| {
            let (mut at, mut place) = (at, place);
            for part in into.chunks_mut(PIECE) {
                let b = &mut b[..part.len()];
                file.read(at, b)?;
                self.key.decrypt(place / SMALL, b, part)?;
                at += part.len() as u64;
                place += part.len() as u64;
            }
            Ok(())
        })
    }

    /// The sectors at both ends go apart.
    fn read_part(&self, file: &dyn Bytes, mut at: u64, mut place: u64, mut into: &mut [u8]) -> Result<()> {
        while !into.is_empty() {
            let skip = (at % SMALL) as usize;
            let whole = into.len() - into.len() % SECTOR;
            let n = if skip == 0 && whole != 0 { whole } else { (SECTOR - skip).min(into.len()) };
            let (now, rest) = into.split_at_mut(n);
            if skip == 0 && whole != 0 {
                self.read(file, at, place, now)?;
            } else {
                let mut sector = [0; SECTOR];
                self.read(file, at - skip as u64, place - skip as u64, &mut sector)?;
                now.copy_from_slice(&sector[skip..skip + n]);
            }
            at += n as u64;
            place += n as u64;
            into = rest;
        }
        Ok(())
    }

    /// All the parts, one after another. Each one is of whole sectors, and so is where they go.
    pub fn write(&self, file: &dyn Bytes, mut at: u64, mut place: u64, parts: &[&[u8]]) -> Result<()> {
        self.with(parts.iter().map(|p| p.len()).sum(), |b| {
            let mut full = 0;
            for mut rest in parts.iter().copied() {
                while !rest.is_empty() {
                    let n = rest.len().min(b.len() - full);
                    let (now, later) = rest.split_at(n);
                    self.key.encrypt(place / SMALL, now, &mut b[full..full + n])?;
                    full += n;
                    place += n as u64;
                    rest = later;
                    if full == b.len() {
                        file.write(at, b)?;
                        at += full as u64;
                        full = 0;
                    }
                }
            }
            if full != 0 { file.write(at, &b[..full]) } else { Ok(()) }
        })
    }
}
