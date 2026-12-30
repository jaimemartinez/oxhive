// Public: RFC 8018 (PBKDF2), RFC 2104 (HMAC), FIPS 180-4 (how a message is filled up)
//! The rounds of a password. Each one is two blocks of the hash, which AWS-LC does with the instructions of the processor; the libraries that do all of
//! PBKDF2 copy much more than those two blocks in each round, or cannot be stopped.

use super::course::Going;
use super::hash::Hash;
use super::two::{self, Two, Words};
use crate::Result;
use aws_lc_sys as lc;
use zeroize::Zeroize;

/// The most bytes of a block, and those of a hash.
const BLOCK: usize = 128;
const WORDS: usize = 64;
/// How many rounds go between two looks at whether to stop: well under a millisecond.
pub(super) const LOOK: u32 = 1 << 10;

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
    /// The state in words, for a hash of which two can be done at once.
    const WORDS: Option<fn(&Self::State) -> Words>;
}

macro_rules! blocks {
    ($name:ident, $state:ident, $size:expr, $begin:ident, $block:ident, $words:expr) => {
        struct $name;

        impl Blocks for $name {
            type State = lc::$state;
            const SIZE: usize = $size;
            const WORDS: Option<fn(&Self::State) -> Words> = $words;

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

blocks!(Sha1, SHA_CTX, 64, SHA1_Init, SHA1_Transform, None);
blocks!(Sha224, SHA256_CTX, 64, SHA224_Init, SHA256_Transform, None);
blocks!(Sha256, SHA256_CTX, 64, SHA256_Init, SHA256_Transform, Some(|s| s.h));
blocks!(Sha384, SHA512_CTX, 128, SHA384_Init, SHA512_Transform, None);
blocks!(Sha512, SHA512_CTX, 128, SHA512_Init, SHA512_Transform, None);

/// Fills `key`. No: this hash is not here.
pub(super) fn derive(hash: Hash, password: &[u8], salt: &[u8], rounds: u32, key: &mut [u8], going: &Going) -> Result<bool> {
    match hash {
        Hash::Sha1 => of::<Sha1, LOOK>(hash, password, salt, rounds, key, going)?,
        Hash::Sha224 => of::<Sha224, LOOK>(hash, password, salt, rounds, key, going)?,
        Hash::Sha256 => of::<Sha256, LOOK>(hash, password, salt, rounds, key, going)?,
        Hash::Sha384 => of::<Sha384, LOOK>(hash, password, salt, rounds, key, going)?,
        Hash::Sha512 => of::<Sha512, LOOK>(hash, password, salt, rounds, key, going)?,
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

impl<B: Blocks> Work<B> {
    /// The first round of the piece `n`, which is of the salt and that number and may need several blocks. What it gives is in `now`, and in `block` ready for
    /// the next one.
    fn first(&mut self, salt: &[u8], n: u32, len: usize) {
        let size = B::SIZE;
        let mut first = [salt, &n.to_be_bytes(), &[0x80]].concat();
        // The number of bits has 16 bytes in the long ones.
        first.resize((first.len() + size / 8).next_multiple_of(size) - 8, 0);
        first.extend(bits(size + salt.len() + 4));
        self.now = self.inner;
        for part in first.chunks_exact(size) {
            self.block[..size].copy_from_slice(part);
            B::block(&mut self.now, &self.block);
        }
        // From here on each message is one hash, and fills up one block.
        self.block = [0; BLOCK];
        self.block[len] = 0x80;
        self.block[size - 8..size].copy_from_slice(&bits(size + len));
        B::put(&self.now, &mut self.block[..len]);
        self.now = self.outer;
        B::block(&mut self.now, &self.block);
        B::put(&self.now, &mut self.block[..len]);
    }
}

/// Bits of a message, as they go at its end.
fn bits(bytes: usize) -> [u8; 8] {
    (bytes as u64 * 8).to_be_bytes()
}

fn of<B: Blocks, const EACH: u32>(hash: Hash, password: &[u8], salt: &[u8], rounds: u32, key: &mut [u8], going: &Going) -> Result<()> {
    let (size, len) = (B::SIZE, hash.size());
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
    let words = B::WORDS.filter(|_| rounds > 1 && two::can());
    let mut n = 0;
    for pieces in key.chunks_mut(if words.is_some() { len * 2 } else { len }) {
        n += 1;
        w.first(salt, n, len);
        if let Some(words) = words
            && pieces.len() > len
        {
            let mut t = Two { inner: words(&w.inner), outer: words(&w.outer), ..Two::default() };
            t.last[0] = words(&w.now);
            n += 1;
            w.first(salt, n, len);
            t.last[1] = words(&w.now);
            t.sum = t.last;
            let mut left = rounds - 1;
            while left > 0 {
                let now = left.min(EACH);
                t.go(now);
                left -= now;
                going.look(now.saturating_mul(2))?;
            }
            for (piece, sum) in pieces.chunks_mut(len).zip(&t.sum) {
                for (to, word) in piece.chunks_mut(4).zip(sum) {
                    to.copy_from_slice(&word.to_be_bytes()[..to.len()]);
                }
            }
            continue;
        }
        w.sum[..len].copy_from_slice(&w.block[..len]);
        for round in 1..rounds {
            if round.is_multiple_of(EACH) {
                going.look(EACH)?;
            }
            w.now = w.inner;
            B::block(&mut w.now, &w.block);
            B::put(&w.now, &mut w.block[..len]);
            w.now = w.outer;
            B::block(&mut w.now, &w.block);
            B::put(&w.now, &mut w.block[..len]);
            w.sum[..len].iter_mut().zip(&w.block).for_each(|(a, b)| *a ^= b);
        }
        pieces.copy_from_slice(&w.sum[..pieces.len()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::course::{Course, Stop};
    use super::*;

    /// With every length of password, salt and key around those where something changes.
    #[test]
    fn as_the_library() {
        let mut b = [0; 400];
        getrandom::fill(&mut b).unwrap();
        for hash in [Hash::Sha1, Hash::Sha224, Hash::Sha256, Hash::Sha384, Hash::Sha512] {
            for password in [0, 1, 20, 63, 64, 65, 127, 128, 129, 200] {
                for salt in [0, 8, 32, 50, 51, 52, 59, 60, 61, 107, 108, 123, 124, 130] {
                    for (rounds, len) in [(1, 64), (2, 20), (3, 129), (LOOK + 1, 16), (LOOK + 2, 48)] {
                        let (password, salt) = (&b[..password], &b[200..200 + salt]);
                        let (mut ours, mut theirs) = (vec![0; len], vec![0; len]);
                        assert!(derive(hash, password, salt, rounds, &mut ours, &Course::alone()).unwrap());
                        hash.by_the_library(password, salt, rounds, &mut theirs, Course::alone()).unwrap();
                        assert_eq!(ours, theirs, "{hash:?} {} {} {rounds}", password.len(), salt.len());
                    }
                }
            }
        }
        assert!(!derive(Hash::Sm3, b"a", b"b", 1, &mut [0; 8], &Course::alone()).unwrap());
    }

    /// What it costs to look: `cargo test --release looking_by_turns -- --ignored --nocapture`.
    #[test]
    #[ignore = "it measures, and has nothing to say yes or no to"]
    fn looking_by_turns() {
        const ROUNDS: u32 = 1_000_000;
        let stop = Stop::hearing(|_| {});
        let mut all = <[Vec<f64>; 2]>::default();
        for turn in 0..62 {
            // As much work as nobody is told of.
            let going = Course::new(&stop, u64::from(ROUNDS)).begin().unwrap();
            let (now, mut key) = (std::time::Instant::now(), [0; 32]);
            let run = if turn % 2 == 0 { of::<Sha256, LOOK> } else { of::<Sha256, { u32::MAX }> };
            run(Hash::Sha256, b"a", b"b", ROUNDS, &mut key, &going).unwrap();
            all[turn % 2].push(f64::from(ROUNDS) / now.elapsed().as_secs_f64());
        }
        for (name, v) in ["looks", "never"].iter().zip(&mut all) {
            v.sort_by(f64::total_cmp);
            println!("sha256 {name}: {:.0} rounds/s, from {:.0} to {:.0}", v[15], v[3], v[27]);
        }
    }

    /// What two pieces at once save: `cargo test --release two_by_turns -- --ignored --nocapture`.
    #[test]
    #[ignore = "it measures, and has nothing to say yes or no to"]
    fn two_by_turns() {
        const ROUNDS: u32 = 1_000_000;
        println!("two at once: {}", two::can());
        let mut all = <[Vec<f64>; 2]>::default();
        for turn in 0..62 {
            let (now, mut key) = (std::time::Instant::now(), [0; 64]);
            // By the key of 64 bytes, or by its two halves one after the other.
            for part in key.chunks_mut(if turn % 2 == 0 { 64 } else { 32 }) {
                of::<Sha256, LOOK>(Hash::Sha256, b"a", b"b", ROUNDS, part, &Course::alone()).unwrap();
            }
            all[turn % 2].push(now.elapsed().as_secs_f64() * 1000.0);
        }
        for (name, v) in ["at once", "one by one"].iter().zip(&mut all) {
            v.sort_by(f64::total_cmp);
            println!("sha256, 64 bytes, a million rounds, {name}: {:.1} ms, from {:.1} to {:.1}", v[15], v[3], v[27]);
        }
    }
}
