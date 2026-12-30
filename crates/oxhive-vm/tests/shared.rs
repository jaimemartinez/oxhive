//! Networks between nodes: several whole nodes in one process, each with the real network module
//! on a simulated machine. The traffic itself is tried in `spans_netns.rs` of oxhive-net.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, StatusCode, header},
};
use oxhive_net::{api as net_api, engine::Engine, host::Simulated, manage::Limits};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, networks::Net, nodes::Peer, qemu::Tools, tasks::Tasks};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tower::ServiceExt;

struct Node {
    app: Router,
    manager: Arc<Manager>,
    /// Module, ports, networks and the listener for the others.
    running: Vec<JoinHandle<()>>,
    data: PathBuf,
    admin: String,
    address: String,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.running.iter().for_each(JoinHandle::abort);
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Node {
    async fn new() -> Self {
        oxhive_vm::qemu::keep_stdio_private();
        let data = std::env::temp_dir().join(format!("oxhive-shared-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(data.join("net")).unwrap();
        let token_file = data.join("net/token");
        let token = net_api::load_token(&token_file).unwrap();
        let host: net_api::DynHost = Box::<Simulated>::default();
        let engine = Arc::new(Engine { host, dir: data.join("net"), node: "a".into() });
        let module = net_api::router(net_api::App { engine, token: token.into(), guard: Arc::new(|_| Ok(())), limits: Limits { owner: 990, ..Limits::default() }, front: std::path::Path::new("/nowhere").into() });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let module = tokio::spawn(async move { axum::serve(l, module).await.unwrap() });

        let (auth, password) = auth::Auth::load(&data).unwrap();
        let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        manager.use_net(Net::Tcp { addr, token_file });
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let app = api::router(api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) })
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
        let mut n = Self { app, manager, running: vec![module], data, admin: String::new(), address: "127.0.0.1:0".into() };
        n.listen(tasks).await;
        let r = Request::post("/api/login").header(api::CSRF_HEADER, "1").header("content-type", "application/json");
        let r = r.body(Body::from(json!({ "user": "admin", "password": password.unwrap() }).to_string())).unwrap();
        let res = n.app.clone().oneshot(r).await.unwrap();
        n.admin = res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().into();
        n
    }

    async fn listen(&mut self, tasks: Arc<Tasks>) {
        let l = tokio::net::TcpListener::bind(&self.address).await.unwrap();
        self.address = l.local_addr().unwrap().to_string();
        let m = self.manager.clone();
        self.running.push(tokio::spawn(async move { drop(m.serve_nodes(l, tasks).await) }));
        self.running.push(tokio::spawn(self.manager.clone().watch_ports()));
        self.running.push(tokio::spawn(self.manager.clone().watch_shared()));
    }

    /// Off for the others, though it can still be asked from here.
    fn cut(&mut self) {
        self.running.drain(1..).for_each(|t| t.abort());
    }

    async fn back(&mut self) {
        let tasks = Arc::new(Tasks::load(self.data.join("other-tasks.jsonl")));
        self.listen(tasks).await;
    }

    fn id(&self) -> &str {
        &self.manager.nodes.fingerprint
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let r = Request::builder().method(method).uri(format!("/api{path}")).header(api::CSRF_HEADER, "1").header("cookie", &self.admin).header("content-type", "application/json");
        let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
        let res = self.app.clone().oneshot(r.body(body).unwrap()).await.unwrap();
        let status = res.status();
        (status, serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null))
    }

    async fn task(&self, method: &str, path: &str, body: Value) -> Result<(), String> {
        let (status, body) = self.call(method, path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{path}: {body}");
        loop {
            let t = self.call("GET", &format!("/tasks/{}", body["task"]), Value::Null).await.1;
            match t["state"].as_str().unwrap() {
                "ok" => return Ok(()),
                "error" => return Err(t["message"].as_str().unwrap().into()),
                _ => tokio::time::sleep(Duration::from_millis(30)).await,
            }
        }
    }

    /// Everything about its first network.
    async fn net(&self) -> Value {
        self.call("GET", "/networks/shared", Value::Null).await.1["networks"][0].clone()
    }

    async fn until(&self, what: &str, test: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..600 {
            let n = self.net().await;
            if test(&n) {
                return n;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("did not happen: {what}: {}", self.net().await);
    }

    async fn machine(&self, id: u32, card: Value) {
        let mut network = json!({ "mode": "named", "network": "red" });
        network.as_object_mut().unwrap().extend(card.as_object().unwrap().clone());
        let settings = json!({ "name": format!("m{id}"), "cores": 1, "memory_mib": 64, "networks": [network] });
        self.task("POST", "/vms", json!({ "id": id, "settings": settings })).await.unwrap();
    }

    /// One that was made beside its original, and that nobody on its networks knows of until this.
    async fn connect(&self, id: u32) {
        let (status, v) = self.call("POST", &format!("/vms/{id}/connect"), Value::Null).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    }

    /// With the part of its version that `f` changes.
    async fn edit(&self, f: impl FnOnce(&mut Value)) -> Result<(), String> {
        let n = self.net().await;
        let d = &n["definition"];
        let members: Vec<_> = d["members"].as_array().unwrap().iter().map(|m| m["fingerprint"].clone()).collect();
        let mut change = json!({ "gateway": d["gateway"], "dns": d["dns"], "members": members, "groups": d["groups"], "rules": d["rules"] });
        f(&mut change);
        self.task("PUT", &format!("/networks/shared/{}", n["id"].as_str().unwrap()), json!({ "revision": n["revision"], "change": change })).await
    }

    /// Addresses of the cards that it says `of` has.
    async fn cards(&self, of: &Node) -> Vec<(String, String)> {
        let n = self.net().await;
        let m = n["members"].as_array().unwrap().iter().find(|m| m["fingerprint"] == of.id()).cloned().unwrap_or_default();
        m["cards"].as_array().into_iter().flatten().map(|c| (c["mac"].as_str().unwrap().into(), c["ips"][0].as_str().unwrap_or("").into())).collect()
    }
}

fn pair(all: &[&Node]) {
    for a in all {
        for (i, b) in all.iter().enumerate().filter(|(_, b)| b.id() != a.id()) {
            a.manager.nodes.pair(Peer { name: format!("n{i}"), fingerprint: b.id().into(), address: Some(b.address.clone()) }).unwrap();
        }
    }
}

fn accepted(n: &Value, count: usize) -> bool {
    n["members"].as_array().is_some_and(|m| m.iter().filter(|m| m["accepted"] == true).count() == count)
}

/// Two nodes with the network `red`, accepted by both.
async fn two() -> (Node, Node, String) {
    let (a, b) = tokio::join!(Node::new(), Node::new());
    pair(&[&a, &b]);
    a.task("POST", "/networks/shared", json!({ "name": "red", "cidr": "10.9.0.0/24", "members": [b.id()], "shares": 4 })).await.unwrap();
    let n = b.until("the invitation arrives", |n| n["accepted"] == false).await;
    let id = n["id"].as_str().unwrap().to_string();
    b.task("POST", &format!("/networks/shared/{id}/accept"), Value::Null).await.unwrap();
    for n in [&a, &b] {
        n.until("both accepted", |n| accepted(n, 2)).await;
    }
    (a, b, id)
}

#[tokio::test]
async fn nothing_is_shared_until_both_accept_and_no_address_is_given_twice() {
    let (a, b) = tokio::join!(Node::new(), Node::new());
    pair(&[&a, &b]);
    a.task("POST", "/networks/shared", json!({ "name": "red", "cidr": "10.9.0.0/24", "members": [b.id()], "shares": 4 })).await.unwrap();
    a.machine(100, json!({})).await;
    let n = b.until("the invitation arrives", |n| n["accepted"] == false).await;
    let id = n["id"].as_str().unwrap().to_string();
    assert_eq!(b.cards(&a).await, [], "its machines are not told before");
    assert_eq!(b.call("GET", "/networks", Value::Null).await.1["data"]["shared"], json!([]), "nor can it be chosen");
    b.task("POST", &format!("/networks/shared/{id}/accept"), Value::Null).await.unwrap();
    b.until("the card of the other one", |n| n["members"][0]["cards"][0]["ips"][0].is_string()).await;
    assert_eq!(b.call("GET", "/networks", Value::Null).await.1["data"]["shared"][0]["name"], "red");

    // The same number on both nodes, and yet another card and another address.
    b.machine(100, json!({})).await;
    a.until("the card of the other one", |n| n["members"][1]["cards"][0]["ips"][0].is_string()).await;
    let (mine, theirs) = (a.cards(&a).await, a.cards(&b).await);
    assert_eq!((mine.len(), theirs.len()), (1, 1));
    assert_ne!(mine[0].0, theirs[0].0);
    assert_eq!((mine[0].1.as_str(), theirs[0].1.as_str()), ("10.9.0.1", "10.9.0.64"));
    assert_eq!((b.cards(&a).await, b.cards(&b).await), (mine, theirs));

    // One chosen by hand cannot be of another node's part.
    a.machine(101, json!({ "addresses": ["10.9.0.70"] })).await;
    let e = a.task("POST", "/vms/101/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("part of another node"), "{e}");

    let e = a.task("DELETE", &format!("/networks/shared/{id}"), Value::Null).await.unwrap_err();
    assert!(e.contains("cards of m100"), "{e}");
    b.task("DELETE", "/vms/100", Value::Null).await.unwrap();
    b.task("DELETE", &format!("/networks/shared/{id}"), Value::Null).await.unwrap();
    a.until("the other one left", |n| accepted(n, 1)).await;

    // The key of the module never shows up.
    let key = std::fs::read(a.data.join("net/nodes.key")).unwrap();
    let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let all = a.call("GET", "/networks/shared", Value::Null).await.1.to_string() + &std::fs::read_to_string(a.data.join("shared-networks.json")).unwrap();
    assert!(key.len() == 64 && all.contains("\"key\"") && !all.contains(&key));
}

#[tokio::test]
async fn a_group_only_has_cards_that_some_node_has() {
    let (a, b, _) = two().await;
    a.machine(100, json!({})).await;
    b.machine(101, json!({})).await;
    a.until("the cards of both", |n| (0..2).all(|i| n["members"][i]["cards"][0]["ips"][0].is_string())).await;
    let (mine, theirs) = (a.cards(&a).await[0].0.clone(), a.cards(&b).await[0].0.clone());
    let group = |macs: &[&str]| json!([{ "name": "all", "macs": macs }]);
    let e = a.edit(|c| c["groups"] = group(&[&mine, "52:54:00:00:02:2b"])).await.unwrap_err();
    assert!(e.contains("Group all has 52:54:00:00:02:2b") && e.contains("make it first"), "{e}");
    a.edit(|c| c["groups"] = group(&[&mine, &theirs])).await.unwrap();
    // What is there already does not keep the rest from being changed.
    b.until("the group arrives", |n| n["definition"]["groups"][0]["name"] == "all").await;
    b.task("DELETE", "/vms/101", Value::Null).await.unwrap();
    b.edit(|c| c["dns"] = json!(["192.0.2.53"])).await.unwrap();
}

/// The groups go by the card, so one with the card of another would be let in wherever that one was.
#[tokio::test]
async fn a_machine_made_from_another_has_cards_that_nobody_had() {
    let (a, _b, _) = two().await;
    let card = async |id: u32| {
        for _ in 0..200 {
            let own = a.net().await["members"].as_array().unwrap().iter().find(|m| m["me"] == true).unwrap()["cards"].clone();
            let name = a.call("GET", &format!("/vms/{id}"), Value::Null).await.1["settings"]["name"].clone();
            if let Some(c) = own.as_array().unwrap().iter().find(|c| c["name"] == name) {
                return c["mac"].as_str().unwrap().to_string();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no card of {id}: {}", a.net().await);
    };
    a.machine(100, json!({})).await;
    let first = card(100).await;
    a.edit(|c| c["groups"] = json!([{ "name": "db", "macs": [first] }])).await.unwrap();
    a.task("POST", "/vms/100/clone", json!({ "id": 101, "name": "copy" })).await.unwrap();
    a.connect(101).await;
    let copy = card(101).await;
    assert!(copy != first && !copy.starts_with("52:54:00"), "it does not come from its number: {copy}");
    // The copy keeps nothing of the first one that would count again with its number.
    a.task("DELETE", "/vms/100", Value::Null).await.unwrap();
    a.task("POST", "/vms/101/clone", json!({ "id": 100, "name": "other" })).await.unwrap();
    a.connect(100).await;
    let again = card(100).await;
    assert!(again != first && again != copy, "{again}");
}

/// A card from before the network was between nodes comes from the number of its machine.
#[tokio::test]
async fn a_restored_machine_does_not_bring_the_groups_of_a_number() {
    let (a, b) = tokio::join!(Node::new(), Node::new());
    pair(&[&a, &b]);
    let settings = json!({ "name": "old", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "red" }] });
    a.task("POST", "/vms", json!({ "id": 100, "settings": settings, "disks": [{ "size_gib": 1 }] })).await.unwrap();
    a.task("POST", "/networks/shared", json!({ "name": "red", "cidr": "10.9.0.0/24", "members": [b.id()], "shares": 4 })).await.unwrap();
    a.until("its card", |n| n["members"][0]["cards"][0]["mac"].is_string()).await;
    let old = a.cards(&a).await[0].0.clone();
    assert_eq!(old, "52:54:00:00:00:64");
    a.edit(|c| c["groups"] = json!([{ "name": "db", "macs": [old] }])).await.unwrap();
    a.task("POST", "/vms/100/backups", Value::Null).await.unwrap();
    let backup = a.call("GET", "/backups", Value::Null).await.1["items"][0]["id"].as_str().unwrap().to_string();
    a.task("DELETE", "/vms/100", Value::Null).await.unwrap();
    a.until("the card is gone", |n| n["members"][0]["cards"] == json!([])).await;
    a.task("POST", &format!("/backups/{backup}/restore"), json!({})).await.unwrap();
    a.until("its card again", |n| n["members"][0]["cards"][0]["mac"].is_string()).await;
    assert_ne!(a.cards(&a).await[0].0, old);
}

#[tokio::test]
async fn no_node_knows_of_one_restored_beside_its_original_until_it_is_connected() {
    let (a, b, _) = two().await;
    let settings = json!({ "name": "db", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "red" }] });
    a.task("POST", "/vms", json!({ "id": 100, "settings": settings, "disks": [{ "size_gib": 1 }] })).await.unwrap();
    b.until("the card of the original", |n| n["members"][0]["cards"][0]["ips"][0].is_string()).await;
    let original = a.cards(&a).await;
    let first = original[0].0.clone();
    a.edit(|c| c["groups"] = json!([{ "name": "db", "macs": [first] }])).await.unwrap();
    a.task("POST", "/vms/100/backups", Value::Null).await.unwrap();
    let backup = a.call("GET", "/backups", Value::Null).await.1["items"][0]["id"].as_str().unwrap().to_string();
    // With its own address and with the one of the original.
    for (id, new) in [(101, true), (102, false)] {
        a.task("POST", &format!("/backups/{backup}/restore"), json!({ "id": id, "new_address": new })).await.unwrap();
    }
    a.manager.ports_told().await.unwrap();
    // Longer than what a change takes to get to the other one.
    for _ in 0..60 {
        assert_eq!((a.cards(&a).await, b.cards(&a).await), (original.clone(), original.clone()));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mac = a.call("GET", "/vms/101", Value::Null).await.1["macs"][0].as_str().unwrap().to_string();
    assert_ne!(mac, first);
    let both = json!([{ "name": "db", "macs": [first, mac] }]);
    for n in [&a, &b] {
        let e = n.edit(|c| c["groups"] = both.clone()).await.unwrap_err();
        assert!(e.contains(&format!("Group db has {mac}")), "{e}");
    }

    a.connect(101).await;
    let n = b.until("the card of the restored one", |n| n["members"][0]["cards"].as_array().unwrap().len() == 2).await;
    assert_eq!(n["definition"]["groups"][0]["macs"], json!([first]), "nobody has accepted it");
    assert!(b.cards(&a).await.iter().any(|c| c.0 == mac));
    a.edit(|c| c["groups"] = both.clone()).await.unwrap();
    b.until("it is in the group", |n| n["definition"]["groups"][0]["macs"].as_array().unwrap().len() == 2).await;
}

/// It takes a minute, because a machine that is on its way may be on neither side for a moment.
#[tokio::test]
async fn the_cards_of_a_deleted_machine_leave_the_groups_also_after_being_away() {
    let (a, mut b, _) = two().await;
    a.machine(100, json!({})).await;
    b.machine(101, json!({})).await;
    a.until("the cards of both", |n| (0..2).all(|i| n["members"][i]["cards"][0]["ips"][0].is_string())).await;
    let (stays, goes) = (a.cards(&a).await[0].0.clone(), a.cards(&b).await[0].0.clone());
    a.edit(|c| c["groups"] = json!([{ "name": "db", "macs": [stays, goes] }])).await.unwrap();
    b.until("the group arrives", |n| n["definition"]["groups"][0]["name"] == "db").await;
    b.cut();
    b.task("DELETE", "/vms/101", Value::Null).await.unwrap();
    b.back().await;
    let since = std::time::Instant::now();
    for n in [&a, &b] {
        while n.net().await["definition"]["groups"][0]["macs"] != json!([stays]) {
            assert!(since.elapsed() < Duration::from_secs(150), "it is still there: {}", n.net().await);
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    assert!(since.elapsed() > Duration::from_secs(50), "it did not wait");
    // The one of the two that did it wrote it down.
    let mut said = vec![];
    for n in [&a, &b] {
        let v = n.call("GET", "/audit?action=network.share_left_groups", Value::Null).await.1;
        said.extend(v["items"].as_array().unwrap().iter().map(|e| e["text"].as_str().unwrap().to_string()));
    }
    assert_eq!(said, [format!("Oxhive took these cards out of the groups of the network between nodes red, because no machine has them any more: {goes}. The groups: db")]);
}

#[tokio::test]
async fn names_are_the_same_on_every_node_and_other_changes_leave_them() {
    let (a, b, _) = two().await;
    a.machine(100, json!({})).await;
    b.machine(101, json!({})).await;
    assert!(a.edit(|c| (c["names"], c["dns"]) = (json!(true), json!(["10.9.0.9"]))).await.unwrap_err().contains("cannot reach 10.9.0.9"));
    a.edit(|c| c["names"] = json!(true)).await.unwrap();
    b.until("names arrive", |n| n["definition"]["names"] == true).await;
    // Of this node, as its module understood them.
    for (n, name) in [(&a, "m100.red.internal"), (&b, "m101.red.internal")] {
        for i in 0.. {
            let ports = n.call("GET", "/networks", Value::Null).await.1["data"]["ports"].clone();
            if ports[0]["name"] == name {
                break;
            }
            assert!(i < 200, "{ports}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    b.edit(|c| c["dns"] = json!(["192.0.2.53"])).await.unwrap();
    let n = a.until("the change arrives", |n| n["definition"]["dns"][0] == "192.0.2.53").await;
    assert_eq!(n["definition"]["names"], true);
    // It is written down a moment before it is in place, and until then the problems are the steps that are left.
    let n = a.until("it is in place", |n| n["problems"] == json!([])).await;
    assert_eq!((&n["definition"]["names"], &n["definition"]["dns"]), (&json!(true), &json!(["192.0.2.53"])));
}

#[tokio::test]
async fn whoever_was_away_catches_up_and_a_conflict_waits_for_a_person() {
    let (mut a, mut b, id) = two().await;
    a.machine(100, json!({})).await;
    b.until("the card", |n| n["members"][0]["cards"][0]["ips"][0].is_string()).await;
    let card = b.cards(&a).await;

    // Alone, each one goes on, and with addresses that the other does not give.
    b.cut();
    a.edit(|c| c["dns"] = json!(["10.9.0.9"])).await.unwrap();
    a.edit(|c| c["gateway"] = json!("10.9.0.9")).await.unwrap();
    a.machine(101, json!({})).await;
    b.back().await;
    let n = b.until("it catches up", |n| n["definition"]["version"] == 3).await;
    assert_eq!((&n["definition"]["gateway"], n["conflicts"].as_array().unwrap().len()), (&json!("10.9.0.9"), 0));
    b.until("the new card", |n| n["members"][0]["cards"].as_array().unwrap().len() == 2).await;
    assert!(b.cards(&a).await.contains(&card[0]), "nobody changes address");

    // Both change it without hearing each other.
    a.cut();
    b.cut();
    a.edit(|c| c["dns"] = json!(["10.9.0.10"])).await.unwrap();
    b.edit(|c| c["dns"] = json!(["10.9.0.11"])).await.unwrap();
    a.back().await;
    b.back().await;
    for (n, dns) in [(&a, "10.9.0.10"), (&b, "10.9.0.11")] {
        let v = n.until("the conflict is seen", |n| n["conflicts"].as_array().unwrap().len() == 1).await;
        assert_eq!(v["definition"]["dns"], json!([dns]), "each one stays with its own");
        assert!(n.edit(|_| ()).await.unwrap_err().contains("two versions"));
    }
    let n = a.net().await;
    let choice = json!({ "revision": n["revision"], "node": b.id(), "ours": false });
    a.task("POST", &format!("/networks/shared/{id}/resolve"), choice.clone()).await.unwrap();
    for n in [&a, &b] {
        let v = n.until("it is settled", |n| n["definition"]["version"] == 5 && n["conflicts"] == json!([])).await;
        assert_eq!(v["definition"]["dns"], json!(["10.9.0.11"]));
    }
    assert!(a.task("POST", &format!("/networks/shared/{id}/resolve"), choice).await.unwrap_err().contains("in the meantime"));
}

#[tokio::test]
async fn a_node_that_is_taken_out_knows_it_and_others_cannot_put_themselves_in() {
    let (a, b, _) = two().await;
    let c = Node::new().await;
    pair(&[&a, &b, &c]);
    assert!(a.edit(|e| e["members"] = json!([b.id()])).await.unwrap_err().contains("leave it instead"));
    assert!(a.edit(|e| e["members"].as_array_mut().unwrap().push(json!("0".repeat(64)))).await.is_err(), "not paired");
    a.edit(|e| e["members"].as_array_mut().unwrap().push(json!(c.id()))).await.unwrap();
    let n = c.until("the invitation arrives", |n| n["accepted"] == false).await;
    assert_eq!(n["definition"]["members"][2]["share"], 2);
    b.until("the third one", |n| n["members"].as_array().unwrap().len() == 3).await;
    // Withdrawn before it was accepted.
    a.edit(|e| drop(e["members"].as_array_mut().unwrap().pop())).await.unwrap();
    c.until("the invitation goes away", Value::is_null).await;

    b.machine(100, json!({})).await;
    a.until("the card", |n| n["members"][1]["cards"][0]["ips"][0].is_string()).await;
    a.edit(|e| e["members"] = json!([a.id()])).await.unwrap();
    let n = b.until("it knows", |n| n["member"] == false).await;
    assert_eq!(n["accepted"], true, "its machines go on among themselves");
    assert_eq!(a.net().await["members"].as_array().unwrap().len(), 1);
    b.machine(101, json!({})).await;
    let e = b.task("POST", "/vms/101/power/start", Value::Null).await.unwrap_err();
    assert!(e.contains("no longer in the network"), "{e}");
}

#[tokio::test]
async fn a_name_that_is_taken_or_a_node_without_the_module_change_nothing() {
    let (a, b, id) = two().await;
    let new = |name: &str, cidr: &str| json!({ "name": name, "cidr": cidr, "members": [b.id()] });
    assert!(a.task("POST", "/networks/shared", new("red", "10.8.0.0/24")).await.unwrap_err().contains("already has a network"));
    assert!(a.task("POST", "/networks/shared", new("blue", "10.8.0.1/24")).await.unwrap_err().contains("not a range"));
    a.running[0].abort();
    while !a.running[0].is_finished() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(a.task("POST", "/networks/shared", new("blue", "10.8.0.0/24")).await.is_err());
    let v = a.call("GET", "/networks/shared", Value::Null).await.1;
    assert_eq!((v["networks"].as_array().unwrap().len(), v["networks"][0]["id"].as_str()), (1, Some(id.as_str())));
    assert!(v["fault"].is_string());
}

/// Its interface does not exist on a simulated machine, so QEMU does not get to run: what counts is
/// who has its card from the moment before.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_protected_machine_takes_its_card_along_without_waiting() {
    let (mut a, b, _) = two().await;
    let c = Node::new().await;
    pair(&[&a, &b, &c]);
    a.edit(|e| e["members"].as_array_mut().unwrap().push(json!(c.id()))).await.unwrap();
    let n = c.until("the invitation arrives", |n| n["accepted"] == false).await;
    c.task("POST", &format!("/networks/shared/{}/accept", n["id"].as_str().unwrap()), Value::Null).await.unwrap();
    for n in [&a, &b, &c] {
        n.until("all accepted", |n| accepted(n, 3)).await;
    }
    let folder = a.data.with_extension("shared");
    std::fs::create_dir(&folder).unwrap();
    for n in [&a, &b] {
        n.manager.add_location("nas", folder.to_str().unwrap()).await.unwrap();
    }
    let settings = json!({ "name": "web", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "red" }] });
    a.task("POST", "/vms", json!({ "id": 100, "settings": settings, "disks": [{ "size_gib": 1, "location": "nas" }] })).await.unwrap();
    let id = a.manager.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
    let soon = || oxhive_vm::guard::now() + 60_000;
    // What `a` said of its card, as the other two heard it.
    let epoch = async |n: &Node| {
        let v = n.net().await;
        let of = v["members"].as_array().unwrap().iter().find(|m| m["fingerprint"] == *a.id()).unwrap().clone();
        (of["cards"][0]["mac"].is_string(), of["cards"][0]["epoch"].as_u64())
    };
    for n in [&b, &c] {
        n.until("it knows the card", |v| v["members"].as_array().unwrap().iter().any(|m| m["cards"][0]["mac"].is_string())).await;
        assert_eq!(epoch(n).await, (true, None));
    }
    // Whoever fails right after being told that it is protected does not leave the others in doubt.
    a.manager.ha_extend(100, None, 5, soon()).await.unwrap();
    for n in [&b, &c] {
        assert_eq!(epoch(n).await, (true, Some(5)));
    }
    // What the module of `c` was told: whose card it is.
    let name = |n: &Node| c.manager.nodes.peer(n.id()).unwrap().name;
    let (first, second) = (name(&a), name(&b));
    let applied = c.data.join("net/applied.json");
    let owner = || {
        let v: Value = serde_json::from_slice(&std::fs::read(&applied).unwrap()).unwrap();
        let of = |n: &str| find(&v, &|o| o["name"] == *n && o["cards"].as_array().is_some_and(|l| !l.is_empty()));
        (of(&first), of(&second), v.to_string())
    };
    let wait = async |what: &str, f: &dyn Fn() -> bool| {
        let since = std::time::Instant::now();
        while !f() {
            assert!(since.elapsed() < Duration::from_secs(20), "did not happen: {what}: {}", owner().2);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        since.elapsed()
    };
    wait("it is of a", &|| owner().0 && !owner().1).await;
    let can = async || b.manager.ha_can_start(100, &id).await;
    for _ in 0..100 {
        if can().await["yes"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(can().await["yes"], true, "{}", can().await);

    a.cut();
    let e = b.manager.ha_start(100, &id, 6, soon()).await.unwrap_err().message;
    assert!(!e.contains("same card") && e.contains("QEMU"), "{e}");
    let took = wait("it is of b", &|| owner().1 && !owner().0).await;
    println!("the card changed node in {took:?}");
    let before = c.cards(&a).await;
    assert_eq!(c.cards(&b).await, before, "with the same address");
    // The first one wakes up, and says that it is still its own.
    a.back().await;
    a.until("it hears the others", |n| n["members"][1]["cards"][0]["ips"][0].is_string()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(owner().1 && !owner().0);
    let _ = std::fs::remove_dir_all(&folder);
}

#[cfg(target_os = "linux")]
fn find(v: &Value, f: &dyn Fn(&Value) -> bool) -> bool {
    match v {
        Value::Object(o) => f(v) || o.values().any(|v| find(v, f)),
        Value::Array(l) => l.iter().any(|v| find(v, f)),
        _ => false,
    }
}
