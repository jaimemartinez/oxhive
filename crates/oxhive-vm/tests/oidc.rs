//! Signing in with the company account, against a fake provider on this machine that can also lie.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair as RsaKey, KeySize};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair, RSA_PKCS1_SHA256};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Form, Query, State, connect_info::MockConnectInfo},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, KeyInit, Mac};
use oxhive_vm::{api, auth, manager::{Manager, Places}, modules::Modules, nodes::Peer, qemu::Tools, remote, tasks::{Tasks, now}, users::Role, users_totp as totp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;
use url::Url;

const PASSWORD: &str = "only for these tests";
const SECRET: &str = "a secret: only/for+these tests";
const OWN: &str = "http://127.0.0.1:8080";
const CALLBACK: &str = "http://127.0.0.1:8080/api/login/company/callback";

// ---- The fake provider ----

#[derive(Clone, Copy, Default, PartialEq)]
enum Sign {
    #[default]
    Rsa,
    Ec,
    /// HMAC with this as its key.
    Hmac(&'static str),
    HmacOfPublicKey,
    Nothing,
    /// RSA with a key that is not published.
    Stranger,
}

/// What each answer looks like when it is not the right one.
#[derive(Clone, Default)]
enum Bad {
    #[default]
    No,
    Hang,
    Huge,
    Redirect(String),
    Text(&'static str),
}

#[derive(Default)]
struct Lies {
    claims: Value,
    header: Value,
    sign: Sign,
    discovery: Value,
    at: HashMap<&'static str, Bad>,
    /// Published besides the good ones.
    keys: Vec<Value>,
    date: Option<&'static str>,
    refuses_redirect: bool,
}

struct Grant {
    nonce: String,
    challenge: String,
    redirect: String,
    person: Value,
}

struct Idp {
    url: String,
    rsa: RsaKey,
    stranger: RsaKey,
    ec: EcdsaKeyPair,
    lies: Mutex<Lies>,
    codes: Mutex<HashMap<String, Grant>>,
    used: Mutex<HashSet<String>>,
    hits: Mutex<HashMap<&'static str, u32>>,
}

fn modulus(k: &RsaKey) -> Vec<u8> {
    // SEQUENCE { INTEGER n, INTEGER e }, with 2048 bits.
    k.public_key().as_ref()[9..265].to_vec()
}

fn merge(into: &mut Value, with: &Value) {
    for (k, v) in with.as_object().into_iter().flatten() {
        into[k] = v.clone();
    }
}

impl Idp {
    async fn start() -> Arc<Self> {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let this = Arc::new(Self {
            url: format!("http://127.0.0.1:{}/realm", l.local_addr().unwrap().port()),
            rsa: RsaKey::generate(KeySize::Rsa2048).unwrap(),
            stranger: RsaKey::generate(KeySize::Rsa2048).unwrap(),
            ec: EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap(),
            lies: Default::default(),
            codes: Default::default(),
            used: Default::default(),
            hits: Default::default(),
        });
        let app = Router::new()
            .route("/realm/.well-known/openid-configuration", get(async |State(i): State<Arc<Idp>>| i.answer("discovery", i.discovery()).await))
            .route("/realm/keys", get(async |State(i): State<Arc<Idp>>| i.answer("keys", i.keys()).await))
            .route("/realm/token", post(token))
            .route("/realm/authorize", get(authorize))
            .fallback(async |State(i): State<Arc<Idp>>| (StatusCode::NOT_FOUND, i.answer("elsewhere", json!({})).await))
            .with_state(this.clone());
        tokio::spawn(async move { axum::serve(l, app).await });
        this
    }

    fn lie(&self, f: impl FnOnce(&mut Lies)) {
        let mut l = Lies::default();
        f(&mut l);
        *self.lies.lock().unwrap() = l;
    }

    fn hits(&self, what: &str) -> u32 {
        self.hits.lock().unwrap().get(what).copied().unwrap_or(0)
    }

    async fn answer(&self, what: &'static str, good: Value) -> Response {
        *self.hits.lock().unwrap().entry(what).or_default() += 1;
        let (bad, date) = {
            let l = self.lies.lock().unwrap();
            (l.at.get(what).cloned().unwrap_or_default(), l.date)
        };
        let mut r = match bad {
            Bad::No => axum::Json(good).into_response(),
            Bad::Hang => std::future::pending().await,
            Bad::Huge => " ".repeat(5 << 20).into_response(),
            Bad::Redirect(to) => (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response(),
            Bad::Text(t) => t.into_response(),
        };
        if let Some(d) = date {
            r.headers_mut().insert(header::DATE, d.parse().unwrap());
        }
        r
    }

    fn discovery(&self) -> Value {
        let u = &self.url;
        let mut d = json!({ "issuer": u, "authorization_endpoint": format!("{u}/authorize?tenant=1"), "token_endpoint": format!("{u}/token"), "jwks_uri": format!("{u}/keys"),
            "response_types_supported": ["code"], "code_challenge_methods_supported": ["S256"] });
        merge(&mut d, &self.lies.lock().unwrap().discovery);
        d
    }

    fn keys(&self) -> Value {
        let point = self.ec.public_key().as_ref();
        let mut keys = vec![
            json!({ "kty": "RSA", "kid": "rsa", "use": "sig", "alg": "RS256", "n": B64.encode(modulus(&self.rsa)), "e": "AQAB" }),
            json!({ "kty": "EC", "kid": "ec", "crv": "P-256", "x": B64.encode(&point[1..33]), "y": B64.encode(&point[33..]) }),
            json!({ "kty": "RSA", "kid": "other", "use": "enc", "n": B64.encode(modulus(&self.stranger)), "e": "AQAB" }),
            json!({ "kty": "strange" }),
        ];
        keys.extend(self.lies.lock().unwrap().keys.clone());
        json!({ "keys": keys })
    }

    fn sign(&self, person: &Value, nonce: &str) -> String {
        let l = self.lies.lock().unwrap();
        let mut claims = json!({ "iss": self.url, "aud": "oxhive id", "nonce": nonce, "iat": now(), "exp": now() + 300 });
        merge(&mut claims, person);
        merge(&mut claims, &l.claims);
        let mut head = match l.sign {
            Sign::Rsa | Sign::Stranger => json!({ "alg": "RS256", "kid": "rsa" }),
            Sign::Ec => json!({ "alg": "ES256", "kid": "ec" }),
            Sign::Hmac(_) | Sign::HmacOfPublicKey => json!({ "alg": "HS256", "kid": "rsa" }),
            Sign::Nothing => json!({ "alg": "none" }),
        };
        merge(&mut head, &l.header);
        let text = format!("{}.{}", B64.encode(head.to_string()), B64.encode(claims.to_string()));
        let rsa = |k: &RsaKey| {
            let mut out = vec![0; k.public_modulus_len()];
            k.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), text.as_bytes(), &mut out).unwrap();
            out
        };
        let hmac = |k: &[u8]| Hmac::<Sha256>::new_from_slice(k).unwrap().chain_update(text.as_bytes()).finalize().into_bytes().to_vec();
        let signature = match l.sign {
            Sign::Rsa => rsa(&self.rsa),
            Sign::Stranger => rsa(&self.stranger),
            Sign::Ec => self.ec.sign(&SystemRandom::new(), text.as_bytes()).unwrap().as_ref().to_vec(),
            Sign::Hmac(k) => hmac(k.as_bytes()),
            Sign::HmacOfPublicKey => hmac(&modulus(&self.rsa)),
            Sign::Nothing => vec![],
        };
        format!("{text}.{}", B64.encode(signature))
    }

    /// Somebody identifies themselves on the page `url`. Returns what comes back to the browser.
    fn person(&self, url: &str, person: Value) -> HashMap<String, String> {
        let url = Url::parse(url).unwrap();
        assert!(url.as_str().starts_with(&format!("{}/authorize?tenant=1&", self.url)));
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!((q["response_type"].as_str(), q["client_id"].as_str(), q["code_challenge_method"].as_str()), ("code", "oxhive id", "S256"));
        assert_eq!((q["redirect_uri"].as_str(), q["scope"].as_str()), (CALLBACK, "openid profile email"));
        let code = auth::random_hex(8).unwrap();
        let grant = Grant { nonce: q["nonce"].clone(), challenge: q["code_challenge"].clone(), redirect: q["redirect_uri"].clone(), person };
        self.codes.lock().unwrap().insert(code.clone(), grant);
        [("code".into(), code), ("state".into(), q["state"].clone())].into()
    }
}

/// Only for the check: it never has a session.
async fn authorize(State(i): State<Arc<Idp>>, Query(q): Query<HashMap<String, String>>) -> Response {
    if i.lies.lock().unwrap().refuses_redirect || q["redirect_uri"] != CALLBACK {
        return (StatusCode::BAD_REQUEST, "unknown redirect address").into_response();
    }
    assert_eq!(q["prompt"], "none");
    (StatusCode::FOUND, [(header::LOCATION, format!("{CALLBACK}?error=login_required&state={}", q["state"]))]).into_response()
}

async fn token(State(i): State<Arc<Idp>>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let bad = |e: &str| (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": e }))).into_response();
    let known = format!("Basic {}", STANDARD.encode("oxhive+id:a+secret%3A+only%2Ffor%2Bthese+tests"));
    if h.get(header::AUTHORIZATION).is_none_or(|a| *a != known) {
        return bad("invalid_client");
    }
    assert!(!f.contains_key("client_secret"));
    let answer = {
        let (codes, mut used) = (i.codes.lock().unwrap(), i.used.lock().unwrap());
        let Some(g) = codes.get(&f["code"]).filter(|_| used.insert(f["code"].clone())) else { return bad("invalid_grant") };
        if B64.encode(Sha256::digest(&f["code_verifier"])) != g.challenge || f["redirect_uri"] != g.redirect || f["grant_type"] != "authorization_code" {
            return bad("invalid_grant");
        }
        json!({ "access_token": "x", "token_type": "Bearer", "id_token": i.sign(&g.person, &g.nonce) })
    };
    i.answer("token", answer).await
}

// ---- Oxhive ----

struct Server {
    app: Router,
    manager: Arc<Manager>,
    idp: Arc<Idp>,
    data: PathBuf,
    admin: String,
    admin_password: String,
}

fn open(data: &Path) -> (Router, Option<String>) {
    let (app, password, ..) = open_all(data);
    (app, password)
}

fn open_all(data: &Path) -> (Router, Option<String>, Arc<Manager>, Arc<Tasks>) {
    let (auth, password) = auth::Auth::load(data).unwrap();
    let places = Places { first: data.join("backups"), first_key: None, second: None };
    let manager = Manager::with_backups(data.into(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
    let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
    let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
    let app = api::router(api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) });
    (app, password, manager, tasks)
}

struct Reply {
    status: u16,
    body: Value,
    location: String,
    cookies: Vec<String>,
}

impl Reply {
    /// Name and value of the one that starts like this.
    fn cookie(&self, name: &str) -> Option<String> {
        self.cookies.iter().find(|c| c.starts_with(&format!("{name}="))).map(|c| c.split(';').next().unwrap().into())
    }

    fn session(&self) -> Option<String> {
        self.cookie("oxhive_session")
    }
}

fn person(id: &str, groups: Value) -> Value {
    json!({ "sub": id, "preferred_username": id, "email": format!("{id}@example.com"), "groups": groups })
}

fn rule(group: &str, role: &str, vms: Value) -> Value {
    json!({ "group": group, "access": { "role": role, "vms": vms } })
}

impl Server {
    /// With the provider set up: `staff` look and `ops` operate, both everywhere.
    async fn new() -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-oidc-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (app, password, manager, _) = open_all(&data);
        let mut s = Self { app, manager, idp: Idp::start().await, data, admin: String::new(), admin_password: password.unwrap() };
        s.admin = s.login("admin", &s.admin_password).await;
        s.set(|_| {}).await;
        s
    }

    fn config(&self) -> Value {
        json!({ "enabled": true, "name": "Example", "issuer": self.idp.url, "client_id": "oxhive id", "client_secret": SECRET, "address": OWN, "scopes": "profile email",
            "claim": "groups", "rules": [rule("ops", "operator", json!(null)), rule("staff", "viewer", json!(null))], "session_hours": 12, "ca": "" })
    }

    async fn set(&self, change: impl FnOnce(&mut Value)) {
        let mut c = self.config();
        change(&mut c);
        let r = self.call(&self.admin, "PUT", "/oidc", Some(c)).await;
        assert_eq!(r.status, 204, "{}", r.body);
    }

    async fn send(&self, ip: u8, cookie: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let mut r = Request::builder().method(method).uri(format!("/api{path}")).header("cookie", cookie).header("content-type", "application/json");
        // A browser that comes from the provider sends no header of ours.
        if method != "GET" {
            r = r.header(api::CSRF_HEADER, "1");
        }
        let r = r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let res = self.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, ip], 1)))).oneshot(r).await.unwrap();
        let text = |v: &header::HeaderValue| v.to_str().unwrap().to_string();
        let (status, h) = (res.status().as_u16(), res.headers().clone());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
            location: h.get(header::LOCATION).map(text).unwrap_or_default(),
            cookies: h.get_all(header::SET_COOKIE).iter().map(text).collect(),
        }
    }

    async fn call(&self, cookie: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        self.send(1, cookie, method, path, body).await
    }

    async fn get(&self, cookie: &str, path: &str) -> Value {
        let r = self.call(cookie, "GET", path, None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.body
    }

    async fn login(&self, user: &str, password: &str) -> String {
        let r = self.send(2, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.session().unwrap()
    }

    async fn local_user(&self, name: &str, role: &str) -> String {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": role, "vms": null } });
        assert_eq!(self.call(&self.admin, "POST", "/users", Some(body)).await.status, 204);
        self.login(name, PASSWORD).await
    }

    /// Up to the page of the provider: where it is, and the cookie to come back with.
    async fn leave(&self, to: &str) -> (String, String) {
        let r = self.call("", "POST", "/login/company", Some(json!({ "to": to }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.cookies[0].contains("; HttpOnly; SameSite=Lax; Path=/; Max-Age=600"), "{:?}", r.cookies);
        (r.body["url"].as_str().unwrap().into(), r.cookie("oxhive_signin").unwrap())
    }

    async fn back(&self, ip: u8, cookie: &str, query: &HashMap<String, String>) -> Reply {
        let q = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish();
        let r = self.send(ip, cookie, "GET", &format!("/login/company/callback?{q}"), None).await;
        assert_eq!(r.status, 303);
        assert!(r.location.starts_with("/#/"), "{}", r.location);
        r
    }

    async fn enter(&self, who: Value) -> Reply {
        let (url, cookie) = self.leave("#/").await;
        self.back(3, &cookie, &self.idp.person(&url, who)).await
    }

    async fn refused(&self, who: Value, word: &str) {
        let r = self.enter(who).await;
        assert_eq!((r.location.as_str(), r.session()), (format!("/#/signin/{word}").as_str(), None));
    }

    async fn enters(&self, who: Value) -> String {
        let r = self.enter(who).await;
        assert_eq!(r.location, "/#/", "{}", self.problem().await);
        r.session().unwrap()
    }

    async fn problem(&self) -> String {
        self.get(&self.admin, "/oidc").await["problem"]["text"].as_str().unwrap_or_default().into()
    }

    async fn names(&self) -> Vec<String> {
        self.get(&self.admin, "/users").await.as_array().unwrap().iter().map(|u| u["name"].as_str().unwrap().into()).collect()
    }

    /// Links the user of the session and returns where it ended.
    async fn link(&self, session: &str, who: Value) -> Reply {
        let r = self.call(session, "POST", "/account/company", Some(json!({ "password": PASSWORD }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        // The session cookie is strict: it does not come back from another site.
        self.back(3, &r.cookie("oxhive_signin").unwrap(), &self.idp.person(r.body["url"].as_str().unwrap(), who)).await
    }

    /// What was recorded, once nothing is under way.
    async fn log(&self, filter: &str) -> Vec<Value> {
        loop {
            let v = self.get(&self.admin, &format!("/audit?{filter}")).await;
            let items = v["items"].as_array().unwrap();
            if items.iter().all(|e| e["result"] != "running") {
                return items.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn check(&self, change: impl FnOnce(&mut Value)) -> HashMap<String, (String, String)> {
        let mut c = self.config();
        change(&mut c);
        let r = self.call(&self.admin, "POST", "/oidc/check", Some(c)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let text = |v: &Value| v.as_str().unwrap().to_string();
        r.body.as_array().unwrap().iter().map(|s| (text(&s["name"]), (text(&s["state"]), text(&s["text"])))).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

#[tokio::test]
async fn a_group_opens_the_door_with_its_role() {
    let s = Server::new().await;
    assert_eq!(s.get("", "/login/company").await, json!({ "name": "Example", "address": OWN }));
    let (url, cookie) = s.leave("#/vm/100").await;
    let answer = s.idp.person(&url, person("ana", json!(["others", "staff"])));
    let r = s.back(3, &cookie, &answer).await;
    assert_eq!(r.location, "/#/vm/100");
    assert!(r.cookies.iter().any(|c| c.starts_with("oxhive_session=") && c.contains("; HttpOnly; SameSite=Strict; Path=/")), "{:?}", r.cookies);
    assert!(r.cookies.iter().any(|c| c.starts_with("oxhive_signin=;") && c.contains("Max-Age=0")), "{:?}", r.cookies);
    let ana = r.session().unwrap();
    let me = s.get(&ana, "/me").await;
    assert_eq!((&me["user"], &me["access"], &me["managed"], &me["company"]), (&json!("ana"), &json!({ "role": "viewer", "vms": null }), &json!(true), &json!("ana@example.com")));

    // The same person again, with another name and another group, and signing with another key.
    s.idp.lie(|l| l.sign = Sign::Ec);
    let mut other = person("ana", json!("ops"));
    (other["preferred_username"], other["email"]) = (json!("anne"), json!("anne@example.com"));
    let again = s.enters(other).await;
    assert_eq!(s.names().await, ["admin", "ana"]);
    let me = s.get(&again, "/me").await;
    assert_eq!((&me["user"], &me["access"]["role"], &me["company"]), (&json!("ana"), &json!("operator"), &json!("anne@example.com")));

    // There is no password here to change, nor to prove for what outlives a session.
    for (method, path, body) in [
        ("PUT", "/account/password", json!({ "current": "", "new": PASSWORD })), ("POST", "/account/totp", json!({ "password": "" })),
        ("POST", "/account/company", json!({ "password": "" })), ("DELETE", "/account/company", json!({ "password": "" })),
        ("POST", "/account/tokens", json!({ "password": "", "name": "t", "days": null, "access": { "role": "viewer", "vms": null } })),
    ] {
        assert_eq!(s.call(&ana, method, path, Some(body)).await.status, 403, "{method} {path}");
    }
    let wrong = |name: &'static str| s.send(9, "", "POST", "/login", Some(json!({ "user": name, "password": "" })));
    assert_eq!((wrong("ana").await.status, wrong("ana").await.body), (401, wrong("nobody").await.body));
    // Nor can an administrator give another access that the next sign-in would undo.
    let change = |role: &str, disabled: bool| Some(json!({ "access": { "role": role, "vms": null }, "disabled": disabled }));
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", change("administrator", false)).await.status, 409);
    let mut password = change("operator", false).unwrap();
    password["password"] = json!(PASSWORD);
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", Some(password)).await.status, 409);

    let log = s.get(&s.admin, "/tasks").await.to_string();
    assert!(log.contains("create user ana from the company account"));
    assert!(!log.contains(SECRET));
}

#[tokio::test]
async fn no_false_proof_gets_in() {
    let s = Server::new().await;
    let ops = || person("eve", json!(["ops"]));
    let claim = |k: &'static str, v: Value| move |l: &mut Lies| l.claims = json!({ k: v });
    let head = |sign: Sign, h: Value| move |l: &mut Lies| (l.sign, l.header) = (sign, h);
    type Lie = Box<dyn FnOnce(&mut Lies)>;
    let lies: Vec<(&str, Lie)> = vec![
        ("issued by", Box::new(claim("iss", json!("https://login.example.com")))),
        ("another application", Box::new(claim("aud", json!("another")))),
        ("another application", Box::new(claim("aud", json!(["oxhive id", "another"])))),
        ("another application", Box::new(claim("azp", json!("another")))),
        ("another attempt", Box::new(claim("nonce", json!("0".repeat(64))))),
        ("another attempt", Box::new(claim("nonce", json!(null)))),
        ("expired", Box::new(claim("exp", json!(now() - 1000)))),
        ("clocks", Box::new(claim("iat", json!(now() + 1000)))),
        ("who it is about", Box::new(claim("sub", json!("")))),
        // The algorithm is not for the token to choose.
        ("not accepted", Box::new(head(Sign::Nothing, json!({})))),
        ("not accepted", Box::new(head(Sign::Rsa, json!({ "alg": "None" })))),
        ("not accepted", Box::new(head(Sign::Hmac(SECRET), json!({})))),
        ("not accepted", Box::new(head(Sign::HmacOfPublicKey, json!({})))),
        ("not valid", Box::new(head(Sign::HmacOfPublicKey, json!({ "alg": "RS256" })))),
        ("not valid", Box::new(head(Sign::Stranger, json!({})))),
        ("not valid", Box::new(head(Sign::Nothing, json!({ "alg": "RS256" })))),
        ("does not publish", Box::new(head(Sign::Ec, json!({ "kid": "rsa" })))),
        ("does not publish", Box::new(head(Sign::Stranger, json!({ "kid": "other" })))),
        ("unknown", Box::new(head(Sign::Rsa, json!({ "crit": ["b64"], "b64": false })))),
        // A key inside the token proves nothing.
        ("not valid", Box::new(head(Sign::Stranger, json!({ "jwk": { "kty": "RSA", "n": "AQAB", "e": "AQAB" } })))),
        ("not a signed token", Box::new(|l| drop(l.at.insert("token", Bad::Text(r#"{"id_token":"x"}"#))))),
        ("did not send a proof", Box::new(|l| drop(l.at.insert("token", Bad::Text("{}"))))),
        ("valid JSON", Box::new(|l| drop(l.at.insert("token", Bad::Text("<html>"))))),
        ("too long", Box::new(|l| drop(l.at.insert("token", Bad::Huge)))),
        ("redirect", Box::new(|l| drop(l.at.insert("token", Bad::Redirect("/realm/elsewhere".into()))))),
    ];
    for (i, (why, lie)) in lies.into_iter().enumerate() {
        s.idp.lie(lie);
        let (url, cookie) = s.leave("#/").await;
        // Each one from another address, or the limit of attempts would stop them first.
        let r = s.back(100 + i as u8, &cookie, &s.idp.person(&url, ops())).await;
        assert_eq!((r.location.as_str(), r.session()), ("/#/signin/failed", None), "{why}");
        let problem = s.problem().await;
        assert!(problem.contains(why), "{why}: {problem}");
        assert!(!problem.contains(SECRET));
    }
    assert_eq!(s.idp.hits("elsewhere"), 0, "redirects are not followed");
    assert_eq!(s.names().await, ["admin"]);
    s.idp.lie(|_| {});
    s.enters(ops()).await;
}

#[tokio::test]
async fn only_the_browser_that_left_can_come_back_and_once() {
    let s = Server::new().await;
    let staff = || person("ana", json!(["staff"]));
    let (url, cookie) = s.leave("#/").await;
    let answer = s.idp.person(&url, staff());
    let expired = async |cookie: &str, answer: &HashMap<String, String>| {
        let r = s.back(3, cookie, answer).await;
        assert_eq!((r.location.as_str(), r.cookies.len()), ("/#/signin/expired", 0));
    };
    let with = |k: &str, v: &str| {
        let mut a = answer.clone();
        a.insert(k.into(), v.into());
        a
    };
    // Somebody else's link, which would leave this browser in the account of whoever sent it.
    let (_, other) = s.leave("#/").await;
    expired("", &answer).await;
    expired(&other, &answer).await;
    expired("oxhive_signin=", &answer).await;
    expired(&cookie, &with("state", "made up")).await;
    expired(&cookie, &HashMap::new()).await;
    assert_eq!(s.idp.hits("token"), 0, "nothing was asked of the provider");
    assert!(s.back(3, &cookie, &answer).await.session().is_some());
    expired(&cookie, &answer).await;

    // A code that was already used, or stolen from another attempt, with a flow of one's own.
    let (url, _) = s.leave("#/").await;
    let mut stolen = s.idp.person(&url, staff());
    let (mine, my_cookie) = s.leave("#/").await;
    let state = s.idp.person(&mine, staff())["state"].clone();
    for code in [answer["code"].clone(), stolen["code"].clone()] {
        let (url, cookie) = s.leave("#/").await;
        let state = s.idp.person(&url, staff())["state"].clone();
        let r = s.back(3, &cookie, &[("code".to_string(), code), ("state".to_string(), state)].into()).await;
        assert_eq!((r.location.as_str(), r.session()), ("/#/signin/failed", None));
        assert!(s.problem().await.contains("does not accept the code"));
    }

    // The provider says no, or another one answers.
    stolen.insert("state".into(), state.clone());
    stolen.insert("iss".into(), "https://login.example.com".into());
    assert_eq!(s.back(3, &my_cookie, &stolen).await.location, "/#/signin/failed");
    assert!(s.problem().await.contains("another provider"));
    let (url, cookie) = s.leave("#/").await;
    let mut no = s.idp.person(&url, staff());
    no.insert("error".into(), "access_denied\r\n<b>".into());
    let r = s.back(3, &cookie, &no).await;
    assert_eq!((r.location.as_str(), r.session()), ("/#/signin/refused", None));
    assert!(!s.problem().await.contains('\n'));
}

#[tokio::test]
async fn afterwards_nobody_ends_on_another_site() {
    let s = Server::new().await;
    for to in ["https://example.com", "//example.com", "/\\example.com", "#/@example.com", "#/x\r\nLocation: https://example.com", "javascript:alert(1)"] {
        let (url, cookie) = s.leave(to).await;
        assert_eq!(s.back(3, &cookie, &s.idp.person(&url, person("ana", json!(["staff"])))).await.location, "/#/", "{to:?}");
    }
}

#[tokio::test]
async fn without_a_rule_there_is_no_access_and_losing_the_group_takes_it_away() {
    let s = Server::new().await;
    for groups in [json!([]), json!(null), json!(["Staff"]), json!(["staff "]), json!([["staff"]]), json!({ "staff": true }), json!("ops staff")] {
        s.refused(person("eve", groups), "noaccess").await;
    }
    assert_eq!(s.names().await, ["admin"], "nothing is left of them");

    // The first rule that matches, whatever the order of the groups.
    let ana = s.enters(person("ana", json!(["staff", "ops"]))).await;
    assert_eq!(s.get(&ana, "/me").await["access"]["role"], "operator");
    s.enters(person("ana", json!(["staff"]))).await;
    assert_eq!(s.get(&ana, "/me").await["access"]["role"], "viewer", "also what was already open");
    s.refused(person("ana", json!([])), "noaccess").await;
    assert_eq!(s.call(&ana, "GET", "/me", None).await.status, 401);
    let users = s.get(&s.admin, "/users").await;
    assert_eq!(users[1]["access"], json!({ "role": "viewer", "vms": [] }));

    // Disabled here wins over any group, and it stays so.
    let ana = s.enters(person("ana", json!(["ops"]))).await;
    let set = |disabled: bool| Some(json!({ "access": { "role": "operator", "vms": null }, "disabled": disabled }));
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", set(true)).await.status, 204);
    assert_eq!(s.call(&ana, "GET", "/me", None).await.status, 401);
    s.refused(person("ana", json!(["ops"])), "noaccess").await;
    assert_eq!(s.names().await, ["admin", "ana"], "nor is another one created");
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", set(false)).await.status, 204);
    s.enters(person("ana", json!(["ops"]))).await;
}

/// The role is looked up here for each request, so the other nodes have nothing to be told.
#[tokio::test]
async fn losing_the_group_takes_away_the_other_nodes_too() {
    let s = Server::new().await;
    let far = std::env::temp_dir().join(format!("oxhive-oidc-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(&far).unwrap();
    let (app, _, manager, tasks) = open_all(&far);
    remote::open(&manager, app);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = Some(l.local_addr().unwrap().to_string());
    tokio::spawn(manager.clone().serve_nodes(l, tasks.clone()));
    s.manager.nodes.pair(Peer { name: "far".into(), fingerprint: manager.nodes.fingerprint.clone(), address }).unwrap();
    manager.nodes.pair(Peer { name: "here".into(), fingerprint: s.manager.nodes.fingerprint.clone(), address: None }).unwrap();
    manager.nodes.remote.grant(&s.manager.nodes.fingerprint, Some(Role::Administrator)).unwrap();
    let at = format!("/at/{}", manager.nodes.fingerprint);

    let ana = s.enters(person("ana", json!(["ops"]))).await;
    let me = s.get(&ana, &format!("{at}/me")).await;
    assert_eq!((&me["user"], &me["access"]["role"]), (&json!("ana@here"), &json!("operator")));
    // An operator gets as far as being told that there is no such machine.
    assert_eq!(s.call(&ana, "POST", &format!("{at}/vms/100/power/start"), None).await.status, 404);
    assert_eq!(s.call(&ana, "POST", &format!("{at}/storage"), Some(json!({ "name": "x", "path": "/x" }))).await.status, 403);

    // The same session, with less.
    s.enters(person("ana", json!(["staff"]))).await;
    assert_eq!(s.get(&ana, &format!("{at}/me")).await["access"]["role"], "viewer");
    assert_eq!(s.call(&ana, "POST", &format!("{at}/vms/100/power/start"), None).await.status, 403);
    // And with nothing.
    s.refused(person("ana", json!([])), "noaccess").await;
    assert_eq!(s.call(&ana, "GET", &format!("{at}/vms"), None).await.status, 401);
    assert_eq!(s.call(&ana, "GET", "/fleet", None).await.status, 401);

    // Neither who changes the rules nor who signs in does it from another node.
    for (method, path) in [("GET", "/oidc"), ("PUT", "/oidc"), ("POST", "/login/company"), ("DELETE", "/account/company")] {
        assert_eq!(s.call(&s.admin, method, &format!("{at}{path}"), Some(json!({}))).await.status, 403, "{path}");
    }
    let _ = std::fs::remove_dir_all(&far);
}

#[tokio::test]
async fn the_same_address_or_name_is_not_the_same_person() {
    let s = Server::new().await;
    let ana = s.local_user("ana", "administrator").await;
    let mut other = person("7", json!(["staff"]));
    (other["preferred_username"], other["email"], other["email_verified"]) = (json!("ana"), json!("ana"), json!(true));
    let stranger = s.enters(other.clone()).await;
    let me = s.get(&stranger, "/me").await;
    assert_eq!((&me["user"], &me["access"]["role"]), (&json!("ana-2"), &json!("viewer")));
    assert_eq!(s.get(&ana, "/me").await["company"], json!(null));
    (other["sub"], other["preferred_username"]) = (json!("8"), json!("admin"));
    let third = s.enters(other.clone()).await;
    assert_eq!(s.get(&third, "/me").await["user"], "admin-2");

    // The same subject at another provider is somebody else.
    let mut saved: Value = serde_json::from_slice(&std::fs::read(s.data.join("users.json")).unwrap()).unwrap();
    assert_eq!(saved["ana-2"]["company"]["issuer"], s.idp.url);
    saved["ana-2"]["company"]["issuer"] = json!("https://login.example.com");
    std::fs::write(s.data.join("users.json"), saved.to_string()).unwrap();
    let (app, _) = open(&s.data);
    let mut s = s;
    s.app = app;
    s.admin = s.login("admin", &s.admin_password).await;
    other["sub"] = json!("7");
    s.enters(other).await;
    assert_eq!(s.names().await, ["admin", "admin-2", "admin-3", "ana", "ana-2"]);
}

#[tokio::test]
async fn linking_takes_both_proofs() {
    let s = Server::new().await;
    let ana = s.local_user("ana", "administrator").await;
    assert_eq!(s.call(&ana, "POST", "/account/company", Some(json!({ "password": "wrong" }))).await.status, 403);
    assert_eq!(s.call("", "POST", "/account/company", Some(json!({ "password": PASSWORD }))).await.status, 401);

    // Without groups: the access is the one it already had.
    let who = || person("a.gomez", json!([]));
    let r = s.link(&ana, who()).await;
    assert_eq!((r.location.as_str(), r.session()), ("/#/account", None));
    let me = s.get(&ana, "/me").await;
    assert_eq!((&me["company"], &me["managed"]), (&json!("a.gomez@example.com"), &json!(false)));
    let session = s.enters(who()).await;
    let me = s.get(&session, "/me").await;
    assert_eq!((&me["user"], &me["access"]["role"]), (&json!("ana"), &json!("administrator")));
    assert_eq!(s.call(&ana, "POST", "/account/company", Some(json!({ "password": PASSWORD }))).await.status, 409, "one at a time");

    // Nobody else can take it.
    let eve = s.local_user("eve", "viewer").await;
    assert_eq!(s.link(&eve, who()).await.location, "/#/signin/taken");
    // If the session ends halfway, or the password changes, it is worth nothing.
    let r = s.call(&eve, "POST", "/account/company", Some(json!({ "password": PASSWORD }))).await;
    let answer = s.idp.person(r.body["url"].as_str().unwrap(), person("eve", json!([])));
    s.call(&eve, "POST", "/logout", None).await;
    assert_eq!(s.back(3, &r.cookie("oxhive_signin").unwrap(), &answer).await.location, "/#/signin/failed");
    assert_eq!(s.get(&s.admin, "/users").await[2]["company"], json!(null));

    // Unlinking, by oneself or by an administrator, and with any change of password.
    assert_eq!(s.call(&ana, "DELETE", "/account/company", Some(json!({ "password": "wrong" }))).await.status, 403);
    assert_eq!(s.call(&ana, "DELETE", "/account/company", Some(json!({ "password": PASSWORD }))).await.status, 204);
    assert_eq!((s.call(&ana, "GET", "/me", None).await.status, s.call(&session, "GET", "/me", None).await.status), (200, 401));
    s.refused(who(), "noaccess").await;
    s.link(&ana, who()).await;
    assert_eq!(s.call(&s.admin, "DELETE", "/users/ana/company", None).await.status, 204);
    assert_eq!(s.call(&s.admin, "DELETE", "/users/ana/company", None).await.status, 404);
    let ana = s.login("ana", PASSWORD).await;
    s.link(&ana, who()).await;
    let new = json!({ "current": PASSWORD, "new": "another one for tests" });
    assert_eq!(s.call(&ana, "PUT", "/account/password", Some(new)).await.status, 204);
    assert_eq!(s.get(&ana, "/me").await["company"], json!(null));
    s.refused(who(), "noaccess").await;
    // One that only exists through the provider cannot be unlinked.
    s.enters(person("only", json!(["staff"]))).await;
    assert_eq!(s.call(&s.admin, "DELETE", "/users/only/company", None).await.status, 409);
}

#[tokio::test]
async fn the_second_factor_of_here_is_still_asked_for() {
    let s = Server::new().await;
    let ana = s.local_user("ana", "viewer").await;
    s.link(&ana, person("ana", json!([]))).await;
    let secret = s.call(&ana, "POST", "/account/totp", Some(json!({ "password": PASSWORD }))).await.body["secret"].as_str().unwrap().to_string();
    let code = |step| Some(json!({ "code": totp::code(&secret, step).unwrap() }));
    let step = totp::step(now());
    let recovery = s.call(&ana, "PUT", "/account/totp", code(step)).await.body["recovery"].clone();

    let (url, cookie) = s.leave("#/vm/100").await;
    let r = s.back(3, &cookie, &s.idp.person(&url, person("ana", json!([])))).await;
    assert_eq!((r.location.as_str(), r.session()), ("/#/signin/code", None));
    // What the browser holds is not a session, in either cookie.
    for c in [cookie.clone(), cookie.replace("oxhive_signin", "oxhive_session")] {
        assert_eq!(s.call(&c, "GET", "/me", None).await.status, 401);
    }
    for (cookie, body) in [("", code(step + 1)), ("oxhive_signin=made-up", code(step + 1)), (&cookie, Some(json!({ "code": "" }))), (&cookie, code(step)), (&cookie, Some(json!({ "code": "000000" })))] {
        let r = s.call(cookie, "POST", "/login/company/code", body).await;
        assert_eq!((r.status, r.session()), (401, None), "{}", r.body);
    }
    let good = Some(json!({ "code": recovery[0] }));
    let r = s.call(&cookie, "POST", "/login/company/code", good).await;
    assert_eq!((r.status, &r.body["to"]), (200, &json!("#/vm/100")));
    assert_eq!(s.get(&r.session().unwrap(), "/me").await["user"], "ana");
    assert_eq!(s.call(&cookie, "POST", "/login/company/code", Some(json!({ "code": recovery[1] }))).await.status, 401, "it was worth one session");

    // Unlinked while they looked for the code.
    let (url, cookie) = s.leave("#/").await;
    s.back(3, &cookie, &s.idp.person(&url, person("ana", json!([])))).await;
    s.call(&s.admin, "DELETE", "/users/ana/company", None).await;
    assert_eq!(s.call(&cookie, "POST", "/login/company/code", Some(json!({ "code": recovery[2] }))).await.status, 401);
}

#[tokio::test]
async fn somebody_with_a_password_always_remains() {
    let s = Server::new().await;
    s.set(|c| c["rules"] = json!([rule("root", "administrator", json!(null))])).await;
    let root = s.enters(person("root", json!(["root"]))).await;
    assert_eq!(s.call(&root, "GET", "/users", None).await.status, 200, "it is an administrator");
    let less = json!({ "access": { "role": "viewer", "vms": null }, "disabled": false });
    assert_eq!(s.call(&root, "DELETE", "/users/admin", None).await.status, 409);
    assert_eq!(s.call(&root, "PUT", "/users/admin", Some(less)).await.status, 409);
    assert!(auth::set_password(&s.data, "root", PASSWORD, false).is_err());

    // The provider dies: the password still works, and what was open too.
    s.idp.lie(|l| drop(l.at.insert("discovery", Bad::Text("dead"))));
    s.call(&s.admin, "PUT", "/oidc", Some(s.config())).await;
    let r = s.call("", "POST", "/login/company", Some(json!({}))).await;
    assert_eq!(r.status, 503);
    assert!(!r.body.to_string().contains(&s.idp.url), "the reason is not for anybody: {}", r.body);
    s.login("admin", &s.admin_password).await;
    // Also with its file damaged, which is not taken for one that was never set up.
    std::fs::write(s.data.join("oidc.json"), "{").unwrap();
    let (app, _) = open(&s.data);
    let mut s = s;
    s.app = app;
    s.admin = s.login("admin", &s.admin_password).await;
    assert_eq!(s.get(&s.admin, "/oidc").await["damaged"], true);
    assert_eq!(s.get("", "/login/company").await, json!(null));
    s.idp.lie(|_| {});
    s.set(|_| {}).await;
    assert_eq!(s.get(&s.admin, "/oidc").await["damaged"], false);
}

#[tokio::test]
async fn a_stranger_cannot_make_us_flood_the_provider() {
    let s = Server::new().await;
    let ana = || person("ana", json!(["staff"]));
    s.enters(ana()).await;
    assert_eq!((s.idp.hits("discovery"), s.idp.hits("keys")), (1, 1));
    // They change their keys: it is noticed at once.
    let point = s.idp.ec.public_key().as_ref().to_vec();
    s.idp.lie(|l| {
        (l.sign, l.header) = (Sign::Ec, json!({ "kid": "new" }));
        l.keys = vec![json!({ "kty": "EC", "kid": "new", "crv": "P-256", "x": B64.encode(&point[1..33]), "y": B64.encode(&point[33..]) })];
    });
    s.enters(ana()).await;
    assert_eq!(s.idp.hits("keys"), 2);
    // Keys that nobody publishes, over and over.
    s.idp.lie(|l| l.header = json!({ "kid": "made up" }));
    for ip in 0..12 {
        let (url, cookie) = s.leave("#/").await;
        assert_eq!(s.back(50 + ip, &cookie, &s.idp.person(&url, ana())).await.location, "/#/signin/failed");
    }
    assert!(s.idp.hits("keys") <= 4, "{}", s.idp.hits("keys"));

    // The limit of attempts is the same as with passwords, for each address.
    for _ in 0..8 {
        let (url, cookie) = s.leave("#/").await;
        s.back(90, &cookie, &s.idp.person(&url, ana())).await;
    }
    s.idp.lie(|_| {});
    let before = s.idp.hits("token");
    let (url, cookie) = s.leave("#/").await;
    assert_eq!(s.back(90, &cookie, &s.idp.person(&url, ana())).await.location, "/#/signin/busy");
    assert_eq!(s.idp.hits("token"), before);
    assert_eq!(s.send(90, "", "POST", "/login", Some(json!({ "user": "admin", "password": s.admin_password }))).await.status, 429);

    // Attempts that never come back make room for the next ones, and only among their own.
    let (url, cookie) = s.leave("#/").await;
    for _ in 0..40 {
        assert_eq!(s.send(60, "", "POST", "/login/company", Some(json!({}))).await.status, 200);
    }
    assert!(s.back(3, &cookie, &s.idp.person(&url, ana())).await.session().is_some());
    let (url, cookie) = s.leave("#/").await;
    for _ in 0..40 {
        s.leave("#/").await;
    }
    assert_eq!(s.back(3, &cookie, &s.idp.person(&url, ana())).await.location, "/#/signin/expired");
}

#[tokio::test]
async fn nobody_is_sent_to_a_provider_that_stopped() {
    let s = Server::new().await;
    let ana = || person("ana", json!(["staff"]));
    s.enters(ana()).await;
    let (url, cookie) = s.leave("#/").await;
    s.idp.lie(|l| drop(l.at.insert("discovery", Bad::Text("dead"))));
    tokio::time::sleep(Duration::from_secs(11)).await;
    for _ in 0..5 {
        assert_eq!(s.call("", "POST", "/login/company", Some(json!({}))).await.status, 503);
    }
    assert_eq!(s.idp.hits("discovery"), 2, "asked again only once");
    // Whoever was already there can come back.
    assert!(s.back(3, &cookie, &s.idp.person(&url, ana())).await.session().is_some());
    s.idp.lie(|_| {});
    tokio::time::sleep(Duration::from_secs(11)).await;
    s.enters(ana()).await;
}

#[tokio::test]
async fn a_provider_that_hangs_is_asked_once() {
    let s = Server::new().await;
    s.idp.lie(|l| drop(l.at.insert("discovery", Bad::Hang)));
    let all = (0..20).map(|ip| s.send(ip, "", "POST", "/login/company", Some(json!({}))));
    let all = tokio::time::timeout(Duration::from_secs(15), futures_util::future::join_all(all)).await.expect("it has a limit");
    assert!(all.iter().all(|r| r.status == 503));
    assert_eq!(s.idp.hits("discovery"), 1);
    assert!(s.problem().await.contains("too long to answer"));
    s.login("admin", &s.admin_password).await;
}

#[tokio::test]
async fn the_settings_keep_the_secret_and_refuse_what_is_not_safe() {
    let s = Server::new().await;
    let shown = s.get(&s.admin, "/oidc").await;
    assert_eq!((&shown["config"]["secret_set"], &shown["config"]["redirect"]), (&json!(true), &json!(CALLBACK)));
    assert!(!shown.to_string().contains(SECRET) && shown["config"].get("client_secret").is_none());
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(s.data.join("oidc.json")).unwrap().permissions()) & 0o777, 0o600);
    let put = async |change: &dyn Fn(&mut Value)| {
        let mut c = s.config();
        change(&mut c);
        s.call(&s.admin, "PUT", "/oidc", Some(c)).await
    };
    // The secret is not sent again to save something else, but it cannot be taken to another place.
    assert_eq!(put(&|c| (c["client_secret"], c["name"]) = (json!(null), json!("Other"))).await.status, 204);
    s.enters(person("ana", json!(["staff"]))).await;
    for (k, v) in [("issuer", json!("https://evil.example.com")), ("client_id", json!("another"))] {
        let r = put(&|c| (c["client_secret"], c[k]) = (json!(null), v.clone())).await;
        assert_eq!(r.status, 400);
        assert!(r.body.to_string().contains("secret again"));
        let mut c = s.config();
        (c["client_secret"], c[k]) = (json!(null), v);
        assert_eq!(s.call(&s.admin, "POST", "/oidc/check", Some(c)).await.status, 400);
    }

    for (k, v) in [
        ("issuer", json!("http://login.example.com")), ("issuer", json!("file:///etc/passwd")), ("issuer", json!("https://a:b@example.com")), ("issuer", json!("https://example.com/?x")), ("issuer", json!("")),
        ("address", json!("http://oxhive.example.com")), ("address", json!("https://oxhive.example.com/path")), ("address", json!("oxhive")),
        ("claim", json!("email")), ("claim", json!("preferred_username")), ("claim", json!("")), ("client_id", json!("")), ("client_secret", json!("a\nb")), ("name", json!("")),
        ("session_hours", json!(0)), ("session_hours", json!(13)), ("ca", json!("not a certificate")), ("scopes", json!("a\"b")),
        ("rules", json!([rule("", "viewer", json!(null))])), ("rules", json!([rule("a", "viewer", json!(null)), rule("a", "administrator", json!(null))])), ("rules", json!([rule("a", "viewer", json!([500]))])),
    ] {
        let r = put(&|c| c[k] = v.clone()).await;
        assert_eq!(r.status, 400, "{k} {v}: {}", r.body);
    }
    assert_eq!(put(&|c| c["rules"] = json!([{ "group": "a", "access": { "role": "viewer" } }])).await.status, 422, "where it applies has to be written out");

    // Saving ends the sessions of the previous rules, except that of whoever does it.
    let ana = s.enters(person("ana", json!(["staff"]))).await;
    let local = s.local_user("local", "viewer").await;
    let (url, cookie) = s.leave("#/").await;
    let late = s.idp.person(&url, person("ana", json!(["staff"])));
    s.set(|c| c["rules"] = json!([rule("root", "administrator", json!(null))])).await;
    assert_eq!((s.call(&ana, "GET", "/me", None).await.status, s.get(&local, "/me").await["user"].clone()), (401, json!("local")));
    assert_eq!(s.back(3, &cookie, &late).await.location, "/#/signin/expired", "it began with the previous ones");
    let root = s.enters(person("root", json!(["root"]))).await;
    let mut c = s.config();
    c["enabled"] = json!(false);
    assert_eq!(s.call(&root, "PUT", "/oidc", Some(c)).await.status, 204);
    assert_eq!(s.call(&root, "GET", "/me", None).await.status, 200);
    assert_eq!(s.get("", "/login/company").await, json!(null));
    assert_eq!(s.call("", "POST", "/login/company", Some(json!({}))).await.status, 404);
    assert_eq!(s.call(&s.admin, "DELETE", "/oidc", None).await.status, 204);
    assert!(!s.data.join("oidc.json").exists());
    assert_eq!(s.get(&s.admin, "/oidc").await["config"], json!(null));
    let log = std::fs::read_to_string(s.data.join("tasks.jsonl")).unwrap();
    assert!(log.contains("change the settings of the company account") && !log.contains(SECRET));
}

#[tokio::test]
async fn the_next_machine_with_the_same_id_is_not_in_the_old_rule() {
    let s = Server::new().await;
    let done = async |method: &str, path: &str, body: Option<Value>| {
        let r = s.call(&s.admin, method, path, body).await;
        assert_eq!(r.status, 202, "{}", r.body);
        while s.get(&s.admin, &format!("/tasks/{}", r.body["task"])).await["state"] == "running" {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(s.get(&s.admin, &format!("/tasks/{}", r.body["task"])).await["state"], "ok");
    };
    let new = json!({ "id": 100, "settings": { "name": "one", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } } });
    done("POST", "/vms", Some(new.clone())).await;
    s.set(|c| c["rules"] = json!([rule("staff", "administrator", json!([100]))])).await;
    let ana = s.enters(person("ana", json!(["staff"]))).await;
    assert_eq!(s.call(&ana, "GET", "/vms/100", None).await.status, 200);
    done("DELETE", "/vms/100", None).await;
    done("POST", "/vms", Some(new)).await;
    for session in [ana, s.enters(person("ana", json!(["staff"]))).await] {
        assert_eq!(s.call(&session, "GET", "/vms/100", None).await.status, 404);
    }
    assert_eq!(s.get(&s.admin, "/oidc").await["config"]["rules"], json!([rule("staff", "administrator", json!([]))]));
    let e = &s.log("action=vm.forget_access").await[0];
    assert_eq!(e["text"], "Oxhive withdrew the access given to machine 100 one, because its number can be used again");
    assert_eq!((&e["fields"], &e["result"], &e["actor"]["kind"]), (&json!({ "users": ["ana"], "rules": 1 }), &json!("ok"), &json!("system")));
}

#[tokio::test]
async fn the_audit_log_tells_who_came_and_never_with_what() {
    let start = std::time::Instant::now();
    let mut s = Server::new().await;
    let mut secrets = vec![SECRET.to_string(), "only%2Ffor".into()];
    let mut enter = async |s: &Server, who: Value| {
        let (url, cookie) = s.leave("#/").await;
        let answer = s.idp.person(&url, who);
        secrets.extend(Url::parse(&url).unwrap().query_pairs().filter(|(k, _)| ["state", "nonce", "code_challenge"].contains(&&**k)).map(|(_, v)| v.into_owned()));
        secrets.push(answer["code"].clone());
        secrets.push(cookie.split_once('=').unwrap().1.into());
        let r = s.back(3, &cookie, &answer).await;
        secrets.extend(r.session().map(|c| c.split_once('=').unwrap().1.to_string()));
        s.back(3, &cookie, &answer).await;
        r
    };
    enter(&s, person("ana", json!(["ops"]))).await;
    enter(&s, person("ana", json!(["staff"]))).await;
    enter(&s, person("ana", json!([]))).await;
    let hostile = format!("x\r\n{{\"seq\":1}}\u{202e}{}", "y".repeat(180));
    enter(&s, person(&hostile, json!([]))).await;
    s.idp.lie(|l| l.sign = Sign::Stranger);
    enter(&s, person("ana", json!(["ops"]))).await;
    s.idp.lie(|_| {});
    // What the provider or the browser say of an error is not repeated either.
    let (url, cookie) = s.leave("#/").await;
    let mut answer = s.idp.person(&url, person("ana", json!([])));
    answer.insert("error".into(), "ZZMARKZZ".into());
    s.back(3, &cookie, &answer).await;

    let lee = s.local_user("lee", "viewer").await;
    s.link(&lee, person("lee", json!([]))).await;
    s.link(&s.local_user("eve", "viewer").await, person("lee", json!([]))).await;
    let secret = s.call(&lee, "POST", "/account/totp", Some(json!({ "password": PASSWORD }))).await.body["secret"].as_str().unwrap().to_string();
    let recovery = s.call(&lee, "PUT", "/account/totp", Some(json!({ "code": totp::code(&secret, totp::step(now())).unwrap() }))).await.body["recovery"].clone();
    let (url, cookie) = s.leave("#/").await;
    s.back(3, &cookie, &s.idp.person(&url, person("lee", json!([])))).await;
    for code in ["ZZMARKZZ", recovery[0].as_str().unwrap()] {
        s.call(&cookie, "POST", "/login/company/code", Some(json!({ "code": code }))).await;
    }
    s.call(&lee, "PUT", "/account/password", Some(json!({ "current": PASSWORD, "new": "another one for tests" }))).await;
    assert_eq!(s.call(&s.admin, "DELETE", "/oidc", None).await.status, 204);

    let all = s.log("").await;
    let text = |e: &Value| format!("{}{}", e["text"].as_str().unwrap(), e["fields"]["why"].as_str().map(|w| format!(": {w}")).unwrap_or_default());
    let mut texts: Vec<_> = all.iter().map(text).collect();
    texts.reverse();
    let again = "Somebody could not log in with the company account: expired or begun in another browser";
    assert_eq!(texts, [
        "admin logged in", "admin changed the settings of the company account",
        "Oxhive created user ana as operator for a company account", "ana logged in with the company account", again,
        "Oxhive changed the access of user ana by the groups of the company account", "ana logged in with the company account", again,
        "Oxhive changed the access of user ana by the groups of the company account", "Somebody as ana could not log in with the company account: disabled or without a rule", again,
        "Somebody could not log in with the company account: disabled or without a rule", again,
        "Somebody could not log in with the company account: not accepted", again,
        "Somebody could not log in with the company account: refused by the provider",
        "admin created user lee as viewer", "lee logged in", "lee started linking their user to the company account", "lee linked their user to a company account",
        "admin created user eve as viewer", "eve logged in", "eve started linking their user to the company account", "eve could not link their user to a company account: linked to another user",
        "lee started setting up their second factor", "lee turned on their second factor",
        "Somebody as lee was recognised by the company account and was asked for the code",
        "Somebody as lee could not log in with the company account: wrong code", "lee logged in with the company account",
        "lee changed their own password", "admin removed the settings of the company account",
    ]);
    let at = |t: &str| &all[all.len() - 1 - texts.iter().position(|x| x.starts_with(t)).unwrap()];
    let made = at("Oxhive created user ana");
    assert_eq!((&made["fields"]["issuer"], &made["fields"]["subject"], &made["from"]), (&json!(s.idp.url), &json!("ana"), &json!("127.0.0.3")));
    let less = &at("Oxhive changed the access")["fields"];
    assert_eq!((&less["was.role"], &less["access.role"], &less["access.vms"]), (&json!("operator"), &json!("viewer"), &json!(null)));
    let set = &at("admin changed the settings")["fields"];
    assert_eq!((&set["client_secret"], &set["issuer"], &set["rules.*.group"], &set["rules.*.access.role"]), (&json!(true), &json!(s.idp.url), &json!(["ops", "staff"]), &json!(["operator", "viewer"])));
    assert_eq!(at("lee changed their own password")["fields"]["unlinks_company_account"], true);
    let odd = at("Somebody could not log in with the company account: disabled")["fields"]["subject"].as_str().unwrap();
    assert!(odd.starts_with("x\\u{d}\\u{a}{\"seq\":1}\\u{202e}yy") && odd.len() < 260, "{odd}");
    let files: String = std::fs::read_dir(s.data.join("audit")).unwrap().map(|f| String::from_utf8_lossy(&std::fs::read(f.unwrap().path()).unwrap()).into_owned()).collect();
    secrets.extend([secret, "ZZMARKZZ".into(), PASSWORD.into(), cookie.split_once('=').unwrap().1.into()]);
    secrets.extend(recovery.as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()));
    for secret in &secrets {
        assert!(secret.len() > 7 && !files.contains(secret.as_str()), "{}", files.lines().find(|l| l.contains(secret.as_str())).unwrap_or("too short to look for"));
    }

    // They fill neither the disk nor the page: a hundred at once and then one a minute.
    s.set(|_| {}).await;
    for _ in 0..150 {
        s.back(4, "", &HashMap::from([("state".into(), "made up".into())])).await;
    }
    let kept = s.log("action=session.login&result=failed&limit=500").await.len() as u64;
    assert!(kept <= 100 + start.elapsed().as_secs() / 60, "{kept}");
    s.admin.clear();
}

#[tokio::test]
async fn without_a_record_the_company_account_gives_nothing() {
    let s = Server::new().await;
    s.enters(person("ana", json!(["ops"]))).await;
    let lee = s.local_user("lee", "viewer").await;
    drop(lee);
    let data = std::env::temp_dir().join(format!("oxhive-oidc-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(&data).unwrap();
    for f in ["users.json", "oidc.json"] {
        std::fs::copy(s.data.join(f), data.join(f)).unwrap();
    }
    std::fs::write(data.join("audit"), "in the way").unwrap();
    let (app, _, manager, _) = open_all(&data);
    let mut b = Server { app, manager, idp: s.idp.clone(), data, admin: String::new(), admin_password: s.admin_password.clone() };
    b.admin = b.login("admin", &b.admin_password).await;
    let role = async || b.get(&b.admin, "/users").await[1]["access"]["role"].clone();
    b.refused(person("new", json!(["staff"])), "failed").await;
    assert_eq!(b.names().await, ["admin", "ana", "lee"]);
    b.enters(person("ana", json!(["ops"]))).await;
    // What they lose is taken away all the same, and is not given back.
    b.enters(person("ana", json!(["staff"]))).await;
    assert_eq!(role().await, "viewer");
    b.refused(person("ana", json!(["ops"])), "failed").await;
    assert_eq!(role().await, "viewer");
    let lee = b.login("lee", PASSWORD).await;
    assert_eq!(b.link(&lee, person("lee", json!([]))).await.location, "/#/signin/failed");
    assert_eq!(b.get(&lee, "/me").await["company"], json!(null));
    assert_eq!(b.call(&b.admin, "DELETE", "/oidc", None).await.status, 503);
    b.refused(person("eve", json!([])), "noaccess").await;
}

#[tokio::test]
async fn the_check_says_what_is_wrong() {
    let s = Server::new().await;
    let good = s.check(|c| c["client_secret"] = json!(null)).await;
    assert!(good.len() == 4 && good.values().all(|(state, _)| state == "ok"), "{good:?}");
    assert_eq!(s.names().await, ["admin"]);

    let wrong = async |name: &str, words: &str, change: &dyn Fn(&mut Value)| {
        let all = s.check(change).await;
        let (state, text) = all.get(name).unwrap_or_else(|| panic!("{all:?}"));
        assert!(state == "failed" && text.contains(words), "{name}: {words}: {all:?}");
        assert!(!format!("{all:?}").contains(SECRET));
    };
    let same = |_: &mut Value| {};
    wrong("Client", "client secret is wrong", &|c| c["client_secret"] = json!("another")).await;
    wrong("Redirect address", CALLBACK.replace("8080", "9090").as_str(), &|c| c["address"] = json!("http://127.0.0.1:9090")).await;
    wrong("Provider", "calls itself", &|c| c["issuer"] = json!(format!("{}/", s.idp.url))).await;
    wrong("Provider", "whole address", &|c| c["issuer"] = json!(s.idp.url.replace("/realm", ""))).await;
    wrong("Provider", "cannot connect", &|c| c["issuer"] = json!("http://127.0.0.1:1")).await;
    wrong("Provider", "does not exist", &|c| c["issuer"] = json!("https://oxhive.invalid")).await;
    s.idp.lie(|l| l.date = Some("Sun, 06 Nov 1994 08:49:37 GMT"));
    wrong("Clock", "ahead of", &same).await;
    s.idp.lie(|l| l.refuses_redirect = true);
    wrong("Redirect address", CALLBACK, &same).await;
    for (words, lie) in [
        ("redirect", Bad::Redirect(format!("{}/elsewhere", s.idp.url))), ("too long", Bad::Huge), ("valid JSON", Bad::Text("[]")),
    ] {
        for at in ["discovery", "keys"] {
            s.idp.lie(|l| drop(l.at.insert(at, lie.clone())));
            wrong("Provider", words, &same).await;
        }
    }
    assert_eq!(s.idp.hits("elsewhere"), 1, "only the address without what follows the name");
    // Where it leads us is looked at too.
    for (words, d) in [
        ("authorization_endpoint", json!({ "authorization_endpoint": "javascript:alert(1)" })), ("token_endpoint", json!({ "token_endpoint": "http://192.168.1.1/admin" })),
        ("not allowed", json!({ "jwks_uri": "https://169.254.169.254/latest" })), ("jwks_uri", json!({ "jwks_uri": null })), ("PKCE", json!({ "code_challenge_methods_supported": ["plain"] })),
        ("calls itself", json!({ "issuer": "https://login.example.com" })), ("authorization code", json!({ "response_types_supported": ["id_token"] })),
    ] {
        s.idp.lie(|l| l.discovery = d);
        wrong("Provider", words, &same).await;
    }
}

/// An HTTPS server with that certificate, which answers nothing else.
async fn with_certificate(name: &str, days: (i64, i64)) -> (String, String) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let (ca, issuer) = (p.self_signed(&ca_key).unwrap().pem(), rcgen::Issuer::from_params(&p, &ca_key));
    let mut p = rcgen::CertificateParams::new(vec![name.into()]).unwrap();
    let day = |d: i64| time::OffsetDateTime::from_unix_timestamp(now() as i64 + d * 86400).unwrap();
    (p.not_before, p.not_after) = (day(days.0), day(days.1));
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = p.signed_by(&key, &issuer).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()))
        .unwrap();
    let (acceptor, l) = (tokio_rustls::TlsAcceptor::from(Arc::new(config)), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    let url = format!("https://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move {
        loop {
            let (tcp, _) = l.accept().await.unwrap();
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let _ = tls.read(&mut [0; 4096]).await;
                let _ = tls.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n").await;
                let _ = tls.shutdown().await;
            }
        }
    });
    (url, ca)
}

#[tokio::test]
async fn the_check_explains_the_certificate() {
    let s = Server::new().await;
    for (name, days, known, words) in [
        ("127.0.0.1", (-1, 9), true, "no OpenID Connect provider"), ("127.0.0.1", (-1, 9), false, "authority this server does not know"),
        ("127.0.0.1", (-9, -1), true, "has expired"), ("127.0.0.1", (2, 9), true, "not valid yet"), ("example.com", (-1, 9), true, "another name"),
    ] {
        let (url, ca) = with_certificate(name, days).await;
        let all = s.check(|c| (c["issuer"], c["ca"]) = (json!(url), json!(if known { ca } else { String::new() }))).await;
        assert!(all["Provider"].1.contains(words), "{words}: {all:?}");
    }
}
