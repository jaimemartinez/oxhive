// Own
//! AES of AWS-LC, with whatever the processor has for it. Its own crate for Rust has no XTS, so it is called directly: this is the only place that does it.

use super::cipher::{Engine, IV, SECTOR};
use super::hidden::{Hidden, keep_in_memory};
use crate::error::code::EIO;
use crate::{Error, Result};
use aws_lc_sys as lc;
use std::ptr::{null, null_mut};
use std::sync::Mutex;

/// One with its key ready, for one way and for one thread at a time.
struct Context(*mut lc::EVP_CIPHER_CTX);

// SAFETY: it is not tied to the thread that made it, and only one uses it at a time: it is always owned.
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: it was made by the library and nobody has it any more. The library wipes the keys.
        unsafe { lc::EVP_CIPHER_CTX_free(self.0) }
    }
}

pub(super) struct Aes {
    kind: unsafe extern "C" fn() -> *const lc::EVP_CIPHER,
    key: Hidden,
    /// Those that nobody is using, to decrypt and to encrypt.
    free: [Mutex<Vec<Context>>; 2],
}

/// More than these are not kept.
const KEPT: usize = 16;

impl Aes {
    /// None: the library does not have that one.
    pub fn new(xts: bool, key: &[u8]) -> Result<Option<Self>> {
        let kind = match (xts, key.len()) {
            (true, 64) => lc::EVP_aes_256_xts,
            (false, 16) => lc::EVP_aes_128_cbc,
            (false, 24) => lc::EVP_aes_192_cbc,
            (false, 32) => lc::EVP_aes_256_cbc,
            _ => return Ok(None),
        };
        let aes = Self { kind, key: Hidden::of(key), free: Default::default() };
        // A key that it does not take is known now.
        let first = aes.context(true)?;
        aes.give(true, first);
        Ok(Some(aes))
    }

    fn context(&self, encrypt: bool) -> Result<Context> {
        if let Some(c) = self.free[usize::from(encrypt)].lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Ok(c);
        }
        // SAFETY: the key has the length that this cipher reads, which `new` has seen to, and the context is used only if it was made.
        unsafe {
            let c = Context(lc::EVP_CIPHER_CTX_new());
            if c.0.is_null() || lc::EVP_CipherInit_ex(c.0, (self.kind)(), null_mut(), self.key.as_ptr(), null(), i32::from(encrypt)) != 1 {
                lc::ERR_clear_error();
                return Err(Error::new(EIO, "The key of the disk cannot be used"));
            }
            lc::EVP_CIPHER_CTX_set_padding(c.0, 0);
            if let Some(inner) = c.0.as_ref().filter(|i| !i.cipher_data.is_null()) {
                // The keys of each round, and nothing else worth naming: less than 16 times the key.
                keep_in_memory(inner.cipher_data.cast(), self.key.len() * 16);
            }
            Ok(c)
        }
    }

    fn give(&self, encrypt: bool, c: Context) {
        let mut free = self.free[usize::from(encrypt)].lock().unwrap_or_else(|e| e.into_inner());
        if free.len() < KEPT {
            free.push(c);
        }
    }

    fn copy(&self, encrypt: bool, from: &[u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        debug_assert!(from.len() == to.len() && from.len().is_multiple_of(SECTOR));
        let c = self.context(encrypt)?;
        for (from, to) in from.as_chunks::<SECTOR>().0.iter().zip(to.as_chunks_mut::<SECTOR>().0) {
            let iv = iv();
            let mut done = 0;
            // SAFETY: both ciphers read 16 bytes of `iv`; as many bytes as go in come out, as they are whole blocks and there is no padding, and `to` has
            // that length.
            let good = unsafe {
                lc::EVP_CipherInit_ex(c.0, null(), null_mut(), null(), iv.as_ptr(), -1) == 1
                    && lc::EVP_CipherUpdate(c.0, to.as_mut_ptr(), &mut done, from.as_ptr(), SECTOR as i32) == 1
            };
            if !good || done != SECTOR as i32 {
                // SAFETY: it only empties the list of errors of this thread.
                unsafe { lc::ERR_clear_error() };
                return Err(Error::code(EIO));
            }
        }
        self.give(encrypt, c);
        Ok(())
    }
}

impl Engine for Aes {
    fn decrypt(&self, from: &mut [u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        self.copy(false, from, to, iv)
    }

    fn encrypt(&self, from: &[u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        self.copy(true, from, to, iv)
    }
}
