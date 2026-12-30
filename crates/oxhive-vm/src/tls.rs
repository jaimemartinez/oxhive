//! HTTPS for the web interface and the API, on an address of its own.
//!
//! The plain one stays on loopback for this machine and for the supervisor. If the certificate or
//! the address are not ready, that one and the machines work all the same and it is tried again.

use crate::api::COOKIE;
use crate::manager::write_atomic;
use crate::proxies::Proxies;
use crate::tasks::now;
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, FromRequestParts},
    http::{Extensions, HeaderMap, HeaderValue, header, request::Parts},
};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::ServerConfig;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tower::Service;

const DAY: i64 = 86400;
const VALID_DAYS: i64 = 825;
/// Before its end a certificate of ours is replaced, or somebody else's is warned about.
const RENEW_DAYS: i64 = 30;
const WARN_DAYS: i64 = 14;
const CHECK: Duration = Duration::from_secs(10);
/// Short, because whoever goes back to a self-signed certificate is locked out until it ends.
const HSTS: HeaderValue = HeaderValue::from_static("max-age=2592000");

pub mod acme;
#[cfg(test)]
mod tests;

// ---- How each request arrived ----

/// Whether the browser of this request uses HTTPS, with us or with a proxy in front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Secured(pub bool);

impl Secured {
    pub fn of(ext: &Extensions, h: &HeaderMap) -> Self {
        // Lying in the header only changes the cookie of whoever lies.
        ext.get().copied().unwrap_or_else(|| Self(h.get("x-forwarded-proto").is_some_and(|v| v == "https")))
    }

    /// The prefix makes browsers refuse a cookie that was not set over HTTPS by this same host.
    pub fn cookie(self) -> &'static str {
        if self.0 { "__Host-oxhive_session" } else { COOKIE }
    }

    pub fn set_cookie(self, token: &str, secs: u64) -> String {
        let secure = if self.0 { "; Secure" } else { "" };
        format!("{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={secs}{secure}", self.cookie())
    }
}

/// The two ends of the connection that a request came through. Not there if this server does not know them.
#[derive(Clone, Copy, Debug)]
pub struct Ends {
    pub here: SocketAddr,
    pub there: SocketAddr,
}

impl Ends {
    pub fn of(tcp: &TcpStream) -> Option<Self> {
        Some(Self { here: tcp.local_addr().ok()?, there: tcp.peer_addr().ok()? })
    }
}

impl<S: Sync> FromRequestParts<S> for Secured {
    type Rejection = Infallible;
    async fn from_request_parts(p: &mut Parts, _: &S) -> std::result::Result<Self, Infallible> {
        Ok(Self::of(&p.extensions, &p.headers))
    }
}

/// Passwords must not cross a network in the clear just because somebody changed the address.
pub fn check_plain(listen: SocketAddr, behind_proxy: bool) -> Result<()> {
    ensure!(
        listen.ip().is_loopback() || behind_proxy,
        "{listen} can be reached from other machines, and there passwords would travel unencrypted. \
         Use --https {listen} instead of --listen; or, if an HTTPS proxy in front is the only one that can reach it, add --plain-http-behind-proxy"
    );
    Ok(())
}

// ---- Certificates ----

pub struct Options {
    /// Certificate chain and key in PEM files; without them, a self-signed one is made.
    pub own: Option<(PathBuf, PathBuf)>,
    /// Where the self-signed one is stored.
    pub folder: PathBuf,
    /// Names and addresses it must include.
    pub names: Vec<String>,
    /// Who gives a better one. Until it does, the self-signed one is in use.
    pub authority: Option<acme::Authority>,
}

#[derive(Debug)]
struct Pair {
    key: Arc<CertifiedKey>,
    starts: i64,
    ends: i64,
    self_signed: bool,
    names: HashSet<String>,
    fingerprint: String,
    /// Of the files it came from.
    source: [u8; 32],
}

impl Pair {
    fn valid(&self, now: i64) -> bool {
        (self.starts..self.ends).contains(&now)
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}

fn parse(cert: &[u8], key: &[u8]) -> Result<Pair> {
    use x509_parser::prelude::*;
    let chain = CertificateDer::pem_slice_iter(cert).collect::<std::result::Result<Vec<_>, _>>().context("the certificate is not valid PEM")?;
    let leaf = chain.first().context("there is no certificate in its file")?.clone();
    let private = PrivateKeyDer::from_pem_slice(key).context("there is no usable private key in its file (it must be PEM, without a password)")?;
    let (_, x) = X509Certificate::from_der(&leaf).context("the certificate cannot be read")?;
    let mut names = HashSet::new();
    for n in x.subject_alternative_name().ok().flatten().into_iter().flat_map(|e| &e.value.general_names) {
        match n {
            GeneralName::DNSName(d) => names.insert(d.to_ascii_lowercase()),
            GeneralName::IPAddress(b) => names.insert(match **b {
                [a, b, c, d] => IpAddr::from([a, b, c, d]).to_string(),
                _ => <[u8; 16]>::try_from(*b).map(|b| IpAddr::from(b).to_string()).unwrap_or_default(),
            }),
            _ => false,
        };
    }
    let fingerprint = Sha256::digest(&leaf).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
    let (starts, ends) = (x.validity().not_before.timestamp(), x.validity().not_after.timestamp());
    let self_signed = x.issuer() == x.subject();
    let certified = CertifiedKey::from_der(chain, private, &provider()).context("the certificate and the key do not go together")?;
    Ok(Pair { key: Arc::new(certified), starts, ends, self_signed, names, fingerprint, source: source(cert, key) })
}

fn source(cert: &[u8], key: &[u8]) -> [u8; 32] {
    Sha256::new().chain_update((cert.len() as u64).to_be_bytes()).chain_update(cert).chain_update(key).finalize().into()
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))
}

/// Readable only by its owner from the moment it exists.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = o.open(&tmp).with_context(|| format!("could not write {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    Ok(std::fs::rename(&tmp, path)?)
}

#[cfg(unix)]
fn others_can_read(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o007 != 0)
}

#[cfg(windows)]
fn others_can_read(_: &Path) -> bool {
    false
}

#[derive(Debug)]
pub struct Certs {
    own: Option<(PathBuf, PathBuf)>,
    folder: PathBuf,
    names: Vec<String>,
    acme: Option<acme::Acme>,
    now: RwLock<Option<Arc<Pair>>>,
    /// The self-signed one, certificate and key, while it cannot be written.
    unsaved: Mutex<Option<(String, String)>>,
    /// Why HTTPS is not as it should.
    problem: Mutex<Option<String>>,
}

impl ResolvesServerCert for Certs {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if acme::is_check(&hello) {
            return self.acme.as_ref()?.proof(hello.server_name()?);
        }
        self.current().map(|p| p.key.clone())
    }
}

impl Certs {
    pub fn new(o: Options) -> Arc<Self> {
        let names = o.names.iter().map(|n| n.to_ascii_lowercase()).collect();
        let acme = o.authority.map(|a| acme::Acme::new(a, o.folder.join("acme")));
        Arc::new(Self { own: o.own, folder: o.folder, names, acme, now: Default::default(), unsaved: Default::default(), problem: Default::default() })
    }

    fn current(&self) -> Option<Arc<Pair>> {
        self.now.read().unwrap().clone()
    }

    /// Looks at the files again. True if there is a new pair in use; if it fails, the one there
    /// was stays.
    fn refresh(&self, now: i64) -> Result<bool> {
        let old = self.current();
        let new = match &self.own {
            None => match self.acme.as_ref().and_then(|a| a.pair(now)) {
                Some(p) => p,
                None => self.own_making(now)?,
            },
            Some((cert, key)) => {
                let (c, k) = (read(cert)?, read(key)?);
                if old.as_ref().is_some_and(|o| o.source == source(&c, &k)) {
                    return Ok(false);
                }
                let new = parse(&c, &k)?;
                if !new.valid(now) && old.as_ref().is_some_and(|o| o.valid(now)) {
                    bail!("the new certificate {}", if new.ends <= now { "has already expired" } else { "is not valid yet" });
                }
                if others_can_read(key) {
                    eprintln!("Warning: any user of this machine can read the key {}", key.display());
                }
                new
            }
        };
        if old.is_some_and(|o| o.source == new.source) {
            return Ok(false);
        }
        *self.now.write().unwrap() = Some(Arc::new(new));
        Ok(true)
    }

    /// The self-signed pair, made again if it is about to expire or lacks a name.
    fn own_making(&self, now: i64) -> Result<Pair> {
        let (cert, key) = (self.folder.join("cert.pem"), self.folder.join("key.pem"));
        let good = |p: &Pair| p.starts <= now && p.ends - now > RENEW_DAYS * DAY && self.names.iter().all(|n| p.names.contains(n));
        match (std::fs::read(&cert), std::fs::read(&key)) {
            (Ok(c), Ok(k)) => match parse(&c, &k) {
                Ok(p) if good(&p) => return Ok(p),
                Ok(_) => {}
                Err(e) => eprintln!("Warning: the self-signed certificate is damaged ({e:#}); making another one"),
            },
            (c, k) => {
                if let Some(e) = [c.err(), k.err()].into_iter().flatten().find(|e| e.kind() != ErrorKind::NotFound) {
                    return Err(e).context("cannot read the self-signed certificate");
                }
            }
        }
        let save = |c: &str, k: &str| -> Result<()> {
            std::fs::create_dir_all(&self.folder)?;
            // Halfway through this they do not match, and they are made again.
            write_private(&key, k.as_bytes())?;
            write_atomic(&cert, c.as_bytes())
        };
        // The one that is in use and could not be written: another one would have another fingerprint.
        let mut unsaved = self.unsaved.lock().unwrap();
        if let Some((c, k)) = &*unsaved {
            let p = parse(c.as_bytes(), k.as_bytes())?;
            if good(&p) {
                if save(c, k).is_ok() {
                    println!("The self-signed certificate is written");
                    *unsaved = None;
                }
                return Ok(p);
            }
        }
        let mut names: Vec<String> = ["localhost", "127.0.0.1", "::1"].map(String::from).into();
        names.extend(sysinfo::System::host_name().map(|n| n.to_ascii_lowercase()).filter(|n| check_name(n).is_ok()));
        names.extend(self.names.iter().cloned());
        names.sort();
        names.dedup();
        let mut p = CertificateParams::new(names)?;
        p.distinguished_name = Default::default();
        p.distinguished_name.push(DnType::CommonName, "Oxhive");
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // A day earlier, for clients whose clock is a little behind.
        p.not_before = time::OffsetDateTime::from_unix_timestamp(now - DAY)?;
        p.not_after = time::OffsetDateTime::from_unix_timestamp(now + VALID_DAYS * DAY)?;
        let k = KeyPair::generate()?;
        let (c, k) = (p.self_signed(&k)?.pem(), k.serialize_pem());
        *unsaved = save(&c, &k).err().map(|e| {
            eprintln!("Warning: the self-signed certificate could not be written, and a restart before it is would change it: {e:#}");
            (c.clone(), k.clone())
        });
        parse(c.as_bytes(), k.as_bytes())
    }

    fn describe(&self) -> String {
        let Some(p) = self.current() else { return "no certificate".into() };
        let kind = if p.self_signed { "self-signed certificate; the browser will warn, so check that it shows this fingerprint" } else { "certificate" };
        format!("{kind}\n  SHA-256 {}", p.fingerprint)
    }

    /// For the page of the certificate.
    pub fn view(&self, clock: i64) -> Value {
        let p = self.current();
        let certificate = p.as_ref().map(|p| {
            let mut names: Vec<_> = p.names.iter().collect();
            names.sort();
            json!({ "names": names, "starts": p.starts, "ends": p.ends, "self_signed": p.self_signed, "fingerprint": p.fingerprint })
        });
        let by = if self.own.is_some() { "files" } else if p.as_ref().is_some_and(|p| !p.self_signed) { "authority" } else { "self" };
        json!({ "by": by, "certificate": certificate, "problem": *self.problem.lock().unwrap(), "authority": self.acme.as_ref().map(|a| a.view(p.as_deref(), clock)) })
    }

    /// See `acme::ask_now`.
    pub fn ask_now(self: Arc<Self>, clock: i64) -> crate::error::Result<impl Future<Output = crate::error::Result<()>> + Send + 'static> {
        acme::ask_now(self, clock)
    }

    /// For the alerts.
    pub(crate) fn notices(&self, clock: i64) -> Vec<Value> {
        let Some(p) = self.current().filter(|p| about_to_end(p.starts, p.ends, clock)) else { return vec![] };
        let over = p.ends <= clock;
        let title = if over { "The certificate of the page has expired".into() } else { format!("The certificate of the page ends in {} days", (p.ends - clock) / DAY) };
        let who = if self.own.is_some() {
            "It is the one of the files that this node was given, and only you can renew it: put the new one in the same files, and it is taken without a restart."
        } else if p.self_signed {
            "This node makes it again by itself, and it could not."
        } else {
            "This node asks its authority for another one by itself, and it has not got it: the page of the certificate says why."
        };
        let why = self.problem.lock().unwrap().as_ref().map(|w| format!(" The last time: {w}.")).unwrap_or_default();
        let detail = format!("With one that expired browsers refuse to open the page. {who}{why}");
        vec![json!({ "subject": "web", "title": title, "detail": detail, "critical": over })]
    }

    fn trouble(&self, text: Option<&str>) {
        *self.problem.lock().unwrap() = text.map(String::from);
    }

    /// Follows the files for as long as the server runs.
    async fn watch(self: Arc<Self>) {
        let (mut failed, mut said, mut warned) = (None, None, 0);
        loop {
            let clock = now() as i64;
            if let Some(p) = self.current().filter(|p| about_to_end(p.starts, p.ends, clock) && clock - warned >= DAY) {
                warned = clock;
                let left = (p.ends - clock) / DAY;
                eprintln!("Warning: the HTTPS certificate {}", if p.ends <= clock { "has expired".into() } else { format!("expires in {left} days") });
            }
            tokio::time::sleep(CHECK).await;
            match self.reload().await {
                Ok(new) => {
                    if new {
                        warned = 0;
                        println!("New HTTPS {}", self.describe());
                    }
                    self.trouble(None);
                    (failed, said) = (None, None);
                }
                Err(e) => {
                    // The second time, because the files may have been caught halfway through a change.
                    let e = Some(format!("{e:#}"));
                    if e == failed && e != said {
                        eprintln!("Warning: the HTTPS certificate was not changed: {}. The previous one is still in use", e.as_deref().unwrap_or_default());
                        self.trouble(e.as_deref());
                        said = e.clone();
                    }
                    failed = e;
                }
            }
        }
    }

    async fn reload(self: &Arc<Self>) -> Result<bool> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.refresh(now() as i64)).await?
    }
}

/// Some are only for a few days.
fn about_to_end(starts: i64, ends: i64, clock: i64) -> bool {
    ends - clock < (WARN_DAYS * DAY).min((ends - starts) / 4)
}

/// A DNS name or an address, for the certificate.
pub fn check_name(n: &str) -> std::result::Result<String, String> {
    let dns = !n.is_empty() && n.len() <= 253 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._*".contains(&b));
    if dns || n.parse::<IpAddr>().is_ok() { Ok(n.into()) } else { Err("it must be a host name or an IP address".into()) }
}

// ---- Server ----

/// Nobody can use up what the others need: each address has its share.
#[derive(Clone, Copy)]
struct Limits {
    /// Until the encryption is agreed, or an answer to a request without it.
    handshake: Duration,
    /// For the headers of each request, and between one and the next.
    idle: Duration,
    /// Connections still agreeing: for each address and in total.
    pending: (usize, usize),
    open: (usize, usize),
}

const LIMITS: Limits = Limits { handshake: Duration::from_secs(10), idle: Duration::from_secs(75), pending: (16, 256), open: (128, 1024) };
/// For what is under way when the server closes.
const CLOSING: Duration = Duration::from_secs(10);
const MAX_PLAIN_HEAD: usize = 8 << 10;

#[derive(Default)]
struct Slots(Mutex<HashMap<IpAddr, usize>>);

struct Slot(Arc<Slots>, IpAddr);

impl Slots {
    fn take(self: &Arc<Self>, ip: IpAddr, (each, total): (usize, usize)) -> Option<Slot> {
        let ip = crate::auth::home(ip);
        let mut used = self.0.lock().unwrap();
        if used.values().sum::<usize>() >= total || used.get(&ip).is_some_and(|n| *n >= each) {
            return None;
        }
        *used.entry(ip).or_default() += 1;
        Some(Slot(self.clone(), ip))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut used = self.0.0.lock().unwrap();
        if let Some(n) = used.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                used.remove(&self.1);
            }
        }
    }
}

/// What both ports have in common, with and without TLS.
struct Door {
    app: Router,
    limits: Limits,
    open: Arc<Slots>,
    proxies: Proxies,
}

impl Door {
    fn new(app: Router, limits: Limits, proxies: Proxies) -> Self {
        Self { app, limits, open: Default::default(), proxies }
    }

    /// Everybody who comes through a proxy has its address, so what one address may have is not for it.
    fn enter(&self, ip: IpAddr, shared: bool) -> Option<Slot> {
        let (each, total) = self.limits.open;
        self.open.take(ip, (if shared || self.proxies.has(ip) { total } else { each }, total))
    }

    /// The requests of one connection, until it closes or the server does.
    async fn serve<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(&self, stream: T, peer: SocketAddr, ends: Option<Ends>, secured: Option<Secured>, certs: Option<Arc<Certs>>, mut stop: watch::Receiver<bool>) {
        let service = service_fn(|req: hyper::Request<Incoming>| {
            let (certs, mut app) = (certs.clone(), self.app.clone());
            let from = self.proxies.client(peer, req.headers());
            async move {
                let local = req.headers().get(header::HOST).is_some_and(|h| h.as_bytes().starts_with(b"localhost"));
                let mut req = req.map(Body::new);
                req.extensions_mut().insert(ConnectInfo(from));
                if let Some(s) = secured {
                    req.extensions_mut().insert(s);
                }
                if let Some(e) = ends {
                    req.extensions_mut().insert(e);
                }
                let mut res = app.call(req).await?;
                // It covers every port of the name, so not for one shared with other programs, nor
                // with a certificate that may have to be accepted by hand.
                if !local && certs.is_some_and(|c| c.current().is_some_and(|c| !c.self_signed)) {
                    res.headers_mut().insert(header::STRICT_TRANSPORT_SECURITY, HSTS);
                }
                Ok::<_, Infallible>(res)
            }
        });
        let conn = http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(self.limits.idle).serve_connection(TokioIo::new(stream), service).with_upgrades();
        let mut conn = std::pin::pin!(conn);
        tokio::select! {
            _ = conn.as_mut() => return,
            _ = async { drop(stop.wait_for(|s| *s).await) } => conn.as_mut().graceful_shutdown(),
        }
        let _ = conn.await;
    }
}

/// Each connection that arrives, until told to stop; then those that are left have a little time.
async fn accept<F: Future<Output = ()> + Send + 'static>(listener: TcpListener, mut stop: watch::Receiver<bool>, mut take: impl FnMut(TcpStream, SocketAddr) -> Option<F>) {
    let mut tasks = JoinSet::new();
    loop {
        let next = tokio::select! {
            _ = async { drop(stop.wait_for(|s| *s).await) } => break,
            Some(_) = tasks.join_next() => continue,
            r = listener.accept() => r,
        };
        let Ok((tcp, peer)) = next else {
            // Out of file descriptors, for example.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if let Some(work) = take(tcp, peer) {
            tasks.spawn(work);
        }
    }
    drop(listener);
    let _ = tokio::time::timeout(CLOSING, async { while tasks.join_next().await.is_some() {} }).await;
}

struct Server {
    certs: Arc<Certs>,
    tls: TlsAcceptor,
    pending: Arc<Slots>,
    door: Door,
}

impl Server {
    fn new(certs: Arc<Certs>, door: Door) -> Result<Arc<Self>> {
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_cert_resolver(certs.clone());
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        config.alpn_protocols.extend(certs.acme.as_ref().map(|_| acme::CHECK.to_vec()));
        Ok(Arc::new(Self { certs, tls: Arc::new(config).into(), pending: Default::default(), door }))
    }

    /// Never waits for a client: whoever exceeds its share is hung up on.
    async fn run(self: Arc<Self>, listener: TcpListener, stop: watch::Receiver<bool>) {
        let end = stop.clone();
        accept(listener, stop, |tcp, peer| {
            let (l, ip) = (self.door.limits, peer.ip());
            let each = if self.door.proxies.has(ip) { l.pending.1 } else { l.pending.0 };
            let (open, pending) = (self.door.enter(ip, false)?, self.pending.take(ip, (each, l.pending.1))?);
            Some(self.clone().connection(tcp, peer, open, pending, end.clone()))
        })
        .await;
    }

    async fn connection(self: Arc<Self>, mut tcp: TcpStream, peer: SocketAddr, _open: Slot, pending: Slot, stop: watch::Receiver<bool>) {
        let hello = async {
            // The first byte of TLS is never a letter, and the first one of HTTP always is.
            let mut first = [0];
            tcp.peek(&mut first).await?;
            if first[0].is_ascii_alphabetic() {
                answer_plain(&mut tcp).await?;
                return Ok(None);
            }
            self.tls.accept(tcp).await.map(Some)
        };
        let hello = tokio::time::timeout(self.door.limits.handshake, hello).await;
        drop(pending);
        let Ok(Ok(Some(mut stream))) = hello else { return };
        if stream.get_ref().1.alpn_protocol() == Some(acme::CHECK) {
            // The authority has already seen what it came for, and nothing else is served like this.
            let _ = tokio::time::timeout(self.door.limits.handshake, stream.shutdown()).await;
            return;
        }
        let ends = Ends::of(stream.get_ref().0);
        self.door.serve(stream, peer, ends, Some(Secured(true)), Some(self.certs.clone()), stop).await;
    }
}

/// Somebody wrote `http://` or nothing at all. A reading is sent to the right place; anything
/// else has already travelled in the clear, and repeating it would hide that.
async fn answer_plain(tcp: &mut TcpStream) -> std::io::Result<()> {
    let (mut head, mut buf) = (vec![], [0; 1024]);
    while head.len() < MAX_PLAIN_HEAD && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = tcp.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let (status, extra) = match https_url(&head) {
        Some(url) => ("307 Temporary Redirect", format!("Location: {url}\r\n")),
        None => ("400 Bad Request", String::new()),
    };
    let text = "This port only speaks HTTPS: use an address that starts with https://\n";
    let reply = format!("HTTP/1.1 {status}\r\n{extra}Content-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
    tcp.write_all(reply.as_bytes()).await?;
    tcp.shutdown().await?;
    // Closing with something unread would make the client lose the answer.
    while tcp.read(&mut buf).await? > 0 {}
    Ok(())
}

fn https_url(head: &str) -> Option<String> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?, first.next()?);
    let host = lines.filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("host"))?.1.trim();
    let good = matches!(method, "GET" | "HEAD")
        && path.starts_with('/')
        && path.bytes().all(|b| b.is_ascii_graphic())
        && !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b));
    good.then(|| format!("https://{host}{path}"))
}

/// Keeps trying until it works, and says it only when the reason changes.
async fn insist<T, F: Future<Output = Result<T>>>(certs: &Certs, mut f: impl FnMut() -> F) -> T {
    let mut said = String::new();
    loop {
        match f().await {
            Ok(v) => {
                certs.trouble(None);
                return v;
            }
            Err(e) => {
                let e = format!("{e:#}");
                if e != said {
                    certs.trouble(Some(&e));
                    eprintln!("Warning: HTTPS is not available yet: {e}. Trying again every {} seconds; everything else works", CHECK.as_secs());
                    said = e;
                }
            }
        }
        tokio::time::sleep(CHECK).await;
    }
}

/// The port without TLS, for this machine or for the proxy in front, with the same limits as the other one. What
/// arrives there shares an address, so one address may have all the connections that there are.
pub async fn serve_plain(listener: TcpListener, app: Router, proxies: Proxies, secured: Option<Secured>, stop: watch::Receiver<bool>) {
    plain(listener, Arc::new(Door::new(app, LIMITS, proxies)), secured, stop).await;
}

async fn plain(listener: TcpListener, door: Arc<Door>, secured: Option<Secured>, stop: watch::Receiver<bool>) {
    let end = stop.clone();
    accept(listener, stop, |tcp, peer| {
        let (slot, door, end) = (door.enter(peer.ip(), true)?, door.clone(), end.clone());
        Some(async move {
            let _slot = slot;
            let ends = Ends::of(&tcp);
            door.serve(tcp, peer, ends, secured, None, end).await;
        })
    })
    .await;
}

/// Serves `app` until told to stop.
pub async fn serve(listen: SocketAddr, certs: Arc<Certs>, app: Router, proxies: Proxies, mut stop: watch::Receiver<bool>) -> Result<()> {
    let server = Server::new(certs.clone(), Door::new(app, LIMITS, proxies))?;
    let ready = async {
        insist(&certs, || certs.reload()).await;
        insist(&certs, async || Ok(TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?)).await
    };
    let listener = tokio::select! {
        l = ready => l,
        _ = async { drop(stop.wait_for(|s| *s).await) } => return Ok(()),
    };
    println!("Oxhive at https://{}  {}", listener.local_addr()?, certs.describe());
    let (watch, asking) = (tokio::spawn(certs.clone().watch()), tokio::spawn(acme::follow(certs)));
    server.run(listener, stop).await;
    watch.abort();
    asking.abort();
    Ok(())
}
