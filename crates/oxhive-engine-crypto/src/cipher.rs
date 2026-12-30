// Public: FIPS 197, NIST SP 800-38A and 800-67, IEEE 1619-2007
//! AES and 3DES, each with its key ready. The ciphers are of the crates of RustCrypto, that use what the processor has; here is only which one it is, and in which mode.
use ::cipher::array::Array;
use ::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, BlockModeDecrypt, BlockModeEncrypt, InnerIvInit, KeyInit, StreamCipherCore};
use ctr::flavors::{Ctr64BE, Ctr128BE};

/// It cannot be done with that key, that vector or that length.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wrong;

/// As the standard numbers them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Algo {
    AesEcb = 2,
    AesCbc = 3,
    AesCtr = 4,
    TripleEcb = 7,
    TripleCbc = 8,
    TripleCtr = 9,
    AesXts = 13,
}
pub const ALL: [Algo; 7] = [Algo::AesEcb, Algo::AesCbc, Algo::AesCtr, Algo::TripleEcb, Algo::TripleCbc, Algo::TripleCtr, Algo::AesXts];
pub const LONGEST_KEY: usize = 64;

impl Algo {
    pub fn of(number: u32) -> Option<Algo> {
        ALL.into_iter().find(|a| *a as u32 == number)
    }
    /// The bytes of its block, which are also those of its vector if it has one.
    fn block(self) -> usize {
        if matches!(self, Algo::TripleEcb | Algo::TripleCbc | Algo::TripleCtr) { 8 } else { 16 }
    }
    pub fn vector(self) -> usize {
        if matches!(self, Algo::AesEcb | Algo::TripleEcb) { 0 } else { self.block() }
    }
    pub fn takes_key(self, len: usize) -> bool {
        match self {
            Algo::AesEcb | Algo::AesCbc | Algo::AesCtr => matches!(len, 16 | 24 | 32),
            Algo::AesXts => matches!(len, 32 | 64),
            _ => len == 24,
        }
    }
}

/// What is ciphered, in its place; and with which vector.
type Run = Box<dyn Fn(bool, &[u8], &mut [u8]) -> Result<(), Wrong> + Send + Sync>;

pub struct Cipher {
    algo: Algo,
    run: Run,
}

fn made<C: KeyInit>(key: &[u8]) -> Result<C, Wrong> {
    C::new_from_slice(key).map_err(|_| Wrong)
}
fn ecb<C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + Send + Sync + 'static>(key: &[u8]) -> Result<Run, Wrong> {
    let c = made::<C>(key)?;
    Ok(Box::new(move |encrypt, _, data| {
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(data);
        if encrypt { c.encrypt_blocks(blocks) } else { c.decrypt_blocks(blocks) }
        Ok(())
    }))
}
fn cbc<C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + Send + Sync + 'static>(key: &[u8]) -> Result<Run, Wrong> {
    let c = made::<C>(key)?;
    Ok(Box::new(move |encrypt, vector, data| {
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(data);
        if encrypt {
            cbc::Encryptor::inner_iv_slice_init(&c, vector).map_err(|_| Wrong)?.encrypt_blocks(blocks);
        } else {
            cbc::Decryptor::inner_iv_slice_init(&c, vector).map_err(|_| Wrong)?.decrypt_blocks(blocks);
        }
        Ok(())
    }))
}
/// `F`: the whole block is one number, with its highest byte first.
fn ctr<C: KeyInit + BlockCipherEncrypt + Send + Sync + 'static, F: ctr::CtrFlavor<C::BlockSize> + 'static>(key: &[u8]) -> Result<Run, Wrong> {
    let c = made::<C>(key)?;
    Ok(Box::new(move |_, vector, data| {
        let mut stream = ctr::CtrCore::<&C, F>::inner_iv_slice_init(&c, vector).map_err(|_| Wrong)?;
        let (blocks, rest) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(data);
        stream.apply_keystream_blocks(blocks);
        if !rest.is_empty() {
            let mut last = [Array::<u8, C::BlockSize>::default()];
            last[0][..rest.len()].copy_from_slice(rest);
            stream.apply_keystream_blocks(&mut last);
            rest.copy_from_slice(&last[0][..rest.len()]);
        }
        Ok(())
    }))
}
/// So many blocks are mixed with their vectors at once.
const TURN: usize = 64;
fn xts<C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + Send + Sync + 'static>(key: &[u8]) -> Result<Run, Wrong> {
    let (first, second) = key.split_at(key.len() / 2);
    let (c, of_vectors) = (made::<C>(first)?, made::<C>(second)?);
    Ok(Box::new(move |encrypt, vector, data| {
        let mut start: [u8; 16] = vector.try_into().map_err(|_| Wrong)?;
        of_vectors.encrypt_blocks(Array::<u8, C::BlockSize>::slice_as_chunks_mut(&mut start).0);
        let mut next = u128::from_le_bytes(start);
        for part in data.chunks_mut(16 * TURN) {
            // Each block has that of the one before by x, modulo x^128 + x^7 + x^2 + x + 1.
            let all: [u128; TURN] = std::array::from_fn(|_| {
                let now = next;
                next = now << 1 ^ if now >> 127 == 1 { 0x87 } else { 0 };
                now
            });
            let mix = |part: &mut [u8]| part.as_chunks_mut::<16>().0.iter_mut().zip(&all).for_each(|(b, t)| *b = (u128::from_le_bytes(*b) ^ t).to_le_bytes());
            mix(part);
            let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(part);
            if encrypt { c.encrypt_blocks(blocks) } else { c.decrypt_blocks(blocks) }
            mix(part);
        }
        Ok(())
    }))
}

macro_rules! aes {
    ($size:expr, $f:ident $(::<$flavor:ty>)?, $key:expr) => {
        match $size {
            16 => $f::<aes::Aes128 $(, $flavor)?>($key),
            24 => $f::<aes::Aes192 $(, $flavor)?>($key),
            _ => $f::<aes::Aes256 $(, $flavor)?>($key),
        }
    };
}

impl Cipher {
    pub fn new(algo: Algo, key: &[u8]) -> Result<Cipher, Wrong> {
        if !algo.takes_key(key.len()) {
            return Err(Wrong);
        }
        let run = match algo {
            Algo::AesEcb => aes!(key.len(), ecb, key),
            Algo::AesCbc => aes!(key.len(), cbc, key),
            Algo::AesCtr => aes!(key.len(), ctr::<Ctr128BE>, key),
            Algo::AesXts => aes!(key.len() / 2, xts, key),
            Algo::TripleEcb => ecb::<des::TdesEde3>(key),
            Algo::TripleCbc => cbc::<des::TdesEde3>(key),
            Algo::TripleCtr => ctr::<des::TdesEde3, Ctr64BE>(key),
        }?;
        Ok(Cipher { algo, run })
    }
    /// In its place. The length is of whole blocks, but for the modes of a counter.
    pub fn run(&self, encrypt: bool, vector: &[u8], data: &mut [u8]) -> Result<(), Wrong> {
        let whole = matches!(self.algo, Algo::AesCtr | Algo::TripleCtr) || data.len().is_multiple_of(self.algo.block());
        if !whole || vector.len() != self.algo.vector() {
            return Err(Wrong);
        }
        (self.run)(encrypt, vector, data)
    }
}
