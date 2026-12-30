// Public: the manual of GnuTLS, "Priority strings" and "Selecting cryptographic key sizes", and that of QEMU, "TLS setup"
// Own
//! The words of `priority`, which say how TLS may be spoken, turned into what our two libraries have. A word that adds something that they do not have is an
//! error with its name, and so is one that is not known: whoever asked for it has to know that they did not get it. To be without such a thing is done already.

use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::{CipherSuite, NamedGroup, SignatureScheme, SupportedProtocolVersion, version};

type Names = Vec<&'static str>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Priority {
    pub tls12: bool,
    pub tls13: bool,
    /// Whether it is for certificates, with rustls. If not, it is for OpenSSL.
    certs: bool,
    // The first ones go before the others.
    ciphers: Names,
    kx: Names,
    macs: Names,
    groups: Names,
    signs: Names,
    /// Groups that were added by their name.
    asked: Names,
    /// The server chooses by its order and not by that of the client.
    pub server_first: bool,
    pub no_tickets: bool,
    /// Without the extended master secret there is no connection.
    pub session_hash: bool,
    /// How many bits of strength a certificate has to have, or 0.
    pub least: u16,
    /// Only certificates with elliptic curves.
    pub only_curves: bool,
}

static SUITES: [(CipherSuite, &str, &str); 9] = [
    (CipherSuite::TLS13_AES_256_GCM_SHA384, "AES-256-GCM", ""),
    (CipherSuite::TLS13_AES_128_GCM_SHA256, "AES-128-GCM", ""),
    (CipherSuite::TLS13_CHACHA20_POLY1305_SHA256, "CHACHA20-POLY1305", ""),
    (CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384, "AES-256-GCM", "ECDHE-ECDSA"),
    (CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, "AES-128-GCM", "ECDHE-ECDSA"),
    (CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256, "CHACHA20-POLY1305", "ECDHE-ECDSA"),
    (CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384, "AES-256-GCM", "ECDHE-RSA"),
    (CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256, "AES-128-GCM", "ECDHE-RSA"),
    (CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256, "CHACHA20-POLY1305", "ECDHE-RSA"),
];

/// Those of OpenSSL for TLS 1.2 without certificates. Those that lose nothing if the key is known one day go first.
const SHARED: [(&str, &str, &str, &str); 9] = [
    ("ECDHE-PSK-CHACHA20-POLY1305", "CHACHA20-POLY1305", "ECDHE-PSK", "AEAD"),
    ("DHE-PSK-AES256-GCM-SHA384", "AES-256-GCM", "DHE-PSK", "AEAD"),
    ("DHE-PSK-CHACHA20-POLY1305", "CHACHA20-POLY1305", "DHE-PSK", "AEAD"),
    ("DHE-PSK-AES128-GCM-SHA256", "AES-128-GCM", "DHE-PSK", "AEAD"),
    ("ECDHE-PSK-AES256-CBC-SHA384", "AES-256-CBC", "ECDHE-PSK", "SHA384"),
    ("ECDHE-PSK-AES128-CBC-SHA256", "AES-128-CBC", "ECDHE-PSK", "SHA256"),
    ("PSK-AES256-GCM-SHA384", "AES-256-GCM", "PSK", "AEAD"),
    ("PSK-CHACHA20-POLY1305", "CHACHA20-POLY1305", "PSK", "AEAD"),
    ("PSK-AES128-GCM-SHA256", "AES-128-GCM", "PSK", "AEAD"),
];
const NOBODY: [(&str, &str, &str, &str); 4] = [
    ("ADH-AES256-GCM-SHA384", "AES-256-GCM", "ANON-DH", "AEAD"),
    ("ADH-AES128-GCM-SHA256", "AES-128-GCM", "ANON-DH", "AEAD"),
    ("AECDH-AES256-SHA", "AES-256-CBC", "ANON-ECDH", "SHA1"),
    ("AECDH-AES128-SHA", "AES-128-CBC", "ANON-ECDH", "SHA1"),
];
const SUITES_13: [(&str, &str); 3] =
    [("AES-256-GCM", "TLS_AES_256_GCM_SHA384"), ("CHACHA20-POLY1305", "TLS_CHACHA20_POLY1305_SHA256"), ("AES-128-GCM", "TLS_AES_128_GCM_SHA256")];

/// The name, that of each library if it has it, and the bits of those that are of numbers and not of curves.
static GROUPS: [(&str, Option<NamedGroup>, &str, u32); 13] = [
    ("X25519-MLKEM768", Some(NamedGroup::X25519MLKEM768), "X25519MLKEM768", 0),
    ("SECP384R1", Some(NamedGroup::secp384r1), "P-384", 0),
    ("X25519", Some(NamedGroup::X25519), "X25519", 0),
    ("SECP256R1", Some(NamedGroup::secp256r1), "P-256", 0),
    ("SECP521R1", None, "P-521", 0),
    ("X448", None, "X448", 0),
    ("SECP256R1-MLKEM768", Some(NamedGroup::secp256r1MLKEM768), "SecP256r1MLKEM768", 0),
    ("SECP384R1-MLKEM1024", Some(NamedGroup::secp384r1MLKEM1024), "SecP384r1MLKEM1024", 0),
    ("FFDHE3072", None, "ffdhe3072", 3072),
    ("FFDHE4096", None, "ffdhe4096", 4096),
    ("FFDHE6144", None, "ffdhe6144", 6144),
    ("FFDHE8192", None, "ffdhe8192", 8192),
    ("FFDHE2048", None, "ffdhe2048", 2048),
];

/// Of each way to sign, whether it is of TLS 1.2 and of 1.3: those with curves have two names for the same number.
static SIGNS: [(&str, SignatureScheme, bool, bool); 16] = [
    ("SIGN-RSA-SHA256", SignatureScheme::RSA_PKCS1_SHA256, true, true),
    ("SIGN-RSA-SHA384", SignatureScheme::RSA_PKCS1_SHA384, true, true),
    ("SIGN-RSA-SHA512", SignatureScheme::RSA_PKCS1_SHA512, true, true),
    ("SIGN-RSA-PSS-RSAE-SHA256", SignatureScheme::RSA_PSS_SHA256, true, true),
    ("SIGN-RSA-PSS-RSAE-SHA384", SignatureScheme::RSA_PSS_SHA384, true, true),
    ("SIGN-RSA-PSS-RSAE-SHA512", SignatureScheme::RSA_PSS_SHA512, true, true),
    ("SIGN-ECDSA-SHA256", SignatureScheme::ECDSA_NISTP256_SHA256, true, false),
    ("SIGN-ECDSA-SHA384", SignatureScheme::ECDSA_NISTP384_SHA384, true, false),
    ("SIGN-ECDSA-SHA512", SignatureScheme::ECDSA_NISTP521_SHA512, true, false),
    ("SIGN-ECDSA-SECP256R1-SHA256", SignatureScheme::ECDSA_NISTP256_SHA256, false, true),
    ("SIGN-ECDSA-SECP384R1-SHA384", SignatureScheme::ECDSA_NISTP384_SHA384, false, true),
    ("SIGN-ECDSA-SECP521R1-SHA512", SignatureScheme::ECDSA_NISTP521_SHA512, false, true),
    ("SIGN-EDDSA-ED25519", SignatureScheme::ED25519, true, true),
    ("SIGN-ML-DSA-44", SignatureScheme::ML_DSA_44, false, true),
    ("SIGN-ML-DSA-65", SignatureScheme::ML_DSA_65, false, true),
    ("SIGN-ML-DSA-87", SignatureScheme::ML_DSA_87, false, true),
];

const KX: [&str; 2] = ["ECDHE-ECDSA", "ECDHE-RSA"];
/// Those without certificates. The kind of the credentials puts them, and with certificates they would do nothing.
const KINDS: [&str; 5] = ["ANON-DH", "ANON-ECDH", "PSK", "DHE-PSK", "ECDHE-PSK"];
const MACS: [&str; 4] = ["AEAD", "SHA384", "SHA256", "SHA1"];

/// They are known, and neither of our libraries has them, or gives them.
const NEVER: [&str; 57] = [
    "VERS-SSL3.0", "VERS-TLS1.0", "VERS-TLS1.1", "VERS-DTLS-ALL", "VERS-DTLS0.9", "VERS-DTLS1.0", "VERS-DTLS1.2",
    "AES-256-CCM", "AES-128-CCM", "AES-256-CCM-8", "AES-128-CCM-8", "AES-256-CBC", "AES-192-CBC", "AES-128-CBC", "CAMELLIA-256-GCM", "CAMELLIA-128-GCM",
    "CAMELLIA-256-CBC", "CAMELLIA-192-CBC", "CAMELLIA-128-CBC", "3DES-CBC", "ARCFOUR-128", "ARCFOUR-40", "NULL",
    "SHA1", "SHA256", "SHA384", "MD5", "RSA", "DHE-RSA", "DHE-DSS", "SRP", "SRP-RSA", "SRP-DSS", "RSA-PSK",
    "COMP-ALL", "COMP-DEFLATE", "COMP-BROTLI", "COMP-ZSTD", "CTYPE-RAWPK", "CTYPE-OPENPGP",
    "SIGN-RSA-SHA1", "SIGN-RSA-SHA224", "SIGN-RSA-MD5", "SIGN-RSA-PSS-SHA256", "SIGN-RSA-PSS-SHA384", "SIGN-RSA-PSS-SHA512", "SIGN-ECDSA-SHA1",
    "SIGN-ECDSA-SHA224", "SIGN-EDDSA-ED448", "SIGN-DSA-SHA1", "SIGN-DSA-SHA224", "SIGN-DSA-SHA256",
    "GROUP-SECP192R1", "GROUP-SECP224R1", "CURVE-SECP192R1", "CURVE-SECP224R1", "CURVE-X448",
];

fn turn(all: &mut Names, less: bool, these: impl IntoIterator<Item = &'static str>) {
    for one in these {
        if less {
            all.retain(|n| *n != one);
        } else if !all.contains(&one) {
            all.push(one);
        }
    }
}

impl Priority {
    /// All that is given when nobody says anything.
    pub fn normal(certs: bool) -> Self {
        let mut p = Self {
            tls12: true,
            tls13: true,
            certs,
            ciphers: Self::all_ciphers(certs),
            kx: if certs { KX.to_vec() } else { vec!["ANON-DH", "ANON-ECDH", "PSK", "DHE-PSK", "ECDHE-PSK"] },
            macs: Self::all_macs(certs),
            groups: Names::new(),
            signs: SIGNS.iter().map(|s| s.0).collect(),
            asked: Names::new(),
            server_first: false,
            no_tickets: false,
            session_hash: false,
            least: 0,
            only_curves: false,
        };
        p.groups = GROUPS.iter().filter(|g| p.has(g) && !matches!(g.0, "SECP256R1-MLKEM768" | "SECP384R1-MLKEM1024")).map(|g| g.0).collect();
        p
    }

    fn all_ciphers(certs: bool) -> Names {
        let first = ["AES-256-GCM", "AES-128-GCM", "CHACHA20-POLY1305"];
        if certs { first.into() } else { [&first[..], &["AES-256-CBC", "AES-128-CBC"]].concat() }
    }

    fn all_macs(certs: bool) -> Names {
        MACS[..if certs { 1 } else { 4 }].to_vec()
    }

    /// Whether the library has a group.
    fn has(&self, group: &(&str, Option<NamedGroup>, &str, u32)) -> bool {
        !self.certs || group.1.is_some_and(|g| aws_lc_rs::ALL_KX_GROUPS.iter().any(|k| k.name() == g))
    }

    /// The sets by which it can begin.
    fn base(name: &str, certs: bool) -> Option<Self> {
        let mut p = Self::normal(certs);
        match name {
            "NORMAL" | "LEGACY" | "SECURE128" => {}
            // The weaker cipher goes first, because it is quicker.
            "PERFORMANCE" => {
                turn(&mut p.ciphers, true, ["AES-128-GCM"]);
                p.ciphers.insert(0, "AES-128-GCM");
            }
            // All those with certificates are of this kind here.
            "PFS" => p.no_tickets = true,
            "SECURE192" | "SECURE256" => {
                turn(&mut p.ciphers, true, ["AES-128-GCM", "AES-128-CBC"]);
                p.macs = vec!["AEAD"];
                p.groups.retain(|g| matches!(*g, "SECP384R1" | "SECP521R1" | "FFDHE8192"));
                p.signs.retain(|s| s.ends_with("-SHA384") || s.ends_with("-SHA512"));
                p.least = 128;
            }
            "SUITEB128" | "SUITEB192" => {
                let more = name == "SUITEB192";
                p.tls13 = false;
                p.ciphers = if more { vec!["AES-256-GCM"] } else { vec!["AES-256-GCM", "AES-128-GCM"] };
                p.macs = vec!["AEAD"];
                turn(&mut p.kx, true, ["ECDHE-RSA"]);
                p.groups = if more { vec!["SECP384R1"] } else { vec!["SECP256R1", "SECP384R1"] };
                let good = |s: &&str| s.starts_with("SIGN-ECDSA-") && (s.ends_with("-SHA384") || !more && s.ends_with("-SHA256"));
                p.signs.retain(good);
                (p.least, p.only_curves) = (if more { 192 } else { 128 }, true);
            }
            "NONE" => {
                (p.tls12, p.tls13) = (false, false);
                // The kind of the credentials puts its own.
                p.kx.retain(|k| KINDS.contains(k) && *k != "ANON-ECDH");
                for all in [&mut p.ciphers, &mut p.macs, &mut p.groups, &mut p.signs] {
                    all.clear();
                }
            }
            _ => return None,
        }
        Some(p)
    }

    /// The error says which word it is.
    pub fn read(text: &str, certs: bool) -> Result<Self, String> {
        let mut words = text.split(':');
        let base = words.next().unwrap_or_default();
        // `@NAME,OTHER`: what the settings of the system have under those names. There are none here, and ours is what is left.
        let is_name = |n: &str| !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric());
        let of_system = base.strip_prefix('@').is_some_and(|all| all.split(',').all(is_name));
        let mut p = Self::base(if of_system { "NORMAL" } else { base }, certs)
            .ok_or_else(|| format!("'{base}' is not known: it begins with NORMAL, another set or @SYSTEM"))?;
        for word in words {
            let (less, what) = match word.split_at_checked(1) {
                Some(("-" | "!", what)) => (true, what),
                Some(("+", what)) => (false, what),
                Some(("%", what)) => {
                    p.option(what).ok_or_else(|| format!("'{word}' is not supported"))?;
                    continue;
                }
                _ => return Err(format!("'{word}' is not known")),
            };
            p.word(less, what).ok_or_else(|| format!("'{word}' is not supported"))?;
        }
        p.closed()
    }

    fn option(&mut self, what: &str) -> Option<()> {
        match what {
            "SERVER_PRECEDENCE" => self.server_first = true,
            // With OpenSSL there are none in any case.
            "NO_TICKETS" | "NO_TICKETS_TLS12" => self.no_tickets = true,
            // OpenSSL offers it, and has no way to demand it.
            "FORCE_SESSION_HASH" if self.certs => self.session_hash = true,
            // What is done in any case.
            "PARTIAL_RENEGOTIATION" => {}
            // What rustls takes has 112 bits at least.
            "PROFILE_LOW" | "PROFILE_LEGACY" | "PROFILE_MEDIUM" => self.least = 0,
            "PROFILE_HIGH" => self.least = 128,
            "PROFILE_ULTRA" => self.least = 192,
            "PROFILE_FUTURE" => self.least = 256,
            _ => return None,
        }
        Some(())
    }

    fn word(&mut self, less: bool, what: &str) -> Option<()> {
        let certs = self.certs;
        let group = |name: &str| GROUPS.iter().find(|g| g.0 == name);
        let curve = |g: &&(&str, Option<NamedGroup>, &str, u32)| g.3 == 0 && !g.0.contains("MLKEM");
        match what {
            "VERS-ALL" | "VERS-TLS-ALL" => (self.tls12, self.tls13) = (!less, !less),
            "VERS-TLS1.2" => self.tls12 = !less,
            "VERS-TLS1.3" => self.tls13 = !less,
            "CIPHER-ALL" => turn(&mut self.ciphers, less, Self::all_ciphers(certs)),
            "MAC-ALL" => turn(&mut self.macs, less, Self::all_macs(certs)),
            "KX-ALL" if certs => turn(&mut self.kx, less, KX),
            "KX-ALL" => turn(&mut self.kx, less, ["ANON-ECDH"]),
            "SIGN-ALL" => turn(&mut self.signs, less, SIGNS.iter().map(|s| s.0)),
            // The only one that there is.
            "CTYPE-ALL" | "CTYPE-X509" | "CTYPE-X.509" if !less => {}
            "COMP-NULL" if !less => {}
            "GROUP-ALL" | "GROUP-DH-ALL" | "GROUP-EC-ALL" | "CURVE-ALL" => {
                let numbers = |g: &&(&str, Option<NamedGroup>, &str, u32)| g.3 != 0;
                let these: Names = GROUPS
                    .iter()
                    .filter(|g| match what {
                        "GROUP-ALL" => true,
                        "GROUP-DH-ALL" => numbers(g),
                        _ => curve(g) || less && !numbers(g),
                    })
                    .filter(|g| less || self.has(g))
                    .map(|g| g.0)
                    .collect();
                turn(&mut self.groups, less, these);
            }
            _ => {
                let one = |all: &[&'static str]| all.iter().find(|n| **n == what).copied();
                let of_group = what.strip_prefix("GROUP-").and_then(group).or_else(|| what.strip_prefix("CURVE-").and_then(group).filter(curve));
                if let Some(g) = of_group {
                    if !less && !self.has(g) {
                        return None;
                    }
                    turn(&mut self.groups, less, [g.0]);
                    turn(&mut self.asked, less, [g.0]);
                } else if let Some(c) = one(&Self::all_ciphers(certs)) {
                    turn(&mut self.ciphers, less, [c]);
                } else if let Some(m) = one(&Self::all_macs(certs)) {
                    turn(&mut self.macs, less, [m]);
                } else if let Some(s) = SIGNS.iter().find(|s| s.0.eq_ignore_ascii_case(what) && s.0.starts_with("SIGN-")) {
                    turn(&mut self.signs, less, [s.0]);
                } else if let Some(k) = one(&KX) {
                    if certs {
                        turn(&mut self.kx, less, [k]);
                    }
                } else if one(&KINDS).is_some() {
                    if !certs && what == "ANON-ECDH" {
                        turn(&mut self.kx, less, ["ANON-ECDH"]);
                    }
                } else if !less || !NEVER.iter().any(|n| n.eq_ignore_ascii_case(what)) {
                    return None;
                }
            }
        }
        Some(())
    }

    /// Leaves out what cannot be used with what is left, and sees that there is something.
    fn closed(mut self) -> Result<Self, String> {
        if !self.tls12 && !self.tls13 {
            return Err("no version of TLS is left".into());
        }
        if self.certs && self.groups.is_empty() || self.groups.is_empty() && !self.tls12 {
            return Err("no group to agree on a key is left".into());
        }
        let whole = self.ciphers.iter().any(|c| !c.ends_with("-CBC")) && self.macs.contains(&"AEAD");
        if !whole && (self.certs || !self.tls12 || self.ciphers.is_empty() || self.macs.is_empty()) {
            return Err("no cipher is left".into());
        }
        self.tls13 &= whole;
        if self.certs {
            self.tls12 &= !self.kx.is_empty();
            if !self.tls12 && !self.tls13 {
                return Err("no way to agree on a key is left".into());
            }
            if self.schemes().is_empty() {
                return Err("no way to sign is left".into());
            }
        }
        Ok(self)
    }

    pub fn versions(&self) -> Vec<&'static SupportedProtocolVersion> {
        [(self.tls13, &version::TLS13), (self.tls12, &version::TLS12)].into_iter().filter(|v| v.0).map(|v| v.1).collect()
    }

    /// The ways to sign that may be used, if some of those that there are may not.
    pub fn signs(&self) -> Option<Vec<SignatureScheme>> {
        (self.signs.len() != SIGNS.len()).then(|| self.schemes())
    }

    pub fn schemes(&self) -> Vec<SignatureScheme> {
        let mut all = Vec::new();
        for (_, scheme, ..) in SIGNS {
            // One number is offered for the two versions, so it has to be good in each one that there is.
            let mut of = SIGNS.iter().filter(|s| s.1 == scheme && (s.2 && self.tls12 || s.3 && self.tls13)).peekable();
            if of.peek().is_some() && of.all(|s| self.signs.contains(&s.0)) && !all.contains(&scheme) {
                all.push(scheme);
            }
        }
        all
    }

    /// For rustls.
    pub fn limit(&self, mut to: CryptoProvider) -> CryptoProvider {
        let normal = Self::normal(true);
        if self.ciphers != normal.ciphers || self.kx != normal.kx {
            let place = |s: &rustls::SupportedCipherSuite| {
                let (_, cipher, kx) = SUITES.iter().find(|(id, ..)| *id == s.suite())?;
                (if kx.is_empty() { self.tls13 } else { self.tls12 && self.kx.contains(kx) }).then(|| self.ciphers.iter().position(|c| c == cipher))?
            };
            to.cipher_suites.retain(|s| place(s).is_some());
            // Those of TLS 1.3 do not mix with the others, so their order does not matter.
            to.cipher_suites.sort_by_key(place);
        }
        if self.groups != normal.groups {
            let find = |name: &&str| {
                let id = GROUPS.iter().find(|g| g.0 == *name)?.1?;
                aws_lc_rs::ALL_KX_GROUPS.iter().find(|k| k.name() == id).copied()
            };
            to.kx_groups = self.groups.iter().filter_map(find).collect();
        }
        to
    }

    /// The groups for OpenSSL, or `None` for its own list. A name that it does not know makes it refuse the whole list, and the older ones do not know the
    /// hybrids: they are only said if somebody asked for them.
    pub fn groups(&self) -> Option<String> {
        let left = GROUPS.iter().filter(|g| self.groups.contains(&g.0) && (!g.0.contains("MLKEM") || self.asked.contains(&g.0))).map(|g| g.2);
        (self.groups != Self::normal(false).groups && !self.groups.is_empty()).then(|| left.collect::<Vec<_>>().join(":"))
    }

    /// The bits of the numbers with which a server agrees on a key without curves, and its name.
    pub fn numbers(&self) -> Option<(&'static str, u32)> {
        self.of_numbers().next()
    }

    /// The smallest ones that a client takes. Without keys nor certificates it is the least that anybody uses, as the original does: more bits do not protect
    /// from who sits in between.
    pub fn least_number(&self, shared: bool) -> u32 {
        if shared { self.of_numbers().map(|n| n.1).min().unwrap_or(2048) } else { 2048 }
    }

    fn of_numbers(&self) -> impl Iterator<Item = (&'static str, u32)> {
        let least = match self.least {
            0 => 2048,
            1..=128 => 3072,
            _ => 8192,
        };
        GROUPS.iter().filter(move |g| g.3 >= least && self.groups.contains(&g.0)).map(|g| (g.2, g.3))
    }

    /// Those of TLS 1.2 for OpenSSL. Empty also where only something weaker than what was asked for could be agreed on, as the original does not connect there.
    pub fn list(&self, shared: bool, server: bool) -> String {
        // Suite B is of curves that sign, and what is left of it without certificates has a key that does not change, or none that is of anybody. A server
        // with keys takes it all the same in the original.
        if self.only_curves && !(shared && server) {
            return String::new();
        }
        // A client with nothing takes the numbers of the server whatever its groups are, and a server has to have them among its own.
        let numbers = self.numbers().is_some() || !shared && !server;
        let curves = GROUPS.iter().any(|g| g.3 == 0 && self.groups.contains(&g.0));
        let all: &[_] = if shared { &SHARED } else { &NOBODY };
        let mut left: Vec<_> = all
            .iter()
            .filter(|(_, cipher, kx, mac)| {
                let agrees = if kx.contains("ECDH") { curves } else { !kx.contains("DH") || numbers };
                agrees && self.ciphers.contains(cipher) && self.kx.contains(kx) && self.macs.contains(mac)
            })
            .collect();
        if self.ciphers != Self::all_ciphers(false) {
            left.sort_by_key(|(_, cipher, kx, _)| (*kx == "PSK", self.ciphers.iter().position(|c| c == cipher)));
        }
        left.iter().map(|l| l.0).collect::<Vec<_>>().join(":")
    }

    /// Those of TLS 1.3 for OpenSSL, if they are not all.
    pub fn suites(&self) -> Option<String> {
        let name = |c: &&str| SUITES_13.iter().find(|s| s.0 == *c).map(|s| s.1);
        (self.ciphers != Self::all_ciphers(false)).then(|| self.ciphers.iter().filter_map(name).collect::<Vec<_>>().join(":"))
    }

    /// Whether a shared key can be used in TLS 1.3: OpenSSL ties each one to SHA-256, and AES-256 goes with another.
    pub fn shares_in_13(&self) -> bool {
        self.tls13 && self.ciphers.iter().any(|c| matches!(*c, "AES-128-GCM" | "CHACHA20-POLY1305"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(p: &Priority) -> CryptoProvider {
        p.limit(aws_lc_rs::default_provider())
    }

    fn names(p: &Priority) -> (Vec<CipherSuite>, Vec<NamedGroup>) {
        let l = left(p);
        (l.cipher_suites.iter().map(|s| s.suite()).collect(), l.kx_groups.iter().map(|g| g.name()).collect())
    }

    #[test]
    fn everything_of_the_libraries_has_its_word() {
        let all = aws_lc_rs::default_provider();
        assert!(all.cipher_suites.iter().all(|s| SUITES.iter().any(|(id, ..)| *id == s.suite())) && all.cipher_suites.len() == SUITES.len());
        let groups: Vec<_> = all.kx_groups.iter().map(|g| g.name()).collect();
        let normal: Vec<_> = Priority::normal(true).groups.iter().map(|n| GROUPS.iter().find(|g| g.0 == *n).unwrap().1.unwrap()).collect();
        assert_eq!(groups, normal);
        for (scheme, _) in all.signature_verification_algorithms.mapping {
            assert!(SIGNS.iter().any(|s| s.1 == *scheme), "{scheme:?}");
        }
        assert!(aws_lc_rs::ALL_KX_GROUPS.len() >= 6 && GROUPS.iter().filter(|g| g.1.is_some()).all(|g| Priority::normal(true).has(g)));
    }

    #[test]
    fn words_that_change_nothing() {
        let plain = Priority::normal(true);
        assert_eq!(names(&plain).0.len(), 9);
        assert!(plain.signs().is_none());
        for same in [
            "NORMAL",
            "LEGACY",
            "SECURE128",
            "@SYSTEM",
            "@QEMU,SYSTEM",
            "NORMAL:+ANON-DH",
            "NORMAL:+ECDHE-PSK:+DHE-PSK:+PSK",
            "NORMAL:-VERS-SSL3.0:-VERS-TLS1.0:-VERS-TLS1.1:!VERS-DTLS-ALL",
            "NORMAL:-VERS-TLS1.2:+VERS-TLS1.2",
            "NORMAL:-RSA:-DHE-RSA:-SHA1:-AES-256-CCM:-AES-128-CBC:-3DES-CBC:-GROUP-FFDHE2048:-CURVE-X448:-SIGN-RSA-SHA1",
            "NORMAL:+COMP-NULL:+CTYPE-X509:+SIGN-ALL:%PROFILE_MEDIUM:%PARTIAL_RENEGOTIATION",
        ] {
            assert_eq!(Priority::read(same, true).unwrap(), plain, "{same}");
        }
    }

    #[test]
    fn what_each_word_leaves() {
        use CipherSuite as C;
        use NamedGroup as G;
        use SignatureScheme as S;
        let read = |text: &str| Priority::read(text, true).unwrap_or_else(|e| panic!("{text}: {e}"));
        let one = read("NORMAL:-VERS-ALL:+VERS-TLS1.3");
        assert_eq!((one.tls12, one.tls13, one.versions().len()), (false, true, 1));
        // The example of the manual.
        let old = read("@SYSTEM:-GROUP-X25519-MLKEM768:-GROUP-SECP256R1-MLKEM768:-GROUP-SECP384R1-MLKEM1024:-SIGN-ML-DSA-65:-SIGN-ML-DSA-44:-SIGN-ML-DSA-87");
        assert_eq!(names(&old).1, [G::secp384r1, G::X25519, G::secp256r1]);
        assert!(old.signs().unwrap().iter().all(|s| !matches!(*s, S::ML_DSA_44 | S::ML_DSA_65 | S::ML_DSA_87)) && old.signs().unwrap().len() == 10);
        for name in ["SECURE192", "SECURE256"] {
            let high = read(name);
            let (suites, groups) = names(&high);
            assert_eq!(groups, [G::secp384r1]);
            assert!(suites.len() == 6 && !suites.iter().any(|s| s.as_str().unwrap().contains("AES_128")), "{suites:?}");
            let signs = high.signs().unwrap();
            assert_eq!(signs.len(), 6, "{signs:?}");
            assert!(!signs.contains(&S::ED25519) && !signs.contains(&S::RSA_PSS_SHA256) && signs.contains(&S::ECDSA_NISTP384_SHA384));
            assert_eq!(high.least, 128);
        }
        assert_eq!(names(&read("SECURE256:+AES-128-GCM")).0.len(), 9);
        assert_eq!(names(&read("PERFORMANCE")).0[0], C::TLS13_AES_128_GCM_SHA256);
        assert_eq!(names(&read("NORMAL")).0[0], C::TLS13_AES_256_GCM_SHA384);
        assert!(read("PFS").no_tickets);
        assert_eq!(names(&read("NORMAL:-CIPHER-ALL:+CHACHA20-POLY1305:+AES-256-GCM")).0[..2], [
            C::TLS13_CHACHA20_POLY1305_SHA256,
            C::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256
        ]);
        let b = read("SUITEB128");
        assert_eq!(names(&b), (vec![C::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384, C::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256], vec![G::secp256r1, G::secp384r1]));
        assert_eq!((b.tls13, b.only_curves, b.signs().unwrap()), (false, true, vec![S::ECDSA_NISTP256_SHA256, S::ECDSA_NISTP384_SHA384]));
        assert_eq!(names(&read("SUITEB192")).0, [C::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384]);
        // Without a way to agree on a key TLS 1.2 is not left.
        assert!(!read("NORMAL:-KX-ALL").tls12 && read("NORMAL:-ECDHE-RSA").tls12);
        assert_eq!(names(&read("NORMAL:-GROUP-ALL:+GROUP-SECP384R1-MLKEM1024:+GROUP-X25519")).1, [G::secp384r1MLKEM1024, G::X25519]);
        assert_eq!(names(&read("NORMAL:-CURVE-ALL:+CURVE-SECP256R1")).1, [G::secp256r1]);
        assert_eq!(names(&read("NORMAL:-GROUP-ALL:+GROUP-ALL")).1.len(), 6);
        // The same number is of two names, one for each version.
        assert!(!read("NORMAL:-SIGN-ECDSA-SHA256").signs().unwrap().contains(&S::ECDSA_NISTP256_SHA256));
        assert_eq!(read("NONE:+VERS-TLS1.3:+AES-256-GCM:+AEAD:+GROUP-X25519:+SIGN-ECDSA-SECP256R1-SHA256").signs().unwrap(), [S::ECDSA_NISTP256_SHA256]);
        assert!(read("NONE:+VERS-ALL:+CIPHER-ALL:+MAC-ALL:+KX-ALL:+SIGN-ALL:+GROUP-ALL:+CTYPE-ALL:+COMP-NULL").tls12);
        assert!(read("NORMAL:%SERVER_PRECEDENCE").server_first && read("NORMAL:%FORCE_SESSION_HASH").session_hash && read("NORMAL:%NO_TICKETS").no_tickets);
        assert_eq!(["HIGH", "ULTRA", "FUTURE", "LOW"].map(|w| read(&format!("SECURE256:%PROFILE_{w}")).least), [128, 192, 256, 0]);
    }

    #[test]
    fn what_there_is_not_is_said_by_its_name() {
        for (bad, why) in [
            ("", "''"),
            ("bogus", "'bogus'"),
            ("@", "'@'"),
            ("SYSTEM", "'SYSTEM'"),
            ("@A,", "'@A,'"),
            ("normal", "'normal'"),
            ("NORMAL:", "''"),
            ("NORMAL:é", "'é'"),
            ("NORMAL:bogus", "'bogus'"),
            ("NORMAL:+bogus", "'+bogus'"),
            ("NORMAL:-bogus", "'-bogus'"),
            ("NORMAL:%COMPAT", "'%COMPAT'"),
            ("NORMAL:%SAFE_RENEGOTIATION", "'%SAFE_RENEGOTIATION'"),
            ("NORMAL:%UNSAFE_RENEGOTIATION", "'%UNSAFE_RENEGOTIATION'"),
            ("NORMAL:%VERIFY_ALLOW_SIGN_WITH_SHA1", "'%VERIFY_ALLOW_SIGN_WITH_SHA1'"),
            ("NORMAL:%PROFILE_VERY_WEAK", "'%PROFILE_VERY_WEAK'"),
            ("NORMAL:+VERS-TLS1.0", "'+VERS-TLS1.0'"),
            ("NORMAL:+RSA", "'+RSA'"),
            ("NORMAL:+DHE-RSA", "'+DHE-RSA'"),
            ("NORMAL:+3DES-CBC", "'+3DES-CBC'"),
            ("NORMAL:+AES-256-CBC", "'+AES-256-CBC'"),
            ("NORMAL:+SHA1", "'+SHA1'"),
            ("NORMAL:+GROUP-SECP521R1", "'+GROUP-SECP521R1'"),
            ("NORMAL:+SIGN-RSA-SHA1", "'+SIGN-RSA-SHA1'"),
            ("NORMAL:+CTYPE-RAWPK", "'+CTYPE-RAWPK'"),
            ("NORMAL:-CTYPE-ALL", "'-CTYPE-ALL'"),
            ("NORMAL:-VERS-ALL", "no version"),
            ("NONE", "no version"),
            ("NORMAL:-GROUP-X25519-MLKEM768:-GROUP-X25519:-GROUP-SECP256R1:-GROUP-SECP384R1", "no group"),
            ("NORMAL:-CIPHER-ALL", "no cipher"),
            ("NORMAL:-MAC-ALL", "no cipher"),
            ("NORMAL:-SIGN-ALL", "no way to sign"),
            ("NORMAL:-VERS-TLS1.3:-KX-ALL", "no way to agree"),
        ] {
            assert!(Priority::read(bad, true).unwrap_err().contains(why), "{bad}");
        }
        assert!(Priority::read("NORMAL:%FORCE_SESSION_HASH", false).is_err());
    }

    #[test]
    fn what_openssl_is_told() {
        let read = |text: &str| Priority::read(text, false).unwrap_or_else(|e| panic!("{text}: {e}"));
        let plain = read("NORMAL:-VERS-TLS1.1:-SIGN-ML-DSA-65");
        assert_eq!((plain.groups(), plain.suites(), plain.numbers(), plain.least_number(true)), (None, None, Some(("ffdhe3072", 3072)), 2048));
        assert_eq!((plain.list(true, true).split(':').count(), plain.list(false, true).split(':').count()), (9, 4));
        let high = read("SECURE256");
        assert_eq!(high.groups().as_deref(), Some("P-384:P-521:ffdhe8192"));
        assert_eq!(high.suites().as_deref(), Some("TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256"));
        assert_eq!((high.numbers(), high.least_number(true), high.least_number(false)), (Some(("ffdhe8192", 8192)), 8192, 2048));
        assert_eq!(high.list(false, true), "ADH-AES256-GCM-SHA384");
        let list = high.list(true, true);
        assert!(!list.contains("128") && !list.contains("CBC") && list.ends_with("PSK-AES256-GCM-SHA384:PSK-CHACHA20-POLY1305"), "{list}");
        assert!(read("PERFORMANCE").list(true, true).starts_with("DHE-PSK-AES128-GCM-SHA256:"));
        // One that somebody asks for is said, and those that are only ours are not.
        assert_eq!(read("NORMAL:-GROUP-ALL:+GROUP-X25519-MLKEM768:+GROUP-X25519").groups().as_deref(), Some("X25519MLKEM768:X25519"));
        assert!(!read("NORMAL:-GROUP-X448").groups().unwrap().contains("MLKEM"));
        let curves = read("NORMAL:-GROUP-DH-ALL");
        assert!(curves.list(false, false).starts_with("ADH-") && !curves.list(true, true).contains(":DHE-"));
        assert_eq!((curves.list(false, true).as_str(), curves.numbers()), ("AECDH-AES256-SHA:AECDH-AES128-SHA", None));
        for b in ["SUITEB128", "SUITEB192"].map(read) {
            assert_eq!([(false, false), (false, true), (true, false)].map(|(shared, server)| b.list(shared, server)), ["", "", ""]);
            assert!(!b.list(true, true).is_empty());
        }
        assert!(read("NORMAL:-GROUP-EC-ALL").list(false, true).split(':').count() == 2);
        assert_eq!(read("NORMAL:-ANON-ECDH").list(false, true).split(':').count(), 2);
        assert!(!read("NORMAL:-CIPHER-ALL:+AES-256-GCM").shares_in_13() && high.shares_in_13());
        assert!(read("NORMAL:-AEAD").list(true, true).starts_with("ECDHE-PSK-AES256-CBC-SHA384:"));
    }
}
