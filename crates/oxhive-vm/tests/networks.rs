//! Networks through the whole API, with the real module on a simulated node. QEMU cannot use
//! those interfaces, so here machines with such cards only try to start. The real ones are tried
//! by the tests in `netns.rs` of oxhive-net.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, StatusCode, header},
};
use oxhive_net::{api as net_api, engine::Engine, host::Simulated, manage::Limits};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, networks::Net, qemu::Tools, tasks::Tasks};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

struct Lab {
    app: Router,
    manager: Arc<Manager>,
    module: tokio::task::JoinHandle<()>,
    watch: tokio::task::JoinHandle<()>,
    data: PathBuf,
    admin: String,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.watch.abort();
        self.module.abort();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Lab {
    async fn new() -> Self {
        oxhive_vm::qemu::keep_stdio_private();
        let data = std::env::temp_dir().join(format!("oxhive-networks-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(data.join("net")).unwrap();
        let token_file = data.join("net/token");
        let token = net_api::load_token(&token_file).unwrap();
        let host: net_api::DynHost = Box::<Simulated>::default();
        let engine = Arc::new(Engine { host, dir: data.join("net"), node: "a".into() });
        let module = net_api::router(net_api::App { engine, token: token.into(), guard: Arc::new(|_| Ok(())), limits: Limits { owner: 990, uplinks: None, ..Limits::default() } });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let module = tokio::spawn(async move { axum::serve(l, module).await.unwrap() });

        let (auth, password) = auth::Auth::load(&data).unwrap();
        let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        manager.use_net(Net::Tcp { addr, token_file });
        let watch = tokio::spawn(manager.clone().watch_ports());
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let app = api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules: Arc::new(modules) })
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
        let mut lab = Self { app, manager, module, watch, data, admin: String::new() };
        lab.admin = lab.login("admin", &password.unwrap()).await;
        lab
    }

    async fn login(&self, user: &str, password: &str) -> String {
        let r = Request::post("/api/login").header(api::CSRF_HEADER, "1").header("content-type", "application/json");
        let r = r.body(Body::from(json!({ "user": user, "password": password }).to_string())).unwrap();
        let res = self.app.clone().oneshot(r).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().into()
    }

    async fn call(&self, who: &str, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let mut r = Request::builder().method(method).uri(format!("/api{path}")).header(api::CSRF_HEADER, "1").header("cookie", who);
        if !body.is_null() {
            r = r.header("content-type", "application/json");
        }
        let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
        let res = self.app.clone().oneshot(r.body(body).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn task(&self, method: &str, path: &str, body: Value) -> Result<(), String> {
        let (status, body) = self.call(&self.admin, method, path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{path}: {body}");
        loop {
            let t = self.call(&self.admin, "GET", &format!("/tasks/{}", body["task"]), Value::Null).await.1;
            match t["state"].as_str().unwrap() {
                "ok" => return Ok(()),
                "error" => return Err(t["message"].as_str().unwrap().into()),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }

    async fn networks(&self) -> Value {
        let v = self.call(&self.admin, "GET", "/networks", Value::Null).await.1;
        assert_eq!(v["state"], "ok", "{v}");
        v["data"].clone()
    }

    /// Creates the network `lan` and leaves the change unconfirmed.
    async fn create_lan(&self) {
        let now = self.networks().await;
        let mut intent = now["intent"].clone();
        intent["networks"] = json!([{ "name": "lan", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": "eno2" } } }, "cidrs": ["10.1.0.0/24"] }]);
        let edit = json!({ "revision": now["revision"], "intent": intent });
        let (status, p) = self.call(&self.admin, "POST", "/networks/preview", edit.clone()).await;
        assert_eq!(status, StatusCode::OK, "{p}");
        assert!(p["steps"].as_array().unwrap().contains(&json!("Create the switch oxb-lan")), "{p}");
        assert_eq!(self.networks().await["intent"]["networks"], json!([]), "a preview changes nothing");
        self.task("PUT", "/networks", edit).await.unwrap();
    }

    async fn keep(&self) {
        let id = self.networks().await["pending"]["id"].clone();
        self.task("POST", "/networks/confirm", json!({ "id": id })).await.unwrap();
    }

    async fn create(&self, id: u32, networks: Value) {
        let settings = json!({ "name": format!("m{id}"), "cores": 1, "memory_mib": 64, "networks": networks });
        self.task("POST", "/vms", json!({ "id": id, "settings": settings })).await.unwrap();
    }

    async fn until(&self, what: &str, test: impl Fn(&Value) -> bool) {
        for _ in 0..200 {
            if test(&self.networks().await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("did not happen: {what}: {}", self.networks().await);
    }
}

#[tokio::test]
async fn the_module_knows_every_card_and_only_start_plugs_them() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.create(100, json!([{ "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }])).await;
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("the network lan") && e.contains("unconfirmed"), "{e}");
    lab.keep().await;
    lab.until("the card is known", |v| v["ports"][0]["vm"] == "vm-100" && v["ports"][0]["plugged"] == false).await;

    // Here the interface does not exist, and nothing is left behind.
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("QEMU exited") || e.contains("cannot open the network interface"), "{e}");
    lab.until("the port is released", |v| v["ports"][0]["plugged"] == false).await;

    lab.create(101, json!([{ "mode": "named", "network": "gone" }, { "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }])).await;
    let e = lab.task("POST", "/vms/101/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("cannot use the network gone") && e.contains("does not exist"), "{e}");

    lab.until("the address goes back to the first machine", |v| v["ports"].as_array().unwrap().len() == 1 && v["ports"][0]["vm"] == "vm-100").await;

    let now = lab.networks().await;
    let mut intent = now["intent"].clone();
    intent["networks"] = json!([]);
    let (status, body) = lab.call(&lab.admin, "POST", "/networks/preview", json!({ "revision": now["revision"], "intent": intent })).await;
    assert!(status == StatusCode::CONFLICT && body["error"].as_str().unwrap().contains("cards of vm-100"), "{body}");
    lab.task("DELETE", "/vms/100", Value::Null).await.unwrap();
    lab.task("DELETE", "/vms/101", Value::Null).await.unwrap();
    lab.until("the cards are forgotten", |v| v["ports"] == json!([])).await;
}

#[tokio::test]
async fn without_the_module_only_the_machines_that_need_it_stay_off() {
    let lab = Lab::new().await;
    lab.module.abort();
    while !lab.module.is_finished() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(lab.call(&lab.admin, "GET", "/networks", Value::Null).await.1["state"], "absent");
    assert_eq!(lab.call(&lab.admin, "POST", "/networks/explain", json!({ "from": "a", "to": "b", "service": "icmp" })).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/talks", Value::Null).await.0, StatusCode::SERVICE_UNAVAILABLE);
    lab.create(100, json!([{ "mode": "named", "network": "lan" }])).await;
    lab.create(101, json!([{ "mode": "user" }])).await;
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("the network lan") && e.contains("oxhive-net") && e.contains("not running"), "{e}");
    lab.task("POST", "/vms/101/power/start", Value::Null).await.unwrap();
    lab.task("POST", "/vms/101/power/stop", Value::Null).await.unwrap();
    lab.manager.disconnect().await;
}

#[tokio::test]
async fn limited_users_choose_a_network_but_do_not_see_who_uses_it() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.keep().await;
    lab.create(100, json!([{ "mode": "user" }])).await;
    lab.create(101, json!([{ "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }])).await;
    lab.until("the card is known", |v| v["ports"].as_array().unwrap().len() == 1).await;
    let password = auth::random_hex(8).unwrap();
    let user = json!({ "name": "ana", "password": password, "access": { "role": "administrator", "vms": [100] } });
    assert_eq!(lab.call(&lab.admin, "POST", "/users", user).await.0, StatusCode::NO_CONTENT);
    let ana = lab.login("ana", &password).await;

    let seen = lab.call(&ana, "GET", "/networks", Value::Null).await.1;
    assert_eq!(seen, json!({ "state": "ok", "data": { "intent": { "networks": [{ "name": "lan", "cidrs": ["10.1.0.0/24"] }] }, "shared": [] } }));
    for (method, path) in [("PUT", ""), ("POST", "/preview"), ("POST", "/confirm"), ("POST", "/revert"), ("POST", "/explain")] {
        assert_eq!(lab.call(&ana, method, &format!("/networks{path}"), json!({})).await.0, StatusCode::FORBIDDEN, "{path}");
    }

    let with = |card: Value| json!({ "name": "m100", "cores": 1, "memory_mib": 64, "networks": [card] });
    for special in [json!({ "addresses": ["10.1.0.9"] }), json!({ "any_address": true }), json!({ "dhcp_server": true })] {
        let mut card = json!({ "mode": "named", "network": "lan" });
        card.as_object_mut().unwrap().extend(special.as_object().unwrap().clone());
        assert_eq!(lab.call(&ana, "PUT", "/vms/100", with(card.clone())).await.0, StatusCode::FORBIDDEN, "{card}");
        // What an administrator decided is not lost when they change something else.
        lab.task("PUT", "/vms/100", with(card.clone())).await.unwrap();
        assert_eq!(lab.call(&ana, "PUT", "/vms/100", with(card)).await.0, StatusCode::ACCEPTED);
        lab.task("PUT", "/vms/100", with(json!({ "mode": "user" }))).await.unwrap();
    }
    assert_eq!(lab.call(&ana, "PUT", "/vms/100", with(json!({ "mode": "named", "network": "lan" }))).await.0, StatusCode::ACCEPTED);
}
