//! The signed proof of who somebody is (an ID token): its signature and what it must say.

use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::signature::{self as sig, RsaPublicKeyComponents, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde_json::Value;

/// Clocks that disagree a little.
const MARGIN: u64 = 120;
/// It comes straight from the provider, so an older one is not the one we asked for.
const MAX_AGE: u64 = 600;
const MAX_KEYS: usize = 100;

enum Public {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    /// As a point without compression, and whether it is P-384.
    Ec { point: Vec<u8>, p384: bool },
    Ed25519(Vec<u8>),
}

pub struct Key {
    id: Option<String>,
    /// If it is only for one algorithm.
    alg: Option<String>,
    public: Public,
}

pub enum Verdict {
    Good(Value),
    /// Perhaps they have just changed it.
    UnknownKey,
}

fn decode(v: &Value) -> Option<Vec<u8>> {
    BASE64.decode(v.as_str()?).ok()
}

/// The ones that can be used; providers may also publish others.
pub fn keys(set: &Value) -> Vec<Key> {
    let list = set["keys"].as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter().take(MAX_KEYS).filter_map(key).collect()
}

fn key(k: &Value) -> Option<Key> {
    if k["use"].as_str().is_some_and(|u| u != "sig") {
        return None;
    }
    let public = match (k["kty"].as_str()?, k["crv"].as_str().unwrap_or_default()) {
        ("RSA", _) => {
            let strip = |v: Vec<u8>| v.iter().position(|b| *b != 0).map(|i| v[i..].to_vec());
            Public::Rsa { n: strip(decode(&k["n"])?)?, e: strip(decode(&k["e"])?)? }
        }
        ("EC", curve @ ("P-256" | "P-384")) => {
            let (x, y, size) = (decode(&k["x"])?, decode(&k["y"])?, if curve == "P-384" { 48 } else { 32 });
            if x.len() != size || y.len() != size {
                return None;
            }
            Public::Ec { point: [&[4], &x[..], &y[..]].concat(), p384: size == 48 }
        }
        ("OKP", "Ed25519") => Public::Ed25519(decode(&k["x"])?),
        _ => return None,
    };
    Some(Key { id: k["kid"].as_str().map(Into::into), alg: k["alg"].as_str().map(Into::into), public })
}

/// The whole list: neither `none` nor HMAC, with which our secret or a public key would sign.
const ALGORITHMS: &[&str] = &["RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "EdDSA"];

impl Key {
    /// `None` if the key is not of that kind. The kind comes from the key, never from the token.
    fn verify(&self, alg: &str, message: &[u8], signature: &[u8]) -> Option<bool> {
        if self.alg.as_ref().is_some_and(|a| a != alg) {
            return None;
        }
        let ok = match (&self.public, alg) {
            (Public::Rsa { n, e }, _) => {
                let how = match alg {
                    "RS256" => &sig::RSA_PKCS1_2048_8192_SHA256,
                    "RS384" => &sig::RSA_PKCS1_2048_8192_SHA384,
                    "RS512" => &sig::RSA_PKCS1_2048_8192_SHA512,
                    "PS256" => &sig::RSA_PSS_2048_8192_SHA256,
                    "PS384" => &sig::RSA_PSS_2048_8192_SHA384,
                    "PS512" => &sig::RSA_PSS_2048_8192_SHA512,
                    _ => return None,
                };
                RsaPublicKeyComponents { n, e }.verify(how, message, signature)
            }
            (Public::Ec { point, p384: false }, "ES256") => UnparsedPublicKey::new(&sig::ECDSA_P256_SHA256_FIXED, point).verify(message, signature),
            (Public::Ec { point, p384: true }, "ES384") => UnparsedPublicKey::new(&sig::ECDSA_P384_SHA384_FIXED, point).verify(message, signature),
            (Public::Ed25519(x), "EdDSA") => UnparsedPublicKey::new(&sig::ED25519, x).verify(message, signature),
            _ => return None,
        };
        Some(ok.is_ok())
    }
}

/// Only the signature: nothing inside can be trusted before it.
pub fn open(token: &str, keys: &[Key]) -> Result<Verdict> {
    let parts: Vec<&str> = token.split('.').collect();
    let [head, body, signature] = parts[..] else { bail!("the proof of the provider is not a signed token") };
    let read = |t: &str| BASE64.decode(t).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(Value::is_object).context("the proof of the provider cannot be read");
    let header = read(head)?;
    let alg = header["alg"].as_str().unwrap_or_default();
    ensure!(ALGORITHMS.contains(&alg), "the provider signs with {:?}, which is not accepted: choose RS256 or ES256 there", alg.chars().take(20).collect::<String>());
    ensure!(header.get("crit").is_none(), "the proof of the provider demands something unknown");
    let signature = BASE64.decode(signature).context("the signature of the provider cannot be read")?;
    let id = header["kid"].as_str();
    let fits = |k: &&Key| id.is_none() || k.id.as_deref() == id;
    let message = &token.as_bytes()[..head.len() + 1 + body.len()];
    let tried: Vec<bool> = keys.iter().filter(fits).filter_map(|k| k.verify(alg, message, &signature)).collect();
    if tried.is_empty() {
        return Ok(Verdict::UnknownKey);
    }
    ensure!(tried.contains(&true), "the signature of the provider is not valid");
    Ok(Verdict::Good(read(body)?))
}

pub struct Expected<'a> {
    pub issuer: &'a str,
    pub client: &'a str,
    pub nonce: &'a str,
    pub now: u64,
}

/// Returns the subject.
pub fn check(c: &Value, want: &Expected) -> Result<String> {
    let text = |name: &str| c[name].as_str().unwrap_or_default();
    ensure!(text("iss") == want.issuer, "the proof was issued by {:?}, not by the provider", text("iss").chars().take(200).collect::<String>());
    let audience: Vec<&str> = match &c["aud"] {
        Value::String(a) => vec![a],
        Value::Array(l) => l.iter().map(|a| a.as_str().unwrap_or_default()).collect(),
        _ => vec![],
    };
    ensure!(audience.contains(&want.client), "the proof is for another application");
    let party = c.get("azp").map(|a| a.as_str().unwrap_or_default());
    ensure!(party.map_or(audience.len() == 1, |p| p == want.client), "the proof was given to another application");
    // Not a number, or a negative one, is not a date.
    let date = |name: &str| c[name].as_u64().or_else(|| c[name].as_f64().filter(|d| *d >= 0.0).map(|d| d as u64));
    let (ends, issued) = (date("exp").context("the proof does not say when it ends")?, date("iat").context("the proof does not say when it was issued")?);
    let clock = "check the clocks of this server and of the provider";
    ensure!(ends > want.now.saturating_sub(MARGIN), "the proof expired {} seconds ago: {clock}", want.now - ends);
    ensure!(issued <= want.now + MARGIN && date("nbf").is_none_or(|d| d <= want.now + MARGIN), "the proof comes from the future: {clock}");
    ensure!(issued >= want.now.saturating_sub(MAX_AGE), "the proof was issued {} seconds ago: {clock}", want.now - issued);
    ensure!(text("nonce") == want.nonce, "the proof belongs to another attempt to sign in");
    let subject = text("sub");
    ensure!(!subject.is_empty() && subject.len() <= 255, "the proof does not say who it is about");
    Ok(subject.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_claim_counts() {
        let now = 1_800_000_000;
        let want = Expected { issuer: "https://idp", client: "oxhive", nonce: "n", now };
        let good = json!({ "iss": "https://idp", "aud": "oxhive", "sub": "42", "nonce": "n", "iat": now, "exp": now + 300 });
        assert_eq!(check(&good, &want).unwrap(), "42");
        let with = |k: &str, v: Value| {
            let mut c = good.clone();
            c[k] = v;
            check(&c, &want)
        };
        for (k, v) in [
            ("aud", json!(["oxhive"])), ("azp", json!("oxhive")), ("exp", json!(now - 60)), ("iat", json!(now + 60)), ("nbf", json!(now + 60)), ("iat", json!(now as f64 + 0.5)),
        ] {
            with(k, v.clone()).unwrap_or_else(|e| panic!("{k} {v}: {e}"));
        }
        for (k, v) in [
            ("iss", json!("https://idp/")), ("iss", json!(null)), ("aud", json!("other")), ("aud", json!([])), ("aud", json!(null)),
            ("aud", json!(["oxhive", "other"])), ("azp", json!("other")), ("azp", json!(5)), ("exp", json!(now - 200)), ("exp", json!(null)), ("exp", json!("9999999999")), ("exp", json!(-1)),
            ("iat", json!(now + 200)), ("iat", json!(now - 1000)), ("iat", json!(null)), ("nbf", json!(now + 200)), ("nonce", json!("m")), ("nonce", json!(null)), ("sub", json!("")), ("sub", json!(7)), ("sub", json!("a".repeat(256))),
        ] {
            assert!(with(k, v.clone()).is_err(), "{k} {v}");
        }
        let mut both = good.clone();
        (both["aud"], both["azp"]) = (json!(["oxhive", "other"]), json!("oxhive"));
        check(&both, &want).unwrap();
    }
}
