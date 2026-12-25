//! Passkeys (WebAuthn): the file that keeps them and the checks of what a browser sends.
//!
//! Only public keys are kept here. They live in a file of their own because an earlier version
//! would refuse the whole `users.json` for a field that it does not know.

use crate::tls::Secured;
use anyhow::Context;
use aws_lc_rs::signature::{self as sig, UnparsedPublicKey, VerificationAlgorithm};
use axum::extract::FromRequestParts;
use axum::http::{header, request::Parts};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use x509_parser::prelude::{FromDer, SubjectPublicKeyInfo};

/// The longest that the standard allows.
const MAX_ID: usize = 1023;
/// Flags of the authenticator: somebody was there, it checked who, and it brings a new key.
const PRESENT: u8 = 1;
const VERIFIED: u8 = 4;
const NEW_KEY: u8 = 0x40;
/// Everything before the key itself in the public keys of these two kinds, which is always the same.
const P256: &[u8] = &[0x30, 0x59, 0x30, 0x13, 6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7, 3, 0x42, 0];
const ED25519: &[u8] = &[0x30, 0x2a, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 3, 0x21, 0];
const RSA: &str = "1.2.840.113549.1.1.1";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Algorithm {
    ES256,
    EdDSA,
    RS256,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    /// The one that the device gave it, in base64url like the key.
    pub id: String,
    pub name: String,
    /// The name of this server when it was added: browsers use it only there.
    pub at: String,
    pub algorithm: Algorithm,
    pub key: String,
    /// How many times it was used, if the device counts them.
    pub count: u32,
    pub created: u64,
    pub used: Option<u64>,
}

/// The passkeys of one user.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    /// Hash of the hash of the password they had. With another one these are of nobody: it was
    /// changed, or the name is of somebody else now, by a version that does not know this file.
    pub password: String,
    /// What the devices call the user: nothing that says who they are.
    pub handle: String,
    /// The password alone is not enough.
    #[serde(default)]
    pub required: bool,
    pub keys: Vec<Passkey>,
}

pub type Owners = BTreeMap<String, Owner>;

pub fn file(data: &Path) -> PathBuf {
    data.join("passkeys.json")
}

/// A damaged file is an error and not an empty one: that would let in with only the password.
pub fn load(data: &Path) -> anyhow::Result<Owners> {
    match std::fs::read(file(data)) {
        Ok(b) => serde_json::from_slice(&b).context("passkeys.json is damaged"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Owners::new()),
        Err(e) => Err(e).context("could not read passkeys.json"),
    }
}

/// Where the browser is, which it signs. `None` where browsers do not use passkeys: with an
/// address instead of a name, or without HTTPS.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub name: String,
    whole: String,
}

impl Origin {
    fn of(host: &str, secure: bool) -> Option<Self> {
        let url = url::Url::parse(&format!("{}://{host}", if secure { "https" } else { "http" })).ok()?;
        let name = url.domain()?.to_string();
        let here = name == "localhost" || name.ends_with(".localhost");
        (secure || here).then(|| Self { name, whole: url.origin().ascii_serialization() })
    }
}

pub struct At(pub Option<Origin>);

impl<S: Sync> FromRequestParts<S> for At {
    type Rejection = Infallible;
    async fn from_request_parts(p: &mut Parts, _: &S) -> Result<Self, Infallible> {
        let host = p.headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
        Ok(Self(Origin::of(host, Secured::of(&p.extensions, &p.headers).0)))
    }
}

/// What the browser gives when a passkey is used. Everything in base64url.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub id: String,
    pub client_data: String,
    pub authenticator_data: String,
    pub signature: String,
    /// What the device calls the user, if it says it.
    #[serde(default)]
    pub user_handle: Option<String>,
}

/// What the browser gives for a new passkey. Everything in base64url, except the name.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPasskey {
    /// To tell it from the others.
    pub name: String,
    pub client_data: String,
    pub authenticator_data: String,
    /// As `getPublicKey()` gives it.
    pub public_key: String,
}

/// Why it is not good, for the log.
type Checked<T> = Result<T, &'static str>;

fn decode(text: &str) -> Checked<Vec<u8>> {
    BASE64.decode(text).map_err(|_| "it cannot be read")
}

/// Returns the challenge that was answered.
fn client(raw: &[u8], kind: &str, at: &Origin) -> Checked<Vec<u8>> {
    let v: Value = serde_json::from_slice(raw).map_err(|_| "it cannot be read")?;
    if v["type"] != kind {
        return Err("it was made for something else");
    }
    // Here falls whoever copies the page to ask for it somewhere else.
    if v["origin"] != at.whole.as_str() || v["crossOrigin"] == true || v.get("topOrigin").is_some() {
        return Err("it was made for another page");
    }
    decode(v["challenge"].as_str().unwrap_or_default())
}

/// The flags, the count and the rest.
fn authenticator<'a>(raw: &'a [u8], at: &Origin) -> Checked<(u8, u32, &'a [u8])> {
    let (head, rest) = raw.split_at_checked(37).ok_or("it is not whole")?;
    if head[..32] != Sha256::digest(&at.name)[..] {
        return Err("it is for another server");
    }
    if head[32] & PRESENT == 0 {
        return Err("nobody was there");
    }
    Ok((head[32], u32::from_be_bytes([head[33], head[34], head[35], head[36]]), rest))
}

fn public(der: &[u8]) -> Checked<(Algorithm, Vec<u8>)> {
    if let Some(k) = der.strip_prefix(P256).filter(|k| k.len() == 65 && k[0] == 4) {
        return Ok((Algorithm::ES256, k.into()));
    }
    if let Some(k) = der.strip_prefix(ED25519).filter(|k| k.len() == 32) {
        return Ok((Algorithm::EdDSA, k.into()));
    }
    match SubjectPublicKeyInfo::from_der(der) {
        Ok(([], k)) if k.algorithm.algorithm.to_id_string() == RSA => Ok((Algorithm::RS256, k.subject_public_key.data.to_vec())),
        _ => Err("its kind of key is not accepted"),
    }
}

impl NewPasskey {
    /// The passkey, and the challenge, which is for the caller to check. There is no signature
    /// here: who made the device is not asked, so nothing would say more than the session does.
    pub fn read(self, at: &Origin, now: u64) -> Checked<(Passkey, Vec<u8>)> {
        let challenge = client(&decode(&self.client_data)?, "webauthn.create", at)?;
        let data = decode(&self.authenticator_data)?;
        let (flags, count, rest) = authenticator(&data, at)?;
        // 16 bytes say the model.
        let size = rest.get(16..18).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
        let id = size.filter(|n| flags & NEW_KEY != 0 && (1..=MAX_ID).contains(n)).and_then(|n| rest.get(18..18 + n)).ok_or("it does not bring a key")?;
        let (algorithm, key) = public(&decode(&self.public_key)?)?;
        Ok((Passkey { id: BASE64.encode(id), name: self.name, at: at.name.clone(), algorithm, key: BASE64.encode(key), count, created: now, used: None }, challenge))
    }
}

impl Assertion {
    /// The challenge that it answers, whether the device checked who was there, and its count.
    pub fn check(&self, key: &Passkey, at: &Origin) -> Checked<(Vec<u8>, bool, u32)> {
        if self.id != key.id || at.name != key.at {
            return Err("it is another passkey");
        }
        let (client_data, data) = (decode(&self.client_data)?, decode(&self.authenticator_data)?);
        let challenge = client(&client_data, "webauthn.get", at)?;
        let (flags, count, _) = authenticator(&data, at)?;
        let how: &'static dyn VerificationAlgorithm = match key.algorithm {
            Algorithm::ES256 => &sig::ECDSA_P256_SHA256_ASN1,
            Algorithm::EdDSA => &sig::ED25519,
            Algorithm::RS256 => &sig::RSA_PKCS1_2048_8192_SHA256,
        };
        let message = [&data[..], &Sha256::digest(&client_data)[..]].concat();
        UnparsedPublicKey::new(how, decode(&key.key)?).verify(&message, &decode(&self.signature)?).map_err(|_| "its signature is not good")?;
        // Two devices with the same key would count each on its own.
        if (count > 0 || key.count > 0) && count <= key.count {
            return Err("its count went back: it may have been copied");
        }
        Ok((challenge, flags & VERIFIED != 0, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_where_browsers_use_them() {
        let at = |h: &str, s| Origin::of(h, s).map(|o| (o.name, o.whole));
        let is = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(at("Node.Example.com:8443", true), is("node.example.com", "https://node.example.com:8443"));
        assert_eq!(at("node.example.com:443", true), is("node.example.com", "https://node.example.com"));
        assert_eq!(at("localhost:8080", false), is("localhost", "http://localhost:8080"));
        for (h, s) in [("192.0.2.1", true), ("[2001:db8::1]:8443", true), ("node.example.com", false), ("notlocalhost", false), ("", true), ("a b", true)] {
            assert_eq!(at(h, s), None, "{h}");
        }
    }

    #[test]
    fn a_key_of_another_kind_is_refused() {
        assert_eq!(public(&[P256, &[4], &[7; 64]].concat()).unwrap().0, Algorithm::ES256);
        assert_eq!(public(&[ED25519, &[7; 32]].concat()).unwrap().0, Algorithm::EdDSA);
        for bad in [vec![], [P256, &[4], &[7; 63]].concat(), [P256, &[2], &[7; 64]].concat(), [ED25519, &[7; 33]].concat(), vec![0x30, 0x80], vec![0xff; 91]] {
            assert!(public(&bad).is_err(), "{bad:?}");
        }
    }
}
