// Public: docs/interop/qcow2.txt of QEMU, the description of the format
// Spec: docs/engine-specs/LUKS.md
//! The encryption of the clusters of a qcow2 image: with LUKS, or with the old way, which is only here to read what there is and to try that it is read.

use super::change::Change;
use super::cipher::{Cipher, Key, Mode, SECTOR, Spec, Vector};
use super::coder::Coder;
use super::course::{Stop, one_by_one};
use super::disk::inside;
use super::luks::Header;
use super::options::{Wanted, missing};
use super::slots::{Made, Place};
use super::{Hidden, secret};
use crate::Result;
use crate::bytes::Bytes;
use std::fmt;
use std::sync::{Arc, Mutex};

/// What reads and writes the clusters of an image that is open.
pub struct Crypt {
    coder: Coder,
    /// The vectors count the sectors of the disk, and not those of the file.
    guest: bool,
    changing: Mutex<()>,
}

/// The first 16 bytes of the password, or what there is of them and zeros. A wrong one gives noise, and nobody can tell.
fn old_key(id: Option<&str>) -> Result<Key> {
    let password = secret::password(id.ok_or_else(|| missing("encrypt."))?)?;
    let mut key = Hidden::new(16);
    let n = password.len().min(16);
    key[..n].copy_from_slice(&password[..n]);
    Key::new(&Spec { cipher: Cipher::Aes, size: 16, mode: Mode::Cbc, vector: Vector::Plain64 }, &key)
}

impl Crypt {
    /// Of an image whose header says that its keys are at `at`.
    pub fn luks(file: &dyn Bytes, at: u64, len: u64, secret: Option<&str>, stop: &Stop) -> Result<Self> {
        Ok(Self { coder: Coder::new(Arc::new(inside(file, at, len, secret, stop)?)), guest: false, changing: Mutex::default() })
    }

    #[cfg(test)]
    pub(super) fn coder_of_test(&self) -> &Coder {
        &self.coder
    }

    pub fn old(secret: Option<&str>) -> Result<Self> {
        Ok(Self { coder: Coder::new(Arc::new(old_key(secret)?)), guest: true, changing: Mutex::default() })
    }

    /// Any bytes. `host`: where they are in the file; `guest`: in the disk.
    pub fn read(&self, file: &dyn Bytes, host: u64, guest: u64, into: &mut [u8]) -> Result<()> {
        self.coder.read(file, host, if self.guest { guest } else { host }, into)
    }

    /// All the parts, one after another. Each is of whole sectors.
    pub fn write(&self, file: &dyn Bytes, host: u64, guest: u64, parts: &[&[u8]]) -> Result<()> {
        self.coder.write(file, host, if self.guest { guest } else { host }, parts)
    }

    /// Whether those bytes of the disk are whole sectors.
    pub fn is_whole(at: u64, len: usize) -> bool {
        at.is_multiple_of(SECTOR as u64) && len.is_multiple_of(SECTOR)
    }

    /// Another password, or one less. The keys are where `luks` was told.
    pub fn change_keys(&self, file: &dyn Bytes, at: u64, len: u64, change: &Change, force: bool, stop: &Stop) -> Result<()> {
        let _one = one_by_one(&self.changing, stop)?;
        let p = Place { file, base: at, len };
        change.apply(&mut p.header(false)?, &p, self.coder.key(), force, stop)
    }

    /// The header of LUKS of an image, to say what it has.
    pub fn header(file: &dyn Bytes, at: u64, len: u64) -> Result<Header> {
        Place { file, base: at, len }.header(false)
    }
}

/// The encryption of an image that is going to be made.
#[derive(Clone, Debug)]
pub enum New {
    /// Refused by whoever asks a person, except to try that old images are read.
    Old,
    Luks(Arc<Made>),
}

impl New {
    /// The secret is looked for, and the keys are made.
    pub fn old(id: Option<&str>) -> Result<Self> {
        old_key(id).map(|_| Self::Old)
    }

    pub fn luks(wanted: &Wanted, stop: &Stop) -> Result<Self> {
        Ok(Self::Luks(Arc::new(wanted.make(false, stop)?)))
    }
}

impl fmt::Debug for Crypt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}
