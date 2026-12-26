//! Passkeys, with a device of our own that signs like the real ones.

use super::*;
use aws_lc_rs::{rand::SystemRandom, signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair}};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

const HERE: &str = "http://localhost:8080";
/// What goes before the point in a public key of this kind.
const P256: &[u8] = &[0x30, 0x59, 0x30, 0x13, 6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7, 3, 0x42, 0];
const PRESENT: u8 = 1;
const CHECKED: u8 = 5;

struct Device {
    pair: EcdsaKeyPair,
    id: Vec<u8>,
    count: AtomicU32,
}

/// What a browser would sign, to change one thing at a time.
struct Say<'a> {
    kind: &'a str,
    origin: &'a str,
    name: &'a str,
    flags: u8,
    crossed: bool,
}
const GOOD: Say = Say { kind: "webauthn.get", origin: HERE, name: "localhost", flags: CHECKED, crossed: false };

impl Device {
    fn new() -> Self {
        let id = auth::random_hex(16).unwrap().into_bytes();
        Self { pair: EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap(), id, count: AtomicU32::new(0) }
    }

    fn id(&self) -> String {
        BASE64.encode(&self.id)
    }

    fn said(&self, options: &Value, say: &Say) -> (Vec<u8>, Vec<u8>) {
        let client = json!({ "type": say.kind, "challenge": options["challenge"], "origin": say.origin, "crossOrigin": say.crossed }).to_string();
        let count = self.count.fetch_add(1, SeqCst).wrapping_add(1);
        let data = [&Sha256::digest(say.name)[..], &[say.flags], &count.to_be_bytes()].concat();
        (client.into_bytes(), data)
    }

    fn new_key(&self, options: &Value, name: &str) -> Value {
        let (client, mut data) = self.said(options, &Say { kind: "webauthn.create", flags: CHECKED | 0x40, ..GOOD });
        data.extend([0; 16]);
        data.extend((self.id.len() as u16).to_be_bytes());
        data.extend(&self.id);
        let public = [P256, self.pair.public_key().as_ref()].concat();
        json!({ "name": name, "client_data": BASE64.encode(client), "authenticator_data": BASE64.encode(data), "public_key": BASE64.encode(public) })
    }

    fn sign(&self, options: &Value, say: &Say) -> Value {
        let (client, data) = self.said(options, say);
        let message = [&data[..], &Sha256::digest(&client)[..]].concat();
        let signature = self.pair.sign(&SystemRandom::new(), &message).unwrap();
        json!({ "id": self.id(), "client_data": BASE64.encode(client), "authenticator_data": BASE64.encode(data), "signature": BASE64.encode(signature) })
    }
}

fn only(password: &str) -> Option<Value> {
    Some(json!({ "password": password }))
}

impl Server {
    async fn add(&self, who: &str, password: &str, name: &str) -> Device {
        self.put(who, password, name, Device::new()).await
    }

    async fn put(&self, who: &str, password: &str, name: &str, d: Device) -> Device {
        let (status, options) = self.call(who, "POST", "/account/passkeys", only(password)).await;
        assert_eq!(status, 200, "{options}");
        assert_eq!(self.call(who, "PUT", "/account/passkeys", Some(d.new_key(&options, name))).await, (StatusCode::NO_CONTENT, json!("")));
        d
    }

    /// With the passkey alone.
    async fn enter(&self, ip: u8, d: &Device, say: &Say<'_>) -> (u16, String) {
        let options = send(&self.app, ip, "", "POST", "/login/passkey", None).await.1;
        let (status, _, cookie) = send(&self.app, ip, "", "PUT", "/login/passkey", Some(d.sign(&options, say))).await;
        (status.as_u16(), cookie)
    }

    /// Makes the passkeys the second factor and returns the recovery codes.
    async fn require(&self, who: &str, password: &str, d: &Device) -> (StatusCode, Value) {
        let options = self.call(who, "POST", "/account/second-factor", None).await.1;
        self.call(who, "PUT", "/account/second-factor", Some(json!({ "password": password, "passkey": d.sign(&options, &GOOD) }))).await
    }

    async fn after_password(&self, ip: u8, user: &str, password: &str, passkey: Value) -> (u16, Value, String) {
        let body = json!({ "user": user, "password": password, "passkey": passkey });
        let (status, body, cookie) = send(&self.app, ip, "", "POST", "/login", Some(body)).await;
        (status.as_u16(), body, cookie)
    }
}

#[tokio::test]
async fn a_passkey_alone_lets_in_and_nothing_that_looks_like_one_does() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([100])).await;
    assert_eq!(s.status(&ana, "POST", "/account/passkeys", only("wrong")).await, 403, "a session left open is not enough");
    let d = s.add(&ana, PASSWORD, "laptop").await;
    let list = s.get(&ana, "/account/passkeys").await;
    assert_eq!((&list["possible"], &list["items"][0]["name"], &list["items"][0]["here"]), (&json!(true), &json!("laptop"), &json!(true)));

    let (status, cookie) = s.enter(3, &d, &GOOD).await;
    assert_eq!(status, 200);
    assert_eq!(s.get(&cookie, "/me").await["user"], "ana");
    assert_eq!(s.status(&cookie, "GET", "/vms/101", None).await, 404, "with the access of ana, no more");
    s.login("ana", PASSWORD).await; // The password still works alone until they ask for more.

    for (ip, what, say) in [
        (10, "a page that copies this one", Say { origin: "https://localhost.example.com", ..GOOD }),
        (11, "another port of this name", Say { origin: "http://localhost:9999", ..GOOD }),
        (12, "another server", Say { name: "example.com", ..GOOD }),
        (13, "inside a page of others", Say { crossed: true, ..GOOD }),
        (14, "the answer to adding one", Say { kind: "webauthn.create", ..GOOD }),
        (15, "nobody was there", Say { flags: 4, ..GOOD }),
        (16, "it was not checked who", Say { flags: PRESENT, ..GOOD }),
    ] {
        assert_eq!(s.enter(ip, &d, &say).await, (401, String::new()), "{what}");
    }
    let begin = async || send(&s.app, 20, "", "POST", "/login/passkey", None).await.1;
    let enter = async |ip, body: Value| send(&s.app, ip, "", "PUT", "/login/passkey", Some(body)).await.0.as_u16();
    // Signed by another device, or with something changed after signing.
    let mut other = Device::new();
    other.id = d.id.clone();
    other.count = AtomicU32::new(1000);
    assert_eq!(enter(20, other.sign(&begin().await, &GOOD)).await, 401);
    assert_eq!(enter(21, Device::new().sign(&begin().await, &GOOD)).await, 401, "of nobody");
    let mut changed = d.sign(&begin().await, &GOOD);
    changed["authenticator_data"] = other.sign(&begin().await, &GOOD)["authenticator_data"].clone();
    assert_eq!(enter(22, changed).await, 401);
    // A challenge that is not ours, one that is for another thing and one used twice.
    let made_up = json!({ "challenge": BASE64.encode([255; 56]) });
    assert_eq!(enter(23, d.sign(&made_up, &GOOD)).await, 401);
    let proof = s.call(&ana, "POST", "/account/second-factor", None).await.1;
    assert_eq!(enter(24, d.sign(&proof, &GOOD)).await, 401, "it is to prove it with a session, not to enter");
    let options = begin().await;
    let good = d.sign(&options, &GOOD);
    assert_eq!(enter(25, good.clone()).await, 200);
    assert_eq!(enter(26, good).await, 401, "seen by somebody");
    assert_eq!(enter(26, d.sign(&options, &GOOD)).await, 401, "each challenge is worth one session");
    // The challenges die with the process that made them.
    let options = begin().await;
    let (app, ..) = open(&s.data);
    assert_eq!(send(&app, 1, "", "PUT", "/login/passkey", Some(d.sign(&options, &GOOD))).await.0, 401);
    let options = send(&app, 1, "", "POST", "/login/passkey", None).await.1;
    assert_eq!(send(&app, 1, "", "PUT", "/login/passkey", Some(d.sign(&options, &GOOD))).await.0, 200, "the passkey does not");
}

#[tokio::test]
async fn a_copied_device_and_guessing_are_noticed() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    let d = s.add(&ana, PASSWORD, "key").await;
    assert_eq!(s.enter(3, &d, &GOOD).await.0, 200);
    d.count.store(0, SeqCst);
    assert_eq!(s.enter(3, &d, &GOOD).await.0, 401, "its count went back");
    d.count.store(500, SeqCst);
    assert_eq!(s.enter(3, &d, &GOOD).await.0, 200);
    // Many good ones from one address do not close it, and many bad ones do.
    for _ in 0..12 {
        assert_eq!(s.enter(4, &d, &GOOD).await.0, 200);
    }
    let nobody = Device::new();
    for _ in 0..8 {
        assert_eq!(s.enter(5, &nobody, &GOOD).await.0, 401);
    }
    assert_eq!(s.enter(5, &d, &GOOD).await.0, 429);
}

#[tokio::test]
async fn as_a_second_factor_from_start_to_end() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    let bob = s.user("bob", "viewer", json!(null)).await;
    assert_eq!(s.require(&ana, PASSWORD, &Device::new()).await.0, 403, "there is none yet");
    let (d, of_bob) = (s.add(&ana, PASSWORD, "key").await, s.add(&bob, PASSWORD, "key").await);
    let other = s.login("ana", PASSWORD).await;
    assert_eq!(s.require(&ana, "wrong", &d).await.0, 403);
    assert_eq!(s.require(&ana, PASSWORD, &of_bob).await.0, 403);
    let (status, body) = s.require(&ana, PASSWORD, &d).await;
    assert_eq!(status, 200, "{body}");
    let recovery: Vec<String> = serde_json::from_value(body["recovery"].clone()).unwrap();
    assert_eq!(s.status(&other, "GET", "/me", None).await, 401, "the other sessions end");
    let me = s.get(&ana, "/me").await;
    assert_eq!((&me["second_factor"], &me["authenticator"], &me["recovery_left"]), (&json!(true), &json!(false), &json!(10)));

    // The password alone gives nothing, except what is needed to ask for the passkey.
    let (status, body, cookie) = s.try_login(3, "ana", PASSWORD, "").await;
    assert_eq!((status, cookie.as_str(), &body["second_factor"]), (401, "", &json!(true)));
    assert_eq!(body["passkey"]["ids"], json!([d.id()]));
    assert!(s.try_login(3, "ana", "wrong", "").await.1["passkey"].is_null(), "not to whoever does not know the password");
    // Without checking who holds it, it is worth as a second factor.
    let touched = Say { flags: PRESENT, ..GOOD };
    assert_eq!(s.after_password(3, "ana", "wrong", d.sign(&body["passkey"], &touched)).await.0, 401);
    assert_eq!(s.after_password(3, "ana", PASSWORD, of_bob.sign(&body["passkey"], &touched)).await.0, 401, "the one of bob");
    let answer = d.sign(&body["passkey"], &touched);
    let (status, _, cookie) = s.after_password(3, "ana", PASSWORD, answer.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(s.get(&cookie, "/me").await["user"], "ana");
    assert_eq!(s.after_password(3, "ana", PASSWORD, answer).await.0, 401);
    // The challenge of one is worth nothing for another.
    let for_ana = s.try_login(4, "ana", PASSWORD, "").await.1["passkey"].clone();
    assert_eq!(s.require(&bob, PASSWORD, &of_bob).await.0, 200);
    assert_eq!(s.after_password(4, "bob", PASSWORD, of_bob.sign(&for_ana, &GOOD)).await.0, 401);
    // A recovery code, once.
    assert_eq!(s.try_login(4, "ana", PASSWORD, &recovery[0]).await.0, 200);
    assert_eq!(s.try_login(4, "ana", PASSWORD, &recovery[0]).await.0, 401);

    // It cannot be left without any, nor go away with less than the two things.
    let one = format!("/account/passkeys/{}", d.id());
    assert_eq!(s.status(&ana, "DELETE", &one, only(PASSWORD)).await, 409);
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", only(PASSWORD)).await, 403);
    let options = s.call(&ana, "POST", "/account/second-factor", None).await.1;
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", Some(json!({ "password": PASSWORD, "passkey": d.sign(&options, &GOOD) }))).await, 204);
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", only(PASSWORD)).await, 409);
    s.login("ana", PASSWORD).await;
    assert_eq!(s.enter(5, &d, &GOOD).await.0, 200, "it stays as a way in alone");
    assert_eq!(s.status(&bob, "DELETE", &one, only(PASSWORD)).await, 404, "of another");
    assert_eq!(s.status(&ana, "DELETE", &one, only("wrong")).await, 403);
    assert_eq!(s.status(&ana, "DELETE", &one, only(PASSWORD)).await, 204);
    assert_eq!(s.enter(5, &d, &GOOD).await.0, 401);
}

#[tokio::test]
async fn whoever_knows_only_the_password_does_not_leave_a_way_in() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    // With the second factor on, adding a passkey or an authenticator takes it too.
    let first = s.add(&ana, PASSWORD, "first").await;
    let recovery = s.require(&ana, PASSWORD, &first).await.1["recovery"].clone();
    for path in ["/account/passkeys", "/account/totp"] {
        assert_eq!(s.status(&ana, "POST", path, only(PASSWORD)).await, 403, "{path}");
        assert_eq!(s.status(&ana, "POST", path, Some(json!({ "password": PASSWORD, "code": "000000" }))).await, 403, "{path}");
    }
    let begin = Some(json!({ "password": PASSWORD, "code": recovery[0] }));
    let (status, options) = s.call(&ana, "POST", "/account/passkeys", begin).await;
    assert_eq!((status, &options["ids"]), (StatusCode::OK, &json!([first.id()])));
    let second = Device::new();
    let new = second.new_key(&options, "second");
    // What was begun is of that session and that password.
    let other = s.user("bob", "viewer", json!(null)).await;
    assert_eq!(s.status(&other, "PUT", "/account/passkeys", Some(new.clone())).await, 409);
    assert_eq!(s.status(&ana, "PUT", "/account/passkeys", Some(new.clone())).await, 204);
    assert_eq!(s.status(&ana, "PUT", "/account/passkeys", Some(new)).await, 409, "once");

    // Only the ones that they say stay after changing the password, and at least one if it is needed.
    let password = |keep: Value| Some(json!({ "current": PASSWORD, "new": "another for these tests", "keep_passkeys": keep }));
    assert_eq!(s.status(&ana, "PUT", "/account/password", password(json!([]))).await, 409);
    assert_eq!(s.status(&ana, "PUT", "/account/password", password(json!([second.id()]))).await, 204);
    assert_eq!(s.enter(3, &first, &GOOD).await.0, 401);
    assert_eq!(s.enter(3, &second, &GOOD).await.0, 200);
    assert_eq!(s.try_login(3, "ana", "another for these tests", "").await.0, 401, "still with a second factor");

    // A password that an administrator sets takes them all away, and does not take the second factor away.
    let body = json!({ "access": { "role": "viewer", "vms": null }, "disabled": false, "password": PASSWORD });
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", Some(body)).await, 204);
    assert_eq!(s.enter(4, &second, &GOOD).await.0, 401);
    let (status, body, _) = s.try_login(4, "ana", PASSWORD, "").await;
    assert_eq!((status, &body["second_factor"], &body["passkey"]), (401, &json!(true), &json!(null)));
    assert_eq!(s.try_login(4, "ana", PASSWORD, recovery[1].as_str().unwrap()).await.0, 200);
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana/totp", None).await, 204);
    s.login("ana", PASSWORD).await;
}

#[tokio::test]
async fn nobody_gets_the_passkeys_of_whoever_had_their_name() {
    let s = Server::new().await;
    let ana = s.user("ana", "administrator", json!(null)).await;
    let d = s.add(&ana, PASSWORD, "key").await;
    let kept = std::fs::read(s.data.join("passkeys.json")).unwrap();
    // Disabled, it does not let in either.
    let body = json!({ "access": { "role": "administrator", "vms": null }, "disabled": true });
    let revision = s.get(&s.admin, "/users").await.as_array().unwrap().iter().find(|u| u["name"] == "ana").unwrap()["revision"].as_str().unwrap().to_string();
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana?revision=0", Some(body.clone())).await, 409, "somebody else changed her");
    assert_eq!(s.status(&s.admin, "PUT", &format!("/users/ana?revision={revision}"), Some(body)).await, 204);
    let places = |r: &str| (format!("/downloads/inside?revision={r}"), Some(json!({ "places": ["nas.example.com:443"] })));
    let shown = s.get(&s.admin, "/downloads").await["revision"].as_str().unwrap().to_string();
    let put = async |r: &str| { let (at, b) = places(r); s.status(&s.admin, "PUT", &at, b).await };
    assert_eq!([put(&shown).await, put(&shown).await], [204, 409], "the second time it is another list");
    assert_eq!(s.enter(3, &d, &GOOD).await.0, 401);
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana", None).await, 204);
    assert!(!std::fs::read_to_string(s.data.join("passkeys.json")).unwrap().contains(&d.id()));
    s.user("ana", "viewer", json!([])).await;
    assert_eq!(s.enter(3, &d, &GOOD).await.0, 401);
    // A version that does not know that file would have left it there.
    std::fs::write(s.data.join("passkeys.json"), kept).unwrap();
    let (app, ..) = open(&s.data);
    let options = send(&app, 1, "", "POST", "/login/passkey", None).await.1;
    assert_eq!(send(&app, 1, "", "PUT", "/login/passkey", Some(d.sign(&options, &GOOD))).await.0, 401);
    // Damaged, it does not start: it would let in with only the password whoever asked for more.
    std::fs::write(s.data.join("passkeys.json"), "{").unwrap();
    assert!(auth::Auth::load(&s.data).is_err());
    // The other file has nothing that an earlier version does not know.
    assert!(!s.saved().contains("passkey"));
}

#[tokio::test]
async fn with_an_address_there_are_no_passkeys() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    let d = s.add(&ana, PASSWORD, "key").await;
    let at = async |host: &str, https: bool, method: &str, path: &str| {
        let mut r = Request::builder().method(method).uri(format!("/api{path}")).header("host", host).header("cookie", if https { ana.replace("oxhive_session", "__Host-oxhive_session") } else { ana.clone() }).header(api::CSRF_HEADER, "1");
        if https {
            r = r.header("x-forwarded-proto", "https");
        }
        let r = r.body(Body::empty()).unwrap();
        let res = s.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1)))).oneshot(r).await.unwrap();
        (res.status().as_u16(), serde_json::from_slice::<Value>(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap())
    };
    for (host, https) in [("192.0.2.1", true), ("[2001:db8::1]:8006", true), ("node.example.com", false)] {
        assert_eq!(at(host, https, "POST", "/login/passkey").await.0, 400, "{host}");
    }
    let (status, options) = at("node.example.com", true, "POST", "/login/passkey").await;
    assert_eq!((status, &options["at"]), (200, &json!("node.example.com")));
    // The one of a name is not asked for at another, and a browser that lied would not get in.
    assert_eq!(at("node.example.com", true, "POST", "/account/second-factor").await.1, json!(null));
    assert_eq!(s.enter(3, &d, &Say { origin: "https://node.example.com", name: "node.example.com", ..GOOD }).await.0, 401);
}

#[tokio::test]
async fn one_challenge_opens_one_session_however_many_ask_at_once() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    // Without a count, like the ones that are kept on several devices, only the challenge stops it.
    let d = s.put(&ana, PASSWORD, "key", Device { count: AtomicU32::new(u32::MAX), ..Device::new() }).await;
    let options = send(&s.app, 3, "", "POST", "/login/passkey", None).await.1;
    let all = (0..10).map(|ip| {
        d.count.store(u32::MAX, SeqCst);
        let answer = d.sign(&options, &GOOD);
        send(&s.app, 30 + ip, "", "PUT", "/login/passkey", Some(answer))
    });
    let all: Vec<_> = all.collect();
    let mut good = 0;
    for r in futures_util::future::join_all(all).await {
        good += (r.0 == 200) as u32;
    }
    assert_eq!(good, 1);
}

#[tokio::test]
async fn a_passkey_also_proves_who_says_who_is_told_of_the_alerts() {
    let s = Server::new().await;
    s.watched().await;
    let d = s.add(&s.admin, &s.admin_password, "laptop").await;
    let new = |name: &str, password: &str, passkey: Value| Some(json!({ "destination": { "kind": "webhook", "name": name, "url": "http://127.0.0.1:1/x", "secret": "0123456789-S3CRET", "inside": true }, "proof": { "password": password, "passkey": passkey } }));
    let begin = async || s.call(&s.admin, "POST", "/account/second-factor", None).await.1;
    let add = async |body: Option<Value>| s.call(&s.admin, "POST", "/alerts/destinations", body).await.0.as_u16();
    // Having one is not yet asking for it.
    assert_eq!(add(new("early", &s.admin_password, d.sign(&begin().await, &GOOD))).await, 403);
    assert_eq!(s.require(&s.admin, &s.admin_password, &d).await.0, 200);

    let (other, options) = (Device::new(), begin().await);
    assert_eq!(add(new("a", &s.admin_password, json!(null))).await, 403);
    assert_eq!(add(new("a", &s.admin_password, other.sign(&options, &GOOD))).await, 403, "of nobody");
    assert_eq!(add(new("a", &s.admin_password, d.sign(&begin().await, &Say { origin: "https://localhost.example.com", ..GOOD }))).await, 403, "from a page that copies this one");
    assert_eq!(add(new("a", "wrong", d.sign(&begin().await, &GOOD))).await, 403);
    let good = d.sign(&begin().await, &GOOD);
    assert_eq!(add(new("a", &s.admin_password, good.clone())).await, 200);
    assert_eq!(add(new("b", &s.admin_password, good)).await, 403, "used once");
    let there = s.get(&s.admin, "/alerts").await["data"]["destinations"].clone();
    assert_eq!((there.as_array().unwrap().len(), &there[0]["name"]), (1, &json!("a")));
}
