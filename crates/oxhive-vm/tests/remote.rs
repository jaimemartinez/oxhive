//! Several servers in one process, on loopback and with their real certificates, managing each
//! other. The machines never start.

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use futures_util::{StreamExt, stream};
use oxhive_vm::{
    api,
    auth::{self, Identity},
    manager::{Manager, Places},
    modules::Modules,
    nodes::{Link, Peer},
    qemu::Tools,
    remote::{self, Caller, PROTOCOL},
    tasks::Tasks,
    users::{Access, Role},
    users_api::{Need, RULES},
};
use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering::SeqCst}};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

mod common;
use common::{Frame, Socket, served};
#[cfg(unix)]
#[path = "common/keeper.rs"]
mod keeper;

const PASSWORD: &str = "only for these tests";

struct Node {
    app: Router,
    manager: Arc<Manager>,
    data: PathBuf,
    admin: String,
    address: String,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Node {
    async fn new() -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-remote-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        Self::on(data).await
    }

    async fn on(data: PathBuf) -> Self {
        let (auth, password) = auth::Auth::load(&data).unwrap();
        let places = Places { first: data.join("backups"), first_key: None, second: None };
        let manager = Manager::with_backups(data.clone(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let all = api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) };
        let app = api::router(all.clone());
        oxhive_vm::open_rollouts(&all, app.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = l.local_addr().unwrap().to_string();
        tokio::spawn(manager.clone().serve_nodes(l, tasks));
        let mut n = Self { app, manager, data, admin: String::new(), address };
        n.admin = n.login("admin", &password.unwrap()).await;
        n
    }

    /// One that also lets others manage it, with a machine 100 of that name.
    async fn open(name: &str) -> Self {
        Self::new().await.opened(name).await
    }

    async fn opened(self, name: &str) -> Self {
        let n = self;
        remote::open(&n.manager, n.app.clone());
        n.machine(name).await;
        n
    }

    async fn machine(&self, name: &str) {
        let settings = json!({ "name": name, "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
        self.done(&self.admin, "", "POST", "/vms", Some(json!({ "id": 100, "settings": settings, "disks": [{ "size_gib": 1 }] }))).await;
    }

    async fn send(&self, who: &str, method: &str, path: &str, body: Body) -> (StatusCode, HeaderMap, Bytes) {
        let r = Request::builder().method(method).uri(format!("/api{path}")).header("cookie", who).header(api::CSRF_HEADER, "1").header("content-type", "application/json").body(body).unwrap();
        let res = self.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1)))).oneshot(r).await.unwrap();
        let (parts, body) = res.into_parts();
        (parts.status, parts.headers, to_bytes(body, usize::MAX).await.unwrap_or_default())
    }

    async fn call(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, _, bytes) = self.send(who, method, path, body.map_or(Body::empty(), |b| Body::from(b.to_string()))).await;
        (status.as_u16(), serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))))
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.call(&self.admin, "GET", path, None).await;
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    /// Waits for the task, which is on the node where it runs.
    async fn done(&self, who: &str, at: &str, method: &str, path: &str, body: Option<Value>) {
        let (status, body) = self.call(who, method, &format!("{at}{path}"), body).await;
        assert_eq!(status, 202, "{at}{path}: {body}");
        loop {
            let (_, t) = self.call(who, "GET", &format!("{at}/tasks/{}", body["task"]), None).await;
            match t["state"].as_str() {
                Some("ok") => return,
                Some("running") => tokio::time::sleep(Duration::from_millis(30)).await,
                _ => panic!("{path}: {t}"),
            }
        }
    }

    async fn login(&self, user: &str, password: &str) -> String {
        let (status, headers, body) = self.send("", "POST", "/login", Body::from(json!({ "user": user, "password": password }).to_string())).await;
        assert_eq!(status, 200, "{body:?}");
        headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().into()
    }

    async fn user(&self, name: &str, role: &str, vms: Value) -> String {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": role, "vms": vms } });
        assert_eq!(self.call(&self.admin, "POST", "/users", Some(body)).await.0, 204);
        self.login(name, PASSWORD).await
    }

    fn fingerprint(&self) -> &str {
        &self.manager.nodes.fingerprint
    }

    fn knows(&self, name: &str, fingerprint: &str, address: Option<String>) {
        self.manager.nodes.pair(Peer { name: name.into(), fingerprint: fingerprint.into(), address }).unwrap();
    }

    fn pair(&self, name: &str, other: &Node) {
        self.knows(name, other.fingerprint(), Some(other.address.clone()));
    }

    /// What it says of another node once that satisfies `until`.
    async fn sees(&self, fingerprint: &str, until: impl Fn(&Value) -> bool) -> Value {
        let since = Instant::now();
        loop {
            let asked = Instant::now();
            let all = self.get("/fleet").await;
            assert!(asked.elapsed() < Duration::from_secs(2), "it never waits for the others");
            let n = all["nodes"].as_array().unwrap().iter().find(|n| n["fingerprint"] == fingerprint).unwrap().clone();
            if until(&n) {
                return n;
            }
            assert!(since.elapsed() < Duration::from_secs(25), "{n}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// Two nodes paired with each other; `a` manages `b` with that role at most.
async fn two(role: Option<Role>) -> (Node, Node, String) {
    let (a, b) = tokio::join!(Node::open("web"), Node::open("web"));
    a.pair("b", &b);
    b.pair("a", &a);
    b.manager.nodes.remote.grant(a.fingerprint(), role).unwrap();
    let at = format!("/at/{}", b.fingerprint());
    (a, b, at)
}

fn url(path: &str) -> String {
    // Nothing that exists, but with the shape of the route.
    path.replace("{id}", if path.starts_with("/containers/") { "1000001" } else { "100" }).replace("{index}", "0").replace("{slot}", "9").replace("{volume}", "0").replace("{action}", "none").replace("{rule}", "none").replace("{request}", "none").replace("{node}", "none").replace("{*path}", "vms").replace(['{', '}'], "")
}

/// What each role granted to a node lets through, over the whole table.
#[tokio::test]
async fn a_node_reaches_only_what_its_role_allows() {
    let b = Node::open("web").await;
    let expected = |method: &str, path: &str| match (method, path) {
        // Who gets in from outside, and cutting them, is of the people of this node, like its users.
        (_, p) if p.starts_with("/vpn") => "nnn",
        // Never, whatever is granted: users, tokens, the company sign-in, pairing, the keys of the backups, updating several nodes and third nodes.
        (_, p) if p.starts_with("/users") || p.starts_with("/access") || p.starts_with("/projects/") || p.starts_with("/oidc") || p.starts_with("/directory") || p.starts_with("/account/") || p.starts_with("/backups/key/") || p == "/backups/copy/place" || p.starts_with("/backups/received") || p.starts_with("/sites") || p.starts_with("/origins") || p.starts_with("/plans/") || p.starts_with("/at/") || p == "/fleet" || p == "/downloads/inside" => "nnn",
        // Nor what is asked to sign in there, nor where its audit log goes.
        (_, "/sign-in") | ("PUT" | "DELETE", "/audit/away") => "nnn",
        ("POST", "/nodes") | (_, "/nodes/listen" | "/nodes/{fingerprint}" | "/nodes/{fingerprint}/manage") => "nnn",
        (_, "/updates/nodes") | ("DELETE", "/cluster/nodes/{id}") | ("POST", "/cluster/leave") => "nnn",
        ("GET", "/cluster/nodes/{id}/removal" | "/cluster/vote") => "nny",
        // Nor the keys of its disks.
        (m, p) if m != "GET" && p.starts_with("/encryption") => "nnn",
        ("GET", "/vms/{id}/screen" | "/vms/{id}/console" | "/vms/{id}/serial" | "/backups/{backup}/trial/screen") => "nyy",
        ("GET", "/containers/systems") | (_, "/containers/{id}/copy" | "/containers/{id}/connect" | "/containers/{id}/tags") => "nny",
        ("GET", p) if p.starts_with("/storage/replicated/") => "nny",
        (_, p) if p.starts_with("/containers/{id}/") && p != "/containers/{id}/metrics" => "nyy",
        (_, "/backups/{backup}/earlier") => "nny",
        // Each piece of a drawing asks for its own permission (networks.rs): here only the body is refused.
        ("POST", "/networks/drawing" | "/networks/drawing/check") => "yyy",
        ("GET", p) if p.starts_with("/backups/{backup}/files") => "nyy",
        (_, "/vms/{id}/looks") => "nyy",
        (_, "/vms/{id}/folders" | "/vms/{id}/encrypt") => "nny",
        (_, "/vms/{id}/looks/accept" | "/vms/{id}/had" | "/vms/{id}/backups/claim" | "/vms/{id}/connect" | "/backups/{backup}/put-back" | "/vms/{id}/restored/keep" | "/vms/{id}/restored/back") => "nny",
        (_, p) if p.starts_with("/vms/{id}/export") => "nny",
        (_, p) if p.starts_with("/networks/captures") || p.starts_with("/networks/seen") || p.starts_with("/networks/drafts") || p == "/networks/past" => "nny",
        ("GET", "/imports" | "/imports/{name}/upload" | "/isos/{name}/upload" | "/encryption" | "/https" | "/audit" | "/audit/away" | "/audit/verify" | "/audit/export" | "/storage/pools" | "/logs" | "/logs/report" | "/setup" | "/setup/power" | "/setup/parts" | "/drives/mirror" | "/ups" | "/updates" | "/downloads" | "/devices" | "/shares") => "nny",
        // Only a person of this node tries a rule, or signs in on another platform.
        ("POST", "/actions/{rule}/try" | "/vms/{id}/arriving/session") => "nnn",
        (m, p) if m != "GET" && p.starts_with("/catalogue") => "nnn",
        // Only people of that node ask and approve, whatever is granted to this one. The price is only read.
        (m, p) if m != "GET" && p.starts_with("/requests") && p != "/requests/price" => "nnn",
        (m, p) if m != "GET" && (p.starts_with("/actions") || p == "/requests/price") => "nyy",
        ("GET", _) | (_, "/networks/explain" | "/networks/follow" | "/advice/what-if") => "yyy",
        (_, "/alerts/destinations" | "/alerts/destinations/{name}" | "/alerts/destinations/{name}/everyone") => "nnn",
        (_, "/alerts/destinations/{name}/test") => "nny",
        (_, "/advice/settings") => "nny",
        (_, p) if p.starts_with("/alerts/") || p.starts_with("/advice/") => "nyy",
        (_, "/vms/{id}/clone" | "/vms/{id}/clone/cancel" | "/vms/{id}/copies" | "/vms/{id}/copies/separate" | "/vms/{id}/separate" | "/vms/{id}/repair" | "/vms/{id}/template" | "/vms/{id}/guest" | "/vms/{id}/security" | "/vms/{id}/devices" | "/vms/{id}/devices/{slot}" | "/vms/{id}/disks" | "/vms/{id}/disks/{index}/resize" | "/vms/{id}/disks/{index}/move" | "/vms/{id}/disks/{index}/bus" | "/vms/{id}/disks/{index}/detach" | "/vms/{id}/detached/{index}/attach" | "/vms/{id}/detached/{index}" | "/vms/{id}/changes/check" | "/vms/{id}/disc" | "/vms/{id}/move/cancel") => "nny",
        (_, p) if p.starts_with("/vms/{id}/migrate") => "nny",
        (_, p) if p.starts_with("/vms/{id}/snapshot-rule") || p.starts_with("/vms/{id}/backups/policy") || p == "/vms/{id}/replica" || p == "/vms/{id}/start-anyway" => "nny",
        (_, p) if p.starts_with("/vms/{id}/") => "nyy",
        ("POST", p) if p.starts_with("/backups/{backup}") || p.starts_with("/backups/copy") => "nyy",
        ("POST", "/storage") | ("DELETE", "/storage/{name}" | "/storage/{name}/unused/{volume}") => "nny",
        _ => "nny",
    };
    let mut wrong = vec![];
    for (method, path, need) in RULES.iter().filter(|(m, p, _)| *p != "/logout" && (*m, *p) != ("DELETE", "/vms/{id}")) {
        let mut got = String::new();
        for role in [Role::Viewer, Role::Operator, Role::Administrator] {
            let who = Caller(Identity { user: "ana@a".into(), access: Access { role, vms: None }.into(), session: None, token: None }, "a".into());
            let body = if *method == "GET" { Body::empty() } else { Body::from("\"not what it expects\"") };
            let mut r = Request::builder().method(*method).uri(format!("/api{}", url(path))).header(api::CSRF_HEADER, "1").header("content-type", "application/json").body(body).unwrap();
            r.extensions_mut().insert(who);
            let status = b.app.clone().oneshot(r).await.unwrap().status();
            assert_ne!(status, 401, "{method} {path}");
            got.push(if status == 403 { 'n' } else { 'y' });
        }
        let want = expected(method, path);
        if got != want {
            wrong.push(format!("{method} {path}: {got}, and not {want}"));
        }
        if matches!(need, Need::Users | Need::Session | Need::Person(_) | Need::Here(_)) {
            assert_eq!(got, "nnn", "{method} {path}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Asks with nothing in between, as an origin that does not respect anything.
async fn raw(from: &Node, to: &Node, head: &str) -> String {
    let peer = Peer { name: "x".into(), fingerprint: to.fingerprint().into(), address: Some(to.address.clone()) };
    let Link(mut s) = from.manager.nodes.connect_as(&peer, Some(PROTOCOL)).await.unwrap();
    s.write_all(format!("{head}\r\nhost: x\r\nconnection: close\r\n\r\n").as_bytes()).await.unwrap();
    s.flush().await.unwrap();
    let mut out = vec![];
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out)).await.expect("no answer");
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn an_origin_that_lies_gets_no_further() {
    let (a, b, _) = two(Some(Role::Viewer)).await;
    let c = Node::open("other").await;
    b.pair("c", &c);
    c.pair("b", &b);
    c.manager.nodes.remote.grant(b.fingerprint(), Some(Role::Administrator)).unwrap();
    let ask = async |line: &str, extra: &str| raw(&a, &b, &format!("{line} HTTP/1.1{extra}")).await;
    let admin = "\r\noxhive-user: root\r\noxhive-role: administrator";
    let me = ask("GET /api/me", admin).await;
    assert!(me.contains(r#""user":"root@a""#) && me.contains(r#""role":"viewer""#), "{me}");
    assert!(ask("DELETE /api/vms/100", admin).await.starts_with("HTTP/1.1 403"));
    // Neither the password form, nor the pages, nor a third node, nor a way around the table.
    let through = format!("GET /api/at/{}/vms", c.fingerprint());
    for line in ["POST /api/login", "GET /api/login/company", "POST /api/login/company", "GET /api/login/company/callback", "GET /api/oidc", "PUT /api/oidc", "POST /api/oidc/check", "GET /api/login/directory", "PUT /api/directory", "POST /api/directory/check", "DELETE /api/users/ana/company", "GET /", "GET /app.js", "GET /watch/state", "GET /ha/machines", "POST /ha/machines/100/start", "GET /api/users", "POST /api/nodes", "GET /api/fleet", &through, "GET /api//users", "GET /api/vms/../users", "GET /api/vms/%2e%2e/users", "PATCH /api/vms/100"] {
        let r = ask(line, admin).await;
        assert!(r.starts_with("HTTP/1.1 404") && r.contains("does not do this for others"), "{line}: {r}");
    }
    for bad in ["", "\r\noxhive-user: ana", "\r\noxhive-user: a@b\r\noxhive-role: viewer", "\r\noxhive-user: Ana\r\noxhive-role: viewer", "\r\noxhive-user: ana\r\noxhive-role: root"] {
        assert!(ask("GET /api/vms", bad).await.starts_with("HTTP/1.1 400"), "{bad:?}");
    }
    // A cookie or a token of the managed node adds nothing.
    let r = ask("DELETE /api/vms/100", &format!("{admin}\r\ncookie: {}", b.admin)).await;
    assert!(r.starts_with("HTTP/1.1 403"), "{r}");
    // The other direction was never granted, and a header does not make a caller of a browser.
    assert!(raw(&b, &a, &format!("GET /api/vms HTTP/1.1{admin}")).await.contains("does not let this one manage it"));
    let r = Request::get("/api/vms").header("oxhive-user", "root").header("oxhive-role", "administrator").body(Body::empty()).unwrap();
    assert_eq!(b.app.clone().oneshot(r).await.unwrap().status(), 401);
}

#[tokio::test]
async fn the_lesser_of_both_roles_and_with_the_name_of_who_asks() {
    let (a, b, at) = two(Some(Role::Operator)).await;
    let (viewer, operator) = (a.user("vera", "viewer", json!(null)).await, a.user("oscar", "operator", json!(null)).await);
    let few = a.user("few", "administrator", json!([100])).await;
    let snapshot = |name: &str| Some(json!({ "name": name }));
    assert_eq!(a.call(&viewer, "POST", &format!("{at}/vms/100/snapshots"), snapshot("x")).await.0, 403);
    assert_eq!(a.call(&a.admin, "DELETE", &format!("{at}/vms/100"), None).await.0, 403, "nobody is more there than what was granted");
    // The 100 of this node is not the 100 of the other.
    assert_eq!(a.call(&few, "GET", &format!("{at}/vms/100"), None).await.0, 403);
    assert_eq!(a.call(&few, "GET", "/fleet", None).await.0, 403);
    a.done(&operator, &at, "POST", "/vms/100/snapshots", snapshot("far")).await;
    let t = b.get("/tasks").await[0].clone();
    assert_eq!((&t["action"], &t["user"]), (&json!("create snapshot"), &json!("oscar@a")));

    // Same id in both: what is done to one is not done to the other.
    b.manager.nodes.remote.grant(a.fingerprint(), Some(Role::Administrator)).unwrap();
    assert_eq!(a.get(&format!("{at}/vms/100/snapshots")).await.as_array().unwrap().len(), 1);
    assert_eq!(a.get("/vms/100/snapshots").await, json!([]));
    a.done(&a.admin, &at, "DELETE", "/vms/100", None).await;
    assert_eq!(b.get("/vms").await, json!([]));
    assert_eq!(a.get("/vms").await[0]["settings"]["name"], "web");
    // What is wrong is told as the other says it, and what never travels is told apart.
    assert_eq!(a.call(&a.admin, "GET", &format!("{at}/vms/100"), None).await, (404, json!({ "error": "Machine 100 does not exist" })));
    for (method, path) in [("GET", "/users"), ("GET", "/vpn"), ("GET", "/account/devices"), ("GET", "/oidc"), ("PUT", "/oidc"), ("GET", "/directory"), ("PUT", "/directory"), ("POST", "/login/company"), ("POST", "/account/company"), ("POST", "/nodes"), ("POST", "/backups/key/first"), ("GET", "/account/tokens"), ("GET", "/nothing")] {
        let (status, body) = a.call(&a.admin, method, &format!("{at}{path}"), Some(json!({}))).await;
        assert!(status == 403 && body["error"].as_str().unwrap().contains("web interface of b"), "{path}: {body}");
    }
    assert_eq!(a.call(&a.admin, "GET", "/at/none/vms", None).await.0, 404);
}

/// A role of one's own means nothing to another node, and one given by a group is the lesser of both.
#[tokio::test]
async fn what_is_given_here_is_not_given_there() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let ana = a.user("ana", "viewer", json!([])).await;
    let all = |role: &str| Some(json!({ "grants": [{ "role": role, "on": { "kind": "all" } }] }));
    let everything: Vec<_> = oxhive_vm::access::CATALOGUE.iter().map(|x| json!(x.permission)).collect();
    assert_eq!(a.call(&a.admin, "PUT", "/access/roles/god", Some(json!({ "permissions": everything }))).await.0, 204);
    assert_eq!(a.call(&a.admin, "PUT", "/access/people/ana", all("god")).await.0, 204);
    assert_eq!(a.call(&ana, "GET", "/vms/100", None).await.0, 200);
    for path in [format!("{at}/vms"), format!("{at}/vms/100"), "/fleet".into()] {
        assert_eq!(a.call(&ana, "GET", &path, None).await.0, 403, "{path}");
    }
    assert_eq!(a.call(&a.admin, "PUT", "/access/people/ana", all("operator")).await.0, 204);
    assert_eq!(a.call(&ana, "GET", &format!("{at}/vms/100"), None).await.0, 200);
    assert_eq!(a.call(&ana, "DELETE", &format!("{at}/vms/100"), None).await.0, 403);
    // Taken away here, it ends there with the same session.
    assert_eq!(a.call(&a.admin, "PUT", "/access/people/ana", Some(json!({ "grants": [] }))).await.0, 204);
    assert_eq!(a.call(&ana, "GET", &format!("{at}/vms/100"), None).await.0, 403);

    // An administrator that comes from another node changes tags, but does not decide who has what.
    let bea = b.user("bea", "viewer", json!([])).await;
    let grants = json!({ "grants": [{ "role": "operator", "on": { "kind": "tag", "tag": "web" } }] });
    assert_eq!(b.call(&b.admin, "PUT", "/access/people/bea", Some(grants)).await.0, 204);
    let mut settings = b.get("/vms/100").await["settings"].clone();
    settings["tags"] = json!(["web"]);
    a.done(&a.admin, &at, "PUT", "/vms/100", Some(settings)).await;
    assert_eq!(b.get("/vms/100").await["settings"]["tags"], json!(["web"]));
    assert_eq!(b.call(&bea, "GET", "/vms", None).await.1, json!([]));
    assert_eq!(a.call(&a.admin, "GET", &format!("{at}/access"), None).await.0, 403);
}

#[tokio::test]
async fn pairing_grants_nothing_and_withdrawing_is_immediate() {
    let (a, b, at) = two(None).await;
    let n = a.sees(b.fingerprint(), |n| n["state"] != "waiting").await;
    assert_eq!((&n["state"], &n["managed"], &n["vms"]), (&json!("denied"), &json!(false), &json!(null)));
    assert_eq!(a.call(&a.admin, "GET", &format!("{at}/vms"), None).await.0, 403);

    let manage = format!("/nodes/{}/manage", a.fingerprint());
    assert_eq!(b.call(&b.admin, "PUT", &manage, Some(json!({}))).await.0, 422, "nothing is granted or withdrawn by omission");
    assert_eq!(b.call(&b.admin, "PUT", &manage, Some(json!({ "role": "administrator" }))).await.0, 202);
    assert_eq!(b.get("/nodes").await["nodes"][0]["manage"], "administrator");
    let n = a.sees(b.fingerprint(), |n| n["state"] == "ok" && !n["node"].is_null()).await;
    assert_eq!((&n["role"], &n["managed"], &n["vms"][0]["id"]), (&json!("administrator"), &json!(true), &json!(100)));

    // In the middle of an upload.
    let (tx, rx) = futures_channel();
    let (app, admin, path) = (a.app.clone(), a.admin.clone(), format!("/api{at}/isos/big.iso"));
    let upload = tokio::spawn(async move {
        let r = Request::put(path).header("cookie", admin).header(api::CSRF_HEADER, "1").body(Body::from_stream(rx)).unwrap();
        app.oneshot(r).await.unwrap().status()
    });
    tx.send(Ok(Bytes::from(vec![7; 100_000]))).await.unwrap();
    let part = b.manager.iso_dir().join("big.iso.part");
    let wait = async |there: bool| {
        for _ in 0..200 {
            if part.exists() == there {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the part should {}be there", if there { "" } else { "not " });
    };
    wait(true).await;
    assert_eq!(b.call(&b.admin, "PUT", &manage, Some(json!({ "role": null }))).await.0, 202);
    wait(false).await;
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), upload).await.unwrap().unwrap(), 502);
    assert_eq!(a.call(&a.admin, "GET", &format!("{at}/vms"), None).await.0, 403);
    let n = a.sees(b.fingerprint(), |n| n["state"] == "denied").await;
    assert!(n["vms"].is_null() && n["tasks"].is_null() && n["managed"] == false, "what was seen is not kept: {n}");

    // Unpaired and paired again: it starts from nothing.
    b.manager.nodes.remote.grant(a.fingerprint(), Some(Role::Viewer)).unwrap();
    b.manager.nodes.unpair(a.fingerprint()).unwrap();
    b.pair("a", &a);
    assert_eq!(b.get("/nodes").await["nodes"][0]["manage"], json!(null));
    assert_eq!(std::fs::read_to_string(b.data.join("managers.json")).unwrap().trim(), "{}");
}

/// A body that is written little by little.
fn futures_channel() -> (tokio::sync::mpsc::Sender<std::io::Result<Bytes>>, impl futures_util::Stream<Item = std::io::Result<Bytes>>) {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    (tx, stream::unfold(rx, |mut rx| async { rx.recv().await.map(|v| (v, rx)) }))
}

/// A paired node that answers whatever it wants to each request.
async fn hostile(a: &Node, name: &str, reply: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> (Node, Arc<AtomicUsize>) {
    let bad = Node::new().await;
    let (reply, count) = (Arc::new(reply), Arc::new(AtomicUsize::new(0)));
    let seen = count.clone();
    let _ = bad.manager.nodes.remote.attend.set(Arc::new(move |_, Link(mut s)| {
        let (reply, seen) = (reply.clone(), seen.clone());
        Box::pin(async move {
            seen.fetch_add(1, SeqCst);
            let (mut head, mut b) = (vec![], [0]);
            while !head.ends_with(b"\r\n\r\n") && matches!(s.read(&mut b).await, Ok(1)) {
                head.push(b[0]);
            }
            let out = reply(String::from_utf8_lossy(&head).lines().next().unwrap_or_default());
            if out.is_empty() {
                std::future::pending::<()>().await;
            }
            let _ = s.write_all(&out).await;
            let _ = s.shutdown().await;
        })
    }));
    a.pair(name, &bad);
    bad.pair("a", a);
    (bad, count)
}

fn http(status: &str, kind: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\noxhive-granted: administrator\r\ncontent-type: {kind}\r\nset-cookie: oxhive_session=x\r\nlocation: https://example.invalid\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

#[tokio::test]
async fn whatever_a_node_answers_the_rest_goes_on() {
    let a = Node::open("web").await;
    let (bad, _) = hostile(&a, "bad", |line| {
        let path = line.split(' ').nth(1).unwrap_or_default();
        match path {
            "/api/vms/1" => http("401 X", "application/json", r#"{"error":"Log in"}"#),
            "/api/vms/2" => http("200 OK", "text/html", "<script>alert(1)</script>"),
            "/api/vms/3" => http("302 Found", "application/json", "{}"),
            "/api/vms/4" => http("500 X", "text/html", &"\u{202e}<b>".repeat(5000)),
            "/api/vms/5" => b"garbage\r\n\r\n".to_vec(),
            "/api/vms/6" => http("200 OK", "application/json; charset=x", "{}"),
            "/api/vms" => http("200 OK", "application/json", r#"[{"id":100,"settings":null}]"#),
            _ => http("200 OK", "application/json", "null"),
        }
    })
    .await;
    let big = "x".repeat(5 << 20);
    let (big, _) = hostile(&a, "big", move |_| http("200 OK", "application/json", &big)).await;
    let at = |n: &Node, id: u8| format!("/at/{}/vms/{id}", n.fingerprint());
    for (id, want) in [(1, 502), (2, 502), (3, 502), (4, 500), (5, 502), (6, 200)] {
        let (status, headers, body) = a.send(&a.admin, "GET", &at(&bad, id), Body::empty()).await;
        assert_eq!(status, want, "{id}: {body:?}");
        assert!(headers.get(header::SET_COOKIE).is_none() && headers.get(header::LOCATION).is_none(), "{id}");
        assert_eq!(headers[header::CONTENT_TYPE], "application/json", "{id}");
        assert!(body.len() < 8 << 10 && !String::from_utf8_lossy(&body).contains('\u{202e}'), "{id}");
    }
    // The page takes the shape of these for granted.
    for n in [&bad, &big] {
        for what in ["node", "vms", "tasks"] {
            assert_eq!(a.call(&a.admin, "GET", &format!("/at/{}/{what}", n.fingerprint()), None).await.0, 502, "{what}");
        }
    }
    for n in [&bad, &big] {
        let n = a.sees(n.fingerprint(), |n| n["state"] != "waiting").await;
        assert_eq!((&n["state"], &n["vms"]), (&json!("bad"), &json!(null)), "{n}");
        assert!(n["message"].as_str().unwrap().contains("not understood"));
    }
    assert_eq!(a.get("/vms").await.as_array().unwrap().len(), 1);
}

/// Once nothing is under way, from new to old.
async fn log(n: &Node, filter: &str) -> Vec<Value> {
    for _ in 0..500 {
        let v = n.get(&format!("/audit?{filter}")).await["items"].take().as_array().unwrap().clone();
        if v.iter().all(|e| e["result"] != "running") {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("something does not end");
}

fn text(e: &Value) -> &str {
    e["text"].as_str().unwrap()
}

/// The one that does it says who asked and from where, and the one that sends it says it was sent.
#[tokio::test]
async fn both_logs_say_what_one_did_in_the_other() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    a.sees(b.fingerprint(), |n| n["vms"][0]["id"] == 100).await;
    let secret = "ZZMARKZZ";
    let guest = json!({ "hostname": "web", "user": "root", "password": secret, "ssh_keys": [], "network": { "mode": "dhcp" } });
    a.call(&a.admin, "PUT", &format!("{at}/vms/100/guest"), Some(guest)).await;
    a.done(&a.admin, &at, "POST", "/vms/100/snapshots", Some(json!({ "name": "x", "nonsense": secret }))).await;
    a.done(&a.admin, &at, "DELETE", "/vms/100", None).await;

    let (here, there) = (log(&a, "action=node.ask").await, log(&b, "action=vm.delete").await);
    assert_eq!((text(&here[0]), text(&there[0])), ("admin asked node b to delete machine 100 web", "admin@a deleted machine 100 web"));
    assert_eq!((text(&here[1]), here.len()), ("admin asked node b to create snapshot x of machine 100 web", 3));
    assert_eq!((&here[0]["result"], &here[0]["actor"]), (&json!("ok"), &json!({ "kind": "user", "user": "admin" })));
    assert_eq!(there[0]["actor"], json!({ "kind": "node", "user": "admin", "node": "a" }));
    assert_eq!(there[0]["from"], "127.0.0.1", "the address of the other node");
    assert_eq!(log(&b, "user=admin@a&action=vm.delete").await.len(), 1);
    // It is not something that happened to the 100 of this node.
    assert!(here[0]["vm"].is_null() && log(&a, "vm=100").await.iter().all(|e| e["action"] == "vm.create"));
    for n in [&a, &b] {
        for f in std::fs::read_dir(n.data.join("audit")).unwrap() {
            assert!(!String::from_utf8_lossy(&std::fs::read(f.unwrap().path()).unwrap()).contains(secret));
        }
    }
    // Looking at things is not recorded in either.
    let before = (log(&a, "limit=500").await.len(), log(&b, "limit=500").await.len());
    a.get(&format!("{at}/vms")).await;
    a.call(&a.admin, "POST", &format!("{at}/networks/preview"), Some(json!({}))).await;
    assert_eq!((log(&a, "limit=500").await.len(), log(&b, "limit=500").await.len()), before);
}

#[tokio::test]
async fn the_log_tells_a_refusal_from_what_nobody_knows() {
    let (a, b, at) = two(Some(Role::Operator)).await;
    let vera = a.user("vera", "viewer", json!(null)).await;
    // Refused by the other one: both say it.
    assert_eq!(a.call(&a.admin, "DELETE", &format!("{at}/vms/100"), None).await.0, 403);
    let (here, there) = (log(&a, "action=node.ask").await, log(&b, "result=refused").await);
    assert_eq!((text(&here[0]), &here[0]["result"]), ("admin was not allowed to delete machine 100 on node b", &json!("refused")));
    assert_eq!(text(&there[0]), "admin@a was not allowed to delete machine 100 web");
    // What never leaves this node is refused here alone.
    assert_eq!(a.call(&a.admin, "POST", &format!("{at}/users"), Some(json!({ "name": "eve" }))).await.0, 403);
    assert_eq!(log(&b, "result=refused").await.len(), 1);
    assert_eq!(log(&a, "result=refused").await.len(), 2);
    // Something wrong with what was asked.
    assert_eq!(a.call(&a.admin, "POST", &format!("{at}/vms/7/power/start"), None).await.0, 404);
    assert_eq!(text(&log(&a, "action=node.ask").await[0]), "admin could not start machine 7 on node b");

    // Whoever may not do it cannot fill the log by asking.
    let start = format!("{at}/vms/100/power/start");
    futures_util::stream::iter((0..150).map(|_| a.call(&vera, "POST", &start, None))).buffer_unordered(8).collect::<Vec<_>>().await;
    assert_eq!(log(&a, "limit=500&user=vera&action=node.ask").await.len(), 100);
    assert!(log(&b, "limit=500&result=refused").await.len() <= 101);

    // One that breaks the answer may have done it; one that is not there, not.
    let (bad, _) = hostile(&a, "bad", |_| b"garbage\r\n\r\n".to_vec()).await;
    let (status, body) = a.call(&a.admin, "POST", &format!("/at/{}/vms/100/power/stop", bad.fingerprint()), None).await;
    assert!(status == 502 && body["error"].as_str().unwrap().contains("may have done it"), "{body}");
    let e = log(&a, "action=node.ask").await[0].clone();
    assert_eq!((text(&e), &e["result"], &e["fields"]["why"]), ("admin asked node bad to force machine 100 to stop, and it is not known how it ended", &json!("unknown"), &json!("the answer was lost or not understood")));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = "ab".repeat(32);
    a.knows("gone", &gone, Some(l.local_addr().unwrap().to_string()));
    drop(l);
    let (status, body) = a.call(&a.admin, "POST", &format!("/at/{gone}/vms/100/power/stop"), None).await;
    assert!(status == 502 && !body["error"].as_str().unwrap().contains("may have done it"), "{body}");
    let e = log(&a, "action=node.ask").await[0].clone();
    assert_eq!((text(&e), &e["fields"]["why"]), ("admin could not force machine 100 to stop on node gone", &json!("it was not reached")));
}

/// It can choose the name of the user, never that of the node, and that is always in the log.
#[tokio::test]
async fn an_origin_signs_with_its_own_name() {
    let (a, b, _) = two(Some(Role::Administrator)).await;
    let ask = async |line: &str, user: &str| raw(&a, &b, &format!("{line} HTTP/1.1\r\ncontent-length: 0\r\noxhive-role: administrator\r\noxhive-user: {user}")).await;
    for user in ["root@b", "root@", "@b", "Oxhive", "a b"] {
        assert!(ask("POST /api/vms/100/power/stop", user).await.starts_with("HTTP/1.1 400"), "{user}");
    }
    ask("POST /api/vms/100/power/stop", "b").await;
    // What a node looks at on its own is not a way to do things without a name.
    assert!(ask("DELETE /api/vms/100", "oxhive").await.starts_with("HTTP/1.1 403"));
    let all = log(&b, "limit=500").await;
    let remote: Vec<_> = all.iter().filter(|e| e["actor"]["kind"] == "node").map(|e| e["actor"].clone()).collect();
    assert_eq!(remote, [json!({ "kind": "node", "user": "oxhive", "node": "a" }), json!({ "kind": "node", "user": "b", "node": "a" })]);

    // As many names as it wants are still one node.
    for i in 0..130 {
        ask("DELETE /api/users/x", &format!("u{i}")).await;
        ask("DELETE /api/vms/100", "oxhive").await;
    }
    assert!(log(&b, "limit=500&result=refused").await.len() <= 101);
}

#[tokio::test]
async fn who_may_act_from_another_node_is_recorded_before_it_counts() {
    let (a, b, at) = two(None).await;
    let manage = format!("/nodes/{}/manage", a.fingerprint());
    for (role, says) in [(json!("operator"), "admin changed what node a may do here to operator"), (json!(null), "admin changed what node a may do here to none")] {
        assert_eq!(b.call(&b.admin, "PUT", &manage, Some(json!({ "role": role }))).await.0, 202);
        assert_eq!(text(&log(&b, "action=node.manage").await[0]), says);
    }
    // Without a log it is not given, nor is anything destroyed for another node.
    let data = std::env::temp_dir().join(format!("oxhive-remote-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("audit"), "in the way").unwrap();
    drop(b);
    a.manager.nodes.unpair(&at["/at/".len()..]).unwrap();
    let b = Node::on(data).await.opened("web").await;
    a.pair("b", &b);
    b.pair("a", &a);
    let at = format!("/at/{}", b.fingerprint());
    assert_eq!(b.call(&b.admin, "PUT", &manage, Some(json!({ "role": "viewer" }))).await.0, 503);
    assert_eq!(b.manager.nodes.remote.granted(a.fingerprint()), None);
    b.manager.nodes.remote.grant(a.fingerprint(), Some(Role::Administrator)).unwrap();
    let (status, body) = a.call(&a.admin, "DELETE", &format!("{at}/vms/100"), None).await;
    assert!(status == 503 && body["error"].as_str().unwrap().contains("audit log"), "{status} {body}");
    assert_eq!(b.get("/vms").await.as_array().unwrap().len(), 1);
    assert_eq!(text(&log(&a, "action=node.ask").await[0]), "admin could not delete machine 100 on node b");
    // The rest goes on, and it is said here that there it was not recorded.
    let (status, headers, _) = a.send(&a.admin, "POST", &format!("{at}/vms/100/snapshots"), Body::from(r#"{"name":"x"}"#)).await;
    assert_eq!((status.as_u16(), headers.contains_key("x-oxhive-not-recorded")), (202, true));
}

/// It tells what everybody does, and from which address.
#[tokio::test]
async fn the_log_is_for_whole_administrators_of_both_nodes() {
    let (a, b, at) = two(Some(Role::Operator)).await;
    let oscar = a.user("oscar", "operator", json!(null)).await;
    let few = a.user("few", "administrator", json!([100])).await;
    let all = ["/audit", "/audit/verify", "/audit/export"];
    for path in all {
        assert_eq!(a.call(&a.admin, "GET", &format!("{at}{path}"), None).await.0, 403, "{path}");
    }
    b.manager.nodes.remote.grant(a.fingerprint(), Some(Role::Administrator)).unwrap();
    for path in all {
        for who in [&oscar, &few] {
            assert_eq!(a.call(who, "GET", &format!("{at}{path}"), None).await.0, 403, "{path}");
        }
    }
    let list = a.get(&format!("{at}/audit?action=vm.create")).await;
    assert_eq!((text(&list["items"][0]), list["items"].as_array().unwrap().len()), ("admin created machine 100 web", 1));
    assert_eq!(a.get(&format!("{at}/audit/verify")).await["sound"], true);
    for (format, kind) in [("csv", "text/csv; charset=utf-8"), ("jsonl", "application/x-ndjson")] {
        let (status, headers, body) = a.send(&a.admin, "GET", &format!("{at}/audit/export?format={format}"), Body::empty()).await;
        assert_eq!((status.as_u16(), headers[header::CONTENT_TYPE].to_str().unwrap()), (200, kind));
        assert_eq!(headers[header::CONTENT_DISPOSITION], format!("attachment; filename=\"oxhive-audit-b.{format}\"").as_str());
        assert!(String::from_utf8_lossy(&body).contains("created machine 100 web"));
    }
    assert_eq!(text(&log(&b, "action=audit.export").await[0]), "admin@a exported the audit log");
    assert_eq!(text(&log(&a, "action=node.ask&result=ok").await[0]), "admin asked node b to export the audit log");
    // Only there: nothing else of another node comes as a file.
    let (bad, _) = hostile(&a, "bad", |_| http("200 OK", "text/csv", "=1+1")).await;
    assert_eq!(a.call(&a.admin, "GET", &format!("/at/{}/isos", bad.fingerprint()), None).await.0, 502);
}

/// The locations are of each node, and so is who may choose them.
#[tokio::test]
async fn storage_locations_are_of_each_node() {
    let (a, b, at) = two(Some(Role::Operator)).await;
    let drives = a.data.with_extension("drives");
    let (here, there) = (drives.join("here"), drives.join("there"));
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(&there).unwrap();
    let add = |name: &str, path: &std::path::Path| Some(json!({ "name": name, "path": path }));
    let names = async |at: &str| a.get(&format!("{at}/storage")).await.as_array().unwrap().iter().map(|l| l["name"].clone()).collect::<Vec<_>>();
    a.done(&a.admin, "", "POST", "/storage", add("mine", &here)).await;

    // Administrator at the origin, operator at most there.
    for (method, path, body) in [("POST", "/storage", add("fast", &there)), ("DELETE", "/storage/fast", None), ("POST", "/vms/100/disks/0/move", Some(json!({ "location": "fast" }))), ("POST", "/vms/100/move/cancel", None)] {
        assert_eq!(a.call(&a.admin, method, &format!("{at}{path}"), body).await.0, 403, "{path}");
    }
    assert_eq!((names(&at).await, names("").await), (vec![Value::Null], vec![Value::Null, json!("mine")]));
    // Nor the other way round.
    b.manager.nodes.remote.grant(a.fingerprint(), Some(Role::Administrator)).unwrap();
    let operator = a.user("oscar", "operator", json!(null)).await;
    assert_eq!(a.call(&operator, "POST", &format!("{at}/storage"), add("fast", &there)).await.0, 403);

    a.done(&a.admin, &at, "POST", "/storage", add("fast", &there)).await;
    assert_eq!((names(&at).await, names("").await), (vec![Value::Null, json!("fast")], vec![Value::Null, json!("mine")]));
    let t = b.get("/tasks").await[0].clone();
    assert_eq!((&t["action"], &t["user"]), (&json!("add storage location fast"), &json!("admin@a")));
    a.done(&a.admin, &at, "POST", "/vms/100/disks/0/move", Some(json!({ "location": "fast" }))).await;
    assert_eq!(b.get("/vms").await[0]["disks"][0]["place"]["location"], "fast");
    assert!(a.get("/vms").await[0]["disks"][0]["place"].is_null(), "the 100 of this node did not move");
    let n = a.sees(b.fingerprint(), |n| n["vms"][0]["disks"][0]["place"]["location"] == "fast" && n["storage"].is_array()).await;
    assert_eq!(n["state"], "ok");

    // One of this node means nothing there, and nothing is left half made.
    let settings = json!({ "name": "new", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
    let body = json!({ "id": 101, "settings": settings, "disks": [{ "size_gib": 1, "location": "mine" }] });
    let (status, t) = a.call(&a.admin, "POST", &format!("{at}/vms"), Some(body)).await;
    if status == 202 {
        while a.get(&format!("{at}/tasks/{}", t["task"])).await["state"] == "running" {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(a.get(&format!("{at}/tasks/{}", t["task"])).await["state"], "error");
    }
    assert_eq!(b.get("/vms").await.as_array().unwrap().len(), 1);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&drives);
}

#[tokio::test]
async fn a_node_that_hangs_delays_nobody() {
    let (a, b, at) = two(Some(Role::Viewer)).await;
    let (mute, asked) = hostile(&a, "mute", |_| vec![]).await;
    let since = Instant::now();
    let good = a.sees(b.fingerprint(), |n| n["state"] == "ok").await;
    assert_eq!(good["vms"][0]["settings"]["name"], "web");
    assert!(since.elapsed() < Duration::from_secs(4), "the good one does not wait for the other");
    // Many looking at once are still one request.
    futures_util::future::join_all((0..50).map(|_| a.get("/fleet"))).await;
    assert_eq!(asked.load(SeqCst), 1);
    let n = a.sees(mute.fingerprint(), |n| n["state"] == "lost").await;
    assert!(n["message"].as_str().unwrap().contains("does not answer") && n["age"].is_null(), "{n}");
    assert!(asked.load(SeqCst) <= 2, "one at a time, and only one thing");

    // One that stops being there: the last known, with its age.
    b.manager.nodes.unpair(a.fingerprint()).unwrap();
    let n = a.sees(b.fingerprint(), |n| n["state"] == "lost" && n["age"].as_u64() > Some(0)).await;
    assert_eq!((&n["vms"][0]["id"], &n["managed"]), (&json!(100), &json!(true)));
    assert_eq!(a.call(&a.admin, "GET", &format!("{at}/vms"), None).await.0, 502);

    // Browsers cannot pile up requests either.
    let far = format!("/at/{}/vms", mute.fingerprint());
    let pile: Vec<_> = (0..24).map(|_| a.send(&a.admin, "GET", &far, Body::empty())).collect();
    let mut pile = Box::pin(futures_util::future::join_all(pile));
    assert!(tokio::time::timeout(Duration::from_secs(1), &mut pile).await.is_err());
    let (status, body) = a.call(&a.admin, "GET", &far, None).await;
    assert!(status == 502 && body["error"].as_str().unwrap().contains("too many requests"), "{body}");
}

/// TLS as another version would speak it.
async fn another_version(a: &Node, name: &str, protocols: Vec<Vec<u8>>) -> String {
    let made = rcgen::generate_simple_self_signed(vec!["oxhive-node".into()]).unwrap();
    let cert = made.cert.der().clone();
    let fingerprint: String = Sha256::digest(&cert).iter().map(|b| format!("{b:02x}")).collect();
    let key = PrivateKeyDer::from_pem_slice(made.signing_key.serialize_pem().as_bytes()).unwrap();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
    config.alpn_protocols = protocols;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    a.knows(name, &fingerprint, Some(l.local_addr().unwrap().to_string()));
    tokio::spawn(async move {
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        while let Ok((tcp, _)) = l.accept().await {
            let Ok(mut s) = tls.accept(tcp).await else { continue };
            let mut b = [0; 100];
            assert_eq!(s.read(&mut b).await.unwrap_or(0), 0, "nothing is asked to a node that would not understand it");
        }
    });
    fingerprint
}

#[tokio::test]
async fn another_version_is_told_apart() {
    let a = Node::open("web").await;
    let old = another_version(&a, "old", vec![]).await;
    let new = another_version(&a, "new", vec![b"oxhive-manage/9".to_vec()]).await;
    for (node, says) in [(&old, "update it"), (&new, "update this node")] {
        let n = a.sees(node, |n| n["state"] != "waiting").await;
        assert!(n["state"] == "version" && n["message"].as_str().unwrap().contains(says), "{n}");
        let (status, body) = a.call(&a.admin, "GET", &format!("/at/{node}/vms"), None).await;
        assert!(status == 502 && body["error"].as_str().unwrap().contains(says), "{body}");
    }
    // Moving machines is agreed as before: without a protocol.
    let b = Node::open("web").await;
    a.pair("b", &b);
    b.pair("a", &a);
    let mut link = a.manager.nodes.connect(&a.manager.nodes.peer(b.fingerprint()).unwrap()).await.unwrap();
    assert_eq!(link.ask(&json!({ "ask": "go", "id": "none" }), Duration::from_secs(5)).await.unwrap(), "unknown");
}

#[tokio::test]
async fn uploads_go_through_without_being_kept() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let chunk = Bytes::from(vec![5; 1 << 20]);
    let body = stream::iter((0..150).map({
        let chunk = chunk.clone();
        move |_| Ok::<_, std::io::Error>(chunk.clone())
    }));
    let (status, _, said) = a.send(&a.admin, "PUT", &format!("{at}/isos/big.iso"), Body::from_stream(body)).await;
    assert_eq!(status, 201, "{said:?}");
    assert_eq!(b.get("/isos").await, json!([{ "name": "big.iso", "size": 150u64 << 20 }]));
    assert_eq!(a.get("/isos").await, json!([]));
    assert_eq!(a.get(&format!("{at}/isos")).await[0]["name"], "big.iso");
    // The reason arrives even if there was much left to send.
    let again = stream::iter((0..150).map({
        let chunk = chunk.clone();
        move |_| Ok::<_, std::io::Error>(chunk.clone())
    }));
    let (status, _, said) = a.send(&a.admin, "PUT", &format!("{at}/isos/big.iso"), Body::from_stream(again)).await;
    assert!(status == 409 && String::from_utf8_lossy(&said).contains("already exists"), "{status} {said:?}");
    assert_eq!(a.call(&a.admin, "DELETE", &format!("{at}/isos/big.iso"), None).await.0, 204);
    // Other bodies have the limit of always.
    assert_eq!(a.call(&a.admin, "POST", &format!("{at}/vms"), Some(json!("x".repeat(3 << 20)))).await.0, 413);

    // If the other node stops reading, so does this one.
    let (slow, _) = hostile(&a, "slow", |_| vec![]).await;
    let taken = Arc::new(AtomicUsize::new(0));
    let count = taken.clone();
    let endless = stream::repeat(chunk).map(move |c| {
        count.fetch_add(1, SeqCst);
        Ok::<_, std::io::Error>(c)
    });
    let path = format!("/at/{}/isos/big.iso", slow.fingerprint());
    let sending = a.send(&a.admin, "PUT", &path, Body::from_stream(endless));
    assert!(tokio::time::timeout(Duration::from_secs(2), sending).await.is_err());
    assert!(taken.load(SeqCst) < 32, "{} MiB kept", taken.load(SeqCst));
}

/// The service that updates a node, for whoever asks it: it keeps what it is sent, and says that it installs it.
#[cfg(unix)]
struct Updater {
    installed: String,
    ready: Option<String>,
    package: Vec<u8>,
    log: Vec<String>,
}

#[cfg(unix)]
fn updater(n: &Node) -> Arc<std::sync::Mutex<Updater>> {
    use oxhive_update::proto::{Ask, Fault, Job, Phase, Release, Status};
    use std::io::{BufRead, Read, Write};
    let (socket, new) = (n.data.join("update.sock"), "2.0.0");
    let release = |v: &str| Release { version: v.into(), data: 1, ..Default::default() };
    let u = Arc::new(std::sync::Mutex::new(Updater { installed: "1.0.0".into(), ready: None, package: vec![], log: vec![] }));
    let l = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    n.manager.use_update_service(socket);
    let kept = u.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut read = std::io::BufReader::new(s.try_clone().unwrap());
            let (mut line, mut package) = (String::new(), vec![]);
            read.read_line(&mut line).unwrap();
            read.read_to_end(&mut package).unwrap();
            let mut u = kept.lock().unwrap();
            let said = match serde_json::from_str(&line).unwrap() {
                Ask::Status {} => {
                    let job = Job { phase: if u.installed == new { Phase::Done } else { Phase::Idle }, ..Default::default() };
                    json!(Ok::<_, Fault>(Status { installed: Some(release(&u.installed)), ready: u.ready.as_deref().map(release), previous: None, no_return: None, keys: 1, job }))
                }
                Ask::Put { size, signature } if size == package.len() as u64 => {
                    u.log.push(format!("put {signature}"));
                    (u.package, u.ready) = (package, Some(new.into()));
                    json!(Ok::<_, Fault>(release(new)))
                }
                Ask::Put { .. } => json!(Err::<Release, _>(Fault::Refused("the package did not arrive whole".into()))),
                Ask::Start { version, .. } => {
                    u.log.push(format!("start {version}"));
                    (u.installed, u.ready) = (version, None);
                    json!(Ok::<_, Fault>(()))
                }
                other => panic!("{other:?}"),
            };
            let _ = s.write_all(said.to_string().as_bytes());
        }
    });
    u
}

/// With the bytes on the way from one node to the other, and not with a node that says that it has them.
#[cfg(unix)]
#[tokio::test]
async fn several_nodes_are_updated_with_the_package_of_one() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let (ours, theirs) = (updater(&a), updater(&b));
    let package: Vec<u8> = (0..5_000_003u32).map(|i| (i * 7 % 251) as u8).collect();
    let path = format!("/updates/package?size={}&signature=a%20signature", package.len());
    let (status, _, said) = a.send(&a.admin, "PUT", &path, Body::from(package.clone())).await;
    assert_eq!(status, 200, "{said:?}");

    let new = json!({ "version": "2.0.0", "nodes": [b.fingerprint()], "maintenance": false });
    let (status, said) = a.call(&a.admin, "POST", "/updates/nodes", Some(new)).await;
    assert_eq!(status, 204, "{said}");
    let since = Instant::now();
    let r = loop {
        let r = a.get("/updates").await["nodes"].clone();
        if r["state"] != "running" {
            break r;
        }
        assert!(since.elapsed() < Duration::from_secs(60), "{r}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(r["state"], "done", "{r}");
    for u in [&theirs, &ours] {
        let u = u.lock().unwrap();
        assert!(u.package == package, "{} bytes arrived", u.package.len());
        assert_eq!(u.log, ["put a signature", "start 2.0.0"]);
    }

    // One that is refused says why too, and the way stays open for the next one.
    let path = path.replace(&format!("size={}", package.len()), "size=10");
    let (status, _, said) = a.send(&a.admin, "PUT", &format!("{at}{path}"), Body::from(package)).await;
    assert!(status == 409 && String::from_utf8_lossy(&said).contains("did not arrive whole"), "{status} {said:?}");
    b.get("/updates").await;
}

#[test]
fn methods_of_the_table_are_the_ones_that_travel() {
    assert!(RULES.iter().all(|(m, ..)| [Method::GET, Method::POST, Method::PUT, Method::DELETE].iter().any(|x| x == m)));
}

#[tokio::test]
async fn the_use_of_another_node_comes_through() {
    let (a, b, at) = two(Some(Role::Viewer)).await;
    let v = a.get(&format!("{at}/vms/100/metrics?range=week")).await;
    assert_eq!((&v["step"], &v["count"]), (&json!(600), &json!(1008)));
    assert_eq!(a.get(&format!("{at}/node/metrics?range=hour")).await["count"], 360);
    // How confined each machine is there, which is unknown while it is off.
    assert_eq!(a.get(&format!("{at}/vms/100")).await.get("confinement"), Some(&Value::Null));
    assert_eq!(a.get(&format!("{at}/node")).await["confinement"], "available");
    let r = Request::get(format!("/api{at}/metrics")).header("cookie", &a.admin).body(Body::empty()).unwrap();
    let r = a.app.clone().oneshot(r).await.unwrap();
    assert_eq!((r.status().as_u16(), r.headers()["content-type"].to_str().unwrap()), (200, "text/plain; version=0.0.4; charset=utf-8"));
    let text = to_bytes(r.into_body(), usize::MAX).await.unwrap();
    assert!(String::from_utf8_lossy(&text).contains("oxhive_vm_info{vm=\"100\""));
    drop(b);
}

/// The live screen of a machine of another node, through this one.
#[tokio::test]
async fn a_live_screen_goes_through() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let front = served(&a.app).await;
    let path = format!("/api{at}/vms/100/console");
    let mut s = Socket::open(front, &path, &a.admin, "").await.unwrap_or_else(|e| panic!("{e}"));
    // The machine is off, and it is its node who says so.
    let Frame::Text(m) = s.next().await else { panic!() };
    assert_eq!((m["t"].as_str(), m["why"].as_str(), m["pictures"].as_bool()), (Some("none"), Some("The machine is not running"), Some(false)));
    assert!(matches!(s.next().await, Frame::Closed));

    // Another page, with the cookies that the browser would send.
    assert_eq!(Socket::open(front, &path, &a.admin, "https://evil").await.err(), Some(403));
    assert_eq!(Socket::open(front, "/api/vms/100/console", &a.admin, "https://evil").await.err(), Some(403));
    let ana = a.user("ana", "viewer", json!(null)).await;
    assert_eq!(Socket::open(front, &path, &ana, "").await.err(), Some(403));
    assert_eq!(Socket::open(front, &path, "", "").await.err(), Some(401));
    // Nothing else of the other node can be turned into something that is not HTTP.
    assert_eq!(Socket::open(front, &format!("/api{at}/vms/100"), &a.admin, "").await.err(), Some(200));

    // It lasts as long as somebody looks: its record is still open.
    let entries = b.get("/audit?action=console.open").await["items"].take();
    assert!(entries.as_array().unwrap().iter().any(|e| e.to_string().contains("admin@")), "{entries:?}");
    b.manager.nodes.remote.grant(a.fingerprint(), None).unwrap();
    assert_eq!(Socket::open(front, &path, &a.admin, "").await.err(), Some(403));
}

/// The session of whoever is given less by a group goes on. What was open with more does not, also in another node.
#[tokio::test]
async fn a_live_screen_lasts_as_long_as_the_role_that_it_takes() {
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let bea = a.user("bea", "viewer", json!(null)).await;
    let ops = async |role: &str| {
        let group = json!({ "members": ["bea"], "grants": [{ "role": role, "on": { "kind": "all" } }] });
        a.call(&a.admin, "PUT", "/access/groups/ops", Some(group)).await.0
    };
    assert_eq!(ops("operator").await, 204);
    b.done(&b.admin, "", "POST", "/vms/100/power/start", None).await;
    let front = served(&a.app).await;
    let path = format!("/api{at}/vms/100/console");
    let mut s = Socket::open(front, &path, &bea, "").await.unwrap_or_else(|e| panic!("{e}"));
    let mut ended = async |limit| tokio::time::timeout(Duration::from_secs(limit), async { while !matches!(s.next().await, Frame::Closed) {} }).await.is_ok();
    let before = ended(6).await;
    let less = ops("viewer").await;
    let after = ended(20).await;
    let session = a.call(&bea, "GET", "/me", None).await.0;
    // Before anything can fail, so that nothing is left running.
    b.done(&b.admin, "", "POST", "/vms/100/power/stop", None).await;
    assert_eq!((before, less, after, session), (false, 204, true, 200));
    assert_eq!(Socket::open(front, &path, &bea, "").await.err(), Some(403));
}

/// The other node does not know the person: their second factor is asked for here, and stays here.
#[cfg(unix)]
#[tokio::test]
async fn the_second_factor_is_asked_for_where_the_person_is() {
    use oxhive_vm::{tasks::now, users_totp as totp};
    let (a, b, at) = two(Some(Role::Administrator)).await;
    let k = keeper::Keeper::start(&b.data.join("k.sock"));
    b.manager.use_keeper(b.data.join("k.sock"));
    let bo = a.user("bo", "administrator", json!(null)).await;
    let (_, started) = a.call(&bo, "POST", "/account/totp", Some(json!({ "password": PASSWORD }))).await;
    let code = totp::code(started["secret"].as_str().unwrap(), totp::step(now())).unwrap();
    let (_, on) = a.call(&bo, "PUT", "/account/totp", Some(json!({ "code": code }))).await;
    let change = |proof: Value| Some(json!({ "thing": "ssh", "points": ["ssh.password"], "sum": "abc", "proof": proof }));
    assert_eq!(a.call(&bo, "POST", &format!("{at}/setup/make"), change(json!({}))).await.0, 403);
    assert!(k.did().is_empty());
    let (status, body) = a.call(&bo, "POST", &format!("{at}/setup/make"), change(json!({ "code": on["recovery"][0] }))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(k.did(), [("make".into(), "bo@a".to_string())]);
    let turn = |proof: Value| Some(json!({ "part": "containers", "to": "on", "proof": proof }));
    assert_eq!(a.call(&bo, "POST", &format!("{at}/setup/parts"), turn(json!({}))).await.0, 403);
    assert_eq!(a.call(&bo, "POST", &format!("{at}/setup/parts"), turn(json!({ "code": on["recovery"][1] }))).await.0, 200);
    assert_eq!(k.did()[1..], [("turn".into(), "bo@a".to_string())]);
    // What is only looked at asks for no code.
    *k.parts.lock().unwrap() = json!([{ "part": "networks", "enabled": false, "active": false, "missing": [], "used": [] }]);
    for path in ["/setup/parts", "/setup/power"] {
        let (status, body) = a.call(&bo, "GET", &format!("{at}{path}"), None).await;
        assert_eq!(status, 200, "{path}: {body}");
    }
}
