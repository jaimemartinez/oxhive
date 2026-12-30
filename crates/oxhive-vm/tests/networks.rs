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
    keep: tokio::task::JoinHandle<()>,
    data: PathBuf,
    admin: String,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.watch.abort();
        self.keep.abort();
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
        let module = net_api::router(net_api::App { engine, token: token.into(), guard: Arc::new(|_| Ok(())), limits: Limits { owner: 990, uplinks: None, ..Limits::default() }, front: std::path::Path::new("/nowhere").into() });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let module = tokio::spawn(async move { axum::serve(l, module).await.unwrap() });

        let (auth, password) = auth::Auth::load(&data).unwrap();
        let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        manager.use_net(Net::Tcp { addr, token_file });
        let watch = tokio::spawn(manager.clone().watch_ports());
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let parts = api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules: Arc::new(modules) };
        let keep = tokio::spawn(oxhive_vm::vpn_api::keep(parts.clone()));
        let app = api::router(parts)
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
        let mut lab = Self { app, manager, module, watch, keep, data, admin: String::new() };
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

    // The limit of its cards gets there by itself, and is taken off in the same way.
    let limit = |l: Value| json!({ "name": "m100", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }], "resources": { "network_limit": l } });
    let there = || std::fs::read_dir(lab.data.join("net")).unwrap().any(|f| std::fs::read_to_string(f.unwrap().path()).is_ok_and(|t| t.contains("\"limits\"")));
    for l in [json!(50), Value::Null] {
        let (status, r) = lab.call(&lab.admin, "PUT", "/vms/100", limit(l.clone())).await;
        assert!(status.is_success(), "{r}");
        lab.until("the module knows the limit", |_| there() == !l.is_null()).await;
    }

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

/// Neither a rule that does nothing without saying why, nor one that waits for the next machine with that number.
#[tokio::test]
async fn a_group_only_has_machines_that_are_there() {
    let lab = Lab::new().await;
    let edit = async |vms: Value| {
        let now = lab.networks().await;
        let mut intent = now["intent"].clone();
        intent["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.1.0.0/24"] }]);
        intent["groups"] = json!([{ "name": "db", "vms": vms }]);
        json!({ "revision": now["revision"], "intent": intent })
    };
    for id in [100, 101] {
        lab.create(id, json!([{ "mode": "user" }])).await;
    }
    for (vms, words) in [(json!(["vm-100", "vm-555"]), "Group db has machine 555, and there is none"), (json!(["m100"]), "Group db has \"m100\", which is not a machine")] {
        for (method, path) in [("POST", "/networks/preview"), ("PUT", "/networks")] {
            let (status, e) = lab.call(&lab.admin, method, path, edit(vms.clone()).await).await;
            assert!(status == StatusCode::BAD_REQUEST && e["error"].as_str().unwrap().contains(words), "{method} {path}: {e}");
        }
    }
    assert_eq!(lab.networks().await["intent"]["groups"], json!([]));

    // Without a card in any network it is a machine all the same.
    lab.task("PUT", "/networks", edit(json!(["vm-100", "vm-101"])).await).await.unwrap();
    if !lab.networks().await["pending"].is_null() {
        lab.keep().await;
    }
    lab.task("DELETE", "/vms/101", Value::Null).await.unwrap();
    lab.until("the deleted one is out", |v| v["intent"]["groups"][0]["vms"] == json!(["vm-100"])).await;
    let mut said = vec![];
    for _ in 0..200 {
        let v = lab.call(&lab.admin, "GET", "/audit?action=vm.left_groups", Value::Null).await.1;
        said = v["items"].as_array().unwrap().iter().map(|e| e["text"].as_str().unwrap().to_string()).collect();
        if !said.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(said, ["Oxhive took machine 101 m101 out of these groups of the firewall, because it is not on this node any more: db"]);
    // Nor does the next one with its number come back to it.
    lab.create(101, json!([{ "mode": "user" }])).await;
    assert_eq!(lab.networks().await["intent"]["groups"][0]["vms"], json!(["vm-100"]));
}

/// The bridge is of the node and not of a network: without it the start says which one is missing, and the rest
/// of the networks have no part in it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_machine_does_not_start_without_the_bridge_that_it_asks_for() {
    let lab = Lab::new().await;
    lab.create(100, json!([{ "mode": "bridge", "bridge": "br7" }])).await;
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert_eq!(e, "This machine cannot use the bridge br7: there is no bridge with that name on this node");
    lab.create(101, json!([{ "mode": "bridge", "bridge": "oxb-lan" }])).await;
    let e = lab.task("POST", "/vms/101/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("Choose the network instead"), "{e}");
    lab.module.abort();
    while !lab.module.is_finished() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert!(e.starts_with("This machine uses the bridge br7. The network module"), "{e}");
}

/// The answer is of what there is when it is given: never with an address that was already taken away.
#[tokio::test]
async fn a_connection_is_checked_with_what_there_is_now() {
    let lab = Lab::new().await;
    let edit = |f: fn(&mut Value)| {
        let lab = &lab;
        async move {
            let now = lab.networks().await;
            let mut intent = now["intent"].clone();
            f(&mut intent);
            lab.task("PUT", "/networks", json!({ "revision": now["revision"], "intent": intent })).await.unwrap();
        }
    };
    let ask = || async {
        let (status, v) = lab.call(&lab.admin, "POST", "/networks/explain", json!({ "from": "vm-100", "to": "vm-101", "service": "tcp/22" })).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        // The one of each step waits for the same.
        let (status, steps) = lab.call(&lab.admin, "POST", "/networks/follow", json!({ "from": "vm-100", "to": "vm-101", "service": "tcp/22" })).await;
        assert_eq!((status, &steps["changing"]), (StatusCode::OK, &v["changing"]), "{steps}");
        (v["verdict"].as_str().unwrap().to_string(), v["changing"] == true)
    };
    edit(|i| i["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.1.0.0/24"], "dhcp": {} }])).await;
    lab.keep().await;
    for id in [100, 101] {
        lab.create(id, json!([{ "mode": "named", "network": "lan" }])).await;
    }
    edit(|i| {
        i["groups"] = json!([{ "name": "db", "vms": ["vm-101"] }]);
        i["rules"] = json!([{ "name": "half", "from": { "cidr": "10.1.0.0/25" }, "to": "db", "services": ["tcp/22"] }]);
    }).await;
    // The node gives addresses of the second half.
    assert_eq!(ask().await, ("blocked".into(), false));
    // It no longer does, so the machine may have any.
    edit(|i| drop(i["networks"][0].as_object_mut().unwrap().remove("dhcp"))).await;
    if !lab.networks().await["pending"].is_null() {
        assert!(ask().await.1);
        lab.keep().await;
    }
    assert_eq!(ask().await, ("depends_on_ip".into(), false));
    // The same with what is changed in a machine.
    let v = lab.call(&lab.admin, "GET", "/vms/100", Value::Null).await.1;
    let mut settings = v["settings"].clone();
    settings["networks"][0]["addresses"] = json!(["10.1.0.9"]);
    lab.task("PUT", "/vms/100", settings).await.unwrap();
    assert_eq!(ask().await, ("allowed".into(), false));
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
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/services", Value::Null).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/seen", Value::Null).await.0, StatusCode::SERVICE_UNAVAILABLE);
    lab.create(100, json!([{ "mode": "named", "network": "lan" }])).await;
    lab.create(101, json!([{ "mode": "user" }])).await;
    let e = lab.task("POST", "/vms/100/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("the network lan") && e.contains("oxhive-net") && e.contains("not running"), "{e}");
    lab.task("POST", "/vms/101/power/start", Value::Null).await.unwrap();
    lab.task("POST", "/vms/101/power/stop", Value::Null).await.unwrap();
    lab.manager.disconnect().await;
}

#[tokio::test]
async fn what_is_seen_is_off_until_somebody_turns_it_on() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.keep().await;
    lab.create(100, json!([{ "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }])).await;
    lab.until("the card is known", |v| v["ports"].as_array().unwrap().len() == 1).await;
    let ask = async |method: &str, path: &str, body: Value| lab.call(&lab.admin, method, &format!("/networks/seen{path}"), body).await;
    assert_eq!(ask("GET", "", Value::Null).await, (StatusCode::OK, json!([])));
    let (status, v) = ask("GET", "/lan", Value::Null).await;
    assert_eq!((status, &v["on"], &v["days"], &v["lines"]), (StatusCode::OK, &json!(false), &json!([]), &json!([])), "{v}");
    assert_eq!(v["missing"]["weekdays"].as_array().unwrap().len(), 7, "{v}");
    assert_eq!(v["off"][0]["vm"], "vm-100", "{v}");
    assert_eq!(ask("PUT", "/lan", json!({ "on": true })).await, (StatusCode::OK, json!(["lan"])));
    assert_eq!(ask("GET", "/lan", Value::Null).await.1["on"], true);
    assert_eq!(ask("PUT", "/other", json!({ "on": true })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask("GET", "/..%2Fwanted", Value::Null).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask("DELETE", "/lan", Value::Null).await, (StatusCode::OK, json!(["lan"])));

    // A draft changes nothing, and a change of the rules can be gone back from.
    let draft = async |method: &str, body: Value| lab.call(&lab.admin, method, "/networks/drafts/wide", body).await;
    assert_eq!(draft("GET", Value::Null).await.0, StatusCode::BAD_REQUEST);
    let with = async |rules: Value| {
        let v = lab.call(&lab.admin, "GET", "/networks", Value::Null).await.1["data"].clone();
        let mut intent = v["intent"].clone();
        intent["groups"] = json!([{ "name": "all", "vms": ["vm-100"] }]);
        intent["rules"] = rules;
        lab.task("PUT", "/networks", json!({ "revision": v["revision"], "intent": intent })).await.unwrap();
        intent["rules"].clone()
    };
    let rule = |name: &str, service: &str| json!({ "name": name, "from": { "cidr": "10.1.0.0/24" }, "to": "all", "services": [service] });
    with(json!([rule("wide", "tcp/1-1000")])).await;
    let (status, v) = draft("GET", Value::Null).await;
    assert!(status == StatusCode::OK && v["proposal"]["none"].as_str().unwrap().contains("7 days") && v["draft"].is_null(), "{v}");
    let (status, v) = draft("PUT", json!({ "rules": [rule("open", "tcp/2000")] })).await;
    assert!(status == StatusCode::BAD_REQUEST && v["error"].as_str().unwrap().contains("only closes"), "{v}");
    let (status, v) = draft("PUT", json!({ "rules": [rule("narrow", "tcp/443")] })).await;
    assert_eq!((status, &v["draft"][0]["name"], &v["outcome"]["calls"]), (StatusCode::OK, &json!("narrow"), &json!(0)), "{v}");
    let rules = async || lab.call(&lab.admin, "GET", "/networks", Value::Null).await.1["data"]["intent"]["rules"].clone();
    assert_eq!(rules().await, json!([rule("wide", "tcp/1-1000")]), "the wide one goes on");
    assert!(draft("DELETE", Value::Null).await.1["draft"].is_null());
    with(json!([rule("narrow", "tcp/443")])).await;
    let (status, v) = lab.call(&lab.admin, "GET", "/networks/past", Value::Null).await;
    assert_eq!((status, &v[0]["rules"]), (StatusCode::OK, &json!([rule("wide", "tcp/1-1000")])), "{v}");
    assert_eq!(ask("PUT", "/lan", json!({ "on": false })).await, (StatusCode::OK, json!([])));
    lab.manager.disconnect().await;
}

/// The module knows its networks; the manager, the cards that are not of them.
#[tokio::test]
async fn it_is_said_where_it_stops() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.keep().await;
    lab.create(100, json!([{ "mode": "named", "network": "lan", "addresses": ["10.1.0.5"] }])).await;
    lab.create(101, json!([{ "mode": "named", "network": "lan", "addresses": ["10.1.0.6"] }])).await;
    lab.create(102, json!([{ "mode": "user", "forwards": [{ "host": 8022, "guest": 22 }] }])).await;
    lab.create(103, json!([])).await;
    lab.create(104, json!([{ "mode": "user" }, { "mode": "named", "network": "lan", "addresses": ["10.1.0.8"] }])).await;
    lab.until("the cards are known", |v| v["ports"].as_array().unwrap().len() == 3).await;
    let ask = async |from: &str, to: &str, service: &str| lab.call(&lab.admin, "POST", "/networks/follow", json!({ "from": from, "to": to, "service": service })).await;
    let last = |v: &Value| v["ways"][0]["steps"].as_array().unwrap().last().unwrap().clone();
    let (status, v) = ask("vm-100", "vm-101", "tcp/22").await;
    assert_eq!((status, &v["state"], &last(&v)["what"], &last(&v)["vm"]), (StatusCode::OK, &json!("stops"), &json!("card"), &json!("vm-100")), "{v}");
    assert!(last(&v)["detail"].as_str().unwrap().contains("is off"), "{v}");
    for (from, to, state, what) in [
        ("203.0.113.9", "vm-102", "stops", "The machine is off"),
        ("vm-103", "vm-101", "stops", "no network card"),
        ("vm-102", "vm-101", "stops", "share no network"),
        ("2001:db8::1", "vm-101", "stops", "it is off"),
    ] {
        let (status, v) = ask(from, to, "tcp/22").await;
        assert!(status == StatusCode::OK && v["state"] == state && v.to_string().contains(what), "{from} {to}: {v}");
    }
    // What is of its network is not sent by its other card, by NAT, and the rest may be.
    for (to, networks) in [("10.1.0.6", json!(["lan"])), ("10.1.0.77", json!(["lan"])), ("203.0.113.9", json!(["lan", null]))] {
        let v = ask("vm-104", to, "tcp/22").await.1;
        let mut of: Vec<_> = v["ways"].as_array().unwrap().iter().map(|w| w["network"].clone()).collect();
        of.sort_by_key(|n| n.is_null());
        assert_eq!(json!(of), networks, "{to}: {v}");
    }
    // Nothing to look at: they are off. And without the helper, nothing is captured.
    let post = async |path: &str, body: Value| lab.call(&lab.admin, "POST", &format!("/networks{path}"), body).await;
    assert_eq!(post("/try", json!({ "from": "vm-100", "to": "vm-101", "service": "tcp/22" })).await.0, StatusCode::CONFLICT);
    let capture = |machine: u32, network: &str, seconds: u64| json!({ "machine": machine, "network": network, "seconds": seconds, "mib": 1 });
    for (body, code, why) in [
        (capture(100, "lan", 10), StatusCode::CONFLICT, "off"),
        (capture(100, "other", 10), StatusCode::CONFLICT, "no card on other"),
        (capture(102, "lan", 10), StatusCode::CONFLICT, "no card on lan"),
        (capture(100, "lan", 301), StatusCode::BAD_REQUEST, "300 seconds"),
        (capture(999, "lan", 10), StatusCode::NOT_FOUND, "999"),
    ] {
        let (status, v) = post("/captures", body).await;
        assert!(status == code && v.to_string().contains(why), "{why}: {status} {v}");
    }
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/captures", Value::Null).await, (StatusCode::OK, json!([])));
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/captures/..%2Fusers.json", Value::Null).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ask("vm-100", "vm-100", "tcp/22").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask("vm-100", "vm-999", "tcp/22").await.0, StatusCode::NOT_FOUND);
    assert_eq!(ask("vm-100", "vm-101", "tcp/22; drop").await.0, StatusCode::BAD_REQUEST);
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

    // The map says the same to each one as the lists: here, that there is a machine behind NAT.
    let map = lab.call(&ana, "GET", "/networks/map", Value::Null).await.1;
    assert_eq!(map, json!({ "state": "ok", "ways": [{ "on": ["nat"], "machines": 1, "running": 0 }], "networks": [{ "name": "lan", "cidrs": ["10.1.0.0/24"] }], "faults": [], "more_faults": 0 }));
    let machines = lab.call(&ana, "GET", "/networks/map/machines", Value::Null).await.1;
    assert_eq!((machines["total"].clone(), machines["machines"][0]["id"].clone()), (json!(1), json!(100)));
    for search in ["on=net:lan", "id=101", "q=10.1.0.5", "faults=true"] {
        assert_eq!(lab.call(&ana, "GET", &format!("/networks/map/machines?{search}"), Value::Null).await.1, json!({ "total": 0, "faults": 0, "machines": [] }), "{search}");
    }
    let all = lab.call(&lab.admin, "GET", "/networks/map", Value::Null).await.1;
    let lan = all["networks"].as_array().unwrap().iter().find(|n| n["name"] == "lan").unwrap();
    assert_eq!((lan["kind"].clone(), lan["vlan"].clone(), lan["over"].clone()), (json!("vlan"), json!(20), json!("eno2")), "{all}");
    assert_eq!((all["pieces"].as_array().unwrap().len(), all["out"].clone(), all["ways"].as_array().unwrap().len()), (3, json!(["eno1"]), 2), "{all}");
    let one = lab.call(&lab.admin, "GET", "/networks/map/machines?on=net:lan", Value::Null).await.1;
    assert_eq!((one["total"].clone(), one["machines"][0]["cards"][0]["ips"].clone()), (json!(1), json!(["10.1.0.5"])), "{one}");
    assert_eq!(lab.call(&lab.admin, "GET", "/networks/map/machines?wrong=1", Value::Null).await.0, StatusCode::BAD_REQUEST);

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

/// All of it in one order: what is new, who moves, and what goes away once nobody is on it. The change of the networks waits to be kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_drawing_is_applied_whole_and_in_order() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.keep().await;
    for (id, card) in [(100, json!({ "mode": "named", "network": "lan" })), (101, json!({ "mode": "user" }))] {
        lab.create(id, json!([card])).await;
    }
    lab.until("the card is known", |v| v["ports"].as_array().unwrap().len() == 1).await;
    let cards = async |id: u32| lab.call(&lab.admin, "GET", &format!("/vms/{id}"), Value::Null).await.1["settings"]["networks"].clone();
    let (now, had, other) = (lab.networks().await, cards(100).await, cards(101).await);
    let mut intent = now["intent"].clone();
    intent["networks"] = json!([{ "name": "cams", "kind": { "vlan": { "vlan": 30, "interfaces": { "a": "eno2" } } }, "cidrs": ["10.3.0.0/24"] }, { "name": "inner", "kind": { "local": { "node": "a" } }, "cidrs": ["10.4.0.0/24"] }]);
    let to = |name: &str| json!([{ "slot": 0, "mode": "named", "network": name }]);
    let drawing = |guests: Value| json!({ "networks": { "revision": now["revision"], "intent": intent }, "guests": guests });
    let whole = drawing(json!([{ "id": 100, "had": had, "networks": to("cams") }, { "id": 101, "had": other, "networks": to("inner") }]));

    // Everything that is wrong is said before anything is touched, and at once.
    let wrong = drawing(json!([{ "id": 101, "had": had, "networks": to("inner") }]));
    let (status, v) = lab.call(&lab.admin, "POST", "/networks/drawing/check", wrong.clone()).await;
    let said = v["problems"].to_string();
    assert!(status == StatusCode::OK && said.contains("lan cannot go away: m100 is on it") && said.contains("Somebody changed the network cards of m101"), "{v}");
    let (status, v) = lab.call(&lab.admin, "POST", "/networks/drawing", wrong).await;
    assert!(status == StatusCode::CONFLICT && v["error"].as_str().unwrap().contains("m100 is on it"), "{v}");
    let (_, v) = lab.call(&lab.admin, "POST", "/networks/drawing/check", drawing(json!([{ "id": 100, "had": had, "networks": to("nowhere") }]))).await;
    assert!(v["problems"].to_string().contains("no network with that name"), "{v}");
    for bad in [json!({}), json!({ "guests": (0..65).map(|i| json!({ "id": 100 + i, "had": [], "networks": [] })).collect::<Vec<_>>() }), json!({ "guests": [{ "id": 100, "had": had, "networks": [] }, { "id": 100, "had": had, "networks": [] }] })] {
        assert_eq!(lab.call(&lab.admin, "POST", "/networks/drawing", bad).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(lab.networks().await["revision"], now["revision"]);

    let (_, v) = lab.call(&lab.admin, "POST", "/networks/drawing/check", whole.clone()).await;
    let steps: Vec<_> = v["steps"].as_array().unwrap().iter().map(|s| s["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(steps, ["Change the networks of this node", "Move m100 from lan to cams", "Move m101 from NAT to inner", "Delete lan"], "{v}");
    assert!(v["problems"] == json!([]) && v["networks"]["steps"].to_string().contains("oxb-cams"), "{v}");

    // Undone by whoever does not see the node any more: nothing else was tried.
    let start = async |body: Value| {
        let (status, v) = lab.call(&lab.admin, "POST", "/networks/drawing", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{v}");
    };
    let last = async || lab.call(&lab.admin, "GET", "/networks/drawing", Value::Null).await.1;
    let waits = async || {
        for _ in 0..400 {
            let v = last().await;
            if !v["confirm"].is_null() || v["ended"] == true {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("it neither ends nor waits: {}", last().await);
    };
    start(whole.clone()).await;
    assert_eq!(waits().await["steps"][0]["state"], "confirm");
    let (status, v) = lab.call(&lab.admin, "POST", "/networks/drawing", whole.clone()).await;
    assert!(status == StatusCode::CONFLICT && v["error"].as_str().unwrap().contains("Another drawing"), "{v}");
    lab.task("POST", "/networks/revert", Value::Null).await.unwrap();
    let v = async { loop { let v = last().await; if v["ended"] == true { return v; } tokio::time::sleep(Duration::from_millis(25)).await; } }.await;
    assert!(v["steps"][0]["state"] == "failed" && v["steps"][0]["note"].as_str().unwrap().contains("was undone") && v["steps"][1]["state"] == "waits", "{v}");
    assert_eq!((lab.networks().await["revision"].clone(), cards(100).await), (now["revision"].clone(), had.clone()));

    start(whole).await;
    for _ in 0..2 {
        let v = waits().await;
        assert_eq!(v["confirm"]["person"], false, "{v}");
        lab.task("POST", "/networks/confirm", json!({ "id": v["confirm"]["id"] })).await.unwrap();
        // Until it knows that it was kept.
        for _ in 0..200 {
            if last().await["confirm"] != v["confirm"] { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    let v = waits().await;
    assert!(v["ended"] == true && v["steps"].as_array().unwrap().iter().all(|s| s["state"] == "done"), "{v}");
    let names: Vec<_> = lab.networks().await["intent"]["networks"].as_array().unwrap().iter().map(|n| n["name"].clone()).collect();
    assert_eq!((names, cards(100).await[0]["network"].clone(), cards(101).await[0]["network"].clone()), (vec![json!("cams"), json!("inner")], json!("cams"), json!("inner")));

    // One entry of the log for the whole order, with all that it did.
    let log = lab.call(&lab.admin, "GET", "/audit?limit=200", Value::Null).await.1.to_string();
    assert!(log.contains("network.draw") && log.contains("Move m100 from lan to cams"), "{log}");
}

/// Each piece asks for its own permission, also when it comes with others.
#[tokio::test]
async fn whoever_may_do_only_a_part_draws_only_that_part() {
    let lab = Lab::new().await;
    lab.create_lan().await;
    lab.keep().await;
    for id in [100, 101] {
        lab.create(id, json!([{ "mode": "named", "network": "lan" }])).await;
    }
    let password = auth::random_hex(8).unwrap();
    assert_eq!(lab.call(&lab.admin, "POST", "/users", json!({ "name": "ana", "password": password, "access": { "role": "administrator", "vms": [100] } })).await.0, StatusCode::NO_CONTENT);
    let ana = lab.login("ana", &password).await;
    let had = lab.call(&lab.admin, "GET", "/vms/100", Value::Null).await.1["settings"]["networks"].clone();
    let now = lab.networks().await;
    let mine = json!({ "id": 100, "had": had, "networks": [] });
    let other = json!({ "id": 101, "had": had, "networks": [] });
    let networks = json!({ "revision": now["revision"], "intent": now["intent"] });
    for path in ["/networks/drawing", "/networks/drawing/check"] {
        let ask = async |body: Value| lab.call(&ana, "POST", path, body).await;
        // One that they do not see answers as one that is not there.
        for id in [101, 555] {
            let mut g = other.clone();
            g["id"] = json!(id);
            let (status, v) = ask(json!({ "guests": [mine, g] })).await;
            assert_eq!((status, v["error"].clone()), (StatusCode::NOT_FOUND, json!(format!("Machine {id} does not exist"))), "{path}");
        }
        assert_eq!(ask(json!({ "guests": [mine], "networks": networks })).await.0, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(ask(json!({ "guests": [mine], "between": [{ "do": "leave", "id": "x" }] })).await.0, StatusCode::FORBIDDEN, "{path}");
        let fixed = json!({ "id": 100, "had": had, "networks": [{ "slot": 0, "mode": "named", "network": "lan", "addresses": ["10.1.0.9"] }] });
        assert_eq!(ask(json!({ "guests": [fixed] })).await.0, StatusCode::FORBIDDEN, "{path}: only who has the whole node fixes addresses");
    }
    let (status, v) = lab.call(&ana, "POST", "/networks/drawing", json!({ "guests": [mine] })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{v}");
    for _ in 0..200 {
        if lab.call(&ana, "GET", "/networks/drawing", Value::Null).await.1["ended"] == true { break; }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(lab.call(&ana, "GET", "/networks/drawing", Value::Null).await.1["steps"][0]["state"], "done");
    assert_eq!(lab.call(&lab.admin, "GET", "/vms/100", Value::Null).await.1["settings"]["networks"], json!([]));

    // What the administrator does after is not told to who sees one machine.
    let (status, v) = lab.call(&lab.admin, "POST", "/networks/drawing", json!({ "guests": [other] })).await;
    assert!(status == StatusCode::ACCEPTED || status == StatusCode::CONFLICT, "{v}");
    if status == StatusCode::ACCEPTED {
        assert_eq!(lab.call(&ana, "GET", "/networks/drawing", Value::Null).await.1, Value::Null);
    }
}

/// What the network module was told to let in: each address of a device with its machines.
fn let_in(lab: &Lab) -> Vec<(String, Vec<u64>)> {
    let Ok(b) = std::fs::read(lab.data.join("net/door.json")) else { return vec![] };
    let v: Value = serde_json::from_slice(&b).unwrap();
    v["devices"].as_array().unwrap().iter().map(|d| (d["address"].as_str().unwrap().into(), d["machines"].as_array().unwrap().iter().map(|m| m.as_u64().unwrap()).collect())).collect()
}

async fn soon(what: &str, test: impl Fn() -> bool) {
    for _ in 0..300 {
        if test() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("did not happen: {what}");
}

/// Any 32 bytes are the key of somebody.
fn device_key(n: u8) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode([n; 32])
}

#[tokio::test]
async fn people_reach_their_machines_from_their_devices_until_they_may_not() {
    const PASSWORD: &str = "only for these tests";
    let lab = Lab::new().await;
    let user = async |name: &str, vms: Value| {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": "viewer", "vms": vms } });
        assert_eq!(lab.call(&lab.admin, "POST", "/users", body).await.0, StatusCode::NO_CONTENT);
        lab.login(name, PASSWORD).await
    };
    // Nobody is given a machine that does not exist.
    for id in [100, 101] {
        lab.create(id, json!([])).await;
    }
    let (ana, eva) = (user("ana", json!([100])).await, user("eva", json!([101])).await);
    let new = |name: &str, n: u8, password: &str| json!({ "name": name, "key": device_key(n), "proof": { "password": password } });
    let add = async |who: &str, name: &str, n: u8| lab.call(who, "POST", "/account/devices", new(name, n, PASSWORD)).await;
    assert_eq!(add(&ana, "phone", 1).await.0, StatusCode::CONFLICT, "it is off");
    assert!(!lab.data.join("net/door.json").exists(), "nothing is asked of the network until somebody turns it on");

    let settings = |on: bool, address: &str| json!({ "on": on, "address": address, "port": 14794, "range": "10.213.0.0/20" });
    assert_eq!(lab.call(&lab.admin, "PUT", "/vpn/settings", settings(true, "")).await.0, StatusCode::BAD_REQUEST);
    let shown = lab.call(&lab.admin, "GET", "/vpn", Value::Null).await.1["revision"].as_str().unwrap().to_string();
    assert_eq!(lab.call(&lab.admin, "PUT", "/vpn/settings?revision=0", settings(true, "vpn.example.com")).await.0, StatusCode::CONFLICT, "somebody else changed it");
    let (status, v) = lab.call(&lab.admin, "PUT", &format!("/vpn/settings?revision={shown}"), settings(true, "vpn.example.com")).await;
    assert_eq!((status, &v["waiting"]), (StatusCode::OK, &Value::Null), "{v}");
    let (status, v) = add(&ana, "phone", 1).await;
    assert!(status == StatusCode::CONFLICT && v["error"].as_str().unwrap().contains("open its network"), "{v}");

    let now = lab.networks().await;
    let mut intent = now["intent"].clone();
    intent["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.1.0.0/24"], "door": "10.1.0.250" }]);
    lab.task("PUT", "/networks", json!({ "revision": now["revision"], "intent": intent })).await.unwrap();
    if !lab.networks().await["pending"].is_null() {
        lab.keep().await;
    }
    for (id, ip) in [(100, "10.1.0.5"), (101, "10.1.0.6")] {
        let card = json!([{ "mode": "named", "network": "lan", "addresses": [ip] }]);
        lab.task("PUT", &format!("/vms/{id}"), json!({ "name": format!("m{id}"), "cores": 1, "memory_mib": 64, "networks": card })).await.unwrap();
    }
    lab.until("both cards are known", |v| v["ports"].as_array().is_some_and(|p| p.len() == 2)).await;

    assert_eq!(lab.call(&ana, "POST", "/account/devices", new("phone", 1, "wrong")).await.0, StatusCode::FORBIDDEN, "a session left open is not enough");
    let (status, d) = add(&ana, "phone", 1).await;
    assert_eq!(status, StatusCode::OK, "{d}");
    assert_eq!((&d["endpoint"], &d["networks"], &d["waiting"], &d["address"]), (&json!("vpn.example.com:14794"), &json!({ "lan": ["10.1.0.0/24"] }), &Value::Null, &json!("10.213.0.2")));
    assert_eq!(let_in(&lab), [("10.213.0.2".into(), vec![100])]);
    assert_eq!(add(&eva, "phone", 1).await.0, StatusCode::CONFLICT, "one key is of one person");
    let other = add(&eva, "laptop", 2).await.1;
    assert_eq!(let_in(&lab), [("10.213.0.2".into(), vec![100]), ("10.213.0.3".into(), vec![101])]);

    // Each one sees only what is theirs.
    let mine = lab.call(&ana, "GET", "/account/devices", Value::Null).await.1;
    assert_eq!((&mine["devices"][0]["name"], &mine["devices"][0]["in"], mine["devices"].as_array().unwrap().len(), mine["machines"].as_array().unwrap().len()), (&json!("phone"), &json!(true), 1, 1), "{mine}");
    assert_eq!((&mine["machines"][0]["name"], &mine["machines"][0]["ips"], &mine["days"]), (&json!("m100"), &json!(["10.1.0.5"]), &json!(30)));
    assert_eq!(lab.call(&ana, "GET", "/vpn", Value::Null).await.0, StatusCode::FORBIDDEN);
    assert_eq!(lab.call(&ana, "DELETE", &format!("/account/devices/{}", other["id"].as_str().unwrap()), Value::Null).await.0, StatusCode::NOT_FOUND);
    let all = lab.call(&lab.admin, "GET", "/vpn", Value::Null).await.1;
    assert_eq!((all["devices"].as_array().unwrap().len(), &all["places"][0]["network"]), (2, &json!("lan")), "{all}");
    assert_eq!(lab.call(&lab.admin, "PUT", "/vpn/settings", json!({ "on": true, "address": "vpn.example.com", "port": 14794, "range": "10.99.0.0/20" })).await.0, StatusCode::CONFLICT, "they have their addresses written");

    // Another access, and it is another list, without anybody asking.
    let give = |vms: Value, disabled: bool| json!({ "access": { "role": "viewer", "vms": vms }, "disabled": disabled });
    assert_eq!(lab.call(&lab.admin, "PUT", "/users/ana", give(json!([101]), false)).await.0, StatusCode::NO_CONTENT);
    soon("the other machine", || let_in(&lab)[0].1 == [101]).await;
    lab.task("DELETE", "/vms/101", Value::Null).await.unwrap();
    soon("no machine", || let_in(&lab).iter().all(|d| d.1.is_empty())).await;

    assert_eq!(lab.call(&lab.admin, "PUT", "/users/ana", give(json!([100]), true)).await.0, StatusCode::NO_CONTENT);
    soon("without the disabled one", || let_in(&lab).len() == 1).await;
    let url = format!("/vpn/eva/{}", other["id"].as_str().unwrap());
    let (status, v) = lab.call(&lab.admin, "DELETE", &url, Value::Null).await;
    assert_eq!((status, &v["waiting"]), (StatusCode::OK, &Value::Null), "{v}");
    assert!(let_in(&lab).is_empty(), "it is out when the answer comes");
    assert_eq!(lab.call(&lab.admin, "DELETE", &url, Value::Null).await.0, StatusCode::NOT_FOUND);

    // Enabled again, what they had does not come back. A new password ends the new one too.
    assert_eq!(lab.call(&lab.admin, "PUT", "/users/ana", give(json!([100]), false)).await.0, StatusCode::NO_CONTENT);
    let ana = lab.login("ana", PASSWORD).await;
    assert_eq!(lab.call(&ana, "GET", "/account/devices", Value::Null).await.1["devices"], json!([]));
    assert_eq!(add(&ana, "phone", 1).await.1["address"], "10.213.0.4", "not an address that somebody had a moment ago");
    assert_eq!(lab.call(&ana, "PUT", "/account/password", json!({ "current": PASSWORD, "new": "another one for the tests" })).await.0, StatusCode::NO_CONTENT);
    soon("nobody", || let_in(&lab).is_empty()).await;

    // Without the module, what could not be done is not said to be done.
    let body = json!({ "name": "phone", "key": device_key(3), "proof": { "password": "another one for the tests" } });
    let d = lab.call(&ana, "POST", "/account/devices", body).await.1;
    lab.module.abort();
    while !lab.module.is_finished() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, v) = lab.call(&ana, "DELETE", &format!("/account/devices/{}", d["id"].as_str().unwrap()), Value::Null).await;
    assert!(status == StatusCode::OK && v["waiting"].as_str().is_some_and(|w| w.contains("not running")), "{v}");
    let all = lab.call(&lab.admin, "GET", "/vpn", Value::Null).await.1;
    assert!(all["waiting"].is_string() && all["problem"].is_string(), "{all}");
}
