//! Asking a server for a file. Where it may lead us is decided here, for each address and each redirect.
//!
//! What this server can reach is more than what whoever asks can: its own services, the network where
//! the nodes are, the credentials that clouds serve at a fixed address. So only public addresses are
//! asked, and the places inside that an administrator of everything wrote down one by one. Never this
//! very server, by whatever address. The connection is made to the address that was looked at, so a
//! name that changes in between gains nothing.

use super::Fail::{self, Again, Final};
use crate::oidc::fetch::{AbortOnDrop, Reach, certificate, dial, reach, trust};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::collections::BTreeSet;
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio_rustls::TlsConnector;
use url::Url;

const HOPS: usize = 6;
const PATIENCE: Duration = Duration::from_secs(30);

/// `host:port`, as a place inside is written down.
pub fn place(url: &Url) -> String {
    format!("{}:{}", url.host_str().unwrap_or_default().to_ascii_lowercase(), url.port_or_known_default().unwrap_or(0))
}

pub fn check_url(text: &str) -> Result<Url, String> {
    if text.len() > 2000 {
        return Err("The address is too long".into());
    }
    let url = Url::parse(text.trim()).map_err(|_| "That is not an address: it must start with https://")?;
    if !matches!(url.scheme(), "https" | "http") || url.host_str().unwrap_or_default().is_empty() {
        return Err("The address must start with https:// or http://".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("The address must not have a user or a password in it: it would be kept and shown".into());
    }
    Ok(url)
}

/// Many servers that are asked with encryption send to an address without it, though they answer the same one with it.
/// Fedora does so with the drivers for Windows.
pub fn encrypted(from: &Url, to: &Url) -> Option<Url> {
    if from.scheme() != "https" || to.scheme() != "http" || to.port().is_some() {
        return None;
    }
    let mut url = to.clone();
    url.set_scheme("https").ok()?;
    Some(url)
}

/// Whether it is an address of this computer, whatever its kind. Nothing is sent: the system only says
/// from which address it would go out, and it goes out to itself from the same one.
pub fn is_self(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    let any: IpAddr = if ip.is_ipv4() { [0, 0, 0, 0].into() } else { [0u16; 8].into() };
    let from = UdpSocket::bind((any, 0)).and_then(|s| s.connect((ip, 9)).and_then(|()| s.local_addr()));
    from.is_ok_and(|a| a.ip().to_canonical() == ip)
}

/// What may be asked now.
#[derive(Clone, Default)]
pub struct Limits {
    pub inside: BTreeSet<String>,
    /// Without encryption anybody on the way can change the file: only if its sum came by another way.
    pub plain: bool,
    /// The tests have their servers in this computer.
    #[cfg(test)]
    pub here: bool,
    /// Of those, only this one.
    #[cfg(test)]
    pub only: Option<String>,
}

impl Limits {
    fn here(&self, _place: &str) -> bool {
        #[cfg(test)]
        return self.here && self.only.as_ref().is_none_or(|p| p == _place);
        #[cfg(not(test))]
        false
    }
}

/// An answer whose body has not been read yet.
pub struct Answer {
    pub url: Url,
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// The end of the body can be told from a cut.
    pub framed: bool,
    pub body: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, axum::Error>> + Send>>,
    /// Both live as long as the body is being read.
    _open: (hyper::client::conn::http1::SendRequest<Body>, AbortOnDrop<Result<(), hyper::Error>>),
}

impl Answer {
    pub fn header(&self, name: header::HeaderName) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The next piece, or nothing at the end.
    pub async fn next(&mut self) -> Result<Option<Bytes>, Fail> {
        let host = self.url.host_str().unwrap_or_default();
        match tokio::time::timeout(PATIENCE, self.body.next()).await {
            Ok(Some(Ok(b))) => Ok(Some(b)),
            Ok(None) => Ok(None),
            Ok(Some(Err(_))) => Err(Again(format!("{host} cut the connection"))),
            Err(_) => Err(Again(format!("{host} stopped sending"))),
        }
    }

    /// Its beginning, of up to that many bytes.
    pub async fn start(&mut self, max: usize) -> Result<Vec<u8>, Fail> {
        let mut out = vec![];
        while out.len() < max {
            let Some(b) = self.next().await? else { break };
            out.extend_from_slice(&b[..b.len().min(max - out.len())]);
        }
        Ok(out)
    }
}

pub struct Client {
    tls: TlsConnector,
}

impl Client {
    /// It reads the store of the system: call it where it may block.
    pub fn new() -> anyhow::Result<Self> {
        let mut config = trust("")?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self { tls: Arc::new(config).into() })
    }

    /// Follows the redirects, each one with the same rules as the first address.
    pub async fn get(&self, url: &Url, limits: &Limits, headers: &[(header::HeaderName, String)]) -> Result<Answer, Fail> {
        let mut url = url.clone();
        // What the server said, if it is being asked with encryption without having said so.
        let mut said: Option<Url> = None;
        for _ in 0..HOPS {
            let work = self.once(&url, limits, headers);
            let a = match tokio::time::timeout(PATIENCE, work).await.unwrap_or_else(|_| Err(Again(format!("{} does not answer", url.host_str().unwrap_or_default())))) {
                Ok(a) => a,
                Err(e) => match said.take() {
                    Some(to) => {
                        url = to;
                        continue;
                    }
                    None => return Err(e),
                },
            };
            if !matches!(a.status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(a);
            }
            let to = a.header(header::LOCATION).and_then(|l| url.join(l).ok()).ok_or_else(|| Final("The server redirects to nowhere".into()))?;
            let to = check_url(to.as_str()).map_err(|_| Final("The server redirects to an address that cannot be used".into()))?;
            let better = encrypted(&url, &to);
            said = better.is_some().then(|| to.clone());
            url = better.unwrap_or(to);
        }
        Err(Final("The server redirects too many times".into()))
    }

    async fn once(&self, url: &Url, limits: &Limits, headers: &[(header::HeaderName, String)]) -> Result<Answer, Fail> {
        let (host, port) = (url.host_str().unwrap_or_default(), url.port_or_known_default().unwrap_or(0));
        if url.scheme() == "http" && !limits.plain {
            return Err(Final(format!("{host} is asked without encryption, so anybody on the way could change the file: give its SHA-256, taken from another place")));
        }
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let found: Vec<_> = tokio::net::lookup_host((bare, port)).await.map_err(|_| Again(format!("The name {host} does not exist, or cannot be looked up from this node")))?.collect();
        let most = if limits.inside.contains(&place(url)) { Reach::Private } else { Reach::Public };
        // Of its own addresses, not even the public ones.
        if !found.is_empty() && !limits.here(&place(url)) && found.iter().all(|a| is_self(a.ip())) {
            // Nobody can allow it, so it is not offered.
            return Err(Fail::Itself(place(url)));
        }
        let good: Vec<_> = found.into_iter().filter_map(|a| {
            let r = reach(a.ip())?;
            (limits.here(&place(url)) || r <= most && !is_self(a.ip())).then_some((a, r))
        }).collect();
        if good.is_empty() {
            return Err(Fail::Inside(place(url)));
        }
        let (tcp, _) = dial(host, port, good).await.map_err(|e| Again(super::upper(&format!("{e:#}"))))?;
        if url.scheme() == "http" {
            return converse(tcp, url, headers).await;
        }
        let name = ServerName::try_from(bare.to_string()).map_err(|_| Final("That name cannot have a certificate".into()))?;
        let tls = self.tls.connect(name, tcp).await.map_err(|e| {
            let why = super::upper(certificate(host, &e).split(". If it is").next().unwrap_or_default());
            // One that has no good certificate will not have it in a minute; the rest may be the network.
            if e.get_ref().is_some_and(|e| e.is::<rustls::Error>()) { Final(why) } else { Again(why) }
        })?;
        converse(tls, url, headers).await
    }
}

async fn converse<T>(stream: T, url: &Url, headers: &[(header::HeaderName, String)]) -> Result<Answer, Fail>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let host = url.host_str().unwrap_or_default();
    let target = url.query().map_or_else(|| url.path().to_string(), |q| format!("{}?{q}", url.path()));
    let authority = url.port().map_or_else(|| host.to_string(), |p| format!("{host}:{p}"));
    let mut r = Request::builder().uri(target).header(header::HOST, authority).header(header::USER_AGENT, "oxhive").header(header::ACCEPT_ENCODING, "identity");
    for (k, v) in headers {
        r = r.header(k, v);
    }
    let r = r.body(Body::empty()).map_err(|_| Final("That address cannot be asked".into()))?;
    let odd = || Again(format!("{host} does not answer like a web server"));
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|_| odd())?;
    let connection = AbortOnDrop(tokio::spawn(connection));
    let res = sender.send_request(r).await.map_err(|_| odd())?;
    let framed = res.headers().contains_key(header::CONTENT_LENGTH) || res.headers().contains_key(header::TRANSFER_ENCODING);
    let (parts, body) = res.into_parts();
    Ok(Answer { url: url.clone(), status: parts.status, headers: parts.headers, framed, body: Box::pin(Body::new(body).into_data_stream()), _open: (sender, connection) })
}
