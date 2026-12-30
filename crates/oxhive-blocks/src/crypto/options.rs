// Spec: docs/engine-specs/LUKS.md
//! What is asked of a new encrypted disk.

use super::cipher::{Spec, Vector};
use super::hash::Hash;
use super::secret;
use super::course::Stop;
use super::slots::{Made, payload};
use crate::error::code::ENOTSUP;
use crate::{Error, Result};

/// The options of a new disk, checked. The secret is only looked for when it is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    secret: String,
    spec: Spec,
    mode: String,
    hash: Hash,
    milliseconds: u64,
}

fn refused(name: &str, value: &str) -> Error {
    Error::invalid(format!("Parameter '{name}' does not accept value '{value}'"))
}

fn hash(name: &str, value: Option<&str>) -> Result<Option<Hash>> {
    value.map(|v| Hash::parse(v).ok_or_else(|| refused(name, v))).transpose()
}

impl Wanted {
    /// `get` gives each option by its name, without `prefix`, which is only for the messages.
    pub fn read(prefix: &str, get: &dyn Fn(&str) -> Option<String>) -> Result<Self> {
        let secret = get("key-secret").ok_or_else(|| missing(prefix))?;
        let name = get("cipher-alg").unwrap_or("aes-256".into());
        let (cipher, size) = Spec::cipher(&name).ok_or_else(|| match &name[..] {
            // Known, but the vectors of a disk are not made for its blocks.
            "des" | "3des" => Error::new(ENOTSUP, format!("Algorithm '{name}' not supported")),
            _ => refused("cipher-alg", &name),
        })?;
        let mode = get("cipher-mode").unwrap_or("xts".into());
        let mode = match &mode[..] {
            "ecb" | "cbc" | "xts" | "ctr" => Spec::mode(&mode)?,
            _ => return Err(refused("cipher-mode", &mode)),
        };
        let generator = get("ivgen-alg").unwrap_or("plain64".into());
        let mut with = hash("ivgen-hash-alg", get("ivgen-hash-alg").as_deref())?;
        let vector = match &generator[..] {
            "plain" => Vector::Plain,
            "plain64" => Vector::Plain64,
            "essiv" => Vector::Essiv(*with.get_or_insert(Hash::Sha256)),
            other => return Err(refused("ivgen-alg", other)),
        };
        let spec = Spec { cipher, size, mode, vector }.checked()?;
        let milliseconds = match get("iter-time") {
            None => 2000,
            Some(n) => n.parse().map_err(|_| Error::invalid("Parameter 'iter-time' expects a number"))?,
        };
        Ok(Self {
            secret,
            spec,
            // A hash that the generator does not need is written all the same.
            mode: format!("{}-{generator}{}", spec.mode_name(), with.map_or(String::new(), |h| format!(":{}", h.name()))),
            hash: hash("hash-alg", get("hash-alg").as_deref())?.unwrap_or(Hash::Sha256),
            milliseconds,
        })
    }

    /// Bytes that go before the data, without the work of making anything.
    pub fn before(&self) -> u64 {
        payload(self.spec.key_size())
    }

    /// Whether there is such a secret, and it can be a password.
    pub fn check(&self) -> Result<()> {
        secret::password(&self.secret).map(drop)
    }

    /// Takes as long as was asked for. `apart`: the data goes in another file.
    pub fn make(&self, apart: bool, stop: &Stop) -> Result<Made> {
        let password = secret::password(&self.secret)?;
        Made::new(self.spec, self.mode.clone(), self.hash, self.milliseconds, &password, apart, stop)
    }
}

pub(super) fn missing(prefix: &str) -> Error {
    Error::invalid(format!("Parameter '{prefix}key-secret' is required for cipher"))
}
