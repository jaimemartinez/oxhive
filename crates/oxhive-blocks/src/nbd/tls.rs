// Own
//! TLS over a connection. With certificates it is of rustls; with shared keys (`tls-creds-psk`) or with nothing (`tls-creds-anon`), of `openssl`.

use super::openssl::{self, Context, Who};
use super::priority::Priority;
use super::stream::{Secure, Socket, Stream};
use crate::crypto::{Hidden, secret};
use crate::error::{Error, Result, strerror, warn};
use crate::options::objects::{Kind, Rule, Tls, Wanted};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::client::{Resumption, WebPkiServerVerifier};
use rustls::crypto::CryptoProvider;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ParsedCertificate, WebPkiClientVerifier};
use rustls::{CertificateError, ClientConfig, ClientConnection, Connection, DigitallySignedStruct, DistinguishedName, RootCertStore, ServerConfig};
use rustls::sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey};
use rustls::{Error as Fault, PeerIncompatible, ServerConnection, SignatureAlgorithm, SignatureScheme};
use std::cell::RefCell;
use std::io::{self, IoSlice, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

/// Who is let in, by the name in their certificate.
#[derive(Clone, Debug)]
pub enum Allow {
    /// All those that the authority has signed.
    Signed,
    One(String),
    Rules { rules: Vec<Rule>, others: bool },
}

impl Allow {
    /// From the object that was named. `None`: it is of another kind.
    pub fn from_object(kind: &Kind) -> Option<Self> {
        match kind {
            Kind::AuthzSimple { identity } => Some(Self::One(identity.clone())),
            Kind::AuthzList { allow, rules } => Some(Self::Rules { rules: rules.clone(), others: *allow }),
            _ => None,
        }
    }

    fn lets(&self, name: &str) -> bool {
        match self {
            Self::Signed => true,
            Self::One(one) => one == name,
            Self::Rules { rules, others } => {
                let fits = |r: &&Rule| if r.glob { matches(r.matches.as_bytes(), name.as_bytes()) } else { r.matches == name };
                rules.iter().find(fits).map_or(*others, |r| r.allow)
            }
        }
    }
}

/// `*` is anything and `?` one byte. It never takes longer than the one length by the other.
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n, mut back) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                back = Some((p, n));
                p += 1;
            }
            Some(c) if *c == b'?' || *c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match &mut back {
                Some((star, from)) => {
                    *from += 1;
                    (p, n) = (*star + 1, *from);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

/// The name of whom a certificate is of, the nearest part first: `CN=a,O=b`.
fn owner(certificate: &[u8]) -> Option<String> {
    let (_, c) = x509_parser::parse_x509_certificate(certificate).ok()?;
    let mut parts = Vec::new();
    for rdn in c.subject().iter_rdn() {
        let mut one = Vec::new();
        for a in rdn.iter() {
            let key = match a.attr_type().to_id_string().as_str() {
                "2.5.4.3" => "CN".to_string(),
                "2.5.4.6" => "C".into(),
                "2.5.4.7" => "L".into(),
                "2.5.4.8" => "ST".into(),
                "2.5.4.9" => "STREET".into(),
                "2.5.4.10" => "O".into(),
                "2.5.4.11" => "OU".into(),
                "0.9.2342.19200300.100.1.1" => "UID".into(),
                "0.9.2342.19200300.100.1.25" => "DC".into(),
                other => other.to_string(),
            };
            one.push(format!("{key}={}", escaped(a.as_str().ok()?)));
        }
        parts.push(one.join("+"));
    }
    parts.reverse();
    Some(parts.join(","))
}

/// So that nobody writes a comma in their name to seem somebody else.
fn escaped(text: &str) -> String {
    let mut out = String::new();
    let last = text.chars().count().saturating_sub(1);
    for (i, c) in text.chars().enumerate() {
        if ",+\"\\<>;".contains(c) || (i == 0 && (c == '#' || c == ' ')) || (i == last && c == ' ') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub enum Server {
    Signed(Arc<ServerConfig>),
    Other(Context),
}

pub enum Client {
    Signed { config: Arc<ClientConfig>, name: ServerName<'static> },
    Other(Context),
}

thread_local! {
    /// Why one of the two below said no, for whoever has the connection in this thread. The other side gets the alert, which says nothing of this.
    static WHY: RefCell<String> = const { RefCell::new(String::new()) };
}

fn no(why: String) -> Fault {
    WHY.set(why);
    Fault::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
}

/// Who comes in: rustls says whether the certificate is good and of whom shows it, and only then it is seen whether that name may.
#[derive(Debug)]
struct Door {
    inner: Arc<dyn ClientCertVerifier>,
    allow: Allow,
}

impl Door {
    /// Not before the key is proved: with the certificate of another in the hand, nobody has to learn whether that other is let in.
    fn lets(&self, cert: &CertificateDer, proved: HandshakeSignatureValid) -> Judged<HandshakeSignatureValid> {
        if matches!(self.allow, Allow::Signed) {
            return Ok(proved);
        }
        // One whose name cannot be read is nobody.
        let name = owner(cert);
        if name.as_deref().is_some_and(|n| self.allow.lets(n)) {
            return Ok(proved);
        }
        Err(no(format!("TLS x509 authz check for {} is denied", name.unwrap_or_default())))
    }
}

type Judged<T> = std::result::Result<T, Fault>;

impl ClientCertVerifier for Door {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }

    fn verify_client_cert(&self, cert: &CertificateDer, rest: &[CertificateDer], now: UnixTime) -> Judged<ClientCertVerified> {
        self.inner.verify_client_cert(cert, rest, now)
    }

    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.lets(cert, self.inner.verify_tls12_signature(m, cert, s)?)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.lets(cert, self.inner.verify_tls13_signature(m, cert, s)?)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The server that a client reaches when nobody said which name it has to have. No certificate is good then, but if its authority is not known either,
/// that is told first, as the others do. The server gets the beginning of the greeting and an alert, and nothing of who we are.
#[derive(Debug)]
struct Nameless {
    inner: Arc<WebPkiServerVerifier>,
    roots: Arc<RootCertStore>,
}

impl ServerCertVerifier for Nameless {
    fn verify_server_cert(&self, cert: &CertificateDer, rest: &[CertificateDer], _: &ServerName, _: &[u8], now: UnixTime) -> Judged<ServerCertVerified> {
        signed_by(&self.roots, cert, rest, now)?;
        Err(no("No hostname for certificate validation".into()))
    }

    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.inner.verify_tls12_signature(m, cert, s)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.inner.verify_tls13_signature(m, cert, s)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Any server, because whoever made the object wrote `verify-peer=off`. That the server has the key of the certificate that it shows is still looked at, which
/// says nothing of who it is.
#[derive(Debug)]
struct Anybody(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for Anybody {
    fn verify_server_cert(&self, _: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Judged<ServerCertVerified> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.0.verify_tls12_signature(m, cert, s)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.0.verify_tls13_signature(m, cert, s)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// What a priority that is not the normal one asks of certificates: with which ways to sign, and how strong. Whoever is inside says whose they are.
#[derive(Debug)]
struct Strict<T: ?Sized> {
    schemes: Vec<SignatureScheme>,
    least: u16,
    only_curves: bool,
    inner: Arc<T>,
}

impl<T: ?Sized> Strict<T> {
    /// `None`: it is the normal one.
    fn of(how: &Priority, inner: Arc<T>) -> std::result::Result<Self, Arc<T>> {
        match how.signs() {
            None if how.least == 0 && !how.only_curves => Err(inner),
            schemes => {
                let schemes = schemes.unwrap_or_else(|| Priority::normal(true).schemes());
                Ok(Self { schemes, least: how.least, only_curves: how.only_curves, inner })
            }
        }
    }

    fn chain(&self, cert: &CertificateDer, rest: &[CertificateDer]) -> Judged<()> {
        if [cert].into_iter().chain(rest).all(|c| is_strong(c, self.least, self.only_curves, true)) {
            return Ok(());
        }
        Err(no("The certificate uses an insecure algorithm".into()))
    }

    fn scheme(&self, s: &DigitallySignedStruct) -> Judged<()> {
        if self.schemes.contains(&s.scheme) { Ok(()) } else { Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into()) }
    }

    /// Of those that the library has, in its order.
    fn offered(&self, mut all: Vec<SignatureScheme>) -> Vec<SignatureScheme> {
        all.retain(|s| self.schemes.contains(s));
        all
    }
}

impl ServerCertVerifier for Strict<dyn ServerCertVerifier> {
    fn verify_server_cert(&self, cert: &CertificateDer, rest: &[CertificateDer], name: &ServerName, ocsp: &[u8], now: UnixTime) -> Judged<ServerCertVerified> {
        let good = self.inner.verify_server_cert(cert, rest, name, ocsp, now)?;
        self.chain(cert, rest).map(|()| good)
    }

    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.scheme(s)?;
        self.inner.verify_tls12_signature(m, cert, s)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.scheme(s)?;
        self.inner.verify_tls13_signature(m, cert, s)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.offered(self.inner.supported_verify_schemes())
    }
}

impl ClientCertVerifier for Strict<dyn ClientCertVerifier> {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }

    fn verify_client_cert(&self, cert: &CertificateDer, rest: &[CertificateDer], now: UnixTime) -> Judged<ClientCertVerified> {
        let good = self.inner.verify_client_cert(cert, rest, now)?;
        self.chain(cert, rest).map(|()| good)
    }

    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.scheme(s)?;
        self.inner.verify_tls12_signature(m, cert, s)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer, s: &DigitallySignedStruct) -> Judged<HandshakeSignatureValid> {
        self.scheme(s)?;
        self.inner.verify_tls13_signature(m, cert, s)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.offered(self.inner.supported_verify_schemes())
    }
}

/// Whether the key of a certificate has that many bits of strength, and, if it is asked, what it is signed with too. One that cannot be read is not.
fn is_strong(cert: &CertificateDer, least: u16, only_curves: bool, signed: bool) -> bool {
    use x509_parser::public_key::PublicKey;
    if least == 0 && !only_curves {
        return true;
    }
    let Ok((_, c)) = x509_parser::parse_x509_certificate(cert) else { return false };
    // What the manual of GnuTLS gives for the same strength.
    let (rsa, curve) = match least {
        0..=128 => (3072, 256),
        129..=192 => (8192, 384),
        _ => (15360, 512),
    };
    let key = c.public_key();
    let good = match key.parsed() {
        Ok(PublicKey::RSA(k)) => !only_curves && k.key_size() >= rsa,
        Ok(PublicKey::EC(k)) => k.key_size() >= curve,
        _ => {
            let bits = match key.algorithm.algorithm.to_id_string().as_str() {
                "1.3.101.112" | "2.16.840.1.101.3.4.3.17" => 128,
                "2.16.840.1.101.3.4.3.18" => 192,
                "2.16.840.1.101.3.4.3.19" => 256,
                _ => 0,
            };
            !only_curves && bits >= least
        }
    };
    // rustls takes nothing below SHA-256, which has 128. The two of SHA-256 and that of RSA-PSS, which can be with any, do not reach more.
    let weak = ["1.2.840.113549.1.1.11", "1.2.840.10045.4.3.2", "1.2.840.113549.1.1.10"];
    good && (!signed || least <= 128 || !weak.contains(&c.signature_algorithm.algorithm.to_id_string().as_str()))
}

/// The key of this side, that only signs in the ways that the priority leaves.
#[derive(Debug)]
struct Signs {
    schemes: Vec<SignatureScheme>,
    inner: Arc<dyn SigningKey>,
}

impl SigningKey for Signs {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        let both: Vec<_> = offered.iter().filter(|s| self.schemes.contains(s)).copied().collect();
        self.inner.choose_scheme(&both)
    }

    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        self.inner.public_key()
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.inner.algorithm()
    }
}

/// What this side shows of itself.
fn shown(how: &Priority, provider: &CryptoProvider, chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Arc<SingleCertAndKey>> {
    let mut all = CertifiedKey::from_der(chain, key, provider).map_err(bad)?;
    if let Some(schemes) = how.signs() {
        all.key = Arc::new(Signs { schemes, inner: all.key });
    }
    Ok(Arc::new(SingleCertAndKey::from(all)))
}

fn signed_by(roots: &RootCertStore, cert: &CertificateDer, rest: &[CertificateDer], now: UnixTime) -> Judged<()> {
    let known = rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms.all;
    rustls::client::verify_server_cert_signed_by_trust_anchor(&ParsedCertificate::try_from(cert)?, roots, rest, now, known)
}

fn unreadable(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("Unable to access credentials {}: {e}", path.display()))
}

fn all_of(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| unreadable(path, Error::from(e)))
}

fn chain(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let all: std::result::Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&all_of(path)?).collect();
    match all {
        Ok(all) if !all.is_empty() => Ok(all),
        Ok(_) => Err(unreadable(path, "there is no certificate in it")),
        Err(e) => Err(unreadable(path, e)),
    }
}

/// The key of this side. One with a password is opened by OpenSSL, which is only brought for that.
fn key(object: &Wanted, path: &Path) -> Result<PrivateKeyDer<'static>> {
    let pem = all_of(path)?;
    let locked = pem.windows(9).any(|w| w == b"ENCRYPTED");
    let id = if let Kind::Tls { passwordid: Some(id), .. } = &object.kind { Some(id) } else { None };
    // It has to be there also if it turns out not to be needed.
    let password = id.map(|id| secret::password(id)).transpose()?;
    let closed = || {
        let cert = path.to_string_lossy().replace("-key.pem", "-cert.pem");
        Error::invalid(format!("Cannot load certificate '{cert}' & key '{}': Decryption has failed.", path.display()))
    };
    match password {
        Some(password) if locked => {
            let key = openssl::private_key(&pem, &password).map_err(|e| unreadable(path, e))?.ok_or_else(closed)?;
            Ok(PrivateKeyDer::Pkcs8(key.to_vec().into()))
        }
        None if locked => Err(closed()),
        _ => PrivateKeyDer::from_pem_slice(&pem).map_err(|e| unreadable(path, e)),
    }
}

/// Those that sign the others. One that is weaker than what the priority asks for is as if it were not there.
fn roots(dir: &Path, how: &Priority) -> Result<Arc<RootCertStore>> {
    let path = dir.join("ca-cert.pem");
    let mut roots = RootCertStore::empty();
    let wrong = || Error::invalid(format!("Unable to import CA certificate list {}", path.display()));
    let all: std::result::Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&all_of(&path)?).collect();
    let mut weak = false;
    for c in all.map_err(|_| wrong())? {
        if is_strong(&c, how.least, how.only_curves, false) {
            roots.add(c).map_err(|_| wrong())?;
        } else {
            weak = true;
        }
    }
    if roots.is_empty() {
        let why = || Error::invalid(format!("No CA certificate of {} is as strong as the priority asks for", path.display()));
        return Err(if weak { why() } else { wrong() });
    }
    Ok(Arc::new(roots))
}

/// The certificate of this side, which is of the authority that is in its folder unless `sanity-check` is off: better to know it now than from the other side.
fn own(object: &Wanted, dir: &Path, side: &str) -> Result<Vec<CertificateDer<'static>>> {
    let path = dir.join(format!("{side}-cert.pem"));
    let all = chain(&path)?;
    if !matches!(object.kind, Kind::Tls { sanity_check: true, .. }) {
        return Ok(all);
    }
    let (roots, now) = (roots(dir, &Priority::normal(true))?, UnixTime::now());
    let said = if side == "server" {
        signed_by(&roots, &all[0], &all[1..], now)
    } else {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = WebPkiClientVerifier::builder_with_provider(roots, provider).build().map_err(bad)?;
        verifier.verify_client_cert(&all[0], &all[1..], now).map(|_| ())
    };
    // Of the rest the other side has the last word.
    use CertificateError::*;
    match said {
        Err(rustls::Error::InvalidCertificate(Expired | ExpiredContext { .. })) => {
            Err(Error::invalid(format!("The {side} certificate {} has expired", path.display())))
        }
        // The second is of an authority with the same name and another key.
        Err(rustls::Error::InvalidCertificate(UnknownIssuer | BadSignature)) => Err(Error::invalid(format!(
            "Our own certificate {} failed validation against {}: The certificate hasn't got a known issuer",
            path.display(),
            dir.join("ca-cert.pem").display()
        ))),
        _ => Ok(all),
    }
}

/// The folder of an object, if it is for this side, whether the other side has to show who it is, and how to speak with it.
fn folder(object: &Wanted, server: bool) -> Result<(PathBuf, bool, Priority)> {
    let Kind::Tls { kind, server: is_server, dir, verify_peer, priority, .. } = &object.kind else {
        return Err(Error::invalid(format!("Object with id '{}' is not TLS credentials", object.id)));
    };
    if *is_server != server {
        return Err(Error::invalid(format!("Expected TLS credentials for a {} endpoint", if server { "server" } else { "client" })));
    }
    let certs = matches!(kind, Tls::X509);
    let how = priority.as_deref().map(|text| Priority::read(text, certs)).transpose().map_err(|why| {
        let what = if matches!(kind, Tls::Psk) { "Unable to set" } else { "Cannot set default" };
        Error::invalid(format!("{what} TLS session priority {}: {why}", priority.as_deref().unwrap_or_default()))
    })?;
    let how = how.unwrap_or_else(|| Priority::normal(certs));
    if matches!(kind, Tls::Anon) && !how.tls12 {
        return Err(Error::invalid("TLS without certificates nor keys needs TLS 1.2, and the priority leaves it out"));
    }
    // Without certificates there may be none.
    let dir = match dir.as_deref() {
        None if !matches!(kind, Tls::Anon) => return Err(Error::invalid("Missing 'dir' property value")),
        dir => dir.unwrap_or_default(),
    };
    Ok((dir.into(), *verify_peer, how))
}

/// Whether the files of an object that has just been asked for are there and can be read.
pub fn check(object: &Wanted) -> Result<()> {
    let Kind::Tls { kind, server, verify_peer, .. } = &object.kind else { return Ok(()) };
    match kind {
        Tls::X509 if *server => Server::new(object, Allow::Signed).map(|_| ()),
        Tls::X509 => {
            Client::new(object, "")?;
            if !*verify_peer {
                warn(format_args!("warning: TLS credentials '{}' do not check the server: anybody in between can take its place", object.id));
            }
            Ok(())
        }
        // The library is not brought until somebody uses it.
        Tls::Psk => folder(object, *server).and_then(|(dir, ..)| shared(&dir.join("keys.psk"))).map(|_| ()),
        Tls::Anon => folder(object, *server).map(|_| ()),
    }
}

/// The two ways without certificates. `None`: it is of certificates.
fn other(object: &Wanted, server: bool, how: &Priority) -> Result<Option<Context>> {
    let Kind::Tls { kind, dir, username, .. } = &object.kind else { return Ok(None) };
    let who = match kind {
        Tls::X509 => return Ok(None),
        Tls::Anon => None,
        Tls::Psk => {
            let path = Path::new(dir.as_deref().unwrap_or_default()).join("keys.psk");
            let all = shared(&path)?;
            Some(if server {
                // For the names that there are not, so that they fail like those with a wrong key.
                Who::Server(all, Arc::new(Hidden::random(32)?))
            } else {
                let name = username.as_deref().unwrap_or("qemu");
                let key = all.into_iter().find(|(n, _)| n == name);
                let (name, key) = key.ok_or_else(|| unreadable(&path, format!("there is no key for '{name}' in it")))?;
                Who::Client(name, key)
            })
        }
    };
    Context::new(who, server, how).map(Some).map_err(bad)
}

/// The lines `name:key in hexadecimal` of `psktool`. No line, nor any part of a key, goes in an error.
fn shared(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let text = String::from_utf8(all_of(path)?).map_err(|_| unreadable(path, "it is not text"))?;
    let mut all = Vec::new();
    for (i, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let wrong = || unreadable(path, format!("line {} is not a name and a key in hexadecimal", i + 1));
        let (name, digits) = line.trim().rsplit_once(':').ok_or_else(wrong)?;
        // More than what OpenSSL takes.
        let fits = !name.is_empty() && name.len() < 256 && !name.contains('\0') && !digits.is_empty() && digits.len() <= 512;
        if !fits || digits.len() % 2 != 0 || !digits.bytes().all(|d| d.is_ascii_hexdigit()) {
            return Err(wrong());
        }
        let byte = |i| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| wrong());
        all.push((name.to_string(), (0..digits.len()).step_by(2).map(byte).collect::<Result<_>>()?));
    }
    if all.is_empty() { Err(unreadable(path, "there is no key in it")) } else { Ok(all) }
}

fn bad(e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("Unable to use the TLS credentials: {e}"))
}

impl Server {
    pub fn new(object: &Wanted, allow: Allow) -> Result<Self> {
        let (dir, verify, how) = folder(object, true)?;
        if let Some(context) = other(object, true, &how)? {
            // Who somebody is, only a certificate says.
            return if matches!(allow, Allow::Signed) { Ok(Self::Other(context)) } else { Err(Error::invalid("TLS authorization needs certificates")) };
        }
        if !verify && !matches!(allow, Allow::Signed) {
            return Err(Error::invalid("TLS authorization needs verify-peer"));
        }
        let provider = Arc::new(how.limit(rustls::crypto::aws_lc_rs::default_provider()));
        let builder = ServerConfig::builder_with_provider(provider.clone()).with_protocol_versions(&how.versions()).map_err(bad)?;
        let builder = if verify {
            let mut verifier = WebPkiClientVerifier::builder_with_provider(roots(&dir, &how)?, provider.clone());
            let revoked = dir.join("ca-crl.pem");
            if revoked.exists() {
                let all: std::result::Result<Vec<_>, _> = CertificateRevocationListDer::pem_slice_iter(&all_of(&revoked)?).collect();
                // What the list says nothing about is not known to be revoked.
                verifier = verifier.with_crls(all.map_err(|e| unreadable(&revoked, e))?).allow_unknown_revocation_status();
            }
            let inner: Arc<dyn ClientCertVerifier> = match Strict::of(&how, verifier.build().map_err(bad)?) {
                Ok(strict) => Arc::new(strict),
                Err(inner) => inner,
            };
            builder.with_client_cert_verifier(Arc::new(Door { inner, allow }))
        } else {
            builder.with_no_client_auth()
        };
        let own = shown(&how, &provider, own(object, &dir, "server")?, key(object, &dir.join("server-key.pem"))?)?;
        let mut config = builder.with_cert_resolver(own);
        (config.ignore_client_order, config.require_ems) = (how.server_first, how.session_hash);
        // Nobody comes back to a session, and keeping them takes memory.
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        Ok(Self::Signed(Arc::new(config)))
    }
}

impl Client {
    /// `name`: that which the certificate of the server has to have, if there are certificates. Empty: it is not known.
    pub fn new(object: &Wanted, name: &str) -> Result<Self> {
        let (dir, verify, mut how) = folder(object, false)?;
        if let Some(context) = other(object, false, &how)? {
            return Ok(Self::Other(context));
        }
        // An address is not sent to the server, and this one is nobody's.
        let nobody = || ServerName::from(std::net::Ipv4Addr::UNSPECIFIED);
        let nameless = name.is_empty();
        let name = match ServerName::try_from(name.to_string()) {
            Ok(name) => name,
            Err(_) if nameless || !verify => nobody(),
            Err(_) => return Err(Error::invalid(format!("'{name}' is not a name that a certificate can have"))),
        };
        let provider = Arc::new(how.limit(rustls::crypto::aws_lc_rs::default_provider()));
        // Of a server that is not looked at only the ways to sign are left to look at.
        if !verify {
            (how.least, how.only_curves) = (0, false);
        }
        let roots = roots(&dir, &how)?;
        let builder = ClientConfig::builder_with_provider(provider.clone()).with_protocol_versions(&how.versions()).map_err(bad)?;
        // What rustls calls dangerous is to say yes by oneself. Only `Anybody` does, and only because it is written in the object: nothing that is missing nor
        // that fails leads there.
        let inner = WebPkiServerVerifier::builder_with_provider(roots.clone(), provider.clone()).build().map_err(bad)?;
        let judge: Arc<dyn ServerCertVerifier> = match (verify, nameless) {
            (false, _) => Arc::new(Anybody(inner)),
            (true, true) => Arc::new(Nameless { inner, roots }),
            (true, false) => inner,
        };
        let judge: Arc<dyn ServerCertVerifier> = match Strict::of(&how, judge) {
            Ok(strict) => Arc::new(strict),
            Err(judge) => judge,
        };
        let builder = builder.dangerous().with_custom_certificate_verifier(judge);
        let (cert, private) = (dir.join("client-cert.pem"), dir.join("client-key.pem"));
        let mut config = if cert.exists() || private.exists() {
            builder.with_client_cert_resolver(shown(&how, &provider, own(object, &dir, "client")?, key(object, &private)?)?)
        } else {
            builder.with_no_client_auth()
        };
        config.require_ems = how.session_hash;
        if how.no_tickets {
            config.resumption = Resumption::disabled();
        }
        Ok(Self::Signed { config: Arc::new(config), name })
    }
}

/// One side of a connection, which never touches the socket: all goes through here.
pub(super) trait Engine: Send {
    fn is_shaking(&self) -> bool;
    /// What has come. Nothing: the other side has closed. Says how much of it was taken; the rest is given again after a `read`.
    fn feed(&mut self, came: &[u8]) -> io::Result<usize>;
    /// `None`: more has to come first. Zero: the other side has said goodbye.
    fn read(&mut self, into: &mut [u8]) -> io::Result<Option<usize>>;
    fn write(&mut self, parts: &[IoSlice]) -> io::Result<usize>;
    fn has_out(&self) -> bool;
    /// What the other side has us answer, without anybody sending it, waits in the memory: whether it is already too much.
    fn is_full(&self) -> bool {
        false
    }
    /// Adds to `out` what has to be sent.
    fn take(&mut self, out: &mut Vec<u8>);
    fn goodbye(&mut self);
}

impl Engine for Connection {
    fn is_shaking(&self) -> bool {
        self.is_handshaking()
    }

    fn feed(&mut self, mut came: &[u8]) -> io::Result<usize> {
        let taken = self.read_tls(&mut came)?;
        self.process_new_packets().map_err(io::Error::other)?;
        Ok(taken)
    }

    fn read(&mut self, into: &mut [u8]) -> io::Result<Option<usize>> {
        match self.reader().read(into) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            r => r.map(Some),
        }
    }

    fn write(&mut self, parts: &[IoSlice]) -> io::Result<usize> {
        io::Write::write_vectored(&mut self.writer(), parts)
    }

    fn has_out(&self) -> bool {
        self.wants_write()
    }

    fn take(&mut self, out: &mut Vec<u8>) {
        while self.wants_write() {
            // A vector takes everything.
            if self.write_tls(out).is_err() {
                return;
            }
        }
    }

    fn goodbye(&mut self) {
        self.send_close_notify();
    }
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("TLS handshake failed: {e}")
}

/// Why TLS did not go on, with the words of the others for the same thing. What is not here is told with those of our library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Broken {
    /// It ended and nobody said goodbye, so somebody in between may have cut it.
    Cut,
    /// The other side said that it does not go on, and this is the number of its reason.
    Alert(u8),
    NoCipher,
    /// It is not the key of that name, or there is no such name: nothing tells one from the other, neither here nor there.
    WrongKey,
    /// One side has a key and the other has not.
    OtherKind,
    NoVersion,
    NoGroup,
    NoSign,
}

/// Those of RFC 8446 and 5246 that somebody still sends, with their names.
const ALERTS: [(u8, &str); 22] = [
    (10, "unexpected message"),
    (20, "bad record MAC"),
    (22, "record overflow"),
    (40, "handshake failure"),
    (42, "bad certificate"),
    (43, "unsupported certificate"),
    (44, "certificate revoked"),
    (45, "certificate expired"),
    (46, "certificate unknown"),
    (47, "illegal parameter"),
    (48, "unknown CA"),
    (49, "access denied"),
    (50, "decode error"),
    (51, "decrypt error"),
    (70, "protocol version"),
    (71, "insufficient security"),
    (80, "internal error"),
    (109, "missing extension"),
    (110, "unsupported extension"),
    (112, "unrecognized name"),
    (115, "unknown PSK identity"),
    (116, "certificate required"),
];

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if let Self::Alert(n) = self {
            // The others leave out which one, and it is all that whoever is refused has to go by.
            return match ALERTS.iter().find(|(number, _)| number == n) {
                Some((_, name)) => write!(f, "A TLS fatal alert has been received: {name}."),
                None => write!(f, "A TLS fatal alert has been received: number {n}."),
            };
        }
        f.write_str(match self {
            Self::Cut => "The TLS connection was non-properly terminated.",
            Self::Alert(_) => "",
            Self::NoCipher => "No supported cipher suites have been found.",
            Self::WrongKey => "An illegal parameter has been received.",
            Self::OtherKind => "Insufficient credentials for that request.",
            Self::NoVersion => "The two sides have no version of TLS in common.",
            Self::NoGroup => "The two sides have no group in common to agree on a key.",
            Self::NoSign => "The two sides have no way to sign in common.",
        })
    }
}

impl std::error::Error for Broken {}

impl Broken {
    fn of(e: &io::Error) -> Option<Self> {
        let inside = e.get_ref();
        match inside.and_then(|e| e.downcast_ref::<rustls::Error>()) {
            Some(rustls::Error::AlertReceived(a)) => Some(Self::Alert((*a).into())),
            Some(rustls::Error::PeerIncompatible(why)) => match why {
                PeerIncompatible::NoCipherSuitesInCommon => Some(Self::NoCipher),
                PeerIncompatible::NoKxGroupsInCommon => Some(Self::NoGroup),
                PeerIncompatible::NoSignatureSchemesInCommon | PeerIncompatible::NoCertificateRequestSignatureSchemesInCommon => Some(Self::NoSign),
                PeerIncompatible::ServerDoesNotSupportTls12Or13
                | PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig
                | PeerIncompatible::SupportedVersionsExtensionRequired
                | PeerIncompatible::Tls12NotOffered
                | PeerIncompatible::Tls12NotOfferedOrEnabled => Some(Self::NoVersion),
                _ => None,
            },
            // What a server of TLS 1.2 says when its key signs in none of the ways that the other side takes. The library has no name for it.
            Some(rustls::Error::General(why)) if why == "incompatible signing key" => Some(Self::NoSign),
            _ if e.kind() == io::ErrorKind::UnexpectedEof => Some(Self::Cut),
            _ => inside.and_then(|e| e.downcast_ref()).copied(),
        }
    }
}

/// An error of a connection that had already greeted.
fn later(e: io::Error) -> io::Error {
    match Broken::of(&e) {
        Some(b) => io::Error::new(io::ErrorKind::ConnectionAborted, format!("Cannot read from TLS channel: {b}")),
        None => e,
    }
}

/// The socket itself failed in the greeting.
fn socket_failed(sending: bool, e: io::Error) -> String {
    let (way, what) = if sending { ("push", "write to") } else { ("pull", "read from") };
    match e.raw_os_error() {
        Some(code) => failed(format!("Error in the {way} function.: Unable to {what} socket: {}", strerror(code))),
        None => failed(e),
    }
}

/// The same, with the words of the others for what is wrong in a certificate, which is what people look for.
fn refused(e: &io::Error) -> String {
    match e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        Some(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)) => "The certificate hasn't got a known issuer".into(),
        Some(rustls::Error::InvalidCertificate(CertificateError::NotValidForNameContext { expected, .. })) => {
            format!("Certificate does not match the hostname {}", expected.to_str())
        }
        Some(rustls::Error::InvalidCertificate(CertificateError::Expired | CertificateError::ExpiredContext { .. })) => "The certificate is not trusted".into(),
        Some(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)) => WHY.take(),
        Some(rustls::Error::NoCertificatesPresented) => "Verify failed: No certificate was found.".into(),
        _ => Broken::of(e).map_or_else(|| failed(e), failed),
    }
}

impl Secure for Server {
    fn wrap(&self, socket: Arc<Socket>) -> std::result::Result<Arc<dyn Stream>, String> {
        let engine: Box<dyn Engine> = match self {
            Self::Other(c) => Box::new(c.begin().map_err(failed)?),
            Self::Signed(config) => Box::new(Connection::from(ServerConnection::new(config.clone()).map_err(failed)?)),
        };
        Ok(Arc::new(Secret::begin(socket, engine)?))
    }
}

impl Secure for Client {
    fn wrap(&self, socket: Arc<Socket>) -> std::result::Result<Arc<dyn Stream>, String> {
        let engine: Box<dyn Engine> = match self {
            Self::Other(c) => Box::new(c.begin().map_err(failed)?),
            Self::Signed { config, name } => Box::new(Connection::from(ClientConnection::new(config.clone(), name.clone()).map_err(failed)?)),
        };
        Ok(Arc::new(Secret::begin(socket, engine)?))
    }
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Secret {
    socket: Arc<Socket>,
    /// Never kept while waiting for the socket: the other way would stop too.
    connection: Mutex<Box<dyn Engine>>,
    /// What goes out, already encrypted. It is taken before the connection: what is encrypted first has to leave first.
    out: Mutex<Vec<u8>>,
    raw: Mutex<Raw>,
}

/// What has come and is not decrypted yet: the connection takes no more while nobody reads what it has.
struct Raw {
    bytes: Box<[u8]>,
    at: usize,
    end: usize,
}

impl Secret {
    /// Nothing grows here with what the other side sends: there is one buffer, and the libraries have limits for each message of the greeting.
    fn begin(socket: Arc<Socket>, mut c: Box<dyn Engine>) -> std::result::Result<Self, String> {
        let mut raw = Raw { bytes: vec![0; 64 << 10].into(), at: 0, end: 0 };
        let mut out = Vec::new();
        loop {
            c.take(&mut out);
            if !out.is_empty() {
                socket.send(&mut [IoSlice::new(&out)]).map_err(|e| socket_failed(true, e))?;
                out.clear();
            }
            if !c.is_shaking() {
                break;
            }
            if raw.at == raw.end {
                (raw.at, raw.end) = (0, socket.receive(&mut raw.bytes).map_err(|e| socket_failed(false, e))?);
                if raw.end == 0 {
                    return Err(failed(Broken::Cut));
                }
            }
            match c.feed(&raw.bytes[raw.at..raw.end]) {
                Ok(n) => raw.at += n,
                Err(e) => {
                    // So that the other side knows why, if it is still there.
                    c.take(&mut out);
                    let _ = socket.send(&mut [IoSlice::new(&out)]);
                    return Err(refused(&e));
                }
            }
        }
        Ok(Self { socket, connection: Mutex::new(c), out: Mutex::new(out), raw: Mutex::new(raw) })
    }

    /// Sends what the connection has ready. `out` is of who calls.
    fn send_ready(&self, out: &mut Vec<u8>) -> io::Result<()> {
        out.clear();
        lock(&self.connection).take(out);
        if out.is_empty() { Ok(()) } else { self.socket.send(&mut [IoSlice::new(out)]) }
    }
}

impl Stream for Secret {
    fn receive(&self, into: &mut [u8]) -> io::Result<usize> {
        // To ask for nothing is not to learn that the other side has left, nor is it asked to a library that could call it a failure.
        if into.is_empty() {
            return Ok(0);
        }
        let mut raw = lock(&self.raw);
        loop {
            let (answers, full) = {
                let mut c = lock(&self.connection);
                if let Some(n) = c.read(into).map_err(later)? {
                    return Ok(n);
                }
                (c.has_out(), c.is_full())
            };
            if full {
                // Whoever sends is waiting for the other side, which has to read before it is heard again.
                self.send_ready(&mut lock(&self.out))?;
            } else if answers {
                match self.out.try_lock() {
                    Ok(mut out) => self.send_ready(&mut out)?,
                    Err(TryLockError::Poisoned(e)) => self.send_ready(&mut e.into_inner())?,
                    // Whoever has it takes this too, or the next one does.
                    Err(TryLockError::WouldBlock) => {}
                }
            }
            if raw.at == raw.end {
                (raw.at, raw.end) = (0, self.socket.receive(&mut raw.bytes)?);
            }
            // With nothing at all it learns that the other side has closed.
            raw.at += lock(&self.connection).feed(&raw.bytes[raw.at..raw.end]).map_err(later)?;
        }
    }

    fn send_some(&self, parts: &[IoSlice]) -> io::Result<usize> {
        if parts.iter().all(|p| p.is_empty()) {
            return Ok(0);
        }
        let mut out = lock(&self.out);
        let n = lock(&self.connection).write(parts)?;
        self.send_ready(&mut out)?;
        Ok(n)
    }

    fn hang(&self) {
        self.socket.hang();
    }

    fn close(&self) {
        if let Ok(mut out) = self.out.try_lock() {
            lock(&self.connection).goodbye();
            let _ = self.send_ready(&mut out);
        }
        self.hang();
    }

    fn socket(&self) -> &Socket {
        &self.socket
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::{self, Wish};
    use super::super::export::{Export, Setup};
    use super::super::server::{Limits, Server as House};
    use super::super::stream::pair;
    use super::super::testing::Disk;
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};

    struct Authority(Issuer<'static, KeyPair>, String);

    fn authority() -> Authority {
        authority_of(&rcgen::PKCS_ECDSA_P256_SHA256)
    }

    fn authority_of(kind: &'static rcgen::SignatureAlgorithm) -> Authority {
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.distinguished_name.push(DnType::CommonName, "authority");
        let k = KeyPair::generate_for(kind).unwrap();
        let pem = p.self_signed(&k).unwrap().pem();
        Authority(Issuer::new(p, k), pem)
    }

    impl Authority {
        fn folder(&self, name: &str, who: &str) -> PathBuf {
            self.until(name, who, 4096)
        }

        fn until(&self, name: &str, who: &str, year: i32) -> PathBuf {
            self.with_key(name, who, year, &rcgen::PKCS_ECDSA_P256_SHA256)
        }

        fn with_key(&self, name: &str, who: &str, year: i32, kind: &'static rcgen::SignatureAlgorithm) -> PathBuf {
            let dir = std::env::temp_dir().join(format!("oxhive-nbd-tls-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut p = CertificateParams::new(vec!["disks.test".to_string()]).unwrap();
            p.distinguished_name = rcgen::DistinguishedName::new();
            p.distinguished_name.push(DnType::OrganizationName, "some, others");
            p.distinguished_name.push(DnType::CommonName, who);
            p.not_after = rcgen::date_time_ymd(year, 1, 1);
            let k = KeyPair::generate_for(kind).unwrap();
            let c = p.signed_by(&k, &self.0).unwrap().pem();
            std::fs::write(dir.join("ca-cert.pem"), &self.1).unwrap();
            for side in ["server", "client"] {
                std::fs::write(dir.join(format!("{side}-cert.pem")), &c).unwrap();
                std::fs::write(dir.join(format!("{side}-key.pem")), k.serialize_pem()).unwrap();
            }
            dir
        }
    }

    fn object(dir: &Path, server: bool) -> Wanted {
        let kind = Kind::Tls {
            kind: Tls::X509,
            server,
            dir: Some(dir.to_str().unwrap().into()),
            verify_peer: true,
            priority: None,
            sanity_check: true,
            passwordid: None,
            username: None,
        };
        Wanted { id: "t".into(), kind }
    }

    fn enter(house: &Arc<House>, tls: Option<&dyn Secure>) -> Result<client::Client> {
        let (ours, theirs) = pair().unwrap();
        house.attend(theirs);
        client::Client::new(ours, &Wish { export: "n", tls, time: Some(std::time::Duration::from_secs(20)), ..Wish::default() })
    }

    #[test]
    fn only_those_that_are_known_get_in() {
        let (ours, others) = (authority(), authority());
        let (a, b, c) = (ours.folder("a", "a"), ours.folder("b", "b"), others.folder("c", "a"));
        let house = |allow| {
            let h = House::new(Limits::default(), Some(Box::new(Server::new(&object(&a, true), allow).unwrap())), |_| ()).unwrap();
            h.add(Export::new(Setup::new("n", Disk::new(4 << 20))).unwrap()).unwrap();
            h
        };
        let who = |dir: &Path, name: &str| Client::new(&object(dir, false), name).unwrap();
        let open = house(Allow::Signed);
        let client = enter(&open, Some(&who(&b, "disks.test"))).unwrap();
        // More than what goes in one piece, in both ways at once.
        std::thread::scope(|t| {
            for n in 0..4u8 {
                let client = &client;
                t.spawn(move || {
                    let mut back = vec![0; 1 << 20];
                    for _ in 0..4 {
                        client.write((n as u64) << 20, &vec![n + 1; 1 << 20], 0).unwrap();
                        client.read((n as u64) << 20, &mut back).unwrap();
                        assert!(back.iter().all(|b| *b == n + 1));
                    }
                });
            }
        });
        client.leave();
        assert!(enter(&open, None).err().unwrap().to_string().starts_with("TLS negotiation required before option"));
        // Whoever writes it takes any server. A name that is missing or an authority that is not known never lead there.
        let mut any = object(&b, false);
        if let Kind::Tls { verify_peer, .. } = &mut any.kind {
            *verify_peer = false;
        }
        for name in ["other.test", "", "not a name"] {
            assert!(enter(&open, Some(&Client::new(&any, name).unwrap())).is_ok());
        }
        assert!(enter(&open, Some(&who(&b, ""))).is_err());
        // The name of another server, and certificates of another authority on each side.
        assert!(enter(&open, Some(&who(&b, "other.test"))).is_err());
        assert!(enter(&open, Some(&who(&c, "disks.test"))).is_err());
        open.stop();
        let one = house(Allow::One("CN=a,O=some\\, others".into()));
        assert!(enter(&one, Some(&who(&a, "disks.test"))).is_ok());
        assert!(enter(&one, Some(&who(&b, "disks.test"))).is_err());
        one.stop();
        // A certificate of others with our authority beside it: told at once, or by the server if nobody looks.
        std::fs::copy(a.join("ca-cert.pem"), c.join("ca-cert.pem")).unwrap();
        for server in [true, false] {
            let e = check(&object(&c, server)).unwrap_err().to_string();
            assert!(e.starts_with("Our own certificate ") && e.ends_with("The certificate hasn't got a known issuer"), "{e}");
        }
        let mut blind = object(&c, false);
        if let Kind::Tls { sanity_check, .. } = &mut blind.kind {
            *sanity_check = false;
        }
        let open = house(Allow::Signed);
        assert!(enter(&open, Some(&Client::new(&blind, "disks.test").unwrap())).is_err());
        open.stop();
        let old = ours.until("old", "a", 2021);
        for server in [true, false] {
            assert!(check(&object(&old, server)).unwrap_err().to_string().ends_with("-cert.pem has expired"));
        }
        std::fs::remove_dir_all(old).unwrap();
        for d in [a, b, c] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn who_cuts_is_told_from_who_says_goodbye() {
        for goodbye in [true, false] {
            let (ours, theirs) = pair().unwrap();
            let client = std::thread::spawn(move || {
                let tls = Client::new(&plain(Tls::Anon, None, false, None), "").unwrap();
                let s = tls.wrap(Arc::new(ours)).unwrap();
                if goodbye { s.close() } else { s.hang() }
            });
            let s = Server::new(&plain(Tls::Anon, None, true, None), Allow::Signed).unwrap().wrap(Arc::new(theirs)).unwrap();
            client.join().unwrap();
            match s.receive(&mut [0; 16]) {
                Ok(n) => assert!(goodbye && n == 0),
                Err(e) => assert!(!goodbye && e.to_string().contains("non-properly terminated"), "{e}"),
            }
        }
    }

    #[test]
    fn rules_in_their_order() {
        let rule = |text: &str, allow, glob| Rule { matches: text.into(), allow, glob };
        let all = Allow::Rules { rules: vec![rule("CN=a", false, false), rule("CN=a*", true, true), rule("CN=?z", true, true)], others: false };
        assert_eq!(["CN=a", "CN=ab", "CN=yz", "CN=z", "CN=b", "CN=a\n"].map(|n| all.lets(n)), [false, true, true, false, false, true]);
        assert!(matches(b"*a*b*", b"xxaxxbxx") && !matches(b"*a*b", b"xxaxxbx") && matches(b"", b"") && !matches(b"?", b""));
    }

    fn plain(kind: Tls, dir: Option<&Path>, server: bool, username: Option<&str>) -> Wanted {
        let kind = Kind::Tls {
            kind,
            server,
            dir: dir.map(|d| d.to_str().unwrap().into()),
            verify_peer: true,
            priority: None,
            sanity_check: true,
            passwordid: None,
            username: username.map(Into::into),
        };
        Wanted { id: "t".into(), kind }
    }

    fn moves(client: &client::Client) {
        let mut back = vec![0; 3 << 20];
        client.write(512, &vec![7; 3 << 20], 0).unwrap();
        client.read(512, &mut back).unwrap();
        assert!(back.iter().all(|b| *b == 7));
    }

    fn house(tls: Server) -> Arc<House> {
        let h = House::new(Limits::default(), Some(Box::new(tls)), |_| ()).unwrap();
        h.add(Export::new(Setup::new("n", Disk::new(4 << 20))).unwrap()).unwrap();
        h
    }

    #[test]
    fn with_shared_keys_and_with_nothing() {
        let ca = authority();
        let (signed, dir) = (ca.folder("signed", "a"), ca.folder("keys", "a"));
        std::fs::write(dir.join("keys.psk"), "one:00112233445566778899aabbccddeeff\nqemu:ffeeddccbbaa99887766554433221100\n").unwrap();
        let wrong = ca.folder("wrong", "a");
        std::fs::write(wrong.join("keys.psk"), "one:000102030405060708090a0b0c0d0e0f\ntwo:00112233445566778899aabbccddeeff\n").unwrap();
        let keys = |dir: &Path, user| Client::new(&plain(Tls::Psk, Some(dir), false, user), "").unwrap();
        let h = house(Server::new(&plain(Tls::Psk, Some(&dir), true, None), Allow::Signed).unwrap());
        for user in [Some("one"), None] {
            moves(&enter(&h, Some(&keys(&dir, user))).unwrap());
        }
        // Another key for a name that there is, a name that there is not, and nobody.
        assert!(enter(&h, Some(&keys(&wrong, Some("one")))).is_err());
        assert!(enter(&h, Some(&keys(&wrong, Some("two")))).is_err());
        let nothing = Client::new(&plain(Tls::Anon, None, false, None), "").unwrap();
        assert!(enter(&h, Some(&nothing)).is_err());
        h.stop();
        // Whoever has a certificate, and not the key, is not the server that was wanted.
        let h = house(Server::new(&object(&signed, true), Allow::Signed).unwrap());
        assert!(enter(&h, Some(&keys(&dir, Some("one")))).is_err());
        h.stop();
        let h = house(Server::new(&plain(Tls::Anon, None, true, None), Allow::Signed).unwrap());
        moves(&enter(&h, Some(&nothing)).unwrap());
        assert!(enter(&h, Some(&keys(&dir, Some("one")))).is_err());
        h.stop();
        for d in [signed, dir, wrong] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// What each side says when they do not understand each other.
    fn both(server: Server, client: Client) -> [String; 2] {
        let (ours, theirs) = pair().unwrap();
        let s = std::thread::spawn(move || server.wrap(Arc::new(theirs)).err().unwrap());
        let c = client.wrap(Arc::new(ours)).err().unwrap();
        [s.join().unwrap(), c].map(|e| e.strip_prefix("TLS handshake failed: ").unwrap_or(&e).to_string())
    }

    #[test]
    fn what_is_known_is_told_with_the_words_of_the_others() {
        let ca = authority();
        let (dir, wrong) = (ca.folder("says", "a"), ca.folder("says-wrong", "a"));
        std::fs::write(dir.join("keys.psk"), "one:00112233445566778899aabbccddeeff\n").unwrap();
        std::fs::write(wrong.join("keys.psk"), "one:000102030405060708090a0b0c0d0e0f\ntwo:00112233445566778899aabbccddeeff\n").unwrap();
        let signed = || Server::new(&object(&dir, true), Allow::Signed).unwrap();
        let shared = || Server::new(&plain(Tls::Psk, Some(&dir), true, None), Allow::Signed).unwrap();
        let key = |dir: &Path, name| Client::new(&plain(Tls::Psk, Some(dir), false, Some(name)), "").unwrap();
        let nothing = || Client::new(&plain(Tls::Anon, None, false, None), "").unwrap();
        let certificate = Client::new(&object(&dir, false), "disks.test").unwrap();
        let alert = |what: &str| format!("A TLS fatal alert has been received: {what}.");
        for (said, server, client) in [
            (both(shared(), key(&wrong, "one")), Broken::WrongKey, "decrypt error"),
            // Whether there is such a name is not to be learnt from outside.
            (both(shared(), key(&wrong, "two")), Broken::WrongKey, "decrypt error"),
            (both(shared(), nothing()), Broken::NoCipher, "handshake failure"),
            (both(shared(), certificate), Broken::OtherKind, "handshake failure"),
            (both(signed(), nothing()), Broken::NoCipher, "handshake failure"),
        ] {
            assert_eq!(said, [server.to_string(), alert(client)]);
        }
        assert_eq!(both(signed(), key(&dir, "one")), [alert("unknown CA"), Broken::OtherKind.to_string()]);
        // Without a name to compare, no server is the one that was wanted, however good its certificate is.
        let nameless = Client::new(&object(&dir, false), "").unwrap();
        assert_eq!(both(signed(), nameless), [alert("access denied"), "No hostname for certificate validation".into()]);
        for d in [dir, wrong] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    fn with_priority(mut object: Wanted, words: &str) -> Wanted {
        if let Kind::Tls { priority, .. } = &mut object.kind {
            *priority = (!words.is_empty()).then(|| words.into());
        }
        object
    }

    /// What each side says, or nothing if they understand each other.
    fn greet(server: &Wanted, client: &Wanted) -> [String; 2] {
        let (server, client) = (Server::new(server, Allow::Signed).unwrap(), Client::new(client, "disks.test").unwrap());
        let (ours, theirs) = pair().unwrap();
        // One byte in each way: in TLS 1.3 a client learns with it that it was refused.
        let s = std::thread::spawn(move || {
            let s = server.wrap(Arc::new(theirs))?;
            let mut b = [0];
            s.receive(&mut b).map_err(|e| e.to_string())?;
            s.send(&mut [IoSlice::new(&b)]).map_err(|e| e.to_string())
        });
        let c = client.wrap(Arc::new(ours)).and_then(|c| {
            c.send(&mut [IoSlice::new(b"a")]).map_err(|e| e.to_string())?;
            c.receive(&mut [0]).map(|_| ()).map_err(|e| e.to_string())
        });
        [s.join().unwrap(), c].map(|r| r.err().unwrap_or_default())
    }

    #[test]
    fn a_priority_is_kept_by_both_sides() {
        let ca = authority_of(&rcgen::PKCS_ECDSA_P384_SHA384);
        let strong = ca.with_key("strong", "a", 4096, &rcgen::PKCS_ECDSA_P384_SHA384);
        let less = authority().folder("less", "a");
        // The certificate, what the server says, what the client says, and what one of them tells if it is not to be.
        let cases = [
            (&strong, "SECURE256", "", ""),
            (&strong, "", "SECURE256", ""),
            (&strong, "SUITEB192", "SUITEB128", ""),
            (&strong, "SUITEB192", "SECURE192", ""),
            (&strong, "SECURE256:%PROFILE_ULTRA", "SECURE256:%PROFILE_ULTRA", ""),
            (&strong, "NORMAL:-VERS-TLS1.3:%SERVER_PRECEDENCE", "PERFORMANCE:%FORCE_SESSION_HASH", ""),
            (&strong, "PFS", "NORMAL:-KX-ALL:%NO_TICKETS", ""),
            (&less, "SUITEB128", "", ""),
            (&less, "NORMAL:-GROUP-ALL:+GROUP-SECP384R1-MLKEM1024", "NORMAL:+GROUP-SECP384R1-MLKEM1024", ""),
            // The key of the server does not sign in the ways that the client leaves.
            (&less, "", "SECURE256", "no way to sign in common"),
            (&less, "SECURE256", "", "no way to sign in common"),
            (&less, "", "NORMAL:-CIPHER-ALL:+AES-128-GCM:%PROFILE_HIGH", ""),
            (&less, "SUITEB128", "SUITEB192:%PROFILE_LOW", "no way to sign in common"),
            (&less, "NORMAL:-VERS-TLS1.3", "NORMAL:-VERS-TLS1.2", "no version of TLS in common"),
            (&less, "NORMAL:-VERS-TLS1.2", "NORMAL:-VERS-TLS1.3", "no version of TLS in common"),
            (&less, "NORMAL:-GROUP-ALL:+GROUP-X25519", "NORMAL:-GROUP-ALL:+GROUP-SECP384R1", "no group in common"),
            (&less, "NORMAL:-CIPHER-ALL:+AES-128-GCM", "NORMAL:-AES-128-GCM", "No supported cipher suites"),
        ];
        for (dir, server, client, why) in cases {
            let said = greet(&with_priority(object(dir, true), server), &with_priority(object(dir, false), client));
            let good = if why.is_empty() { said.iter().all(|s| s.is_empty()) } else { said.iter().any(|s| s.contains(why)) };
            assert!(good, "{server} and {client}: {said:?}");
        }
        // An authority that is weaker than what is asked is none.
        for server in [true, false] {
            let e = check(&with_priority(object(&less, server), "NORMAL:%PROFILE_ULTRA")).unwrap_err().to_string();
            assert!(e.starts_with("No CA certificate of ") && e.ends_with(" is as strong as the priority asks for"), "{e}");
        }
        // A strong one that signs a weak one.
        let mixed = ca.folder("mixed", "a");
        let ultra = |server| with_priority(object(&mixed, server), "NORMAL:%PROFILE_ULTRA");
        for said in [greet(&object(&mixed, true), &ultra(false))[1].clone(), greet(&ultra(true), &object(&mixed, false))[0].clone()] {
            assert_eq!(said, "The certificate uses an insecure algorithm");
        }
        // With keys and with nothing.
        std::fs::write(less.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
        for (server, client, why) in [
            ("SECURE256", "", ""),
            ("", "SECURE256", ""),
            ("SECURE256", "SECURE256:-VERS-TLS1.3", ""),
            ("PERFORMANCE:%SERVER_PRECEDENCE", "NORMAL:-GROUP-EC-ALL", ""),
            ("NORMAL:-VERS-TLS1.2", "NORMAL:-CIPHER-ALL:+CHACHA20-POLY1305", ""),
            ("NORMAL:-CIPHER-ALL:+AES-256-GCM", "", ""),
            ("", "NORMAL:-AEAD:-GROUP-DH-ALL", ""),
            ("NORMAL:-VERS-TLS1.2", "NORMAL:-VERS-TLS1.3", "no version of TLS in common"),
            ("NORMAL:-CIPHER-ALL:+AES-128-GCM", "SECURE256", "No supported cipher suites"),
        ] {
            let side = |server, words: &str| with_priority(plain(Tls::Psk, Some(&less), server, None), words);
            let said = greet(&side(true, server), &side(false, client));
            let good = if why.is_empty() { said.iter().all(|s| s.is_empty()) } else { said.iter().any(|s| s.contains(why)) };
            assert!(good, "keys, {server} and {client}: {said:?}");
        }
        let nothing = |server, words: &str| with_priority(plain(Tls::Anon, None, server, None), words);
        for (server, client, good) in [
            ("SECURE256", "", true),
            ("SECURE256", "SECURE256", true),
            ("NORMAL:-CIPHER-ALL:+AES-128-GCM", "", true),
            ("NORMAL:-GROUP-DH-ALL", "", true),
            ("", "SECURE256", true),
            ("SECURE256", "NORMAL:-AES-256-GCM", false),
        ] {
            let said = greet(&nothing(true, server), &nothing(false, client));
            assert_eq!(said.iter().all(|s| s.is_empty()), good, "nothing, {server} and {client}: {said:?}");
        }
        // The numbers of the server have 3072 bits, and are fewer than those that the client asks for.
        let side = |server, words: &str| with_priority(plain(Tls::Psk, Some(&less), server, None), words);
        let said = greet(&side(true, "NORMAL:-VERS-TLS1.3:-GROUP-EC-ALL:-PSK"), &side(false, "SECURE256:-VERS-TLS1.3:-GROUP-EC-ALL"));
        assert!(said[1].ends_with("the server agrees on a key with 3072 bits, and 8192 are the least"), "{said:?}");
        for d in [strong, less, mixed] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn whoever_has_a_key_is_told_so_after_a_second_greeting() {
        let dir = authority().folder("again", "a");
        std::fs::write(dir.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
        // It asks for another greeting, because the first one brings nothing of that group, and its cipher does not go with the key.
        let server = with_priority(object(&dir, true), "NORMAL:-GROUP-ALL:+GROUP-SECP384R1:-CIPHER-ALL:+AES-256-GCM");
        let said = greet(&server, &plain(Tls::Psk, Some(&dir), false, None));
        assert_eq!(said[1], format!("TLS handshake failed: {}", Broken::OtherKind), "{said:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_has_no_name_has_a_sentence() {
        let (a, b) = pair().unwrap();
        let s = std::thread::spawn(move || Server::new(&plain(Tls::Anon, None, true, None), Allow::Signed).unwrap().wrap(Arc::new(a)).err().unwrap());
        b.send(&mut [IoSlice::new(b"GET / HTTP/1.1\r\n\r\n")]).unwrap();
        let said = s.join().unwrap();
        assert!(said.starts_with("TLS handshake failed: TLS cannot go on: "), "{said}");
    }

    #[test]
    fn no_key_in_an_error() {
        let dir = std::env::temp_dir().join(format!("oxhive-nbd-tls-{}-lines", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for text in ["", "abcdef", "one:", "one:abc", "one:abcdeg", ":abcdef"] {
            std::fs::write(dir.join("keys.psk"), text).unwrap();
            let e = Server::new(&plain(Tls::Psk, Some(&dir), true, None), Allow::Signed).err().unwrap().to_string();
            assert!(e.starts_with("Unable to access credentials ") && !e.contains("abc"), "{e}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_to_send_is_not_a_failure() {
        let ours = authority();
        let dir = ours.folder("nothing", "a");
        std::fs::write(dir.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
        let with = |kind, server| if kind == Tls::X509 { object(&dir, server) } else { plain(kind, Some(&dir), server, None) };
        for kind in [Tls::X509, Tls::Psk, Tls::Anon] {
            let (a, b) = pair().unwrap();
            let secure = Client::new(&with(kind, false), "disks.test").unwrap();
            let other = std::thread::spawn(move || secure.wrap(Arc::new(a)).unwrap());
            let server = Server::new(&with(kind, true), Allow::Signed).unwrap().wrap(Arc::new(b)).unwrap();
            let client = other.join().unwrap();
            // It has to wait first, which leaves a reason for not having got anything.
            let waits = std::thread::spawn({
                let server = server.clone();
                move || {
                    let mut b = [0; 4];
                    let n = server.receive(&mut b).unwrap();
                    server.send(&mut [IoSlice::new(&[])]).unwrap();
                    server.send(&mut []).unwrap();
                    assert_eq!(server.send_some(&[IoSlice::new(&[])]).unwrap(), 0);
                    assert_eq!(server.receive(&mut []).unwrap(), 0);
                    server.send(&mut [IoSlice::new(&[]), IoSlice::new(&b[..n]), IoSlice::new(&[])]).unwrap();
                }
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            client.send(&mut [IoSlice::new(&[])]).unwrap();
            client.send(&mut [IoSlice::new(b"ab")]).unwrap();
            waits.join().unwrap();
            let mut b = [0; 4];
            assert_eq!((client.receive(&mut b).unwrap(), &b[..2]), (2, &b"ab"[..]));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn who_does_not_read_inside_of_tls_is_not_listened_to_for_ever() {
        let ours = authority();
        let dir = ours.folder("deaf", "a");
        let limits = Limits { greeting: Some(std::time::Duration::from_secs(2)), ..Limits::default() };
        let h = House::new(limits, Some(Box::new(Server::new(&object(&dir, true), Allow::Signed).unwrap())), |_| ()).unwrap();
        h.add(Export::new(Setup::new("n", Disk::new(4 << 20))).unwrap()).unwrap();
        let (a, b) = pair().unwrap();
        h.attend(b);
        let a = Arc::new(a);
        let mut input = super::super::stream::Input::default();
        use super::super::proto::{FIXED, OPTION, opt};
        input.need(&*a, 18).unwrap();
        let ask = |option: u32| [&OPTION.to_be_bytes()[..], &option.to_be_bytes(), &0u32.to_be_bytes()].concat();
        a.send(&mut [IoSlice::new(&FIXED.to_be_bytes()), IoSlice::new(&ask(opt::STARTTLS))]).unwrap();
        input.need(&*a, 20).unwrap();
        let s = Client::new(&object(&dir, false), "disks.test").unwrap().wrap(a).unwrap();
        let all = super::super::hostile::swallows(&*s, &ask(opt::LIST).repeat(64));
        assert!(all < 4 << 20, "{all}");
        // Another one is attended.
        assert!(enter(&h, Some(&Client::new(&object(&dir, false), "disks.test").unwrap())).is_ok());
        h.stop();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Of each byte that comes it makes one that has to go, as if the other side asked without rest for something that TLS answers by itself.
    struct Echo(usize);

    impl Engine for Echo {
        fn is_shaking(&self) -> bool {
            false
        }
        fn feed(&mut self, came: &[u8]) -> io::Result<usize> {
            self.0 += came.len();
            assert!(self.0 < 1 << 20, "nobody stops what waits");
            Ok(came.len())
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<Option<usize>> {
            Ok(None)
        }
        fn write(&mut self, parts: &[IoSlice]) -> io::Result<usize> {
            Ok(parts.iter().map(|p| p.len()).sum())
        }
        fn has_out(&self) -> bool {
            self.0 > 0
        }
        fn is_full(&self) -> bool {
            self.0 > 256 << 10
        }
        fn take(&mut self, out: &mut Vec<u8>) {
            out.resize(out.len() + std::mem::take(&mut self.0), 0);
        }
        fn goodbye(&mut self) {}
    }

    #[test]
    fn what_tls_answers_by_itself_has_an_end() {
        let (a, b) = pair().unwrap();
        let s = Arc::new(Secret::begin(Arc::new(a), Box::new(Echo(0))).unwrap());
        // Somebody sends and has not ended.
        let sending = lock(&s.out);
        let reads = std::thread::spawn({
            let s = s.clone();
            move || s.receive(&mut [0; 16]).is_err()
        });
        b.limit(Some(std::time::Duration::from_secs(1))).unwrap();
        let all = super::super::hostile::swallows(&b, &[0; 4096]);
        assert!(all < 8 << 20, "{all}");
        b.hang();
        s.hang();
        drop(sending);
        assert!(reads.join().unwrap());
    }
}
