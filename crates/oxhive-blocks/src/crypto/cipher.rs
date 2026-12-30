// Public: LUKS On-Disk Format Specification 1.2.3
// Spec: docs/engine-specs/LUKS.md
//! Which cipher a disk has, in which mode, and how each sector gets its vector.

use super::aes::Aes as Fast;
use super::hash::Hash;
use super::hidden::Hidden;
use crate::error::code::{EIO, ENOTSUP};
use crate::{Error, Result};
use cipher::array::Array;
use cipher::consts::U16;
use cipher::{BlockCipherDecrypt, BlockCipherEncrypt, BlockModeDecrypt, BlockModeEncrypt, BlockSizeUser, InnerIvInit, KeyInit, StreamCipherCore};
use ctr::flavors::{Ctr64BE, Ctr128BE};
use std::fmt;

/// Always, whatever the drive has.
pub const SECTOR: usize = 512;
pub(super) type IV = [u8; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cipher {
    Aes,
    Serpent,
    Twofish,
    Cast5,
    Sm4,
}

impl Cipher {
    /// As it is in a header, without the size.
    pub fn name(self) -> &'static str {
        match self {
            Self::Aes => "aes",
            Self::Serpent => "serpent",
            Self::Twofish => "twofish",
            Self::Cast5 => "cast5",
            Self::Sm4 => "sm4",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Aes, Self::Serpent, Self::Twofish, Self::Cast5, Self::Sm4].into_iter().find(|c| c.name() == name)
    }

    fn sizes(self) -> &'static [usize] {
        if matches!(self, Self::Cast5 | Self::Sm4) { &[16] } else { &[16, 24, 32] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// Shows which blocks are equal. Only for whoever has a disk like that.
    Ecb,
    Cbc,
    Xts,
    /// Two sectors that are together share most of what hides them. Only for whoever has a disk like that.
    Ctr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Vector {
    Plain,
    Plain64,
    Essiv(Hash),
}

/// All that has to be known, besides the key, to read a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub(super) cipher: Cipher,
    /// Bytes of the key of the cipher: with XTS, half of that of the disk.
    pub(super) size: usize,
    pub(super) mode: Mode,
    pub(super) vector: Vector,
}

fn no(text: String) -> Error {
    Error::new(ENOTSUP, text)
}

impl Spec {
    /// From the texts of a header.
    pub fn of_header(cipher: &str, mode: &str, key: usize) -> Result<Self> {
        let (name, vector) = mode.split_once('-').ok_or_else(|| no(format!("Unexpected cipher mode string format '{mode}'")))?;
        let (vector, hash) = match vector.split_once(':') {
            Some((v, h)) => (v, Some(h)),
            None => (vector, None),
        };
        let mode = Self::mode(name)?;
        let size = if mode == Mode::Xts { key / 2 } else { key };
        let found = Cipher::parse(cipher).filter(|c| c.sizes().contains(&size) && (mode != Mode::Xts || key.is_multiple_of(2)));
        let cipher = found.ok_or_else(|| no(format!("Algorithm '{cipher}' with key size {size} bytes not supported")))?;
        let vector = match vector {
            "plain" => Vector::Plain,
            "plain64" => Vector::Plain64,
            "essiv" => {
                let hash = hash.ok_or_else(|| no("Missing IV generator hash specification".into()))?;
                Vector::Essiv(Hash::parse(hash).ok_or_else(|| no(format!("Hash algorithm '{hash}' not supported")))?)
            }
            other => return Err(no(format!("IV generator '{other}' not supported"))),
        };
        Self { cipher, size, mode, vector }.checked()
    }

    pub(super) fn mode(name: &str) -> Result<Mode> {
        match name {
            "ecb" => Ok(Mode::Ecb),
            "cbc" => Ok(Mode::Cbc),
            "xts" => Ok(Mode::Xts),
            "ctr" => Ok(Mode::Ctr),
            _ => Err(no(format!("Cipher mode '{name}' not supported"))),
        }
    }

    /// `aes-256`, and `sm4`, which has only one size.
    pub(super) fn cipher(name: &str) -> Option<(Cipher, usize)> {
        if name == "sm4" {
            return Some((Cipher::Sm4, 16));
        }
        let (cipher, bits) = name.rsplit_once('-')?;
        let size = bits.parse::<usize>().ok()? / 8;
        let cipher = Cipher::parse(cipher).filter(|c| c.sizes().contains(&size))?;
        // `aes-+256` is a number too.
        (cipher != Cipher::Sm4 && name == format!("{}-{}", cipher.name(), size * 8)).then_some((cipher, size))
    }

    pub(super) fn checked(self) -> Result<Self> {
        if let Vector::Essiv(hash) = self.vector {
            // The cipher that makes the vector has the size of the hash.
            let size = hash.size();
            let name = match self.cipher {
                Cipher::Aes => "AES",
                Cipher::Serpent => "Serpent",
                Cipher::Twofish => "Twofish",
                Cipher::Cast5 | Cipher::Sm4 if size != self.size => return Err(no(format!("Cipher {self} not supported with essiv"))),
                Cipher::Cast5 | Cipher::Sm4 => "",
            };
            if !name.is_empty() && !self.cipher.sizes().contains(&size) {
                return Err(no(format!("No {name} cipher with key size {size} available")));
            }
        }
        // Its blocks are of half the size.
        if self.mode == Mode::Xts && self.cipher == Cipher::Cast5 {
            return Err(no("Unsupported cipher mode xts".into()));
        }
        Ok(self)
    }

    /// Bytes of the key of a disk.
    pub fn key_size(&self) -> usize {
        if self.mode == Mode::Xts { self.size * 2 } else { self.size }
    }

    pub(super) fn mode_name(&self) -> &'static str {
        match self.mode {
            Mode::Ecb => "ecb",
            Mode::Cbc => "cbc",
            Mode::Xts => "xts",
            Mode::Ctr => "ctr",
        }
    }

    pub(super) fn vector_name(&self) -> &'static str {
        match self.vector {
            Vector::Plain => "plain",
            Vector::Plain64 => "plain64",
            Vector::Essiv(_) => "essiv",
        }
    }
}

/// `aes-256`, as the options have it.
impl fmt::Display for Spec {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.cipher == Cipher::Sm4 {
            return f.write_str("sm4");
        }
        write!(f, "{}-{}", self.cipher.name(), self.size * 8)
    }
}

/// Encrypts and decrypts whole sectors, each with the next vector.
pub(super) trait Engine: Send + Sync {
    /// What is in `from` afterwards is not known.
    fn decrypt(&self, from: &mut [u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()>;
    /// Nothing that is not encrypted is ever in `to`: a machine may look at it, or a drive read it.
    fn encrypt(&self, from: &[u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()>;
}

/// Those that AWS-LC does not have, one after another in a sector that is its own. Slower.
struct Slow<F>(F);

impl<F: Fn(bool, &mut [u8; SECTOR], &IV) -> Result<()> + Send + Sync> Slow<F> {
    fn copy(&self, encrypt: bool, from: &[u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        let mut b = zeroize::Zeroizing::new([0; SECTOR]);
        for (from, to) in from.as_chunks::<SECTOR>().0.iter().zip(to.as_chunks_mut::<SECTOR>().0) {
            b.copy_from_slice(from);
            (self.0)(encrypt, &mut b, &iv())?;
            to.copy_from_slice(&*b);
        }
        Ok(())
    }
}

impl<F: Fn(bool, &mut [u8; SECTOR], &IV) -> Result<()> + Send + Sync> Engine for Slow<F> {
    fn decrypt(&self, from: &mut [u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        self.copy(false, from, to, iv)
    }
    fn encrypt(&self, from: &[u8], to: &mut [u8], iv: &mut dyn FnMut() -> IV) -> Result<()> {
        self.copy(true, from, to, iv)
    }
}

fn made<C: KeyInit>(key: &[u8]) -> Result<C> {
    C::new_from_slice(key).map_err(|_| Error::code(EIO))
}

fn cbc<C>(key: &[u8]) -> Result<Box<dyn Engine>>
where
    C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + Send + Sync + 'static,
{
    let c = made::<C>(key)?;
    Ok(Box::new(Slow(move |encrypt, sector: &mut [u8; SECTOR], iv: &IV| {
        let iv = &iv[..C::block_size()];
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(sector);
        if encrypt {
            cbc::Encryptor::inner_iv_slice_init(&c, iv).map_err(|_| Error::code(EIO))?.encrypt_blocks(blocks);
        } else {
            cbc::Decryptor::inner_iv_slice_init(&c, iv).map_err(|_| Error::code(EIO))?.decrypt_blocks(blocks);
        }
        Ok(())
    })))
}

fn ecb<C>(key: &[u8]) -> Result<Box<dyn Engine>>
where
    C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + Send + Sync + 'static,
{
    let c = made::<C>(key)?;
    Ok(Box::new(Slow(move |encrypt, sector: &mut [u8; SECTOR], _: &IV| {
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(sector);
        if encrypt { c.encrypt_blocks(blocks) } else { c.decrypt_blocks(blocks) }
        Ok(())
    })))
}

/// `F`: the whole block is one number, with its largest byte first.
fn ctr<C, F>(key: &[u8]) -> Result<Box<dyn Engine>>
where
    C: KeyInit + BlockCipherEncrypt + Send + Sync + 'static,
    F: ctr::CtrFlavor<C::BlockSize> + 'static,
{
    let c = made::<C>(key)?;
    Ok(Box::new(Slow(move |_, sector: &mut [u8; SECTOR], iv: &IV| {
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(sector);
        ctr::CtrCore::<&C, F>::inner_iv_slice_init(&c, &iv[..C::block_size()]).map_err(|_| Error::code(EIO))?.apply_keystream_blocks(blocks);
        Ok(())
    })))
}

fn wide<C>(key: &[u8]) -> Result<Box<dyn Engine>>
where
    C: KeyInit + BlockCipherEncrypt + BlockSizeUser<BlockSize = U16> + Send + Sync + 'static,
{
    ctr::<C, Ctr128BE>(key)
}

fn xts<C>(key: &[u8]) -> Result<Box<dyn Engine>>
where
    C: KeyInit + BlockCipherEncrypt + BlockCipherDecrypt + BlockSizeUser<BlockSize = U16> + Send + Sync + 'static,
{
    let (a, b) = key.split_at(key.len() / 2);
    let c = xts_mode::Xts128::new(made::<C>(a)?, made::<C>(b)?);
    Ok(Box::new(Slow(move |encrypt, sector: &mut [u8; SECTOR], iv: &IV| {
        let iv = (*iv).into();
        if encrypt { c.encrypt_sector(sector, iv) } else { c.decrypt_sector(sector, iv) }
        Ok(())
    })))
}

/// What makes the vectors of ESSIV: it encrypts one block.
type One = Box<dyn Fn(&mut IV) + Send + Sync>;

fn one<C: KeyInit + BlockCipherEncrypt + Send + Sync + 'static>(key: &[u8]) -> Result<One> {
    let c = made::<C>(key)?;
    Ok(Box::new(move |iv| {
        // One of 8 bytes only uses the first half.
        let (blocks, _) = Array::<u8, C::BlockSize>::slice_as_chunks_mut(iv);
        c.encrypt_block(&mut blocks[0]);
    }))
}

/// `$f` for the cipher of that size, if there is one.
macro_rules! of {
    ($cipher:expr, $size:expr, $f:ident($key:expr) $(, $cast5:expr)?) => {
        match ($cipher, $size) {
            (Cipher::Aes, 16) => $f::<aes::Aes128>($key),
            (Cipher::Aes, 24) => $f::<aes::Aes192>($key),
            (Cipher::Aes, _) => $f::<aes::Aes256>($key),
            (Cipher::Serpent, _) => $f::<serpent::Serpent>($key),
            (Cipher::Twofish, _) => $f::<twofish::Twofish>($key),
            (Cipher::Sm4, _) => $f::<sm4::Sm4>($key),
            $((Cipher::Cast5, _) => $cast5,)?
        }
    };
}

/// A key that is ready to read and write a disk.
pub struct Key {
    engine: Box<dyn Engine>,
    vector: Vector,
    essiv: Option<One>,
    /// The key itself, to put it under another password.
    pub(super) key: Hidden,
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}

impl Key {
    pub fn new(spec: &Spec, key: &[u8]) -> Result<Self> {
        if key.len() != spec.key_size() {
            return Err(Error::code(EIO));
        }
        let fast = if spec.cipher == Cipher::Aes && matches!(spec.mode, Mode::Cbc | Mode::Xts) { Fast::new(spec.mode == Mode::Xts, key)? } else { None };
        let engine: Box<dyn Engine> = match (fast, spec.mode) {
            (Some(fast), _) => Box::new(fast),
            (None, Mode::Ecb) => of!(spec.cipher, spec.size, ecb(key), ecb::<cast5::Cast5>(key))?,
            (None, Mode::Ctr) => of!(spec.cipher, spec.size, wide(key), ctr::<cast5::Cast5, Ctr64BE>(key))?,
            (None, Mode::Cbc) => of!(spec.cipher, spec.size, cbc(key), cbc::<cast5::Cast5>(key))?,
            (None, Mode::Xts) => of!(spec.cipher, spec.size, xts(key), Err(Error::code(ENOTSUP)))?,
        };
        let mut essiv = None;
        if let Vector::Essiv(hash) = spec.vector {
            let mut salt = Hidden::new(hash.size());
            hash.of(&[key], &mut salt);
            essiv = Some(of!(spec.cipher, salt.len(), one(&salt), one::<cast5::Cast5>(&salt))?);
        }
        Ok(Self { engine, vector: spec.vector, essiv, key: Hidden::of(key) })
    }

    fn iv(&self, sector: u64) -> IV {
        let mut iv = [0; 16];
        match self.vector {
            Vector::Plain => iv[..4].copy_from_slice(&(sector as u32).to_le_bytes()),
            _ => iv[..8].copy_from_slice(&sector.to_le_bytes()),
        }
        if let Some(e) = &self.essiv {
            e(&mut iv);
        }
        iv
    }

    fn vectors(&self, mut sector: u64) -> impl FnMut() -> IV + '_ {
        move || {
            let iv = self.iv(sector);
            sector = sector.wrapping_add(1);
            iv
        }
    }

    /// Whole sectors, of which `sector` is the first. What is in `from` afterwards is not known.
    pub fn decrypt(&self, sector: u64, from: &mut [u8], to: &mut [u8]) -> Result<()> {
        whole(from, to)?;
        self.engine.decrypt(from, to, &mut self.vectors(sector))
    }

    pub fn encrypt(&self, sector: u64, from: &[u8], to: &mut [u8]) -> Result<()> {
        whole(from, to)?;
        self.engine.encrypt(from, to, &mut self.vectors(sector))
    }
}

fn whole(from: &[u8], to: &[u8]) -> Result<()> {
    if from.len() == to.len() && from.len().is_multiple_of(SECTOR) { Ok(()) } else { Err(Error::code(EIO)) }
}
