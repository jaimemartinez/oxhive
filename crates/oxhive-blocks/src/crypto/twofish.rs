// Public: "Twofish: A 128-Bit Block Cipher", B. Schneier, J. Kelsey, D. Whiting, D. Wagner, C. Hall, N. Ferguson, 15 June 1998
//! Twofish with whole tables, made once for each key ("full keying" in the document). The library works out each byte again from the key, and is tens of times
//! slower; it is the judge in the tests, with the numbers of the authors.
//!
//! **Which part of a table is read depends on the key and on the data**, as in every program that is fast with this cipher and has no instructions of the
//! processor for it: whoever runs on the same processor, and can measure its cache, may learn something of the key. AES here has instructions, and is what a
//! new disk gets.

use cipher::array::Array;
use cipher::consts::{U2, U16, U32};
use cipher::{Block, BlockCipherDecBackend, BlockCipherDecClosure, BlockCipherDecrypt, BlockCipherEncBackend, BlockCipherEncClosure, BlockCipherEncrypt};
use cipher::{BlockSizeUser, InOut, InvalidLength, KeyInit, KeySizeUser, ParBlocks, ParBlocksSizeUser};
use zeroize::{Zeroize, Zeroizing};

type Table = [u32; 256];

/// The permutations q0 and q1 (4.3.5), from their four tables of half bytes.
const Q: [[u8; 256]; 2] = [
    q([
        [0x8, 0x1, 0x7, 0xd, 0x6, 0xf, 0x3, 0x2, 0x0, 0xb, 0x5, 0x9, 0xe, 0xc, 0xa, 0x4],
        [0xe, 0xc, 0xb, 0x8, 0x1, 0x2, 0x3, 0x5, 0xf, 0x4, 0xa, 0x6, 0x7, 0x0, 0x9, 0xd],
        [0xb, 0xa, 0x5, 0xe, 0x6, 0xd, 0x9, 0x0, 0xc, 0x8, 0xf, 0x3, 0x2, 0x4, 0x7, 0x1],
        [0xd, 0x7, 0xf, 0x4, 0x1, 0x2, 0x6, 0xe, 0x9, 0xb, 0x3, 0x0, 0x8, 0x5, 0xc, 0xa],
    ]),
    q([
        [0x2, 0x8, 0xb, 0xd, 0xf, 0x7, 0x6, 0xe, 0x3, 0x1, 0x9, 0x4, 0x0, 0xa, 0xc, 0x5],
        [0x1, 0xe, 0x2, 0xb, 0x4, 0xc, 0x3, 0x7, 0x6, 0xd, 0xa, 0x5, 0xf, 0x9, 0x0, 0x8],
        [0x4, 0xc, 0x7, 0x5, 0x1, 0x6, 0x9, 0xa, 0x0, 0xe, 0xd, 0x8, 0x2, 0xb, 0x3, 0xf],
        [0xb, 0x9, 0x5, 0x1, 0xc, 0x3, 0xd, 0xe, 0x6, 0x4, 0x7, 0xf, 0x2, 0x0, 0x8, 0xa],
    ]),
];

const fn q(t: [[u8; 16]; 4]) -> [u8; 256] {
    /// Half a byte to the right, and 8 times the other one.
    const fn mixed(a: u8, b: u8) -> (usize, usize) {
        ((a ^ b) as usize, ((a ^ (b >> 1 | b << 3) ^ (a << 3)) & 15) as usize)
    }
    let (mut all, mut x) = ([0; 256], 0);
    while x < 256 {
        let (a, b) = mixed(x as u8 >> 4, x as u8 & 15);
        let (a, b) = mixed(t[0][a], t[1][b]);
        all[x] = t[3][b] << 4 | t[2][a];
        x += 1;
    }
    all
}

/// The product of two polynomials over GF(2), modulo `by`.
const fn times(mut a: u16, mut b: u16, by: u16) -> u8 {
    let mut n = 0;
    while a != 0 {
        if a & 1 != 0 {
            n ^= b;
        }
        a >>= 1;
        b <<= 1;
        if b & 0x100 != 0 {
            b ^= by;
        }
    }
    n as u8
}

/// The matrix MDS (4.3.2) by columns: what each byte gives to the word.
const MDS: [Table; 4] = {
    const ROWS: [[u16; 4]; 4] = [[0x01, 0xef, 0x5b, 0x5b], [0x5b, 0xef, 0xef, 0x01], [0xef, 0x5b, 0x01, 0xef], [0xef, 0x01, 0xef, 0x5b]];
    let (mut all, mut n) = ([[0; 256]; 4], 0);
    while n < 4 * 4 * 256 {
        let (x, row, column) = (n % 256, n / 256 % 4, n / 1024);
        all[column][x] |= (times(x as u16, ROWS[row][column], 0x169) as u32) << (8 * row);
        n += 1;
    }
    all
};

/// The matrix RS (4.3), which makes the words of the tables from the key.
const RS: [[u16; 8]; 4] = [
    [0x01, 0xa4, 0x55, 0x87, 0x5a, 0x58, 0xdb, 0x9e],
    [0xa4, 0x56, 0x82, 0xf3, 0x1e, 0xc6, 0x68, 0xe5],
    [0x02, 0xa1, 0xfc, 0xc1, 0x47, 0xae, 0x3d, 0x19],
    [0xa4, 0x55, 0x87, 0x5a, 0x58, 0xdb, 0x9e, 0x03],
];

/// Which q each byte of the word goes through in the function h (4.3.2). A key of 32 bytes begins with the first one, one of 24 with the second, and one of 16
/// with the third.
const ORDER: [[usize; 5]; 4] = [[1, 1, 0, 0, 1], [0, 1, 1, 0, 0], [0, 0, 0, 1, 1], [1, 0, 1, 1, 0]];

/// What the function h makes of one byte of the word. `words`: that byte of each word of the list, of which the last one goes first.
fn h(column: usize, x: u8, words: impl DoubleEndedIterator<Item = u8> + ExactSizeIterator) -> u32 {
    let order = &ORDER[column][4 - words.len()..];
    let x = words.rev().zip(&order[1..]).fold(Q[order[0]][usize::from(x)], |x, (w, &q)| Q[q][usize::from(x ^ w)]);
    MDS[column][usize::from(x)]
}

/// The function h of a word whose bytes are all `x`, with the words 0, 2, 4... of the key, or with 1, 3, 5...
fn h_of_key(x: u8, key: &[u8], odd: usize) -> u32 {
    (0..4).fold(0, |all, column| all ^ h(column, x, key.as_chunks::<8>().0.iter().map(|k| k[4 * odd + column])))
}

/// What a key gives: the words of each round, and the function g as four tables.
struct Ready {
    words: [u32; 40],
    g: [Table; 4],
}

impl Drop for Ready {
    fn drop(&mut self) {
        self.words.zeroize();
        self.g.zeroize();
    }
}

pub(super) struct Twofish(Box<Ready>);

impl Twofish {
    fn with_key(key: &[u8]) -> Self {
        // It is filled where it stays, so that no copy of it is left behind.
        let mut ready = Box::new(Ready { words: [0; 40], g: [[0; 256]; 4] });
        for i in 0..20 {
            let a = h_of_key(2 * i, key, 0);
            let b = h_of_key(2 * i + 1, key, 1).rotate_left(8);
            let a = a.wrapping_add(b);
            ready.words[2 * usize::from(i)] = a;
            ready.words[2 * usize::from(i) + 1] = a.wrapping_add(b).rotate_left(9);
        }
        // The list of words of g is the other way round.
        let mut list = Zeroizing::new([[0; 4]; 4]);
        let n = key.len() / 8;
        for (word, k) in list[..n].iter_mut().rev().zip(key.as_chunks::<8>().0) {
            *word = RS.map(|row| row.iter().zip(k).fold(0, |all, (&r, &k)| all ^ times(r, k.into(), 0x14d)));
        }
        for (column, table) in ready.g.iter_mut().enumerate() {
            for (x, to) in (0..=255).zip(table) {
                *to = h(column, x, list[..n].iter().map(|w| w[column]));
            }
        }
        Self(ready)
    }

    /// The functions g of both words, the second one turned by a byte, already through the PHT.
    #[inline(always)]
    fn f(&self, a: u32, b: u32) -> (u32, u32) {
        let (g, a, b) = (&self.0.g, a.to_le_bytes(), b.to_le_bytes());
        let of = |n: usize, x: u8| g[n][usize::from(x)];
        let a = of(0, a[0]) ^ of(1, a[1]) ^ of(2, a[2]) ^ of(3, a[3]);
        let b = of(0, b[3]) ^ of(1, b[0]) ^ of(2, b[1]) ^ of(3, b[2]);
        let a = a.wrapping_add(b);
        (a, a.wrapping_add(b))
    }

    /// Several blocks at once, as the processor has time for more than one while it waits for what it reads of the tables.
    #[inline(always)]
    fn encrypt<const N: usize>(&self, blocks: [[u8; 16]; N]) -> [[u8; 16]; N] {
        let (before, after, rounds) = self.words();
        let mut all = blocks.map(|b| mixed(words_of(b), before));
        for k in rounds {
            for [a, b, c, d] in &mut all {
                let (x, y) = self.f(*a, *b);
                *c = (*c ^ x.wrapping_add(k[0])).rotate_right(1);
                *d = d.rotate_left(1) ^ y.wrapping_add(k[1]);
            }
            for [a, b, c, d] in &mut all {
                let (x, y) = self.f(*c, *d);
                *a = (*a ^ x.wrapping_add(k[2])).rotate_right(1);
                *b = b.rotate_left(1) ^ y.wrapping_add(k[3]);
            }
        }
        all.map(|[a, b, c, d]| bytes_of(mixed([c, d, a, b], after)))
    }

    #[inline(always)]
    fn decrypt<const N: usize>(&self, blocks: [[u8; 16]; N]) -> [[u8; 16]; N] {
        let (before, after, rounds) = self.words();
        let mut all = blocks.map(|b| mixed(words_of(b), after));
        for k in rounds.iter().rev() {
            for [c, d, a, b] in &mut all {
                let (x, y) = self.f(*c, *d);
                *a = a.rotate_left(1) ^ x.wrapping_add(k[2]);
                *b = (*b ^ y.wrapping_add(k[3])).rotate_right(1);
            }
            for [c, d, a, b] in &mut all {
                let (x, y) = self.f(*a, *b);
                *c = c.rotate_left(1) ^ x.wrapping_add(k[0]);
                *d = (*d ^ y.wrapping_add(k[1])).rotate_right(1);
            }
        }
        all.map(|[c, d, a, b]| bytes_of(mixed([a, b, c, d], before)))
    }

    /// Those before the rounds, those after them, and four for each two rounds.
    #[inline(always)]
    fn words(&self) -> (&[u32; 4], &[u32; 4], &[[u32; 4]]) {
        let (all, _) = self.0.words.as_chunks::<4>();
        (&all[0], &all[1], &all[2..])
    }
}

#[inline(always)]
fn words_of(block: [u8; 16]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from_le_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]))
}

#[inline(always)]
fn bytes_of(words: [u32; 4]) -> [u8; 16] {
    std::array::from_fn(|i| words[i / 4].to_le_bytes()[i % 4])
}

#[inline(always)]
fn mixed(a: [u32; 4], b: &[u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| a[i] ^ b[i])
}

impl KeySizeUser for Twofish {
    type KeySize = U32;
}

impl KeyInit for Twofish {
    fn new(key: &Array<u8, U32>) -> Self {
        Self::with_key(key)
    }

    fn new_from_slice(key: &[u8]) -> Result<Self, InvalidLength> {
        if matches!(key.len(), 16 | 24 | 32) { Ok(Self::with_key(key)) } else { Err(InvalidLength) }
    }
}

impl BlockSizeUser for Twofish {
    type BlockSize = U16;
}

impl ParBlocksSizeUser for Twofish {
    type ParBlocksSize = U2;
}

impl BlockCipherEncrypt for Twofish {
    #[inline]
    fn encrypt_with_backend(&self, f: impl BlockCipherEncClosure<BlockSize = U16>) {
        f.call(self);
    }
}

impl BlockCipherEncBackend for Twofish {
    #[inline]
    fn encrypt_block(&self, mut block: InOut<'_, '_, Block<Self>>) {
        let [done] = self.encrypt([block.get_in().0]);
        block.get_out().0 = done;
    }
    #[inline]
    fn encrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let [a, b] = &blocks.get_in().0;
        let done = self.encrypt([a.0, b.0]);
        blocks.get_out().0 = done.map(Array);
    }
}

impl BlockCipherDecrypt for Twofish {
    #[inline]
    fn decrypt_with_backend(&self, f: impl BlockCipherDecClosure<BlockSize = U16>) {
        f.call(self);
    }
}

impl BlockCipherDecBackend for Twofish {
    #[inline]
    fn decrypt_block(&self, mut block: InOut<'_, '_, Block<Self>>) {
        let [done] = self.decrypt([block.get_in().0]);
        block.get_out().0 = done;
    }
    #[inline]
    fn decrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let [a, b] = &blocks.get_in().0;
        let done = self.decrypt([a.0, b.0]);
        blocks.get_out().0 = done.map(Array);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    fn made(key: &[u8]) -> Twofish {
        Twofish::new_from_slice(key).unwrap()
    }

    /// The three keys of the document that are tried in full, and its tables of 49 steps, each with the text and the key of those before it.
    #[test]
    fn numbers_of_the_authors() {
        for (key, with) in [
            ("00000000000000000000000000000000", "9f589f5cf6122c32b6bfec2f2ae8c35a"),
            ("0123456789abcdeffedcba98765432100011223344556677", "cfd1d2e5a9be9cdf501f13b892bd2248"),
            ("0123456789abcdeffedcba987654321000112233445566778899aabbccddeeff", "37527be0052334b89f0cfccae87cfa20"),
        ] {
            let t = made(&hex(key));
            assert_eq!(t.encrypt([[0; 16]])[0][..], hex(with));
            assert_eq!(t.decrypt([hex(with).try_into().unwrap()]), [[0; 16]]);
        }
        for (len, last) in [(16, "5d9d4eeffa9151575524f115815a12e0"), (24, "e75449212beef9f4a390bd860a640941"), (32, "37fe26ff1cf66175f5ddf4c33b97a205")] {
            let (mut key, mut text) = (vec![0; len], [0; 16]);
            for _ in 0..49 {
                let [done] = made(&key).encrypt([text]);
                key = text.iter().copied().chain(key).take(len).collect();
                text = done;
            }
            assert_eq!(text[..], hex(last), "{len}");
        }
    }

    #[test]
    fn as_the_library() {
        for n in 0..3000 {
            let mut b = [0; 32 + 5 * 16];
            getrandom::fill(&mut b).unwrap();
            let (key, text) = (&b[..[16, 24, 32][n % 3]], b[32..].as_chunks::<16>().0);
            let (ours, theirs) = (made(key), twofish::Twofish::new_from_slice(key).unwrap());
            // Two by two, and the last one alone.
            let text: Vec<_> = text.iter().map(|&b| Array(b)).collect();
            let (mut a, mut b) = (text.clone(), text.clone());
            ours.encrypt_blocks(&mut a);
            theirs.encrypt_blocks(&mut b);
            assert!(a == b, "{key:02x?} {text:02x?}");
            ours.decrypt_blocks(&mut a);
            assert!(a == text, "{key:02x?} {text:02x?}");
            ours.decrypt_blocks(&mut a);
            theirs.decrypt_blocks(&mut b);
            theirs.decrypt_blocks(&mut b);
            assert!(a == b, "{key:02x?} {text:02x?}");
        }
        assert!([0, 8, 15, 17, 33, 64].iter().all(|&n| Twofish::new_from_slice(&vec![0; n]).is_err()));
    }
}
