//! Codes of the second factor (RFC 6238 with SHA-1 and 30 s, what every authenticator supports).

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const STEP_SECS: u64 = 30;

pub fn base32(bytes: &[u8]) -> String {
    let (mut out, mut acc, mut bits) = (String::new(), 0u32, 0);
    for b in bytes {
        acc = acc << 8 | *b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(acc >> bits & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(acc << (5 - bits) & 31) as usize] as char);
    }
    out
}

fn from_base32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for c in text.bytes() {
        acc = acc << 5 | ALPHABET.iter().position(|a| *a == c)? as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn step(time: u64) -> u64 {
    time / STEP_SECS
}

fn number(secret: &[u8], step: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC takes keys of any length");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let at = (h[19] & 15) as usize;
    u32::from_be_bytes([h[at] & 127, h[at + 1], h[at + 2], h[at + 3]])
}

/// The six digits that an authenticator with this base32 secret shows in that step.
pub fn code(secret: &str, step: u64) -> Option<String> {
    let secret = from_base32(secret).filter(|s| !s.is_empty())?;
    Some(format!("{:06}", number(&secret, step) % 1_000_000))
}

/// The step a code belongs to, with one of margin for clocks that disagree. Steps up to `last`
/// are spent: a code that somebody saw being typed is worth nothing.
pub fn matching(secret: &str, given: &str, time: u64, last: u64) -> Option<u64> {
    let now = step(time);
    (now.saturating_sub(1)..=now + 1).find(|s| *s > last && code(secret, *s).is_some_and(|c| c == given))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_vectors_of_rfc_6238() {
        for (time, expected) in
            [(59, 94287082), (1111111109, 7081804), (1111111111, 14050471), (1234567890, 89005924), (2000000000, 69279037), (20000000000, 65353130)]
        {
            assert_eq!(number(b"12345678901234567890", step(time)) % 100_000_000, expected, "{time}");
        }
        let secret = base32(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(code(&secret, 1).unwrap(), "287082");
        assert_eq!(code(&secret, step(1111111109)).unwrap(), "081804", "leading zeros are kept");
    }

    #[test]
    fn base32_follows_rfc_4648() {
        for (plain, text) in [("", ""), ("f", "MY"), ("fo", "MZXQ"), ("foo", "MZXW6"), ("foob", "MZXW6YQ"), ("fooba", "MZXW6YTB"), ("foobar", "MZXW6YTBOI")] {
            assert_eq!(base32(plain.as_bytes()), text);
            assert_eq!(from_base32(text).unwrap(), plain.as_bytes());
        }
        assert!(from_base32("MZ1").is_none());
    }

    #[test]
    fn codes_have_a_short_window_and_work_once() {
        let secret = base32(b"12345678901234567890");
        let c = |s| code(&secret, s).unwrap();
        for s in 99..=101 {
            assert_eq!(matching(&secret, &c(s), 3000, 0), Some(s));
        }
        assert_eq!(matching(&secret, &c(98), 3000, 0), None);
        assert_eq!(matching(&secret, &c(102), 3000, 0), None);
        assert_eq!(matching(&secret, &c(100), 3000, 100), None, "already used");
        assert_eq!(matching(&secret, &c(99), 3000, 100), None, "older than the last one used");
        assert_eq!(matching(&secret, "", 3000, 0), None);
        assert_eq!(matching("", "000000", 3000, 0), None, "a damaged secret opens nothing");
    }
}
