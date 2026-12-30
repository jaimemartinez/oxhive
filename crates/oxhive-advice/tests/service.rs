//! The whole module against a made-up `oxhive-vm`, which fails when it is told to. With
//! `MACHINES=1000` it also says what it costs, which is in docs/ADVICE.md.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::{get, post}};
use oxhive_advice::{DAY, now, service::Service, source::Source, store::Settings, whatif::Question};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct Fake {
    machines: u32,
    history: BTreeMap<&'static str, String>,
    broken: AtomicBool,
    /// It was just installed: nothing was measured.
    blank: AtomicBool,
    /// The machines are others, with the same numbers.
    others: AtomicBool,
    /// Machines that were deleted.
    gone: Mutex<Vec<u32>>,
    told: Mutex<Vec<(String, Value)>>,
    /// What was asked for, in order.
    asked: Mutex<Vec<String>>,
    /// What it answers of the other nodes, one after another; the last one stays.
    fleet: Mutex<Vec<Value>>,
    hangs: AtomicBool,
}

/// A year of a machine that does little, and of a drive that grows.
fn history(range: &str) -> String {
    let (step, count) = if range == "detail" { (7200u64, 4392u64) } else { (1800, 1488) };
    let first = now() / step + 1 - count;
    let line = |f: &dyn Fn(u64) -> f64, high: f64| json!({ "average": (0..count).map(|i| f((first + i) * step)).collect::<Vec<_>>(), "highest": (0..count).map(|i| f((first + i) * step) * high).collect::<Vec<_>>() });
    let ago = |t: u64| (now().saturating_sub(t)) as f64 / DAY as f64;
    let busy = |t: u64| 3.0 + ((t / 7200) % 12) as f64 * 0.5;
    let series = json!({
        "cpu": line(&busy, 2.0), "memory": line(&|_| 3e9, 1.0), "disk_read": line(&|_| 1234.5, 3.0), "disk_write": line(&|_| 2345.6, 3.0), "read_latency": line(&|_| 0.4, 9.0), "write_latency": line(&|_| 0.5, 9.0),
        "space": line(&|t| 9.5e11 - ago(t) * 1e9, 1.0), "net_in": line(&|_| 3456.7, 5.0), "net_out": line(&|_| 4567.8, 5.0), "guest_in": null, "guest_out": null,
    });
    json!({ "range": range, "step": step, "from": first * step, "count": count, "series": series, "drive": 1_000_000_000_000u64, "problem": null }).to_string()
}

type S = State<Arc<Fake>>;

async fn answer(State(f): S, Path(path): Path<String>, Query(q): Query<BTreeMap<String, String>>) -> Response {
    f.asked.lock().unwrap().push(path.clone());
    if f.hangs.load(Ordering::Relaxed) {
        std::future::pending::<()>().await;
    }
    if f.broken.load(Ordering::Relaxed) && path != "node" {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no").into_response();
    }
    if path.ends_with("/metrics") && f.blank.load(Ordering::Relaxed) {
        let mut v: Value = serde_json::from_str(&f.history[q["range"].as_str()]).unwrap();
        v["series"].as_object_mut().unwrap().values_mut().filter(|s| !s.is_null()).for_each(|s| *s = json!({ "average": vec![Value::Null; s["average"].as_array().unwrap().len()], "highest": vec![Value::Null; s["highest"].as_array().unwrap().len()] }));
        return Json(v).into_response();
    }
    if path.ends_with("/metrics") {
        return ([("content-type", "application/json")], f.history[q["range"].as_str()].clone()).into_response();
    }
    let vm = |id: u32| json!({ "id": id, "identity": if f.others.load(Ordering::Relaxed) { "second" } else { "first" }, "settings": { "name": format!("m{id}"), "cores": 8, "memory_mib": 16384, "iso": null, "networks": [{ "mode": "user" }], "autostart": null }, "status": "running", "template": false, "disks": [{ "size_gib": 50 }] });
    Json(match path.as_str() {
        "node" => json!({ "hostname": "hive", "cores": 64, "memory_total": u64::from(f.machines) * (20 << 30) }),
        "vms" => (0..f.machines).map(|i| 100 + i).filter(|id| !f.gone.lock().unwrap().contains(id)).map(vm).collect(),
        "storage" => json!([{ "name": null, "total": 1_000_000_000_000u64, "free": 50_000_000_000u64, "unused": [] }, { "name": "nas", "total": null, "free": null, "unused": [], "problem": "gone" }]),
        "isos" => json!([{ "name": "a.iso", "size": 5 }]),
        "backups" => json!({ "items": [{ "vm": 100, "created": 5, "verified": { "damaged": 0 } }, { "vm": 100, "created": 9, "verified": null }] }),
        "fleet" if !f.fleet.lock().unwrap().is_empty() => {
            let mut l = f.fleet.lock().unwrap();
            let v = if l.len() > 1 { l.remove(0) } else { l[0].clone() };
            json!({ "nodes": v })
        }
        "fleet" => json!({ "nodes": [{ "name": "far", "managed": true, "state": "lost", "node": { "hostname": "far", "cores": 8, "memory_total": 1u64 << 36 }, "vms": [vm(100)], "storage": null }, { "name": "new", "managed": true, "state": "unknown", "node": null, "vms": null, "storage": null }] }),
        p if p.ends_with("/snapshots") => json!([{ "name": "old", "created": now() - 90 * DAY }]),
        _ => return StatusCode::NOT_FOUND.into_response(),
    }).into_response()
}

async fn begin(machines: u32) -> (Arc<Fake>, Arc<Service>, PathBuf, std::net::SocketAddr) {
    let f = Arc::new(Fake { machines, history: ["detail", "month"].map(|r| (r, history(r))).into(), broken: false.into(), blank: false.into(), others: false.into(), gone: Mutex::default(), told: Mutex::default(), asked: Mutex::default(), fleet: Mutex::default(), hangs: false.into() });
    let notices = post(async |State(f): S, h: axum::http::HeaderMap, Json(v): Json<Value>| {
        if f.broken.load(Ordering::Relaxed) {
            return (StatusCode::BAD_REQUEST, Json(json!({ "message": "There is nobody to tell" }))).into_response();
        }
        f.told.lock().unwrap().push((h["authorization"].to_str().unwrap().into(), v));
        StatusCode::NO_CONTENT.into_response()
    });
    let app = Router::new().route("/api/{*path}", get(answer)).route("/v1/notices", notices).with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await });
    let mut b = [0u8; 6];
    getrandom::fill(&mut b).unwrap();
    let dir = std::env::temp_dir().join(format!("oxhive-advice-{}", b.map(|x| format!("{x:02x}")).concat()));
    std::fs::create_dir_all(dir.join("watch")).unwrap();
    let s = Service::open(&dir, dir.join("watch"), Source::new(addr, "t".into()).unwrap());
    (f, s, dir, addr)
}

fn keys(v: &Value) -> Vec<&str> {
    v["advice"].as_array().unwrap().iter().map(|a| a["key"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn it_reads_judges_remembers_and_survives_failures() {
    let (f, s, dir, addr) = begin(2).await;
    assert_eq!((s.view()["at"].clone(), s.ask(&Question::Fail { node: "hive".into() }).is_err()), (Value::Null, true));
    s.round().await;
    let v = s.view();
    assert_eq!(keys(&v)[0], "ends:drive", "{v}");
    assert!(v["advice"][0]["needs"] == true && v["advice"][0]["figures"][2][1].as_str().unwrap().contains("m100"), "{v}");
    assert_eq!(v["advice"][0]["action"]["path"], "/storage");
    assert!(v["problems"].as_array().unwrap().is_empty() && v["reading"].is_null(), "{v}");
    let large = v["advice"].as_array().unwrap().iter().find(|a| a["key"] == "large:100").unwrap();
    assert_eq!((&large["action"]["do"], &large["action"]["to_cores"], &large["worth"]), (&json!("resize"), &json!(2), &Value::Null), "{large}");
    // The far one does not answer: it is not counted on, and what is not known of the other is left out.
    let a = s.ask(&Question::Fail { node: "hive".into() }).unwrap().answer;
    assert!(a.left.len() == 2 && a.nodes.len() == 2 && a.but.iter().any(|b| b.ends_with("now: far.")), "{a:?}");

    // What is put away stays away after a restart, and what fails takes nothing with it.
    s.dismiss("large:100", "ana", "It is for the summer").unwrap();
    assert!(s.dismiss("large:100", "ana", "").is_err() && !keys(&s.view()).contains(&"large:100"));
    f.broken.store(true, Ordering::Relaxed);
    s.round().await;
    let v = s.view();
    assert!(v["problems"][0].as_str().unwrap().contains("code 500") && keys(&v)[0] == "ends:drive", "{v}");
    f.broken.store(false, Ordering::Relaxed);
    let s = Service::open(&dir, dir.join("watch"), Source::new(addr, "t".into()).unwrap());
    s.round().await;
    let v = s.view();
    assert!(!keys(&v).contains(&"large:100") && v["dismissed"][0]["reason"] == "It is for the summer", "{v}");
    s.restore("large:100").unwrap();
    assert!(keys(&s.view()).contains(&"large:100"));

    // It was deleted meanwhile.
    f.gone.lock().unwrap().push(101);
    s.round().await;
    assert!(!keys(&s.view()).iter().any(|k| k.ends_with(":101")));

    // The week is told once, and tried again if it could not be.
    let monday = (now() / DAY + 3) / 7 * 7 + 4;
    s.weekly(monday * DAY + 8 * 3600).await;
    assert!(f.told.lock().unwrap().is_empty(), "it is off until somebody turns it on");
    s.set(serde_json::from_value::<Settings>(json!({ "weekly": true })).unwrap()).unwrap();
    s.weekly(monday * DAY + 3600).await;
    s.weekly(monday * DAY + 8 * 3600).await;
    assert!(s.view()["problems"][0].as_str().unwrap().contains("the alerts module is not running"));
    std::fs::write(dir.join("watch/api.addr"), addr.to_string()).unwrap();
    std::fs::write(dir.join("watch/notice.token"), "n0tice\n").unwrap();
    f.broken.store(true, Ordering::Relaxed);
    s.weekly(monday * DAY + 9 * 3600).await;
    assert!(s.view()["problems"][0].as_str().unwrap().ends_with("There is nobody to tell"));
    f.broken.store(false, Ordering::Relaxed);
    for hour in [10, 11, 90] {
        s.weekly(monday * DAY + hour * 3600).await;
    }
    let told = f.told.lock().unwrap().clone();
    assert_eq!((told.len(), told[0].0.as_str()), (1, "Bearer n0tice"));
    assert!(told[0].1["title"].as_str().unwrap().starts_with("Week of hive: 1 thing needs somebody") && s.view()["problems"] == json!([]), "{told:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_node_that_has_not_measured_itself_is_not_full() {
    // Without machines, the made-up one says that it has no memory.
    let (_, s, dir, _) = begin(0).await;
    s.round().await;
    let v = s.view();
    assert!(keys(&v).is_empty() && v["at"].is_null() && v["problems"][0].as_str().unwrap().contains("not measured itself yet"), "{v}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn another_machine_with_the_same_number_begins_again() {
    let (f, s, dir, _) = begin(1).await;
    s.round().await;
    let large = |v: &Value| v["advice"].as_array().unwrap().iter().find(|a| a["key"] == "large:100").map(|a| a["action"]["uid"].clone());
    assert_eq!(large(&s.view()), Some(json!("first")), "{}", s.view());
    // The new one has done nothing yet.
    f.others.store(true, Ordering::Relaxed);
    f.blank.store(true, Ordering::Relaxed);
    s.round().await;
    assert_eq!(large(&s.view()), None, "{}", s.view());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn one_just_installed_is_looked_at_again_before_a_day() {
    let (f, s, dir, _) = begin(1).await;
    f.blank.store(true, Ordering::Relaxed);
    s.round().await;
    let v = s.view();
    assert!(v["since"].is_null() && v["resources"][0]["points"] == json!([]), "{v}");
    assert!(v["resources"][0]["text"].as_str().unwrap().contains("nothing was measured yet"), "{v}");
    f.blank.store(false, Ordering::Relaxed);
    s.round().await;
    let v = s.view();
    assert!(v["since"].as_u64().is_some_and(|d| d < now() / DAY) && v["resources"][0]["points"] != json!([]), "{v}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Another node as `oxhive-vm` tells it, with one machine.
fn other(name: &str, state: &str, age: Option<u64>, node: bool) -> Value {
    json!({ "name": name, "managed": true, "state": state, "age": age, "node": node.then(|| json!({ "hostname": name, "cores": 8, "memory_total": 1u64 << 36 })), "vms": [], "storage": node.then(|| json!([{ "name": null, "total": 5, "free": 5 }])) })
}

#[tokio::test]
async fn whoever_asks_is_answered_with_what_there_is_now() {
    let (f, s, dir, _) = begin(3).await;
    *f.fleet.lock().unwrap() = vec![json!([])];
    f.gone.lock().unwrap().push(102);
    s.round().await;
    let fail = |node: &str| s.ask(&Question::Fail { node: node.into() });
    let asked = |what: &str| std::mem::take(&mut *f.asked.lock().unwrap()).iter().filter(|p| *p == what).count();
    assert!(fail("north").unwrap_err().contains("There is no node north") && asked("storage") == 1);

    // Nothing changed: the drives are not asked again.
    s.fresh().await;
    assert_eq!((asked("storage"), fail("hive").unwrap().answer.left.len()), (0, 2));

    // A machine that was made, and a node that was paired: it has not answered yet, then without its size, then all.
    f.gone.lock().unwrap().clear();
    *f.fleet.lock().unwrap() = vec![json!([other("north", "waiting", None, false)]), json!([other("north", "ok", Some(0), false)]), json!([other("north", "ok", Some(0), true)])];
    s.fresh().await;
    assert_eq!(asked("storage"), 1);
    let a = fail("north").unwrap();
    assert!(a.old.is_none() && a.at + 5 > now() && a.answer.nodes.len() == 2, "{a:?}");
    let a = fail("hive").unwrap().answer;
    assert_eq!(a.placed.len() + a.left.len(), 3, "{a:?}");

    // What the node knew of the other one is of long ago: it waits for what it has just asked for.
    let mut moved = other("north", "ok", Some(1), true);
    moved["vms"] = json!([{ "id": 7, "settings": { "name": "m7", "cores": 1, "memory_mib": 1024 }, "status": "running", "disks": [] }]);
    *f.fleet.lock().unwrap() = vec![json!([other("north", "ok", Some(400), true)]), json!([moved])];
    s.fresh().await;
    let a = fail("north").unwrap().answer;
    assert_eq!(a.placed.len() + a.left.len(), 1, "{a:?}");

    // Many at once look once.
    asked("vms");
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let s = s.clone();
        all.spawn(async move { s.fresh().await });
    }
    all.join_all().await;
    let n = asked("vms");
    assert!((1..=2).contains(&n), "{n}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn if_it_cannot_look_it_answers_with_what_it_had_and_says_so() {
    let (f, s, dir, _) = begin(2).await;
    let fail = |node: &str| s.ask(&Question::Fail { node: node.into() });
    f.broken.store(true, Ordering::Relaxed);
    s.fresh().await;
    assert!(fail("hive").unwrap_err().contains("Nothing was read yet: oxhive-vm answered /vms with code 500"));
    f.broken.store(false, Ordering::Relaxed);
    s.fresh().await;
    let at = fail("hive").unwrap().at;
    assert_eq!((s.view()["at"].clone(), s.view()["old"].clone()), (json!(at), Value::Null));

    f.broken.store(true, Ordering::Relaxed);
    f.gone.lock().unwrap().push(101);
    s.fresh().await;
    let a = fail("hive").unwrap();
    assert!(a.at == at && a.old.as_ref().unwrap().contains("code 500") && a.answer.left.len() == 2, "{a:?}");
    assert!(s.view()["old"].is_string() && fail("north").unwrap_err().contains("It could not look again"));
    f.broken.store(false, Ordering::Relaxed);

    // It does not answer at all: nobody waits for ever.
    f.hangs.store(true, Ordering::Relaxed);
    let begun = Instant::now();
    s.fresh().await;
    assert!((9..15).contains(&begun.elapsed().as_secs()) && fail("hive").unwrap().old.unwrap().contains("did not answer in 10 s"));
    f.hangs.store(false, Ordering::Relaxed);
    s.fresh().await;
    let a = fail("hive").unwrap();
    assert!(a.old.is_none() && a.answer.left.len() == 1 && s.view()["old"].is_null(), "{a:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Processor time of this process, in seconds.
fn cpu() -> f64 {
    let t = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let n: Vec<f64> = t.rsplit(')').next().unwrap_or("").split_whitespace().skip(11).take(2).filter_map(|v| v.parse().ok()).collect();
    n.iter().sum::<f64>() / 100.0
}

fn memory() -> String {
    std::fs::read_to_string("/proc/self/status").unwrap_or_default().lines().filter(|l| l.starts_with("VmRSS") || l.starts_with("VmHWM")).collect::<Vec<_>>().join(", ")
}

#[tokio::test]
async fn what_it_costs() {
    let machines = std::env::var("MACHINES").ok().and_then(|m| m.parse().ok()).unwrap_or(20);
    let (_, s, dir, _) = begin(machines).await;
    let (t, c) = (Instant::now(), cpu());
    s.round().await;
    println!("{machines} machines. The histories: {:.1} s, {:.1} s of processor. {}", t.elapsed().as_secs_f64(), cpu() - c, memory());
    let (t, c) = (Instant::now(), cpu());
    s.round().await;
    println!("Each round of ten minutes: {:.0} ms, {:.0} ms of processor", t.elapsed().as_secs_f64() * 1000.0, (cpu() - c) * 1000.0);
    let t = Instant::now();
    let v = s.view().to_string();
    println!("What the page asks for: {:.0} ms, {} KiB", t.elapsed().as_secs_f64() * 1000.0, v.len() / 1024);
    let t = Instant::now();
    s.ask(&Question::Add { count: 200, cores: 4, memory_mib: 4096, disk_gib: 0 }).unwrap();
    println!("What if, with 200 more: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let t = Instant::now();
    s.ask(&Question::Fail { node: "hive".into() }).unwrap();
    println!("What if the node fails: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    assert!(v.len() < 1 << 20, "oxhive-vm would not take it");
    std::fs::remove_dir_all(dir).unwrap();
}
