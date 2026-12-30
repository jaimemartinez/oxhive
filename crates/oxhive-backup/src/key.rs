//! Keys of an encrypted repository. Everything hangs from one random key, which is stored
//! wrapped twice: with a passphrase and with a recovery key.

use anyhow::{Context, Result, anyhow, bail, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const NONCE: usize = 24;
const PREFIX: &str = "oxhive-recovery";
const SHORTEST: usize = 12;

pub type Key = Zeroizing<[u8; 32]>;

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|e| anyhow!("the system gives no random numbers: {e}"))?;
    Ok(b)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = s.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    let (pairs, rest) = digits.as_ref()?.as_chunks::<2>();
    rest.is_empty().then(|| pairs.iter().map(|p| p[0] << 4 | p[1]).collect())
}

/// `name` is authenticated but not stored: the contents are only valid under it. The nonce is
/// random, and long enough never to repeat.
fn seal(c: &XChaCha20Poly1305, name: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<NONCE>()?;
    let body = c.encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: name }).map_err(|_| anyhow!("cannot encrypt"))?;
    Ok([&nonce[..], &body].concat())
}

fn unseal(c: &XChaCha20Poly1305, name: &[u8], stored: &[u8]) -> Result<Vec<u8>> {
    let (nonce, body) = stored.split_first_chunk::<NONCE>().context("incomplete file")?;
    c.decrypt(&XNonce::from(*nonce), Payload { msg: body, aad: name }).map_err(|_| anyhow!("altered, damaged or from another repository"))
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&(**key).into())
}

/// Work needed to try one passphrase. Lower than the default only in tests.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Cost {
    pub memory_kib: u32,
    pub passes: u32,
}

impl Default for Cost {
    /// The second recommendation of RFC 9106, for machines without memory to spare.
    fn default() -> Self {
        Self { memory_kib: 64 << 10, passes: 3 }
    }
}

/// What opens an encrypted repository.
pub enum Secret {
    /// Comes from `parse`, which rejects the short ones.
    #[non_exhaustive]
    Passphrase(Zeroizing<String>),
    Recovery(RecoveryKey),
}

impl Secret {
    /// A recovery key is recognized by its prefix; anything else is a passphrase.
    pub fn parse(text: &str) -> Result<Self> {
        if RecoveryKey::looks(text) {
            return RecoveryKey::parse(text).map(Self::Recovery);
        }
        ensure!(text.chars().count() >= SHORTEST, "the passphrase needs at least {SHORTEST} characters");
        Ok(Self::Passphrase(Zeroizing::new(text.to_owned())))
    }

    /// Reads the single line of a file, which others must not be able to read and which must be
    /// outside the `repos`: beside the data, a key protects nothing and is lost with it.
    pub fn from_file(path: &Path, repos: &[&Path]) -> Result<Self> {
        Self::from_file_outside(path, &real(repos))
    }

    /// The same for who knows already where the repositories really are, without looking at their drives.
    pub fn from_file_outside(path: &Path, repos: &[PathBuf]) -> Result<Self> {
        let at = path.display();
        let f = File::open(path).with_context(|| format!("cannot read the key file {at}"))?;
        outside(path, repos)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = f.metadata()?.permissions().mode();
            ensure!(mode & 0o077 == 0, "other users can use the key file {at}: run chmod 600 on it");
        }
        let mut text = Zeroizing::new(String::with_capacity(4097));
        f.take(4097).read_to_string(&mut text).with_context(|| format!("the key file {at} is not text"))?;
        ensure!(text.len() <= 4096, "the key file {at} is too big");
        // Windows editors may add a mark at the beginning.
        let line = text.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']);
        ensure!(!line.contains(['\r', '\n']), "the key file {at} must have a single line");
        Self::parse(line).with_context(|| format!("the key file {at} is not valid"))
    }
}

fn real(repos: &[&Path]) -> Vec<PathBuf> {
    repos.iter().filter_map(|r| r.canonicalize().ok()).collect()
}

fn outside(path: &Path, repos: &[PathBuf]) -> Result<()> {
    let real = path.canonicalize()?;
    let inside = repos.iter().any(|r| real.starts_with(r));
    ensure!(!inside, "{} is inside the repository: keep it somewhere else", path.display());
    Ok(())
}

/// 128 random bits to print and keep. It opens the repository when the passphrase is lost.
pub struct RecoveryKey(Zeroizing<[u8; 16]>);

/// A recovery key that somebody has proved to have kept. Repositories accept no other.
pub struct Confirmed(RecoveryKey);

impl RecoveryKey {
    pub fn generate() -> Result<Self> {
        Ok(Self(Zeroizing::new(random()?)))
    }

    fn check(&self) -> [u8; 2] {
        let h = blake3::hash(&*self.0);
        [h.as_bytes()[0], h.as_bytes()[1]]
    }

    /// The text to keep. Show it once and never log it.
    pub fn reveal(&self) -> Zeroizing<String> {
        let digits = Zeroizing::new(hex(&*self.0) + &hex(&self.check()));
        let groups: Vec<&str> = (0..digits.len()).step_by(4).map(|i| &digits[i..i + 4]).collect();
        Zeroizing::new(format!("{PREFIX}-{}", groups.join("-")))
    }

    /// Writes the key to a new file that only its owner can read.
    pub fn save(&self, path: &Path, repos: &[&Path]) -> Result<()> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        outside(parent, &real(repos))?;
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(path).with_context(|| format!("cannot create {}", path.display()))?;
        writeln!(f, "{}", *self.reveal())?;
        Ok(f.sync_all()?)
    }

    /// `typed` is what the person kept. Until it matches, nothing can be created with this key;
    /// after a mistake it can be tried again.
    pub fn confirm(&self, typed: &str) -> Result<Confirmed> {
        let typed = Self::parse(typed)?;
        ensure!(typed.0 == self.0, "that is not the recovery key that was shown");
        Ok(Confirmed(typed))
    }

    fn plain(text: &str) -> Zeroizing<String> {
        Zeroizing::new(text.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_lowercase()).collect())
    }

    fn looks(text: &str) -> bool {
        Self::plain(text).starts_with(&PREFIX.replace('-', ""))
    }

    fn parse(text: &str) -> Result<Self> {
        let plain = Self::plain(text);
        let digits = plain.strip_prefix(&PREFIX.replace('-', "")).with_context(|| format!("a recovery key starts with {PREFIX}"))?;
        let bytes = Zeroizing::new(unhex(digits).unwrap_or_default());
        if let Some((key, check)) = bytes.split_first_chunk::<16>() {
            let key = Self(Zeroizing::new(*key));
            if key.check() == check {
                return Ok(key);
            }
        }
        bail!("the recovery key has a mistake: some character is wrong or missing")
    }

    fn wrapping(&self) -> XChaCha20Poly1305 {
        cipher(&self.derive("oxhive-backup v2 recovery key"))
    }

    /// A key for one use, which says nothing about this one nor those of other uses.
    pub fn derive(&self, purpose: &str) -> Key {
        Zeroizing::new(blake3::derive_key(purpose, &*self.0))
    }
}

impl Confirmed {
    pub fn key(&self) -> &RecoveryKey {
        &self.0
    }
}

/// The same way of keeping a key wrapped, for keys that are not of a repository.
pub mod wrap {
    use super::*;

    pub fn new_key() -> Result<Key> {
        Ok(Zeroizing::new(random()?))
    }

    /// `name` says what it is, and has to be the same to open it.
    pub fn close(with: &Key, name: &str, plain: &[u8]) -> Result<String> {
        Ok(hex(&seal(&cipher(with), name.as_bytes(), plain)?))
    }

    pub fn open(with: &Key, name: &str, stored: &str) -> Result<Key> {
        let stored = unhex(stored).context("it is damaged")?;
        let plain = Zeroizing::new(unseal(&cipher(with), name.as_bytes(), &stored).map_err(|_| anyhow!("it is of another key, or damaged"))?);
        Ok(Zeroizing::new(plain[..].try_into().context("it is damaged")?))
    }

    /// Wrapped with a passphrase.
    #[derive(Clone, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct ByPassphrase {
        memory_kib: u32,
        passes: u32,
        salt: String,
        key: String,
    }

    impl ByPassphrase {
        pub fn new(secret: &Secret, cost: Cost, name: &str, key: &Key) -> Result<Self> {
            let Secret::Passphrase(p) = secret else { bail!("that is a recovery key: choose a passphrase of your own") };
            let salt: [u8; 16] = random()?;
            let sealed = seal(&stretch(p, &salt, cost)?, name.as_bytes(), &**key)?;
            Ok(Self { memory_kib: cost.memory_kib, passes: cost.passes, salt: hex(&salt), key: hex(&sealed) })
        }

        pub fn open(&self, secret: &Secret, name: &str) -> Result<Key> {
            let Secret::Passphrase(p) = secret else { bail!("that is a recovery key, not the passphrase") };
            let (salt, stored) = (unhex(&self.salt).context("it is damaged")?, unhex(&self.key).context("it is damaged")?);
            let with = stretch(p, &salt, Cost { memory_kib: self.memory_kib, passes: self.passes })?;
            let plain = Zeroizing::new(unseal(&with, name.as_bytes(), &stored).map_err(|_| anyhow!("that is not the passphrase"))?);
            Ok(Zeroizing::new(plain[..].try_into().context("it is damaged")?))
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ByPassphrase {
    #[serde(flatten)]
    cost: Cost,
    salt: String,
    key: String,
}

/// The wrapped key, as kept in `format.json`.
#[derive(Serialize, Deserialize)]
pub(crate) struct Header {
    pub format: u32,
    passphrase: ByPassphrase,
    recovery: String,
}

fn stretch(passphrase: &str, salt: &[u8], cost: Cost) -> Result<XChaCha20Poly1305> {
    // These come from a file that anyone could have altered: they must not exhaust the memory.
    ensure!(cost.memory_kib <= 1 << 20 && cost.passes <= 16, "the cost of the passphrase is out of range");
    let params = Params::new(cost.memory_kib, cost.passes, 1, None).map_err(|e| anyhow!("invalid passphrase cost: {e}"))?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *key)
        .map_err(|e| anyhow!("cannot use the passphrase: {e}"))?;
    Ok(cipher(&key))
}

const BY_PASSPHRASE: &[u8] = b"key by passphrase";
const BY_RECOVERY: &[u8] = b"key by recovery";

impl Header {
    pub fn new(format: u32, keys: &Keys, passphrase: &Secret, recovery: &Confirmed, cost: Cost) -> Result<Self> {
        Ok(Self { format, passphrase: keys.by_passphrase(passphrase, cost)?, recovery: keys.by_recovery(recovery)? })
    }

    pub fn set_passphrase(&mut self, keys: &Keys, passphrase: &Secret, cost: Cost) -> Result<()> {
        self.passphrase = keys.by_passphrase(passphrase, cost)?;
        Ok(())
    }

    pub fn set_recovery(&mut self, keys: &Keys, recovery: &Confirmed) -> Result<()> {
        self.recovery = keys.by_recovery(recovery)?;
        Ok(())
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        let h: Self = serde_json::from_slice(bytes)?;
        ensure!(h.format == crate::repo::ENCRYPTED, "unknown format");
        Ok(h)
    }

    pub fn unlock(&self, secret: &Secret) -> Result<Keys> {
        let (cipher, name, stored, what) = match secret {
            Secret::Passphrase(p) => {
                let salt = unhex(&self.passphrase.salt).context("damaged format.json")?;
                (stretch(p, &salt, self.passphrase.cost)?, BY_PASSPHRASE, &self.passphrase.key, "passphrase")
            }
            Secret::Recovery(r) => (r.wrapping(), BY_RECOVERY, &self.recovery, "recovery key"),
        };
        let stored = unhex(stored).context("damaged format.json")?;
        let key = unseal(&cipher, name, &stored).map(Zeroizing::new);
        let key = key.map_err(|_| anyhow!("wrong {what}: it does not open this repository"))?;
        Ok(Keys::new(Zeroizing::new(key[..].try_into().context("damaged format.json")?)))
    }
}

/// The repository key, and those derived from it, one for each use.
pub(crate) struct Keys {
    main: Key,
    names: Key,
    chunks: XChaCha20Poly1305,
    records: XChaCha20Poly1305,
}

impl Keys {
    pub fn generate() -> Result<Self> {
        Ok(Self::new(Zeroizing::new(random()?)))
    }

    fn new(main: Key) -> Self {
        let derive = |use_: &str| Zeroizing::new(blake3::derive_key(use_, &*main));
        Self {
            names: derive("oxhive-backup v2 chunk names"),
            chunks: cipher(&derive("oxhive-backup v2 chunk contents")),
            records: cipher(&derive("oxhive-backup v2 records")),
            main,
        }
    }

    pub fn name(&self, data: &[u8]) -> [u8; 32] {
        *blake3::keyed_hash(&self.names, data).as_bytes()
    }

    pub fn seal_chunk(&self, id: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
        seal(&self.chunks, id, plain)
    }

    pub fn open_chunk(&self, id: &[u8; 32], stored: &[u8]) -> Result<Vec<u8>> {
        unseal(&self.chunks, id, stored)
    }

    /// `kind` is the folder, so that a file is not valid in another one either.
    /// What opens them may be another passphrase.
    pub fn same(&self, other: &Keys) -> bool {
        *self.main == *other.main
    }

    pub fn seal_record(&self, kind: &str, id: &str, plain: &[u8]) -> Result<Vec<u8>> {
        seal(&self.records, format!("{kind}/{id}").as_bytes(), plain)
    }

    pub fn open_record(&self, kind: &str, id: &str, stored: &[u8]) -> Result<Vec<u8>> {
        unseal(&self.records, format!("{kind}/{id}").as_bytes(), stored)
    }

    fn by_passphrase(&self, secret: &Secret, cost: Cost) -> Result<ByPassphrase> {
        let Secret::Passphrase(p) = secret else { bail!("that is a recovery key: choose a passphrase of your own") };
        let salt: [u8; 16] = random()?;
        let key = seal(&stretch(p, &salt, cost)?, BY_PASSPHRASE, &*self.main)?;
        Ok(ByPassphrase { cost, salt: hex(&salt), key: hex(&key) })
    }

    fn by_recovery(&self, key: &Confirmed) -> Result<String> {
        Ok(hex(&seal(&key.0.wrapping(), BY_RECOVERY, &*self.main)?))
    }
}
