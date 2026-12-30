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
use std::collections::BTreeMap;
use std::io::{self, IoSlice, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::ThreadId;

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
pub(super) fn owner(certificate: &[u8]) -> Option<String> {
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
    Keys(Keys),
}

/// Who may come in with a key. As in the original, a line that is put in the file or taken out of it counts from the next connection.
pub struct Keys {
    path: PathBuf,
    how: Priority,
    last: Mutex<(Hidden, Arc<Context>)>,
}

impl Keys {
    fn new(object: &Wanted, dir: &Path, how: Priority) -> Result<Self> {
        let path = dir.join("keys.psk");
        let text = Hidden::of(&all_of(object, &path)?);
        let context = Self::context(&path, &text, &how)?;
        Ok(Self { path, how, last: Mutex::new((text, Arc::new(context))) })
    }

    fn context(path: &Path, text: &[u8], how: &Priority) -> Result<Context> {
        // The other is for the names that there are not, so that they fail like those with a wrong key.
        let who = Who::Server(shared(path, text)?, Arc::new(Hidden::random(32)?));
        Context::new(Some(who), true, how).map_err(bad)
    }

    fn now(&self) -> Result<Arc<Context>> {
        let mut last = lock(&self.last);
        if !openssl::no_more() {
            let text = Hidden::of(&std::fs::read(&self.path).map_err(|e| unreadable(&self.path, Error::from(e)))?);
            if *text != *last.0 {
                let context = Self::context(&self.path, &text, &self.how)?;
                *last = (text, Arc::new(context));
            }
        }
        Ok(last.1.clone())
    }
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

/// What was in the files of the objects when they were made, or why it could not be read. They are not read again, because a program
/// may not be able to by then, and what was checked is what is used. Only the names with their keys are, while they can: see [`Keys`].
type Kept = BTreeMap<PathBuf, std::result::Result<Hidden, i32>>;
static KEPT: Mutex<BTreeMap<String, Arc<Kept>>> = Mutex::new(BTreeMap::new());

/// The files that an object may have, and where. Empty: it is not of TLS, or it needs none.
fn files(object: &Wanted) -> (&'static [&'static str], &Path) {
    let Kind::Tls { kind, server, dir, .. } = &object.kind else { return (&[], Path::new("")) };
    let names: &[_] = match (kind, server) {
        (Tls::X509, true) => &["ca-cert.pem", "ca-crl.pem", "server-cert.pem", "server-key.pem"],
        (Tls::X509, false) => &["ca-cert.pem", "client-cert.pem", "client-key.pem"],
        (Tls::Psk, _) => &["keys.psk"],
        (Tls::Anon, _) => &[],
    };
    (names, Path::new(dir.as_deref().unwrap_or_default()))
}

fn keep(object: &Wanted) {
    if !matches!(object.kind, Kind::Tls { .. }) {
        return;
    }
    let (names, dir) = files(object);
    let read = |name: &&str| {
        let path = dir.join(name);
        let what = std::fs::read(&path).map(|b| Hidden::of(&b)).map_err(|e| e.raw_os_error().unwrap_or(libc::EIO));
        (path, what)
    };
    let all = names.iter().map(read).collect();
    lock(&KEPT).insert(object.id.clone(), Arc::new(all));
}

/// Other contents for the files of an object that is there, by their names: for a program that cannot open them itself. They are all that it has from now
/// on, so one that is not given is not there. `None`: they are read again. Everything is looked at together, and if something is not good all stays as it was.
/// It counts for those that come later, through [`Credentials`].
pub fn reload(id: &str, contents: Option<&BTreeMap<String, Hidden>>) -> Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let missing = || Error::invalid(format!("Object with id '{id}' is not TLS credentials"));
    let object = secret::other(id).filter(|o| matches!(o.kind, Kind::Tls { .. })).ok_or_else(missing)?;
    // No object can have this name.
    let next = Wanted { id: format!("{id}\0"), kind: object.kind.clone() };
    match contents {
        None => keep(&next),
        Some(given) => {
            let (names, dir) = files(&next);
            if let Some(other) = given.keys().find(|k| !names.contains(&k.as_str())) {
                return Err(Error::invalid(format!("Object with id '{id}' has no file '{other}'")));
            }
            let all = names.iter().map(|n| (dir.join(n), given.get(*n).map(|b| Hidden::of(b)).ok_or(libc::ENOENT))).collect();
            lock(&KEPT).insert(next.id.clone(), Arc::new(all));
        }
    }
    let good = can_be_used(&next);
    let mut kept = lock(&KEPT);
    let now = kept.remove(&next.id);
    good?;
    // If the object has gone meanwhile, its keys do not come back.
    match (kept.get_mut(id), now) {
        (Some(of), Some(now)) => *of = now,
        _ => return Err(missing()),
    }
    Ok(())
}

/// An object as a server that lasts uses it: after a [`reload`], whoever comes gets what there is then.
pub struct Credentials {
    object: Arc<Wanted>,
    allow: Allow,
    last: Mutex<(Option<Arc<Kept>>, Arc<Server>)>,
}

impl Credentials {
    pub fn new(object: Arc<Wanted>, allow: Allow) -> Result<Self> {
        let kept = lock(&KEPT).get(&object.id).cloned();
        let server = Server::new(&object, allow.clone())?;
        Ok(Self { object, allow, last: Mutex::new((kept, Arc::new(server))) })
    }

    /// For one that has just come.
    pub fn now(&self) -> Result<Arc<Server>> {
        // One that went away leaves whoever has it with what there was, also if there is another with its name.
        let there = secret::other(&self.object.id).is_some_and(|o| Arc::ptr_eq(&o, &self.object));
        let kept = lock(&KEPT).get(&self.object.id).filter(|_| there).cloned();
        let mut last = lock(&self.last);
        if let Some(kept) = kept.filter(|k| last.0.as_ref().is_none_or(|l| !Arc::ptr_eq(k, l))) {
            *last = (Some(kept), Arc::new(Server::new(&self.object, self.allow.clone())?));
        }
        Ok(last.1.clone())
    }
}

/// For when an object goes away: its keys do not stay in the memory.
pub fn forget(id: &str) {
    lock(&KEPT).remove(id);
}

fn all_of(object: &Wanted, path: &Path) -> Result<Vec<u8>> {
    let kept = lock(&KEPT).get(&object.id).cloned();
    let what = match kept.as_ref().and_then(|k| k.get(path)) {
        Some(Ok(b)) => Ok(b.to_vec()),
        Some(Err(why)) => Err(io::Error::from_raw_os_error(*why)),
        None => std::fs::read(path),
    };
    what.map_err(|e| unreadable(path, Error::from(e)))
}

/// Whether a file that may be missing is there.
fn is_there(object: &Wanted, path: &Path) -> bool {
    let kept = lock(&KEPT).get(&object.id).cloned();
    kept.as_ref().and_then(|k| k.get(path)).map_or_else(|| path.exists(), |k| !matches!(k, Err(libc::ENOENT)))
}

/// For a program that is about to shut itself in, and will not be able to open files: what TLS needs of the system is there already, or is refused from now on
/// when an object asks for it. The kinds `tls-creds-psk` and `tls-creds-anon`, and keys with a password, need OpenSSL, which is loaded when the first of these
/// objects is made and never without one.
pub fn load_no_more() {
    openssl::load_no_more();
}

fn chain(object: &Wanted, path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let all: std::result::Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&all_of(object, path)?).collect();
    match all {
        Ok(all) if !all.is_empty() => Ok(all),
        Ok(_) => Err(unreadable(path, "there is no certificate in it")),
        Err(e) => Err(unreadable(path, e)),
    }
}

/// The key of this side. One with a password is opened by OpenSSL, which is only brought for that.
fn key(object: &Wanted, path: &Path) -> Result<PrivateKeyDer<'static>> {
    let pem = all_of(object, path)?;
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
fn roots(object: &Wanted, dir: &Path, how: &Priority) -> Result<Arc<RootCertStore>> {
    let path = dir.join("ca-cert.pem");
    let mut roots = RootCertStore::empty();
    let wrong = || Error::invalid(format!("Unable to import CA certificate list {}", path.display()));
    let all: std::result::Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&all_of(object, &path)?).collect();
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
    let all = chain(object, &path)?;
    if !matches!(object.kind, Kind::Tls { sanity_check: true, .. }) {
        return Ok(all);
    }
    let (roots, now) = (roots(object, dir, &Priority::normal(true))?, UnixTime::now());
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

/// Whether an object that has just been asked for can be used. All that it needs is read and loaded now, and nothing afterwards.
pub fn check(object: &Wanted) -> Result<()> {
    keep(object);
    can_be_used(object).inspect_err(|_| forget(&object.id))
}

fn can_be_used(object: &Wanted) -> Result<()> {
    let Kind::Tls { kind, server, verify_peer, .. } = &object.kind else { return Ok(()) };
    match kind {
        _ if *server => Server::new(object, Allow::Signed).map(|_| ()),
        Tls::X509 => {
            Client::new(object, "")?;
            if !*verify_peer {
                warn(format_args!("warning: TLS credentials '{}' do not check the server: anybody in between can take its place", object.id));
            }
            Ok(())
        }
        Tls::Psk | Tls::Anon => {
            let (.., how) = folder(object, false)?;
            other(object, false, &how).map(|_| ())
        }
    }
}

/// The two ways without certificates. `None`: it is of certificates.
fn other(object: &Wanted, server: bool, how: &Priority) -> Result<Option<Context>> {
    let Kind::Tls { kind, dir, username, .. } = &object.kind else { return Ok(None) };
    let who = match kind {
        Tls::X509 => return Ok(None),
        // The one that waits for others has all the names: see `Keys`.
        Tls::Psk if server => return Ok(None),
        Tls::Anon => None,
        Tls::Psk => {
            let path = Path::new(dir.as_deref().unwrap_or_default()).join("keys.psk");
            let name = username.as_deref().unwrap_or("qemu");
            let key = shared(&path, &all_of(object, &path)?)?.into_iter().find(|(n, _)| n == name);
            let (name, key) = key.ok_or_else(|| unreadable(&path, format!("there is no key for '{name}' in it")))?;
            Some(Who::Client(name, key))
        }
    };
    Context::new(who, server, how).map(Some).map_err(bad)
}

/// The lines `name:key in hexadecimal` of `psktool`. No line, nor any part of a key, goes in an error.
fn shared(path: &Path, text: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let text = std::str::from_utf8(text).map_err(|_| unreadable(path, "it is not text"))?;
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
        if !matches!(object.kind, Kind::Tls { kind: Tls::X509, .. }) {
            // Who somebody is, only a certificate says.
            if !matches!(allow, Allow::Signed) {
                return Err(Error::invalid("TLS authorization needs certificates"));
            }
            return match other(object, true, &how)? {
                Some(context) => Ok(Self::Other(context)),
                None => Keys::new(object, &dir, how).map(Self::Keys),
            };
        }
        if !verify && !matches!(allow, Allow::Signed) {
            return Err(Error::invalid("TLS authorization needs verify-peer"));
        }
        let provider = Arc::new(how.limit(rustls::crypto::aws_lc_rs::default_provider()));
        let builder = ServerConfig::builder_with_provider(provider.clone()).with_protocol_versions(&how.versions()).map_err(bad)?;
        let builder = if verify {
            let mut verifier = WebPkiClientVerifier::builder_with_provider(roots(object, &dir, &how)?, provider.clone());
            let revoked = dir.join("ca-crl.pem");
            if is_there(object, &revoked) {
                let all: std::result::Result<Vec<_>, _> = CertificateRevocationListDer::pem_slice_iter(&all_of(object, &revoked)?).collect();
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

    /// Whether it shows a certificate. With the other two ways there are none, on either side.
    pub fn has_certificates(&self) -> bool {
        matches!(self, Self::Signed(_))
    }

    pub(super) fn begin(&self) -> std::result::Result<Box<dyn Engine>, String> {
        Ok(match self {
            Self::Other(c) => Box::new(c.begin().map_err(failed)?),
            Self::Keys(k) => Box::new(k.now().map_err(failed)?.begin().map_err(failed)?),
            Self::Signed(config) => Box::new(Connection::from(ServerConnection::new(config.clone()).map_err(failed)?)),
        })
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
        let roots = roots(object, &dir, &how)?;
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
        let mut config = if is_there(object, &cert) || is_there(object, &private) {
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
    /// The one that the other side has shown, once the greeting has ended.
    fn certificate(&self) -> Option<Vec<u8>> {
        None
    }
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

    fn certificate(&self) -> Option<Vec<u8>> {
        self.peer_certificates().and_then(|all| all.first()).map(|c| c.to_vec())
    }
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("TLS handshake failed: {e}")
}

/// The other side went away in the greeting.
pub(super) fn cut() -> String {
    failed(Broken::Cut)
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
pub(super) fn later(e: io::Error) -> io::Error {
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
pub(super) fn refused(e: &io::Error) -> String {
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
        Ok(Arc::new(Secret::begin(socket, self.begin()?)?))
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
    /// Who has `out` and may receive before it lets it go.
    inside: Mutex<Option<ThreadId>>,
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
                    return Err(cut());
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
        Ok(Self { socket, connection: Mutex::new(c), out: Mutex::new(out), raw: Mutex::new(raw), inside: Mutex::default() })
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
            if full && *lock(&self.inside) == Some(std::thread::current().id()) {
                return Err(io::Error::other("the other side asks without end and does not read"));
            }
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

    fn send_unless_full(&self, mut parts: &mut [IoSlice], wait: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
        IoSlice::advance_slices(&mut parts, 0);
        while !parts.is_empty() {
            let mut out = lock(&self.out);
            let n = lock(&self.connection).write(parts)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            out.clear();
            lock(&self.connection).take(&mut out);
            *lock(&self.inside) = Some(std::thread::current().id());
            // If `wait` unwinds, the connection is given up, and the name of a thread is never used again.
            let sent = self.socket.send_unless_full(&mut [IoSlice::new(&out)], wait);
            *lock(&self.inside) = None;
            sent?;
            IoSlice::advance_slices(&mut parts, n);
        }
        Ok(())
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
pub(super) mod tests {
    use super::super::client::{self, Wish};
    use super::super::export::{Export, Setup};
    use super::super::server::{Limits, Server as House};
    use super::super::stream::pair;
    use super::super::testing::Disk;
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};

    pub struct Authority(Issuer<'static, KeyPair>, String);

    pub fn authority() -> Authority {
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
        pub fn folder(&self, name: &str, who: &str) -> PathBuf {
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

    pub fn object(dir: &Path, server: bool) -> Wanted {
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

    pub fn plain(kind: Tls, dir: Option<&Path>, server: bool, username: Option<&str>) -> Wanted {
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
        // Whether there is such a name is not to be learnt from outside. OpenSSL 3.0 says the second one to both, and the later ones the first.
        let [is, is_not] = ["one", "two"].map(|name| both(shared(), key(&wrong, name)));
        assert_eq!(is, is_not);
        assert!(is[0] == Broken::WrongKey.to_string() && ["decrypt error", "illegal parameter"].map(alert).contains(&is[1]), "{is:?}");
        for (said, server, client) in [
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
        // Where the original finds nothing in common with a shared key and we do, it is exactly what was asked for: whoever has all the rest is not let in.
        let only = "NORMAL:-CIPHER-ALL:+AES-256-GCM";
        for (server, client) in [(only, "NORMAL:-AES-256-GCM"), ("NORMAL:-AES-256-GCM", only)] {
            let side = |server, words: &str| with_priority(plain(Tls::Psk, Some(&less), server, None), words);
            let said = greet(&side(true, server), &side(false, client));
            assert!(said.iter().all(|s| !s.is_empty()), "{server} and {client}: {said:?}");
        }
        // And without a key neither side goes below its groups. Suite B is of certificates.
        for (server, client) in [("NORMAL:-GROUP-ALL:+GROUP-SECP384R1", "NORMAL:-ANON-ECDH"), ("NORMAL:-GROUP-DH-ALL", "NORMAL:-GROUP-EC-ALL")] {
            let said = greet(&nothing(true, server), &nothing(false, client));
            assert!(said.iter().all(|s| !s.is_empty()), "{server} and {client}: {said:?}");
        }
        for words in ["SUITEB128", "SUITEB192"] {
            assert!(Server::new(&nothing(true, words), Allow::Signed).is_err() && Client::new(&nothing(false, words), "").is_err());
            assert!(Client::new(&with_priority(plain(Tls::Psk, Some(&less), false, None), words), "").is_err());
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

    /// Runs another test in a process of its own, for what is of the whole process.
    fn alone(name: &str) {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("nbd::tls::tests::{name}"), "--exact", "--ignored", "--nocapture"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{}: {said}{}", run.status, String::from_utf8_lossy(&run.stderr));
    }

    fn is_loaded() -> bool {
        std::fs::read_to_string("/proc/self/maps").unwrap().contains("/libssl.so")
    }

    /// Any file that is opened from now on, or anything that is brought to be run, ends the process.
    #[cfg(target_arch = "x86_64")]
    fn shut() {
        let (load, equal, back) = (0x20, 0x15, 0x06);
        let one = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
        // The number of the call is at 0, and the third argument at 32: in the two of memory, 4 is that it can be run.
        let mut rules = [
            one(load, 0, 0, 0),
            one(equal, 6, 0, libc::SYS_openat as u32),
            one(equal, 5, 0, libc::SYS_open as u32),
            one(equal, 1, 0, libc::SYS_mmap as u32),
            one(equal, 0, 2, libc::SYS_mprotect as u32),
            one(load, 0, 0, 32),
            one(0x45, 1, 0, 4),
            one(back, 0, 0, libc::SECCOMP_RET_ALLOW),
            one(back, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
        ];
        let program = libc::sock_fprog { len: rules.len() as u16, filter: rules.as_mut_ptr() };
        // SAFETY: the rules live until the calls end, and the kernel keeps a copy.
        unsafe {
            assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
            assert_eq!(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program), 0);
        }
    }

    fn named(mut object: Wanted, id: &str) -> Wanted {
        object.id = id.into();
        object
    }

    #[test]
    fn a_name_that_is_added_or_taken_away_counts_from_the_next_connection() {
        let dir = authority().folder("live", "a");
        let (one, two) = ("one:00112233445566778899aabbccddeeff\n", "two:ffeeddccbbaa99887766554433221100\n");
        let write = |text: &str| std::fs::write(dir.join("keys.psk"), text).unwrap();
        write(&format!("{one}{two}"));
        let clients = ["one", "two"].map(|name| Client::new(&plain(Tls::Psk, Some(&dir), false, Some(name)), "").unwrap());
        write(one);
        let server = Server::new(&plain(Tls::Psk, Some(&dir), true, None), Allow::Signed).unwrap();
        let enter = |client: &Client| {
            let (ours, theirs) = pair().unwrap();
            std::thread::scope(|t| {
                let s = t.spawn(|| server.wrap(Arc::new(theirs)).and_then(|s| s.receive(&mut [0]).map_err(|e| e.to_string())));
                let _ = client.wrap(Arc::new(ours)).map(|c| c.send(&mut [IoSlice::new(b"a")]));
                s.join().unwrap().is_ok()
            })
        };
        let all = || clients.each_ref().map(enter);
        assert_eq!(all(), [true, false]);
        write(&format!("{one}{two}"));
        assert_eq!(all(), [true, true]);
        write(two);
        assert_eq!(all(), [false, true]);
        // Half a line, or no file: nobody comes in with what there was before.
        write("two:0");
        assert_eq!(all(), [false, false]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(all(), [false, false]);
    }

    #[test]
    fn openssl_is_only_loaded_for_who_needs_it_and_in_time() {
        alone("nothing_is_loaded_without_need");
        #[cfg(target_arch = "x86_64")]
        for name in ["once_made_nothing_is_opened", "what_is_opened_ends_it"] {
            alone(name);
        }
    }

    #[test]
    #[ignore = "openssl_is_only_loaded_for_who_needs_it_and_in_time runs it"]
    fn nothing_is_loaded_without_need() {
        let dir = authority().folder("need", "a");
        let (server, client) = (named(object(&dir, true), "s"), named(object(&dir, false), "c"));
        secret::add(&server).unwrap();
        secret::add(&client).unwrap();
        assert_eq!(greet(&server, &client), ["", ""]);
        load_no_more();
        std::fs::write(dir.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
        for late in [plain(Tls::Psk, Some(&dir), false, None), plain(Tls::Anon, None, true, None)] {
            let e = secret::add(&named(late, "late")).unwrap_err().to_string();
            assert!(e.ends_with("the object has to be there from the beginning"), "{e}");
            assert!(secret::other("late").is_none());
        }
        assert!(!is_loaded());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore = "openssl_is_only_loaded_for_who_needs_it_and_in_time runs it"]
    fn once_made_nothing_is_opened() {
        let dir = authority().folder("made", "a");
        std::fs::write(dir.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
        let make = |kind, server| if kind == Tls::X509 { object(&dir, server) } else { plain(kind, Some(&dir), server, None) };
        let both = |kind| [true, false].map(|server| named(make(kind, server), &format!("{kind:?}{server}")));
        let all = [Tls::X509, Tls::Psk, Tls::Anon].map(both);
        all.iter().flatten().for_each(|o| secret::add(o).unwrap());
        assert!(is_loaded());
        load_no_more();
        // One more can be made, since the library is there.
        secret::add(&named(plain(Tls::Anon, None, true, None), "more")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        shut();
        for [server, client] in &all {
            assert_eq!(greet(server, client), ["", ""], "{}", server.id);
        }
        // The keys go away with the object, and not with one that is not there.
        assert!(!secret::remove("nobody") && lock(&KEPT).len() == 7);
        all.iter().flatten().for_each(|o| assert!(secret::remove(&o.id)));
        assert!(lock(&KEPT).keys().eq(["more"]));
    }

    /// That what the one above goes by is so.
    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore = "openssl_is_only_loaded_for_who_needs_it_and_in_time runs it"]
    fn what_is_opened_ends_it() {
        // SAFETY: the child only opens a file or ends.
        let child = unsafe { libc::fork() };
        if child == 0 {
            shut();
            let _ = std::fs::File::open("/dev/null");
            // SAFETY: it ends the child without running anything else.
            unsafe { libc::_exit(0) }
        }
        let mut how = 0;
        // SAFETY: the child is of this process, and the number lives until the call ends.
        assert_eq!(unsafe { libc::waitpid(child, &mut how, 0) }, child);
        assert_eq!(libc::WTERMSIG(how), libc::SIGSYS);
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
