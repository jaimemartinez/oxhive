//! Two real services, each with a VM manager made up for it, that share a cluster also made up: what they
//! say, what they refuse, and that both say the same.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use oxhive_balance::{api, service::Service, source::Source};
use oxhive_ha::driver::http;
use oxhive_ha::shared::HttpShared;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[derive(Default)]
struct Cluster {
    records: BTreeMap<String, (String, u64)>,
    applied: u64,
    maintenance: bool,
    /// What the drives take for each write.
    disk_ms: u64,
    /// Machines that are now in another node.
    moved: BTreeMap<String, u64>,
    /// Where the VM manager of each node answers, and its tasks.
    managers: BTreeMap<u64, SocketAddr>,
    tasks: BTreeMap<u64, Vec<Value>>,
}

type Shared = Arc<Mutex<Cluster>>;

async fn serve(app: Router) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await });
    a
}

async fn state(State((c, me)): State<(Shared, u64)>) -> Json<Value> {
    let c = c.lock().unwrap();
    let nodes: Vec<Value> = [1, 2].iter().map(|n| json!({ "id": n, "name": format!("n{n}"), "capacity": { "cpus": 8, "memory_mib": 16384 }, "maintenance": *n == 2 && c.maintenance, "voter": true })).collect();
    let records: BTreeMap<_, _> = c.records.iter().map(|(k, (v, n))| (k, json!({ "value": v, "version": n }))).collect();
    Json(json!({ "id": me, "quorum": true, "consensus": { "saves": true, "disk_ms": c.disk_ms }, "applied": c.applied, "nodes": nodes, "leases": [], "records": records }))
}

async fn write(State((c, _)): State<(Shared, u64)>, Path(key): Path<String>, Json(b): Json<Value>) -> Response {
    let mut c = c.lock().unwrap();
    if c.records.get(&key).map_or(0, |r| r.1) != b["expect"].as_u64().unwrap() {
        return (StatusCode::CONFLICT, Json(json!({ "message": "the record has changed" }))).into_response();
    }
    c.applied += 1;
    let at = c.applied;
    c.records.insert(key, (b["value"].as_str().unwrap().into(), at));
    StatusCode::NO_CONTENT.into_response()
}

/// `load` is the percent of the processor of each machine, whose first number is that of the node.
async fn node(shared: &Shared, me: u64, load: &'static [f64]) -> (Arc<Service>, SocketAddr) {
    place(shared, me, load, Value::Null, "", "ext4").await
}

/// With who it is for NFS, and the location where the disks of its machines would stay, and its kind: one that is
/// "hung" does not answer.
async fn place(shared: &Shared, me: u64, load: &'static [f64], nfs: Value, stay: &'static str, kind: &'static str) -> (Arc<Service>, SocketAddr) {
    let dir = std::env::temp_dir().join(format!("oxhive-balance-{}-{me}-{}", std::process::id(), Arc::as_ptr(shared) as usize));
    std::fs::create_dir_all(&dir).unwrap();
    let cluster = serve(Router::new().route("/v1/state", get(state)).route("/v1/records/{key}", put(write)).with_state((shared.clone(), me))).await;
    std::fs::write(dir.join("api.addr"), cluster.to_string()).unwrap();
    std::fs::write(dir.join("api.token"), TOKEN).unwrap();
    let line = |v: f64| json!({ "average": vec![v; 360], "highest": vec![v; 360] });
    let vms: Vec<Value> = load.iter().enumerate().map(|(i, _)| json!({ "id": 100 + i, "identity": format!("i{me}{i}"), "status": "running", "settings": { "name": format!("m{me}{i}"), "cores": 4, "memory_mib": 2048 } })).collect();
    let (there, moves, tasks, task) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
    let total = load.iter().sum::<f64>() / 2.0;
    let gib = f64::from(1 << 30);
    let vm = Router::new()
        .route("/api/node", get(json!({ "hostname": "n", "cores": 8, "memory_total": 16u64 << 30, "nfs": nfs }).to_string()))
        .route("/api/vms", get(async move || {
            let c = there.lock().unwrap();
            let id = |v: &Value| v["identity"].as_str().unwrap().to_owned();
            let mut now: Vec<Value> = vms.into_iter().filter(|v| c.moved.get(&id(v)).is_none_or(|n| *n == me)).collect();
            now.extend(c.moved.iter().filter(|(i, n)| **n == me && !i.starts_with(&format!("i{me}"))).map(|(i, _)| json!({ "id": 109, "identity": i, "status": "running", "settings": { "name": i.replace('i', "m"), "cores": 4, "memory_mib": 2048 } })));
            Json(now)
        }))
        .route("/api/nodes", get(json!({ "nodes": [{ "name": format!("n{}", 3 - me), "fingerprint": "f", "address": "192.0.2.1:1" }] }).to_string()))
        .route("/api/node/metrics", get(async move |Query(q): Query<BTreeMap<String, String>>| {
            if q["range"] == "month" {
                // Half hours, up to now.
                let from = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() / 1800 * 1800 - 1487 * 1800;
                return Json(json!({ "step": 1800, "from": from, "series": { "cpu": { "average": vec![total; 1488] } } }));
            }
            assert_eq!(q["range"], "hour");
            Json(json!({ "step": 10, "series": { "cpu": line(total), "memory": line(4.0 * gib) } }))
        }))
        .route("/api/vms/{id}/metrics", get(async move |Path(id): Path<usize>| Json(json!({ "step": 10, "series": { "cpu": line(load.get(id - 100).copied().unwrap_or(1.0)), "memory": line(gib), "disk": null } }))))
        .route("/api/containers", get(json!({ "state": "ok", "data": if me == 2 { vec![json!({ "id": 1 })] } else { vec![] } }).to_string()))
        .route("/api/advice/costs", get(json!({ "state": "ok", "data": { "settings": { "prices": { "currency": "EUR", "energy_kwh": 0.2, "idle_watts": 60.0 } }, "costs": null } }).to_string()))
        .route("/api/storage", get(json!([{ "name": null, "kind": "ext4" }, { "name": "nas", "kind": kind, "problem": (kind == "hung").then_some("It does not answer") }]).to_string()))
        // As the real one: the number of the task, which runs for a while and says how long the machine was stopped.
        .route("/api/vms/{id}/migrate", post(async move |Path(id): Path<u32>| {
            let mut c = moves.lock().unwrap();
            let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
            c.moved.insert(format!("i{me}{}", id - 100), 3 - me);
            c.tasks.entry(me).or_default().push(json!({ "id": 7, "action": "migrate", "vm": id, "user": "u", "started": at, "ended": null, "state": "running", "message": null }));
            (StatusCode::ACCEPTED, Json(json!({ "task": 7 })))
        }))
        .route("/api/tasks", get(async move || Json(tasks.lock().unwrap().tasks.get(&me).cloned().unwrap_or_default())))
        .route("/api/tasks/{id}", get(async move |Path(id): Path<u64>| {
            let mut c = task.lock().unwrap();
            let t = c.tasks.get_mut(&me).unwrap().iter_mut().find(|t| t["id"] == id).unwrap();
            let now = t.clone();
            (t["state"], t["message"]) = (json!("ok"), json!(format!("Now on n{}. The machine was stopped for 224 ms", 3 - me)));
            Json(now)
        }))
        // The first machine cannot be moved, and nobody knows until it is asked.
        .route("/api/vms/{id}/migrate/check", post(async move |Path(id): Path<u32>| Json(json!({ "live": true, "people": null, "used": 3u64 << 30, "stay": (!stay.is_empty()).then_some([stay]), "reasons": if id == 100 { vec!["It has a device of the node"] } else { vec![] } }))));
    let vm = serve(vm).await;
    shared.lock().unwrap().managers.insert(me, vm);
    let shared = HttpShared { dir: dir.clone(), limit: Duration::from_secs(5), which: Default::default() };
    let s = Service::new(Source { vm, token: TOKEN.into() }, shared, dir.join("seen.json"));
    let addr = serve(api::router(s.clone(), TOKEN)).await;
    (s, addr)
}

async fn ask(addr: SocketAddr, method: &str, path: &str, body: Value) -> (u16, Value) {
    let (status, v) = http(addr, method, path, TOKEN, Some(body), Duration::from_secs(20)).await.unwrap();
    (status, serde_json::from_slice(&v).unwrap_or_default())
}

fn rule(id: &str, kind: &str, must: bool, machines: &[&str], nodes: &[u64]) -> Value {
    let machines: BTreeMap<_, _> = machines.iter().map(|m| (m.to_string(), m.to_string())).collect();
    json!({ "id": id, "name": id, "kind": kind, "must": must, "machines": machines, "nodes": nodes })
}

#[tokio::test]
async fn each_node_tells_of_its_last_weeks_and_two_never_rest() {
    let shared = Shared::default();
    let (a, at_a) = node(&shared, 1, &[90.0, 80.0]).await;
    let (b, _) = node(&shared, 2, &[10.0]).await;
    a.look_back().await;
    b.look_back().await;
    let past = |n: u64| serde_json::from_str::<oxhive_balance::rest::Past>(&shared.lock().unwrap().records[&oxhive_balance::rest::key(n)].0).unwrap();
    let (one, two) = (past(1), past(2));
    assert_eq!((one.cores.len(), one.lives, one.watts, one.price), (336, Some(vec![]), Some(60.0), Some((0.2, "EUR".into()))));
    // 85 % of its 8 cores.
    assert!(one.cores.iter().all(|c| *c == Some(6.8)), "{:?}", one.cores);
    assert_eq!(two.lives, Some(vec!["it has a container, which cannot be moved".to_string()]));
    let before = shared.lock().unwrap().applied;
    a.look_back().await;
    assert_eq!(shared.lock().unwrap().applied, before, "what is the same is not written again");
    a.round(None).await;
    let v = ask(at_a, "GET", "/v1/balance", Value::Null).await.1;
    assert!(v["rest"]["hold"].as_str().unwrap().contains("none can rest") && v["proposals"].as_array().unwrap().is_empty(), "{v}");
}

#[tokio::test]
async fn two_nodes_say_the_same_and_ask_before_advising() {
    let shared = Shared::default();
    let (a, at_a) = node(&shared, 1, &[90.0, 80.0]).await;
    let (b, at_b) = node(&shared, 2, &[10.0]).await;
    assert_eq!(ask(at_a, "GET", "/v1/balance", Value::Null).await.1["ready"], false);
    assert_eq!(http(at_a, "GET", "/v1/balance", "x", None, Duration::from_secs(5)).await.unwrap().0, 401);
    for s in [&a, &b] {
        s.round(None).await;
    }
    // What was already written when it started may be from long ago.
    a.round(None).await;
    let v = ask(at_b, "GET", "/v1/balance", Value::Null).await.1;
    assert!(v["proposals"].as_array().unwrap().is_empty(), "{v}");
    // Now each one has seen the other write.
    for s in [&b, &a, &b] {
        s.round(None).await;
    }
    let view = async |at| ask(at, "GET", "/v1/balance", Value::Null).await.1;
    let first = view(at_a).await;
    assert_eq!(first["proposals"][0]["title"], "Move m10 to n2", "{first}");
    assert_eq!(first["proposals"][0]["steps"][0]["checked"], false);
    // Only the node that has it asks. The first one says no, and then it is the turn of the other.
    for _ in 0..2 {
        assert!(!b.check().await && a.check().await && !a.check().await);
        for s in [&a, &b] {
            s.round(None).await;
        }
    }
    assert_eq!(view(at_a).await["proposals"][0]["title"], "Move m11 to n2");
    let (x, y) = (view(at_a).await, view(at_b).await);
    assert_eq!(x["proposals"], y["proposals"]);
    let p = &x["proposals"][0];
    assert_eq!((&p["steps"][0]["checked"], &p["steps"][0]["copy_mib"]), (&json!(true), &json!(3072)), "{p}");
    assert!(p["costs"].as_str().unwrap().contains("3 GiB of disks"), "{p}");

    // Each node tells how slow its drive is.
    shared.lock().unwrap().disk_ms = 900;
    for s in [&a, &b, &a] {
        s.round(None).await;
    }
    let v = view(at_a).await;
    assert!(v["proposals"][0]["costs"].as_str().unwrap().contains("each write takes 0.90 s on n1, and each write takes 0.90 s on n2."), "{v}");
    shared.lock().unwrap().disk_ms = 5;
    for s in [&a, &b, &a] {
        s.round(None).await;
    }

    // Put away, for both.
    assert_eq!(ask(at_b, "POST", "/v1/dismiss", json!({ "key": p["key"] })).await.0, 204);
    a.round(None).await;
    let v = view(at_a).await;
    assert!(v["proposals"].as_array().unwrap().iter().all(|q| q["key"] != p["key"]) && v["put_away"] == 1, "{v}");
    assert_eq!(ask(at_a, "POST", "/v1/restore", Value::Null).await.0, 204);
    assert_eq!(view(at_a).await["proposals"][0]["key"], p["key"]);
    assert_eq!(ask(at_a, "POST", "/v1/dismiss", json!({ "key": "x" })).await.0, 400);

    // Nothing is said while a node is in maintenance.
    shared.lock().unwrap().maintenance = true;
    a.round(None).await;
    let v = view(at_a).await;
    assert!(v["proposals"].as_array().unwrap().is_empty() && v["hold"].as_str().unwrap().contains("n2 is in maintenance"), "{v}");
}

#[tokio::test]
async fn rules_that_cannot_be_are_refused_when_they_are_written() {
    let shared = Shared::default();
    let (a, at) = node(&shared, 1, &[1.0, 1.0, 1.0]).await;
    let (b, _) = node(&shared, 2, &[1.0]).await;
    for s in [&a, &b, &a, &b, &a] {
        s.round(None).await;
    }
    let apart = |must| rule("apart", "apart", must, &["i10", "i11", "i12"], &[]);
    let (status, v) = ask(at, "POST", "/v1/rules/check", json!({ "rules": [apart(true)] })).await;
    assert!(status == 400 && v["message"].as_str().unwrap().contains("cannot be met with the 2 nodes"), "{v}");
    assert_eq!(ask(at, "PUT", "/v1/rules", json!({ "rules": [apart(true)], "version": 0 })).await.0, 400);
    assert_eq!(ask(at, "GET", "/v1/balance", Value::Null).await.1["rules"], json!([]));
    let clash = json!([rule("one", "only", true, &["i10"], &[1]), rule("two", "never", true, &["i10"], &[1]), rule("three", "apart", true, &["i11", "i12"], &[])]);
    let v = ask(at, "POST", "/v1/rules/check", json!({ "rules": clash })).await.1;
    assert!(v["message"].as_str().unwrap().contains("contradict each other: “one”, “two”."), "{v}");
    // As a preference it is as good as it can be.
    let (status, v) = ask(at, "POST", "/v1/rules/check", json!({ "rules": [rule("two", "apart", true, &["i11", "i12"], &[])] })).await;
    assert!(status == 200 && v["unmet"]["two"].as_str().unwrap().contains("m11, m12 should be apart") && v["moves"].as_array().unwrap().len() == 1, "{v}");
    assert_eq!(ask(at, "PUT", "/v1/rules", json!({ "rules": [apart(false)], "version": 0 })).await.0, 204);
    let v = ask(at, "GET", "/v1/balance", Value::Null).await.1;
    assert!(v["rules"][0]["id"] == "apart" && v["unmet"]["apart"].is_string() && v["proposals"][0]["reason"] == "rule", "{v}");
    // Somebody else was faster.
    let (status, v) = ask(at, "PUT", "/v1/rules", json!({ "rules": [], "version": 0 })).await;
    assert!(status == 409 && v["message"].as_str().unwrap().contains("Somebody has changed it"), "{v}");
    for (body, code) in [(json!({ "limit": 20 }), 400), (json!({ "limit": 70 }), 204)] {
        assert_eq!(ask(at, "PUT", "/v1/settings", body).await.0, code);
    }
    assert_eq!(ask(at, "GET", "/v1/balance", Value::Null).await.1["limit"], 70);
}

#[tokio::test]
async fn two_nodes_that_are_one_for_nfs_do_not_share_a_machine_there() {
    // Who the other one is, where the disks stay, and whether it can be advised.
    for (other, stay, kind, can) in [("one", "nas", "nfs4", false), ("two", "nas", "nfs4", true), ("one", "nas", "ext4", true), ("one", "", "nfs4", true)] {
        let shared = Shared::default();
        let who = |own: &str| json!({ "host": "debian", "own": own });
        let (a, at) = place(&shared, 1, &[90.0, 80.0], who("one"), stay, kind).await;
        let (b, _) = place(&shared, 2, &[10.0], who(other), stay, kind).await;
        for s in [&a, &b, &a, &b, &a] {
            s.round(None).await;
        }
        for _ in 0..2 {
            a.check().await;
            a.round(None).await;
        }
        let v = ask(at, "GET", "/v1/balance", Value::Null).await.1;
        assert_eq!(!v["proposals"].as_array().unwrap().is_empty(), can, "{other} {stay} {kind}: {v}");
        assert_eq!(v["problems"].to_string().contains("the same one for NFS servers"), other == "one", "{v}");
        assert_eq!(v["stuck"].to_string().contains("cannot tell n1 and n2 apart"), !can, "{v}");
    }
}

#[tokio::test]
async fn nothing_moves_while_its_drive_does_not_answer() {
    let shared = Shared::default();
    let (a, at) = place(&shared, 1, &[90.0, 80.0], Value::Null, "nas", "hung").await;
    let (b, _) = place(&shared, 2, &[10.0], Value::Null, "nas", "hung").await;
    for s in [&a, &b, &a, &b, &a] {
        s.round(None).await;
    }
    for _ in 0..2 {
        a.check().await;
        a.round(None).await;
    }
    let v = ask(at, "GET", "/v1/balance", Value::Null).await.1;
    assert!(v["proposals"].as_array().unwrap().is_empty() && v["stuck"].to_string().contains("its drive nas has a problem. It does not answer"), "{v}");
}

/// The cluster never heard of it: this service did not look meanwhile, and the other node did not tell.
#[tokio::test]
async fn one_that_was_moved_and_came_back_is_left_alone_too() {
    let shared = Shared::default();
    let (a, _) = node(&shared, 1, &[20.0, 20.0]).await;
    let rests = || {
        let c = shared.lock().unwrap();
        let v: Value = serde_json::from_str(&c.records.iter().find(|(k, _)| k.ends_with("-1") && k.starts_with("bal")).unwrap().1.0).unwrap();
        ["i10", "i11"].map(|i| (v["machines"][i]["rests"].as_u64().unwrap_or(0) > 86_000, v["machines"][i]["doubt"] == true))
    };
    for _ in 0..2 {
        a.round(None).await;
    }
    // Nobody has written when they arrived.
    assert_eq!(rests(), [(true, true); 2]);
    let source = Source { vm: shared.lock().unwrap().managers[&1], token: TOKEN.into() };
    assert_eq!(source.carry(101, "i11", "n2").await, Ok(Some(224)));
    assert!(source.carry(101, "i11", "n2").await.unwrap_err().contains("no longer there"));
    shared.lock().unwrap().moved.clear();
    a.round(None).await;
    assert_eq!(rests(), [(true, true), (true, false)]);
}

/// Whoever says it first: the node that it left, or the one where it is.
#[tokio::test]
async fn a_moved_machine_is_told_at_once_and_left_alone() {
    for first_the_one_it_left in [true, false] {
        let shared = Shared::default();
        let (a, at_a) = node(&shared, 1, &[20.0, 20.0]).await;
        let (b, at_b) = node(&shared, 2, &[10.0]).await;
        for s in [&a, &b, &a] {
            s.round(None).await;
        }
        let (of_a, of_b) = (a.round(None).await.unwrap(), b.round(None).await.unwrap());
        assert_eq!(ask(at_a, "PUT", "/v1/rules", json!({ "rules": [rule("r", "apart", true, &["i10", "i11"], &[])], "version": 0 })).await.0, 204);
        assert!(!a.differs(&of_a).await && !b.differs(&of_b).await);
        let view = async |at| ask(at, "GET", "/v1/balance", Value::Null).await.1;
        assert_eq!(view(at_a).await["proposals"].as_array().unwrap().len(), 1);

        shared.lock().unwrap().moved.insert("i11".into(), 2);
        assert!(a.differs(&of_a).await && b.differs(&of_b).await);
        let (x, y) = if first_the_one_it_left { (&a, &b) } else { (&b, &a) };
        x.round(None).await;
        y.read_again().await;
        // Two say that they have it, or nobody does. Moving the other one now could put them together again.
        let why = if first_the_one_it_left { "m11 is no longer where it was" } else { "m11 is being moved" };
        for at in [at_a, at_b] {
            let v = view(at).await;
            assert!(v["proposals"].as_array().unwrap().is_empty() && v["hold"].as_str().unwrap().contains(why), "{v}");
        }
        y.round(None).await;
        x.read_again().await;
        for at in [at_a, at_b] {
            let v = view(at).await;
            assert!(v["hold"].is_null() && v["unmet"].as_object().unwrap().is_empty() && v["proposals"].as_array().unwrap().is_empty(), "{v}");
        }
        let written: Value = serde_json::from_str(&shared.lock().unwrap().records.iter().find(|(k, _)| k.ends_with("-2") && k.starts_with("bal")).unwrap().1.0).unwrap();
        assert!(written["machines"]["i11"]["rests"].as_u64().unwrap() > 86_000, "it was not taken for one that was moved: {written}");
    }
}
