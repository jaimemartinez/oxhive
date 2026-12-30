// Public: the manual of GnuTLS, "Priority strings", and that of QEMU, "TLS setup"
// Own
//! The words of `priority`, which say how TLS may be spoken. Those that are used with disks are known, and any other is an error: whoever asked for less than
//! what there is has to know that they did not get it.

use rustls::crypto::CryptoProvider;
use rustls::{NamedGroup, SupportedProtocolVersion, version};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Priority {
    pub tls12: bool,
    pub tls13: bool,
    /// What it must not use to agree on a key.
    without: Vec<NamedGroup>,
}

impl Default for Priority {
    fn default() -> Self {
        Self { tls12: true, tls13: true, without: Vec::new() }
    }
}

const GROUPS: [(&str, NamedGroup, &str); 6] = [
    ("X25519", NamedGroup::X25519, "X25519"),
    ("SECP256R1", NamedGroup::secp256r1, "P-256"),
    ("SECP384R1", NamedGroup::secp384r1, "P-384"),
    ("X25519-MLKEM768", NamedGroup::X25519MLKEM768, "X25519MLKEM768"),
    ("SECP256R1-MLKEM768", NamedGroup::secp256r1MLKEM768, "SecP256r1MLKEM768"),
    ("SECP384R1-MLKEM1024", NamedGroup::secp384r1MLKEM1024, "SecP384r1MLKEM1024"),
];
/// Neither side has them here, so there is nothing to do to be without them.
const NEVER: [&str; 11] = [
    "VERS-SSL3.0", "VERS-TLS1.0", "VERS-TLS1.1", "VERS-DTLS-ALL", "ARCFOUR-128", "3DES-CBC", "MD5", "COMP-DEFLATE", "SIGN-ML-DSA-44", "SIGN-ML-DSA-65",
    "SIGN-ML-DSA-87",
];
/// Ways without certificates, which are added by the kind of the credentials.
const KINDS: [&str; 5] = ["ANON-DH", "ANON-ECDH", "PSK", "DHE-PSK", "ECDHE-PSK"];

impl Priority {
    /// The error says which word it is.
    pub fn read(text: &str) -> Result<Self, String> {
        let mut words = text.split(':');
        let base = words.next().unwrap_or_default();
        // `@NAME,OTHER`: what the settings of the system have under those names. There are none here, and ours is what is left.
        let is_name = |n: &str| !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric());
        if !matches!(base, "NORMAL" | "SYSTEM") && !base.strip_prefix('@').is_some_and(|all| all.split(',').all(is_name)) {
            return Err(format!("'{base}' is not known: it begins with NORMAL or @SYSTEM"));
        }
        let mut p = Self::default();
        for word in words {
            let (less, what) = match word.split_at_checked(1) {
                Some(("-" | "!", what)) => (true, what),
                Some(("+", what)) => (false, what),
                _ => return Err(format!("'{word}' is not known")),
            };
            match what {
                "VERS-ALL" | "VERS-TLS-ALL" => (p.tls12, p.tls13) = (!less, !less),
                "VERS-TLS1.2" => p.tls12 = !less,
                "VERS-TLS1.3" => p.tls13 = !less,
                _ if less && NEVER.contains(&what) || !less && KINDS.contains(&what) => {}
                _ => {
                    let group = what.strip_prefix("GROUP-").and_then(|g| GROUPS.iter().find(|(n, ..)| *n == g));
                    let Some((_, group, _)) = group else { return Err(format!("'{word}' is not supported")) };
                    p.without.retain(|g| g != group);
                    if less {
                        p.without.push(*group);
                    }
                }
            }
        }
        if !p.tls12 && !p.tls13 {
            return Err("no version of TLS is left".into());
        }
        if GROUPS[..3].iter().all(|(_, g, _)| p.without.contains(g)) {
            return Err("no group to agree on a key is left".into());
        }
        Ok(p)
    }

    pub fn versions(&self) -> Vec<&'static SupportedProtocolVersion> {
        [(self.tls13, &version::TLS13), (self.tls12, &version::TLS12)].into_iter().filter(|v| v.0).map(|v| v.1).collect()
    }

    pub fn limit(&self, mut to: CryptoProvider) -> CryptoProvider {
        to.kx_groups.retain(|g| !self.without.contains(&g.name()));
        to
    }

    /// The groups for OpenSSL, or `None` for its own list. A name that it does not know makes it refuse the whole list, and
    /// the older ones do not know the last three.
    pub fn groups(&self) -> Option<String> {
        let left = GROUPS[..3].iter().filter(|(_, g, _)| !self.without.contains(g)).map(|g| g.2);
        (!self.without.is_empty()).then(|| left.collect::<Vec<_>>().join(":"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_are_known_and_others() {
        let plain = Priority::default();
        for same in [
            "NORMAL",
            "@SYSTEM",
            "@QEMU,SYSTEM",
            "NORMAL:+ANON-DH",
            "NORMAL:-VERS-SSL3.0:-VERS-TLS1.0:-VERS-TLS1.1",
            "NORMAL:-VERS-TLS1.2:+VERS-TLS1.2",
            "@SYSTEM:-SIGN-ML-DSA-65:-SIGN-ML-DSA-44:-SIGN-ML-DSA-87",
        ] {
            assert_eq!(Priority::read(same).unwrap(), plain, "{same}");
        }
        let one = Priority::read("NORMAL:-VERS-ALL:+VERS-TLS1.3").unwrap();
        assert_eq!((one.tls12, one.tls13, one.versions().len()), (false, true, 1));
        // The example of the manual.
        let old = Priority::read("@SYSTEM:-GROUP-X25519-MLKEM768:-GROUP-SECP256R1-MLKEM768:-GROUP-SECP384R1-MLKEM1024").unwrap();
        let left: Vec<_> = old.limit(rustls::crypto::aws_lc_rs::default_provider()).kx_groups.iter().map(|g| g.name()).collect();
        assert!(left.len() == 3 && GROUPS[..3].iter().all(|(_, g, _)| left.contains(g)), "{left:?}");
        assert_eq!((old.groups().as_deref(), plain.groups()), (Some("X25519:P-256:P-384"), None));
        for (bad, why) in [
            ("", "''"),
            ("bogus", "'bogus'"),
            ("@", "'@'"),
            ("@A,", "'@A,'"),
            ("SECURE256", "'SECURE256'"),
            ("NORMAL:", "''"),
            ("NORMAL:é", "'é'"),
            ("NORMAL:bogus", "'bogus'"),
            ("NORMAL:%COMPAT", "'%COMPAT'"),
            ("NORMAL:+VERS-TLS1.0", "'+VERS-TLS1.0'"),
            ("NORMAL:-AES-128-GCM", "'-AES-128-GCM'"),
            ("NORMAL:-VERS-ALL", "no version"),
            ("NORMAL:-GROUP-X25519:-GROUP-SECP256R1:-GROUP-SECP384R1", "no group"),
        ] {
            assert!(Priority::read(bad).unwrap_err().contains(why), "{bad}");
        }
    }
}
