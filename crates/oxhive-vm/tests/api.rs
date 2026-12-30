//! Tests of the whole API against real QEMU: TCG emulation, or whatever `OXHIVE_TEST_ACCEL` says.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, StatusCode, header},
};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, qemu::Tools, tasks::Tasks};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

mod common;
use common::{Frame, Socket, served};

struct Server {
    app: Router,
    manager: Arc<Manager>,
    cookie: String,
    data: PathBuf,
}

impl Server {
    async fn new() -> Self {
        oxhive_vm::qemu::keep_stdio_private();
        let data = std::env::temp_dir().join(format!("oxhive-test-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (app, manager, password) = open(&data);
        let mut s = Self { app, manager, cookie: String::new(), data };
        let body = json!({ "user": "admin", "password": password.unwrap() });
        let res = s.app.clone().oneshot(request("POST", "/api/login", "", Some(body))).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        s.cookie = cookie.split(';').next().unwrap().into();
        s
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Vec<u8>) {
        let res = self.app.clone().oneshot(request(method, path, &self.cookie, body)).await.unwrap();
        (res.status(), to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn json(&self, path: &str) -> Value {
        let (status, body) = self.call("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }

    /// Starts an operation and waits for the result of its task.
    async fn task(&self, method: &str, path: &str, body: Option<Value>) -> Result<(), String> {
        let (status, body) = self.call(method, path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{path}: {}", String::from_utf8_lossy(&body));
        let id = serde_json::from_slice::<Value>(&body).unwrap()["task"].clone();
        for _ in 0..600 {
            let t = self.json(&format!("/api/tasks/{id}")).await;
            match t["state"].as_str().unwrap() {
                "ok" => return Ok(()),
                "error" => return Err(t["message"].as_str().unwrap().into()),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        panic!("task {path} does not finish");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // If the test failed halfway, do not leave an orphaned QEMU.
        let vms = std::fs::read_dir(self.data.join("vms")).into_iter().flatten().flatten();
        for rt in vms.filter_map(|d| std::fs::read(d.path().join("runtime.json")).ok()) {
            let pid = serde_json::from_slice::<Value>(&rt).unwrap()["pid"].as_u64().unwrap() as u32;
            let pid = sysinfo::Pid::from_u32(pid);
            let mut sys = sysinfo::System::new();
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            if let Some(p) = sys.process(pid).filter(|p| p.name().to_string_lossy().starts_with("qemu-system")) {
                p.kill();
                p.wait();
            }
        }
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn open(data: &std::path::Path) -> (Router, Arc<Manager>, Option<String>) {
    let tools = Tools::find(None).expect("these tests need QEMU installed");
    let (auth, password) = auth::Auth::load(data).unwrap();
    let accel = std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into());
    let manager = Manager::new(data.into(), data.join("backups"), tools, vec![accel]).unwrap();
    let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
    let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
    let app = api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules: Arc::new(modules) })
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    (app, manager, password)
}

fn request(method: &str, path: &str, cookie: &str, body: Option<Value>) -> Request<Body> {
    let mut r = Request::builder().method(method).uri(path).header(api::CSRF_HEADER, "1").header("cookie", cookie);
    if body.is_some() {
        r = r.header("content-type", "application/json");
    }
    r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap()
}

fn vm(id: u32) -> Value {
    json!({ "id": id, "settings": { "name": "test", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } }, "disks": [{ "size_gib": 1 }] })
}

#[tokio::test]
async fn requires_session_and_csrf_header() {
    let s = Server::new().await;
    let res = s.app.clone().oneshot(request("GET", "/api/vms", "", None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = s.app.clone().oneshot(request("GET", "/api/vms", "oxhive_session=fake", None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let no_header = Request::post("/api/logout").header("cookie", &s.cookie).body(Body::empty()).unwrap();
    assert_eq!(s.app.clone().oneshot(no_header).await.unwrap().status(), StatusCode::FORBIDDEN);

    assert_eq!(s.call("POST", "/api/logout", None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(s.call("GET", "/api/vms", None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn limits_login_attempts() {
    let s = Server::new().await;
    let mut last = StatusCode::OK;
    for _ in 0..9 {
        last = s.call("POST", "/api/login", Some(json!({"user":"admin","password":"wrong"}))).await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn iso_upload_and_protection() {
    let s = Server::new().await;
    let put = |name: &str| {
        Request::put(format!("/api/isos/{name}")).header(api::CSRF_HEADER, "1").header("cookie", &s.cookie).body(Body::from(vec![0u8; 4096])).unwrap()
    };
    for bad in ["..%2Fevil.iso", "..%5Cevil.iso", "x.exe"] {
        assert_eq!(s.app.clone().oneshot(put(bad)).await.unwrap().status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    // A browser asks before it sends.
    assert_eq!(s.call("GET", "/api/isos/a.iso/upload?size=4096", None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(s.call("GET", "/api/isos/x.exe/upload?size=4096", None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.call("GET", &format!("/api/isos/a.iso/upload?size={}", u64::MAX), None).await.0, StatusCode::CONFLICT);
    assert_eq!(s.app.clone().oneshot(put("a.iso")).await.unwrap().status(), StatusCode::CREATED);
    assert_eq!(s.call("GET", "/api/isos/a.iso/upload?size=4096", None).await.0, StatusCode::CONFLICT);
    assert_eq!(s.app.clone().oneshot(put("a.iso")).await.unwrap().status(), StatusCode::CONFLICT);
    assert_eq!(s.json("/api/isos").await, json!([{ "name": "a.iso", "size": 4096 }]));

    // One that is shorter than its own header says.
    let mut disc = vec![0u8; 200 * 2048];
    disc[0x8000..0x8006].copy_from_slice(b"\x01CD001");
    disc[0x8000 + 80..0x8000 + 84].copy_from_slice(&200u32.to_le_bytes());
    disc[0x8000 + 84..0x8000 + 88].copy_from_slice(&200u32.to_be_bytes());
    disc[0x8000 + 128..0x8000 + 130].copy_from_slice(&2048u16.to_le_bytes());
    let send = async |name: &str, body: &[u8]| {
        let r = Request::put(format!("/api/isos/{name}")).header(api::CSRF_HEADER, "1").header("cookie", &s.cookie).body(Body::from(body.to_vec())).unwrap();
        let r = s.app.clone().oneshot(r).await.unwrap();
        (r.status().as_u16(), String::from_utf8(axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap().to_vec()).unwrap())
    };
    assert_eq!(send("whole.iso", &disc).await.0, 201);
    for cut in [1, 2048, 180 * 2048] {
        let (status, said) = send("cut.iso", &disc[..disc.len() - cut]).await;
        assert!(status == 400 && said.contains("not kept") && said.contains("probably cut"), "{cut}: {status} {said}");
    }
    assert_eq!(send("cut.iso?as_it_is=true", &disc[..disc.len() - 2048]).await.0, 201);
    let all = s.json("/api/isos").await;
    assert_eq!((&all[1]["missing"], all[2].get("missing")), (&json!(2048), None), "{all}");
    for name in ["whole.iso", "cut.iso"] {
        assert_eq!(s.call("DELETE", &format!("/api/isos/{name}"), None).await.0, StatusCode::NO_CONTENT);
    }

    let mut v = vm(100);
    v["settings"]["iso"] = json!("a.iso");
    s.task("POST", "/api/vms", Some(v)).await.unwrap();
    assert_eq!(s.call("DELETE", "/api/isos/a.iso", None).await.0, StatusCode::CONFLICT);
    s.task("DELETE", "/api/vms/100", None).await.unwrap();
    assert_eq!(s.call("DELETE", "/api/isos/a.iso", None).await.0, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_processor_of_a_machine_is_checked_before_beginning_and_never_changes() {
    let s = Server::new().await;
    let mut arm = vm(100);
    (arm["settings"]["arch"], arm["settings"]["firmware"]) = (json!("aarch64"), json!("uefi"));
    if s.json("/api/node").await["arm"]["missing"].is_string() {
        let said = s.task("POST", "/api/vms", Some(arm.clone())).await.unwrap_err();
        assert!(said.contains("ARM (aarch64)") && said.contains("install"), "{said}");
    } else {
        for (key, value, why) in [("firmware", json!("bios"), "UEFI"), ("tpm", json!(true), "TPM"), ("secure_boot", json!(true), "Secure Boot"), ("screen", json!({ "card": "cirrus" }), "Cirrus")] {
            let mut bad = arm.clone();
            bad["settings"][key] = value;
            let (status, said) = s.call("POST", "/api/vms", Some(bad)).await;
            let said = String::from_utf8_lossy(&said);
            assert!(status == StatusCode::BAD_REQUEST && said.contains("for ARM") && said.contains(why), "{said}");
        }
        let mut sata = arm.clone();
        sata["disks"] = json!([{ "size_gib": 1, "bus": "sata" }]);
        assert!(s.task("POST", "/api/vms", Some(sata)).await.unwrap_err().contains("no SATA"));
        s.task("POST", "/api/vms", Some(arm.clone())).await.unwrap();
        assert!(s.task("POST", "/api/vms/100/disks", Some(json!({ "size_gib": 1, "bus": "sata" }))).await.unwrap_err().contains("no SATA"));
        // Whoever changes something else does not have to know about it.
        let mut changed = arm["settings"].clone();
        changed.as_object_mut().unwrap().remove("arch");
        s.task("PUT", "/api/vms/100", Some(changed)).await.unwrap();
        assert_eq!(s.json("/api/vms/100").await["settings"]["arch"], "aarch64");
        s.task("DELETE", "/api/vms/100", None).await.unwrap();
    }
    assert_eq!(s.call("GET", "/api/vms/100", None).await.0, StatusCode::NOT_FOUND, "nothing was left");

    let mut pc = vm(100);
    pc["settings"]["arch"] = json!("x86_64");
    s.task("POST", "/api/vms", Some(pc.clone())).await.unwrap();
    let now = s.json("/api/vms/100").await["settings"].clone();
    assert!(now.get("arch").is_none(), "as any other: {now}");
    let said = s.task("PUT", "/api/vms/100", Some(arm["settings"].clone())).await.unwrap_err();
    assert!(said.contains("cannot change"), "{said}");
    s.task("PUT", "/api/vms/100", Some(pc["settings"].clone())).await.unwrap();
}

#[tokio::test]
async fn disks_and_snapshots() {
    let s = Server::new().await;
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    assert!(s.task("POST", "/api/vms", Some(vm(100))).await.unwrap_err().contains("in use"));

    let snap = |n: &str| Some(json!({ "name": n }));
    s.task("POST", "/api/vms/100/snapshots", snap("base")).await.unwrap();
    assert!(s.task("POST", "/api/vms/100/snapshots", snap("base")).await.is_err());
    assert!(s.task("POST", "/api/vms/100/snapshots", snap("1")).await.is_err());
    assert_eq!(s.json("/api/vms/100/snapshots").await[0]["name"], "base");

    s.task("POST", "/api/vms/100/disks/0/resize", Some(json!({"size_gib":3}))).await.unwrap();
    assert!(s.task("POST", "/api/vms/100/disks/0/resize", Some(json!({"size_gib":2}))).await.is_err());
    s.task("POST", "/api/vms/100/snapshots/base/rollback", None).await.unwrap();
    assert_eq!(s.json("/api/vms/100").await["disks"][0]["size_gib"], 1, "restoring brings the size back");

    for bus in ["sata", "virtio"] {
        s.task("POST", "/api/vms/100/disks/0/bus", Some(json!({ "bus": bus }))).await.unwrap();
        assert_eq!(s.json("/api/vms/100").await["disks"][0]["bus"], bus);
    }
    assert!(s.task("POST", "/api/vms/100/disks/7/bus", Some(json!({ "bus": "sata" }))).await.unwrap_err().contains("does not exist"));

    s.task("POST", "/api/vms/100/disks", Some(json!({"size_gib":1,"bus":"sata"}))).await.unwrap();
    let e = s.task("POST", "/api/vms/100/snapshots/base/rollback", None).await.unwrap_err();
    assert!(e.contains("all disks"), "{e}");
    s.task("DELETE", "/api/vms/100/snapshots/base", None).await.unwrap();
    assert_eq!(s.json("/api/vms/100/snapshots").await, json!([]));

    s.task("DELETE", "/api/vms/100", None).await.unwrap();
    assert!(!s.data.join("vms/100").exists());
}

#[tokio::test]
async fn runs_a_real_machine() {
    let s = Server::new().await;
    let mut config = vm(100);
    config["settings"]["firmware"] = json!("uefi");
    s.task("POST", "/api/vms", Some(config)).await.unwrap();
    s.task("POST", "/api/vms/100/power/start", None).await.unwrap();
    let v = s.json("/api/vms/100").await;
    assert_eq!(v["status"], "running");
    assert!(v["started"].as_u64().unwrap() > 1_700_000_000);
    assert_eq!(s.json("/api/history").await["interval"], 5);
    // The other modules are not running, and that is fine.
    assert_eq!(s.json("/api/cluster").await["state"], "absent");

    // While running it cannot be changed or deleted.
    assert!(s.task("POST", "/api/vms/100/power/start", None).await.is_err());
    assert!(s.task("DELETE", "/api/vms/100", None).await.is_err());
    s.task("POST", "/api/vms/100/snapshots", Some(json!({"name":"x"}))).await.unwrap();
    assert_eq!(s.json("/api/vms/100/snapshots").await[0]["name"], "x");

    // Backed up while running, restored as another machine and deleted.
    s.task("POST", "/api/vms/100/backups", None).await.unwrap();
    let list = s.json("/api/backups").await;
    assert_eq!((list["items"][0]["name"].as_str(), &list["items"][0]["verified"]["damaged"]), (Some("test"), &json!(0)));
    let backup = format!("/api/backups/{}", list["items"][0]["id"].as_str().unwrap());
    s.task("POST", &format!("{backup}/verify"), None).await.unwrap();
    s.task("POST", &format!("{backup}/restore"), Some(json!({}))).await.unwrap();
    assert_eq!(s.json("/api/vms/101").await["settings"]["firmware"], "uefi");
    assert!(s.data.join("vms/101/efi-vars.fd").is_file());
    s.task("DELETE", "/api/vms/101", None).await.unwrap();
    s.task("DELETE", &backup, None).await.unwrap();
    assert!(s.task("DELETE", "/api/backups/..%2Fformat", None).await.is_err());
    s.task("PUT", "/api/backups/policy", Some(json!({ "every_hours": 24, "keep": 3 }))).await.unwrap();
    assert_eq!(s.json("/api/backups").await["policy"]["keep"], 3);

    let (status, png) = s.call("GET", "/api/vms/100/screen", None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&png));
    assert!(png.starts_with(b"\x89PNG"));
    let events = json!([
        {"type":"key","code":"a","down":true}, {"type":"key","code":"a","down":false},
        {"type":"move","x":100,"y":65535}, {"type":"button","button":"wheel-up","down":true}
    ]);
    let (status, body) = s.call("POST", "/api/vms/100/input", Some(events)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{}", String::from_utf8_lossy(&body));

    live_screen(&s).await;

    s.task("POST", "/api/vms/100/power/pause", None).await.unwrap();
    assert_eq!(s.json("/api/vms/100").await["status"], "paused");
    s.task("POST", "/api/vms/100/power/resume", None).await.unwrap();
    s.task("POST", "/api/vms/100/power/reset", None).await.unwrap();

    // A new server on the same data picks up the running VM.
    s.manager.disconnect().await;
    let (_, second, _) = open(&s.data);
    let monitor = tokio::spawn(second.clone().monitor());
    let mut status = Value::Null;
    for _ in 0..150 {
        status = serde_json::to_value(second.view(100).unwrap()).unwrap()["status"].clone();
        if status == "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status, "running");
    monitor.abort();
    second.disconnect().await;

    s.task("POST", "/api/vms/100/power/stop", None).await.unwrap();
    assert_eq!(s.json("/api/vms/100").await["status"], "stopped");
    s.manager.delete(100).await.unwrap();
}

/// With the real QEMU: two people, one keyboard and a picture for each of them.
async fn live_screen(s: &Server) {
    let at = served(&s.app).await;
    // What is too large is not waited for.
    for what in ["console", "serial"] {
        let mut w = Socket::open(at, &format!("/api/vms/100/{what}"), &s.cookie, "").await.unwrap_or_else(|e| panic!("{what}: {e}"));
        w.announce(2, 8 << 20).await;
        let ends = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match w.next().await {
                    Frame::Closed => return,
                    Frame::Text(m) => assert_ne!(m["t"], "none", "{what}: {m}"),
                    Frame::Binary(_) => {}
                }
            }
        });
        ends.await.unwrap_or_else(|_| panic!("{what} waits for it"));
    }
    let mut both = vec![];
    for _ in 0..2 {
        both.push(Socket::open(at, "/api/vms/100/console", &s.cookie, "").await.unwrap_or_else(|e| panic!("{e}")));
    }
    for (i, w) in both.iter_mut().enumerate() {
        let (mut state, mut size) = (Value::Null, 0);
        while state.is_null() || size == 0 {
            match w.next().await {
                Frame::Text(m) => { assert_eq!(m["t"], "state", "{m}"); state = m }
                Frame::Binary(b) if b[0] == 1 => {
                    size = u16::from_le_bytes([b[5], b[6]]);
                    w.send(2, &[4, b[1], b[2], b[3], b[4]]).await;
                }
                Frame::Binary(_) => {}
                Frame::Closed => panic!("it closed"),
            }
        }
        assert!(size >= 320);
        assert_eq!(state["you"] == state["control"], i == 0, "{state}");
        w.send(2, &[1, 30, 1]).await;
        w.send(2, &[1, 30, 0]).await;
        w.send(2, &[2, 0, 255, 127, 255, 127]).await;
    }
    // What no page of ours says ends it, and gives the keyboard to the other one.
    both[0].send(2, &[99]).await;
    loop {
        match both[0].next().await {
            Frame::Text(m) if m["t"] == "end" => break,
            Frame::Closed => panic!("with no reason"),
            _ => {}
        }
    }
    loop {
        if let Frame::Text(m) = both[1].next().await && m["you"] == m["control"] {
            break;
        }
    }

    // One that a role of their own let in stays only while the role has the console, although the session and the machine go on.
    let put = async |method: &str, path: &str, body: Value| {
        let r = s.app.clone().oneshot(request(method, &format!("/api{path}"), &s.cookie, Some(body))).await.unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
    };
    put("PUT", "/access/roles/looks", json!({ "permissions": ["vm-view", "vm-console"] })).await;
    put("POST", "/users", json!({ "name": "looker", "password": "only for these tests", "access": { "role": "viewer", "vms": [] } })).await;
    put("PUT", "/access/people/looker", json!({ "grants": [{ "role": "looks", "on": { "kind": "machines", "machines": [100] } }] })).await;
    let login = json!({ "user": "looker", "password": "only for these tests", "code": "" });
    let r = s.app.clone().oneshot(request("POST", "/api/login", "", Some(login))).await.unwrap();
    let cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let mut looker = Socket::open(at, "/api/vms/100/console", &cookie, "").await.unwrap_or_else(|e| panic!("{e}"));
    // Two rounds of asking whether they still may.
    let stays = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match looker.next().await {
                Frame::Text(m) if m["t"] == "end" => return m,
                Frame::Closed => return Value::Null,
                _ => {}
            }
        }
    });
    assert!(stays.await.is_err(), "it ended with the permission");
    put("PUT", "/access/roles/looks", json!({ "permissions": ["vm-view"] })).await;
    let ends = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match looker.next().await {
                Frame::Text(m) if m["t"] == "end" => return,
                Frame::Closed => panic!("with no reason"),
                _ => {}
            }
        }
    });
    ends.await.expect("it goes on without the permission");
    assert_eq!(Socket::open(at, "/api/vms/100/console", &cookie, "").await.err(), Some(403));
}

#[tokio::test]
async fn the_session_of_https_is_not_the_one_without_it() {
    let s = Server::new().await;
    s.manager.disconnect().await;
    auth::set_password(&s.data, "admin", "correct horse", false).unwrap();
    let (app, _, _) = open(&s.data);
    let secure = app.clone().layer(axum::Extension(oxhive_vm::tls::Secured(true)));
    let body = json!({ "user": "admin", "password": "correct horse" });
    let res = secure.clone().oneshot(request("POST", "/api/login", "", Some(body))).await.unwrap();
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
    assert!(cookie.starts_with("__Host-oxhive_session=") && cookie.ends_with("; Secure") && cookie.contains("; Path=/;"), "{cookie}");
    let session = cookie.split(';').next().unwrap();
    let me = async |app: &Router, cookie: &str| app.clone().oneshot(request("GET", "/api/me", cookie, None)).await.unwrap().status();
    assert_eq!(me(&secure, session).await, StatusCode::OK);
    // The same one, planted by somebody without encryption.
    assert_eq!(me(&secure, session.trim_start_matches("__Host-")).await, StatusCode::UNAUTHORIZED);
    assert_eq!(me(&app, session).await, StatusCode::UNAUTHORIZED);
    // A proxy on this machine that says how the browser came.
    let mut req = request("GET", "/api/me", session, None);
    req.headers_mut().insert("x-forwarded-proto", "https".parse().unwrap());
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::OK);
    let res = secure.oneshot(request("POST", "/api/logout", session, None)).await.unwrap();
    assert!(res.headers()[header::SET_COOKIE].to_str().unwrap().starts_with("__Host-oxhive_session=; "));
    assert_eq!(app.oneshot(request("GET", "/healthz", "", None)).await.unwrap().status(), StatusCode::OK);
}

/// Also what is refused and what does not exist.
#[tokio::test]
async fn every_answer_is_only_for_pages_of_here() {
    let s = Server::new().await;
    for (path, cookie) in [("/", ""), ("/app.js", ""), ("/nothing", ""), ("/api/node", ""), ("/api/node", s.cookie.as_str())] {
        let res = s.app.clone().oneshot(request("GET", path, cookie, None)).await.unwrap();
        for (name, value) in [("cross-origin-opener-policy", "same-origin"), ("cross-origin-resource-policy", "same-origin"), ("x-content-type-options", "nosniff"), ("cache-control", "no-store")] {
            assert_eq!(res.headers().get(name).and_then(|v| v.to_str().ok()), Some(value), "{path}: {name}");
        }
        assert!(res.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"), "{path}");
    }
}

#[tokio::test]
async fn firmware_security() {
    let s = Server::new().await;
    let node = s.json("/api/node").await["security"].clone();
    let mut v = vm(100);
    v["disks"] = json!([]);
    v["settings"]["firmware"] = json!("uefi");
    v["settings"]["tpm"] = json!(true);
    if cfg!(not(target_os = "linux")) {
        assert!(node["tpm_missing"].as_str().unwrap().contains("only available on Linux"));
        assert!(s.task("POST", "/api/vms", Some(v.clone())).await.unwrap_err().contains("only available on Linux"));
    }
    v["settings"]["firmware"] = json!("bios");
    assert_eq!(s.call("POST", "/api/vms", Some(v.clone())).await.0, StatusCode::BAD_REQUEST);
    v["settings"]["tpm"] = json!(false);
    s.task("POST", "/api/vms", Some(v)).await.unwrap();
    let vm = s.json("/api/vms/100").await;
    assert_eq!((&vm["security_fixed"], &vm["tpm_lost"]), (&json!(false), &json!(false)));
    let url = "/api/vms/100/security";
    assert!(s.task("PUT", url, Some(json!({ "secure_boot": false, "tpm": true }))).await.unwrap_err().contains("UEFI"));
    s.task("PUT", url, Some(json!({ "secure_boot": false, "tpm": false }))).await.unwrap();
}

#[tokio::test]
async fn several_network_cards() {
    let s = Server::new().await;
    let free = || std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut config = vm(100);
    config["disks"] = json!([]);
    // The single network of older clients is still understood.
    config["settings"]["network"] = json!({ "mode": "user", "forwards": [{ "host": free(), "guest": 22 }] });
    s.task("POST", "/api/vms", Some(config)).await.unwrap();
    let mut v = s.json("/api/vms/100").await;
    assert_eq!(v["macs"], json!(["52:54:00:00:00:64"]));

    let cards = v["settings"]["networks"].as_array_mut().unwrap();
    let repeated = cards[0].clone();
    cards.push(json!({ "mode": "user", "forwards": [{ "host": free(), "guest": 80 }] }));
    cards.push(json!({ "mode": "user" }));
    s.task("PUT", "/api/vms/100", Some(v["settings"].clone())).await.unwrap();
    s.task("POST", "/api/vms/100/power/start", None).await.unwrap();
    s.task("POST", "/api/vms/100/power/stop", None).await.unwrap();

    let mut v = s.json("/api/vms/100").await;
    assert_eq!(v["macs"], json!(["52:54:00:00:00:64", "52:54:00:10:00:64", "52:54:00:20:00:64"]));
    v["settings"]["networks"].as_array_mut().unwrap().remove(0);
    s.task("PUT", "/api/vms/100", Some(v["settings"].clone())).await.unwrap();
    assert_eq!(s.json("/api/vms/100").await["macs"], json!(["52:54:00:10:00:64", "52:54:00:20:00:64"]));
    s.task("POST", "/api/vms/100/power/start", None).await.unwrap();
    s.task("POST", "/api/vms/100/power/stop", None).await.unwrap();

    let mut twice = repeated.clone();
    twice["slot"] = json!(1);
    v["settings"]["networks"] = json!([repeated, twice]);
    let (status, body) = s.call("PUT", "/api/vms/100", Some(v["settings"].clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{}", String::from_utf8_lossy(&body));
}

/// What is saved whole: only if it is still what was shown, also when it is a task that writes it.
#[tokio::test]
async fn what_is_replaced_whole_is_not_put_over_somebody_elses() {
    let s = Server::new().await;
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    let keep = json!({ "last": 3 });
    let backups = async |at: &str| s.json("/api/backups").await.pointer(at).cloned().unwrap_or_default();
    let none = backups("/revisions/none").await;
    let rule = json!({ "every_hours": 12, "keep": keep });
    // Of each one: where it is, two things to put, and its revision now.
    let look = async |path: &str| match path {
        "/api/backups/policy" => backups("/revisions/policy").await,
        "/api/backups/trials" => backups("/revisions/trials").await,
        "/api/vms/100/backups/policy" => match backups("/revisions/own_rules/100").await { Value::Null => none.clone(), v => v },
        "/api/vms/100/snapshot-rule" | "/api/snapshot-rule" => s.json(path).await["revision"].clone(),
        _ => unreachable!(),
    };
    for (path, one, two) in [
        ("/api/backups/policy", json!({ "every_hours": 5, "keep": keep, "protect_days": null }), json!({ "every_hours": 6, "keep": keep, "protect_days": null })),
        // Only the hour at which they begin.
        ("/api/backups/policy", json!({ "every_hours": 24, "keep": keep, "protect_days": null, "hours": { "from": "22:00" } }), json!({ "every_hours": 24, "keep": keep, "protect_days": null, "hours": { "from": "23:00" } })),
        ("/api/backups/trials", json!({ "every_days": 5 }), json!({ "every_days": 6 })),
        ("/api/vms/100/backups/policy", json!({ "rule": { "keep": keep, "protect_days": null } }), json!({ "rule": { "keep": { "last": 4 }, "protect_days": null } })),
        ("/api/snapshot-rule", rule.clone(), json!({ "every_hours": 24, "keep": keep })),
        ("/api/vms/100/snapshot-rule", json!({ "rule": rule }), json!({ "rule": null })),
    ] {
        let shown = look(path).await.as_str().unwrap_or_else(|| panic!("{path} has no revision")).to_string();
        let at = format!("{path}?revision={shown}");
        s.task("PUT", &at, Some(one.clone())).await.unwrap_or_else(|e| panic!("{path}: {e:?}"));
        let after = look(path).await;
        assert_ne!(after, json!(shown), "{path}");
        let why = format!("{:?}", s.task("PUT", &at, Some(two.clone())).await.unwrap_err());
        assert!(why.contains("Somebody changed this"), "{path}: {why}");
        assert_eq!(look(path).await, after, "{path}: nothing is done");
        // Once it was seen, and also without saying anything, as before.
        s.task("PUT", &format!("{path}?revision={}", after.as_str().unwrap()), Some(two)).await.unwrap_or_else(|e| panic!("{path}: {e:?}"));
        s.task("PUT", path, Some(one)).await.unwrap_or_else(|e| panic!("{path}: {e:?}"));
    }

    // How a node should be is written at once, without a task.
    let shown = async || s.json("/api/setup").await["definition"]["revision"].as_str().unwrap().to_string();
    let put = async |revision: &str, name: &str| s.call("PUT", &format!("/api/setup/definition?revision={revision}"), Some(json!({ "ntp": [name], "dns": [], "ksm": null }))).await.0;
    let first = shown().await;
    assert_eq!(put(&first, "192.0.2.1").await, StatusCode::NO_CONTENT);
    assert_eq!(put(&first, "192.0.2.2").await, StatusCode::CONFLICT);
    assert_eq!(s.json("/api/setup").await["definition"]["ntp"], json!(["192.0.2.1"]));
    assert_eq!(put(&shown().await, "192.0.2.2").await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn two_people_change_the_same_machine() {
    let s = Server::new().await;
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    let now = async || s.json("/api/vms/100").await["settings"].clone();
    let shown = now().await;
    let with = |of: &Value, change: Value| { let mut b = of.clone(); b.as_object_mut().unwrap().extend(change.as_object().unwrap().clone()); b };
    let ask = async |seen: &Value, want: Value| {
        let (status, body) = s.call("PUT", "/api/vms/100", Some(with(&want, json!({ "seen": seen })))).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        // The task has to be done before the next one looks.
        while status == StatusCode::ACCEPTED && s.json(&format!("/api/tasks/{}", v["task"])).await["state"] == "running" { tokio::time::sleep(Duration::from_millis(20)).await }
        (status, v)
    };

    // One changes the memory and a tag; the other, who was shown it as it was, a note and another tag.
    assert_eq!(ask(&shown, with(&shown, json!({ "memory_mib": 128, "tags": ["a"] }))).await.0, StatusCode::ACCEPTED);
    let (status, v) = ask(&shown, with(&shown, json!({ "note": "ask Ana", "tags": ["b"] }))).await;
    assert_eq!((status, v["theirs"].as_array().unwrap().len()), (StatusCode::ACCEPTED, 2), "{v}");
    let mem = &v["theirs"][0];
    assert_eq!((&mem["field"], &mem["now"], &mem["by"], &mem["yours"]), (&json!("memory_mib"), &json!(128), &json!("admin"), &json!(true)), "{v}");
    assert!(mem["at"].as_u64().is_some());
    let both = now().await;
    assert_eq!((&both["memory_mib"], &both["note"], &both["tags"]), (&json!(128), &json!("ask Ana"), &json!(["a", "b"])));

    // Both the memory: nothing is saved, not even the rest, and all that is needed to decide comes back.
    let (status, v) = ask(&shown, with(&shown, json!({ "memory_mib": 256, "cores": 2 }))).await;
    assert_eq!((status, &now().await), (StatusCode::CONFLICT, &both));
    let c = &v["clashes"][0];
    assert_eq!((&c["field"], &c["seen"], &c["theirs"], &c["mine"], &c["by"]), (&json!("memory_mib"), &json!(64), &json!(128), &json!(256), &json!("admin")), "{v}");
    assert_eq!((&v["now"], &v["joined"]["cores"], &v["joined"]["memory_mib"], v["clashes"].as_array().unwrap().len()), (&both, &json!(2), &json!(128), 1));
    // What would change is asked for in the same way.
    assert_eq!(s.call("POST", "/api/vms/100/changes/check", Some(with(&with(&shown, json!({ "cores": 2 })), json!({ "seen": shown })))).await.0, StatusCode::OK);
    // Mine, once it was seen.
    assert_eq!(ask(&v["now"], with(&v["joined"], json!({ "memory_mib": 256 }))).await.0, StatusCode::ACCEPTED);
    let done = now().await;
    assert_eq!((&done["memory_mib"], &done["cores"], &done["note"]), (&json!(256), &json!(2), &json!("ask Ana")));

    // A word that it does not know is refused, wherever it is, and the network of older clients is understood in both.
    for b in [with(&done, json!({ "sen": done })), with(&done, json!({ "seen": with(&done, json!({ "x": 1 })) })), with(&done, json!({ "x": 1, "seen": done }))] {
        assert_eq!(s.call("PUT", "/api/vms/100", Some(b)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let mut old = done.clone();
    old.as_object_mut().unwrap().remove("networks");
    old["network"] = json!({ "mode": "none" });
    assert_eq!(ask(&old, with(&old, json!({ "note": "" }))).await.0, StatusCode::ACCEPTED);

    // Many at once, all having seen the same: between the check and the saving of each there are others, and none is lost.
    let seen = now().await;
    let all = futures_util::future::join_all((0..8).map(|i| {
        let mut want = seen.clone();
        want["tags"].as_array_mut().unwrap().push(json!(format!("t{i}")));
        if i == 0 { want["note"] = json!("first") }
        if i == 1 { want["memory_mib"] = json!(512) }
        want["seen"] = seen.clone();
        s.task("PUT", "/api/vms/100", Some(want))
    })).await;
    assert!(all.iter().all(Result::is_ok), "{all:?}");
    let v = now().await;
    assert_eq!((v["tags"].as_array().unwrap().len(), &v["note"], &v["memory_mib"]), (10, &json!("first"), &json!(512)));
    // And the same field: only one gets it, and the other is told, before or after its task began.
    let cores = async |n: u32| {
        let (status, body) = s.call("PUT", "/api/vms/100", Some(with(&v, json!({ "cores": n, "seen": v })))).await;
        let body: Value = serde_json::from_slice(&body).unwrap();
        if status == StatusCode::CONFLICT { return Err(body["error"].as_str().unwrap().to_string()) }
        loop {
            let t = s.json(&format!("/api/tasks/{}", body["task"])).await;
            match t["state"].as_str().unwrap() {
                "ok" => return Ok(n),
                "error" => return Err(t["message"].as_str().unwrap().to_string()),
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let (a, b) = tokio::join!(cores(3), cores(4));
    let (Ok(won), Err(lost)) = (if a.is_ok() { (a, b) } else { (b, a) }) else { panic!("only one") };
    assert_eq!((now().await["cores"].as_u64(), lost.as_str()), (Some(won.into()), "Nothing was saved, because somebody else changed the same in the meantime: processor"));

    // Without what was seen, what comes replaces what there is, as it always did.
    s.task("PUT", "/api/vms/100", Some(shown.clone())).await.unwrap();
    let v = now().await;
    assert_eq!((&v["memory_mib"], &v["note"], &v["tags"]), (&shown["memory_mib"], &shown["note"], &shown["tags"]));
}

#[tokio::test]
async fn a_change_can_ask_for_the_machine_that_was_seen() {
    let s = Server::new().await;
    let rev = async || s.json("/api/vms/100").await["revision"].as_str().unwrap().to_string();
    s.task("POST", "/api/vms?unique_name=true", Some(vm(100))).await.unwrap();
    let (first, body) = (rev().await, vm(100)["settings"].clone());
    let cores = |n: u32| { let mut b = body.clone(); b["cores"] = json!(n); Some(b) };
    s.task("PUT", &format!("/api/vms/100?revision={first}"), cores(2)).await.unwrap();
    assert_ne!(rev().await, first);

    let old = |rest: &str| format!("/api/vms/100{rest}?revision={first}");
    for (method, path, b) in [
        ("PUT", old(""), cores(3)),
        ("DELETE", old(""), None),
        ("POST", old("/disks"), Some(json!({ "size_gib": 1 }))),
        ("POST", old("/disks/0/resize"), Some(json!({ "size_gib": 5 }))),
        ("POST", old("/disks/0/move"), Some(json!({ "location": null }))),
        ("PUT", old("/template"), Some(json!({ "active": true }))),
        ("PUT", old("/guest"), Some(Value::Null)),
        ("PUT", old("/security"), Some(json!({ "secure_boot": false, "tpm": false }))),
    ] {
        let e = s.task(method, &path, b).await.unwrap_err();
        assert!(e.contains("in the meantime"), "{method} {path}: {e}");
    }
    let v = s.json("/api/vms/100").await;
    assert_eq!((&v["settings"]["cores"], &v["disks"][0]["size_gib"], &v["template"]), (&json!(2), &json!(1), &json!(false)));
    // Two at once with the same one: only the first gets it.
    let path = format!("/api/vms/100?revision={}", rev().await);
    let (a, b) = tokio::join!(s.task("PUT", &path, cores(3)), s.task("PUT", &path, cores(4)));
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
    // A name written wrong would otherwise be a check that is not made.
    assert_eq!(s.call("DELETE", "/api/vms/100?revison=x", None).await.0, StatusCode::BAD_REQUEST);

    assert_eq!(s.call("POST", "/api/vms?unique_name=true", Some(vm(101))).await.0, StatusCode::CONFLICT);
    let copy = |name: &str| Some(json!({ "name": name }));
    assert_eq!(s.call("POST", "/api/vms/100/clone?unique_name=true", copy("test")).await.0, StatusCode::CONFLICT);
    let ask = async || match s.call("POST", "/api/vms/100/clone?unique_name=true", copy("other")).await { (StatusCode::ACCEPTED, _) => 1, (c, _) => { assert_eq!(c, StatusCode::CONFLICT); 0 } };
    let (a, b) = tokio::join!(ask(), ask());
    assert_eq!(a + b, 1, "both at once");
    while s.json("/api/vms").await.as_array().unwrap().len() < 2 { tokio::time::sleep(Duration::from_millis(50)).await }
    s.task("POST", "/api/vms", Some(vm(103))).await.unwrap();
}

#[tokio::test]
async fn templates_and_initial_configuration() {
    let s = Server::new().await;
    let secret = auth::random_hex(8).unwrap();
    let mut v = vm(100);
    v["guest"] = json!({ "hostname": "base", "user": "ana", "password": secret });
    s.task("POST", "/api/vms", Some(v)).await.unwrap();
    s.task("PUT", "/api/vms/100/template", Some(json!({ "active": true }))).await.unwrap();
    s.task("POST", "/api/vms/100/clone", Some(json!({ "name": "web", "linked": true }))).await.unwrap();
    assert_eq!(s.json("/api/vms/100/links").await, json!({ "template": null, "machines": [101] }));
    assert!(s.task("DELETE", "/api/vms/100", None).await.unwrap_err().contains("linked"));
    assert!(s.task("POST", "/api/vms/100/power/start", None).await.unwrap_err().contains("template"));
    assert_eq!(s.call("POST", "/api/vms/100/clone/cancel", None).await.0, StatusCode::CONFLICT);
    let list = s.json("/api/vms").await;
    assert_eq!((&list[0]["template"], &list[1]["template"], &list[1]["guest"]["hostname"]), (&json!(true), &json!(false), &json!("web")));

    // Neither the password nor its hash ever leaves.
    s.task("POST", "/api/vms/101/power/start", None).await.unwrap();
    s.task("POST", "/api/vms/101/power/stop", None).await.unwrap();
    for path in ["/api/vms", "/api/vms/101", "/api/tasks"] {
        let text = s.json(path).await.to_string();
        assert!(!text.contains(&secret) && !text.contains("$6$"), "{path}: {text}");
    }
    for f in std::fs::read_dir(s.data.join("vms/101")).unwrap().flatten().filter(|f| f.path().is_file() && !f.file_name().to_string_lossy().starts_with("disk")) {
        let bytes = std::fs::read(f.path()).unwrap();
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "{:?}", f.file_name());
    }
    let bad = json!({ "hostname": "x", "user": "a\nruncmd: [x]" });
    assert_eq!(s.call("PUT", "/api/vms/101/guest", Some(bad.clone())).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.call("POST", "/api/vms/100/clone", Some(json!({ "name": "y", "guest": bad }))).await.0, StatusCode::BAD_REQUEST);
    s.task("PUT", "/api/vms/101/guest", Some(Value::Null)).await.unwrap();
    assert_eq!(s.json("/api/vms/101").await["guest"], Value::Null);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn copies_of_a_machine_that_runs() {
    let s = Server::new().await;
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    let ask = json!({ "name": "web", "count": 2, "start": false });
    assert!(s.task("POST", "/api/vms/100/copies", Some(ask.clone())).await.unwrap_err().contains("not running"));
    assert_eq!(s.call("POST", "/api/vms/999/copies", Some(ask.clone())).await.0, StatusCode::NOT_FOUND);
    assert_eq!(s.call("POST", "/api/vms/100/copies", Some(json!({ "name": "web", "memory": true }))).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    s.task("POST", "/api/vms/100/power/start", None).await.unwrap();
    assert!(s.task("POST", "/api/vms/100/copies", Some(json!({ "name": "web", "count": 21 }))).await.is_err());
    assert!(s.task("POST", "/api/vms/100/copies/separate", None).await.is_err() && s.task("POST", "/api/vms/100/separate", None).await.is_err());
    s.task("POST", "/api/vms/100/copies", Some(ask)).await.unwrap();
    let list = s.json("/api/vms").await;
    assert_eq!((&list[0]["copies"]["count"], &list[1]["settings"]["name"], &list[2]["settings"]["name"]), (&json!(2), &json!("web-1"), &json!("web-2")));
    assert_eq!((&list[1]["sharing"]["separate"], &list[1]["apart"]["state"], &list[1]["status"]), (&json!(false), &json!("waiting"), &json!("stopped")));
    assert_eq!(s.json("/api/vms/100/links").await["copies"], json!([101, 102]));
    assert_eq!(s.json("/api/vms/101/links").await["original"], 100);
    assert!(s.task("DELETE", "/api/vms/100", None).await.unwrap_err().contains("copies"), "before saying that it runs");
    for id in [101, 102] {
        s.task("DELETE", &format!("/api/vms/{id}"), None).await.unwrap();
    }
    assert_eq!(s.json("/api/vms/100/snapshots").await[0]["copies"], 0);
    s.task("POST", "/api/vms/100/power/stop", None).await.unwrap();
}

#[tokio::test]
async fn image_upload_and_import() {
    let s = Server::new().await;
    let put = |name: &str, body: Vec<u8>| {
        Request::put(format!("/api/imports/{name}")).header(api::CSRF_HEADER, "1").header("cookie", &s.cookie).body(Body::from(body)).unwrap()
    };
    for bad in ["..%2Fevil.img", "..%5Cevil.img", "x.iso", "x.img.part"] {
        assert_eq!(s.app.clone().oneshot(put(bad, vec![0; 512])).await.unwrap().status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(s.app.clone().oneshot(put("a.img", vec![7; 1 << 20])).await.unwrap().status(), StatusCode::CREATED);
    assert_eq!(s.app.clone().oneshot(put("a.img", vec![7; 512])).await.unwrap().status(), StatusCode::CONFLICT);
    assert_eq!(s.json("/api/imports").await, json!([{ "name": "a.img", "size": 1 << 20, "progress": null, "end": { "state": "unknown" } }]));
    s.task("POST", "/api/imports/a.img", Some(json!({ "name": "imported", "memory_mib": 64, "bus": "virtio" }))).await.unwrap();
    assert_eq!(s.json("/api/imports").await, json!([]));
    let v = s.json("/api/vms/100").await;
    assert_eq!((&v["settings"]["name"], &v["disks"]), (&json!("imported"), &json!([{ "size_gib": 1, "bus": "virtio" }])));

    assert_eq!(s.app.clone().oneshot(put("b.img", vec![7; 512])).await.unwrap().status(), StatusCode::CREATED);
    assert_eq!(s.call("DELETE", "/api/imports/b.img", None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(s.call("DELETE", "/api/imports/b.img", None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn disks_in_other_locations() {
    let s = Server::new().await;
    let folder = s.data.with_extension("drive");
    std::fs::create_dir(&folder).unwrap();
    let list = s.json("/api/storage").await;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["name"], &list[0]["ready"]), (1, &Value::Null, &json!(true)));
    s.task("POST", "/api/storage", Some(json!({ "name": "fast", "path": folder }))).await.unwrap();
    assert!(s.task("POST", "/api/storage", Some(json!({ "name": "other", "path": s.data }))).await.is_err());

    // Pools, which the administrator of the node has to allow.
    s.manager.use_volumes(s.data.join("none"));
    assert_eq!(s.json("/api/storage/pools").await, json!([]));
    for body in [json!({ "name": "p" }), json!({ "name": "p", "path": "/x", "pool": "x" }), json!({ "name": "p", "pool": "x" }), json!({ "name": "fast", "pool": "x" })] {
        assert!(s.task("POST", "/api/storage", Some(body.clone())).await.is_err(), "{body}");
    }
    for path in ["/api/storage/fast/unused/x", "/api/storage/none/unused/x"] {
        assert!(s.task("DELETE", path, None).await.is_err(), "{path}");
    }

    let mut v = vm(100);
    v["disks"] = json!([{ "size_gib": 1, "location": "fast" }]);
    s.task("POST", "/api/vms", Some(v.clone())).await.unwrap();
    // The file is never chosen from outside, nor a location that does not exist.
    v["disks"] = json!([{ "size_gib": 1, "place": { "location": "fast", "file": "../../x" } }]);
    assert_eq!(s.call("POST", "/api/vms", Some(v)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(s.task("POST", "/api/vms/100/disks", Some(json!({ "size_gib": 1, "location": "../x" }))).await.unwrap_err().contains("no storage location"));
    assert_eq!(s.json("/api/vms/100").await["disks"][0]["place"]["location"], "fast");
    let fast = s.json("/api/storage").await[1].clone();
    assert_eq!((&fast["disks"], &fast["promised"], &fast["machines"], &fast["problem"]), (&json!(1), &json!(1 << 30), &json!([100]), &Value::Null));
    assert!(fast["free"].as_u64().unwrap() > 0 && fast["free"].as_u64() < fast["total"].as_u64() && fast["written"].as_u64().unwrap() > 0);
    assert!(s.task("DELETE", "/api/storage/fast", None).await.unwrap_err().contains("1 disks"));

    assert_eq!(s.call("POST", "/api/vms/100/disks/0/move", Some(json!({}))).await.0, StatusCode::UNPROCESSABLE_ENTITY, "the data folder must be asked for");
    assert_eq!(s.call("POST", "/api/vms/100/move/cancel", None).await.0, StatusCode::CONFLICT);
    s.task("POST", "/api/vms/100/disks/0/move", Some(json!({ "location": null }))).await.unwrap();
    assert_eq!(s.json("/api/vms/100").await["disks"], json!([{ "size_gib": 1, "bus": "virtio" }]));
    s.task("DELETE", "/api/storage/fast", None).await.unwrap();
    assert_eq!(s.json("/api/storage").await.as_array().unwrap().len(), 1);
    s.manager.disconnect().await;
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pairs_with_other_nodes_and_checks_before_migrating() {
    let s = Server::new().await;
    let other = "ab".repeat(32);
    assert_eq!(s.app.clone().oneshot(request("GET", "/api/nodes", "", None)).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let mine = s.json("/api/nodes").await["fingerprint"].as_str().unwrap().to_string();
    assert!(s.task("POST", "/api/nodes", Some(json!({ "name": "me", "fingerprint": mine }))).await.is_err());
    // Nobody listens on port 1.
    s.task("POST", "/api/nodes", Some(json!({ "name": "other", "fingerprint": other, "address": "127.0.0.1:1" }))).await.unwrap();
    let settings = json!({ "name": "a", "cores": 1, "memory_mib": 64 });
    s.task("POST", "/api/vms", Some(json!({ "id": 100, "settings": settings, "disks": [{ "size_gib": 1 }] }))).await.unwrap();
    let (status, body) = s.call("POST", "/api/vms/100/migrate/check", Some(json!({ "node": other }))).await;
    assert_eq!(status, StatusCode::OK);
    let check: Value = serde_json::from_slice(&body).unwrap();
    assert!(check["reasons"][0].as_str().unwrap().contains("other"), "{check}");
    assert!(s.task("POST", "/api/vms/100/migrate", Some(json!({ "node": other }))).await.is_err());
    assert_eq!(s.json("/api/nodes").await["moves"], json!([]));
    assert_eq!(s.call("POST", "/api/vms/100/migrate/cancel", None).await.0, StatusCode::CONFLICT);
    for (ms, status) in [(2000, StatusCode::CONFLICT), (10_001, StatusCode::BAD_REQUEST)] {
        assert_eq!(s.call("POST", "/api/vms/100/migrate/pause", Some(json!({ "pause_ms": ms }))).await.0, status);
    }
    s.task("DELETE", &format!("/api/nodes/{other}"), None).await.unwrap();
    assert_eq!(s.json("/api/nodes").await["nodes"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_machine_used_is_kept_and_goes_with_it() {
    let s = Server::new().await;
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    s.task("POST", "/api/vms/100/power/start", None).await.unwrap();
    let work = tokio::spawn(s.manager.clone().follow_usage());
    let last = |v: &Value, name: &str| v["series"][name]["average"].as_array().and_then(|l| l.iter().rev().find(|v| v.is_number()).cloned());
    let since = std::time::Instant::now();
    let seen = loop {
        let v = s.json("/api/vms/100/metrics?range=hour").await;
        if ["cpu", "memory", "space", "disk_read"].iter().all(|n| last(&v, n).is_some()) {
            break v;
        }
        assert!(since.elapsed() < Duration::from_secs(60), "{:?}", ["cpu", "memory", "space", "disk_read"].map(|n| last(&v, n)));
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    assert!(last(&seen, "memory").unwrap().as_u64().unwrap() > 1 << 20);
    assert_eq!(seen["series"]["net_in"], Value::Null, "it has no card");
    let text = String::from_utf8(s.call("GET", "/api/metrics", None).await.1).unwrap();
    assert!(text.contains("oxhive_vm_disk_read_bytes_total{vm=\"100\"} ") && text.contains("oxhive_vm_cpu_usage_ratio{vm=\"100\"} "), "{text}");

    // Closing writes it, and the next server goes on.
    s.task("POST", "/api/vms/100/power/stop", None).await.unwrap();
    work.abort();
    s.manager.disconnect().await;
    let file = s.data.join("vms/100/metrics.bin");
    assert_eq!(std::fs::metadata(&file).unwrap().len(), oxhive_vm::metrics::FILE_SIZE);
    let (_, next, _) = open(&s.data);
    let kept = next.usage(Some(100), "hour").await.unwrap();
    assert_eq!(last(&kept, "memory"), last(&s.json("/api/vms/100/metrics?range=hour").await, "memory"));
    drop(next);

    // The next machine with its number does not inherit it.
    s.task("DELETE", "/api/vms/100", None).await.unwrap();
    s.manager.disconnect().await;
    assert!(!s.data.join("vms/100").exists());
    s.task("POST", "/api/vms", Some(vm(100))).await.unwrap();
    let new = s.json("/api/vms/100/metrics?range=year").await;
    assert!(new["series"].as_object().unwrap().values().all(Value::is_null), "{new}");
}

/// Opened and closed while it runs, without a restart, and it is open again in the next server.
#[tokio::test(flavor = "multi_thread")]
async fn lets_other_nodes_in_from_the_page_and_stops() {
    let s = Server::new().await;
    let near = |port: u64| async move { tokio::net::TcpStream::connect(("127.0.0.1", port as u16)).await.is_ok() };
    // A process that another test starts at that moment has all that is open in this one until it is its own program, and it is closed a little later.
    let closed = |port: u16| async move {
        for _ in 0..100 {
            if !near(port.into()).await { return true }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    };
    // Under those that the system gives to whoever asks for any: no other test takes them while they are closed.
    let mut next_port = 15000 + (std::process::id() % 5000) as u16 * 2;
    let mut free = || loop {
        next_port += 1;
        if std::net::TcpListener::bind(("::", next_port)).or_else(|_| std::net::TcpListener::bind(("0.0.0.0", next_port))).is_ok() { return next_port }
    };
    let let_in = async |port: u16| s.call("PUT", "/api/nodes/listen", Some(json!({ "port": port }))).await;
    let v = s.json("/api/nodes").await;
    assert_eq!((&v["listen"], &v["listening"]["port"], &v["listening"]["fixed"]), (&Value::Null, &Value::Null, &json!(false)), "closed until somebody says so");

    // One that is taken, and one that takes privileges: nothing changes.
    let taken = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let (status, why) = let_in(taken.local_addr().unwrap().port()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(String::from_utf8_lossy(&why).contains("already uses port"), "{}", String::from_utf8_lossy(&why));
    assert_eq!(let_in(80).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.json("/api/nodes").await["listen"], Value::Null);

    let (one, two) = (free(), free());
    assert_eq!(let_in(one).await.0, StatusCode::NO_CONTENT);
    assert_eq!(let_in(one).await.0, StatusCode::NO_CONTENT, "twice is the same");
    assert_eq!(s.json("/api/nodes").await["listening"]["port"], one);
    assert!(near(one.into()).await);
    // With nobody paired, another port takes its place.
    assert_eq!(let_in(two).await.0, StatusCode::NO_CONTENT);
    assert!(near(two.into()).await && closed(one).await);

    // Whoever is paired knows that port.
    let other = "ab".repeat(32);
    s.task("POST", "/api/nodes", Some(json!({ "name": "other", "fingerprint": other }))).await.unwrap();
    for (status, why) in [let_in(one).await, s.call("DELETE", "/api/nodes/listen", None).await] {
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(String::from_utf8_lossy(&why).contains("other would no longer reach this node"));
    }
    assert!(near(two.into()).await);
    s.task("DELETE", &format!("/api/nodes/{other}"), None).await.unwrap();

    // Another server on the same folder: it opens what was chosen, and waits for the port if it is taken.
    let ((_, next, _), tasks) = (open(&s.data), Arc::new(Tasks::load(s.data.join("other.jsonl"))));
    next.reopen_to_nodes(tasks.clone()).await;
    let seen = async |f: &dyn Fn(&Value) -> bool| {
        for _ in 0..300 {
            let v = next.nodes_view();
            if f(&v) { return v }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{}", next.nodes_view())
    };
    let v = seen(&|v| v["listening"]["problem"].is_string()).await;
    assert_eq!((&v["listen"], &v["listening"]["port"]), (&Value::Null, &json!(two)));

    assert_eq!(s.call("DELETE", "/api/nodes/listen", None).await.0, StatusCode::NO_CONTENT);
    let v = s.json("/api/nodes").await;
    assert_eq!((&v["listen"], &v["listening"]["port"]), (&Value::Null, &Value::Null));
    let v = seen(&|v| v["listen"].is_string()).await;
    assert!(v["listening"]["problem"].is_null() && near(two.into()).await);
    next.close_to_nodes(false).await.unwrap();
    assert!(closed(two).await);

    // In a cluster it is needed even before pairing. What was chosen and cannot be read opens nothing.
    next.open_to_nodes(one, true, tasks.clone()).await.unwrap();
    assert!(next.close_to_nodes(true).await.unwrap_err().message.contains("cluster"));
    next.close_to_nodes(false).await.unwrap();
    std::fs::write(s.data.join("node-listen.json"), "{").unwrap();
    next.reopen_to_nodes(tasks.clone()).await;
    let v = next.nodes_view();
    assert!(v["listen"].is_null() && v["listening"]["problem"].as_str().unwrap().contains("node-listen.json"), "{v}");
}
