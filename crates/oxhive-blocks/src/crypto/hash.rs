// Public: LUKS On-Disk Format Specification 1.2.3, and RFC 8018
//! The hashes, and how a password becomes a key. The hashes are of the crates of RustCrypto; the rounds of a password, of `rounds` for those that AWS-LC has.

use super::course::{Course, Going};
use super::hidden::Hidden;
use super::rounds::{self, LOOK};
use crate::error::code::EIO;
use crate::{Error, Result};
use hmac::{Hmac, KeyInit};
use md5::Md5;
use pbkdf2::pbkdf2;
use ripemd::Ripemd160;
use sha1::Sha1;
use sha2::digest::array::Array;
use sha2::digest::{Digest, FixedOutput, InvalidLength, OutputSizeUser, Update, common::KeySizeUser};
use sha2::{Sha224, Sha256, Sha384, Sha512};
use sm3::Sm3;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Md5,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Ripemd160,
    Sm3,
}

/// `$body` with `$d` as the type of the hash.
macro_rules! with {
    ($hash:expr, $d:ident => $body:expr) => {
        match $hash {
            Hash::Md5 => {
                type $d = Md5;
                $body
            }
            Hash::Sha1 => {
                type $d = Sha1;
                $body
            }
            Hash::Sha224 => {
                type $d = Sha224;
                $body
            }
            Hash::Sha256 => {
                type $d = Sha256;
                $body
            }
            Hash::Sha384 => {
                type $d = Sha384;
                $body
            }
            Hash::Sha512 => {
                type $d = Sha512;
                $body
            }
            Hash::Ripemd160 => {
                type $d = Ripemd160;
                $body
            }
            Hash::Sm3 => {
                type $d = Sm3;
                $body
            }
        }
    };
}

impl Hash {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "md5" => Self::Md5,
            "sha1" => Self::Sha1,
            "sha224" => Self::Sha224,
            "sha256" => Self::Sha256,
            "sha384" => Self::Sha384,
            "sha512" => Self::Sha512,
            "ripemd160" => Self::Ripemd160,
            "sm3" => Self::Sm3,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha224 => "sha224",
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
            Self::Ripemd160 => "ripemd160",
            Self::Sm3 => "sm3",
        }
    }

    pub fn size(self) -> usize {
        with!(self, D => <D as Digest>::output_size())
    }

    /// Of `parts`, one after another. `into` has the size of the hash, or less: what is left over is not wanted.
    pub(super) fn of(self, parts: &[&[u8]], into: &mut [u8]) {
        with!(self, D => {
            let mut d = <D as Digest>::new();
            for p in parts {
                Digest::update(&mut d, p);
            }
            let mut out = Digest::finalize(d);
            into.copy_from_slice(&out[..into.len()]);
            zeroize::Zeroize::zeroize(&mut out[..]);
        });
    }

    /// PBKDF2 with HMAC of this hash. An error if it was told to stop.
    pub(super) fn derive(self, password: &[u8], salt: &[u8], rounds: u32, len: usize, course: &Course) -> Result<Hidden> {
        self.go(password, salt, rounds, len, course.begin()?)
    }

    fn go(self, password: &[u8], salt: &[u8], rounds: u32, len: usize, going: Going) -> Result<Hidden> {
        let mut key = Hidden::new(len);
        if !rounds::derive(self, password, salt, rounds, &mut key, &going)? {
            self.by_the_library(password, salt, rounds, &mut key, going)?;
        }
        Ok(key)
    }

    /// How many times the password is hashed, to compare one work with another.
    pub(super) fn work(self, rounds: u32, len: usize) -> u64 {
        u64::from(rounds) * len.div_ceil(self.size()) as u64
    }

    /// For those that `rounds` does not have, and to compare it with.
    pub(super) fn by_the_library(self, password: &[u8], salt: &[u8], rounds: u32, key: &mut [u8], going: Going) -> Result<()> {
        let looks = Rc::new(Looks { going, rounds: Cell::new(0), stopped: Cell::new(None) });
        LOOKS.with(|l| *l.borrow_mut() = Some(looks.clone()));
        let done = catch_unwind(AssertUnwindSafe(|| with!(self, D => pbkdf2::<Stoppable<Hmac<D>>>(password, salt, rounds, key))));
        LOOKS.with(|l| *l.borrow_mut() = None);
        if let Some(why) = looks.stopped.take() {
            return Err(why);
        }
        match done {
            Ok(done) => done.map_err(|_| Error::code(EIO)),
            Err(other) => resume_unwind(other),
        }
    }

    /// The rounds that this processor does in a second of its own time, for as many bytes as one hash gives.
    pub(super) fn speed(self) -> Result<u64> {
        static KNOWN: Mutex<[u64; 8]> = Mutex::new([0; 8]);
        // One at a time: two at once would slow each other.
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        if known[self as usize] != 0 {
            return Ok(known[self as usize]);
        }
        let mut rounds = 1 << 12;
        loop {
            let before = processor_time();
            self.go(b"password", b"salt", rounds, self.size(), Course::alone())?;
            let took = processor_time().saturating_sub(before);
            if took >= 20_000_000 || rounds >= 1 << 30 {
                known[self as usize] = (u128::from(rounds) * 1_000_000_000 / u128::from(took.max(1))) as u64;
                return Ok(known[self as usize]);
            }
            rounds *= 2;
        }
    }
}

/// In nanoseconds, of this thread alone.
#[cfg(unix)]
pub(super) fn processor_time() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it only fills the structure that is given to it.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

#[cfg(not(unix))]
pub(super) fn processor_time() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

thread_local! {
    /// The library makes the HMAC by itself from the password, so what stops it cannot be given to it.
    static LOOKS: RefCell<Option<Rc<Looks>>> = const { RefCell::new(None) };
}

struct Looks {
    going: Going,
    rounds: Cell<u32>,
    stopped: Cell<Option<Error>>,
}

/// An HMAC that goes away from the library in the middle of its rounds once it is told to stop, so that those that a header asks for do not hold anybody. There
/// is no other way out of there, and nothing is told: no panic hook is called.
#[derive(Clone)]
struct Stoppable<M> {
    mac: M,
    /// It is copied in each round, which costs nothing this way.
    looks: Option<Rc<Looks>>,
}

impl<M: KeySizeUser> KeySizeUser for Stoppable<M> {
    type KeySize = M::KeySize;
}

impl<M: KeyInit> KeyInit for Stoppable<M> {
    fn new(key: &Array<u8, Self::KeySize>) -> Self {
        Self { mac: M::new(key), looks: LOOKS.with(|l| l.borrow().clone()) }
    }
    fn new_from_slice(key: &[u8]) -> std::result::Result<Self, InvalidLength> {
        Ok(Self { mac: M::new_from_slice(key)?, looks: LOOKS.with(|l| l.borrow().clone()) })
    }
}

impl<M: Update> Update for Stoppable<M> {
    #[inline(always)]
    fn update(&mut self, data: &[u8]) {
        self.mac.update(data);
    }
}

impl<M: OutputSizeUser> OutputSizeUser for Stoppable<M> {
    type OutputSize = M::OutputSize;
}

impl<M: FixedOutput> FixedOutput for Stoppable<M> {
    #[inline(always)]
    fn finalize_into(self, out: &mut Array<u8, Self::OutputSize>) {
        if let Some(l) = &self.looks {
            l.rounds.set(l.rounds.get() + 1);
            if l.rounds.get() == LOOK {
                l.rounds.set(0);
                if let Err(why) = l.going.look(LOOK) {
                    l.stopped.set(Some(why));
                    resume_unwind(Box::new("stopped"));
                }
            }
        }
        self.mac.finalize_into(out);
    }
}
