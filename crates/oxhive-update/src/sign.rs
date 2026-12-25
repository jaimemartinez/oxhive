//! The signatures of `minisign`: https://jedisct1.github.io/minisign/#signature-format. Only the ones
//! that it makes by default, over the BLAKE2b of the file, so that a big one is not kept in memory.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use blake2::{Blake2b512, Digest};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::io::Read;
use std::path::Path;

pub struct Key {
    id: [u8; 8],
    key: [u8; 32],
}

fn decode<const N: usize>(line: &str) -> Option<[u8; N]> {
    STANDARD.decode(line.trim()).ok()?.try_into().ok()
}

impl Key {
    pub fn parse(text: &str) -> Option<Self> {
        let all: [u8; 42] = decode(text.lines().find(|l| !l.starts_with("untrusted comment:") && !l.trim().is_empty())?)?;
        (&all[..2] == b"Ed").then(|| Self { id: all[2..10].try_into().unwrap(), key: all[10..].try_into().unwrap() })
    }
}

/// Those in the `.pub` files of some folders. One that is not understood is not trusted, and that is told.
pub fn keys(dirs: &[&Path]) -> Vec<Key> {
    let files = dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == "pub")).filter_map(|p| {
        let key = std::fs::read_to_string(&p).ok().as_deref().and_then(Key::parse);
        if key.is_none() { eprintln!("{} is not a public key of minisign", p.display()) }
        key
    }).collect()
}

/// The comment that was signed with the file, if one of the keys signed both.
pub fn verify(mut file: impl Read, signature: &str, keys: &[Key]) -> Result<String, String> {
    let bad = || String::from("the signature is not one of minisign: give the .minisig file that came with the package");
    let lines: Vec<&str> = signature.lines().map(|l| l.trim_end_matches('\r')).collect();
    let [_, first, comment, second, ..] = lines[..] else { return Err(bad()) };
    let comment = comment.strip_prefix("trusted comment: ").ok_or_else(bad)?;
    let (sig, global): ([u8; 74], [u8; 64]) = (decode(first).ok_or_else(bad)?, decode(second).ok_or_else(bad)?);
    if &sig[..2] != b"ED" {
        return Err(bad());
    }
    let key = keys.iter().find(|k| k.id == sig[2..10]).ok_or("it was signed with a key that this node does not trust")?;
    let mut hash = Blake2b512::new();
    let mut part = vec![0; 1 << 20];
    loop {
        match file.read(&mut part).map_err(|e| e.to_string())? {
            0 => break,
            n => hash.update(&part[..n]),
        }
    }
    let key = UnparsedPublicKey::new(&ED25519, key.key);
    let wrong = |_| String::from("the package is not the one that was signed: it was changed or did not arrive whole");
    key.verify(&hash.finalize(), &sig[10..]).map_err(wrong)?;
    key.verify(&[&sig[10..], comment.as_bytes()].concat(), &global).map_err(wrong)?;
    Ok(comment.to_string())
}

/// To sign in the tests as `minisign -S` does.
#[doc(hidden)]
pub mod testing {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    pub struct Signer(Ed25519KeyPair, [u8; 8]);

    impl Signer {
        pub fn new(seed: u8) -> Self {
            Self(Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap(), [seed; 8])
        }
        pub fn public(&self) -> String {
            format!("untrusted comment: test\n{}\n", STANDARD.encode([b"Ed", &self.1[..], self.0.public_key().as_ref()].concat()))
        }
        pub fn sign(&self, file: &[u8], comment: &str) -> String {
            let sig = self.0.sign(&Blake2b512::digest(file));
            let global = self.0.sign(&[sig.as_ref(), comment.as_bytes()].concat());
            format!("untrusted comment: x\n{}\ntrusted comment: {comment}\n{}\n", STANDARD.encode([b"ED", &self.1[..], sig.as_ref()].concat()), STANDARD.encode(global.as_ref()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::Signer, *};

    #[test]
    fn only_what_a_trusted_key_signed() {
        let (ours, other) = (Signer::new(1), Signer::new(2));
        let keys = [Key::parse(&ours.public()).unwrap()];
        let sig = ours.sign(b"package", "oxhive 2");
        assert_eq!(verify(&b"package"[..], &sig, &keys).unwrap(), "oxhive 2");
        assert_eq!(verify(&b"package"[..], &sig.replace('\n', "\r\n"), &keys).unwrap(), "oxhive 2");
        assert!(verify(&b"packagE"[..], &sig, &keys).unwrap_err().contains("changed"));
        assert!(verify(&b"package"[..], &sig.replace("oxhive 2", "oxhive 3"), &keys).unwrap_err().contains("changed"));
        assert!(verify(&b"package"[..], &other.sign(b"package", "x"), &keys).unwrap_err().contains("does not trust"));
        assert!(verify(&b"package"[..], &sig, &[]).is_err());
        for bad in ["", "a\nb\nc\nd", &sig[..sig.len() / 2]] {
            assert!(verify(&b"package"[..], bad, &keys).is_err());
        }
        assert!(Key::parse("untrusted comment: x\nabcd").is_none() && Key::parse("").is_none());
    }

    #[test]
    fn a_key_is_read_with_or_without_its_comment() {
        let public = Signer::new(3).public();
        assert!(Key::parse(&public).is_some() && Key::parse(public.lines().nth(1).unwrap()).is_some());
    }
}
