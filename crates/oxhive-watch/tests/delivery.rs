//! Real deliveries, always to fake receivers on this machine.

use oxhive_watch::api::{Watch, metrics_router, notices_router, router};
use oxhive_watch::config::{Config, Email, Secret, Tls, Webhook};
use oxhive_watch::engine::{Engine, Event, Message};
use oxhive_watch::notify::{Sender, sign, subject, text};
use oxhive_watch::source::*;
use oxhive_watch::{now, random_hex, write_private};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::{TlsAcceptor, rustls};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("oxhive-watch-test-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// Answers each request with the next reply, and the last one from then on.
async fn receiver(listener: TcpListener, replies: Vec<&'static str>, tls: Option<TlsAcceptor>) -> Seen {
    let seen = Seen::default();
    let out = seen.clone();
    tokio::spawn(async move {
        for i in 0..=usize::MAX {
            let (s, _) = listener.accept().await.unwrap();
            let (seen, tls) = (seen.clone(), tls.clone());
            let reply = replies[i.min(replies.len() - 1)];
            tokio::spawn(async move {
                match tls {
                    Some(t) => if let Ok(s) = t.accept(s).await { answer(s, seen, reply).await },
                    None => answer(s, seen, reply).await,
                }
            });
        }
    });
    out
}

async fn answer(s: impl AsyncRead + AsyncWrite + Unpin, seen: Seen, reply: &str) {
    let mut s = BufReader::new(s);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if s.read_line(&mut head).await.unwrap_or(0) == 0 {
            return;
        }
    }
    let head = head.to_lowercase();
    let n = head.lines().find_map(|l| l.strip_prefix("content-length: ")).map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; n];
    s.read_exact(&mut body).await.unwrap();
    seen.lock().unwrap().push((head, body));
    let _ = s.write_all(reply.as_bytes()).await;
    let _ = s.shutdown().await;
}

async fn listen() -> (TcpListener, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    (l, a)
}

fn hook(url: String) -> Webhook {
    Webhook { name: "ops".into(), url, secret_file: "x".into(), allow_private: true, ca_file: None, secret: Secret("a shared secret".into()), page: false, chat: None }
}

fn message() -> Message {
    let e = Event { key: "vm_stopped:100".into(), status: "started".into(), severity: "critical".into(), title: "Machine wéb stopped".into(), detail: "Why".into(), started: 5, ended: None };
    Message { id: "m1".into(), at: 10, node: "hive1".into(), test: false, alerts: vec![e] }
}

/// A certificate for `localhost` and the authority to trust.
// Enough for a fake server; the replacement needs a C toolchain with CMake.
#[allow(deprecated)]
fn certificate(dir: &Dir) -> (TlsAcceptor, PathBuf) {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let ca = dir.0.join("ca.pem");
    std::fs::write(&ca, c.cert.pem()).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(c.signing_key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![c.cert.der().clone()], key.into()).unwrap();
    (TlsAcceptor::from(Arc::new(config)), ca)
}

const OK: &str = "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n";

#[tokio::test]
async fn webhooks_are_signed_and_do_not_follow_redirects() {
    let (other, other_addr) = listen().await;
    let stolen = receiver(other, vec![OK], None).await;
    let (l, addr) = listen().await;
    let redirect: &'static str = format!("HTTP/1.1 307 X\r\nlocation: http://{other_addr}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").leak();
    let seen = receiver(l, vec![OK, redirect, "HTTP/1.1 503 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n", "HTTP/1.1 400 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"], None).await;
    let s = Sender::webhook(&hook(format!("http://{addr}/T0KEN"))).unwrap();
    let at = now();
    s.send(&message(), at).await.map_err(|f| f.text).unwrap();
    let (head, body) = seen.lock().unwrap()[0].clone();
    let signature = sign(&Secret("a shared secret".into()), "m1", at, &body).to_lowercase();
    assert!(head.contains(&format!("webhook-signature: {signature}\r\n")) && head.contains(&format!("webhook-timestamp: {at}\r\n")) && head.contains("webhook-id: m1\r\n"), "{head}");
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((&v["node"], &v["alerts"][0]["title"]), (&json!("hive1"), &json!("Machine wéb stopped")));

    let f = s.send(&message(), at).await.unwrap_err();
    assert!(f.refused && f.text.contains("redirect"), "{}", f.text);
    assert!(stolen.lock().unwrap().is_empty());
    assert!(!s.send(&message(), at).await.unwrap_err().refused);
    assert!(s.send(&message(), at).await.unwrap_err().refused);
}

#[tokio::test]
async fn a_chat_gets_what_it_understands_and_no_signature() {
    use oxhive_watch::chat::Service;
    let (l, addr) = listen().await;
    let seen = receiver(l, vec![OK, OK, "HTTP/1.1 403 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n", "HTTP/1.1 429 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"], None).await;
    let to = |service: Service, path: &str, token: Option<&str>| {
        let (url, chat) = service.at(Some(format!("http://{addr}/{path}")), token.map(str::to_owned), None).unwrap();
        Sender::webhook(&Webhook { chat: Some(chat), ..hook(url.into()) }).unwrap()
    };
    let ntfy = to(Service::Ntfy, "hive", Some("tk_1"));
    ntfy.send(&message(), 10).await.map_err(|f| f.text).unwrap();
    to(Service::Discord, "api/webhooks/1/T0KEN", None).send(&message(), 10).await.map_err(|f| f.text).unwrap();
    {
        let seen = seen.lock().unwrap();
        let v: Value = serde_json::from_slice(&seen[0].1).unwrap();
        assert!(seen[0].0.starts_with("post / ") && seen[0].0.contains("authorization: bearer tk_1\r\n") && !seen[0].0.contains("webhook-signature"), "{}", seen[0].0);
        assert_eq!((&v["topic"], &v["title"]), (&json!("hive"), &json!("[Oxhive hive1] Machine wéb stopped")));
        let v: Value = serde_json::from_slice(&seen[1].1).unwrap();
        assert!(seen[1].0.starts_with("post /api/webhooks/1/t0ken ") && v["content"].as_str().unwrap().contains("CRITICAL: Machine wéb stopped"), "{v}");
    }
    let f = ntfy.send(&message(), 10).await.unwrap_err();
    assert!(f.refused && f.text.contains("token"), "{}", f.text);
    assert!(!ntfy.send(&message(), 10).await.unwrap_err().refused, "too many is only for a while");
}

#[tokio::test]
async fn webhooks_stay_out_of_the_private_network() {
    let (l, addr) = listen().await;
    let seen = receiver(l, vec![OK], None).await;
    // By name, so that it is the check on connecting which has to stop it.
    let mut h = hook(format!("https://localhost:{}/T0KEN", addr.port()));
    h.allow_private = false;
    let f = Sender::webhook(&h).unwrap().send(&message(), now()).await.unwrap_err();
    assert!(f.text.contains("not allowed") && !f.text.contains("T0KEN"), "{}", f.text);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn webhooks_check_the_certificate() {
    let dir = Dir::new();
    let (tls, ca) = certificate(&dir);
    let (l, addr) = listen().await;
    let seen = receiver(l, vec![OK], Some(tls)).await;
    let mut h = hook(format!("https://localhost:{}/T0KEN", addr.port()));
    let f = Sender::webhook(&h).unwrap().send(&message(), now()).await.unwrap_err();
    assert!(!f.refused && !f.text.contains("T0KEN"), "{}", f.text);
    assert!(seen.lock().unwrap().is_empty());
    h.ca_file = Some(ca);
    Sender::webhook(&h).unwrap().send(&message(), now()).await.map_err(|f| f.text).unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// A minimal mail server. `starttls`: whether it offers encryption after connecting in the clear.
async fn smtp(listener: TcpListener, tls: TlsAcceptor, implicit: bool, starttls: bool) -> Arc<Mutex<String>> {
    let seen = Arc::new(Mutex::new(String::new()));
    let out = seen.clone();
    tokio::spawn(async move {
        loop {
            let (s, _) = listener.accept().await.unwrap();
            if implicit {
                if let Ok(s) = tls.accept(s).await {
                    talk(s, &seen, true, false).await;
                }
            } else if let Some(s) = talk(s, &seen, true, starttls).await
                && let Ok(s) = tls.accept(s).await
            {
                talk(s, &seen, false, false).await;
            }
        }
    });
    out
}

/// Returns the connection if the client asks to encrypt it.
async fn talk<S: AsyncRead + AsyncWrite + Unpin>(s: S, seen: &Mutex<String>, greet: bool, starttls: bool) -> Option<S> {
    let mut s = BufReader::new(s);
    if greet {
        s.write_all(b"220 hi\r\n").await.ok()?;
    }
    let mut data = false;
    loop {
        let mut line = String::new();
        if s.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        seen.lock().unwrap().push_str(&line);
        if data {
            if line == ".\r\n" {
                data = false;
                s.write_all(b"250 ok\r\n").await.ok()?;
            }
            continue;
        }
        let reply = match line.split_whitespace().next().unwrap_or("") {
            "EHLO" if starttls => "250-me\r\n250 STARTTLS\r\n",
            "EHLO" => "250-me\r\n250 AUTH PLAIN\r\n",
            "STARTTLS" => "220 go\r\n",
            "AUTH" => "235 ok\r\n",
            "DATA" => { data = true; "354 go\r\n" }
            "QUIT" => "221 bye\r\n",
            _ => "250 ok\r\n",
        };
        s.write_all(reply.as_bytes()).await.ok()?;
        s.flush().await.ok()?;
        if line.starts_with("STARTTLS") {
            return Some(s.into_inner());
        }
    }
}

fn mail(port: u16, tls: Tls, ca: Option<PathBuf>) -> Sender {
    Sender::email(&Email {
        name: "admins".into(), server: "localhost".into(), port: Some(port), tls, from: "Oxhive <a@example.com>".into(), to: vec!["b@example.com".into()],
        user: Some("u".into()), password_file: None, ca_file: ca, password: Secret("pa55word".into()), allow_private: false, page: false,
    }).unwrap()
}

#[tokio::test]
async fn mail_travels_encrypted_or_not_at_all() {
    let dir = Dir::new();
    let (tls, ca) = certificate(&dir);
    for (kind, implicit) in [(Tls::Implicit, true), (Tls::Starttls, false)] {
        let (l, addr) = listen().await;
        let seen = smtp(l, tls.clone(), implicit, true).await;
        mail(addr.port(), kind, Some(ca.clone())).send(&message(), now()).await.map_err(|f| f.text).unwrap();
        let text = seen.lock().unwrap().clone();
        assert!(text.contains("AUTH PLAIN") && text.contains("RCPT TO:<b@example.com>") && text.contains("<m1@oxhive>"), "{text}");
        // An unknown authority: it does not even introduce itself.
        let before = text.matches("AUTH").count();
        let f = mail(addr.port(), kind, None).send(&message(), now()).await.unwrap_err();
        assert!(!f.text.contains("pa55word"));
        assert_eq!(seen.lock().unwrap().matches("AUTH").count(), before);
    }
    // Somebody in between removed the offer to encrypt: nothing is sent in the clear.
    let (l, addr) = listen().await;
    let seen = smtp(l, tls, false, false).await;
    assert!(mail(addr.port(), Tls::Starttls, Some(ca)).send(&message(), now()).await.is_err());
    let text = seen.lock().unwrap().clone();
    assert!(!text.contains("AUTH") && !text.contains("DATA"), "{text}");
}

fn observation(at: u64, status: &str) -> Observation {
    let vm = Vm { id: 100, name: "web".into(), status: status.into(), cores: 1, memory: 1, disks: 1, ..Vm::default() };
    let feed = Feed { node: Node { hostname: Some("hive1".into()), ..Node::default() }, stores: vec![], vms: vec![vm], memory_ends: vec![], boxes: None, boxes_error: None, backups: Some(Backups::default()), backups_error: None, tasks: vec![], audit: None, drives: None, actions: None, qemu: None, locks: None, shelf_full: None, access: None, ups: None, mirror: None, certificate: None, clock: None };
    Observation { at, vm: Reading::Ok(feed), supervisor: Reading::Absent, cluster: Reading::Absent }
}

async fn until(what: &str, mut test: impl FnMut() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < Duration::from_secs(40), "{what} does not happen");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn an_alert_survives_a_restart_and_a_receiver_that_is_down_or_slow() {
    let dir = Dir::new();
    let file = dir.0.join("state.json");
    // Taken but not accepting HTTP yet: it hangs.
    let (l, addr) = listen().await;
    let mut slow = hook(format!("http://{addr}/"));
    slow.name = "slow".into();
    let (l2, addr2) = listen().await;
    let fine = receiver(l2, vec![OK], None).await;
    let config = Config { webhooks: vec![slow, hook(format!("http://{addr2}/"))], ..Config::default() };
    let start = |config: &Config| {
        let w = Watch::open(Engine::new(config.clone(), false), file.clone());
        let tasks: Vec<_> = config.webhooks.iter().map(|h| tokio::spawn(w.clone().deliver(h.name.clone(), Sender::webhook(h).unwrap()))).collect();
        (w, tasks)
    };
    let (w, tasks) = start(&config);
    let base = now() - 200;
    for i in 0..10 {
        w.observed(observation(base + i * 15, if i == 0 { "running" } else { "stopped" })).await;
    }
    until("the delivery that works", || fine.lock().unwrap().len() == 1).await;
    // It dies while the slow one has the message half-sent.
    tasks.iter().for_each(|t| t.abort());
    until("the saving of what was sent", || {
        let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        v["queue"].as_array().unwrap().len() == 1
    }).await;
    drop(w);
    let seen = receiver(l, vec![OK], None).await;
    let (w, tasks) = start(&config);
    until("the delivery after restarting", || !seen.lock().unwrap().is_empty()).await;
    until("an empty queue", || w.engine().delivery("slow").1 == 0).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fine.lock().unwrap().len(), 1, "the one that had it does not get it twice");
    let id = |s: &Seen| serde_json::from_slice::<Value>(&s.lock().unwrap().last().unwrap().1).unwrap()["id"].clone();
    assert_eq!(id(&seen), id(&fine));
    tasks.iter().for_each(|t| t.abort());
}

#[tokio::test]
async fn a_damaged_record_is_set_aside_and_told() {
    let dir = Dir::new();
    let file = dir.0.join("state.json");
    write_private(&file, b"{\"alerts\": 3").unwrap();
    let w = Watch::open(Engine::new(Config::default(), false), file.clone());
    assert!(w.engine().notes[0].contains("damaged"));
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    // Nor can a drive that does not accept writing stop it.
    let w = Watch::open(Engine::new(Config::default(), false), dir.0.join("missing").join("state.json"));
    w.observed(observation(now(), "running")).await;
    w.observed(observation(now() + 15, "running")).await;
    assert_eq!(w.engine().notes.len(), 1);
}

#[tokio::test]
async fn everything_but_health_needs_its_own_token() {
    let dir = Dir::new();
    let w = Watch::open(Engine::new(Config::default(), false), dir.0.join("state.json"));
    w.observed(observation(now(), "running")).await;
    let serve = async |app| {
        let (l, addr) = listen().await;
        tokio::spawn(async move { axum::serve(l, app).await });
        addr
    };
    let local = serve(router(w.clone(), "own", "reader")).await;
    let remote = serve(metrics_router(w.clone(), "reader")).await;
    let http = client().unwrap();
    let get = async |addr: SocketAddr, path: &str, token: &str| {
        let r = http.get(format!("http://{addr}{path}")).bearer_auth(token).send().await.unwrap();
        (r.status().as_u16(), r.headers().get("content-type").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default(), r.text().await.unwrap())
    };
    assert_eq!(get(local, "/healthz", "").await.0, 200);
    for addr in [local, remote] {
        for bad in ["", "own", "readerx"] {
            let (code, _, body) = get(addr, "/metrics", bad).await;
            assert!(code == 401 && !body.contains("web"), "{bad}");
        }
        let (code, kind, body) = get(addr, "/metrics", "reader").await;
        assert!(code == 200 && kind.starts_with("text/plain; version=0.0.4") && body.contains("name=\"web\""));
    }
    assert_eq!(get(local, "/v1/alerts", "reader").await.0, 401, "the one that scrapes cannot do anything else");
    let v: Value = serde_json::from_str(&get(local, "/v1/alerts", "own").await.2).unwrap();
    assert_eq!((&v["fresh"], &v["sources"][0]["state"], &v["backups_scheduled"]), (&json!(true), &json!("ok"), &json!(false)));
    assert_eq!(get(remote, "/v1/alerts", "own").await.0, 404);
    let r = http.post(format!("http://{local}/v1/silences")).bearer_auth("own").json(&json!({ "target": "backup", "minutes": 5 })).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 204);
}

#[tokio::test]
async fn tells_missing_modules_from_broken_ones() {
    let dir = Dir::new();
    let (l, vm) = listen().await;
    let seen = receiver(l, vec!["HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"nothing\":1}"], None).await;
    // Reserved but not listening.
    let closed = tokio::net::TcpSocket::new_v4().unwrap();
    closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut s = Sources { vm, supervisor: closed.local_addr().unwrap(), cluster_dir: dir.0.clone(), token: "own".into(), client: client().unwrap() };
    let o = s.observe().await;
    assert_eq!(o.sources().iter().map(|s| s.state).collect::<Vec<_>>(), ["error", "absent", "absent"]);
    assert!(seen.lock().unwrap()[0].0.contains("authorization: bearer own"));
    std::fs::write(dir.0.join("api.addr"), "10.0.0.1:80").unwrap();
    std::fs::write(dir.0.join("api.token"), "x").unwrap();
    s.vm = "10.0.0.1:80".parse().unwrap();
    let o = s.observe().await;
    assert!(matches!((&o.vm, &o.cluster), (Reading::Error(a), Reading::Error(b)) if a.contains("not on this machine") && b.contains("not on this machine")));
    std::fs::write(dir.0.join("api.addr"), closed.local_addr().unwrap().to_string()).unwrap();
    assert!(matches!(s.observe().await.cluster, Reading::Error(e) if e.contains("not running")), "it belongs to a cluster, so it should be there");
}

#[tokio::test]
async fn another_module_tells_everybody_something_that_is_not_an_alert() {
    let dir = Dir::new();
    let mut second = hook("http://127.0.0.1:1/".into());
    second.name = "second".into();
    let config = Config { webhooks: vec![hook("http://127.0.0.1:1/".into()), second], ..Config::default() };
    let w = Watch::open(Engine::new(config, false), dir.0.join("state.json"));
    let none = Watch::open(Engine::new(Config::default(), false), dir.0.join("other.json"));
    let http = client().unwrap();
    let post = async |w: &Arc<Watch>, token: &str, body: Value| {
        let (l, addr) = listen().await;
        let app = router(w.clone(), "own", "reader").merge(notices_router(w.clone(), "notice"));
        tokio::spawn(async move { axum::serve(l, app).await });
        let r = http.post(format!("http://{addr}/v1/notices")).bearer_auth(token).json(&body).send().await.unwrap();
        // The token of the notices opens nothing else.
        let other = http.get(format!("http://{addr}/v1/alerts")).bearer_auth("notice").send().await.unwrap();
        assert_eq!(other.status().as_u16(), 401);
        r.status().as_u16()
    };
    let notice = json!({ "title": "Week of hive1: nothing to do", "text": "One\nTwo" });
    for bad in ["", "own", "reader"] {
        assert_eq!(post(&w, bad, notice.clone()).await, 401);
    }
    assert_eq!(post(&none, "notice", notice.clone()).await, 400, "there is nobody to tell");
    for bad in [json!({ "title": "", "text": "x" }), json!({ "title": "a\r\nBcc: x", "text": "x" }), json!({ "title": "x", "text": "y".repeat(4001) })] {
        assert_eq!(post(&w, "notice", bad).await, 400);
    }
    assert_eq!(post(&w, "notice", notice).await, 204);
    let m = w.engine().next("ops", now()).unwrap().message;
    assert_eq!(w.engine().next("second", now()).unwrap().message, m);
    assert!(subject(&m).ends_with("] Week of hive1: nothing to do") && text(&m).starts_with("Week of hive1: nothing to do\n\nOne\nTwo\n\nNode "), "{}", text(&m));
    // It is not an alert: nothing is under way because of it.
    assert_eq!(w.engine().firing().count(), 0);
}

#[tokio::test]
async fn a_destination_is_added_tried_and_removed_from_the_page() {
    let dir = Dir::new();
    let file = dir.0.join("state.json");
    let config = Config { webhooks: vec![hook("http://127.0.0.1:1/".into())], ..Config::default() };
    let (l, addr) = listen().await;
    let seen = receiver(l, vec![OK], None).await;
    let w = Watch::open(Engine::new(config.clone(), false), file.clone());
    let (l, api) = listen().await;
    let app = router(w.clone(), "own", "reader").merge(notices_router(w.clone(), "notice"));
    tokio::spawn(async move { axum::serve(l, app).await });
    let http = client().unwrap();
    let ask = async |method: &str, path: &str, token: &str, body: Value| {
        let r = http.request(method.parse().unwrap(), format!("http://{api}{path}")).bearer_auth(token).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    };
    let new = |name: &str, inside: bool| json!({ "kind": "webhook", "name": name, "url": format!("http://{addr}/T0KEN"), "secret": "0123456789-S3CRET", "inside": inside });
    for token in ["", "reader", "notice"] {
        assert_eq!(ask("POST", "/v1/destinations", token, new("mine", true)).await.0, 401);
        assert_eq!(ask("DELETE", "/v1/destinations/ops", token, Value::Null).await.0, 401);
    }
    let mut encrypted = new("mine", false);
    encrypted["url"] = json!(format!("https://{addr}/T0KEN"));
    for bad in [new("mine", false), encrypted, new("ops", true), json!({ "kind": "webhook", "name": "mine", "url": ["S3CRET"] })] {
        let (code, why) = ask("POST", "/v1/destinations", "own", bad).await;
        assert!(code == 400 && !why.contains("S3CRET") && !why.contains("T0KEN"), "{code} {why}");
    }
    assert!(!dir.0.join("destinations.json").exists());
    let (code, reply) = ask("POST", "/v1/destinations", "own", new("mine", true)).await;
    assert_eq!((code, reply.as_str()), (200, "{\"name\":\"mine\",\"target\":\"127.0.0.1\"}"));
    assert_eq!(ask("POST", "/v1/destinations", "own", new("mine", true)).await.0, 400, "the name is taken");
    let view = ask("GET", "/v1/alerts", "own", Value::Null).await.1;
    assert!(!view.contains("S3CRET") && !view.contains("T0KEN"), "{view}");
    let v: Value = serde_json::from_str(&view).unwrap();
    assert_eq!((&v["destinations"][0]["page"], &v["destinations"][1]["page"], &v["destinations"][1]["target"]), (&json!(false), &json!(true), &json!("127.0.0.1")));

    assert_eq!(ask("POST", "/v1/destinations/mine/test", "own", Value::Null).await.0, 204);
    until("the test", || seen.lock().unwrap().len() == 1).await;
    // Only one is told, and one that is not there is never taken for everybody.
    let notice = json!({ "title": "Only for you", "text": "x" });
    assert_eq!(ask("POST", "/v1/notices/other", "notice", notice.clone()).await.0, 404);
    assert_eq!(ask("POST", "/v1/notices/mine", "own", notice.clone()).await.0, 401);
    assert_eq!(ask("POST", "/v1/notices/mine", "notice", notice).await.0, 204);
    until("the notice", || seen.lock().unwrap().len() == 2).await;
    assert_eq!(w.engine().delivery("ops").1, 0);

    // What was sent and not written down yet would be sent again after the restart, as it should, and the count would be another.
    until("the notice to be written down as sent", || {
        let v: Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        v["queue"].as_array().is_some_and(|q| q.iter().all(|i| i["destination"] != "mine")) && v["deliveries"]["mine"]["sent"] == 2
    }).await;

    // After a restart it is still there, and attended.
    let again = Watch::open(Engine::new(config, false), file);
    assert_eq!(again.engine().destinations(), ["ops", "mine"]);
    again.attend_added();
    again.engine().test("mine", now()).unwrap();
    until("the test after a restart", || seen.lock().unwrap().len() == 3).await;

    assert_eq!(ask("DELETE", "/v1/destinations/ops", "own", Value::Null).await.0, 409, "the one of root stays");
    assert_eq!(ask("DELETE", "/v1/destinations/other", "own", Value::Null).await.0, 404);
    assert_eq!(ask("DELETE", "/v1/destinations/mine", "own", Value::Null).await.0, 204);
    assert_eq!(w.engine().destinations(), ["ops"]);
    assert!(!std::fs::read_to_string(dir.0.join("destinations.json")).unwrap().contains("S3CRET"));
    assert_eq!(ask("POST", "/v1/destinations", "own", new("mine", true)).await.0, 200, "the name is free again");
}

#[tokio::test]
async fn the_mail_of_the_page_stays_out_of_what_nobody_accepted() {
    let dir = Dir::new();
    let (tls, ca) = certificate(&dir);
    let (l, addr) = listen().await;
    let seen = smtp(l, tls, true, false).await;
    let mut e = Email {
        name: "admins".into(), server: "localhost".into(), port: Some(addr.port()), tls: Tls::Implicit, from: "a@example.com".into(), to: vec!["b@example.com".into()],
        user: None, password_file: None, ca_file: Some(ca), password: Secret::default(), allow_private: false, page: true,
    };
    assert!(Sender::email(&e).unwrap().send(&message(), now()).await.unwrap_err().text.contains("not allowed"));
    assert!(seen.lock().unwrap().is_empty());
    // Accepted: the certificate goes on being checked by the name, though it connects to the address that was looked at.
    e.allow_private = true;
    Sender::email(&e).unwrap().send(&message(), now()).await.map_err(|f| f.text).unwrap();
    assert!(seen.lock().unwrap().contains("RCPT TO:<b@example.com>"));
}
