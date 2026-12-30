//! The two ends of the conversation with `oxhive-advice`, with its real process inside.

use oxhive_advice::{api as advice, service::Service, source::Source, token};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, qemu::Tools, tasks::Tasks, users_api::RULES};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct Node {
    vm: SocketAddr,
    data: PathBuf,
    manager: Arc<Manager>,
    http: reqwest::Client,
    cookie: String,
}

async fn serve(app: axum::Router) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await });
    a
}

impl Node {
    async fn new() -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-advised-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(data.join("advice")).unwrap();
        let (auth, password) = auth::Auth::load(&data).unwrap();
        let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
        let settings = serde_json::from_value(json!({ "name": "web", "cores": 2, "memory_mib": 64, "networks": [] })).unwrap();
        manager.create(Some(100), settings, vec![]).await.unwrap();
        let modules = Arc::new(Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) });
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let vm = serve(api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules })).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let body = json!({ "user": "admin", "password": password.unwrap() }).to_string();
        let r = http.post(format!("http://{vm}/api/login")).header("x-oxhive", "1").header("content-type", "application/json").body(body).send().await.unwrap();
        let cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        Self { vm, data, manager, http, cookie }
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let r = self.http.request(method.parse().unwrap(), format!("http://{}/api{path}", self.vm)).header("x-oxhive", "1").header("cookie", &self.cookie);
        let r = if body.is_null() { r } else { r.header("content-type", "application/json").body(body.to_string()) }.send().await.unwrap();
        let (status, text) = (r.status().as_u16(), r.text().await.unwrap());
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    /// Starts a change and says how it ended.
    async fn done(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.ask(method, path, body).await;
        assert_eq!(status, 202, "{path}: {v}");
        loop {
            let t = self.ask("GET", &format!("/tasks/{}", v["task"]), Value::Null).await.1;
            if t["state"] != "running" {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn it_only_reads_what_it_needs() {
    let n = Node::new().await;
    let with = async |token: &str, method: &str, path: &str| {
        let path = path.replace("{id}", "100");
        let r = n.http.request(method.parse().unwrap(), format!("http://{}/api{path}", n.vm)).bearer_auth(token).send().await.unwrap();
        r.status().as_u16()
    };
    // Without the module there is no token, and an empty one or a short one opens nothing.
    assert_eq!(with("", "GET", "/vms").await, 401);
    std::fs::write(n.data.join("advice/reader.token"), "").unwrap();
    assert_eq!(with("", "GET", "/vms").await, 401);
    std::fs::write(n.data.join("advice/reader.token"), "short").unwrap();
    assert_eq!(with("short", "GET", "/vms").await, 401);
    std::fs::remove_file(n.data.join("advice/reader.token")).unwrap();
    let t = token(&n.data.join("advice/reader.token")).unwrap();
    assert_eq!(with(&t[1..], "GET", "/vms").await, 401);
    let mut open = vec![];
    for (method, path, _) in RULES {
        if with(&t, method, path).await != 401 {
            open.push(format!("{method} {path}"));
        }
    }
    open.sort();
    let want = ["/backups", "/fleet", "/isos", "/node", "/node/metrics", "/storage", "/vms", "/vms/{id}/metrics", "/vms/{id}/snapshots"].map(|p| format!("GET {p}"));
    assert_eq!(open, want);
    n.manager.disconnect().await;
    std::fs::remove_dir_all(&n.data).unwrap();
}

#[tokio::test]
async fn what_was_asked_of_a_machine_is_not_done_to_the_next_one_with_its_number() {
    let n = Node::new().await;
    let identity = async || n.ask("GET", "/vms/100", Value::Null).await.1["identity"].as_str().unwrap().to_string();
    let first = identity().await;
    assert_eq!(n.ask("GET", &format!("/vms/100?machine={first}"), Value::Null).await.0, 200);
    assert_eq!(n.done("DELETE", &format!("/vms/100?machine={first}"), Value::Null).await["state"], "ok");
    assert_eq!(n.ask("DELETE", &format!("/vms/100?machine={first}"), Value::Null).await.0, 404);

    let settings: oxhive_vm::model::Settings = serde_json::from_value(json!({ "name": "web", "cores": 2, "memory_mib": 64, "networks": [] })).unwrap();
    n.manager.create(Some(100), settings.clone(), vec![]).await.unwrap();
    let larger = json!({ "name": "web", "cores": 4, "memory_mib": 64, "networks": [] });
    for (method, path, body) in [("DELETE", "", Value::Null), ("PUT", "", larger), ("POST", "/power/shutdown", Value::Null), ("POST", "/power/reboot", Value::Null), ("POST", "/backups", Value::Null), ("DELETE", "/snapshots/old", Value::Null)] {
        let more = if method == "PUT" { "at=next-start&" } else { "" };
        for said in [first.as_str(), "", "%00"] {
            let (status, a) = n.ask(method, &format!("/vms/100{path}?{more}machine={said}"), body.clone()).await;
            assert!(status == 409 && a["error"].as_str().unwrap().contains("Nothing was done"), "{method} {path}: {status} {a}");
        }
    }
    let now = n.ask("GET", "/vms/100", Value::Null).await.1;
    assert!(now["settings"]["cores"] == 2 && now["identity"] != json!(first), "{now}");
    assert_eq!(n.done("DELETE", &format!("/vms/100?machine={}", identity().await), Value::Null).await["state"], "ok");
    n.manager.disconnect().await;
    std::fs::remove_dir_all(&n.data).unwrap();
}

#[tokio::test]
async fn its_answers_reach_the_browser() {
    let n = Node::new().await;
    assert_eq!(n.ask("GET", "/advice", Value::Null).await.1, json!({ "state": "absent" }));
    assert_eq!(n.ask("POST", "/advice/refresh", json!({})).await.0, 404);

    let dir = n.data.join("advice");
    let source = Source::new(n.vm, token(&dir.join("reader.token")).unwrap()).unwrap();
    let service = Service::open(&dir, n.data.join("watch"), source);
    let own = token(&dir.join("api.token")).unwrap();
    let addr = serve(advice::router(service.clone(), &own)).await;
    std::fs::write(dir.join("api.addr"), addr.to_string()).unwrap();
    assert_eq!(n.ask("GET", "/advice", Value::Null).await.1["data"]["at"], Value::Null, "nothing was read yet");
    // The size of the node is known before it is measured for the first time, so it already has an answer.
    service.round().await;
    let v = n.ask("GET", "/advice", Value::Null).await.1;
    assert_eq!((&v["state"], &v["data"]["problems"], &v["data"]["advice"]), (&json!("ok"), &json!([]), &json!([])), "{v}");
    assert!(v["data"]["at"].is_u64() && v["data"]["nodes"][0]["memory_mib"].as_u64().unwrap() > 0);
    // Nothing was measured yet, and it says so instead of an answer.
    assert_eq!(v["data"]["resources"].as_array().unwrap().iter().map(|r| r["outlook"]["state"].as_str().unwrap()).collect::<Vec<_>>().last(), Some(&"unknown"));

    let (status, a) = n.ask("POST", "/advice/what-if", json!({ "what": "add", "count": 1, "cores": 1, "memory_mib": 64, "disk_gib": 0 })).await;
    assert_eq!((status, &a["fits"]), (200, &json!(true)), "{a}");
    let (status, a) = n.ask("POST", "/advice/what-if", json!({ "what": "add", "count": 0, "cores": 1, "memory_mib": 64, "disk_gib": 0 })).await;
    assert!(status == 400 && a["error"].as_str().unwrap().starts_with("From 1 to 200"), "{a}");

    // A machine made now is counted now, also when only the page is opened.
    let settings = serde_json::from_value(json!({ "name": "db", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
    n.manager.create(Some(101), settings, vec![]).await.unwrap();
    let node = v["data"]["node"].clone();
    let (status, a) = n.ask("POST", "/advice/what-if", json!({ "what": "move", "vm": 101, "node": node, "to": node })).await;
    assert_eq!((status, &a["error"]), (400, &json!("It is already there")));
    n.manager.create(Some(102), serde_json::from_value(json!({ "name": "log", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap(), vec![]).await.unwrap();
    let v = n.ask("GET", "/advice?fresh=true", Value::Null).await.1;
    assert!(v["state"] == "ok" && v["data"]["old"].is_null(), "{v}");
    assert!(n.ask("GET", "/advice/report?what=machines", Value::Null).await.1.as_str().unwrap().contains("\r\n102,log,"));

    let t = n.done("PUT", "/advice/settings", json!({ "prices": { "currency": "EUR", "hardware": 6000, "years": 5 } })).await;
    assert_eq!(t["state"], "ok");
    let c = n.ask("GET", "/advice/costs", Value::Null).await.1;
    assert_eq!((&c["data"]["costs"]["node"]["total"], &c["data"]["settings"]["weekly"]), (&json!(100.0), &json!(false)));
    let revision = c["data"]["revision"].as_str().unwrap();
    let more = json!({ "prices": { "currency": "EUR", "hardware": 6000, "years": 5 }, "weekly": false });
    let t = n.done("PUT", "/advice/settings?revision=0", more.clone()).await;
    assert_eq!((&t["state"], &t["message"]), (&json!("error"), &json!("Somebody changed this in the meantime: look at it again")));
    assert_eq!(n.done("PUT", &format!("/advice/settings?revision={revision}"), more).await["state"], "ok");
    let t = n.done("PUT", "/advice/settings", json!({ "prices": { "energy_kwh": -1 } })).await;
    assert_eq!((&t["state"], &t["message"]), (&json!("error"), &json!("The price of the energy is not a sensible number")));
    assert_eq!(n.done("POST", "/advice/large:100/dismiss", json!({})).await["message"], "That advice is no longer there");
    assert_eq!(n.done("POST", "/advice/refresh", json!({ "vm": 100 })).await["state"], "ok");

    let sheet = n.ask("GET", "/advice/report?what=machines", Value::Null).await.1;
    assert!(sheet.as_str().unwrap().contains("\r\n100,web,,stopped,2,64,"), "{sheet}");
    assert_eq!(n.ask("GET", "/advice/report?what=../x", Value::Null).await.0, 400);

    // The module goes away and the rest goes on.
    std::fs::write(dir.join("api.addr"), "127.0.0.1:1").unwrap();
    assert_eq!(n.ask("GET", "/advice", Value::Null).await.1["state"], "absent");
    assert_eq!(n.ask("GET", "/vms", Value::Null).await.0, 200);
    n.manager.disconnect().await;
    std::fs::remove_dir_all(&n.data).unwrap();
}
