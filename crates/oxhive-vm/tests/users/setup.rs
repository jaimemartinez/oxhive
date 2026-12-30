//! How the node should be: who may change it, and what is remembered.

use super::*;
#[path = "../common/keeper.rs"]
mod keeper;
use keeper::Keeper;

async fn with_keeper() -> (Server, Keeper) {
    let s = Server::new().await;
    let k = Keeper::start(&s.data.join("k.sock"));
    s.manager.use_keeper(s.data.join("k.sock"));
    (s, k)
}

fn change(proof: Value) -> Option<Value> {
    Some(json!({ "thing": "ssh", "points": ["ssh.password"], "sum": "abc", "proof": proof }))
}

#[tokio::test]
async fn it_takes_the_browser_and_the_second_factor() {
    let (s, k) = with_keeper().await;
    let (_, made) = s.token(&s.admin, &s.admin_password, "script", "administrator", json!(null)).await;
    let token = made["token"].as_str().unwrap();
    assert_eq!(s.get(token, "/setup").await["state"], "ok");
    assert_eq!(s.status(token, "POST", "/setup/make", change(json!({}))).await, 403, "not with a token");
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({}))).await, 200, "there is no second factor");

    let (_, started) = s.call(&s.admin, "POST", "/account/totp", Some(json!({ "password": s.admin_password }))).await;
    let secret = started["secret"].as_str().unwrap();
    let (_, on) = s.call(&s.admin, "PUT", "/account/totp", Some(json!({ "code": totp::code(secret, totp::step(now())).unwrap() }))).await;
    let code = on["recovery"][0].as_str().unwrap();
    for wrong in [json!({}), json!({ "code": "000000" }), json!({ "password": s.admin_password })] {
        assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(wrong.clone())).await, 403, "{wrong}");
        assert_eq!(s.status(&s.admin, "POST", "/setup/back", Some(json!({ "thing": "ssh", "sum": "abc", "proof": wrong }))).await, 403);
    }
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({ "code": code }))).await, 200);
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({ "code": code }))).await, 403, "it was spent");
    // To confirm, being able to come back is the proof.
    assert_eq!(s.status(&s.admin, "POST", "/setup/confirm", Some(json!({ "id": "1" }))).await, 204);
    assert_eq!(k.did(), [("make".into(), "admin".into()), ("make".into(), "admin".into()), ("confirm".into(), "admin".to_string())]);
    assert_eq!(s.status(&s.admin, "POST", "/setup/show", Some(json!({ "thing": "../etc", "points": [] }))).await, 400);
}

/// The service of the mirror, made up: it remembers what it was asked.
fn mirror(at: &std::path::Path) -> std::sync::Arc<std::sync::Mutex<Vec<Value>>> {
    use std::io::{BufRead, BufReader, Write};
    let (l, asked) = (std::os::unix::net::UnixListener::bind(at).unwrap(), std::sync::Arc::new(std::sync::Mutex::new(vec![])));
    let kept = asked.clone();
    std::thread::spawn(move || {
        for s in l.incoming().map_while(Result::ok) {
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            let q: Value = serde_json::from_str(&line).unwrap();
            let answer = match q["op"].as_str().unwrap() {
                "state" => json!({ "Ok": { "halves": [] } }),
                "out" => json!({ "Err": { "why": "refused", "message": "it is the only drive that has everything" } }),
                _ => json!({ "Ok": null }),
            };
            kept.lock().unwrap().push(q);
            let _ = (&s).write_all(answer.to_string().as_bytes());
        }
    });
    asked
}

#[tokio::test]
async fn a_drive_of_the_system_is_changed_by_an_administrator_at_the_browser() {
    let s = Server::new().await;
    s.manager.use_mirror(s.data.join("none.sock"));
    assert_ne!(s.get(&s.admin, "/drives/mirror").await["state"], "ok");
    let asked = mirror(&s.data.join("m.sock"));
    s.manager.use_mirror(s.data.join("m.sock"));
    assert_eq!(s.get(&s.admin, "/drives/mirror").await["state"], "ok");
    let new = |proof: Value| Some(json!({ "id": "C3", "seal": "abc", "words": "00C3", "proof": proof }));
    let (_, made) = s.token(&s.admin, &s.admin_password, "script", "administrator", json!(null)).await;
    for (path, body) in [("put", new(json!({}))), ("out", Some(json!({ "id": "A1" }))), ("even", Some(json!({})))] {
        assert_eq!(s.status(made["token"].as_str().unwrap(), "POST", &format!("/drives/mirror/{path}"), body).await, 403, "{path}: not with a token");
    }
    assert_eq!(s.status(&s.admin, "POST", "/drives/mirror/put", Some(json!({ "id": "C3", "seal": "abc", "device": "/dev/sda" }))).await, 422);
    assert!(asked.lock().unwrap().iter().all(|q| q["op"] == "state"));
    assert_eq!(s.status(&s.admin, "POST", "/drives/mirror/put", new(json!({}))).await, 204);
    assert_eq!(*asked.lock().unwrap().last().unwrap(), json!({ "op": "put", "id": "C3", "seal": "abc", "words": "00C3", "old": null }));
    let (status, said) = s.call(&s.admin, "POST", "/drives/mirror/out", Some(json!({ "id": "A1" }))).await;
    assert_eq!((status.as_u16(), said["error"].as_str().unwrap()), (409, "It is the only drive that has everything"));

    let (_, started) = s.call(&s.admin, "POST", "/account/totp", Some(json!({ "password": s.admin_password }))).await;
    let (_, on) = s.call(&s.admin, "PUT", "/account/totp", Some(json!({ "code": totp::code(started["secret"].as_str().unwrap(), totp::step(now())).unwrap() }))).await;
    let n = asked.lock().unwrap().len();
    assert_eq!(s.status(&s.admin, "POST", "/drives/mirror/put", new(json!({}))).await, 403);
    assert_eq!(asked.lock().unwrap().len(), n, "the service is not even asked");
    assert_eq!(s.status(&s.admin, "POST", "/drives/mirror/put", new(json!({ "code": on["recovery"][0] }))).await, 204);
}

#[tokio::test]
async fn the_node_is_switched_off_by_an_administrator_at_the_browser() {
    let (s, k) = with_keeper().await;
    let off = |more: Value| { let mut v = json!({ "how": "off" }); v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); Some(v) };
    let (_, made) = s.token(&s.admin, &s.admin_password, "script", "administrator", json!(null)).await;
    assert_eq!(s.status(made["token"].as_str().unwrap(), "POST", "/setup/power", off(json!({}))).await, 403, "not with a token");
    assert_eq!(s.status(&s.admin, "POST", "/setup/power", Some(json!({ "how": "reboot; rm" }))).await, 400);
    let seen = s.get(&s.admin, "/setup/power").await;
    assert_eq!((&seen["machines"], &seen["tasks"], &seen["cluster"]), (&json!([]), &json!([]), &Value::Null));
    assert!(k.did().is_empty());
    assert_eq!(s.status(&s.admin, "POST", "/setup/power", off(json!({}))).await, 204);
    assert_eq!(k.did(), [("power".into(), "admin".to_string())]);
    assert_eq!(k.asked.lock().unwrap().last().unwrap()["how"], "off");
}

/// What comes off is turned on by whoever administers the whole node, at the browser, and nothing else can be named.
#[tokio::test]
async fn networks_and_containers_are_turned_on_by_an_administrator_at_the_browser() {
    let (s, k) = with_keeper().await;
    *k.parts.lock().unwrap() = json!([{ "part": "networks", "enabled": false, "active": false, "missing": ["nftables"], "used": [] }, { "part": "containers", "enabled": true, "active": true, "missing": [], "used": ["container web"] }]);
    let to = |part: &str, to: &str| Some(json!({ "part": part, "to": to }));
    let (_, made) = s.token(&s.admin, &s.admin_password, "script", "administrator", json!(null)).await;
    assert_eq!(s.status(made["token"].as_str().unwrap(), "POST", "/setup/parts", to("networks", "on")).await, 403, "not with a token");
    for role in ["operator", "viewer"] {
        let who = s.user(role, role, json!(null)).await;
        assert_eq!((s.status(&who, "GET", "/setup/parts", None).await, s.status(&who, "POST", "/setup/parts", to("networks", "on")).await), (403, 403), "{role}");
    }
    let some = s.user("some", "administrator", json!([100])).await;
    assert_eq!(s.status(&some, "POST", "/setup/parts", to("networks", "on")).await, 403, "of one machine, not of the node");
    // With all that can be given in a role of one's own, it is still not given.
    let all: Vec<_> = oxhive_vm::access::CATALOGUE.iter().map(|x| json!(x.permission)).collect();
    s.user("near", "viewer", json!([])).await;
    assert_eq!(s.status(&s.admin, "PUT", "/access/roles/god", Some(json!({ "permissions": all }))).await, 204);
    assert_eq!(s.status(&s.admin, "PUT", "/access/people/near", Some(json!({ "grants": [{ "role": "god", "on": { "kind": "all" } }] }))).await, 204);
    let near = s.login("near", PASSWORD).await;
    assert_eq!(s.status(&near, "POST", "/setup/parts", to("networks", "on")).await, 403);
    for bad in ["ssh", "oxhive-net", "oxhive-net.service", "Networks", "networks ssh", "../networks", "", "--now"] {
        assert_eq!(s.status(&s.admin, "POST", "/setup/parts", to(bad, "on")).await, 400, "{bad}");
    }
    assert_eq!(s.status(&s.admin, "POST", "/setup/parts", to("networks", "restart")).await, 400);
    assert_eq!(s.status(&s.admin, "POST", "/setup/parts", Some(json!({ "part": "networks", "to": "on", "unit": "ssh.service" }))).await, 422);
    assert!(k.did().is_empty());

    let v = s.get(&s.admin, "/setup/parts").await;
    assert_eq!((&v[0]["part"], &v[0]["on"], &v[0]["missing"], &v[1]["starts"], &v[1]["used"]), (&json!("networks"), &json!(false), &json!(["nftables"]), &json!(true), &json!(["container web"])));
    assert_eq!(s.status(&s.admin, "POST", "/setup/parts", to("networks", "on")).await, 200);
    assert_eq!(s.status(&s.admin, "POST", "/setup/parts", to("containers", "off")).await, 200);
    assert_eq!(k.did(), [("turn".into(), "admin".into()), ("turn".into(), "admin".to_string())]);
    let asked = k.asked.lock().unwrap().last().unwrap().clone();
    assert_eq!(asked, json!({ "op": "turn", "part": "containers", "on": false, "by": "admin" }));
    let log = s.get(&s.admin, "/audit").await.to_string();
    assert!(log.contains("node.part"), "{log}");

    // The keeper does not know the machines that are off.
    let settings = json!({ "name": "web", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "lan" }] });
    s.done(&s.admin, "POST", "/vms", Some(json!({ "id": 102, "settings": settings, "disks": [] }))).await;
    let (status, said) = s.call(&s.admin, "POST", "/setup/parts", to("networks", "off")).await;
    assert!(status == 409 && said.to_string().contains("machine web"), "{status} {said}");
    assert_eq!(s.get(&s.admin, "/setup/parts").await[0]["used"], json!(["machine web"]));
    assert_eq!(k.did().len(), 2, "nothing was asked");
}

/// A page that came another way proves nothing about the way that changed.
#[tokio::test]
async fn the_way_to_the_node_is_confirmed_through_itself() {
    let (s, k) = with_keeper().await;
    let ask = |cards: Value| Some(json!({ "thing": "way", "points": ["way.cards"], "cards": cards }));
    assert_eq!(s.status(&s.admin, "POST", "/setup/show", ask(json!({ "card": "eno1", "with": "eno2" }))).await, 200);
    assert_eq!(k.asked.lock().unwrap().last().unwrap()["cards"], json!({ "card": "eno1", "with": "eno2" }));
    assert_eq!(s.status(&s.admin, "POST", "/setup/show", ask(json!({ "card": "eno1", "with": "eno2", "mode": "x" }))).await, 422);
    assert_eq!(s.status(&s.admin, "POST", "/setup/show", ask(json!({ "card": "eno1", "with": "eno2", "mode": "lacp" }))).await, 200);
    assert_eq!(k.asked.lock().unwrap().last().unwrap()["cards"], json!({ "card": "eno1", "with": "eno2", "mode": "lacp" }));
    let waits = |through: Value| json!({ "id": "7", "thing": "way", "points": ["way.cards"], "seconds": 100, "by": "admin", "through": through });
    *k.pending.lock().unwrap() = waits(json!(["192.0.2.10"]));
    let (status, said) = s.call(&s.admin, "POST", "/setup/confirm", Some(json!({ "id": "7" }))).await;
    assert!(status == 409 && said.to_string().contains("192.0.2.10"), "{status} {said}");
    assert!(k.did().is_empty());
    *k.pending.lock().unwrap() = waits(json!([]));
    assert_eq!(s.status(&s.admin, "POST", "/setup/confirm", Some(json!({ "id": "7" }))).await, 204);
}

/// The cluster and its high availability, made up, with what each one says.
async fn made_up(s: &Server, which: &str, path: &'static str, says: &Arc<std::sync::Mutex<Value>>) {
    let writes = says.clone();
    let (l, says, dir) = (tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(), says.clone(), s.data.join(which));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("api.token"), "secret").unwrap();
    std::fs::write(dir.join("api.addr"), l.local_addr().unwrap().to_string()).unwrap();
    let decides = async move || if writes.lock().unwrap()["cut"] == true { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::OK };
    let app = Router::new().route(path, axum::routing::get(async move || axum::Json(says.lock().unwrap().clone()))).route("/v1/records/way-check", axum::routing::put(decides));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
}

/// A node that is alone for 17 seconds loses its protected machines, so nobody finds it out afterwards.
#[tokio::test]
async fn the_way_does_not_change_without_knowing_what_the_cluster_would_do() {
    let (s, k) = with_keeper().await;
    let node = |id: u64, name: &str| json!({ "id": id, "name": name, "voter": true, "alive": true });
    let nodes = json!([node(1, "one"), node(2, "two"), node(3, "three")]);
    let machine = |id: u64, name: &str| json!({ "id": id, "name": name, "target": 1, "wanted": "running", "leaving": false, "could_start_on": ["two"] });
    let cluster = Arc::new(std::sync::Mutex::new(json!({ "id": 1, "quorum": true, "nodes": nodes, "records": { "ha-vm-100": {} } })));
    let ha = Arc::new(std::sync::Mutex::new(json!({ "node": 1, "nodes": nodes, "machines": [machine(100, "web"), machine(101, "db")] })));
    let body = |more: Value| {
        let mut b = json!({ "thing": "way", "points": ["way.cards"], "cards": { "card": "eno1", "with": "eno2" } });
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Some(b)
    };
    let show = async || { let (status, v) = s.call(&s.admin, "POST", "/setup/show", body(json!({}))).await; assert_eq!(status, 200, "{v}"); v };
    let make = async |accept: Value| s.call(&s.admin, "POST", "/setup/make", body(json!({ "sum": "abc", "accept": accept }))).await;
    let back = async |accept: Value| s.call(&s.admin, "POST", "/setup/back", Some(json!({ "thing": "way", "sum": "abc", "accept": accept }))).await;

    let v = show().await;
    assert!(v["cluster"].is_null() && v["wait"] == 20 && v["sum"] == "abc", "there is no cluster: {v}");
    made_up(&s, "cluster", "/v1/state", &cluster).await;
    made_up(&s, "ha", "/v1/ha", &ha).await;

    let v = show().await["cluster"].clone();
    assert!(v["notes"][0].as_str().unwrap().contains("web and db would be started on another node"), "{v}");
    assert!(v["notes"].to_string().contains("This node has 2 protected machines. If the network takes more than 5 seconds"), "{v}");
    assert_eq!((&v["refused"], &v["accept"], &v["machines"]), (&Value::Null, &json!("100,101"), &json!(["web", "db"])));
    for no in [Value::Null, json!(""), json!("100")] {
        let (status, said) = make(no).await;
        assert!(status == 409 && said.to_string().contains("web and db would be started"), "{status} {said}");
    }
    assert_eq!(back(Value::Null).await.0, 409, "to put it back is another change of the way");
    assert!(k.did().is_empty(), "the node was not touched");
    // The only card loses its light: what the switch took when the group was made says whether it fits in what they wait.
    for (quiet, why) in [(json!(9), "took 9 seconds"), (Value::Null, "was not measured")] {
        *k.dark.lock().unwrap() = json!({ "quiet": quiet });
        let (_, v) = s.call(&s.admin, "POST", "/setup/back/show", Some(json!({ "thing": "way" }))).await;
        assert!(v["cluster"]["refused"].as_str().is_some_and(|e| e.contains(why) && e.contains("web and db")) && v["cluster"]["accept"].is_null(), "{v}");
        let (status, said) = back(json!("100,101")).await;
        assert!(status == 409 && said.to_string().contains(why) && k.did().is_empty(), "{status} {said}");
    }
    *k.dark.lock().unwrap() = json!({ "quiet": 8 });
    assert_eq!(back(json!("100,101")).await.0, 200);
    *k.dark.lock().unwrap() = Value::Null;
    // Both at once: the kernel and the switch need longer to agree.
    let (_, v) = s.call(&s.admin, "POST", "/setup/show", body(json!({ "cards": { "card": "eno1", "with": "eno2", "mode": "lacp" } }))).await;
    assert!(v["wait"] == 8 && v["cluster"]["refused"].is_null() && v["cluster"]["notes"].to_string().contains("more than 8 seconds"), "{v}");
    let done = k.did().len();
    // Another one is protected since it was accepted.
    ha.lock().unwrap()["machines"].as_array_mut().unwrap().push(machine(102, "mail"));
    assert_eq!(make(v["accept"].clone()).await.0, 409);
    assert_eq!(k.did().len(), done);
    assert_eq!(make(json!("100,101,102")).await.0, 200);
    assert_eq!(back(json!("100,101,102")).await.0, 200);
    // It waits for its cluster, and not for a person, until a majority answers.
    let accept = json!("100,101,102");
    *k.made.lock().unwrap() = json!({ "id": "7", "thing": "way", "points": ["way.cards"], "seconds": 5, "by": "admin" });
    let (status, p) = make(accept.clone()).await;
    assert!(status == 200 && p["id"] == "7", "{status} {p}");
    let asked = k.asked.lock().unwrap().iter().rfind(|q| q["op"] == "make").unwrap()["within"].clone();
    assert_eq!((asked, k.did().last().unwrap().0.as_str()), (json!(5), "reached"));
    cluster.lock().unwrap()["cut"] = json!(true);
    let began = std::time::Instant::now();
    for (status, said) in [make(accept.clone()).await, back(accept).await] {
        assert!(status == 409 && said.to_string().contains("did not reach its cluster again in 5 seconds"), "{status} {said}");
        assert_eq!(k.did().last().unwrap(), &("drop".to_string(), "admin".to_string()));
    }
    assert!((9..15).contains(&began.elapsed().as_secs()));
    cluster.lock().unwrap()["cut"] = json!(false);
    *k.made.lock().unwrap() = Value::Null;
    // It is not only of the way: the rest asks for nothing.
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({}))).await, 200);

    // Emptied, it only votes.
    ha.lock().unwrap()["machines"] = json!([]);
    assert_eq!(show().await["cluster"]["accept"], Value::Null);
    assert_eq!(make(Value::Null).await.0, 200);
    let done = k.did().len();

    // And with another one down, not even accepting it.
    ha.lock().unwrap()["nodes"][2]["alive"] = json!(false);
    let v = show().await["cluster"].clone();
    assert!(v["refused"].as_str().unwrap().contains("Bring three back first"), "{v}");
    for accept in [Value::Null, v["accept"].clone(), json!("100,101,102")] {
        assert!(make(accept.clone()).await.0 == 409 && back(accept).await.0 == 409);
    }
    assert_eq!(k.did().len(), done);
}

#[tokio::test]
async fn what_is_kept_has_a_reason_and_an_end() {
    let (s, k) = with_keeper().await;
    let point = async || s.get(&s.admin, "/setup").await["points"][0].clone();
    let first = point().await;
    assert!(first["since"].is_u64() && first["kept"].is_null(), "{first}");
    let keep = async |id: &str, is: &str, reason: &str| s.status(&s.admin, "PUT", &format!("/setup/kept/{id}"), Some(json!({ "is": is, "reason": reason }))).await;
    assert_eq!((keep("ssh.password", "Possible", "  ").await, keep("ssh.other", "Possible", "r").await, keep("ssh.password", "No", "r").await), (400, 404, 409));
    assert_eq!(keep("ssh.password", "Possible", "the office copies its files").await, 204);
    assert_eq!((&point().await["kept"]["holds"], &point().await["kept"]["by"]), (&json!(true), &json!("admin")));
    // It is another thing now, so the reason of before does not cover it.
    *k.is.lock().unwrap() = "Worse".into();
    let define = |dns: Value| Some(json!({ "ntp": ["time.example.com"], "dns": dns, "ksm": null }));
    assert_eq!(s.status(&s.admin, "PUT", "/setup/definition", define(json!(["192.0.2.1"]))).await, 204);
    assert_eq!(point().await["kept"]["holds"], false);
    assert_eq!(k.asked.lock().unwrap().last().unwrap()["want"]["ntp"], json!(["time.example.com"]));
    assert_eq!(s.status(&s.admin, "PUT", "/setup/definition", define(json!(["0.0.0.0"]))).await, 400);
    assert_eq!((s.status(&s.admin, "DELETE", "/setup/kept/ssh.password", None).await, s.status(&s.admin, "DELETE", "/setup/kept/ssh.password", None).await), (204, 404));
}

#[tokio::test]
async fn a_node_without_it_goes_on() {
    let s = Server::new().await;
    s.manager.use_keeper(s.data.join("none/k.sock"));
    let v = s.get(&s.admin, "/setup").await;
    assert_eq!((&v["state"], &v["points"]), (&json!("absent"), &Value::Null));
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({}))).await, 409);
    assert_eq!(s.status(&s.admin, "GET", "/vms", None).await, 200);
}
