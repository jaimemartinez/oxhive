//! What each request leaves in the audit log, through the whole API. The machines never start.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, StatusCode, header},
};
use oxhive_vm::{api, audit::{Audit, verify}, audit_api, auth, manager::{Manager, Places}, modules::Modules, qemu::Tools, tasks::{Tasks, now}, users_api::RULES, users_totp as totp};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

/// It appears in every secret of these tests, and must appear nowhere else.
const MARK: &str = "ZZMARKZZ";
const PASSWORD: &str = "ZZMARKZZ for these tests";

struct Server {
    app: Router,
    tasks: Arc<Tasks>,
    data: PathBuf,
    admin: String,
}

fn open(data: &Path) -> (Router, Arc<Tasks>, Option<String>) {
    let (auth, password) = auth::Auth::load(data).unwrap();
    let places = Places { first: data.join("backups"), first_key: Some(data.join("first.key")).filter(|k| k.exists()), second: None };
    let manager = Manager::with_backups(data.into(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
    let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
    let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
    let app = api::router(api::App { manager, tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) });
    (app, tasks, password)
}

fn folder() -> PathBuf {
    let data = std::env::temp_dir().join(format!("oxhive-audited-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(&data).unwrap();
    data
}

impl Server {
    async fn new() -> Self {
        Self::on(folder()).await
    }

    async fn on(data: PathBuf) -> Self {
        // The first password is not one of ours.
        let _ = auth::Auth::load(&data).unwrap();
        auth::set_password(&data, "admin", PASSWORD, false).unwrap();
        let (app, tasks, _) = open(&data);
        let mut s = Self { app, tasks, data, admin: String::new() };
        s.admin = s.login("admin", PASSWORD, "").await.1;
        s
    }

    async fn send(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> (u16, String, header::HeaderMap) {
        let mut r = Request::builder().method(method).uri(format!("/api{path}"));
        r = if who.starts_with("oxh_") { r.header("authorization", format!("Bearer {who}")) } else { r.header("cookie", who).header(api::CSRF_HEADER, "1") };
        let r = r.header("content-type", "application/json").body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let res = self.app.clone().layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 7], 1)))).oneshot(r).await.unwrap();
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        (status, String::from_utf8_lossy(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).into(), headers)
    }

    async fn call(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, text, _) = self.send(who, method, path, body).await;
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    /// Waits for the task, whatever its result.
    async fn done(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, body) = self.call(who, method, path, body).await;
        assert_eq!(status, 202, "{path}: {body}");
        loop {
            let t = self.call(who, "GET", &format!("/tasks/{}", body["task"]), None).await.1;
            if t["state"] != "running" {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn login(&self, user: &str, password: &str, code: &str) -> (u16, String) {
        let (status, _, headers) = self.send("", "POST", "/login", Some(json!({ "user": user, "password": password, "code": code }))).await;
        (status, headers.get(header::SET_COOKIE).map(|c| c.to_str().unwrap().split(';').next().unwrap().into()).unwrap_or_default())
    }

    async fn user(&self, name: &str, role: &str, vms: Value) -> String {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": role, "vms": vms } });
        assert_eq!(self.call(&self.admin, "POST", "/users", Some(body)).await.0, 204);
        self.login(name, PASSWORD, "").await.1
    }

    async fn machine(&self, id: u32, name: &str) {
        let settings = json!({ "name": name, "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
        assert_eq!(self.done(&self.admin, "POST", "/vms", Some(json!({ "id": id, "settings": settings, "disks": [{ "size_gib": 1 }] }))).await["state"], "ok");
    }

    /// Once nothing is under way.
    async fn log(&self, filter: &str) -> Vec<Value> {
        // Whoever looked at a console no longer does: by itself that takes longer to be known.
        self.tasks.audit.end_watched(0);
        let mut left = vec![];
        for _ in 0..1500 {
            let (status, v) = self.call(&self.admin, "GET", &format!("/audit?limit=500&{filter}"), None).await;
            assert_eq!(status, 200, "{v}");
            let items = v["items"].as_array().unwrap().clone();
            if items.iter().all(|e| e["result"] != "running") {
                return items;
            }
            left = items.into_iter().filter(|e| e["result"] == "running").collect();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("something does not end: {left:?}");
    }

    async fn texts(&self, filter: &str) -> Vec<String> {
        self.log(filter).await.iter().map(|e| e["text"].as_str().unwrap().to_string()).collect()
    }

    fn written(&self) -> String {
        let files = std::fs::read_dir(self.data.join("audit")).unwrap();
        files.map(|f| String::from_utf8_lossy(&std::fs::read(f.unwrap().path()).unwrap()).into_owned()).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

#[tokio::test]
async fn it_reads_like_what_happened() {
    let s = Server::new().await;
    s.machine(102, "web-01").await;
    let ana = s.user("ana", "administrator", json!(null)).await;
    let body = json!({ "password": PASSWORD, "name": "ci", "days": null, "access": { "role": "operator", "vms": null } });
    let token = s.call(&ana, "POST", "/account/tokens", Some(body)).await.1["token"].as_str().unwrap().to_string();
    s.done(&token, "POST", "/vms/102/snapshots", Some(json!({ "name": "before" }))).await;
    assert_eq!(s.call(&token, "DELETE", "/vms/102", None).await.0, 403);
    assert_eq!(s.done(&ana, "POST", "/vms/102/snapshots/none/rollback", None).await["state"], "error");
    s.done(&ana, "DELETE", "/vms/102", None).await;
    let id = s.call(&ana, "GET", "/account/tokens", None).await.1[0]["id"].as_str().unwrap().to_string();
    assert_eq!(s.call(&ana, "DELETE", &format!("/account/tokens/{id}"), None).await.0, 204);
    assert_eq!(s.texts("").await, [
        "ana revoked the API token ci",
        "ana deleted machine 102 web-01",
        "ana could not return machine 102 web-01 to snapshot none",
        "ana (token ci) was not allowed to delete machine 102 web-01",
        "ana (token ci) created snapshot before of machine 102 web-01",
        "ana created the API token ci",
        "ana logged in",
        "admin created user ana as administrator",
        "admin created machine 102 web-01",
        "admin logged in",
    ]);
    let gone = &s.log("action=vm.delete&result=ok").await[0];
    assert_eq!((&gone["vm"], &gone["from"], &gone["actor"]), (&json!({ "id": 102, "name": "web-01" }), &json!("192.0.2.7"), &json!({ "kind": "user", "user": "ana" })));
    assert!(gone["task"].is_u64() && gone["ended"].as_u64() >= gone["at"].as_u64());
    let bad = &s.log("result=failed").await[0];
    assert!(bad["reason"].as_str().is_some_and(|r| !r.is_empty()), "{bad}");

    // The places of the disks.
    let place = folder();
    s.machine(103, "db").await;
    let added = s.done(&ana, "POST", "/storage", Some(json!({ "name": "fast", "path": place }))).await;
    assert_eq!(added["state"], "ok", "{added}");
    assert_eq!(s.done(&ana, "POST", "/vms/103/disks/0/move", Some(json!({ "location": "fast" }))).await["state"], "ok");
    assert_eq!(s.done(&ana, "POST", "/vms/103/disks/0/move", Some(json!({ "location": null }))).await["state"], "ok");
    assert_eq!(s.done(&ana, "DELETE", "/storage/fast", None).await["state"], "ok");
    assert_eq!(s.texts("").await[..4], [
        "ana removed the storage location fast", "ana moved disk 0 of machine 103 db to another location",
        "ana moved disk 0 of machine 103 db to another location", "ana added the storage location fast",
    ]);
    assert_eq!(s.log("action=disk.move").await[1]["fields"], json!({ "index": "0", "location": "fast" }));

    std::fs::remove_dir_all(place).unwrap();

    // What Oxhive does on its own is recorded without being asked for.
    let id = s.tasks.spawn("automatic backup", Some(102), "oxhive", async { Ok(()) });
    s.tasks.finished(id).await;
    assert_eq!(s.texts("user=oxhive").await, ["Oxhive backed up machine 102 automatically"]);
    let id = s.tasks.spawn("something new", None, "oxhive", async { Ok(()) });
    s.tasks.finished(id).await;
    assert_eq!(s.texts("user=oxhive").await[0], "Oxhive did “something new”");
    assert!(verify(&s.data.join("audit"), &[s.tasks.audit.head()]).unwrap().sound());
}

/// Every route, with the mark wherever a secret could be and also where nobody expects one.
#[tokio::test]
async fn no_secret_reaches_it() {
    let data = folder();
    std::fs::write(data.join("first.key"), format!("{MARK} a passphrase for this test\n")).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(data.join("first.key"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let s = Server::on(data).await;
    s.machine(100, "web").await;
    let ana = s.user("ana", "administrator", json!(null)).await;
    let mut secrets = vec![MARK.to_string()];

    // Each one as it is really used.
    let body = json!({ "password": PASSWORD, "name": "ci", "days": null, "access": { "role": "viewer", "vms": null } });
    secrets.push(s.call(&ana, "POST", "/account/tokens", Some(body)).await.1["token"].as_str().unwrap()[4..].into());
    let secret = s.call(&ana, "POST", "/account/totp", Some(json!({ "password": PASSWORD }))).await.1["secret"].as_str().unwrap().to_string();
    let code = totp::code(&secret, totp::step(now())).unwrap();
    let recovery = s.call(&ana, "PUT", "/account/totp", Some(json!({ "code": code }))).await.1["recovery"].clone();
    let codes: Vec<String> = recovery.as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()).collect();
    assert_eq!(s.login("ana", PASSWORD, "").await.0, 401);
    assert_eq!(s.login("ana", PASSWORD, &codes[0]).await.0, 200);
    assert_eq!(s.login("ana", PASSWORD, &format!("{MARK}1")).await.0, 401);
    secrets.push(secret);
    secrets.extend(codes);
    // The password in the place of the name happens all the time.
    assert_eq!(s.login(PASSWORD, "x", "").await.0, 401);
    let guest = json!({ "hostname": "web", "user": "dev", "password": PASSWORD, "ssh_keys": [format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{} {MARK}", "A".repeat(43))] });
    s.done(&s.admin, "PUT", "/vms/100/guest", Some(guest.clone())).await;
    let offered = s.call(&s.admin, "POST", "/backups/key/first", Some(json!({ "again": false }))).await.1["recovery"].as_str().unwrap().to_string();
    assert_eq!(s.done(&s.admin, "PUT", "/backups/key/first", Some(json!({ "recovery": offered, "again": false }))).await["state"], "ok");
    secrets.push(offered);
    assert_eq!(s.call(&s.admin, "PUT", "/users/ana", Some(json!({ "access": { "role": "viewer", "vms": null }, "disabled": false, "password": PASSWORD }))).await.0, 204);

    s.machine(101, "db").await;
    // Where a node is named.
    assert_eq!(s.done(&s.admin, "POST", "/vms/101/migrate", Some(json!({ "node": MARK }))).await["state"], "error");
    let moved = &s.log("action=vm.migrate").await[0]["fields"];
    assert_eq!((&moved["node"], &moved["to"]), (&json!("(not known)"), &json!("(not known)")));
    let gone = "ab".repeat(32);
    s.done(&s.admin, "POST", "/vms/101/migrate", Some(json!({ "node": gone }))).await;
    let moved = &s.log("action=vm.migrate").await[0]["fields"];
    assert_eq!((&moved["node"], &moved["to"]), (&json!(gone), &json!("abababababab")), "one that is no longer paired");
    for (method, path, body) in [("POST", "/networks/shared/x/resolve", json!({ "node": MARK, "ours": true })), ("POST", "/networks/shared", json!({ "name": "red", "members": [MARK] })),
        ("POST", "/updates/nodes", json!({ "nodes": [MARK] })), ("POST", "/nodes", json!({ "name": "n", "fingerprint": MARK, "address": "192.0.2.9" })), ("DELETE", &*format!("/nodes/{MARK}"), json!(null)), ("DELETE", &*format!("/ha/maintenance/{MARK}"), json!(null))] {
        s.call(&s.admin, method, path, Some(body)).await;
    }
    // Where a place, an image or a user is, and in what may be an address with its password.
    for (method, path, body) in [
        ("POST", "/vms", json!({ "id": 109, "settings": { "name": "x", "cores": 1, "memory_mib": 64, "iso": MARK }, "disks": [{ "size_gib": 1, "location": MARK }] })),
        ("POST", "/vms/101/migrate", json!({ "node": gone, "location": MARK })), ("POST", "/vms/101/disks/0/move", json!({ "location": MARK })), ("PUT", "/vms/101/disc", json!({ "iso": MARK })),
        ("POST", "/vms/101/clone", json!({ "id": 109, "name": "x", "locations": [MARK] })), ("PUT", "/access/people/ana", json!({ "grants": [{ "role": "viewer", "on": { "kind": "location", "location": MARK } }] })),
        ("DELETE", &*format!("/users/{MARK}"), json!(null)), ("POST", "/directory/check", json!({ "settings": {}, "person": MARK })),
        ("POST", "/containers", json!({ "settings": { "name": "x" }, "image": format!("ana:{MARK}@registry.example/app:1") })), ("PUT", "/backups/copy/place", json!({ "url": format!("https://ana:{MARK}@store.example") })),
        ("POST", "/shares", json!({ "name": "x", "kind": "smb", "server": format!("ana:{MARK}@192.0.2.9"), "folder": "x" })), ("POST", "/nodes", json!({ "name": "n", "fingerprint": gone, "address": format!("ana:{MARK}@192.0.2.9") })),
    ] {
        s.call(&s.admin, method, path, Some(body)).await;
    }
    let company = |issuer: String| Some(json!({ "enabled": true, "name": "x", "issuer": issuer, "client_id": "x", "client_secret": MARK, "address": "https://x", "claim": "groups", "ca": "", "session_hours": 1,
        "rules": [{ "group": "staff", "access": { "role": "viewer", "vms": [100, 101] } }, { "group": "ops", "access": { "role": "viewer", "vms": null } }] }));
    assert_eq!(s.call(&s.admin, "PUT", "/oidc", company(format!("https://x:{MARK}@idp.example"))).await.0, 400);
    assert_eq!(s.call(&s.admin, "PUT", "/oidc", company("https://idp.example".into())).await.0, 204);
    let revision = s.call(&s.admin, "GET", "/oidc", None).await.1["revision"].as_str().unwrap().to_string();
    assert_eq!(s.call(&s.admin, "PUT", "/oidc?revision=0", company("https://other.example".into())).await.0, 409, "somebody else changed it");
    // Only the secret, which is never shown: it is another one all the same.
    let at = format!("/oidc?revision={revision}");
    let mut other = company("https://idp.example".into()).unwrap();
    other["client_secret"] = json!("another");
    assert_eq!(s.call(&s.admin, "PUT", &at, Some(other)).await.0, 204);
    assert_eq!(s.call(&s.admin, "PUT", &at, company("https://idp.example".into())).await.0, 409, "the secret changed");
    let set = &s.log("action=company.change&result=ok").await[0]["fields"];
    assert_eq!((&set["rules.*.access.vms"], &set["issuer"], &set["client_secret"]), (&json!(["100, 101", null]), &json!("https://idp.example"), &json!(true)));

    let mut everything = json!({
        "password": MARK, "current": MARK, "new": MARK, "code": MARK, "recovery": MARK, "token": MARK, "secret": MARK, "reason": MARK, "user": MARK, "key": MARK,
        "guest": guest, "intent": { "networks": [MARK] }, "revision": MARK, "from": MARK, "to": MARK, "service": MARK, "id": { "x": MARK }, "name": { "x": MARK },
        "order": MARK, "machine": MARK, "restart": MARK, "accept_risk": MARK, "accept_stops": MARK, "leave": [MARK], "stop": [MARK], "accept_power_cut": MARK, "limit": MARK,
        "client_secret": MARK, "ca": MARK, "issuer": format!("https://x:{MARK}@x"),
        "settings": { "password": MARK, "name": { "x": MARK } }, "disks": [{ "password": MARK }], "networks": [{ "password": MARK, "forwards": [MARK] }], "access": { "secret": MARK },
    });
    for name in ["how", "thing", "part", "anyway", "on", "fast"] {
        everything[name] = json!(MARK);
    }
    for (method, path, _) in RULES.iter().filter(|r| r.1 != "/logout") {
        let url = path.replace("{token}", &format!("oxh_{MARK}")).replace("{id}", "100").replace("{index}", "0").replace("{slot}", "9").replace("{action}", "none").replace("{place}", "first");
        let url = url.replace(['{', '}'], "");
        for body in [everything.clone(), json!(MARK), json!([MARK]), json!({ "type": "key", "code": MARK, "down": true })] {
            let (status, _) = s.call(&s.admin, method, &format!("{url}?x={MARK}"), Some(body)).await;
            assert!(status != 401 && status != 429, "{method} {path}: {status}");
        }
    }
    for user in ["admin", "ana"] {
        s.login(user, MARK, MARK).await;
    }
    audit_api::from_command(&Audit::new(s.data.join("other")), "cli.passwd", &[("name", "admin".into())], || Ok(())).unwrap();

    // Words that nobody knows are not written, and the known ones are.
    s.call(&s.admin, "POST", "/setup/parts", Some(json!({ "part": "networks", "to": "sideways" }))).await;
    let asked = s.log("action=node.part").await;
    assert!(asked.iter().any(|e| e["fields"]["part"] == "networks" && e["fields"]["to"] == "(not known)"), "{asked:?}");

    // High availability is not running here, but what was asked is kept all the same.
    s.call(&s.admin, "PUT", "/ha/machines/100", Some(json!({ "order": 7 }))).await;
    let asked = s.log("action=ha.protect").await;
    assert!(asked.iter().any(|e| e["fields"]["order"] == 7), "{asked:?}");
    s.call(&s.admin, "POST", "/ha/machines/100/move", Some(json!({ "to": 2, "restart": true }))).await;
    let asked = s.log("action=ha.move").await;
    assert!(asked.iter().any(|e| e["fields"]["to"] == 2 && e["fields"]["restart"] == true), "{asked:?}");
    s.call(&s.admin, "POST", "/ha/maintenance", Some(json!({ "plan": "x", "accept_stops": true, "stop": [101, 102] }))).await;
    let asked = s.log("action=ha.maintenance").await;
    assert!(asked.iter().any(|e| e["fields"]["accept_stops"] == true && e["fields"]["stop"].to_string().contains("101")), "{asked:?}");
    // Asked for by its name: the calls above fill more than a page.
    let changed = Value::from(s.log("action=user.update&result=ok").await).to_string();
    assert!(changed.contains("\"password\":true"), "it does say that the password was changed");
    let shown = changed + &Value::from(s.log("").await).to_string();
    let (_, exported, _) = s.send(&s.admin, "GET", "/audit/export?format=csv", None).await;
    for (place, text) in [("files", s.written()), ("page", shown), ("export", exported)] {
        assert!(text.len() > 5000);
        for secret in &secrets {
            assert!(!text.contains(secret.as_str()), "{place}: {}", text.split('\n').find(|l| l.contains(secret.as_str())).unwrap());
        }
    }
}

/// Anything can be typed or pasted in those fields: only what is known to be what it says is written.
#[tokio::test]
async fn what_is_asked_about_the_traffic_is_written_once_it_is_known() {
    let s = Server::new().await;
    s.machine(100, "web").await;
    for (from, to, service) in [("vm-100", "192.0.2.9", "tcp/443"), ("vm-999", "correct horse", "hunter2"), ("web", "192.0.2.9 x", "tcp/443 x")] {
        assert_ne!(s.call(&s.admin, "POST", "/networks/try", Some(json!({ "from": from, "to": to, "service": service }))).await.0, 200);
    }
    assert_eq!(s.texts("action=network.try").await, [
        "admin could not follow a packet from (not known) to (not known) on (not known)",
        "admin could not follow a packet from (not known) to (not known) on (not known)",
        "admin could not follow a packet from vm-100 to 192.0.2.9 on tcp/443",
    ]);
    for body in [json!({ "machine": 100, "network": MARK, "seconds": 10, "mib": 1 }), json!({ "machine": MARK, "network": [MARK], "seconds": MARK, "mib": MARK, "whole": MARK })] {
        s.call(&s.admin, "POST", "/networks/captures", Some(body)).await;
    }
    s.call(&s.admin, "DELETE", &format!("/networks/captures/{MARK}"), None).await;
    for (method, body) in [("GET", None), ("PUT", Some(json!({ "on": MARK }))), ("PUT", Some(json!({ "on": true }))), ("DELETE", None)] {
        s.call(&s.admin, method, &format!("/networks/seen/{MARK}"), body).await;
    }
    assert_eq!(s.texts("action=traffic.history").await, ["admin could not look at what was seen on (not known)"]);
    assert_eq!(s.log("action=traffic.capture").await[1]["fields"]["machine"], 100);
    assert!(!s.written().contains(MARK));
}

#[tokio::test]
async fn who_changed_the_same_is_only_said_to_whoever_may_know() {
    let s = Server::new().await;
    s.machine(100, "web").await;
    let eva = s.user("eva", "administrator", json!([100])).await;
    let shown = s.call(&s.admin, "GET", "/vms/100", None).await.1["settings"].clone();
    let with = |field: &str, v: Value| { let mut b = shown.clone(); b[field] = v; b["seen"] = shown.clone(); Some(b) };
    assert_eq!(s.done(&s.admin, "PUT", "/vms/100", with("cores", json!(2))).await["state"], "ok");
    assert_eq!(s.done(&eva, "PUT", "/vms/100", with("note", json!("hers"))).await["state"], "ok");
    s.log("").await;
    assert_eq!(s.log("action=vm.update").await.iter().map(|e| e["fields"]["changed"].clone()).collect::<Vec<_>>(), [json!(["note"]), json!(["cores"])]);

    let clash = async |who: &str, field: &str, v: Value| { let (status, b) = s.call(who, "PUT", "/vms/100", with(field, v)).await; assert_eq!(status, 409, "{b}"); b["clashes"][0].clone() };
    // She has only that machine: the log is not for her, except what she did.
    let (c, own) = (clash(&eva, "cores", json!(3)).await, clash(&eva, "note", json!("other")).await);
    assert_eq!((&c["theirs"], c.get("by"), c.get("at")), (&json!(2), None, None), "{c}");
    assert_eq!((&own["by"], &own["yours"]), (&json!("eva"), &json!(true)), "{own}");
    let (own, c) = (clash(&s.admin, "cores", json!(3)).await, clash(&s.admin, "note", json!("other")).await);
    assert_eq!((&own["by"], &own["yours"], &c["by"], &c["yours"]), (&json!("admin"), &json!(true), &json!("eva"), &json!(false)), "{own} {c}");
    assert!(c["at"].as_u64().is_some());
}

#[tokio::test]
async fn without_a_record_nothing_is_destroyed() {
    let data = folder();
    std::fs::write(data.join("audit"), "in the way").unwrap();
    let s = Server::on(data).await;
    let new = json!({ "name": "eva", "password": PASSWORD, "access": { "role": "viewer", "vms": null } });
    let (status, body) = s.call(&s.admin, "POST", "/users", Some(new.clone())).await;
    assert_eq!(status, 503, "{body}");
    assert!(!s.call(&s.admin, "GET", "/users", None).await.1.to_string().contains("eva"));
    // The rest goes on, and says so.
    s.machine(100, "web").await;
    let (status, _, headers) = s.send(&s.admin, "PUT", "/vms/100/template", Some(json!({ "active": true }))).await;
    assert_eq!((status, headers.contains_key("x-oxhive-not-recorded")), (202, true));
    assert_eq!(s.call(&s.admin, "DELETE", "/vms/100", None).await.0, 503);
    assert_eq!(s.call(&s.admin, "GET", "/vms/100", None).await.0, 200);
    assert_eq!(s.call(&s.admin, "GET", "/node", None).await.1["audit_failing"], true);

    std::fs::remove_file(s.data.join("audit")).unwrap();
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!(s.call(&s.admin, "POST", "/users", Some(new)).await.0, 204);
    assert_eq!(s.call(&s.admin, "GET", "/node", None).await.1["audit_failing"], false);
    let texts = s.texts("").await;
    assert_eq!(texts[0], "admin created user eva as viewer");
    assert!(texts[1].starts_with("Oxhive could not record "), "{texts:?}");
}

#[tokio::test]
async fn logins_say_who_without_saying_too_much() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!(null)).await;
    s.login("ana", "wrong one", "").await;
    s.login("stranger", "wrong one", "").await;
    assert_eq!(s.texts("action=session.login").await[..3], ["Somebody could not log in", "Somebody as ana could not log in", "ana logged in"]);
    assert!(!s.written().contains("stranger"), "it could have been a password");

    // Whoever insists fills neither the disk nor the page.
    for _ in 0..300 {
        s.login("ana", "wrong one", "").await;
    }
    let failed = s.log("action=session.login&result=failed").await;
    assert!(failed.len() <= 100, "{}", failed.len());
    assert_eq!(failed[0]["fields"]["why"], "too many attempts");

    // Each one sees their own, and only that.
    let auth = json!({ "name": "leo", "password": PASSWORD, "access": { "role": "viewer", "vms": [] } });
    s.call(&s.admin, "POST", "/users", Some(auth)).await;
    let other = Request::post("/api/login").header(api::CSRF_HEADER, "1").header("content-type", "application/json").body(Body::from(json!({ "user": "leo", "password": PASSWORD }).to_string())).unwrap();
    let res = s.app.clone().layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 8], 1)))).oneshot(other).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let leo = res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();
    let (_, mine) = s.call(&leo, "GET", "/account/sign-ins", None).await;
    assert_eq!(mine.as_array().unwrap().len(), 1);
    assert_eq!((&mine[0]["from"], &mine[0]["result"]), (&json!("192.0.2.8"), &json!("ok")));
    assert_eq!(s.call(&leo, "GET", "/audit", None).await.0, 403);
}

#[tokio::test]
async fn refusals_are_recorded_and_limited() {
    let s = Server::new().await;
    s.machine(100, "mine").await;
    s.machine(101, "secret").await;
    let ana = s.user("ana", "viewer", json!([100])).await;
    s.call(&ana, "DELETE", "/vms/100", None).await;
    s.call(&ana, "GET", "/users", None).await;
    s.call(&ana, "DELETE", "/vms/101", None).await;
    // Looking at one that is gone happens to anybody with a page open.
    s.call(&ana, "GET", "/vms/101", None).await;
    assert_eq!(s.texts("user=ana&result=refused").await, [
        "ana was not allowed to delete machine 101 secret",
        "ana was not allowed to ask for GET /users",
        "ana was not allowed to delete machine 100 mine",
    ]);
    for _ in 0..200 {
        s.call(&ana, "GET", "/users", None).await;
    }
    assert_eq!(s.log("user=ana&result=refused").await.len(), 100);
    // What anybody may do with their own account has a limit too, and there it is not done.
    let mut last = 0;
    for _ in 0..120 {
        last = s.call(&ana, "PUT", "/account/password", Some(json!({}))).await.0;
    }
    assert_eq!(last, 429);
    assert_eq!(s.call(&ana, "POST", "/logout", None).await.0, 204, "but anybody can leave");
}

#[tokio::test]
async fn a_console_is_one_record_and_not_one_for_each_key() {
    let s = Server::new().await;
    let who = oxhive_vm::audit::Actor::User { user: "ana".into() };
    for _ in 0..50 {
        s.tasks.audit.watched(oxhive_vm::audit::Draft::new("console.input", who.clone())).await;
    }
    assert_eq!(s.call(&s.admin, "GET", "/audit?user=ana", None).await.1["items"].as_array().unwrap().len(), 1);
    s.tasks.audit.end_watched(0);
    let e = &s.log("user=ana").await[0];
    assert_eq!((&e["result"], &e["text"], e["fields"]["seconds"].is_u64()), (&json!("ok"), &json!("ana used the keyboard or mouse of machine"), true));
    // One that could not be seen is not a visit.
    s.machine(100, "off").await;
    assert_ne!(s.call(&s.admin, "GET", "/vms/100/screen", None).await.0, 200);
    assert!(s.log("action=console.view").await.is_empty());
}

#[tokio::test]
async fn filters_pages_and_exports() {
    let s = Server::new().await;
    for i in 0..7 {
        // Read as a formula by a spreadsheet, and as another field if badly quoted.
        let name = format!("=cmd|' /C calc'!A{i}\",x");
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": "viewer", "vms": null } });
        assert_eq!(s.call(&s.admin, "POST", "/users", Some(body)).await.0, 400);
    }
    let get = async |q: &str| s.call(&s.admin, "GET", &format!("/audit?{q}"), None).await.1;
    let first = get("action=user.&limit=3").await;
    assert!(first["actions"].as_array().unwrap().len() > 50 && first["head"]["seq"].is_u64());
    let mut seen: Vec<u64> = vec![];
    let mut page = first;
    loop {
        seen.extend(page["items"].as_array().unwrap().iter().map(|e| e["id"].as_u64().unwrap()));
        let Some(next) = page["next"].as_u64() else { break };
        page = get(&format!("action=user.&limit=3&before={next}")).await;
    }
    assert_eq!(seen.len(), 7);
    assert!(seen.is_sorted_by(|a, b| a > b));
    assert_eq!(get("q=CALC").await["items"].as_array().unwrap().len(), 7);
    for none in ["user=eva", "action=vm.", "vm=100", "result=ok&action=user.", "until=5", &format!("since={}", now() + 60), "q=nothing"] {
        assert_eq!(get(none).await["items"], json!([]), "{none}");
    }
    assert_eq!(s.call(&s.admin, "GET", "/audit?usr=ana", None).await.0, 400, "a filter that does not exist is not ignored");

    let (status, csv, headers) = s.send(&s.admin, "GET", "/audit/export?format=csv&action=user.create", None).await;
    assert_eq!((status, csv.lines().count()), (200, 8));
    assert!(headers[header::CONTENT_DISPOSITION].to_str().unwrap().contains("attachment"));
    for line in csv.lines().skip(1) {
        let cells: Vec<_> = line.trim_matches('"').split("\",\"").collect();
        assert!(!cells.iter().any(|c| c.starts_with(['=', '+', '-', '@'])), "{line}");
    }
    let (_, lines, _) = s.send(&s.admin, "GET", "/audit/export?action=user.create", None).await;
    assert_eq!(lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_u64().unwrap()).collect::<Vec<_>>(), seen);
    assert_eq!(s.texts("action=audit.export").await.len(), 2, "taking it away is recorded");
    let (_, v) = s.call(&s.admin, "GET", "/audit/verify", None).await;
    assert_eq!((&v["sound"], &v["report"]["torn"]), (&json!(true), &json!(0)), "{v}");
}

#[tokio::test]
async fn whoever_leaves_halfway_does_not_escape() {
    let s = Server::new().await;
    let body = json!({ "name": "eva", "password": PASSWORD, "access": { "role": "viewer", "vms": null } });
    let r = Request::post("/api/users").header("cookie", &s.admin).header(api::CSRF_HEADER, "1").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    // As soon as it is written down; the password alone takes longer than that.
    let before = s.tasks.audit.head().seq;
    let begun = async {
        while s.tasks.audit.head().seq == before {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        _ = s.app.clone().oneshot(r) => panic!("it was too fast to be cut"),
        _ = begun => {}
    }
    assert_eq!(s.texts("action=user.create").await, ["admin created user eva as viewer"]);

    let body = json!({ "user": "admin", "password": "wrong one" }).to_string();
    let r = Request::post("/api/login").header(api::CSRF_HEADER, "1").header("content-type", "application/json").body(Body::from(body)).unwrap();
    let app = s.app.clone().layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 7], 1))));
    assert!(tokio::time::timeout(Duration::from_millis(5), app.oneshot(r)).await.is_err(), "it was too fast to be cut");
    for _ in 0..500 {
        if s.texts("action=session.login&result=failed").await == ["Somebody as admin could not log in"] {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("hanging up hid a failed login");
}

#[test]
fn the_command_line_is_recorded_or_refused() {
    let data = folder();
    let _ = auth::Auth::load(&data).unwrap();
    let audit = Audit::new(data.join("audit"));
    let change = |a: &Arc<Audit>| audit_api::from_command(a, "cli.passwd", &[("name", "admin".into())], || auth::set_password(&data, "admin", PASSWORD, false));
    change(&audit).unwrap();
    let mut texts = vec![];
    audit.read(|e| { texts.push(e.text()); std::ops::ControlFlow::Continue(()) }).unwrap();
    assert!(texts.len() == 1 && texts[0].ends_with("(command line) changed the password of admin"), "{texts:?}");
    let saved = || std::fs::read(data.join("users.json")).unwrap();
    let before = saved();
    std::fs::write(data.join("blocked"), "").unwrap();
    assert!(change(&Audit::new(data.join("blocked"))).is_err());
    assert_eq!(saved(), before);

    let head = audit.head();
    assert!(audit_api::verify_command(&data.join("audit"), Some(head.clone()), None).unwrap());
    let other = audit_api::parse_head(&format!("{}:{}", head.seq, "0".repeat(12))).unwrap();
    assert!(!audit_api::verify_command(&data.join("audit"), Some(other), None).unwrap());
    for bad in ["", "12", "x:000000000000", "1:abc", "1:zzzzzzzzzzzz"] {
        assert!(audit_api::parse_head(bad).is_err(), "{bad}");
    }
    std::fs::remove_dir_all(&data).unwrap();
}
