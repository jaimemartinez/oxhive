// Public: RFC 8017, "PKCS #1: RSA Cryptography Specifications"
//! RSA of AWS-LC, called directly: its own crate for Rust does not give it without padding, which is what most guests ask for. This is the only place that does it.
#![allow(unsafe_code)]
use aws_lc_sys as lc;

/// The longest key: with one longer, a guest would hold a processor for seconds with a few bytes.
pub const LONGEST: usize = 8192 / 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Padding {
    None,
    /// PKCS#1. The hash is only for what is signed; without one, what is signed is as it comes.
    Pkcs1(Option<Hash>),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hash {
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Sha224,
}
impl Hash {
    /// Its number for the library, and its bytes.
    fn known(self) -> (i32, usize) {
        match self {
            Hash::Md5 => (lc::NID_md5, 16),
            Hash::Sha1 => (lc::NID_sha1, 20),
            Hash::Sha224 => (lc::NID_sha224, 28),
            Hash::Sha256 => (lc::NID_sha256, 32),
            Hash::Sha384 => (lc::NID_sha384, 48),
            Hash::Sha512 => (lc::NID_sha512, 64),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum No {
    /// It cannot be done.
    Wrong,
    /// The signature is not that of what was signed.
    Rejected,
}

pub struct Rsa {
    key: *mut lc::RSA,
    private: bool,
    padding: Padding,
}
// SAFETY: it is not tied to the thread that made it, and the library lets several use a key that nobody changes.
unsafe impl Send for Rsa {}
// SAFETY: the same.
unsafe impl Sync for Rsa {}

impl Drop for Rsa {
    fn drop(&mut self) {
        // SAFETY: it was made by the library and nobody has it any more. The library wipes it.
        unsafe { lc::RSA_free(self.key) }
    }
}

/// One of the four that give bytes: key, how many it wrote, where, the most, from where, how many, padding.
type Call = unsafe extern "C" fn(*mut lc::RSA, *mut usize, *mut u8, usize, *const u8, usize, i32) -> i32;

/// What it said, and its list of errors is left empty.
fn good(said: i32) -> Result<(), No> {
    if said == 1 {
        return Ok(());
    }
    // SAFETY: it only empties the list of errors of this thread.
    unsafe { lc::ERR_clear_error() };
    Err(No::Wrong)
}

impl Rsa {
    /// From the DER of PKCS#1.
    pub fn new(private: bool, key: &[u8], padding: Padding) -> Result<Rsa, No> {
        let read = if private { lc::RSA_private_key_from_bytes } else { lc::RSA_public_key_from_bytes };
        // SAFETY: it reads so many bytes of `key`, and keeps none of them.
        let key = unsafe { read(key.as_ptr(), key.len()) };
        if key.is_null() {
            good(0)?;
        }
        let rsa = Rsa { key, private, padding };
        // SAFETY: the key is there. This looks at whether its numbers go together.
        good(unsafe { lc::RSA_check_key(rsa.key) })?;
        if rsa.size() > LONGEST { Err(No::Wrong) } else { Ok(rsa) }
    }
    /// The bytes of its modulus, which are those of all that it writes at the most.
    pub fn size(&self) -> usize {
        // SAFETY: the key is there until `drop`.
        unsafe { lc::RSA_size(self.key) as usize }
    }
    fn call(&self, call: Call, from: &[u8], padded: bool) -> Result<Vec<u8>, No> {
        let mut to = vec![0; self.size()];
        let mut len = 0;
        let how = if padded { lc::RSA_PKCS1_PADDING } else { lc::RSA_NO_PADDING };
        // SAFETY: it reads `from.len()` bytes of `from` and writes `to.len()` at the most in `to`, which are apart.
        good(unsafe { call(self.key, &mut len, to.as_mut_ptr(), to.len(), from.as_ptr(), from.len(), how) })?;
        to.truncate(len);
        Ok(to)
    }
    /// Without padding, one that is shorter than the modulus is a number with zeros before it.
    fn whole(&self, from: &[u8]) -> Result<Vec<u8>, No> {
        let before = self.size().checked_sub(from.len()).ok_or(No::Wrong)?;
        let mut all = vec![0; before];
        all.extend(from);
        Ok(all)
    }
    fn padded(&self) -> bool {
        self.padding != Padding::None
    }
    pub fn encrypt(&self, from: &[u8]) -> Result<Vec<u8>, No> {
        if self.padded() { self.call(lc::RSA_encrypt, from, true) } else { self.call(lc::RSA_encrypt, &self.whole(from)?, false) }
    }
    pub fn decrypt(&self, from: &[u8]) -> Result<Vec<u8>, No> {
        if !self.private {
            return Err(No::Wrong);
        }
        self.call(lc::RSA_decrypt, &self.whole(from)?, self.padded())
    }
    pub fn sign(&self, digest: &[u8]) -> Result<Vec<u8>, No> {
        if !self.private {
            return Err(No::Wrong);
        }
        let hash = match self.padding {
            Padding::None => return self.call(lc::RSA_sign_raw, &self.whole(digest)?, false),
            Padding::Pkcs1(None) => return self.call(lc::RSA_sign_raw, digest, true),
            Padding::Pkcs1(Some(hash)) => hash.known(),
        };
        if digest.len() != hash.1 {
            return Err(No::Wrong);
        }
        let mut to = vec![0; self.size()];
        let mut len = 0;
        // SAFETY: it reads the digest, whose length was looked at, and writes as many bytes as the modulus has.
        good(unsafe { lc::RSA_sign(hash.0, digest.as_ptr(), digest.len(), to.as_mut_ptr(), &mut len, self.key) })?;
        to.truncate(len as usize);
        Ok(to)
    }
    pub fn verify(&self, signature: &[u8], digest: &[u8]) -> Result<(), No> {
        if let Padding::Pkcs1(Some(hash)) = self.padding {
            let (number, len) = hash.known();
            if digest.len() != len {
                return Err(No::Wrong);
            }
            // SAFETY: it only reads both, with their lengths.
            return good(unsafe { lc::RSA_verify(number, digest.as_ptr(), digest.len(), signature.as_ptr(), signature.len(), self.key) }).map_err(|_| No::Rejected);
        }
        let said = self.call(lc::RSA_verify_raw, &self.whole(signature)?, self.padded()).map_err(|_| No::Rejected)?;
        let same = if self.padded() { said == digest } else { said == self.whole(digest)? };
        if same { Ok(()) } else { Err(No::Rejected) }
    }
}

/// A key of so many bits for the tests: the private one and the public one, as a guest gives them.
#[cfg(test)]
pub(crate) fn made(bits: i32) -> (Vec<u8>, Vec<u8>) {
    let written = |write: unsafe extern "C" fn(*mut *mut u8, *mut usize, *const lc::RSA) -> i32, key: *const lc::RSA| {
        let (mut at, mut len) = (std::ptr::null_mut(), 0);
        // SAFETY: it makes the bytes and says how many they are; they are copied and then given back.
        unsafe {
            assert_eq!(write(&mut at, &mut len, key), 1);
            let all = std::slice::from_raw_parts(at, len).to_vec();
            lc::OPENSSL_free(at.cast());
            all
        }
    };
    // SAFETY: the key is used only here, and let go of at the end.
    unsafe {
        let key = lc::RSA_new();
        assert_eq!(lc::RSA_generate_key_fips(key, bits, std::ptr::null_mut()), 1);
        let both = (written(lc::RSA_private_key_to_bytes, key), written(lc::RSA_public_key_to_bytes, key));
        lc::RSA_free(key);
        both
    }
}
