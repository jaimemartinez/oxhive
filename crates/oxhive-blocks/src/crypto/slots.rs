// Public: LUKS On-Disk Format Specification 1.2.3
// Spec: docs/engine-specs/LUKS.md
//! The slots: how a password gives the key of the disk, and how one is added or taken away.
//!
//! **Order of the writes.** To add a password: what the slot keeps, a flush, the header that says that it is in use, a flush. To take one away: the header that
//! says that it is free, a flush, random bytes over what it kept, a flush. So whenever the power goes, every password that was in use before and is not the
//! one that goes away opens the disk. A slot in use is never written over: to change a password, the new one goes in a free slot and then the old one is
//! taken away, so one of the two always opens it.

use super::cipher::{Key, SECTOR, Spec};
use super::hash::Hash;
use super::hidden::{Hidden, random};
use super::luks::{FIRST, HEADER, Header, SLOTS, STRIPES, Slot, material, slot_room};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::{Error, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use subtle::ConstantTimeEq;

/// To leave a long work before it ends, from another thread: what makes a key from a password is made to take long, and a header made to do harm may ask for
/// hours. So none of it goes in a thread that serves a guest. What was stopped gives an error with the code [`ECANCELED`], and no other does.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Relaxed);
    }
    #[inline(always)]
    pub(super) fn asked(&self) -> bool {
        self.0.load(Relaxed)
    }
    pub(super) fn check(&self) -> Result<()> {
        if self.asked() { Err(Error::new(ECANCELED, "The work was stopped")) } else { Ok(()) }
    }
}

pub const ECANCELED: i32 = 125;

/// Mixes a stripe with the hash, as the document says: each piece of the size of the hash, with its number in front.
fn diffuse(hash: Hash, b: &mut [u8]) {
    let mut out = [0; 64];
    for (i, piece) in b.chunks_mut(hash.size()).enumerate() {
        let out = &mut out[..piece.len()];
        hash.of(&[&(i as u32).to_be_bytes(), piece], out);
        piece.copy_from_slice(out);
    }
    zeroize::Zeroize::zeroize(&mut out[..]);
}

fn mix(d: &mut [u8], with: &[u8]) {
    d.iter_mut().zip(with).for_each(|(a, b)| *a ^= b);
}

/// The key in 4000 parts, all of which are needed to have it back: so that erasing any of them is enough.
pub(super) fn split(hash: Hash, key: &[u8]) -> Result<Hidden> {
    let mut all = Hidden::new(material(key.len()));
    let last = key.len() * (STRIPES as usize - 1);
    random(&mut all[..last])?;
    let mut d = Hidden::new(key.len());
    for s in all[..last].chunks_exact(key.len()) {
        mix(&mut d, s);
        diffuse(hash, &mut d);
    }
    mix(&mut d, key);
    all[last..last + key.len()].copy_from_slice(&d);
    Ok(all)
}

pub(super) fn join(hash: Hash, all: &[u8], len: usize) -> Hidden {
    let last = len * (STRIPES as usize - 1);
    let mut d = Hidden::new(len);
    for s in all[..last].chunks_exact(len) {
        mix(&mut d, s);
        diffuse(hash, &mut d);
    }
    mix(&mut d, &all[last..last + len]);
    d
}

/// Rounds for `milliseconds` of this processor, for a key of `len` bytes.
fn rounds(hash: Hash, len: usize, milliseconds: u64, part: u64) -> Result<u32> {
    scaled(hash.speed()? / len.div_ceil(hash.size()) as u64, milliseconds, part)
}

/// As many as fit in a header, and not less than 1000.
pub(super) fn scaled(speed: u64, milliseconds: u64, part: u64) -> Result<u32> {
    let out = |text: String| Error::new(ERANGE, format!("PBKDF iterations {text}: Numerical result out of range"));
    let n = speed.checked_mul(milliseconds).ok_or_else(|| out(format!("{speed} too large to scale")))? / 1000 / part;
    u32::try_from(n.max(1000)).map_err(|_| out(format!("{n} larger than {}", u32::MAX)))
}

/// Where the header of LUKS is: a file, from `base`.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    pub file: &'a dyn Bytes,
    pub base: u64,
    /// Nothing is written beyond it: something else is there.
    pub len: u64,
}

impl Place<'_> {
    /// Where in the file, for so many bytes. The base may come from an image, and say anything.
    fn at(&self, at: u64, len: usize) -> Result<u64> {
        let place = self.base.checked_add(at).ok_or(Error::code(EINVAL))?;
        place.checked_add(len as u64).filter(|&end| end <= i64::MAX as u64).ok_or(Error::code(EINVAL))?;
        Ok(place)
    }

    fn read(&self, at: u64, b: &mut [u8]) -> Result<()> {
        self.file.read(self.at(at, b.len())?, b)
    }

    pub fn header(&self, apart: bool) -> Result<Header> {
        let mut b = [0; HEADER];
        self.read(0, &mut b).map_err(|e| e.at("Unable to read LUKS header"))?;
        Header::parse(&b, apart)
    }

    fn write(&self, at: u64, b: &[u8]) -> Result<()> {
        if at.checked_add(b.len() as u64).is_none_or(|end| end > self.len) {
            return Err(Error::invalid("The LUKS header does not fit where it is"));
        }
        self.file.write(self.at(at, b.len())?, b)
    }
}

impl Slot {
    fn begins(&self) -> u64 {
        u64::from(self.at) * SECTOR as u64
    }
}

impl Header {
    /// The key that this password opens in that slot, if it is that one.
    fn try_slot(&self, p: &Place, slot: &Slot, password: &[u8], stop: &Stop) -> Result<Option<Key>> {
        let len = self.spec.key_size();
        let derived = self.hash.derive(password, &slot.salt, slot.rounds, len, stop)?;
        let mut stored = vec![0; material(len)];
        p.read(slot.begins(), &mut stored).map_err(|e| e.at("Failed to read key material"))?;
        let mut parts = Hidden::new(stored.len());
        // Two equal halves are refused by the library, and are not of anybody's password.
        Key::new(&self.spec, &derived)?.decrypt(0, &mut stored, &mut parts)?;
        let key = join(self.hash, &parts, len);
        let digest = self.hash.derive(&key, &self.digest_salt, self.digest_rounds, self.digest.len(), stop)?;
        if bool::from(digest[..].ct_eq(&self.digest)) { Key::new(&self.spec, &key).map(Some) } else { Ok(None) }
    }

    /// The key of the disk, with any password that opens it.
    pub(super) fn unlock(&self, p: &Place, password: &[u8], stop: &Stop) -> Result<Key> {
        for s in self.slots.iter().filter(|s| s.active) {
            if let Some(key) = self.try_slot(p, s, password, stop)? {
                return Ok(key);
            }
        }
        Err(Error::new(EPERM, "Invalid password, cannot unlock any keyslot"))
    }

    /// The slots that this password opens, of all or only of one.
    pub(super) fn opens(&self, p: &Place, only: Option<usize>, password: &[u8], stop: &Stop) -> Result<Vec<usize>> {
        let mut found = Vec::new();
        for (i, s) in self.slots.iter().enumerate().filter(|(i, s)| s.active && only.is_none_or(|n| n == *i)) {
            if self.try_slot(p, s, password, stop)?.is_some() {
                found.push(i);
            }
        }
        Ok(found)
    }

    /// Fills the slot in memory, and gives what has to be kept in the file for it, already encrypted.
    fn fill(&mut self, i: usize, key: &[u8], password: &[u8], milliseconds: u64, stop: &Stop) -> Result<Vec<u8>> {
        let rounds = rounds(self.hash, key.len(), milliseconds, 1)?;
        let s = &mut self.slots[i];
        random(&mut s.salt)?;
        s.rounds = rounds;
        s.active = true;
        let derived = self.hash.derive(password, &s.salt, rounds, key.len(), stop)?;
        let parts = split(self.hash, key)?;
        let mut stored = vec![0; parts.len()];
        Key::new(&self.spec, &derived)?.encrypt(0, &parts, &mut stored)?;
        Ok(stored)
    }

    /// Whether so much time can be written in the header.
    pub(super) fn takes(&self, i: usize, milliseconds: u64) -> Result<()> {
        rounds(self.hash, self.spec.key_size(), milliseconds, 1).map(drop).map_err(|e| e.hint(format!("Failed to write to keyslot {i}")))
    }

    /// Another password, in a slot that is free. What is in memory changes only if all was written.
    pub(super) fn add(&mut self, p: &Place, i: usize, key: &Key, password: &[u8], milliseconds: u64, stop: &Stop) -> Result<()> {
        if self.slots[i].active {
            return Err(Error::invalid(format!("Refusing to overwrite active keyslot {i} - please erase it first")));
        }
        self.takes(i, milliseconds)?;
        let mut new = self.clone();
        let stored = new.fill(i, &key.key, password, milliseconds, stop)?;
        p.write(new.slots[i].begins(), &stored).map_err(|e| e.at("Failed to write key material"))?;
        p.file.sync()?;
        p.write(0, &new.encode()).map_err(|e| e.at("Unable to write LUKS header"))?;
        p.file.sync()?;
        *self = new;
        Ok(())
    }

    /// Whoever has a copy of the header of before cannot open the disk with the password of that slot any more. On an SSD the old bytes may still be somewhere.
    pub(super) fn erase(&mut self, p: &Place, i: usize) -> Result<()> {
        let mut noise = vec![0; material(self.spec.key_size())];
        random(&mut noise)?;
        let mut new = self.clone();
        new.slots[i] = Slot { at: self.slots[i].at, stripes: STRIPES, ..Slot::default() };
        let freed = p.write(0, &new.encode()).and_then(|()| p.file.sync()).map_err(|e| e.at("Unable to write LUKS header"));
        if freed.is_ok() {
            *self = new;
        }
        // What the slot kept goes away also if the header could not be written.
        let gone = p.write(self.slots[i].begins(), &noise).and_then(|()| p.file.sync()).map_err(|e| e.at("Failed to erase key material"));
        freed.and(gone)
    }
}

/// A new disk that is not written yet: what goes before its data.
#[derive(Clone, Debug)]
pub struct Made {
    pub(super) header: Header,
    /// What the first slot keeps.
    stored: Vec<u8>,
}

/// From where on is the data of a disk with a key of that length.
pub(super) fn payload(key: usize) -> u64 {
    FIRST + SLOTS as u64 * slot_room(key)
}

impl Made {
    /// `mode`: as it is in the header.
    pub(super) fn new(spec: Spec, mode: String, hash: Hash, milliseconds: u64, password: &[u8], apart: bool, stop: &Stop) -> Result<Self> {
        let len = spec.key_size();
        let mut key = Hidden::random(len)?;
        while spec.mode == super::cipher::Mode::Xts && bool::from(key[..len / 2].ct_eq(&key[len / 2..])) {
            random(&mut key)?;
        }
        let mut digest_salt = [0; 32];
        random(&mut digest_salt)?;
        let digest_rounds = rounds(hash, 20, milliseconds, 8)?;
        // It is known now that these are too many, and not after making the others.
        rounds(hash, len, milliseconds, 1)?;
        let digest = hash.derive(&key, &digest_salt, digest_rounds, 20, stop)?;
        let slot = |i: usize| Slot { at: ((FIRST + i as u64 * slot_room(len)) / SECTOR as u64) as u32, stripes: STRIPES, ..Slot::default() };
        let mut header = Header {
            spec,
            mode,
            hash,
            payload: if apart { 0 } else { (payload(len) / SECTOR as u64) as u32 },
            digest: digest[..].try_into().expect("as long as it was asked for"),
            digest_salt,
            digest_rounds,
            uuid: uuid()?,
            slots: std::array::from_fn(slot),
        };
        let stored = header.fill(0, &key, password, milliseconds, stop)?;
        Ok(Self { header, stored })
    }

    /// Bytes that go before the data.
    pub fn before(&self) -> u64 {
        payload(self.header.spec.key_size())
    }

    /// At `base` of a file, where all reads as zeros. The header goes last, and all is on the drive when it returns.
    pub fn write(&self, file: &dyn Bytes, base: u64) -> Result<()> {
        let p = Place { file, base, len: self.before() };
        p.write(self.header.slots[0].begins(), &self.stored).map_err(|e| e.at("Failed to write key material"))?;
        file.sync()?;
        p.write(0, &self.header.encode()).map_err(|e| e.at("Unable to write LUKS header"))?;
        file.sync()
    }
}

/// Of random numbers, version 4, as text.
fn uuid() -> Result<[u8; 40]> {
    use std::fmt::Write;
    let mut b = [0; 16];
    random(&mut b)?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let mut text = String::new();
    for (i, n) in b.iter().enumerate() {
        let dash = if matches!(i, 4 | 6 | 8 | 10) { "-" } else { "" };
        let _ = write!(text, "{dash}{n:02x}");
    }
    let mut all = [0; 40];
    all[..36].copy_from_slice(text.as_bytes());
    Ok(all)
}
