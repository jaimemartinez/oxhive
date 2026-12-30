// Public: RFC 8018 (PBKDF2), RFC 2104 (HMAC), FIPS 180-4 (how a message is filled up)
//! The rounds of a password. Each one is two blocks of the hash, which AWS-LC does with the instructions of the processor; the libraries that do all of
//! PBKDF2 copy much more than those two blocks in each round, or cannot be stopped.

use super::hash::Hash;
use super::slots::Stop;
use crate::Result;
use aws_lc_sys as lc;
use zeroize::Zeroize;

/// The most bytes of a block, and those of a hash.
const BLOCK: usize = 128;
const WORDS: usize = 64;
/// How many rounds go between two looks at whether to stop: well under a millisecond.
const LOOK: u32 = 1 << 10;

/// A hash whose blocks are given to it one by one.
trait Blocks {
    type State: Copy;
    /// Bytes of a block.
    const SIZE: usize;
    fn begin() -> Self::State;
    /// `block` has `SIZE` bytes.
    fn block(s: &mut Self::State, block: &[u8; BLOCK]);
    /// As much of the state as fits.
    fn put(s: &Self::State, into: &mut [u8]);
    fn wipe(s: &mut Self::State);
}

macro_rules! blocks {
    ($name:ident, $state:ident, $size:expr, $begin:ident, $block:ident) => {
        struct $name;

        impl Blocks for $name {
            type State = lc::$state;
            const SIZE: usize = $size;

            fn begin() -> Self::State {
                let mut s = std::mem::MaybeUninit::<Self::State>::zeroed();
                // SAFETY: it is a structure of numbers, for which zeros are good, and the library only fills it.
                unsafe {
                    lc::$begin(s.as_mut_ptr());
                    s.assume_init()
                }
            }

            #[inline(always)]
            fn block(s: &mut Self::State, block: &[u8; BLOCK]) {
                const { assert!($size <= BLOCK) };
                // SAFETY: it reads one block of this hash, which is not longer than `block`, and changes only the state.
                unsafe { lc::$block(s, block.as_ptr()) }
            }

            #[inline(always)]
            fn put(s: &Self::State, into: &mut [u8]) {
                for (to, word) in into.chunks_mut(size_of_val(&s.h[0])).zip(&s.h) {
                    to.copy_from_slice(&word.to_be_bytes()[..to.len()]);
                }
            }

            fn wipe(s: &mut Self::State) {
                s.h.zeroize();
            }
        }
    };
}

blocks!(Sha1, SHA_CTX, 64, SHA1_Init, SHA1_Transform);
blocks!(Sha224, SHA256_CTX, 64, SHA224_Init, SHA256_Transform);
blocks!(Sha256, SHA256_CTX, 64, SHA256_Init, SHA256_Transform);
blocks!(Sha384, SHA512_CTX, 128, SHA384_Init, SHA512_Transform);
blocks!(Sha512, SHA512_CTX, 128, SHA512_Init, SHA512_Transform);

/// Fills `key`. No: this hash is not here.
pub(super) fn derive(hash: Hash, password: &[u8], salt: &[u8], rounds: u32, key: &mut [u8], stop: &Stop) -> Result<bool> {
    match hash {
        Hash::Sha1 => of::<Sha1>(hash, password, salt, rounds, key, stop)?,
        Hash::Sha224 => of::<Sha224>(hash, password, salt, rounds, key, stop)?,
        Hash::Sha256 => of::<Sha256>(hash, password, salt, rounds, key, stop)?,
        Hash::Sha384 => of::<Sha384>(hash, password, salt, rounds, key, stop)?,
        Hash::Sha512 => of::<Sha512>(hash, password, salt, rounds, key, stop)?,
        Hash::Md5 | Hash::Ripemd160 | Hash::Sm3 => return Ok(false),
    }
    Ok(true)
}

/// All that has to be wiped.
struct Work<B: Blocks> {
    /// What the hash is after the password, in the inner and in the outer one of the HMAC.
    inner: B::State,
    outer: B::State,
    now: B::State,
    block: [u8; BLOCK],
    sum: [u8; WORDS],
}

impl<B: Blocks> Drop for Work<B> {
    fn drop(&mut self) {
        B::wipe(&mut self.inner);
        B::wipe(&mut self.outer);
        B::wipe(&mut self.now);
        self.block.zeroize();
        self.sum.zeroize();
    }
}

/// Bits of a message, as they go at its end.
fn bits(bytes: usize) -> [u8; 8] {
    (bytes as u64 * 8).to_be_bytes()
}

fn of<B: Blocks>(hash: Hash, password: &[u8], salt: &[u8], rounds: u32, key: &mut [u8], stop: &Stop) -> Result<()> {
    let (size, len) = (B::SIZE, hash.size());
    stop.check()?;
    let mut w = Work::<B> { inner: B::begin(), outer: B::begin(), now: B::begin(), block: [0; BLOCK], sum: [0; WORDS] };
    if password.len() > size {
        hash.of(&[password], &mut w.block[..len]);
    } else {
        w.block[..password.len()].copy_from_slice(password);
    }
    w.block[..size].iter_mut().for_each(|b| *b ^= 0x36);
    B::block(&mut w.inner, &w.block);
    w.block[..size].iter_mut().for_each(|b| *b ^= 0x36 ^ 0x5c);
    B::block(&mut w.outer, &w.block);
    for (n, piece) in (1u32..).zip(key.chunks_mut(len)) {
        // The first round is of the salt and the number of the piece, which may need several blocks.
        let mut first = [salt, &n.to_be_bytes(), &[0x80]].concat();
        // The number of bits has 16 bytes in the long ones.
        first.resize((first.len() + size / 8).next_multiple_of(size) - 8, 0);
        first.extend(bits(size + salt.len() + 4));
        w.now = w.inner;
        for part in first.chunks_exact(size) {
            w.block[..size].copy_from_slice(part);
            B::block(&mut w.now, &w.block);
        }
        // From here on each message is one hash, and fills up one block.
        w.block = [0; BLOCK];
        w.block[len] = 0x80;
        w.block[size - 8..size].copy_from_slice(&bits(size + len));
        B::put(&w.now, &mut w.block[..len]);
        w.now = w.outer;
        B::block(&mut w.now, &w.block);
        B::put(&w.now, &mut w.block[..len]);
        w.sum[..len].copy_from_slice(&w.block[..len]);
        for round in 1..rounds {
            if round.is_multiple_of(LOOK) {
                stop.check()?;
            }
            w.now = w.inner;
            B::block(&mut w.now, &w.block);
            B::put(&w.now, &mut w.block[..len]);
            w.now = w.outer;
            B::block(&mut w.now, &w.block);
            B::put(&w.now, &mut w.block[..len]);
            w.sum[..len].iter_mut().zip(&w.block).for_each(|(a, b)| *a ^= b);
        }
        piece.copy_from_slice(&w.sum[..piece.len()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With every length of password, salt and key around those where something changes.
    #[test]
    fn as_the_library() {
        let mut b = [0; 400];
        getrandom::fill(&mut b).unwrap();
        for hash in [Hash::Sha1, Hash::Sha224, Hash::Sha256, Hash::Sha384, Hash::Sha512] {
            for password in [0, 1, 20, 63, 64, 65, 127, 128, 129, 200] {
                for salt in [0, 8, 32, 50, 51, 52, 59, 60, 61, 107, 108, 123, 124, 130] {
                    for (rounds, len) in [(1, 64), (2, 20), (3, 129), (LOOK + 1, 16)] {
                        let (password, salt) = (&b[..password], &b[200..200 + salt]);
                        let (mut ours, mut theirs) = (vec![0; len], vec![0; len]);
                        assert!(derive(hash, password, salt, rounds, &mut ours, &Stop::default()).unwrap());
                        hash.by_the_library(password, salt, rounds, &mut theirs, &Stop::default()).unwrap();
                        assert_eq!(ours, theirs, "{hash:?} {} {} {rounds}", password.len(), salt.len());
                    }
                }
            }
        }
        assert!(!derive(Hash::Sm3, b"a", b"b", 1, &mut [0; 8], &Stop::default()).unwrap());
    }
}
