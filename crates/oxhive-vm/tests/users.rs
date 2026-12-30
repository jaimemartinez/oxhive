//! Who gets in and what each one may do, through the whole API. The machines never start.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, StatusCode, header},
};
use oxhive_vm::{api, auth, manager::{Manager, Places}, modules::Modules, qemu::Tools, tasks::{Tasks, now}, users_api::{Need, RULES}, users_totp as totp};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

#[path = "users/access.rs"]
mod access;
#[path = "users/destinations.rs"]
mod destinations;
#[path = "users/passkeys.rs"]
mod passkeys;
#[path = "users/reactions.rs"]
mod reactions;
#[path = "users/requests.rs"]
mod requests;
#[path = "users/schedule.rs"]
mod schedule;
#[cfg(unix)]
#[path = "users/setup.rs"]
mod setup;

const PASSWORD: &str = "only for these tests";

struct Server {
    app: Router,
    manager: Arc<Manager>,
    tasks: Arc<Tasks>,
    data: PathBuf,
    admin: String,
    admin_password: String,
}

fn folder() -> PathBuf {
    let data = std::env::temp_dir().join(format!("oxhive-users-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(&data).unwrap();
    data
}

fn open(data: &Path) -> (Router, Arc<Manager>, Option<String>) {
    let (app, manager, password, _) = open_all(data);
    (app, manager, password)
}

fn open_all(data: &Path) -> (Router, Arc<Manager>, Option<String>, Arc<Tasks>) {
    let (auth, password) = auth::Auth::load(data).unwrap();
    // Encrypted only in the test that leaves the keys there.
    let key = |name: &str| Some(data.join(name)).filter(|k| k.exists());
    let places = Places { first: data.join("backups"), first_key: key("first.key"), second: key("second.key").map(|k| (data.join("second"), k)) };
    let manager = Manager::with_backups(data.into(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
    let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
    let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
    let app = api::router(api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) });
    (app, manager, password, tasks)
}

/// `who` is a cookie or, if it starts with `oxh_`, a token without the header against other sites.
async fn send(app: &Router, ip: u8, who: &str, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value, String) {
    let mut r = Request::builder().method(method).uri(format!("/api{path}")).header("host", "localhost:8080");
    r = if who.starts_with("oxh_") { r.header("authorization", format!("Bearer {who}")) } else { r.header("cookie", who).header(api::CSRF_HEADER, "1") };
    if body.is_some() {
        r = r.header("content-type", "application/json");
    }
    let r = r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
    let res = app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, ip], 1)))).oneshot(r).await.unwrap();
    let cookie = res.headers().get(header::SET_COOKIE).map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string());
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)));
    (status, body, cookie.unwrap_or_default())
}

impl Server {
    /// With machines 100 and 101.
    async fn new() -> Self {
        let data = folder();
        let (app, manager, password, tasks) = open_all(&data);
        let mut s = Self { app, manager, tasks, data, admin: String::new(), admin_password: password.unwrap() };
        s.admin = s.login("admin", &s.admin_password).await;
        for (id, name) in [(100, "mine"), (101, "secret")] {
            let settings = json!({ "name": name, "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
            s.done(&s.admin, "POST", "/vms", Some(json!({ "id": id, "settings": settings, "disks": [{ "size_gib": 1 }] }))).await;
        }
        s
    }

    async fn call(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, body, _) = send(&self.app, 1, who, method, path, body).await;
        (status, body)
    }

    async fn status(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> u16 {
        self.call(who, method, path, body).await.0.as_u16()
    }

    async fn get(&self, who: &str, path: &str) -> Value {
        let (status, body) = self.call(who, "GET", path, None).await;
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    async fn done(&self, who: &str, method: &str, path: &str, body: Option<Value>) {
        let (status, body) = self.call(who, method, path, body).await;
        assert_eq!(status, 202, "{path}: {body}");
        loop {
            let t = self.get(who, &format!("/tasks/{}", body["task"])).await;
            match t["state"].as_str().unwrap() {
                "ok" => return,
                "running" => tokio::time::sleep(Duration::from_millis(30)).await,
                _ => panic!("{path}: {t}"),
            }
        }
    }

    async fn try_login(&self, ip: u8, user: &str, password: &str, code: &str) -> (u16, Value, String) {
        let (status, body, cookie) = send(&self.app, ip, "", "POST", "/login", Some(json!({ "user": user, "password": password, "code": code }))).await;
        (status.as_u16(), body, cookie)
    }

    async fn login(&self, user: &str, password: &str) -> String {
        let (status, body, cookie) = self.try_login(2, user, password, "").await;
        assert_eq!(status, 200, "{body}");
        cookie
    }

    /// Creates the user and returns a session.
    async fn user(&self, name: &str, role: &str, vms: Value) -> String {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": role, "vms": vms } });
        assert_eq!(self.status(&self.admin, "POST", "/users", Some(body)).await, 204);
        self.login(name, PASSWORD).await
    }

    async fn token(&self, who: &str, password: &str, name: &str, role: &str, vms: Value) -> (StatusCode, Value) {
        let body = json!({ "password": password, "name": name, "days": null, "access": { "role": role, "vms": vms } });
        self.call(who, "POST", "/account/tokens", Some(body)).await
    }

    fn saved(&self) -> String {
        std::fs::read_to_string(self.data.join("users.json")).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn change(role: &str, vms: Value, disabled: bool) -> Option<Value> {
    Some(json!({ "access": { "role": role, "vms": vms }, "disabled": disabled }))
}

#[tokio::test]
async fn nothing_answers_without_logging_in() {
    let s = Server::new().await;
    for who in ["", "oxhive_session=", "oxhive_session=fake", "oxh_fake"] {
        for (method, path, _) in RULES {
            let path = path.replace("{id}", "100").replace("{index}", "0").replace("{slot}", "9");
            assert_eq!(s.status(who, method, &path, None).await, 401, "{method} {path} as {who:?}");
        }
    }
}

/// Which routes let each kind of user through. Any answer other than a refusal counts: the
/// ids and bodies are made up so that nothing really happens.
#[tokio::test]
async fn each_role_reaches_only_its_routes() {
    let s = Server::new().await;
    let who = [
        s.user("viewer", "viewer", json!(null)).await,
        s.user("operator", "operator", json!(null)).await,
        s.user("few", "administrator", json!([100])).await,
        s.admin.clone(),
    ];
    // viewer, operator, administrator of one machine, administrator
    let expected = |method: &str, path: &str| match (method, path) {
        (_, p) if p == "/me" || p.starts_with("/account/") => "yyyy",
        (_, p) if p.starts_with("/users") || p.starts_with("/vpn") || p.starts_with("/shares") || p.starts_with("/access") || p == "/sign-in" || p.starts_with("/oidc") || p.starts_with("/directory") || p.starts_with("/audit") || p.starts_with("/https") || p.starts_with("/logs") || p.starts_with("/setup") || p.starts_with("/drives/mirror") || p.starts_with("/ups") || p == "/updates" || p == "/downloads" => "nnny",
        ("GET", "/cluster" | "/ha" | "/balance" | "/processors" | "/modules" | "/drives" | "/alerts" | "/nodes" | "/backups/copy" | "/fleet" | "/node/metrics" | "/networks/shared" | "/storage/replicated" | "/networks/talks" | "/networks/services" | "/advice" | "/advice/costs" | "/advice/report") | (_, "/networks/explain" | "/networks/follow" | "/advice/what-if" | "/at/{node}/{*path}") => "yynn+",
        (_, p) if p.starts_with("/backups/received") || p.starts_with("/sites") || p.starts_with("/origins") || p.starts_with("/plans/") => "nnny",
        (_, "/alerts/destinations" | "/alerts/destinations/{name}" | "/alerts/destinations/{name}/everyone") => "nnny",
        (_, "/alerts/destinations/{name}/test") => "nnny",
        (_, "/advice/settings" | "/cluster/nodes/{id}/removal" | "/cluster/vote") => "nnny",
        (_, p) if p.starts_with("/alerts/") || p.starts_with("/advice/") => "nynn+",
        ("GET", "/containers/status" | "/containers/images" | "/containers/volumes") => "yynn+",
        ("GET", "/containers/systems") => "nnny",
        ("GET", p) if p.starts_with("/storage/replicated/") => "nnny",
        // The one of a machine does not see that there are containers: it gets a 404, which here is a `y`.
        (_, "/containers/{id}/copy" | "/containers/{id}/connect" | "/containers/{id}/tags") => "nnyy",
        ("GET", "/containers/{id}/logs") => "nyyy",
        ("PUT" | "DELETE", "/containers/{id}") => "nnyy",
        (_, p) if p.starts_with("/containers/{id}/") && p != "/containers/{id}/metrics" => "nyyy",
        (_, "/backups/{backup}/earlier") => "nnny",
        // Each piece of a drawing asks for its own permission (networks.rs): here only the body is refused.
        ("POST", "/networks/drawing" | "/networks/drawing/check") => "yyyy",
        ("GET", "/backups/{backup}/trial/screen") => "nyhy",
        ("GET", p) if p.starts_with("/backups/{backup}/files") => "nyhy",
        ("POST", "/backups/{backup}/put-back") => "nnhy",
        (_, "/vms/{id}/backups/claim") => "nnny",
        (_, "/vms/{id}/looks") => "nyyy",
        (_, "/vms/{id}/looks/accept" | "/vms/{id}/had" | "/vms/{id}/connect" | "/vms/{id}/restored/keep" | "/vms/{id}/restored/back") => "nnyy",
        (_, p) if p.starts_with("/networks/captures") || p.starts_with("/networks/seen") || p.starts_with("/networks/drafts") || p == "/networks/past" => "nnny",
        ("GET", "/imports" | "/storage/pools" | "/devices") | ("POST", "/vms/{id}/clone" | "/vms/{id}/copies" | "/vms/{id}/copies/separate" | "/vms/{id}/migrate" | "/vms/{id}/migrate/check" | "/vms/{id}/migrate/cancel" | "/vms/{id}/migrate/pause") => "nnny",
        // It signs in on another server, as to bring a machine from there.
        (_, "/vms/{id}/folders" | "/vms/{id}/arriving/session") => "nnny",
        (_, p) if p.starts_with("/vms/{id}/export") => "nnyy",
        (_, "/vms/{id}/encrypt" | "/vms/{id}/clone/cancel" | "/vms/{id}/separate" | "/vms/{id}/template" | "/vms/{id}/guest" | "/vms/{id}/security") => "nnyy",
        ("GET", "/vms/{id}/screen" | "/vms/{id}/console" | "/vms/{id}/serial") | ("POST", "/vms/{id}/trim") => "nyyy",
        (m, p) if m != "GET" && p.starts_with("/catalogue") => "nnny",
        (_, "/requests/{request}/approve" | "/requests/{request}/refuse") => "nnyy",
        (m, p) if m != "GET" && (p.starts_with("/actions") || p.starts_with("/requests")) => "nyyy",
        ("GET", "/imports/{name}/upload" | "/isos/{name}/upload" | "/encryption") => "nnny",
        ("GET", _) => "yyyy",
        ("PUT" | "DELETE", "/vms/{id}") | (_, "/vms/{id}/devices" | "/vms/{id}/devices/{slot}" | "/vms/{id}/disks" | "/vms/{id}/repair" | "/vms/{id}/disks/{index}/resize" | "/vms/{id}/disks/{index}/move" | "/vms/{id}/disks/{index}/bus" | "/vms/{id}/disks/{index}/detach" | "/vms/{id}/detached/{index}/attach" | "/vms/{id}/detached/{index}" | "/vms/{id}/changes/check" | "/vms/{id}/disc" | "/vms/{id}/move/cancel") => "nnyy",
        (_, p) if p.starts_with("/vms/{id}/snapshot-rule") || p.starts_with("/vms/{id}/backups/policy") || p == "/vms/{id}/replica" || p == "/vms/{id}/start-anyway" => "nnyy",
        (_, p) if p.starts_with("/vms/") => "nyyy",
        ("POST", p) if p == "/backups/{backup}/restore" || p == "/backups/{backup}/run" || p.starts_with("/backups/{backup}/trial") || p.starts_with("/backups/copy") => "nynn+",
        // The one made up belongs to nobody.
        ("PUT", "/backups/{backup}/protection") => "nnhy",
        ("POST", "/backups/{backup}/verify") => "nyhy",
        ("DELETE", "/backups/{backup}") => "nnhy",
        _ => "nnny",
    };
    let mut wrong = vec![];
    for (method, path, _) in RULES.iter().filter(|(_, p, _)| *p != "/logout") {
        let mut want = expected(method, path).to_string();
        if want.ends_with("n+") {
            want = format!("{}y", &want[..3]);
        }
        // An unknown power action and an unreadable body keep the machine as it is.
        let url = path.replace("{id}", if path.starts_with("/containers/") { "1000001" } else { "100" }).replace("{index}", "0").replace("{slot}", "9").replace("{action}", "none").replace("{rule}", "none").replace("{name}", "none").replace("{token}", "none").replace("{key}", "none").replace("{fingerprint}", "none").replace("{backup}", "none").replace("{volume}", "none");
        if *method == "DELETE" && (*path == "/vms/{id}") {
            continue;
        }
        let got: String = {
            let mut got = String::new();
            for w in &who {
                let (status, body) = s.call(w, method, &url, (*method != "GET").then(|| json!("not what it expects"))).await;
                assert_ne!(status, 401, "{method} {path}");
                got.push(match status.as_u16() {
                    403 => 'n',
                    404 if body["error"] == "That backup does not exist" => 'h',
                    _ => 'y',
                });
            }
            got
        };
        if got != want {
            wrong.push(format!("{method} {path}: {got}, and not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(s.status(&who[1], "DELETE", "/vms/100", None).await, 403);
    // A method nobody declared is refused even to the administrator.
    assert_eq!(s.status(&s.admin, "PATCH", "/vms/100", None).await, 403);
    assert_eq!(s.status(&who[0], "HEAD", "/vms/100/screen", None).await, 403);
}

/// Whether a number is anywhere in it, alone or as a word of a text. Not as part of another: a
/// time such as 1798101017 has a 101.
fn names(v: &Value, id: u64) -> bool {
    match v {
        Value::Number(n) => n.as_u64() == Some(id),
        Value::String(s) => s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == id.to_string()),
        Value::Array(l) => l.iter().any(|v| names(v, id)),
        Value::Object(m) => m.iter().any(|(k, v)| names(&json!(k), id) || names(v, id)),
        _ => false,
    }
}

#[test]
fn a_number_is_found_only_when_it_is_that_one() {
    for v in [json!({ "vm": 101 }), json!([{ "action": "verify backup 101-1798000000" }]), json!({ "101": 1 }), json!("oxhive-101.") ] {
        assert!(names(&v, 101), "{v}");
    }
    assert!(!names(&json!({ "started": 1798101017, "action": "back up 100-1798101017", "used": 1.101 }), 101));
}

#[tokio::test]
async fn a_limited_user_cannot_tell_that_other_machines_exist() {
    let s = Server::new().await;
    for id in [100, 101] {
        s.done(&s.admin, "POST", &format!("/vms/{id}/backups"), None).await;
    }
    let ana = s.user("ana", "administrator", json!([100])).await;

    // The hidden one and one that does not exist answer the same, whatever is asked.
    for (method, path, need) in RULES.iter().filter(|(_, p, _)| p.starts_with("/vms/{id}")) {
        let ask = |id: &'static str| {
            let path = path.replace("{id}", id).replace("{action}", "start").replace("{index}", "0").replace("{slot}", "9");
            let (s, ana) = (&s, &ana);
            async move {
                let (status, body) = s.call(ana, method, &path, None).await;
                (status, body.to_string().replace(id, "ID"))
            }
        };
        let hidden = ask("101").await;
        // What takes a role over the whole node is refused before looking at which machine it is.
        assert_eq!(hidden.0, if matches!(need, Need::Here(_)) { 403 } else { 404 }, "{method} {path}");
        assert_eq!(hidden, ask("999").await, "{method} {path}");
    }

    let all = s.get(&s.admin, "/backups").await;
    let of = |vm: u32| all["items"].as_array().unwrap().iter().find(|b| b["vm"] == vm).unwrap()["id"].as_str().unwrap().to_string();
    let hidden = s.call(&ana, "DELETE", &format!("/backups/{}", of(101)), None).await;
    assert_eq!(hidden.0, 404);
    assert_eq!(hidden, s.call(&ana, "DELETE", "/backups/none", None).await);
    s.done(&ana, "POST", &format!("/backups/{}/verify", of(100)), None).await;

    let hidden_task = s.get(&s.admin, "/tasks").await.as_array().unwrap().iter().find(|t| t["vm"] == 101).unwrap()["id"].clone();
    assert_eq!(s.status(&ana, "GET", &format!("/tasks/{hidden_task}"), None).await, 404);

    // A copy of the hidden one that ana does see: nothing in it points back.
    s.done(&s.admin, "POST", &format!("/backups/{}/restore", of(101)), Some(json!({ "id": 200 }))).await;
    assert_eq!(s.get(&s.admin, "/vms/200").await["address_of"], 101);
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", change("administrator", json!([100, 200]), false)).await, 204);
    let ana = s.login("ana", PASSWORD).await;
    assert_eq!(s.get(&ana, "/vms/200").await["address_of"], json!(null));

    // Both have a backup that looks like an attack.
    for id in [100, 101] {
        let config: Value = serde_json::from_slice(&std::fs::read(s.data.join(format!("vms/{id}/config.json"))).unwrap()).unwrap();
        let held = s.data.join("backups/holds");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join(format!("{}.json", config["identity"].as_str().unwrap())), json!({ "backup": format!("{id}-1"), "created": 1, "at": 2, "reasons": ["It looks encrypted"] }).to_string()).unwrap();
    }
    let held = async |who: &str| s.get(who, "/backups").await["held"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!((held(&s.admin).await, held(&ana).await), (vec!["100".to_string(), "101".into()], vec!["100".to_string()]));

    let mut seen = String::new();
    for path in ["/vms", "/history", "/tasks", "/backups", "/node", "/isos", "/me", "/storage"] {
        let mut v = s.get(&ana, path).await;
        // The computer of the tests may be called ip-10-0-135-101.
        v.as_object_mut().map(|o| o.remove("hostname"));
        assert!(!names(&v, 101), "{path}: {v}");
        seen += &v.to_string();
    }
    assert!(seen.contains("mine"));
    let v = s.get(&ana, "/vms").await;
    assert_eq!(v.as_array().unwrap().iter().map(|v| v["id"].as_u64().unwrap()).collect::<Vec<_>>(), [100, 200]);
    assert_eq!(s.get(&ana, "/node").await["memory_used"], json!(null), "it would show the load of the others");
    assert_eq!(s.get(&ana, "/storage").await, json!([{ "name": null, "ready": true }]), "the space would show the disks of the others");
    // Machines linked to one of theirs, or the template of theirs, may belong to others.
    s.done(&s.admin, "PUT", "/vms/100/template", Some(json!({ "active": true }))).await;
    s.done(&s.admin, "POST", "/vms/100/clone", Some(json!({ "name": "linked", "id": 102, "linked": true }))).await;
    assert_eq!(s.get(&s.admin, "/vms/100/links").await["machines"], json!([102]));
    assert_eq!(s.get(&ana, "/vms/100/links").await["machines"], json!([]));
    let (_, refused) = s.call(&ana, "DELETE", "/vms/100/snapshots/none", None).await;
    assert!(!names(&refused, 102));
    // Nor can they be guessed by asking for a token.
    let (hidden, free) = (s.token(&ana, PASSWORD, "t", "viewer", json!([101])).await, s.token(&ana, PASSWORD, "t", "viewer", json!([999])).await);
    assert_eq!((hidden.0, hidden.1.to_string().replace("101", "999")), (free.0, free.1.to_string()));
    assert_eq!(hidden.0, 400);
}

#[tokio::test]
async fn connecting_an_isolated_machine_does_not_turn_off_the_protection_of_a_card() {
    let s = Server::new().await;
    s.user("ana", "administrator", json!([100, 101])).await;
    // As a start without network from a backup leaves them.
    for (id, any) in [(100, false), (101, true)] {
        let file = s.data.join(format!("vms/{id}/config.json"));
        let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        (config["isolated"], config["settings"]["networks"]) = (json!([{ "slot": 0, "mode": "named", "network": "lan", "any_address": any }]), json!([]));
        std::fs::write(&file, config.to_string()).unwrap();
    }
    let (app, ..) = open(&s.data);
    let enter = async |user: &str, password: &str| send(&app, 3, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await.2;
    let (ana, admin) = (enter("ana", PASSWORD).await, enter("admin", &s.admin_password).await);
    let connect = async |who: &str, id: u32| send(&app, 3, who, "POST", &format!("/vms/{id}/connect"), None).await.0.as_u16();
    assert_eq!((connect(&ana, 100).await, connect(&ana, 101).await), (204, 403));
    let left = send(&app, 3, &admin, "GET", "/vms/101", None).await.1;
    assert_eq!(left["settings"]["networks"], json!([]), "it is still isolated");
    assert_eq!(connect(&admin, 101).await, 204);
}

#[tokio::test]
async fn the_next_machine_with_the_same_id_is_not_inherited() {
    let s = Server::new().await;
    let ana = s.user("ana", "administrator", json!([100])).await;
    s.done(&ana, "DELETE", "/vms/100", None).await;
    let before = s.get(&s.admin, "/tasks").await;
    let old: Vec<u64> = before.as_array().unwrap().iter().filter(|t| t["vm"] == 100).map(|t| t["id"].as_u64().unwrap()).collect();
    assert!(!old.is_empty(), "{before}");
    let settings = json!({ "name": "another", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
    s.done(&s.admin, "POST", "/vms", Some(json!({ "id": 100, "settings": settings }))).await;
    assert_eq!(s.status(&ana, "GET", "/vms/100", None).await, 404);
    assert_eq!(s.get(&ana, "/vms").await, json!([]));

    // Whoever is let in now sees what is done to this one, and nothing of what was done to the other.
    let eva = s.user("eva", "administrator", json!([100])).await;
    let seen = s.get(&eva, "/tasks").await;
    assert!(seen.as_array().unwrap().iter().map(|t| &t["action"]).eq(["create"].iter()), "how this one was made: {seen}");
    s.done(&s.admin, "POST", "/vms/100/disks", Some(json!({ "size_gib": 1 }))).await;
    // The same after starting Oxhive again.
    let again = open(&s.data);
    for app in [&s.app, &again.0] {
        let enter = async |user: &str, password: &str| send(app, 2, "", "POST", "/login", Some(json!({ "user": user, "password": password, "code": "" }))).await.2;
        let (eva, admin) = (enter("eva", PASSWORD).await, enter("admin", &s.admin_password).await);
        let ask = async |who: &str, path: String| send(app, 1, who, "GET", &path, None).await;
        for id in &old {
            assert_eq!(ask(&eva, format!("/tasks/{id}")).await.0, 404, "{id}");
            assert_eq!(ask(&admin, format!("/tasks/{id}")).await.0, 200, "{id}");
        }
        let seen = ask(&eva, "/tasks".into()).await.1;
        let mut seen: Vec<&str> = seen.as_array().unwrap().iter().map(|t| t["action"].as_str().unwrap()).collect();
        seen.sort();
        assert_eq!(seen, ["add disk", "create"]);
        let all = ask(&admin, "/tasks".into()).await.1;
        assert!(old.iter().all(|id| all.as_array().unwrap().iter().any(|t| t["id"] == *id && t.get("machine").is_none())), "{all}");
    }
    // Nor can one that does not exist yet be granted by mistake.
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", change("viewer", json!([500]), false)).await, 400);
}

#[tokio::test]
async fn tokens_never_exceed_their_owner() {
    let s = Server::new().await;
    let ana = s.user("ana", "operator", json!([100])).await;
    assert_eq!(s.token(&ana, PASSWORD, "t", "administrator", json!([100])).await.0, 403);
    assert_eq!(s.token(&ana, PASSWORD, "t", "viewer", json!(null)).await.0, 403);
    assert_eq!(s.token(&ana, "not the password", "t", "viewer", json!([100])).await.0, 403);
    let no_list = json!({ "password": PASSWORD, "name": "t", "days": null, "access": { "role": "viewer" } });
    assert_eq!(s.status(&ana, "POST", "/account/tokens", Some(no_list)).await, 422);

    let made = s.token(&ana, PASSWORD, "ci", "operator", json!([100])).await.1;
    let token = made["token"].as_str().unwrap();
    assert!(!s.saved().contains(token) && !s.saved().contains(&token[4..]), "only the hash is kept");
    assert!(!s.get(&ana, "/account/tokens").await.to_string().contains("hash"));
    assert_eq!(s.token(&ana, PASSWORD, "ci", "viewer", json!([100])).await.0, 409);

    assert_eq!(s.get(token, "/vms").await.as_array().unwrap().len(), 1);
    // Changes need no header against other sites, and are logged under the owner.
    s.done(token, "POST", "/vms/100/snapshots", Some(json!({ "name": "by-token" }))).await;
    let t = s.get(&s.admin, "/tasks").await[0].clone();
    assert_eq!((&t["user"], &t["action"]), (&json!("ana"), &json!("create snapshot")));
    // It cannot make itself permanent.
    for (method, path) in [("GET", "/account/tokens"), ("POST", "/account/tokens"), ("PUT", "/account/password"), ("POST", "/account/totp")] {
        assert_eq!(s.status(token, method, path, None).await, 403, "{path}");
    }
    let root = s.token(&s.admin, &s.admin_password, "root", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&root, "GET", "/users", None).await, 403);
    assert_eq!(s.status(&root, "GET", "/cluster", None).await, 200);

    // Less access for the owner is less for the token at once, and more is not more.
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", change("viewer", json!([100]), false)).await, 204);
    assert_eq!(s.status(&ana, "GET", "/vms", None).await, 401, "the session ends");
    assert_eq!(s.status(token, "POST", "/vms/100/power/start", None).await, 403);
    s.call(&s.admin, "PUT", "/users/ana", change("administrator", json!(null), false)).await;
    assert_eq!(s.status(token, "DELETE", "/vms/100", None).await, 403);
    assert_eq!(s.status(token, "GET", "/vms/101", None).await, 404);

    // The cookie is ignored next to a bad token, or it would skip the header check.
    let r = Request::post("/api/logout").header("cookie", &s.admin).header("authorization", "Bearer oxh_bad").body(Body::empty()).unwrap();
    assert_eq!(s.app.clone().oneshot(r).await.unwrap().status(), 401);
    let r = Request::post("/api/logout").header("cookie", &s.admin).header("authorization", "Basic x").body(Body::empty()).unwrap();
    assert_eq!(s.app.clone().oneshot(r).await.unwrap().status(), 403);

    // Others cannot revoke it; the owner can, and it stops working.
    let ana = s.login("ana", PASSWORD).await;
    let id = s.get(&ana, "/account/tokens").await[0]["id"].as_str().unwrap().to_string();
    assert_eq!(s.status(&s.admin, "DELETE", &format!("/account/tokens/{id}"), None).await, 404);
    assert_eq!(s.status(&ana, "DELETE", &format!("/account/tokens/{id}"), None).await, 204);
    assert_eq!(s.status(token, "GET", "/me", None).await, 401);
}

#[tokio::test]
async fn only_an_administrator_in_a_session_handles_the_backup_keys() {
    let mut s = Server::new().await;
    for name in ["first.key", "second.key"] {
        let key = s.data.join(name);
        std::fs::write(&key, format!("a passphrase for the {name} of this test\n")).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    }
    (s.app, s.manager, _) = open(&s.data);
    s.admin = s.login("admin", &s.admin_password).await;
    let ana = s.user("ana", "administrator", json!([100])).await;
    let oscar = s.user("oscar", "operator", json!(null)).await;
    let root = s.token(&s.admin, &s.admin_password, "root", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    let ask = Some(json!({ "again": false }));
    for who in [&ana, &oscar, &root] {
        for place in ["first", "copy"] {
            let url = format!("/backups/key/{place}");
            assert_eq!(s.status(who, "POST", &url, ask.clone()).await, 403);
            assert_eq!(s.status(who, "PUT", &url, Some(json!({ "recovery": "x", "again": false }))).await, 403);
        }
    }

    for place in ["first", "copy"] {
        let url = format!("/backups/key/{place}");
        let (status, offer) = s.call(&s.admin, "POST", &url, ask.clone()).await;
        assert_eq!(status, 200, "{offer}");
        // Another session of the same person did not see that key.
        let other = s.login("admin", &s.admin_password).await;
        let typed = Some(json!({ "recovery": offer["recovery"], "again": false }));
        let (_, task) = s.call(&other, "PUT", &url, typed.clone()).await;
        while s.get(&other, &format!("/tasks/{}", task["task"])).await["state"] == "running" {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(s.get(&other, &format!("/tasks/{}", task["task"])).await["state"], "error");
        s.done(&s.admin, "PUT", &url, typed).await;
        assert_eq!(s.get(&s.admin, "/backups").await["repositories"][place]["state"], "ready");
        let recovery = offer["recovery"].as_str().unwrap();
        for text in [s.get(&s.admin, "/tasks").await.to_string(), s.get(&s.admin, "/backups").await.to_string(), std::fs::read_to_string(s.data.join("tasks.jsonl")).unwrap()] {
            assert!(!text.contains(recovery) && !text.contains("a passphrase for"));
        }
    }

    // Somebody limited to a machine learns nothing about where or how the backups are kept: only that
    // there is a second place, if they may copy the machine there.
    s.done(&s.admin, "POST", "/vms/101/backups", None).await;
    let seen = s.get(&ana, "/backups").await;
    assert!(seen["repositories"].is_null() && seen["items"].as_array().unwrap().is_empty(), "{seen}");
    assert_eq!(seen["second_place"], true);
    assert!(!seen.to_string().replace("second_place", "").contains("second"), "{seen}");
    let eva = s.user("eva", "operator", json!([100])).await;
    assert!(!s.get(&eva, "/backups").await.to_string().contains("second"));
    assert_eq!(s.status(&ana, "GET", "/backups/copy", None).await, 403);
}

#[tokio::test]
async fn an_expired_token_stops_working() {
    let s = Server::new().await;
    let body = json!({ "password": s.admin_password, "name": "short", "days": 1, "access": { "role": "viewer", "vms": null } });
    let token = s.call(&s.admin, "POST", "/account/tokens", Some(body)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&token, "GET", "/me", None).await, 200);
    let mut saved: Value = serde_json::from_str(&s.saved()).unwrap();
    let expires = &mut saved["admin"]["tokens"][0]["expires"];
    assert!(expires.as_u64().unwrap().abs_diff(now() + 86400) < 60);
    *expires = json!(now() - 1);
    std::fs::write(s.data.join("users.json"), saved.to_string()).unwrap();
    let (app, ..) = open(&s.data);
    assert_eq!(send(&app, 1, &token, "GET", "/me", None).await.0, 401);
}

#[tokio::test]
async fn changing_or_disabling_a_user_ends_what_was_open() {
    let s = Server::new().await;
    let ana = s.user("ana", "operator", json!(null)).await;
    let other = s.login("ana", PASSWORD).await;
    let token = async |who: &str, password: &str| s.token(who, password, "t", "viewer", json!(null)).await.1["token"].as_str().unwrap().to_string();

    // Her own password: this session stays, the rest goes.
    let first = token(&ana, PASSWORD).await;
    let new = "another one for tests";
    let body = |current: &str, new: &str| Some(json!({ "current": current, "new": new }));
    assert_eq!(s.status(&ana, "PUT", "/account/password", body("wrong", new)).await, 403);
    assert_eq!(s.status(&ana, "PUT", "/account/password", body(PASSWORD, "short")).await, 400);
    assert_eq!(s.status(&ana, "PUT", "/account/password", body(PASSWORD, new)).await, 204);
    assert_eq!((s.status(&ana, "GET", "/me", None).await, s.status(&other, "GET", "/me", None).await, s.status(&first, "GET", "/me", None).await), (200, 401, 401));
    assert_eq!(s.try_login(2, "ana", PASSWORD, "").await.0, 401);

    // Set by the administrator: everything goes.
    let second = token(&ana, new).await;
    let mut reset = change("operator", json!(null), false).unwrap();
    reset["password"] = json!(PASSWORD);
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", Some(reset.clone())).await, 204);
    assert_eq!((s.status(&ana, "GET", "/me", None).await, s.status(&second, "GET", "/me", None).await), (401, 401));

    // Disabled: nothing works, and tokens do not come back later.
    let ana = s.login("ana", PASSWORD).await;
    let third = token(&ana, PASSWORD).await;
    assert_eq!(s.status(&s.admin, "PUT", "/users/ana", change("operator", json!(null), true)).await, 204);
    assert_eq!((s.status(&ana, "GET", "/me", None).await, s.status(&third, "GET", "/me", None).await), (401, 401));
    assert_eq!(s.try_login(2, "ana", PASSWORD, "").await.1, s.try_login(2, "nobody", PASSWORD, "").await.1, "it does not say who exists");
    s.call(&s.admin, "PUT", "/users/ana", change("operator", json!(null), false)).await;
    assert_eq!(s.status(&third, "GET", "/me", None).await, 401);

    // Deleted and created again: the old session is not of the new one.
    let ana = s.login("ana", PASSWORD).await;
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana", None).await, 204);
    s.user("ana", "viewer", json!(null)).await;
    assert_eq!(s.status(&ana, "GET", "/me", None).await, 401);

    // Administrators do not skip the question about their own password.
    reset["access"]["role"] = json!("administrator");
    assert_eq!(s.status(&s.admin, "PUT", "/users/admin", Some(reset)).await, 400);
    assert_eq!(s.status(&s.admin, "DELETE", "/users/admin/totp", None).await, 400);
}

#[tokio::test]
async fn the_last_administrator_stays() {
    let s = Server::new().await;
    // None of these counts: limited, disabled or of another role.
    s.user("few", "administrator", json!([100])).await;
    s.user("off", "administrator", json!(null)).await;
    assert_eq!(s.status(&s.admin, "PUT", "/users/off", change("administrator", json!(null), true)).await, 204);
    s.user("op", "operator", json!(null)).await;
    let before = s.saved();
    assert_eq!(s.status(&s.admin, "DELETE", "/users/admin", None).await, 409);
    for c in [change("operator", json!(null), false), change("administrator", json!([100]), false), change("administrator", json!(null), true)] {
        assert_eq!(s.status(&s.admin, "PUT", "/users/admin", c).await, 409);
    }
    assert_eq!(s.saved(), before);
    assert_eq!(s.status(&s.admin, "GET", "/users", None).await, 200, "and the session is still open");

    let second = s.user("second", "administrator", json!(null)).await;
    assert_eq!(s.status(&second, "DELETE", "/users/admin", None).await, 204);
    assert_eq!(s.status(&s.admin, "GET", "/users", None).await, 401);
    assert_eq!(s.status(&second, "DELETE", "/users/second", None).await, 409);
}

#[tokio::test]
async fn second_factor_from_start_to_end() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!(null)).await;
    let begin = async |password: &str| s.call(&ana, "POST", "/account/totp", Some(json!({ "password": password }))).await;
    assert_eq!(s.status(&ana, "PUT", "/account/totp", Some(json!({ "code": "000000" }))).await, 409, "not started");
    assert_eq!(begin("wrong").await.0, 403);
    let (_, started) = begin(PASSWORD).await;
    let secret = started["secret"].as_str().unwrap();
    assert!(started["uri"].as_str().unwrap().contains(secret));
    let step = totp::step(now());
    let code = |step| totp::code(secret, step).unwrap();
    assert_eq!(s.status(&ana, "PUT", "/account/totp", Some(json!({ "code": code(step - 50) }))).await, 400);
    s.login("ana", PASSWORD).await; // still off
    let (status, body) = s.call(&ana, "PUT", "/account/totp", Some(json!({ "code": code(step) }))).await;
    assert_eq!(status, 200, "{body}");
    let recovery: Vec<&str> = body["recovery"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(recovery.len(), 10);
    assert!(!s.saved().contains(&recovery[0].replace('-', "")), "stored hashed");
    assert_eq!(s.status(&ana, "GET", "/me", None).await, 200);

    // The password alone gives nothing.
    let (status, body, cookie) = s.try_login(3, "ana", PASSWORD, "").await;
    assert_eq!((status, &body["second_factor"], cookie.as_str()), (401, &json!(true), ""));
    // With the wrong password nothing is said about the second factor.
    assert!(s.try_login(3, "ana", "wrong", &code(step)).await.1["second_factor"].is_null());
    assert_eq!(s.try_login(3, "ana", PASSWORD, &code(step)).await.0, 401, "spent when it was turned on");
    let next = code(step + 1);
    assert_eq!(s.try_login(3, "ana", PASSWORD, &next).await.0, 200);
    assert_eq!(s.try_login(3, "ana", PASSWORD, &next).await.0, 401, "each code works once");
    let lower = recovery[0].to_lowercase();
    assert_eq!(s.try_login(3, "ana", PASSWORD, &lower).await.0, 200);
    assert_eq!(s.try_login(3, "ana", PASSWORD, &lower).await.0, 401);
    // Also after a restart.
    let (app, ..) = open(&s.data);
    for used in [&next, &lower] {
        let body = json!({ "user": "ana", "password": PASSWORD, "code": used });
        assert_eq!(send(&app, 1, "", "POST", "/login", Some(body)).await.0, 401);
    }
    assert_eq!(s.get(&ana, "/me").await["recovery_left"], 9);
    assert_eq!(begin(PASSWORD).await.0, 409, "it cannot be replaced without turning it off");

    // Turning it off takes both, and so does nothing less.
    let off = |password: &str, code: &str| Some(json!({ "password": password, "code": code }));
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", off(PASSWORD, "")).await, 403);
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", off("wrong", recovery[1])).await, 403);
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", off(PASSWORD, recovery[1])).await, 204);
    s.login("ana", PASSWORD).await;
}

#[tokio::test]
async fn guessing_is_limited() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!(null)).await;
    // Logging in with an account of one's own does not start the count again.
    for _ in 0..7 {
        assert_eq!(s.try_login(9, "admin", "wrong", "").await.0, 401);
        assert_eq!(s.try_login(9, "ana", PASSWORD, "").await.0, 200);
    }
    assert_eq!(s.try_login(9, "admin", "wrong", "").await.0, 401);
    assert_eq!(s.try_login(9, "admin", &s.admin_password, "").await.0, 429, "not even with the right one");
    s.login("admin", &s.admin_password).await; // from another address

    // Codes are counted by user, whatever the address, for whoever has the password.
    let (_, started) = s.call(&s.admin, "POST", "/account/totp", Some(json!({ "password": s.admin_password }))).await;
    let code = totp::code(started["secret"].as_str().unwrap(), totp::step(now())).unwrap();
    assert_eq!(s.status(&s.admin, "PUT", "/account/totp", Some(json!({ "code": code }))).await, 200);
    for ip in 20..28 {
        assert_eq!(s.try_login(ip, "admin", &s.admin_password, "not a code").await.0, 401);
    }
    assert_eq!(s.try_login(28, "admin", &s.admin_password, "not a code").await.0, 429);
}

#[tokio::test]
async fn an_installation_with_one_user_keeps_working() {
    let data = folder();
    let (app, _, password) = open(&data);
    let password = password.unwrap();
    // As the previous version left it: only the hash of the password.
    let users: Value = serde_json::from_slice(&std::fs::read(data.join("users.json")).unwrap()).unwrap();
    std::fs::write(data.join("admin.hash"), users["admin"]["hash"].as_str().unwrap()).unwrap();
    std::fs::remove_file(data.join("users.json")).unwrap();
    drop(app);

    let (app, _, generated) = open(&data);
    assert!(generated.is_none());
    assert!(!data.join("admin.hash").exists(), "an old password must not come back");
    let login = |app: Router, user: &'static str, password: String| async move { send(&app, 1, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await };
    let (status, _, cookie) = login(app.clone(), "admin", password.clone()).await;
    assert_eq!(status, 200);
    let me = send(&app, 1, &cookie, "GET", "/me", None).await.1;
    assert_eq!(me["access"], json!({ "role": "administrator", "vms": null }));

    // From the command line, with the server stopped.
    assert!(auth::set_password(&data, "nobody", PASSWORD, false).is_err());
    assert!(auth::set_password(&data, "admin", "short", false).is_err());
    // By its hash too, as the installer does. Nothing else is taken for one, or nobody could enter.
    let hash = auth::hash_password(PASSWORD).unwrap();
    for bad in ["", PASSWORD, "$y$j9T$abc$def", &hash[..hash.rfind('$').unwrap()]] {
        assert!(auth::set_hash(&data, "admin", bad, false).is_err(), "{bad}");
    }
    auth::set_hash(&data, "admin", &hash, false).unwrap();
    auth::set_password(&data, "admin", PASSWORD, true).unwrap();
    let (app, ..) = open(&data);
    assert_eq!(login(app.clone(), "admin", password).await.0, 401);
    assert_eq!(login(app, "admin", PASSWORD.into()).await.0, 200);

    // A damaged file is never taken for a first start, which would show a new password.
    for bad in ["", "{}", r#"{"admin":{"hash":"x","access":{"role":"administrator","vms":null}}}"#] {
        std::fs::write(data.join("users.json"), bad).unwrap();
        assert!(auth::Auth::load(&data).is_err(), "{bad}");
        assert_eq!(std::fs::read_to_string(data.join("users.json")).unwrap(), bad);
    }
    std::fs::remove_dir_all(&data).unwrap();
}

#[tokio::test]
async fn the_log_says_who_did_it() {
    let s = Server::new().await;
    let op = s.user("op", "operator", json!(null)).await;
    s.done(&op, "POST", "/vms/101/snapshots", Some(json!({ "name": "x" }))).await;
    let log = s.get(&s.admin, "/tasks").await;
    let who = |action: &str| log.as_array().unwrap().iter().find(|t| t["action"] == action).unwrap()["user"].clone();
    assert_eq!((who("create snapshot"), who("create user op"), who("create")), (json!("op"), json!("admin"), json!("admin")));
    assert!(!log.to_string().contains(PASSWORD));
    assert!(s.manager.view(101).is_ok());
}

#[tokio::test]
async fn the_use_of_the_others_is_not_told() {
    let s = Server::new().await;
    let work = tokio::spawn(s.manager.clone().follow_usage());
    let few = s.user("few", "administrator", json!([100])).await;
    let few = s.token(&few, PASSWORD, "prometheus", "viewer", json!([100])).await.1["token"].as_str().unwrap().to_string();
    let all = s.token(&s.admin, &s.admin_password, "prometheus", "viewer", json!(null)).await.1["token"].as_str().unwrap().to_string();
    let text = async |who: &str| s.get(who, "/metrics").await.as_str().unwrap().to_string();
    let since = std::time::Instant::now();
    while !text(&all).await.contains("oxhive_node_cpu_usage_ratio ") {
        assert!(since.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    work.abort();
    let (few_see, all_see) = (text(&few).await, text(&all).await);
    assert!(few_see.contains("oxhive_vm_info{vm=\"100\",name=\"mine\"} 1") && few_see.contains("oxhive_vm_state{vm=\"100\",state=\"stopped\"} 1"), "{few_see}");
    assert!(!few_see.contains("101") && !few_see.contains("secret") && !few_see.contains("oxhive_node_"), "{few_see}");
    assert!(all_see.contains("name=\"secret\"") && all_see.contains("oxhive_node_memory_used_bytes"), "{all_see}");
    // Each name is explained once, before its values, and nothing has a value that Prometheus does not take.
    let mut names = std::collections::BTreeSet::new();
    for line in all_see.lines() {
        match line.strip_prefix("# TYPE ") {
            Some(t) => assert!(names.insert(t.split(' ').next().unwrap()), "{line}"),
            None if line.starts_with('#') => {}
            None => assert!(names.contains(line.split(['{', ' ']).next().unwrap()) && line.rsplit(' ').next().unwrap().parse::<f64>().is_ok_and(f64::is_finite), "{line}"),
        }
    }

    // What was measured is shown at once, before it is on disk.
    let node = s.get(&all, "/node/metrics?range=day").await;
    assert_eq!((&node["step"], &node["count"]), (&json!(60), &json!(1440)));
    assert!(node["series"]["cpu"]["average"].as_array().unwrap().iter().any(|v| v.is_number()));
    assert!(node["series"]["cpu"]["highest"].as_array().unwrap()[0].is_null(), "nothing was measured yesterday");
    assert_eq!(s.status(&few, "GET", "/node/metrics?range=day", None).await, 403);
    assert_eq!(s.get(&few, "/vms/100/metrics?range=year").await["series"]["cpu"], json!(null));
    assert_eq!(s.status(&few, "GET", "/vms/101/metrics?range=year", None).await, 404);
    for bad in ["", "?range=", "?range=century", "?range=day&vm=101"] {
        assert_eq!(s.status(&all, "GET", &format!("/vms/100/metrics{bad}"), None).await, 400, "{bad}");
    }
}

/// The administrator needs to know where; whoever only has a machine does not.
/// What a task is about, how far it got and how to stop it are only told to who may know each thing.
#[tokio::test]
async fn a_task_under_way_tells_each_one_what_they_may_know() {
    use oxhive_vm::tasks::{self, Count, Progress};
    struct Half;
    impl Count for Half {
        fn told(&self) -> Option<Progress> {
            Some(Progress { done: 1, total: 2, ..Default::default() })
        }
    }
    let s = Server::new().await;
    let ana = s.user("ana", "administrator", json!([100])).await;
    let leo = s.user("leo", "viewer", json!([100])).await;
    let eva = s.user("eva", "viewer", Value::Null).await;
    let folder = s.data.to_str().unwrap().to_string();
    let spawn = |action: &str, vm: Option<u32>, user: &str, cancel: &str, about: Option<&'static str>| {
        let (cancel, folder) = (cancel.to_string(), folder.clone());
        s.tasks.spawn(action, vm, user, async move {
            let half = Arc::new(Half);
            tasks::follow(&half, Some(cancel));
            if let Some(name) = about {
                tasks::about(name);
            }
            tasks::place(&format!("From {folder}/x"));
            std::future::pending::<oxhive_vm::error::Result<()>>().await
        })
    };
    let mine = spawn("move disk 0", Some(100), "admin", "POST /vms/100/move/cancel", None);
    let hidden = spawn("move disk 0", Some(101), "admin", "POST /vms/101/move/cancel", None);
    let brings = spawn("bring a machine", None, "admin", "POST /origins/a/machines/1/cancel", Some("payroll"));
    let copies = spawn("copy backups to the second repository", None, "admin", "POST /backups/copy/cancel", None);
    // They say it as soon as they run.
    while [mine, hidden, brings, copies].iter().any(|id| s.tasks.get(*id).unwrap().place.is_none()) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let of = async |who: &str, id: u64| s.get(who, "/tasks").await.as_array().unwrap().iter().find(|t| t["id"] == id).cloned();
    let all = [mine, hidden, brings, copies];
    // An administrator of everything: all of it, and it is not written down.
    for (id, about) in [(mine, "mine"), (hidden, "secret"), (brings, "payroll")] {
        let t = of(&s.admin, id).await.unwrap();
        assert_eq!((&t["about"], &t["progress"], t["cancel"].is_string()), (&json!(about), &json!({ "done": 1, "total": 2 }), true));
        assert!(t["place"].as_str().unwrap().contains(&folder) && t["machine"].is_null());
    }
    assert!(!std::fs::read_to_string(s.data.join("tasks.open")).unwrap().contains("progress"));
    // Of one machine, hers and nothing of the others, not even their names.
    let t = of(&ana, mine).await.unwrap();
    assert_eq!((&t["about"], &t["cancel"], &t["place"]), (&json!("mine"), &json!("POST /vms/100/move/cancel"), &json!("From a folder of the node")));
    let seen = s.get(&ana, "/tasks").await.to_string();
    assert!(!seen.contains("secret") && !seen.contains("payroll") && !seen.contains(&folder), "{seen}");
    for id in &all[1..] {
        assert_eq!(s.status(&ana, "GET", &format!("/tasks/{id}"), None).await, 404);
    }
    // Whoever only looks is told how far it is, and offered nothing.
    let t = of(&leo, mine).await.unwrap();
    assert!(t["progress"]["total"] == 2 && t["cancel"].is_null());
    for id in all {
        assert!(of(&eva, id).await.unwrap()["cancel"].is_null());
    }
    assert!(of(&eva, brings).await.unwrap()["place"].is_null(), "the address of the other platform is for who can go there");
    // A connection with another platform is only of whoever opened it.
    let other = s.user("max", "administrator", Value::Null).await;
    assert!(of(&other, brings).await.unwrap()["cancel"].is_null() && of(&other, copies).await.unwrap()["cancel"].is_string());
}

#[tokio::test]
async fn the_folders_of_the_node_are_not_told_to_whoever_has_a_machine() {
    let s = Server::new().await;
    let few = s.user("few", "operator", json!([100])).await;
    s.done(&few, "POST", "/vms/100/backups", None).await;
    let backup = s.get(&few, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    std::fs::rename(s.data.join("backups"), s.data.join("elsewhere")).unwrap();
    let place = s.data.to_str().unwrap();

    let (status, body) = s.call(&few, "POST", "/vms/100/backups", None).await;
    assert_eq!(status, 202, "{body}");
    let path = format!("/tasks/{}", body["task"]);
    let since = std::time::Instant::now();
    while s.get(&few, &path).await["state"] == "running" {
        assert!(since.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let said = async |who: &str| {
        let mut all = vec![s.get(who, &path).await, s.get(who, "/tasks").await, s.get(who, "/vms/100").await];
        let (status, e) = s.call(who, "GET", &format!("/backups/{backup}/files"), None).await;
        assert!(!status.is_success(), "{e}");
        all.push(e);
        all
    };
    let (all, some) = (said(&s.admin).await, said(&few).await);
    assert!(all[0]["message"].as_str().unwrap().contains(place), "{}", all[0]);
    assert!(some[0]["message"].as_str().unwrap().contains("a folder of the node"), "{}", some[0]);
    for v in some {
        assert!(!v.to_string().contains(place), "{v}");
    }
}

/// Somebody who guesses from many networks makes others wait, and not whoever has logged in from there before.
#[tokio::test]
async fn a_browser_that_logged_in_before_does_not_wait_for_strangers() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!(null)).await;
    let enter = async |ip: u8, cookie: &str, password: &str| {
        let r = Request::builder().method("POST").uri("/api/login").header("content-type", "application/json").header("cookie", cookie).header(api::CSRF_HEADER, "1");
        let r = r.body(Body::from(json!({ "user": "ana", "password": password }).to_string())).unwrap();
        let res = s.app.clone().layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, ip], 1)))).oneshot(r).await.unwrap();
        let cookies: Vec<String> = res.headers().get_all("set-cookie").iter().map(|c| c.to_str().unwrap().into()).collect();
        (res.status().as_u16(), cookies)
    };
    let (status, cookies) = enter(5, "", PASSWORD).await;
    assert!(status == 200 && cookies.len() == 2 && cookies[1].starts_with("oxhive_known_") && cookies[1].contains("; HttpOnly; SameSite=Strict;"), "{cookies:?}");
    let (session, mine) = (cookies[0].split(';').next().unwrap(), cookies[1].split(';').next().unwrap());
    for ip in 100..111 {
        assert_eq!(enter(ip, "", "wrong").await.0, 401);
    }
    assert_eq!(enter(200, "", PASSWORD).await.0, 429);
    assert_eq!(enter(200, mine, PASSWORD).await.0, 200);
    assert_eq!(s.status(session, "GET", "/me", None).await, 200, "a session that is open goes on");
    assert_eq!(s.status(mine, "GET", "/me", None).await, 401, "it is no session");
    // Another person does not wait.
    assert_eq!(s.try_login(200, "admin", &s.admin_password, "").await.0, 200);
}

/// Whoever has to have a second factor sets it up when they log in, and does nothing else before.
#[tokio::test]
async fn a_second_factor_can_be_required() {
    let s = Server::new().await;
    let ana = s.user("ana", "operator", json!(null)).await;
    let (status, made) = s.token(&ana, PASSWORD, "script", "viewer", json!(null)).await;
    assert!(status.is_success(), "{made}");
    let token = made["token"].as_str().unwrap();
    let rules = |who: &str, code: &str| Some(json!({ "second_factor": who, "idle_minutes": 30, "longest_hours": 8, "proof": { "code": code } }));
    assert_eq!(s.status(&ana, "GET", "/sign-in", None).await, 403);
    assert_eq!(s.status(&s.admin, "PUT", "/sign-in", rules("everybody", "")).await, 409, "nobody could turn it off again");

    let set_up = async |who: &str, password: &str| {
        let (status, begun) = s.call(who, "POST", "/account/totp", Some(json!({ "password": password }))).await;
        assert_eq!(status, 200, "{begun}");
        let code = totp::code(begun["secret"].as_str().unwrap(), totp::step(now())).unwrap();
        let (status, done) = s.call(who, "PUT", "/account/totp", Some(json!({ "code": code }))).await;
        assert_eq!(status, 200, "{done}");
        done["recovery"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let codes = set_up(&s.admin, &s.admin_password).await;
    assert_eq!(s.status(&s.admin, "PUT", "/sign-in", rules("everybody", "")).await, 403, "a session left open is not enough");
    assert_eq!(s.status(&s.admin, "PUT", "/sign-in", rules("everybody", &codes[0])).await, 204);
    assert_eq!(s.get(&s.admin, "/sign-in").await, json!({ "second_factor": "everybody", "idle_minutes": 30, "longest_hours": 8 }));

    for who in [&ana, &s.login("ana", PASSWORD).await] {
        let me = s.get(who, "/me").await;
        assert!(me["must_set_up"] == true && me["idle_secs"] == 1800, "{me}");
        for (method, path) in [("GET", "/vms"), ("GET", "/node"), ("GET", "/account/tokens"), ("POST", "/account/tokens"), ("PUT", "/account/password"), ("POST", "/vms/100/power/start")] {
            assert_eq!(s.status(who, method, path, None).await, 403, "{method} {path}");
        }
    }
    assert_eq!(s.status(token, "GET", "/vms", None).await, 200, "a program goes on");
    let ana = s.login("ana", PASSWORD).await;
    let hers = set_up(&ana, PASSWORD).await;
    assert_eq!(s.status(&ana, "GET", "/vms", None).await, 200);
    assert_eq!(s.get(&ana, "/me").await["must_set_up"], false);
    assert_eq!(s.status(&ana, "DELETE", "/account/totp", Some(json!({ "password": PASSWORD, "code": hers[0] }))).await, 409);
    // Whoever loses it asks an administrator, and sets up another one.
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana/totp", None).await, 204);
    assert_eq!(s.get(&s.login("ana", PASSWORD).await, "/me").await["must_set_up"], true);
}

/// A page that only refreshes itself says for how long nobody has touched it.
#[tokio::test]
async fn a_page_that_nobody_touches_does_not_use_the_session() {
    let s = Server::new().await;
    let ask = async |idle: Option<&str>| {
        let mut r = Request::builder().uri("/api/me").header("cookie", &s.admin);
        if let Some(i) = idle {
            r = r.header("x-oxhive-idle", i);
        }
        s.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1)))).oneshot(r.body(Body::empty()).unwrap()).await.unwrap().status().as_u16()
    };
    let rules = json!({ "second_factor": "nobody", "idle_minutes": 5, "longest_hours": 12 });
    assert_eq!(s.status(&s.admin, "PUT", "/sign-in", Some(rules)).await, 204);
    for idle in [None, Some("0"), Some("299"), Some("99999999999999999999"), Some("-1")] {
        assert_eq!(ask(idle).await, 200, "{idle:?}");
    }
    for bad in [json!({ "second_factor": "nobody", "idle_minutes": 1, "longest_hours": 12 }), json!({ "second_factor": "nobody", "idle_minutes": null, "longest_hours": 48 })] {
        assert_eq!(s.status(&s.admin, "PUT", "/sign-in", Some(bad)).await, 400);
    }
}

/// The page says what it will ask for only to whoever is not refused any of it: each refusal is written in the log.
#[tokio::test]
async fn the_page_brings_the_first_answers_only_to_whoever_sees_the_whole_node() {
    let s = Server::new().await;
    let (one, all) = (s.user("one", "viewer", json!([100])).await, s.user("all", "viewer", json!(null)).await);
    for (who, brings) in [(s.admin.as_str(), true), (&all, true), (&one, false), ("", false), ("oxhive=invented", false)] {
        let r = Request::builder().uri("/").header("cookie", who).body(Body::empty()).unwrap();
        let page = s.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1)))).oneshot(r).await.unwrap();
        assert_eq!(page.headers()["cache-control"], "no-store");
        let page = String::from_utf8(axum::body::to_bytes(page.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
        assert!(page.contains("/api/me\""));
        assert_eq!(page.matches("rel=\"preload\"").count() > 1, brings, "{who}");
        for path in page.split("href=\"/api").skip(1).map(|p| p.split('"').next().unwrap()).filter(|_| brings) {
            assert_eq!(s.status(who, "GET", path, None).await, 200, "{path}");
        }
    }
}

/// An upload that is going on ends when whoever sends it may no longer do it.
#[tokio::test]
async fn an_upload_stops_when_its_permission_is_taken_away() {
    let s = Server::new().await;
    let root = s.user("root2", "administrator", json!(null)).await;
    let (send, body) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    let body = Body::from_stream(futures_util::stream::unfold(body, |mut b| async move { b.recv().await.map(|c| (c, b)) }));
    let r = Request::builder().method("PUT").uri("/api/isos/slow.iso").header("cookie", &root).header(api::CSRF_HEADER, "1").body(body).unwrap();
    let going = tokio::spawn(s.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1)))).oneshot(r));
    for _ in 0..12 {
        send.send(Ok(vec![0; 4096])).await.unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(!going.is_finished(), "while it may, it goes on");
    assert_eq!(s.status(&s.admin, "PUT", "/users/root2", change("viewer", json!(null), false)).await, 204);
    let began = std::time::Instant::now();
    while began.elapsed() < Duration::from_secs(10) && send.send(Ok(vec![0; 4096])).await.is_ok() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    let status = going.await.unwrap().unwrap().status();
    assert!(!status.is_success(), "{status}");
    assert!(s.get(&s.admin, "/isos").await.to_string().find("slow.iso").is_none(), "nothing is left of it");
}
