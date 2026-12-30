//! Requests to the provider: never further than it may lead us, never for long, and without
//! following redirects.
//!
//! Only an administrator sets its address, but the others come from what it answers. An address
//! of this machine or of the inner network is good only if the provider itself is there.

use anyhow::{Context, Result, anyhow, ensure};
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use hyper_util::rt::TokioIo;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
use rustls::{CertificateError, ClientConfig, RootCertStore};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio_rustls::TlsConnector;
use url::{Host, Url};

const CONNECT: Duration = Duration::from_secs(4);
const TOTAL: Duration = Duration::from_secs(10);
const MAX_REPLY: usize = 512 << 10;
/// At the same time, whoever asks.
const PARALLEL: usize = 8;

/// How far inside an address is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    Public,
    Private,
    Loopback,
}

/// `None` for the ones nobody serves a provider from: link-local (where clouds keep their
/// credentials), multicast and reserved.
pub fn reach(ip: IpAddr) -> Option<Reach> {
    match ip.to_canonical() {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => v6(ip),
    }
}

fn v4(ip: Ipv4Addr) -> Option<Reach> {
    let [a, b, c, _] = ip.octets();
    match (a, b, c) {
        (127, ..) => Some(Reach::Loopback),
        (0, ..) | (169, 254, _) | (224.., ..) | (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => None,
        (10, ..) | (172, 16..=31, _) | (192, 168, _) | (100, 64..=127, _) | (192, 0, 0) | (198, 18 | 19, _) => Some(Reach::Private),
        _ => Some(Reach::Public),
    }
}

fn v6(ip: Ipv6Addr) -> Option<Reach> {
    // Translated IPv4: what counts is where it ends up.
    let inner = |a: u16, b: u16| v4(Ipv4Addr::from((u32::from(a) << 16) | u32::from(b)));
    match ip.segments() {
        _ if ip.is_loopback() => Some(Reach::Loopback),
        [0xfc00..=0xfdff, ..] => Some(Reach::Private),
        [0x64, 0xff9b, 0, 0, 0, 0, a, b] | [0x2002, a, b, ..] => inner(a, b),
        [0x2001, 0 | 0xdb8, ..] => None,
        [0x2000..=0x3fff, ..] => Some(Reach::Public),
        _ => None,
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(d)) => d == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Encrypted, or inside this machine.
pub fn check_url(text: &str) -> Result<Url> {
    ensure!(text.len() <= 1000, "the address is too long");
    let url = Url::parse(text).map_err(|e| anyhow!("it is not a valid address: {e}"))?;
    let host = url.host_str().unwrap_or_default();
    ensure!(!host.is_empty() && matches!(url.scheme(), "https" | "http"), "it must start with https://");
    ensure!(url.scheme() == "https" || is_loopback(&url), "it must start with https://: without encryption anybody on the way could sign in as anybody");
    ensure!(url.username().is_empty() && url.password().is_none(), "it must not include a user or a password");
    ensure!(url.fragment().is_none(), "it must not have a # part");
    Ok(url)
}

/// One that the provider gave.
pub fn check_endpoint(text: &str, issuer: &Url) -> Result<Url> {
    let url = check_url(text)?;
    ensure!(url.scheme() == "https" || issuer.scheme() == "http", "{url} is not encrypted");
    Ok(url)
}

/// To send with POST, and who we are if it goes in a header.
pub struct Form {
    pub kind: &'static str,
    pub body: String,
    pub authorization: Option<String>,
}

pub struct Reply {
    pub status: StatusCode,
    pub body: Vec<u8>,
    /// Where it redirects to, which is never followed.
    pub location: Option<String>,
    /// Its clock.
    pub date: Option<i64>,
    /// Only the authorities of certificates give these two: a number for the next request, and how many seconds to wait.
    pub nonce: Option<String>,
    pub wait: Option<i64>,
    pub reach: Reach,
}

impl Reply {
    pub fn json(&self, what: &str) -> Result<serde_json::Value> {
        ensure!(!self.status.is_redirection(), "{what} answers with a redirect, which is not followed: use the final address");
        ensure!(self.status == StatusCode::OK, "{what} answers with error {}", self.status.as_u16());
        serde_json::from_slice(&self.body).ok().filter(serde_json::Value::is_object).with_context(|| format!("{what} does not answer with valid JSON"))
    }
}

#[derive(Debug)]
pub struct Fetcher {
    tls: TlsHandle,
    room: Semaphore,
}

struct TlsHandle(TlsConnector);

impl std::fmt::Debug for TlsHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TLS")
    }
}

/// The certificates of a private authority, in PEM.
pub fn check_ca(pem: &str) -> Result<Vec<CertificateDer<'static>>> {
    let list = CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<std::result::Result<Vec<_>, _>>().ok().filter(|l| !l.is_empty());
    list.context("the certificate of the authority is not valid PEM")
}

/// Whom to believe: the authorities of the system and that of the company, if it has one. It reads
/// the store of the system: call it where it may block.
pub fn trust(ca: &str) -> Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if !ca.is_empty() {
        for c in check_ca(ca)? {
            roots.add(c).context("the certificate of the authority cannot be used")?;
        }
    }
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider())).with_safe_default_protocol_versions()?;
    Ok(config.with_root_certificates(roots).with_no_client_auth())
}

/// Somebody gave an address where this node does not go. Who it is of (a provider, an authority) is told by whoever asked.
#[derive(Debug)]
pub struct NotAllowed {
    host: String,
    address: IpAddr,
    /// It is a good one, but further inside than whoever sent us there.
    inside: bool,
}

impl std::fmt::Display for NotAllowed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { host, address, inside } = self;
        if host.trim_matches(['[', ']']).parse() == Ok(*address) {
            write!(f, "{address} is not allowed")?;
        } else {
            write!(f, "{host} leads to {address}, which is not allowed")?;
        }
        f.write_str(if *inside { ": it is further inside than the server that sent us there" } else { ": no server has an address like that, which is kept for examples or for other uses" })
    }
}

impl std::error::Error for NotAllowed {}

/// The addresses of a name that are allowed. The connection has to be made to these very ones.
pub async fn resolve(host: &str, port: u16, limit: Reach) -> Result<Vec<(SocketAddr, Reach)>> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let found: Vec<SocketAddr> = tokio::net::lookup_host((bare, port)).await.map_err(|_| anyhow!("the name {host} does not exist or cannot be looked up from this server"))?.collect();
    let good: Vec<_> = found.iter().copied().filter_map(|a| Some((a, reach(a.ip()).filter(|r| *r <= limit)?))).collect();
    if good.is_empty() {
        let address = found.first().with_context(|| format!("the name {host} has no address"))?.ip().to_canonical();
        return Err(NotAllowed { host: host.into(), address, inside: reach(address).is_some() }.into());
    }
    Ok(good)
}

/// The first one that answers. If none does, what the first one said: a node without IPv6 has no way to the addresses of that kind,
/// and that hides what happened to those that it could reach.
pub async fn dial(host: &str, port: u16, good: Vec<(SocketAddr, Reach)>) -> Result<(TcpStream, Reach)> {
    use std::io::ErrorKind::{AddrNotAvailable, HostUnreachable, NetworkUnreachable};
    let (mut why, mut no_way) = (None, None);
    for (address, reach) in good {
        match tokio::time::timeout(CONNECT, TcpStream::connect(address)).await {
            Ok(Ok(tcp)) => return Ok((tcp, reach)),
            Ok(Err(e)) => {
                let of = if [NetworkUnreachable, HostUnreachable, AddrNotAvailable].contains(&e.kind()) { &mut no_way } else { &mut why };
                of.get_or_insert_with(|| anyhow!("cannot connect to {host} on port {port}: {e}"));
            }
            Err(_) => {
                why.get_or_insert_with(|| anyhow!("{host} does not answer on port {port}"));
            }
        }
    }
    Err(why.or(no_way).unwrap_or_else(|| anyhow!("no address")))
}

impl Fetcher {
    /// It reads the store of the system: call it where it may block.
    pub fn new(ca: &str) -> Result<Self> {
        let mut config = trust(ca)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self { tls: TlsHandle(Arc::new(config).into()), room: Semaphore::new(PARALLEL) })
    }

    pub async fn send(&self, url: &Url, limit: Reach, form: Option<Form>) -> Result<Reply> {
        let host = url.host_str().unwrap_or_default();
        let work = async {
            let _place = self.room.acquire().await?;
            self.exchange(url, limit, form).await
        };
        tokio::time::timeout(TOTAL, work).await.unwrap_or_else(|_| Err(anyhow!("{host} takes too long to answer")))
    }

    async fn exchange(&self, url: &Url, limit: Reach, form: Option<Form>) -> Result<Reply> {
        let (host, port) = (url.host_str().unwrap_or_default(), url.port_or_known_default().context("no port")?);
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let good = resolve(host, port, limit).await?;
        // `http` was accepted because of its name.
        ensure!(url.scheme() == "https" || good.iter().all(|(_, r)| *r == Reach::Loopback), "{host} is not this machine, and it needs https://");
        let (tcp, reach) = dial(host, port, good).await?;
        if url.scheme() == "http" {
            return converse(tcp, url, reach, form).await;
        }
        let name = ServerName::try_from(bare.to_string()).context("that name cannot have a certificate")?;
        let tls = self.tls.0.connect(name, tcp).await.map_err(|e| anyhow!(certificate(host, &e)))?;
        converse(tls, url, reach, form).await
    }
}

async fn converse<T>(stream: T, url: &Url, reach: Reach, form: Option<Form>) -> Result<Reply>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let host = url.host_str().unwrap_or_default();
    let mut target = url.path().to_string();
    if let Some(q) = url.query() {
        target += &format!("?{q}");
    }
    let authority = url.port().map_or_else(|| host.to_string(), |p| format!("{host}:{p}"));
    let mut r = Request::builder().uri(target).header(header::HOST, authority).header(header::USER_AGENT, "oxhive").header(header::ACCEPT, "application/json");
    let mut body = Body::empty();
    if let Some(f) = form {
        r = r.method("POST").header(header::CONTENT_TYPE, f.kind);
        if let Some(a) = f.authorization {
            r = r.header(header::AUTHORIZATION, a);
        }
        body = Body::from(f.body);
    }
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    // It ends with this function, even if the other side does not.
    let _connection = AbortOnDrop(tokio::spawn(connection));
    let res = sender.send_request(r.body(body)?).await.map_err(|_| anyhow!("{host} does not answer like a web server"))?;
    let text = |name: &str| res.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let (status, location) = (res.status(), text("location"));
    let date = text("date").and_then(|d| http_date(&d));
    let (nonce, wait) = (text("replay-nonce"), text("retry-after").and_then(|s| s.parse().ok()));
    let body = to_bytes(Body::new(res.into_body()), MAX_REPLY).await.map_err(|_| anyhow!("the answer of {host} is cut off or too long"))?;
    Ok(Reply { status, body: body.into(), location, date, nonce, wait, reach })
}

pub struct AbortOnDrop<T>(pub tokio::task::JoinHandle<T>);
impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What is wrong with it, in words.
pub fn certificate(host: &str, e: &std::io::Error) -> String {
    use CertificateError::*;
    let Some(rustls::Error::InvalidCertificate(why)) = e.get_ref().and_then(|e| e.downcast_ref()) else {
        return format!("{host} does not agree on the encryption: {e}");
    };
    let why = match why {
        Expired | ExpiredContext { .. } => "has expired, or the clock of this server is ahead".into(),
        NotValidYet | NotValidYetContext { .. } => "is not valid yet, or the clock of this server is behind".into(),
        NotValidForName | NotValidForNameContext { .. } => "is for another name: check the address".into(),
        UnknownIssuer => "comes from an authority this server does not know. If it is that of your company, add its certificate".into(),
        other => format!("cannot be used: {other}"),
    };
    format!("the certificate of {host} {why}")
}

/// `Sun, 06 Nov 1994 08:49:37 GMT`, the only format still allowed to be sent.
fn http_date(text: &str) -> Option<i64> {
    let p: Vec<&str> = text.split([' ', ':']).collect();
    let [_, day, month, year, h, m, s, "GMT"] = p[..] else { return None };
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|x| *x == month)? as u8 + 1;
    let date = time::Date::from_calendar_date(year.parse().ok()?, time::Month::try_from(month).ok()?, day.parse().ok()?).ok()?;
    Some(date.with_hms(h.parse().ok()?, m.parse().ok()?, s.parse().ok()?).ok()?.assume_utc().unix_timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_by_how_far_inside_they_are() {
        for (want, list) in [
            (Some(Reach::Public), &["1.1.1.1", "172.32.0.1", "2606:4700::1", "64:ff9b::101:101"][..]),
            (Some(Reach::Private), &["10.0.0.1", "172.16.0.1", "192.168.1.1", "100.64.0.1", "fd00::1", "::ffff:10.0.0.1", "2002:a00:1::"]),
            (Some(Reach::Loopback), &["127.0.0.1", "127.9.9.9", "::1", "::ffff:127.0.0.1", "64:ff9b::7f00:1"]),
            (None, &["0.0.0.0", "169.254.169.254", "224.0.0.1", "255.255.255.255", "::", "fe80::1", "ff02::1", "::ffff:169.254.169.254", "2001:db8::1", "2002:a9fe:a9fe::"]),
        ] {
            for a in list {
                assert_eq!(reach(a.parse().unwrap()), want, "{a}");
            }
        }
    }

    /// A node without IPv6 said that there is no way there, of a server that had refused it by IPv4.
    #[tokio::test]
    async fn of_several_addresses_it_says_what_happened_to_the_one_with_a_way() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        // Nobody can be called at the address of everybody.
        let nowhere: SocketAddr = "255.255.255.255:9".parse().unwrap();
        let said = async |l: &[SocketAddr]| dial("a.example", 9, l.iter().map(|a| (*a, Reach::Public)).collect()).await.unwrap_err().to_string();
        let (refused, no_way) = (said(&[closed]).await, said(&[nowhere]).await);
        assert_ne!(refused, no_way);
        for l in [[closed, nowhere], [nowhere, closed]] {
            assert_eq!(said(&l).await, refused);
        }
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(dial("a.example", 9, vec![(nowhere, Reach::Public), (closed, Reach::Public), (open.local_addr().unwrap(), Reach::Public)]).await.is_ok(), "each one is tried");
    }

    #[test]
    fn only_encrypted_addresses_except_on_this_machine() {
        for good in ["https://login.example.com/realms/x", "http://127.0.0.1:9000", "http://localhost/x", "http://[::1]:1"] {
            check_url(good).unwrap();
        }
        for bad in ["", "login.example.com", "http://login.example.com", "http://localhost.example.com", "http://127.0.0.1.example.com", "https://user@example.com", "https://a:b@example.com", "https://example.com/#x", "javascript:alert(1)", "file:///etc/passwd", "ftp://127.0.0.1"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        let outside = check_url("https://login.example.com").unwrap();
        assert!(check_endpoint("http://127.0.0.1:8080/x", &outside).is_err());
        assert!(check_endpoint("https://keys.example.com/x", &outside).is_ok());
    }

    #[tokio::test]
    async fn a_provider_outside_cannot_lead_inside() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("https://127.0.0.1:{}/", l.local_addr().unwrap().port())).unwrap();
        for limit in [Reach::Public, Reach::Private] {
            let e = Fetcher::new("").unwrap().send(&url, limit, None).await.err().unwrap();
            assert_eq!(e.to_string(), "127.0.0.1 is not allowed: it is further inside than the server that sent us there");
        }
        let e = resolve("192.0.2.1", 443, Reach::Loopback).await.unwrap_err();
        assert_eq!(e.to_string(), "192.0.2.1 is not allowed: no server has an address like that, which is kept for examples or for other uses");
        assert!(tokio::time::timeout(Duration::from_millis(50), l.accept()).await.is_err(), "it was not even called");
    }

    #[test]
    fn reads_the_clock_of_the_other_side() {
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784111777));
        for bad in ["", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun, 32 Nov 1994 08:49:37 GMT"] {
            assert_eq!(http_date(bad), None);
        }
    }
}
