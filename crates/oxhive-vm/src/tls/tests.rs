use super::*;
use axum::routing::{get, post};
use futures_util::StreamExt;
use rcgen::{CertifiedIssuer, IsCa};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use std::time::Instant;
use tokio_rustls::{TlsConnector, client::TlsStream};

const NOW: i64 = 1_800_000_000;

pub(super) struct Folder(pub(super) PathBuf);

impl Folder {
    pub(super) fn new() -> Self {
        let d = std::env::temp_dir().join(format!("oxhive-tls-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn certs(&self, own: bool, names: &[&str]) -> Arc<Certs> {
        let own = own.then(|| (self.0.join("c.pem"), self.0.join("k.pem")));
        Certs::new(Options { own, folder: self.0.join("tls"), names: names.iter().map(|n| n.to_string()).collect(), authority: None })
    }

    fn put(&self, (cert, key): &(String, String)) {
        std::fs::write(self.0.join("c.pem"), cert).unwrap();
        std::fs::write(self.0.join("k.pem"), key).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Signed by a throwaway authority, valid from `from` to `to`.
fn signed(from: i64, to: i64) -> (String, String) {
    let mut ca = CertificateParams::new(vec![]).unwrap();
    ca.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let mut p = CertificateParams::new(vec!["node.example".to_string()]).unwrap();
    p.distinguished_name.push(DnType::CommonName, "node.example");
    p.not_before = time::OffsetDateTime::from_unix_timestamp(from).unwrap();
    p.not_after = time::OffsetDateTime::from_unix_timestamp(to).unwrap();
    let k = KeyPair::generate().unwrap();
    (p.signed_by(&k, &ca).unwrap().pem() + &ca.pem(), k.serialize_pem())
}

fn good(certs: &Certs) -> String {
    certs.current().unwrap().fingerprint.clone()
}

#[test]
fn a_certificate_near_its_end_is_told_to_the_alerts() {
    let (d, days) = (Folder::new(), |n: i64| NOW + n * DAY);
    let certs = d.certs(true, &[]);
    let told = |clock: i64| certs.notices(clock).pop().map(|n| (n["title"].as_str().unwrap().to_string(), n["critical"] == true));
    assert_eq!(told(NOW), None, "there is none yet");
    d.put(&signed(days(-300), days(90)));
    certs.refresh(NOW).unwrap();
    assert_eq!((told(NOW), told(days(76))), (None, None));
    assert_eq!(told(days(80)), Some(("The certificate of the page ends in 10 days".into(), false)));
    assert_eq!(told(days(90)), Some(("The certificate of the page has expired".into(), true)));
    certs.trouble(Some("the key is another one"));
    assert!(certs.notices(days(80))[0]["detail"].as_str().unwrap().ends_with("without a restart. The last time: the key is another one."));
    // One of seven days is not always about to end.
    d.put(&signed(NOW, days(7)));
    certs.refresh(NOW).unwrap();
    assert_eq!((told(days(5)), told(days(6)).is_some()), (None, true));
}

#[test]
fn without_encryption_only_on_this_machine() {
    for a in ["127.0.0.1:80", "[::1]:80"] {
        check_plain(a.parse().unwrap(), false).unwrap();
    }
    for a in ["0.0.0.0:80", "[::]:80", "192.0.2.1:80"] {
        let e = check_plain(a.parse().unwrap(), false).unwrap_err().to_string();
        assert!(e.contains("--https ") && e.contains("--plain-http-behind-proxy"), "{e}");
        check_plain(a.parse().unwrap(), true).unwrap();
    }
}

#[test]
fn the_self_signed_certificate_is_kept_and_renewed_in_time() {
    let f = Folder::new();
    let certs = f.certs(false, &["192.0.2.7"]);
    assert!(certs.refresh(NOW).unwrap());
    let first = certs.current().unwrap();
    assert!(first.self_signed && first.valid(NOW));
    assert!(["localhost", "127.0.0.1", "::1", "192.0.2.7"].iter().all(|n| first.names.contains(*n)), "{:?}", first.names);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(f.0.join("tls/key.pem")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Another server with the same data shows the same one.
    let again = f.certs(false, &["192.0.2.7"]);
    again.refresh(NOW + DAY).unwrap();
    assert_eq!(good(&again), first.fingerprint);
    assert!(!again.refresh(NOW + (VALID_DAYS - RENEW_DAYS - 1) * DAY).unwrap());
    let late = NOW + (VALID_DAYS - RENEW_DAYS) * DAY;
    assert!(again.refresh(late).unwrap());
    assert_ne!(good(&again), first.fingerprint);
    assert!(again.current().unwrap().valid(late + 400 * DAY));

    let more = f.certs(false, &["node.example"]);
    more.refresh(late).unwrap();
    assert!(more.current().unwrap().names.contains("node.example"));
    std::fs::write(f.0.join("tls/key.pem"), "half").unwrap();
    assert!(more.refresh(late).unwrap(), "a damaged one is made again");
    assert!(!more.refresh(late).unwrap());
}

#[test]
fn a_bad_pair_never_replaces_a_good_one() {
    let f = Folder::new();
    let certs = f.certs(true, &[]);
    assert!(certs.refresh(NOW).unwrap_err().to_string().contains("cannot read"));
    let (one, two) = (signed(NOW - DAY, NOW + 90 * DAY), signed(NOW - DAY, NOW + 90 * DAY));
    f.put(&one);
    assert!(certs.refresh(NOW).unwrap());
    assert!(!certs.refresh(NOW).unwrap());
    let first = good(&certs);
    assert!(!certs.current().unwrap().self_signed);
    assert_eq!(certs.current().unwrap().key.cert.len(), 2, "with its chain");

    for (bad, why) in [
        ((two.0.clone(), one.1.clone()), "do not go together"),
        (("nothing".into(), one.1.clone()), "no certificate"),
        ((one.0.clone(), one.0.clone()), "private key"),
        (signed(NOW - 9 * DAY, NOW - DAY), "expired"),
        (signed(NOW + DAY, NOW + 9 * DAY), "not valid yet"),
    ] {
        f.put(&bad);
        let e = format!("{:#}", certs.refresh(NOW).unwrap_err());
        assert!(e.contains(why), "{e}");
        assert_eq!(good(&certs), first);
    }
    f.put(&two);
    assert!(certs.refresh(NOW).unwrap());
    assert_ne!(good(&certs), first);

    // With nothing better, an expired one: people can still get in, after a warning.
    f.put(&signed(NOW - 9 * DAY, NOW - DAY));
    let late = f.certs(true, &[]);
    assert!(late.refresh(NOW).unwrap());
}

#[test]
fn sends_only_plain_readings_to_https() {
    let url = |s: &str| https_url(&s.replace('|', "\r\n"));
    assert_eq!(url("GET /a?b=c HTTP/1.1|Accept: x|host: node.example:8443||").unwrap(), "https://node.example:8443/a?b=c");
    assert_eq!(url("HEAD / HTTP/1.1|Host: [::1]:1||").unwrap(), "https://[::1]:1/");
    for bad in ["GET / HTTP/1.0||", "POST /api/login HTTP/1.1|Host: a||", "GET http://x/ HTTP/1.1|Host: a||", "GET / HTTP/1.1|Host: a/b||", "GET / HTTP/1.1|Host: ||", "GET"] {
        assert_eq!(url(bad), None, "{bad}");
    }
}

#[test]
fn each_address_has_its_share() {
    let slots = Arc::new(Slots::default());
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let a = slots.take(ip("192.0.2.1"), (2, 4)).unwrap();
    let _b = slots.take(ip("::ffff:192.0.2.1"), (2, 4)).unwrap();
    assert!(slots.take(ip("192.0.2.1"), (2, 4)).is_none());
    let _c = slots.take(ip("2001:db8::1"), (1, 4)).unwrap();
    assert!(slots.take(ip("2001:db8::ffff:1"), (1, 4)).is_none(), "the same network");
    let _d = slots.take(ip("2001:db8:0:1::1"), (1, 4)).unwrap();
    assert!(slots.take(ip("192.0.2.2"), (2, 4)).is_none(), "the total");
    drop(a);
    slots.take(ip("192.0.2.2"), (2, 4)).unwrap();
}

struct Running {
    addr: SocketAddr,
    certs: Arc<Certs>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    folder: Folder,
}

async fn running(own: bool, limits: Limits) -> Running {
    let folder = Folder::new();
    if own {
        let t = now() as i64;
        folder.put(&signed(t - DAY, t + 90 * DAY));
    }
    let certs = folder.certs(own, &[]);
    certs.reload().await.unwrap();
    let count = async |body: Body| {
        let (mut n, mut s) = (0, body.into_data_stream());
        while let Some(c) = s.next().await {
            n += c.unwrap().len();
        }
        n.to_string()
    };
    let app = Router::new()
        .route("/", get(async |s: Secured, ConnectInfo(a): ConnectInfo<SocketAddr>| format!("{} {}", s.0, a.ip())))
        .route("/slow", get(async || { tokio::time::sleep(Duration::from_millis(500)).await; "done" }))
        .route("/upload", post(count));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(Server::new(certs.clone(), Door::new(app, limits, Proxies::default())).unwrap().run(listener, stopped));
    Running { addr, certs, stop, task, folder }
}

/// What is left to read. Without the flush, the end of a large request may stay in the client.
async fn rest(s: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin)) -> String {
    let mut out = String::new();
    let read = async {
        s.flush().await?;
        s.read_to_string(&mut out).await
    };
    tokio::time::timeout(Duration::from_secs(60), read).await.expect("no answer").unwrap();
    out
}

impl Running {
    /// Trusts exactly the certificate, or its authority, that the server has now.
    async fn connect(&self) -> std::io::Result<TlsStream<TcpStream>> {
        let mut roots = RootCertStore::empty();
        roots.add(self.certs.current().unwrap().key.cert.last().unwrap().clone()).unwrap();
        let config = ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        let name = if self.certs.own.is_some() { "node.example" } else { "localhost" };
        let tcp = TcpStream::connect(self.addr).await?;
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from(name).unwrap(), tcp).await
    }

    async fn get(&self, path: &str, host: &str) -> String {
        let mut s = self.connect().await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        rest(&mut s).await
    }

    async fn plain(&self, request: &str) -> String {
        let mut s = TcpStream::connect(self.addr).await.unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        rest(&mut s).await
    }
}

#[tokio::test]
async fn serves_and_answers_to_plain_http() {
    let r = running(false, LIMITS).await;
    let out = r.get("/", "node").await;
    assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("true 127.0.0.1"), "{out}");
    assert!(!out.contains("strict-transport-security"), "{out}");
    let out = r.plain("GET /x HTTP/1.1\r\nHost: node:1\r\n\r\n").await;
    assert!(out.starts_with("HTTP/1.1 307") && out.contains("\r\nLocation: https://node:1/x\r\n"), "{out}");
    let out = r.plain("POST / HTTP/1.1\r\nHost: node\r\nContent-Length: 4\r\n\r\nabcd").await;
    assert!(out.starts_with("HTTP/1.1 400") && out.contains("https://"), "{out}");

    let own = running(true, LIMITS).await;
    assert!(own.get("/", "node.example").await.contains("strict-transport-security: max-age="));
    assert!(!own.get("/", "localhost:1").await.contains("strict-transport-security"));
}

#[tokio::test]
async fn a_new_certificate_is_used_without_a_restart() {
    let r = running(true, LIMITS).await;
    let mut old = r.connect().await.unwrap();
    let t = now() as i64;
    r.folder.put(&signed(t - DAY, t + 90 * DAY));
    assert!(r.certs.reload().await.unwrap());
    // It only trusts the new authority.
    assert!(r.get("/", "node.example").await.starts_with("HTTP/1.1 200"));
    std::fs::write(r.folder.0.join("k.pem"), "").unwrap();
    assert!(r.certs.reload().await.is_err());
    assert!(r.get("/", "node.example").await.starts_with("HTTP/1.1 200"));
    old.write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await.unwrap();
    let out = rest(&mut old).await;
    assert!(out.starts_with("HTTP/1.1 200"), "what was open goes on");
}

#[tokio::test]
async fn slow_clients_do_not_hold_up_the_others() {
    let limits = Limits { handshake: Duration::from_millis(1500), idle: Duration::from_millis(1500), pending: (4, 256), ..LIMITS };
    let r = running(false, limits).await;
    let mut quiet = vec![];
    for first in [&b""[..], b"\x16\x03", b"GET /"] {
        let mut s = TcpStream::connect(r.addr).await.unwrap();
        s.write_all(first).await.unwrap();
        quiet.push(s);
    }
    let began = Instant::now();
    assert!(r.get("/", "a").await.starts_with("HTTP/1.1 200"));
    assert!(began.elapsed() < limits.handshake, "served while the others say nothing");
    // The fourth takes the last place of this address, and the next one is hung up on at once.
    quiet.push(TcpStream::connect(r.addr).await.unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(r.connect().await.is_err());
    for mut s in quiet {
        let end = tokio::time::timeout(Duration::from_secs(5), s.read(&mut [0; 8])).await.expect("it is hung up on");
        assert!(matches!(end, Ok(0) | Err(_)));
    }
    assert!(r.get("/", "a").await.starts_with("HTTP/1.1 200"), "the places are free again");

    // Also with the encryption agreed: half a request, and nothing after a complete one.
    let mut half = r.connect().await.unwrap();
    half.write_all(b"GET / HTTP/1.1\r\nHost:").await.unwrap();
    let mut idle = r.connect().await.unwrap();
    idle.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    for mut s in [half, idle] {
        let mut out = vec![];
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await.expect("it is hung up on");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn large_uploads_go_through_and_outlast_the_limits() {
    let limits = Limits { handshake: Duration::from_millis(300), idle: Duration::from_millis(300), ..LIMITS };
    let r = running(false, limits).await;
    let mut s = r.connect().await.unwrap();
    let (mib, count) = (vec![7u8; 1 << 20], 64);
    s.write_all(format!("POST /upload HTTP/1.1\r\nHost: a\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", count << 20).as_bytes()).await.unwrap();
    for i in 0..count {
        if i == 3 {
            tokio::time::sleep(Duration::from_secs(1)).await; // a network that stalls
        }
        s.write_all(&mib).await.unwrap();
    }
    let out = rest(&mut s).await;
    assert!(out.ends_with(&(count << 20).to_string()), "{out}");
}

#[tokio::test]
async fn finishes_what_it_is_answering_before_closing() {
    let r = running(false, LIMITS).await;
    let _idle = r.connect().await.unwrap();
    let mut s = r.connect().await.unwrap();
    s.write_all(b"GET /slow HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    r.stop.send(true).unwrap();
    let out = rest(&mut s).await;
    assert!(out.ends_with("done"), "{out}");
    tokio::time::timeout(Duration::from_secs(5), r.task).await.expect("an idle connection does not hold it up").unwrap();
    assert!(TcpStream::connect(r.addr).await.is_err());
}

#[test]
fn a_certificate_that_cannot_be_written_is_used_and_stays_the_same() {
    let f = Folder::new();
    // Where the key is written before it has its name there is a folder.
    let taken = f.0.join("tls/key.tmp");
    std::fs::create_dir_all(&taken).unwrap();
    let certs = f.certs(false, &[]);
    assert!(certs.refresh(NOW).unwrap());
    let first = good(&certs);
    assert!(!certs.refresh(NOW + DAY).unwrap());
    assert_eq!(good(&certs), first);
    assert!(!f.0.join("tls/key.pem").exists() && !f.0.join("tls/cert.pem").exists());
    std::fs::remove_dir(taken).unwrap();
    assert!(!certs.refresh(NOW + DAY).unwrap());
    // Written now, so another start has the same one.
    let next = f.certs(false, &[]);
    next.refresh(NOW + DAY).unwrap();
    assert_eq!(good(&next), first);
}

/// The port without TLS of a server with those limits. The request says who the server thinks that asks.
async fn plain_one(limits: Limits, trusted: &str) -> (SocketAddr, watch::Sender<bool>) {
    let app = Router::new().route("/", axum::routing::get(async |s: Secured, ConnectInfo(a): ConnectInfo<SocketAddr>| format!("{} {}", s.0, a.ip())));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (addr, (stop, stopped)) = (listener.local_addr().unwrap(), watch::channel(false));
    let proxies = Proxies::new(trusted.split(',').filter(|t| !t.is_empty()).map(|t| t.parse().unwrap()).collect());
    tokio::spawn(plain(listener, Arc::new(Door::new(app, limits, proxies)), None, stopped));
    (addr, stop)
}

async fn ask(addr: SocketAddr, more: &str) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("GET / HTTP/1.1\r\nHost: node\r\nConnection: close\r\n{more}\r\n").as_bytes()).await.unwrap();
    rest(&mut s).await
}

#[tokio::test]
async fn the_port_without_encryption_has_limits_too() {
    let limits = Limits { idle: Duration::from_millis(1500), open: (1, 3), ..LIMITS };
    let (addr, _stop) = plain_one(limits, "").await;
    let mut quiet = vec![];
    for first in [&b""[..], b"GET / HTTP/1.1\r\nHost: ", b"GET / HTTP/1.1\r\nHost: node\r\n\r\n"] {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(first).await.unwrap();
        quiet.push(s);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // One more than there may be is hung up on, and the others have the time that there is for a request.
    let mut one = TcpStream::connect(addr).await.unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_millis(500), rest(&mut one)).await.unwrap(), "");
    for s in &mut quiet {
        tokio::time::timeout(Duration::from_secs(5), rest(s)).await.unwrap();
    }
    assert!(ask(addr, "").await.ends_with("false 127.0.0.1"));
    let long = format!("X-Long: {}\r\n", "a".repeat(1 << 20));
    let mut s = TcpStream::connect(addr).await.unwrap();
    let _ = s.write_all(format!("GET / HTTP/1.1\r\nHost: node\r\n{long}\r\n").as_bytes()).await;
    // It may close before reading them all, which is an error here.
    let mut out = vec![];
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await.unwrap();
    assert!(!String::from_utf8_lossy(&out).contains(" 200 "), "headers without an end");
}

#[tokio::test]
async fn only_the_proxies_of_the_list_say_who_asks() {
    let told = "X-Forwarded-For: 203.0.113.9, 198.51.100.7\r\n";
    let (addr, _stop) = plain_one(LIMITS, "").await;
    assert!(ask(addr, told).await.ends_with("false 127.0.0.1"));
    assert!(ask(addr, "Forwarded: for=198.51.100.7\r\n").await.ends_with("false 127.0.0.1"));
    let (addr, _stop) = plain_one(LIMITS, "127.0.0.1").await;
    assert!(ask(addr, told).await.ends_with("false 198.51.100.7"));
}
