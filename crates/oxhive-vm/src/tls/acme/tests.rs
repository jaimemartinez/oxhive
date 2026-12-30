//! Against an authority of these tests: it checks each signature and each number, and it comes to
//! the node to see the proof, like the real ones. No other is ever asked.

use super::*;
use crate::tls::tests::Folder;
use crate::proxies::Proxies;
use crate::tls::{Door, LIMITS, Options, Server};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use rcgen::{CertifiedIssuer, DnType, IsCa, PKCS_ECDSA_P256_SHA256, PKCS_ECDSA_P384_SHA384, PublicKeyData, SignatureAlgorithm};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::collections::HashSet;
use std::sync::MutexGuard;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::{TlsConnector, client::TlsStream};
use x509_parser::prelude::*;

const NAMES: [&str; 2] = ["node.example.com", "vm.example.com"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Bad {
    #[default]
    No,
    /// It gives the certificate for the names, but of somebody else.
    AnotherKey,
    AnotherName,
    AlreadyExpired,
    NotACertificate,
    /// The proof is asked for a name that nobody asked for.
    StrangeName,
    StrangeToken,
    Busy,
    /// It sends us to an address without encryption.
    Unencrypted,
    NeedsAccount,
}

#[derive(Default)]
struct Order {
    names: Vec<String>,
    proved: HashSet<usize>,
    failed: Option<String>,
    chain: Option<String>,
}

#[derive(Default)]
struct Book {
    bad: Bad,
    terms: bool,
    nonces: HashSet<String>,
    /// How many good numbers it still refuses.
    refuse: usize,
    accounts: Vec<Vec<u8>>,
    contacts: Vec<Value>,
    orders: Vec<Order>,
    requests: usize,
    /// Where the names lead, for each kind of proof.
    tls: Option<SocketAddr>,
    plain: Option<SocketAddr>,
}

struct Fake {
    url: String,
    ca: PathBuf,
    book: Mutex<Book>,
    _stop: watch::Sender<bool>,
    _folder: Folder,
}

/// Believes any certificate: what counts in it is looked at afterwards.
#[derive(Debug)]
struct Anybody;

impl ServerCertVerifier for Anybody {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider().signature_verification_algorithms.supported_schemes()
    }
}

async fn knock(at: SocketAddr, name: &str, protocols: &[&[u8]]) -> std::io::Result<TlsStream<TcpStream>> {
    let mut config = ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().dangerous().with_custom_certificate_verifier(Arc::new(Anybody)).with_no_client_auth();
    config.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(config)).connect(ServerName::try_from(name.to_string()).unwrap(), TcpStream::connect(at).await?).await
}

async fn see_tls(at: SocketAddr, name: &str, text: &str) -> Result<()> {
    let mut s = knock(at, name, &[CHECK]).await?;
    let cert = s.get_ref().1.peer_certificates().context("no certificate")?[0].clone();
    ensure!(s.get_ref().1.alpn_protocol() == Some(CHECK), "another protocol");
    {
        let (_, x) = X509Certificate::from_der(&cert).map_err(|e| anyhow!("{e}"))?;
        let names = &x.subject_alternative_name().map_err(|e| anyhow!("{e}"))?.context("no names")?.value.general_names;
        ensure!(names[..] == [GeneralName::DNSName(name)], "other names: {names:?}");
        let proof = x.extensions().iter().find(|e| e.oid.to_id_string() == "1.3.6.1.5.5.7.1.31").context("it is an ordinary certificate")?;
        ensure!(proof.critical && proof.value == [&[4, 32], &Sha256::digest(text)[..]].concat(), "it is not the proof");
    }
    // Nothing else may be had through this door.
    let _ = s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await;
    let mut out = vec![];
    let _ = s.read_to_end(&mut out).await;
    ensure!(out.is_empty(), "it answered to a request");
    Ok(())
}

async fn fetch_plain(at: SocketAddr, path: &str) -> Result<String> {
    let mut s = TcpStream::connect(at).await?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let mut out = String::new();
    s.read_to_string(&mut out).await?;
    Ok(out)
}

async fn see_plain(at: SocketAddr, token: &str, text: &str) -> Result<()> {
    let out = fetch_plain(at, &format!("/.well-known/acme-challenge/{token}")).await?;
    ensure!(out.starts_with("HTTP/1.1 200") && out.ends_with(&format!("\r\n\r\n{text}")), "{out}");
    ensure!(fetch_plain(at, "/.well-known/acme-challenge/other").await?.starts_with("HTTP/1.1 404") && fetch_plain(at, "/").await?.starts_with("HTTP/1.1 404"), "it answers to more");
    Ok(())
}

/// The key of whoever asks, to sign it.
struct Asked(Vec<u8>);

impl PublicKeyData for Asked {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }
    fn algorithm(&self) -> &'static SignatureAlgorithm {
        // By the length of the point.
        if self.0.len() == 65 { &PKCS_ECDSA_P256_SHA256 } else { &PKCS_ECDSA_P384_SHA384 }
    }
}

fn issue(names: Vec<String>, key: &impl PublicKeyData, from: i64, to: i64) -> String {
    let mut ca = CertificateParams::new(vec![]).unwrap();
    ca.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca.distinguished_name.push(DnType::CommonName, "An authority of the tests");
    let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let mut p = CertificateParams::new(names).unwrap();
    p.distinguished_name = DistinguishedName::new();
    p.not_before = ::time::OffsetDateTime::from_unix_timestamp(from).unwrap();
    p.not_after = ::time::OffsetDateTime::from_unix_timestamp(to).unwrap();
    p.signed_by(key, &ca).unwrap().pem() + &ca.pem()
}

fn refused(status: u16, kind: &str, detail: &str) -> Response {
    (StatusCode::from_u16(status).unwrap(), axum::Json(json!({ "type": format!("urn:ietf:params:acme:error:{kind}"), "detail": detail }))).into_response()
}

fn part(v: &Value) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(v.as_str().unwrap()).unwrap()
}

impl Fake {
    async fn start() -> Arc<Self> {
        let folder = Folder::new();
        // It serves with the same code that is being tried, and a certificate of its own.
        let certs = Certs::new(Options { own: None, folder: folder.0.clone(), names: vec![], authority: None });
        certs.reload().await.unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (stop, stopped) = watch::channel(false);
        let this = Arc::new(Self { url: format!("https://localhost:{}", l.local_addr().unwrap().port()), ca: folder.0.join("cert.pem"), book: Default::default(), _stop: stop, _folder: folder });
        let app = Router::new().fallback(|State(f): State<Arc<Fake>>, r: Request| async move { f.reply(r).await }).with_state(this.clone());
        tokio::spawn(Server::new(certs, Door::new(app, LIMITS, Proxies::default())).unwrap().run(l, stopped));
        this
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap()
    }

    fn requests(&self) -> usize {
        self.book().requests
    }

    async fn reply(&self, r: Request) -> Response {
        let path = r.uri().path().to_string();
        let mut res = self.route(r, &path).await;
        let nonce = crate::auth::random_hex(8).unwrap();
        self.book().nonces.insert(nonce.clone());
        res.headers_mut().insert("replay-nonce", nonce.parse().unwrap());
        res
    }

    async fn route(&self, r: Request, path: &str) -> Response {
        let u = |p: &str| format!("{}{p}", self.url);
        self.book().requests += 1;
        if path == "/dir" {
            let b = self.book();
            let account = if b.bad == Bad::Unencrypted { u("/account").replace("https", "http") } else { u("/account") };
            let mut meta = json!({ "externalAccountRequired": b.bad == Bad::NeedsAccount });
            if b.terms {
                meta["termsOfService"] = json!("https://authority.example.com/terms");
            }
            return axum::Json(json!({ "newNonce": u("/nonce"), "newAccount": account, "newOrder": u("/order"), "meta": meta })).into_response();
        }
        if path == "/nonce" {
            return StatusCode::NO_CONTENT.into_response();
        }
        assert_eq!((r.method().as_str(), r.headers()["content-type"].to_str().unwrap()), ("POST", "application/jose+json"));
        let sent: Value = serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
        let head: Value = serde_json::from_slice(&part(&sent["protected"])).unwrap();
        assert_eq!((&head["alg"], &head["url"]), (&json!("ES256"), &json!(u(path))));
        let key = match head["kid"].as_str() {
            Some(k) => self.book().accounts[k.rsplit('/').next().unwrap().parse::<usize>().unwrap()].clone(),
            None => {
                assert_eq!(path, "/account");
                [vec![4], part(&head["jwk"]["x"]), part(&head["jwk"]["y"])].concat()
            }
        };
        let signed = format!("{}.{}", sent["protected"].as_str().unwrap(), sent["payload"].as_str().unwrap());
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key).verify(signed.as_bytes(), &part(&sent["signature"])).expect("a bad signature");
        {
            let mut b = self.book();
            // Each number is good once.
            assert!(b.nonces.remove(head["nonce"].as_str().unwrap()));
            if b.refuse > 0 {
                b.refuse -= 1;
                return refused(400, "badNonce", "it is too old");
            }
        }
        let payload: Value = serde_json::from_slice(&part(&sent["payload"])).unwrap_or_default();
        let steps: Vec<&str> = path[1..].split('/').collect();
        let n = |i: usize| steps[i].parse::<usize>().unwrap();
        match steps[0] {
            "account" => {
                let mut b = self.book();
                b.contacts.push(payload["contact"].clone());
                let at = b.accounts.iter().position(|k| *k == key).unwrap_or(b.accounts.len());
                if at == b.accounts.len() {
                    b.accounts.push(key);
                }
                (StatusCode::CREATED, [("location", u(&format!("/account/{at}")))], axum::Json(json!({ "status": "valid" }))).into_response()
            }
            "order" if steps.len() == 1 => {
                let mut b = self.book();
                if b.bad == Bad::Busy {
                    let mut r = refused(429, "rateLimited", "too many\r\ncertificates");
                    r.headers_mut().insert("retry-after", "7200".parse().unwrap());
                    return r;
                }
                let names = payload["identifiers"].as_array().unwrap().iter().map(|i| i["value"].as_str().unwrap().to_string()).collect();
                b.orders.push(Order { names, ..Default::default() });
                let at = b.orders.len() - 1;
                (StatusCode::CREATED, [("location", u(&format!("/order/{at}")))], axum::Json(self.order(&b, at))).into_response()
            }
            "order" => axum::Json(self.order(&self.book(), n(1))).into_response(),
            "authz" => axum::Json(self.authz(&self.book(), n(1), n(2))).into_response(),
            "try" => {
                let (name, token, tls, plain) = {
                    let b = self.book();
                    (b.orders[n(1)].names[n(2)].clone(), format!("token-{}-{}", n(1), n(2)), b.tls, b.plain)
                };
                let public = format!(r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#, URL_SAFE_NO_PAD.encode(&key[1..33]), URL_SAFE_NO_PAD.encode(&key[33..]));
                let text = format!("{token}.{}", URL_SAFE_NO_PAD.encode(Sha256::digest(public)));
                let seen = match (steps[3], tls, plain) {
                    ("tls", Some(at), _) => see_tls(at, &name, &text).await,
                    ("plain", _, Some(at)) => see_plain(at, &token, &text).await,
                    _ => Err(anyhow!("nobody answers at {name}")),
                };
                let mut b = self.book();
                match seen {
                    Ok(()) => drop(b.orders[n(1)].proved.insert(n(2))),
                    Err(e) => b.orders[n(1)].failed = Some(format!("{e:#}")),
                }
                axum::Json(json!({ "status": "processing" })).into_response()
            }
            "finalize" => {
                let mut b = self.book();
                let (bad, now) = (b.bad, now() as i64);
                let o = &mut b.orders[n(1)];
                assert_eq!(o.proved.len(), o.names.len());
                let der = part(&payload["csr"]);
                let (_, csr) = X509CertificationRequest::from_der(&der).unwrap();
                let asked: Vec<_> = csr.requested_extensions().unwrap().filter_map(|e| match e { ParsedExtension::SubjectAlternativeName(s) => Some(format!("{:?}", s.general_names)), _ => None }).collect();
                assert_eq!(asked, [format!("{:?}", o.names.iter().map(|n| GeneralName::DNSName(n)).collect::<Vec<_>>())]);
                let key = Asked(csr.certification_request_info.subject_pki.subject_public_key.data.to_vec());
                let (from, to) = (now - 3600, now + 90 * 86400);
                o.chain = Some(match bad {
                    Bad::AnotherKey => issue(o.names.clone(), &KeyPair::generate().unwrap(), from, to),
                    Bad::AnotherName => issue(vec!["other.example.com".into()], &key, from, to),
                    Bad::AlreadyExpired => issue(o.names.clone(), &key, from - 7200, from),
                    Bad::NotACertificate => "<html>".into(),
                    _ => issue(o.names.clone(), &key, from, to),
                });
                axum::Json(self.order(&b, n(1))).into_response()
            }
            "cert" => self.book().orders[n(1)].chain.clone().unwrap().into_response(),
            _ => panic!("{path}"),
        }
    }

    fn order(&self, b: &Book, at: usize) -> Value {
        let o = &b.orders[at];
        let status = if o.failed.is_some() { "invalid" } else if o.chain.is_some() { "valid" } else if o.proved.len() == o.names.len() { "ready" } else { "pending" };
        json!({ "status": status, "authorizations": (0..o.names.len()).map(|i| format!("{}/authz/{at}/{i}", self.url)).collect::<Vec<_>>(), "finalize": format!("{}/finalize/{at}", self.url), "certificate": format!("{}/cert/{at}", self.url) })
    }

    fn authz(&self, b: &Book, at: usize, i: usize) -> Value {
        let o = &b.orders[at];
        let status = if o.failed.is_some() { "invalid" } else if o.proved.contains(&i) { "valid" } else { "pending" };
        let token = if b.bad == Bad::StrangeToken { "../../x".into() } else { format!("token-{at}-{i}") };
        let name = if b.bad == Bad::StrangeName { "other.example.com" } else { o.names[i].as_str() };
        let error = o.failed.as_ref().map(|e| json!({ "detail": e }));
        let one = |kind: &str, end: &str| json!({ "type": kind, "token": token, "url": format!("{}/try/{at}/{i}/{end}", self.url), "error": error });
        json!({ "status": status, "identifier": { "type": "dns", "value": name }, "challenges": [one("dns-01", "dns"), one("http-01", "plain"), one("tls-alpn-01", "tls")] })
    }
}

/// A node that asks that authority.
struct Node {
    certs: Arc<Certs>,
    at: SocketAddr,
    folder: Folder,
    _stop: watch::Sender<bool>,
}

fn authority(fake: &Fake, agreed: bool, plain: Option<SocketAddr>) -> Authority {
    Authority::new(&format!("{}/dir", fake.url), agreed, Some("admin@example.com".into()), Some(&fake.ca), plain.map(Place::Port), &NAMES.map(String::from)).unwrap()
}

/// The certificates of a node that has just started in that folder.
async fn certs(folder: &Folder, authority: Authority) -> Arc<Certs> {
    let certs = Certs::new(Options { own: None, folder: folder.0.clone(), names: vec![], authority: Some(authority) });
    certs.reload().await.unwrap();
    certs
}

async fn step(certs: &Arc<Certs>, clock: i64) {
    certs.acme.as_ref().unwrap().step(certs, clock).await;
}

impl Node {
    async fn start(fake: &Fake, plain: Option<SocketAddr>) -> Self {
        let folder = Folder::new();
        let certs = certs(&folder, authority(fake, false, plain)).await;
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (at, (stop, stopped)) = (l.local_addr().unwrap(), watch::channel(false));
        tokio::spawn(Server::new(certs.clone(), Door::new(Router::new().route("/", get(async || "hello")), LIMITS, Proxies::default())).unwrap().run(l, stopped));
        let mut b = fake.book();
        (b.tls, b.plain) = (Some(at), plain);
        drop(b);
        Self { certs, at, folder, _stop: stop }
    }

    async fn get(&self) -> Result<()> {
        self.certs.acme.as_ref().unwrap().get(&mut Told::default()).await
    }

    fn proofs(&self) -> usize {
        self.certs.acme.as_ref().unwrap().proofs.lock().unwrap().len()
    }

    fn plan(&self) -> (u32, i64) {
        let p: Plan = serde_json::from_slice(&std::fs::read(self.folder.0.join("acme/plan.json")).unwrap()).unwrap();
        (p.failures, p.next)
    }
}

#[tokio::test]
async fn gets_one_and_renews_it_through_the_port_of_https() {
    let fake = Fake::start().await;
    let node = Node::start(&fake, None).await;
    assert!(node.certs.current().unwrap().self_signed);
    fake.book().refuse = 2;
    let clock = now() as i64;
    step(&node.certs, clock).await;
    let first = node.certs.current().unwrap();
    assert!(!first.self_signed && NAMES.iter().all(|n| first.names.contains(*n)), "{first:?}");
    let s = knock(node.at, NAMES[0], &[b"http/1.1"]).await.unwrap();
    assert_eq!(s.get_ref().1.peer_certificates().unwrap(), &first.key.cert[..]);
    // The door of the proofs is closed again.
    assert!(knock(node.at, NAMES[0], &[CHECK]).await.is_err() && node.proofs() == 0);
    assert_eq!(fake.book().contacts, [json!(["mailto:admin@example.com"])]);
    #[cfg(unix)]
    for f in std::fs::read_dir(node.folder.0.join("acme")).unwrap().map(|f| f.unwrap()) {
        use std::os::unix::fs::PermissionsExt;
        if f.file_name() != "plan.json" {
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{f:?}");
        }
    }

    // Nothing is asked while more than a third of its life is left.
    let asked = fake.requests();
    step(&node.certs, clock + 59 * 86400).await;
    assert_eq!(fake.requests(), asked);
    step(&node.certs, clock + 61 * 86400).await;
    let second = node.certs.current().unwrap();
    assert!(second.fingerprint != first.fingerprint && !second.self_signed);
    let (accounts, orders) = { let b = fake.book(); (b.accounts.len(), b.orders.len()) };
    assert_eq!((accounts, orders), (1, 2), "the same account");
    // It is there after a restart.
    assert_eq!(certs(&node.folder, authority(&fake, false, None)).await.current().unwrap().fingerprint, second.fingerprint);
}

#[tokio::test]
async fn proves_the_names_without_encryption() {
    let fake = Fake::start().await;
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let node = Node::start(&fake, Some(free)).await;
    fake.book().tls = None;
    node.get().await.unwrap();
    assert!(TcpStream::connect(free).await.is_err(), "it only listens there meanwhile");
    // Somebody else has that port.
    let _taken = TcpListener::bind(free).await.unwrap();
    assert!(format!("{:#}", node.get().await.unwrap_err()).contains("cannot listen on"));
}

#[cfg(unix)]
#[tokio::test]
async fn answers_at_a_socket_too() {
    let folder = Folder::new();
    std::fs::create_dir_all(&folder.0).unwrap();
    let path = folder.0.join("acme.sock");
    let place: Place = path.to_str().unwrap().parse().unwrap();
    assert_eq!(place, Place::Socket(path.clone()));
    let texts: Texts = Default::default();
    texts.lock().unwrap().insert("one".into(), "one.print".into());
    // One that died left it there.
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    for (token, status) in [("one", "200"), ("two", "404")] {
        let door = answer(&place, texts.clone()).await.unwrap();
        let mut s = tokio::net::UnixStream::connect(&path).await.unwrap();
        s.write_all(format!("GET /.well-known/acme-challenge/{token} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut got = String::new();
        s.read_to_string(&mut got).await.unwrap();
        assert!(got.starts_with(&format!("HTTP/1.1 {status}")) && got.contains("one.print") == (token == "one"), "{got}");
        drop(door);
        assert!(!path.exists());
    }
    std::fs::write(&path, "of somebody").unwrap();
    assert!(answer(&place, texts).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"of somebody");
    for bad in ["acme.sock", "80", ""] {
        assert!(bad.parse::<Place>().is_err(), "{bad}");
    }
}

#[tokio::test]
async fn whatever_fails_the_one_there_was_stays() {
    let fake = Fake::start().await;
    let node = Node::start(&fake, None).await;
    node.get().await.unwrap();
    node.certs.reload().await.unwrap();
    let good = node.certs.current().unwrap().fingerprint.clone();
    let fails = async |why: &str| {
        let e = format!("{:#}", node.get().await.unwrap_err());
        assert!(e.contains(why), "{why}: {e}");
        node.certs.reload().await.unwrap();
        assert_eq!(node.certs.current().unwrap().fingerprint, good, "{why}");
        assert_eq!(node.proofs(), 0, "{why}");
    };
    for (bad, why) in [
        (Bad::AnotherKey, "do not go together"),
        (Bad::AnotherName, "for other names"),
        (Bad::AlreadyExpired, "not valid now"),
        (Bad::NotACertificate, "no certificate"),
        (Bad::StrangeName, "not in the order"),
        (Bad::StrangeToken, "not valid"),
        (Bad::Busy, "too many  certificates"),
        (Bad::Unencrypted, "not valid"),
        (Bad::NeedsAccount, "made beforehand"),
    ] {
        fake.book().bad = bad;
        fails(why).await;
    }
    fake.book().bad = Bad::No;
    // The names lead to another node, which was not asked to prove anything.
    let _other = Node::start(&fake, None).await;
    fails("node.example.com was not proved").await;
    fake.book().tls = Some(node.at);
    fake.book().terms = true;
    fails("https://authority.example.com/terms").await;
    fake.book().terms = false;
    fake.book().refuse = 100;
    fails("refuses every number").await;
}

#[tokio::test]
async fn insists_less_and_less_also_after_a_restart() {
    let fake = Fake::start().await;
    let node = Node::start(&fake, None).await;
    fake.book().bad = Bad::NeedsAccount;
    let mut clock = now() as i64;
    for (i, minutes) in [5, 20, 80, 320, 720, 720].into_iter().enumerate() {
        step(&node.certs, clock).await;
        assert_eq!(node.plan(), (i as u32 + 1, clock + minutes * 60));
        let asked = fake.requests();
        let again = certs(&node.folder, authority(&fake, false, None)).await;
        step(&again, clock + minutes * 60 - 1).await;
        assert_eq!(fake.requests(), asked);
        clock += minutes * 60;
    }
    // What the authority asks for counts if it is more.
    std::fs::remove_file(node.folder.0.join("acme/plan.json")).unwrap();
    fake.book().bad = Bad::Busy;
    step(&node.certs, clock).await;
    assert_eq!(node.plan(), (1, clock + 7200));
    // With another configuration it is tried at once, and so it is if the clock was wrong.
    fake.book().bad = Bad::NeedsAccount;
    let asked = fake.requests();
    let other = certs(&node.folder, authority(&fake, true, None)).await;
    step(&other, clock + 1).await;
    assert_eq!(fake.requests(), asked + 1);
    step(&other, clock - 90 * 86400).await;
    assert_eq!(fake.requests(), asked + 2);
}

#[tokio::test]
async fn somebody_can_ask_without_waiting_but_not_insist() {
    let fake = Fake::start().await;
    let node = Node::start(&fake, None).await;
    let clock = now() as i64;
    let ask = async |at: i64| match node.certs.clone().ask_now(at) {
        Ok(f) => f.await.map_err(|e| e.message),
        Err(e) => {
            assert_eq!(e.status, 409);
            Err(e.message)
        }
    };
    let view = |at: i64| node.certs.view(at)["authority"].clone();
    fake.book().bad = Bad::NeedsAccount;
    step(&node.certs, clock).await;
    step(&node.certs, clock + 300).await;
    assert_eq!(node.plan(), (2, clock + 1500));
    let v = view(clock + 301);
    assert_eq!((&v["due"], &v["next"], &v["failures"], &v["error"]["step"]), (&json!(true), &json!(clock + 1500), &json!(2), &json!("account")), "{v}");

    // Not twice in a minute, and failing does not make the tries of the node rarer.
    let asked = fake.requests();
    assert!(ask(clock + 330).await.unwrap_err().contains("a moment ago"));
    assert_eq!(fake.requests(), asked);
    assert!(ask(clock + 400).await.unwrap_err().contains("made beforehand"));
    assert_eq!(node.plan(), (2, clock + 400 + 1200));
    // What the authority asks for counts for everybody.
    fake.book().bad = Bad::Busy;
    assert!(ask(clock + 500).await.is_err());
    let asked = fake.requests();
    assert!(ask(clock + 500 + 7199).await.unwrap_err().contains("asks to wait"));
    assert_eq!(fake.requests(), asked);

    fake.book().bad = Bad::No;
    let clock = clock + 500 + 7200;
    let one = node.certs.clone().ask_now(clock).unwrap();
    // One at a time, and only from when it is asked until it ends.
    assert!(view(clock)["asking"] == true && ask(clock).await.unwrap_err().contains("already"));
    one.await.unwrap();
    let p = node.certs.current().unwrap();
    let v = view(clock);
    assert_eq!((&v["asking"], &v["due"], &v["error"], &v["next"]), (&json!(false), &json!(false), &Value::Null, &json!(p.ends - third(&p))), "{v}");
    let all = node.certs.view(clock);
    assert_eq!((&all["by"], &all["certificate"]["names"], &all["problem"]), (&json!("authority"), &json!(NAMES), &Value::Null), "{all}");
    let asked = fake.requests();
    assert!(ask(clock + 7200).await.unwrap_err().contains("still good"));
    assert_eq!(fake.requests(), asked);
    // Given up halfway, for example because the task was stopped: the next one may.
    let old = clock + 80 * 86400;
    drop(node.certs.clone().ask_now(old).unwrap());
    ask(old).await.unwrap();
}

#[tokio::test]
async fn each_failure_says_how_far_it_got() {
    let fake = Fake::start().await;
    let node = Node::start(&fake, None).await;
    let got = async || {
        let mut told = Told::default();
        node.certs.acme.as_ref().unwrap().get(&mut told).await.unwrap_err();
        told.step
    };
    for (bad, step) in [(Bad::NeedsAccount, "account"), (Bad::Busy, "order"), (Bad::StrangeName, "proof"), (Bad::AnotherName, "issue")] {
        fake.book().bad = bad;
        assert_eq!(got().await, step, "{bad:?}");
    }
    fake.book().bad = Bad::No;
    fake.book().tls = None;
    assert_eq!(got().await, "proof");
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let folder = Folder::new();
    let other = certs(&folder, authority(&fake, false, Some(taken.local_addr().unwrap()))).await;
    let mut told = Told::default();
    other.acme.as_ref().unwrap().get(&mut told).await.unwrap_err();
    assert_eq!(told.step, "listen");
    // An address of the examples, copied as it was.
    let example = Authority::new("https://192.0.2.1/dir", false, None, None, None, &NAMES.map(String::from)).unwrap();
    let mut told = Told::default();
    let e = certs(&folder, example).await.acme.as_ref().unwrap().get(&mut told).await.unwrap_err();
    assert!(told.step == "address" && e.to_string().starts_with("192.0.2.1 is not allowed"), "{} {e}", told.step);
    // Nobody is there.
    let gone = taken.local_addr().unwrap();
    drop(taken);
    let nobody = Authority::new(&format!("https://{gone}/dir"), false, None, Some(&fake.ca), None, &NAMES.map(String::from)).unwrap();
    let other = certs(&folder, nobody).await;
    let mut told = Told::default();
    other.acme.as_ref().unwrap().get(&mut told).await.unwrap_err();
    assert_eq!(told.step, "reach");
}

#[test]
fn settings_that_cannot_work_are_refused() {
    let new = |url: &str, mail: Option<&str>, names: &[&str]| Authority::new(url, false, mail.map(String::from), None, None, &names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
    let url = "https://authority.example.com/directory";
    assert_eq!(new(url, Some("admin@example.com"), &["B.example.com", "a.example.com", "b.example.com"]).unwrap().names, ["a.example.com", "b.example.com"]);
    for (url, mail, names) in [
        ("http://authority.example.com/directory", None, &["a.example.com"][..]),
        ("http://127.0.0.1/directory", None, &["a.example.com"]),
        ("authority", None, &["a.example.com"]),
        (url, None, &[]),
        (url, None, &["*.example.com"]),
        (url, None, &["192.0.2.1"]),
        (url, Some("nobody"), &["a.example.com"]),
        (url, Some("a@example.com?cc=b@example.com"), &["a.example.com"]),
    ] {
        assert!(new(url, mail, names).is_err(), "{url} {mail:?} {names:?}");
    }
}
