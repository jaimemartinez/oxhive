//! Signing in with a directory, against a small LDAP server of these tests, always over TLS, that
//! can also misbehave.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, header},
};
use oxhive_vm::{api, auth, manager::{Manager, Places}, modules::Modules, qemu::Tools, tasks::Tasks};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

/// Made up for these tests, like every other one here.
const READER: (&str, &str) = ("cn=reader,dc=example,dc=com", "reads, only for tests");
const ANA: &str = "the one of ana, for tests";
const EVE: &str = "the one of eve, for tests";
const OTHER_ADMIN: &str = "the one of another admin";

// ---- The LDAP server ----

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match body.len() {
        n @ 0..128 => out.push(n as u8),
        n => out.extend([&[0x84][..], &(n as u32).to_be_bytes()].concat()),
    }
    out.extend(body);
    out
}

fn number(b: &[u8]) -> usize {
    b.iter().fold(0, |n, x| n << 8 | *x as usize)
}

/// The parts of a value: tag and content.
fn parts(mut b: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = vec![];
    while !b.is_empty() {
        let (mut at, mut len) = (2, b[1] as usize);
        if len >= 128 {
            at += len - 128;
            len = number(&b[2..at]);
        }
        out.push((b[0], &b[at..at + len]));
        b = &b[at + len..];
    }
    out
}

fn string(b: &[u8]) -> String {
    String::from_utf8(b.to_vec()).unwrap()
}

/// One whole message, without its wrapping.
async fn message(s: &mut (impl AsyncRead + Unpin)) -> Option<Vec<u8>> {
    let mut head = [0; 2];
    s.read_exact(&mut head).await.ok()?;
    let mut len = head[1] as usize;
    if len >= 128 {
        let mut more = vec![0; len - 128];
        s.read_exact(&mut more).await.ok()?;
        len = number(&more);
    }
    let mut body = vec![0; len];
    s.read_exact(&mut body).await.ok()?;
    Some(body)
}

fn answer(id: &[u8], op: u8, code: u8, text: &str) -> Vec<u8> {
    tlv(0x30, &[tlv(2, id), tlv(op, &[tlv(10, &[code]), tlv(4, b""), tlv(4, text.as_bytes())].concat())].concat())
}

#[derive(Clone)]
struct Entry {
    dn: String,
    password: Option<&'static str>,
    attributes: Vec<(&'static str, Vec<u8>)>,
}

impl Entry {
    fn new(dn: &str, password: Option<&'static str>, attributes: &[(&'static str, &str)]) -> Self {
        Self { dn: dn.into(), password, attributes: attributes.iter().map(|(k, v)| (*k, v.as_bytes().to_vec())).collect() }
    }

    fn has(&self, name: &str, value: &[u8]) -> bool {
        self.attributes.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && v.eq_ignore_ascii_case(value))
    }
}

fn matches((tag, body): (u8, &[u8]), e: &Entry, all: &[Entry]) -> bool {
    if tag == 0x87 {
        return body.eq_ignore_ascii_case(b"objectClass") || e.attributes.iter().any(|(k, _)| k.as_bytes().eq_ignore_ascii_case(body));
    }
    let inner = parts(body);
    match tag {
        0xa0 => inner.iter().all(|f| matches(*f, e, all)),
        0xa1 => inner.iter().any(|f| matches(*f, e, all)),
        0xa2 => !matches(inner[0], e, all),
        0xa3 => e.has(&string(inner[0].1), inner[1].1),
        // Groups inside groups, like Active Directory.
        0xa9 => {
            assert_eq!(inner[0].1, b"1.2.840.113556.1.4.1941");
            let (name, value) = (string(inner[1].1), inner[2].1);
            e.has(&name, value) || all.iter().any(|g| g.has(&name, value) && e.has(&name, g.dn.as_bytes()))
        }
        _ => panic!("a filter that nobody should ask: {tag:x}"),
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Bad {
    #[default]
    No,
    /// It takes the connection and says nothing.
    Hang,
    /// Not LDAP, once it is encrypted.
    Garbage,
    /// A message with another shape than it should have.
    Broken,
    NoStartTls,
    /// More than what was asked.
    Everything,
}

#[derive(Default)]
struct Ldap {
    port: u16,
    ca: String,
    entries: Mutex<Vec<Entry>>,
    bad: Mutex<Bad>,
    /// Name and password, in order, also the ones that are not good.
    binds: Mutex<Vec<(String, String)>>,
}

impl Ldap {
    /// With a certificate for that name, from an authority of its own.
    async fn start(name: &str) -> Arc<Self> {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let (ca, issuer) = (p.self_signed(&ca_key).unwrap().pem(), rcgen::Issuer::from_params(&p, &ca_key));
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec![name.into()]).unwrap().signed_by(&key, &issuer).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()))
            .unwrap();
        let (tls, l) = (TlsAcceptor::from(Arc::new(config)), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        let this = Arc::new(Self { port: l.local_addr().unwrap().port(), ca, ..Default::default() });
        let me = this.clone();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = l.accept().await.unwrap();
                tokio::spawn(me.clone().receive(tcp, tls.clone()));
            }
        });
        this
    }

    async fn receive(self: Arc<Self>, mut tcp: tokio::net::TcpStream, tls: TlsAcceptor) {
        let bad = *self.bad.lock().unwrap();
        if bad == Bad::Hang {
            std::future::pending::<()>().await;
        }
        // The first byte tells a handshake of TLS from a message of LDAP.
        let mut first = [0];
        if tcp.peek(&mut first).await.is_err() {
            return;
        }
        if first[0] == 0x30 {
            let Some(m) = message(&mut tcp).await else { return };
            let m = parts(&m);
            // Only this may go without encryption.
            if (m[1].0, parts(m[1].1)[0].1) != (0x77, &b"1.3.6.1.4.1.1466.20037"[..]) {
                self.binds.lock().unwrap().push(("without encryption".into(), String::new()));
                return;
            }
            let _ = tcp.write_all(&answer(m[0].1, 0x78, if bad == Bad::NoStartTls { 52 } else { 0 }, "")).await;
        }
        if let Ok(s) = tls.accept(tcp).await {
            self.serve(s).await;
        }
    }

    fn url(&self) -> String {
        format!("ldaps://127.0.0.1:{}", self.port)
    }

    fn be(&self, bad: Bad) {
        *self.bad.lock().unwrap() = bad;
    }

    fn change(&self, dn: &str, f: impl Fn(&mut Entry)) {
        let mut all = self.entries.lock().unwrap();
        f(all.iter_mut().find(|e| e.dn == dn).unwrap());
    }

    /// The ones since the last time.
    fn binds(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.binds.lock().unwrap())
    }

    async fn serve(&self, mut s: impl AsyncRead + AsyncWrite + Unpin) {
        let mut reader = false;
        while let Some(m) = message(&mut s).await {
            let m = parts(&m);
            let (id, (op, body)) = (m[0].1, m[1]);
            let bad = *self.bad.lock().unwrap();
            let out = match op {
                _ if bad == Bad::Garbage => "HTTP/1.1 400 Bad Request\r\n".repeat(10).into_bytes(),
                _ if bad == Bad::Broken => tlv(0x30, &[tlv(2, id), tlv(op + 1, &tlv(4, b"?"))].concat()),
                0x60 => {
                    let b = parts(body);
                    let (dn, password) = (string(b[1].1), string(b[2].1));
                    self.binds.lock().unwrap().push((dn.clone(), password.clone()));
                    let known = self.entries.lock().unwrap().iter().any(|e| e.dn == dn && e.password == Some(password.as_str()));
                    // Like many servers: without a password it is a visit of nobody, and it says yes.
                    let good = known || password.is_empty();
                    reader = known && dn == READER.0;
                    answer(id, 0x61, if good { 0 } else { 49 }, if good { "" } else { "80090308: LdapErr: DSID-0C09041C, comment: AcceptSecurityContext error, data 52e, v4563" })
                }
                0x63 if !reader => answer(id, 0x65, 1, "bind first"),
                0x63 => self.search(id, body, bad),
                _ => return,
            };
            if s.write_all(&out).await.is_err() || s.flush().await.is_err() {
                return;
            }
        }
    }

    fn search(&self, id: &[u8], body: &[u8], bad: Bad) -> Vec<u8> {
        let b = parts(body);
        let (base, scope, most, filter) = (string(b[0].1), b[1].1[0], number(b[3].1), b[6]);
        let wanted: Vec<String> = parts(b[7].1).iter().map(|a| string(a.1)).collect();
        let all = self.entries.lock().unwrap();
        let under = |dn: &str| if scope == 0 { dn.eq_ignore_ascii_case(&base) } else { dn.to_lowercase().ends_with(&base.to_lowercase()) };
        if !all.iter().any(|e| e.dn.eq_ignore_ascii_case(&base)) {
            return answer(id, 0x65, 32, "");
        }
        let found: Vec<_> = all.iter().filter(|e| bad == Bad::Everything || under(&e.dn) && matches(filter, e, &all)).collect();
        let cut = found.len() > most && bad != Bad::Everything;
        let mut out = vec![];
        for e in found.iter().take(if cut { most } else { found.len() }) {
            let mut attributes = vec![];
            for (k, v) in e.attributes.iter().filter(|(k, _)| wanted.iter().any(|w| w.eq_ignore_ascii_case(k))) {
                attributes.extend(tlv(0x30, &[tlv(4, k.as_bytes()), tlv(0x31, &tlv(4, v))].concat()));
            }
            out.extend(tlv(0x30, &[tlv(2, id), tlv(0x64, &[tlv(4, e.dn.as_bytes()), tlv(0x30, &attributes)].concat())].concat()));
        }
        // To another server, which is never to be followed.
        out.extend(tlv(0x30, &[tlv(2, id), tlv(0x73, &tlv(4, b"ldap://192.0.2.1/dc=other"))].concat()));
        out.extend(answer(id, 0x65, if cut { 4 } else { 0 }, ""));
        out
    }
}

fn staff(name: &str) -> String {
    format!("uid={name},ou=staff,dc=example,dc=com")
}

fn group(name: &str) -> String {
    format!("cn={name},ou=groups,dc=example,dc=com")
}

/// Ana operates and Eve only looks; Bo is in no group with a rule.
fn people() -> Vec<Entry> {
    let person = |name: &str, password, id: &str| Entry::new(&staff(name), Some(password), &[("uid", name), ("entryUUID", id)]);
    let with = |name: &str, who: &str| Entry::new(&group(name), None, &[("member", &staff(who))]);
    vec![
        Entry::new("ou=staff,dc=example,dc=com", None, &[]),
        Entry::new("ou=groups,dc=example,dc=com", None, &[]),
        Entry::new(READER.0, Some(READER.1), &[]),
        person("ana", ANA, "a-1"),
        person("eve", EVE, "e-1"),
        person("bo", "the one of bo, for tests", "b-1"),
        // The same name as somebody who is already on the node.
        person("admin", OTHER_ADMIN, "x-1"),
        with("ops", "ana"),
        with("staff", "eve"),
        with("chiefs", "admin"),
        with("others", "bo"),
    ]
}

// ---- Oxhive ----

type Reply = (u16, Value, Option<String>);

struct Server {
    app: Router,
    auth: Arc<auth::Auth>,
    tasks: Arc<Tasks>,
    ldap: Arc<Ldap>,
    data: PathBuf,
    admin: String,
    password: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// Written in another way than the directory does.
fn rule(name: &str, role: &str) -> Value {
    json!({ "group": format!("CN={name}, OU=groups, DC=example, DC=com"), "access": { "role": role, "vms": null } })
}

impl Server {
    async fn bare(ldap: Arc<Ldap>) -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-ldap-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (auth, password) = auth::Auth::load(&data).unwrap();
        let places = Places { first: data.join("backups"), first_key: None, second: None };
        let manager = Manager::with_backups(data.clone(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let (auth, tasks) = (Arc::new(auth), Arc::new(Tasks::load(data.join("tasks.jsonl"))));
        let app = api::router(api::App { manager, tasks: tasks.clone(), auth: auth.clone(), modules: Arc::new(modules) });
        let mut s = Self { app, auth, tasks, ldap, data, admin: String::new(), password: password.unwrap() };
        s.admin = s.send(2, "", "POST", "/login", json!({ "user": "admin", "password": s.password })).await.2.unwrap();
        s
    }

    async fn new() -> Self {
        let ldap = Ldap::start("127.0.0.1").await;
        *ldap.entries.lock().unwrap() = people();
        let s = Self::bare(ldap).await;
        s.set(|_| {}).await;
        s
    }

    fn config(&self) -> Value {
        json!({ "enabled": true, "name": "Example", "kind": "other", "servers": [self.ldap.url()], "account": READER.0, "secret": READER.1, "base": "ou=staff,dc=example,dc=com",
            "groups_base": "ou=groups,dc=example,dc=com", "login": "uid", "id": "entryUUID", "filter": "", "rules": [rule("chiefs", "administrator"), rule("ops", "operator"), rule("staff", "viewer")],
            "session_hours": 12, "ca": self.ldap.ca })
    }

    fn with(&self, change: impl FnOnce(&mut Value)) -> Value {
        let mut c = self.config();
        change(&mut c);
        c
    }

    async fn set(&self, change: impl FnOnce(&mut Value)) {
        let (status, body, _) = self.call(&self.admin, "PUT", "/directory", self.with(change)).await;
        assert_eq!(status, 204, "{body}");
    }

    /// The status, the body and the session, if it gives one.
    async fn send(&self, ip: u8, cookie: &str, method: &str, path: &str, body: Value) -> Reply {
        let r = Request::builder().method(method).uri(format!("/api{path}")).header("cookie", cookie).header("content-type", "application/json").header(api::CSRF_HEADER, "1");
        let r = r.body(if body.is_null() { Body::empty() } else { Body::from(body.to_string()) }).unwrap();
        let res = self.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, ip], 1)))).oneshot(r).await.unwrap();
        let status = res.status().as_u16();
        let session = res.headers().get(header::SET_COOKIE).map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), session)
    }

    async fn call(&self, cookie: &str, method: &str, path: &str, body: Value) -> Reply {
        self.send(1, cookie, method, path, body).await
    }

    async fn login_from(&self, ip: u8, user: &str, password: &str) -> Reply {
        self.send(ip, "", "POST", "/login", json!({ "user": user, "password": password, "directory": true })).await
    }

    async fn login(&self, user: &str, password: &str) -> Reply {
        self.login_from(3, user, password).await
    }

    async fn enters(&self, user: &str, password: &str) -> String {
        let (status, body, session) = self.login(user, password).await;
        assert_eq!(status, 200, "{body} {}", self.problem().await);
        session.unwrap()
    }

    /// The name and the role of a session, or that it is over.
    async fn who(&self, session: &str) -> Option<(String, String)> {
        let (status, me, _) = self.call(session, "GET", "/me", Value::Null).await;
        (status == 200).then(|| (me["user"].as_str().unwrap().into(), me["access"]["role"].as_str().unwrap().into()))
    }

    async fn problem(&self) -> String {
        self.call(&self.admin, "GET", "/directory", Value::Null).await.1["problem"]["text"].as_str().unwrap_or_default().into()
    }

    async fn look_again(&self) -> anyhow::Result<()> {
        self.auth.look_again(&self.tasks.audit).await
    }

    async fn check(&self, person: &str, change: impl FnOnce(&mut Value)) -> Value {
        let (status, body, _) = self.call(&self.admin, "POST", "/directory/check", json!({ "settings": self.with(change), "person": person })).await;
        assert_eq!(status, 200, "{body}");
        body
    }

    /// What the check says of the first server.
    async fn first(&self, change: impl FnOnce(&mut Value)) -> String {
        let v = self.check("", change).await;
        assert_eq!(v["steps"][0]["state"], "failed", "{v}");
        v["steps"][0]["text"].as_str().unwrap().into()
    }
}

fn is(name: &str, role: &str) -> Option<(String, String)> {
    Some((name.into(), role.into()))
}

#[tokio::test]
async fn the_groups_decide_who_comes_in_and_as_what() {
    let s = Server::new().await;
    assert_eq!(s.call("", "GET", "/login/directory", Value::Null).await.1, json!({ "name": "Example" }), "nothing else for whoever is outside");
    let ana = s.enters("ana", ANA).await;
    assert_eq!(s.who(&ana).await, is("ana", "operator"));
    assert_eq!(s.who(&s.enters("eve", EVE).await).await, is("eve", "viewer"));
    // Whoever has the name of somebody who was here is not them.
    let (_, body, other) = s.login("admin", OTHER_ADMIN).await;
    assert_eq!(body["user"], "admin-2");
    let other = other.unwrap();
    assert_eq!(s.who(&other).await, is("admin-2", "administrator"));
    // The one with a password of here has to stay, although there is another administrator.
    let (status, body, _) = s.call(&other, "PUT", "/users/admin", json!({ "access": { "role": "viewer", "vms": null }, "disabled": false })).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(s.call(&other, "DELETE", "/users/admin", Value::Null).await.0, 409);

    let (status, body, session) = s.login("bo", "the one of bo, for tests").await;
    assert_eq!((status, session), (403, None), "{body}");
    s.ldap.binds();
    // All of these look the same from outside.
    let long = "x".repeat(2000);
    for (user, password) in [("ana", EVE), ("ana", ""), ("ana", "\0"), ("ana", &long), ("nobody", ANA), ("", ANA)] {
        assert_eq!(s.login(user, password).await.0, 401, "{user}");
    }
    let binds = s.ldap.binds();
    assert!(binds.iter().all(|(_, p)| !p.is_empty()), "that would be a visit of nobody, which it accepts");
    assert_eq!(binds.iter().filter(|(dn, _)| dn != READER.0).count(), 2, "one for ana and one for nobody, so that both take the same: {binds:?}");
    // A disabled user of here does not come in, whatever the groups say.
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", json!({ "access": { "role": "operator", "vms": null }, "disabled": true })).await.0, 204);
    assert_eq!(s.who(&ana).await, None);
    assert_eq!(s.login_from(4, "ana", ANA).await.0, 403);
}

#[tokio::test]
async fn what_is_typed_is_never_part_of_the_question() {
    let s = Server::new().await;
    for (i, user) in ["*", "an*", "ana)(uid=*", "x)(|(uid=ana)", "ana\\2a", "*)(uid=*))(|(uid=*", "uid=ana,ou=staff,dc=example,dc=com"].iter().enumerate() {
        assert_eq!(s.login_from(10 + i as u8, user, ANA).await.0, 401, "{user:?}");
    }
    assert_eq!(s.login(" ana ", ANA).await.0, 200);
    // Two people with the same name are nobody.
    s.ldap.change(&staff("eve"), |e| e.attributes[0].1 = b"ana".to_vec());
    let (status, body, _) = s.login("ana", ANA).await;
    assert_eq!(status, 503, "{body}");
    assert!(!body.to_string().contains("several") && s.problem().await.contains("several accounts"), "the reason is for the administrators");
}

#[tokio::test]
async fn each_password_goes_only_where_it_belongs() {
    let s = Server::new().await;
    s.enters("ana", ANA).await;
    s.ldap.binds();
    // Without choosing the directory, nothing is asked of it.
    assert_eq!(s.send(5, "", "POST", "/login", json!({ "user": "ana", "password": ANA })).await.0, 401);
    assert_eq!(s.send(5, "", "POST", "/login", json!({ "user": "admin", "password": s.password })).await.0, 200);
    assert!(s.ldap.binds().is_empty());
    // And the password of here is worth nothing there.
    assert_eq!(s.login("admin", &s.password).await.0, 401);
    // That of a person is left nowhere, right or wrong, and that of the account only in its file.
    let wrong = "a wrong one for eve";
    s.login("eve", wrong).await;
    let (mut seen, mut folders) = (0, vec![s.data.clone()]);
    while let Some(d) = folders.pop() {
        for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if e.is_dir() {
                folders.push(e);
                continue;
            }
            let text = String::from_utf8_lossy(&std::fs::read(&e).unwrap()).into_owned();
            assert!(!text.contains(ANA) && !text.contains(wrong), "{}", e.display());
            assert_eq!(text.contains(READER.1), e.ends_with("directory.json"), "{}", e.display());
            seen += 1;
        }
    }
    assert!(seen > 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(s.data.join("directory.json")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn whoever_leaves_the_directory_loses_the_session() {
    let s = Server::new().await;
    let (ana, eve, chief) = (s.enters("ana", ANA).await, s.enters("eve", EVE).await, s.enters("admin", OTHER_ADMIN).await);
    s.look_again().await.unwrap();
    assert_eq!(s.who(&ana).await, is("ana", "operator"));
    // Another group, without signing in again.
    s.ldap.change(&group("ops"), |e| e.attributes.clear());
    s.ldap.change(&group("staff"), |e| e.attributes.push(("member", staff("ana").to_uppercase().into_bytes())));
    // Disabled there, and removed.
    s.ldap.change(&staff("eve"), |e| e.attributes.push(("nsAccountLock", b"TRUE".to_vec())));
    s.ldap.entries.lock().unwrap().retain(|e| e.dn != staff("admin"));
    s.look_again().await.unwrap();
    assert_eq!(s.who(&ana).await, is("ana", "viewer"));
    assert_eq!((s.who(&eve).await, s.who(&chief).await), (None, None));
    assert!(s.who(&s.admin).await.is_some(), "a password of here has nothing to do with it");
    assert_eq!(s.login("eve", EVE).await.0, 401);
    // Somebody new with the name of who left is somebody else.
    let new = "a new person, for tests";
    s.ldap.entries.lock().unwrap().push(Entry::new(&staff("admin"), Some(new), &[("uid", "admin"), ("entryUUID", "x-2")]));
    let (_, body, third) = s.login("admin", new).await;
    assert_eq!(body["user"], "admin-3");
    // A directory that does not answer changes nothing by itself: the time runs.
    s.ldap.be(Bad::Garbage);
    assert!(s.look_again().await.is_err());
    assert!(s.who(&ana).await.is_some());
    s.ldap.be(Bad::No);
    // Without any rule left for them.
    s.ldap.change(&group("staff"), |e| e.attributes.clear());
    s.look_again().await.unwrap();
    assert_eq!(s.who(&ana).await, None);
    assert!(s.who(&third.unwrap()).await.is_some());

    let (_, log, _) = s.call(&s.admin, "GET", "/audit", Value::Null).await;
    let texts: Vec<&str> = log["items"].as_array().unwrap().iter().map(|e| e["text"].as_str().unwrap()).collect();
    assert_eq!(texts.iter().filter(|t| t.starts_with("Oxhive changed the access of user")).count(), 4, "{texts:?}");
    assert!(texts.contains(&"ana logged in with the directory") && texts.contains(&"Somebody could not log in with the directory"), "{texts:?}");
}

#[tokio::test]
async fn nothing_is_said_without_a_good_certificate() {
    let s = Server::new().await;
    let unknown = "authority this server does not know";
    assert!(s.first(|c| c["ca"] = json!("")).await.contains(unknown));
    let other = Ldap::start("dc1.example.com").await;
    let why = s.first(|c| (c["servers"], c["ca"]) = (json!([other.url()]), json!(other.ca))).await;
    assert!(why.contains("another name"), "{why}");
    let plain = s.ldap.url().replace("ldaps", "ldap");
    let why = s.first(|c| (c["servers"], c["ca"]) = (json!([plain]), json!(""))).await;
    assert!(why.contains(unknown), "after StartTLS too: {why}");
    s.ldap.be(Bad::NoStartTls);
    let why = s.first(|c| c["servers"] = json!([plain])).await;
    assert!(why.contains("does not accept StartTLS"), "{why}");
    assert!(s.ldap.binds().is_empty() && other.binds().is_empty(), "no password was sent");
    s.ldap.be(Bad::No);
    s.set(|c| c["servers"] = json!([plain])).await;
    s.enters("ana", ANA).await;
}

#[tokio::test]
async fn a_server_that_misbehaves_lets_nobody_in() {
    let s = Server::new().await;
    let ana = s.enters("ana", ANA).await;
    for bad in [Bad::Garbage, Bad::Broken, Bad::Everything, Bad::Hang] {
        s.ldap.be(bad);
        let (status, body, session) = tokio::time::timeout(Duration::from_secs(20), s.login("ana", ANA)).await.unwrap();
        assert!(status >= 500 && session.is_none(), "{status} {body}");
    }
    // Another one answers in its place, only if the first one does not.
    let second = Ldap::start("127.0.0.1").await;
    *second.entries.lock().unwrap() = people();
    s.set(|c| (c["servers"], c["ca"]) = (json!([s.ldap.url(), second.url()]), json!(format!("{}{}", s.ldap.ca, second.ca)))).await;
    assert_eq!(s.who(&ana).await, None, "other settings, other sessions");
    s.enters("ana", ANA).await;
    assert_eq!(second.binds().len(), 2);
    s.ldap.be(Bad::No);
    s.ldap.change(READER.0, |e| e.password = None);
    assert_eq!(s.login("ana", ANA).await.0, 503);
    assert!(second.binds().is_empty(), "an account that is refused is not tried everywhere, or it would be locked");
    assert!(s.problem().await.contains("does not accept the account"));
}

#[tokio::test]
async fn guessing_ends_soon_and_does_not_reach_the_directory() {
    let s = Server::new().await;
    for i in 0..12 {
        assert_eq!(s.login("ana", "guess").await.0, if i < 8 { 401 } else { 429 });
    }
    assert_eq!(s.ldap.binds().iter().filter(|(_, p)| p == "guess").count(), 8);
    assert_eq!(s.login("ana", ANA).await.0, 429);
}

#[tokio::test]
async fn active_directory() {
    let ldap = Ldap::start("127.0.0.1").await;
    // The first one can be read as text, like some of the real ones.
    let ids = [*b"0123456789abcdef", [0xff, 0x2a, 0x28, 0x29, 0x5c, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]];
    let dn = |name: &str| format!("CN={name} Example\\, Ltd (1),OU=staff,DC=example,DC=com");
    let person = |name: &str, password, id: [u8; 16], flags: &str| {
        let mut e = Entry::new(&dn(name), Some(password), &[("userAccountControl", flags), ("sAMAccountName", name), ("objectClass", "user"), ("objectCategory", "person"), ("userPrincipalName", &format!("{name}@example.com"))]);
        e.attributes.push(("objectGUID", id.to_vec()));
        e
    };
    let with = |name: &str, member: &str| Entry::new(&group(name), None, &[("objectClass", "group"), ("member", member)]);
    *ldap.entries.lock().unwrap() = vec![
        Entry::new("DC=example,DC=com", None, &[]),
        Entry::new(READER.0, Some(READER.1), &[]),
        person("Ana", ANA, ids[0], "512"),
        person("Eve", EVE, ids[1], "514"),
        with("team", &dn("Ana")),
        // Only through the other one.
        with("ops", &group("team")),
        with("chiefs", &dn("Eve")),
    ];
    let s = Server::bare(ldap).await;
    let active = |c: &mut Value| (c["kind"], c["base"], c["groups_base"], c["login"], c["id"]) = (json!("active"), json!("dc=example,dc=com"), json!(""), json!("sAMAccountName"), json!(""));
    s.set(active).await;
    for name in ["ana", "EXAMPLE\\ana", "ana@example.com"] {
        assert_eq!(s.who(&s.enters(name, ANA).await).await, is("ana", "operator"), "{name}");
    }
    let ana = s.enters("ana", ANA).await;
    assert_eq!(s.login("eve", EVE).await.0, 401);
    assert!(s.problem().await.contains("disabled there"));
    let v = s.check("Eve", active).await;
    assert_eq!(v["groups"], json!([group("chiefs")]));
    assert!(v["steps"].to_string().contains("disabled there"), "{v}");
    s.ldap.change(&dn("Eve"), |e| e.attributes[0].1 = b"512".to_vec());
    let eve = s.enters("eve", EVE).await;
    s.look_again().await.unwrap();
    assert!(s.who(&ana).await.is_some() && s.who(&eve).await.is_some());
    // What cannot be known is not a yes.
    s.ldap.change(&dn("Ana"), |e| drop(e.attributes.remove(0)));
    assert_eq!(s.login("ana", ANA).await.0, 503);
    assert!(s.problem().await.contains("userAccountControl"));
}

#[tokio::test]
async fn the_settings_are_only_for_administrators_and_keep_the_secret() {
    let s = Server::new().await;
    let ana = s.enters("ana", ANA).await;
    let trial = json!({ "settings": s.config(), "person": "" });
    for (method, path, body) in [("GET", "/directory", Value::Null), ("PUT", "/directory", s.config()), ("DELETE", "/directory", Value::Null), ("POST", "/directory/check", trial)] {
        assert_eq!(s.call(&ana, method, path, body.clone()).await.0, 403, "{method} {path}");
        assert_eq!(s.call("", method, path, body).await.0, 401, "{method} {path}");
    }
    let (_, v, _) = s.call(&s.admin, "GET", "/directory", Value::Null).await;
    assert!(!v.to_string().contains(READER.1) && v["config"]["secret_set"] == true, "{v}");
    let at = |r: &Value| format!("/directory?revision={}", r.as_str().unwrap());
    assert_eq!(s.call(&s.admin, "PUT", &at(&json!("0")), s.config()).await.0, 409, "somebody else changed it");
    let v = s.check("ana", |c| c["secret"] = Value::Null).await;
    assert_eq!((&v["groups"], &v["access"]["role"]), (&json!([group("ops")]), &json!("operator")), "{v}");
    // The secret does not follow to another server.
    let thief = Ldap::start("127.0.0.1").await;
    for body in [
        s.with(|c| (c["secret"], c["servers"]) = (Value::Null, json!([thief.url()]))),
        s.with(|c| (c["secret"], c["servers"]) = (Value::Null, json!([s.ldap.url(), thief.url()]))),
        s.with(|c| (c["secret"], c["ca"]) = (Value::Null, json!(thief.ca))),
        s.with(|c| c["filter"] = json!("(a=b))(|(c=d)")),
        s.with(|c| c["servers"] = json!(["http://127.0.0.1"])),
        s.with(|c| c["rules"] = json!([rule("ops", "viewer"), { "group": group("ops"), "access": { "role": "viewer", "vms": [] } }])),
    ] {
        assert_eq!(s.call(&s.admin, "PUT", "/directory", body.clone()).await.0, 400, "{body}");
        assert_eq!(s.call(&s.admin, "POST", "/directory/check", json!({ "settings": body })).await.0, 400);
    }
    assert!(thief.binds().is_empty());
    assert!(s.who(&ana).await.is_some(), "nothing changed");
    s.set(|c| (c["filter"], c["secret"]) = (json!("(!(uid=ana))"), Value::Null)).await;
    assert_eq!(s.who(&ana).await, None);
    assert_eq!(s.login("ana", ANA).await.0, 401, "the filter leaves her out");
    let v = s.call(&s.admin, "GET", "/directory", Value::Null).await.1;
    assert_eq!(s.call(&s.admin, "PUT", &at(&v["revision"]), s.config()).await.0, 204);
    let eve = s.enters("eve", EVE).await;
    assert_eq!(s.call(&s.admin, "DELETE", "/directory", Value::Null).await.0, 204);
    assert_eq!((s.who(&eve).await, s.login("eve", EVE).await.0), (None, 404));
    assert_eq!(s.call("", "GET", "/login/directory", Value::Null).await.1, Value::Null);
    // A damaged file closes this door and no other.
    let file = s.data.join("directory.json");
    assert!(!file.exists());
    std::fs::write(file, "{").unwrap();
    let (auth, _) = auth::Auth::load(&s.data).unwrap();
    assert_eq!((auth.directory.public(), &auth.directory.view().unwrap()["damaged"]), (Value::Null, &json!(true)));
    assert!(auth.exists("admin"));
}
