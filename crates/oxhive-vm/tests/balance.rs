//! The two ends of the conversation with `oxhive-balance`, with its real process inside.

use oxhive_balance::{api as balance, service::Service, source::Source, token};
use oxhive_ha::shared::HttpShared;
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
        let data = std::env::temp_dir().join(format!("oxhive-balanced-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(data.join("balance")).unwrap();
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
}

#[tokio::test]
async fn it_only_reads_and_moves_machines() {
    let n = Node::new().await;
    let with = async |token: &str, method: &str, path: &str| {
        let r = n.http.request(method.parse().unwrap(), format!("http://{}/api{}", n.vm, path.replace("{id}", "100"))).bearer_auth(token)
            .header("content-type", "application/json").body(json!({ "node": "nobody" }).to_string()).send().await.unwrap();
        r.status().as_u16()
    };
    // Without the module there is no token, and an empty one or a short one opens nothing.
    assert_eq!(with("", "GET", "/vms").await, 401);
    for bad in ["", "short"] {
        std::fs::write(n.data.join("balance/reader.token"), bad).unwrap();
        assert_eq!(with(bad, "GET", "/vms").await, 401);
    }
    std::fs::remove_file(n.data.join("balance/reader.token")).unwrap();
    let t = token(&n.data.join("balance/reader.token")).unwrap();
    let open = [("GET", "/node"), ("GET", "/containers"), ("GET", "/advice/costs"), ("GET", "/vms"), ("GET", "/nodes"), ("GET", "/storage"), ("GET", "/tasks"), ("GET", "/tasks/{id}"), ("POST", "/vms/{id}/migrate"), ("POST", "/ha/machines/{id}/move"), ("GET", "/node/metrics"), ("GET", "/vms/{id}/metrics"), ("POST", "/vms/{id}/migrate/check")];
    for (method, path, _) in RULES {
        let status = with(&t, method, path).await;
        // One that is open may still not like what it is asked.
        assert_eq!(status != 401, open.contains(&(*method, *path)), "{method} {path}: {status}");
    }
    assert_eq!(with(&t, "GET", "/vms/{id}/metrics?range=hour").await, 200);
    assert_eq!(with(&t[1..], "GET", "/vms").await, 401);
    n.manager.disconnect().await;
    std::fs::remove_dir_all(&n.data).unwrap();
}

#[tokio::test]
async fn what_it_says_reaches_the_page_and_what_it_refuses_too() {
    let n = Node::new().await;
    assert_eq!(n.ask("GET", "/balance", Value::Null).await.1, json!({ "state": "absent" }));
    let write = json!({ "rules": [], "version": 0 });
    assert_eq!(n.ask("PUT", "/balance/rules", write.clone()).await.0, 409);
    let dir = n.data.join("balance");
    let (own, source) = (token(&dir.join("api.token")).unwrap(), Source { vm: n.vm, token: token(&dir.join("reader.token")).unwrap() });
    // The real one reads this node with that token.
    assert!(source.measure().await.unwrap().used.is_none(), "nobody has measured it yet");
    let monitor = tokio::spawn(n.manager.clone().monitor());
    let r = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match source.measure().await {
                Ok(r) => break r,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }).await.unwrap();
    assert!(r.cores >= 1.0 && r.memory_mib > 1.0 && r.used.is_none(), "it has been measured for seconds");
    assert_eq!(r.machines.values().map(|m| (m.id, &m.name[..], m.running)).collect::<Vec<_>>(), [(100, "web", false)]);
    assert!(source.check(100, "nobody").await.unwrap().no.contains("not paired with nobody"));
    // Each answer that it reads, from the real one: a made-up one says what its author believed.
    assert_eq!(source.here().await.unwrap().into_values().collect::<Vec<_>>(), [(false, false)]);
    assert!(source.drives().await.unwrap().iter().any(|[name, kind, _]| name.is_none() && kind.is_some()));
    let task = source.send(100, "nobody", "copy").await.unwrap();
    let (state, why) = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match source.task(task).await.unwrap() {
                (s, _) if s == "running" => tokio::time::sleep(Duration::from_millis(50)).await,
                end => break end,
            }
        }
    }).await.unwrap();
    assert!(state == "error" && why.is_some(), "{state} {why:?}");
    assert_eq!(source.left().await, Some(vec![]));
    assert!(source.hand_over(100, 2).await.unwrap_err().contains("High availability"));
    let service = Service::new(source, HttpShared { dir: n.data.join("cluster"), limit: Duration::from_secs(5), which: Default::default() }, dir.join("seen.json"));
    let addr = serve(balance::router(service, &own)).await;
    std::fs::write(dir.join("api.addr"), addr.to_string()).unwrap();
    let v = n.ask("GET", "/balance", Value::Null).await.1;
    assert_eq!((&v["state"], &v["data"]["ready"]), (&json!("ok"), &json!(false)), "{v}");
    let (status, v) = n.ask("PUT", "/balance/rules", json!({ "rules": [{ "id": "a", "name": "a", "kind": "apart", "machines": { "x": "x" } }], "version": 0 })).await;
    assert!(status == 400 && v.to_string().contains("needs between 2 and"), "{status} {v}");
    // Without a cluster nothing is saved, and it is said.
    let (status, v) = n.ask("PUT", "/balance/rules", write).await;
    assert!(status == 503 && v.to_string().contains("no news of the cluster"), "{status} {v}");
    monitor.abort();
    n.manager.disconnect().await;
    std::fs::remove_dir_all(&n.data).unwrap();
}
