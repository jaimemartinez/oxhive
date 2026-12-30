//! The connection with another platform. The password is not sent until its certificate is good, or
//! until a person has said that its fingerprint is the right one, and then it is only that one.

use crate::downloads::is_self;
use crate::oidc::fetch::{AbortOnDrop, Reach, certificate, dial, reach};
use anyhow::{Context, Result, anyhow, ensure};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, Method, Request, StatusCode, header};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::Serialize;
use sha2::Digest;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_rustls::TlsConnector;
use url::Url;

const PATIENCE: Duration = Duration::from_secs(60);

/// Of a certificate that this server does not trust by itself.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Seen {
    pub sha256: String,
    /// Older ones only show this in their own screen.
    pub sha1: String,
}

impl Seen {
    fn of(cert: &[u8]) -> Self {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
        Self { sha256: hex(&sha2::Sha256::digest(cert)), sha1: hex(&sha1::Sha1::digest(cert)) }
    }
}

/// `AB:CD`, `abcd` or `AB CD`.
fn bare(fingerprint: &str) -> String {
    fingerprint.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_ascii_lowercase()
}

/// Which certificate is good besides those of the authorities that this node trusts.
#[derive(Clone, Debug, PartialEq)]
pub enum Trust {
    Authorities,
    /// Only this one, whatever the authorities say.
    Only(String),
    /// Said by the platform itself, already connected, about another of its servers.
    Told(String),
}

#[derive(Debug)]
struct Judge {
    usual: Arc<WebPkiServerVerifier>,
    trust: Trust,
    seen: Mutex<Option<Seen>>,
}

impl ServerCertVerifier for Judge {
    fn verify_server_cert(&self, cert: &CertificateDer, more: &[CertificateDer], name: &ServerName, ocsp: &[u8], now: UnixTime) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let seen = Seen::of(cert);
        let known = match &self.trust {
            Trust::Only(f) => {
                let good = !f.is_empty() && bare(&seen.sha256) == *f;
                *self.seen.lock().unwrap() = Some(seen);
                return if good { Ok(ServerCertVerified::assertion()) } else { Err(rustls::CertificateError::ApplicationVerificationFailure.into()) };
            }
            Trust::Told(f) => !f.is_empty() && [bare(&seen.sha1), bare(&seen.sha256)].contains(f),
            Trust::Authorities => false,
        };
        *self.seen.lock().unwrap() = Some(seen);
        if known { Ok(ServerCertVerified::assertion()) } else { self.usual.verify_server_cert(cert, more, name, ocsp, now) }
    }
    // That whoever answers has the key of the certificate is checked always.
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls12_signature(m, c, d)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls13_signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

/// Why it could not be connected to.
#[derive(Debug)]
pub enum Shut {
    /// Nothing has been sent. A person can look at the fingerprint there.
    Unknown(Seen, String),
    /// It is not the one that was accepted.
    Changed(Seen, anyhow::Error),
    Other(anyhow::Error),
}

pub struct Door {
    pub host: String,
    pub port: u16,
    good: Vec<(SocketAddr, Reach)>,
    judge: Arc<Judge>,
    tls: TlsConnector,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

/// An answer that has not been read yet.
pub struct Stream {
    host: String,
    pub status: StatusCode,
    pub headers: HeaderMap,
    body: std::pin::Pin<Box<dyn futures_util::Stream<Item = std::result::Result<Bytes, axum::Error>> + Send>>,
    _open: (hyper::client::conn::http1::SendRequest<Body>, AbortOnDrop<std::result::Result<(), hyper::Error>>),
}

impl Stream {
    /// The next piece, or nothing at the end. A cut is an error and not an end.
    pub async fn next(&mut self) -> Result<Option<Bytes>> {
        match tokio::time::timeout(PATIENCE, self.body.next()).await {
            Ok(Some(b)) => Ok(Some(b.map_err(|_| anyhow!("{} cut the connection", self.host))?)),
            Ok(None) => Ok(None),
            Err(_) => Err(anyhow!("{} stopped sending", self.host)),
        }
    }
}

/// A connection that is used for one question after another.
pub struct Line {
    host: String,
    authority: String,
    sender: hyper::client::conn::http1::SendRequest<Body>,
    _open: AbortOnDrop<std::result::Result<(), hyper::Error>>,
}

impl Line {
    /// The whole answer, of `most` bytes at most. If this fails the connection is no use for anything else. `silent`: how long to wait
    /// for the next byte.
    pub async fn get(&mut self, target: &str, headers: &[(HeaderName, String)], most: usize, silent: Duration) -> Result<(StatusCode, HeaderMap, Vec<u8>)> {
        let r = request(Method::GET, target, &self.authority, headers, String::new())?;
        let late = || anyhow!("{} does not answer", self.host);
        let work = async {
            self.sender.ready().await?;
            self.sender.send_request(r).await
        };
        let res = tokio::time::timeout(silent, work).await.map_err(|_| late())?.map_err(|e| odd(&self.host, &e))?;
        let (parts, body) = res.into_parts();
        let (mut body, mut out) = (Body::new(body).into_data_stream(), vec![]);
        while let Some(b) = tokio::time::timeout(silent, body.next()).await.map_err(|_| late())? {
            let b = b.map_err(|_| anyhow!("{} cut the connection", self.host))?;
            ensure!(out.len() + b.len() <= most, "{} answers with too much", self.host);
            out.extend_from_slice(&b);
        }
        Ok((parts.status, parts.headers, out))
    }
}

fn odd(host: &str, e: &hyper::Error) -> anyhow::Error {
    if e.is_parse() { anyhow!("{host} does not answer like a web server") } else { anyhow!("{host} cut the connection") }
}

fn request(method: Method, target: &str, authority: &str, headers: &[(HeaderName, String)], body: String) -> Result<Request<Body>> {
    let mut r = Request::builder().method(method).uri(target).header(header::HOST, authority).header(header::USER_AGENT, "oxhive").header(header::ACCEPT_ENCODING, "identity");
    for (k, v) in headers {
        r = r.header(k, v);
    }
    r.body(Body::from(body)).context("that cannot be asked")
}

/// `host`, `host:port` or the address that the browser shows.
pub fn parse_address(text: &str, usual: u16) -> Result<(String, u16)> {
    let text = text.trim();
    let bare = text.strip_prefix("https://").unwrap_or(text);
    ensure!(!text.is_empty() && text.len() <= 300 && !bare.contains("://"), "write its name or its address, as in pve.example.com");
    let bare = bare.split('/').next().unwrap_or_default();
    ensure!(!bare.contains(['@', '?', '#', '\\']), "write only its name or its address, without a user");
    let url = Url::parse(&format!("https://{bare}")).map_err(|_| anyhow!("that is not a name or an address"))?;
    let host = url.host_str().unwrap_or_default().to_string();
    // An address leaves out the port of HTTPS, although it was written.
    let port = url.port().unwrap_or(if bare.ends_with(":443") { 443 } else { usual });
    ensure!(!host.is_empty() && port > 0, "that is not a name or an address");
    Ok((host, port))
}

/// Why a certificate is not trusted, without the advice for other places nor words of the library.
fn plain(why: &str) -> String {
    match why.split_once(" cannot be used: ") {
        Some((of, _)) => format!("{of} is not signed by an authority that this server knows"),
        None => why.split(". If it is").next().unwrap_or_default().into(),
    }
}

impl Door {
    /// Without connecting yet. `here`: the tests have it in this computer.
    pub async fn new(host: &str, port: u16, trust: Trust, here: bool) -> Result<Self> {
        let trust = match trust {
            Trust::Only(f) => Trust::Only(bare(&f)),
            Trust::Told(f) => Trust::Told(bare(&f)),
            t => t,
        };
        let name = host.trim_start_matches('[').trim_end_matches(']');
        let found: Vec<_> = tokio::net::lookup_host((name, port)).await.map_err(|_| anyhow!("the name {host} does not exist, or cannot be looked up from this node"))?.collect();
        // Neither this node nor where clouds keep their credentials.
        let good: Vec<_> = found.into_iter().filter_map(|a| Some((a, reach(a.ip())?))).filter(|(a, r)| here || *r != Reach::Loopback && !is_self(a.ip())).collect();
        ensure!(!good.is_empty(), "{host} is this same node, or an address that no platform has");
        let (judge, config) = tokio::task::spawn_blocking(move || {
            let mut roots = RootCertStore::empty();
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            let provider = Arc::new(aws_lc_rs::default_provider());
            let usual = match roots.is_empty() {
                // Without any authority only a fingerprint is good, but it has to be possible to look at it.
                true => {
                    let own = rcgen::generate_simple_self_signed(vec!["nobody.invalid".into()])?;
                    roots.add(own.cert.der().clone())?;
                    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?
                }
                false => WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?,
            };
            let judge = Arc::new(Judge { usual, trust, seen: Default::default() });
            let mut config = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?
                .dangerous().with_custom_certificate_verifier(judge.clone()).with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            anyhow::Ok((judge, config))
        }).await??;
        Ok(Self { host: host.into(), port, good, judge, tls: Arc::new(config).into() })
    }

    /// Connects and hangs up: only to know whether its certificate is good.
    pub async fn knock(&self) -> std::result::Result<(), Shut> {
        self.open().await.map(drop)
    }

    async fn open(&self) -> std::result::Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, Shut> {
        let (tcp, _) = dial(&self.host, self.port, self.good.clone()).await.map_err(Shut::Other)?;
        let bare = self.host.trim_start_matches('[').trim_end_matches(']').to_string();
        let name = ServerName::try_from(bare).map_err(|_| Shut::Other(anyhow!("{} cannot have a certificate", self.host)))?;
        *self.judge.seen.lock().unwrap() = None;
        let tls = tokio::time::timeout(PATIENCE, self.tls.connect(name, tcp)).await.map_err(|_| Shut::Other(anyhow!("{} does not answer", self.host)))?;
        tls.map_err(|e| {
            let judged = matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(rustls::Error::InvalidCertificate(_)));
            let seen = self.judge.seen.lock().unwrap().clone();
            match (seen, &self.judge.trust) {
                (Some(seen), Trust::Only(_)) if judged => Shut::Changed(seen, anyhow!("the certificate of {} is not the one whose fingerprint was accepted: it was changed, or somebody is in the middle. Nothing was sent", self.host)),
                (Some(seen), _) if judged => Shut::Unknown(seen, plain(&certificate(&self.host, &e))),
                _ if matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(rustls::Error::InvalidMessage(_))) => Shut::Other(anyhow!("what answers at {} does not speak HTTPS on that port: look at the address and its port", self.host)),
                _ => Shut::Other(anyhow!("{} does not agree on the encryption: {e}", self.host)),
            }
        })
    }

    /// With its certificate already good.
    pub async fn line(&self) -> Result<Line> {
        let tls = self.open().await.map_err(|e| match e {
            Shut::Unknown(_, why) => anyhow!(why),
            Shut::Changed(_, e) | Shut::Other(e) => e,
        })?;
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await.map_err(|e| odd(&self.host, &e))?;
        Ok(Line { host: self.host.clone(), authority: format!("{}:{}", self.host, self.port), sender, _open: AbortOnDrop(tokio::spawn(connection)) })
    }

    pub async fn send(&self, method: Method, target: &str, headers: &[(HeaderName, String)], body: String) -> Result<Stream> {
        let work = async {
            let Line { host, authority, mut sender, _open } = self.line().await?;
            let r = request(method, target, &authority, headers, body)?;
            let res = sender.send_request(r).await.map_err(|e| odd(&host, &e))?;
            let (parts, body) = res.into_parts();
            anyhow::Ok(Stream { host, status: parts.status, headers: parts.headers, body: Box::pin(Body::new(body).into_data_stream()), _open: (sender, _open) })
        };
        tokio::time::timeout(PATIENCE, work).await.map_err(|_| anyhow!("{} does not answer", self.host))?
    }

    /// Whole, but never more than `most` bytes.
    pub async fn ask(&self, method: Method, target: &str, headers: &[(HeaderName, String)], body: String, most: usize) -> Result<Reply> {
        let mut s = self.send(method, target, headers, body).await?;
        let mut out = vec![];
        while let Some(b) = s.next().await? {
            ensure!(out.len() + b.len() <= most, "{} answers with too much", self.host);
            out.extend_from_slice(&b);
        }
        Ok(Reply { status: s.status, headers: s.headers, body: out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_it_is_not_trusted() {
        assert_eq!(plain("the certificate of pve.example.com cannot be used: Other(OtherError(CaUsedAsEndEntity))"), "the certificate of pve.example.com is not signed by an authority that this server knows");
        assert_eq!(plain("the certificate of pve.example.com comes from an authority this server does not know. If it is that of your company, add its certificate"), "the certificate of pve.example.com comes from an authority this server does not know");
        assert_eq!(plain("the certificate of pve.example.com has expired, or the clock of this server is ahead"), "the certificate of pve.example.com has expired, or the clock of this server is ahead");
    }

    #[tokio::test]
    async fn what_does_not_speak_https_is_said() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let web = tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let _ = c.read(&mut [0; 1024]).await;
            let _ = c.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n").await;
            let _ = c.read(&mut [0; 1024]).await;
        });
        let door = Door::new("127.0.0.1", port, Trust::Authorities, true).await.unwrap();
        let Err(Shut::Other(e)) = door.open().await else { panic!("it was taken for a platform") };
        assert!(e.to_string().contains("does not speak HTTPS"), "{e}");
        web.abort();
    }

    #[test]
    fn addresses() {
        for (text, host, port) in [
            ("pve.example.com", "pve.example.com", 8006), (" https://pve.example.com:8006/#v1 ", "pve.example.com", 8006), ("pve.example.com:443", "pve.example.com", 443),
            ("198.51.100.7:9000", "198.51.100.7", 9000), ("[2001:db8::1]:8006", "[2001:db8::1]", 8006), ("2001:db8::1", "", 0), ("PVE", "pve", 8006),
            ("http://pve.example.com", "", 0), ("root@pve.example.com", "", 0), ("", "", 0), ("a b", "", 0), ("pve:0", "", 0), ("https://", "", 0),
        ] {
            match parse_address(text, 8006) {
                Ok(got) => assert_eq!(got, (host.to_string(), port), "{text}"),
                Err(e) => assert!(host.is_empty(), "{text}: {e}"),
            }
        }
    }
}
