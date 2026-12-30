//! Both ends of the conversation with `oxhive-watch`: what it reads from here, and the bridge
//! that takes its alerts to the browser. The secret is its own token, which it leaves in the
//! data folder; without that module there is no token and nothing is given.

use crate::api::App;
use crate::audit::note;
use crate::error::{Error, Result};
use crate::manager::boxes::Watched;
use crate::modules::{call, outcome};
use crate::passkeys::At;
use crate::tasks::{State as TaskState, Task, now};
use crate::users_api::{Address, Proof, me};
use anyhow::Context;
use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode, header},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::task::JoinHandle;

fn read(data: &FsPath, file: &str) -> anyhow::Result<String> {
    let path = data.join("watch").join(file);
    Ok(std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?.trim().into())
}

// ---- What it reads ----

/// Where the module of containers keeps them, unless it is told otherwise.
pub(crate) const BOXES: &str = "/var/lib/oxhive-box";

/// Asking a drive that is gone may never return, so there is a single question at a time.
type Pending = Arc<Mutex<Option<JoinHandle<Result<(Value, Option<Value>)>>>>>;

/// Outside the sessions of the interface: it has its own token, only good for this.
pub fn feed() -> Router<App> {
    Router::new().route("/watch/state", get(state)).layer(Extension(Pending::default()))
}

async fn state(State(app): State<App>, https: Option<Extension<Arc<crate::tls::Certs>>>, Extension(pending): Extension<Pending>, headers: HeaderMap) -> Result<Json<Value>> {
    let given = headers.get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    let token = read(&app.manager.data, "api.token").unwrap_or_default();
    if token.is_empty() || !given.is_some_and(|g| bool::from(g.ct_eq(token.as_bytes()))) {
        return Err(Error { status: StatusCode::UNAUTHORIZED, message: "Missing or wrong token".into() });
    }
    let tasks = app.tasks.list();
    // Not those of an earlier machine with the same number.
    let theirs: Vec<Task> = tasks.iter().filter(|t| app.tasks.is_of_now(t) != Some(false)).cloned().collect();
    let vms = serde_json::to_value(app.manager.list())?;
    let left = app.manager.left_groups();
    let vms: Vec<Value> = vms.as_array().into_iter().flatten().map(|v| {
        let mut m = machine(v, &theirs);
        if let Some(why) = v["id"].as_u64().and_then(|id| app.manager.locked_out(id as u32)) {
            m["status"] = json!(why);
        }
        let (changed, no_access) = v["id"].as_u64().map_or((false, None), |id| app.manager.known_of(id as u32));
        (m["copy_changed"], m["no_access"]) = (json!(changed), json!(no_access));
        m["copy_behind"] = json!(v["id"].as_u64().and_then(|id| app.manager.behind_of(id as u32)));
        m["access_unread"] = json!(v["id"].as_u64().is_some_and(|id| app.manager.access_unread(id as u32)));
        m["left_groups"] = v["id"].as_u64().and_then(|id| left.get(&(id as u32))).filter(|l| l.is_missed()).map_or(Value::Null, |l| json!(l));
        m["crashes"] = json!(v["id"].as_u64().map_or(0, |id| app.manager.crashes(id as u32)));
        m
    }).collect();
    let (boxes, boxes_error) = match app.manager.watched_boxes() {
        Ok(l) => (Some(l.iter().map(|w| container(w, &theirs)).collect::<Vec<_>>()), None),
        Err(e) => (None, e),
    };
    let seen = app.manager.storage_seen();
    // The space may still be known from before, but nobody can read there.
    let silent = seen.iter().find(|l| l["name"].is_null() && !l["problem"].is_null()).map(|l| json!({ "name": "machines", "total": 0, "free": 0, "problem": l["problem"] }));
    let mut stores: Vec<Value> = silent.or_else(|| space("machines", app.manager.data.clone())).into_iter().collect();
    let boxes_dir = std::path::Path::new(BOXES);
    if !same_drive(boxes_dir, &app.manager.data) {
        stores.extend(space("containers", boxes_dir.into()));
    }
    let copies = app.manager.copies_now().await;
    stores.extend(seen.iter().filter_map(|l| location(l, &copies)));
    let (backups, error) = match backups(&app, &pending).await {
        Ok((b, drive)) => {
            stores.extend(drive);
            (Some(b), None)
        }
        Err(e) => (None, Some(e.message)),
    };
    let tasks: Vec<Value> = tasks
        .iter()
        .map(|t| json!({ "id": t.id, "started": t.started, "ok": match t.state { TaskState::Running => None, s => Some(s == TaskState::Ok) } }))
        .collect();
    Ok(Json(json!({ "node": app.manager.node(), "stores": stores, "vms": vms, "memory_ends": app.manager.memory_ends(), "boxes": boxes, "boxes_error": boxes_error, "backups": backups, "backups_error": error, "tasks": tasks, "audit": crate::audit_api::feed(&app.tasks.audit), "drives": crate::care::feed(&app), "actions": app.manager.action_notices(), "qemu": app.manager.flaw_notices(), "locks": app.manager.lock_notices(), "shelf_full": app.manager.shelf_full(), "access": app.manager.left_notices(), "ups": app.manager.ups_notices(), "mirror": app.manager.mirror_notices().await, "certificate": https.map(|Extension(c)| c.notices(now() as i64)), "clock": app.manager.clock_notices() })))
}

/// One that is not there has no space, but it has a reason.
fn location(l: &Value, copies: &HashMap<String, Value>) -> Option<Value> {
    let n = |k: &str| l[k].as_u64().unwrap_or(0);
    Some(json!({ "name": format!("location-{}", l["name"].as_str()?), "total": n("total"), "free": n("free"), "files_left": l["files_left"], "problem": l["problem"], "copies": copies.get(l["name"].as_str()?) }))
}

fn machine(v: &Value, tasks: &[Task]) -> Value {
    let id = v["id"].as_u64().unwrap_or(0) as u32;
    // The interface shows it as paused, but nobody paused it.
    let status = if v["problem"].is_null() { &v["status"] } else { &json!("io-error") };
    json!({
        "id": id, "name": v["settings"]["name"], "status": status, "waiting": v["waiting"],
        "cores": v["settings"]["cores"], "cpu_percent": v["cpu_percent"], "memory": v["settings"]["memory_mib"].as_u64().unwrap_or(0) << 20,
        "memory_used": v["memory_used"], "started": v["started"], "disks": v["disks"].as_array().map_or(0, Vec::len),
        // A suspended one did not stop by itself: its memory was put away first, and only a person asks for that.
        "stop_asked": !v["suspended"].is_null() || stop_asked(id, tasks, now()),
        "ended": v["ended"], "connections": v["share"]["connections"],
        "file_systems": v["agent"]["file_systems"],
    })
}

fn container(w: &Watched, tasks: &[Task]) -> Value {
    let v = &w.view;
    // `tasks` go from new to old.
    let power = |t: &&Task| t.vm == Some(v.id) && ["start", "restart", "shut down", "force stop", "automatic start"].contains(&t.action.as_str());
    let failed = tasks.iter().find(power).filter(|t| t.action == "automatic start" && t.state == TaskState::Error);
    json!({
        "id": v.id, "name": v.settings.name, "state": v.state, "busy": w.waiting || v.busy.is_some(), "ended": v.ended, "restart": v.settings.restart, "tries": w.tries,
        "start_failed": failed.map(|t| t.message.as_deref().unwrap_or("The reason is not known")), "disk": w.disk, "volumes": w.volumes, "connections": w.crowd,
    })
}

/// Whether the last thing asked of its power was to stop. `tasks` go from new to old.
pub(crate) fn stop_asked(id: u32, tasks: &[Task], now: u64) -> bool {
    let of = |t: &&Task| t.vm == Some(id);
    let last = tasks.iter().filter(of).find(|t| t.asks_to_stop() || t.asks_to_start());
    // A guest that took too long may still obey for a while; much later, it would be another matter.
    last.is_some_and(|t| t.asks_to_stop() && (t.state != TaskState::Error || t.ended.is_none_or(|e| now.saturating_sub(e) < 900)))
}

fn space(name: &str, dir: PathBuf) -> Option<Value> {
    let (total, free) = (fs4::total_space(&dir).ok()?, fs4::available_space(&dir).ok()?);
    Some(json!({ "name": name, "total": total, "free": free, "files_left": crate::manager::storage::files_left(&dir) }))
}

#[cfg(unix)]
fn same_drive(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if a.dev() == b.dev())
}

/// By letter: a drive mounted on a folder has another size.
#[cfg(not(unix))]
fn same_drive(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.components().next() == b.components().next() && fs4::total_space(a).ok() == fs4::total_space(b).ok()
}

/// The backups in short and, if it is another one, the space of their drive.
async fn backups(app: &App, pending: &Pending) -> Result<(Value, Option<Value>)> {
    let task = pending.lock().unwrap().take();
    let mut task = task.unwrap_or_else(|| {
        let m = app.manager.clone();
        tokio::spawn(async move {
            let mut all = m.backups().await?;
            all["held"] = m.held_reasons();
            let mut notices = m.backup_notices().await;
            notices.extend(m.unrested(&all["items"]));
            all["notices"] = json!(notices);
            let files = m.backup_files().await?;
            let drive = m.backup_space().await?.map(|(free, total)| json!({ "name": "backups", "total": total, "free": free, "files_left": files }));
            Ok((summary(&all), drive))
        })
    });
    match tokio::time::timeout(Duration::from_secs(4), &mut task).await {
        Ok(r) => r?,
        Err(_) => {
            *pending.lock().unwrap() = Some(task);
            Err(Error::conflict("The drive of the backups does not answer"))
        }
    }
}

fn summary(all: &Value) -> Value {
    let mut vms: BTreeMap<u64, Value> = BTreeMap::new();
    // From new to old. One not checked yet is neither good nor damaged.
    for b in all["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(damaged)) = (b["vm"].as_u64(), b["verified"]["damaged"].as_u64()) else { continue };
        if b["of"] != "own" {
            continue;
        }
        let good = damaged == 0;
        let v = vms.entry(id).or_insert_with(|| json!({ "good": 0, "damaged": 0, "last_good": null, "last_ok": good }));
        let count = if good { "good" } else { "damaged" };
        v[count] = (v[count].as_u64().unwrap_or(0) + 1).into();
        if good && v["last_good"].is_null() {
            v["last_good"] = b["created"].clone();
        }
    }
    // The longest wait that their hours allow: nothing is late before that.
    let every = [&all["longest_wait_hours"], &all["policy"]["every_hours"]].into_iter().find(|v| !v.is_null());
    json!({ "every_hours": every, "unreadable": all["unreadable"].as_array().map_or(0, Vec::len), "vms": vms, "suspicious": all["held"], "notices": all["notices"] })
}

// ---- What the interface shows ----

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/alerts", get(async |State(a): State<App>| Json(alerts(&a.manager.data).await)))
        .route("/alerts/silences", post(silence))
        .route("/alerts/silences/{id}", delete(async |State(a): State<App>, Path(id): Path<u64>| {
            ask(a, format!("end silence {id}"), "DELETE", format!("/v1/silences/{id}"), Value::Null).await
        }))
        .route("/alerts/{key}/accept", post(async |State(a): State<App>, Path(key): Path<String>| {
            ask(a, format!("accept alert {}", clean(&key)?), "POST", format!("/v1/alerts/{}/accept", clean(&key)?), Value::Null).await
        }))
        .route("/alerts/destinations", post(add_destination))
        .route("/alerts/destinations/{name}", delete(remove_destination))
        .route("/alerts/destinations/{name}/test", post(async |State(a): State<App>, Path(name): Path<String>| {
            ask(a, format!("test alerts to {}", clean(&name)?), "POST", format!("/v1/destinations/{}/test", clean(&name)?), Value::Null).await
        }))
}

/// The token for what the interface does, and the one that only lets something be told.
const OWN: &str = "api.token";
const NOTICES: &str = "notice.token";

/// A message for only one of the destinations. The first of the two is whether it is certain that it did not arrive, so that it can be sent again.
pub(crate) async fn tell(data: &FsPath, to: &str, title: &str, text: &str) -> std::result::Result<(), (bool, String)> {
    let to = clean(to).map_err(|_| (false, "that is not the name of a destination".to_string()))?;
    let (addr, token) = match access(data, NOTICES) {
        None => return Err((true, "the alerts module is not running".into())),
        Some(r) => r.map_err(|e| (true, format!("{e:#}")))?,
    };
    let body = json!({ "title": title, "text": text }).to_string();
    match call(addr, "POST", &format!("/v1/notices/{to}"), &token, &body, Duration::from_secs(5)).await {
        Ok((200..300, _)) => Ok(()),
        Ok((status, reply)) => {
            let why = serde_json::from_slice::<Value>(&reply).ok().and_then(|v| v["message"].as_str().map(str::to_owned));
            Err((false, why.unwrap_or_else(|| if status == 404 { "the alerts module is of an earlier version, which cannot tell only one".into() } else { format!("the alerts module answered with code {status}") })))
        }
        Err(e) => {
            let off = e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
            Err((off, if off { "the alerts module is not running".into() } else { format!("the alerts module did not answer, so it is not known whether it was sent: {e:#}") }))
        }
    }
}

/// It ends up in the first line of a request.
pub(crate) fn clean(s: &str) -> Result<&str> {
    let ok = (1..=100).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b)) && !s.contains("..");
    if ok { Ok(s) } else { Err(Error::not_found("That alert does not exist")) }
}

fn access(data: &FsPath, token: &str) -> Option<anyhow::Result<(SocketAddr, String)>> {
    let addr = read(data, "api.addr").ok()?;
    Some((|| {
        let token = read(data, token)?;
        anyhow::ensure!(token.bytes().all(|b| b.is_ascii_graphic()), "the token of the alerts module is damaged");
        Ok((addr.parse().context("the address of the alerts module is damaged")?, token))
    })())
}

pub(crate) async fn alerts(data: &FsPath) -> Value {
    match access(data, OWN) {
        None => json!({ "state": "absent" }),
        Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
        Some(Ok((addr, token))) => outcome(call(addr, "GET", "/v1/alerts", &token, "", Duration::from_secs(2)).await),
    }
}

#[derive(Deserialize)]
struct Silence {
    target: String,
    minutes: u64,
    #[serde(default)]
    reason: String,
}

async fn silence(State(app): State<App>, Json(s): Json<Silence>) -> Result<(StatusCode, Json<Value>)> {
    let body = json!({ "target": clean(&s.target)?, "minutes": s.minutes, "reason": s.reason });
    ask(app, format!("silence {}", s.target), "POST", "/v1/silences".into(), body).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAlertDestination {
    destination: AlertDestination,
    /// The password and the second factor of whoever asks, who must have one.
    proof: Proof,
}

/// Who is told of the alerts.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum AlertDestination {
    /// An address that receives each message, signed as in Standard Webhooks.
    Webhook {
        /// Up to 32 lowercase letters, digits or `-`.
        name: String,
        /// With `https://`. Afterwards only its host is shown.
        url: String,
        /// From 16 to 200 characters. It is never shown again.
        secret: String,
        /// Accepts an address of this node or of a private network, which is refused without it.
        #[serde(default)]
        inside: bool,
    },
    /// Mail through a server, always encrypted.
    Email {
        /// Up to 32 lowercase letters, digits or `-`.
        name: String,
        server: String,
        /// 465 or 587 if it is not given, as `tls` says.
        #[serde(default)]
        port: Option<u16>,
        /// `implicit`, encrypted from the start, or `starttls`.
        tls: String,
        from: String,
        to: Vec<String>,
        #[serde(default)]
        user: Option<String>,
        /// Of that server. It is never shown again.
        #[serde(default)]
        password: Option<String>,
        /// Accepts an address of this node or of a private network, which is refused without it.
        #[serde(default)]
        inside: bool,
    },
    /// A chat service, or one that tells phones. Each message is written as that service wants.
    Chat {
        /// Up to 32 lowercase letters, digits or `-`.
        name: String,
        /// `slack` (also for Mattermost and Rocket.Chat), `discord`, `teams`, `telegram`, `ntfy` or `gotify`.
        service: String,
        /// The one that the service gives. That of `ntfy` ends with the topic, and that of `gotify` is the one of its server. None for `telegram`.
        #[serde(default)]
        url: Option<String>,
        /// Of the bot of `telegram`, of the application of `gotify`, or to write in a topic of `ntfy`. It is never shown again.
        #[serde(default)]
        token: Option<String>,
        /// Only for `telegram`: the number of the chat, or the `@name` of a channel.
        #[serde(default)]
        to: Option<String>,
        /// Accepts an address of this node or of a private network, which is refused without it.
        #[serde(default)]
        inside: bool,
    },
}

async fn add_destination(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<NewAlertDestination>) -> Result<Json<Value>> {
    let (password, second) = b.proof.split(at);
    let (auth, who) = (app.auth.clone(), me());
    tokio::task::spawn_blocking(move || auth.prove_with_second(addr.ip(), &who, &password, &second)).await??;
    // It asks for the address of a name, which may take its time.
    let added = direct(&app, "POST", "/v1/destinations", &json!(b.destination).to_string(), Duration::from_secs(15)).await?;
    // Already checked, and without what may be secret in it.
    note("target", added["target"].clone());
    Ok(Json(added))
}

async fn remove_destination(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    direct(&app, "DELETE", &format!("/v1/destinations/{}", clean(&name)?), "", Duration::from_secs(5)).await?;
    // Another one with that name would be of somebody else.
    app.manager.share_destination(&name, false)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Without a task: whoever fills in a form is waiting for the answer.
async fn direct(app: &App, method: &str, path: &str, body: &str, limit: Duration) -> Result<Value> {
    let (addr, token) = access(&app.manager.data, OWN).ok_or_else(|| Error::not_found("The alerts module is not running"))??;
    let silent = |e: anyhow::Error| Error { status: StatusCode::BAD_GATEWAY, message: format!("The alerts module does not answer, so look at the list to know whether it was done: {e:#}") };
    let (status, reply) = call(addr, method, path, &token, body, limit).await.map_err(silent)?;
    let reply = serde_json::from_slice::<Value>(&reply).unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(reply);
    }
    let old = || if status == 404 || status == 405 { "The alerts module is of an earlier version, which does not take destinations from here" } else { "The alerts module refused" };
    let message = reply["message"].as_str().unwrap_or_else(|| old()).to_owned();
    let status = StatusCode::from_u16(status).ok().filter(|s| matches!(s.as_u16(), 400 | 404 | 409)).unwrap_or(StatusCode::BAD_GATEWAY);
    Err(Error { status, message })
}

/// As a task, so that it is on record who silenced what.
async fn ask(app: App, action: String, method: &'static str, path: String, body: Value) -> Result<(StatusCode, Json<Value>)> {
    let (addr, token) = access(&app.manager.data, OWN).ok_or_else(|| Error::not_found("The alerts module is not running"))??;
    let body = if body.is_null() { String::new() } else { body.to_string() };
    Ok(app.run(&action, None, |_| async move {
        let (status, reply) = call(addr, method, &path, &token, &body, Duration::from_secs(5)).await?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        let message = serde_json::from_slice::<Value>(&reply).ok().and_then(|v| v["message"].as_str().map(str::to_owned));
        Err(Error { status: StatusCode::BAD_GATEWAY, message: message.unwrap_or_else(|| "The alerts module refused".into()) })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: u64, action: &str, ended: Option<u64>, state: TaskState) -> Task {
        Task { id, action: action.into(), vm: Some(100), machine: None, user: "a".into(), started: 0, ended, state, message: None, by: None, about: None, place: None, made: None, progress: None, cancel: None }
    }

    #[test]
    fn knows_who_asked_it_to_stop() {
        let ok = |a: &str| task(1, a, Some(1000), TaskState::Ok);
        let asked = |list: &[Task]| stop_asked(100, list, 2000);
        assert!(!asked(&[]));
        assert!(asked(&[ok("create snapshot"), ok("shut down"), ok("start")]));
        assert!(!asked(&[ok("start"), ok("shut down")]));
        assert!(!asked(&[ok("automatic start"), ok("force stop")]));
        assert!(asked(&[task(1, "shut down", None, TaskState::Running)]));
        // The guest ignored it: for a while it may still obey, but not for ever.
        assert!(asked(&[task(1, "shut down", Some(1900), TaskState::Error)]));
        assert!(!asked(&[task(1, "shut down", Some(1000), TaskState::Error)]));
        assert!(!stop_asked(101, &[ok("shut down")], 2000));
        assert!(!asked(&[ok("start without its devices"), ok("shut down")]));
    }

    #[tokio::test]
    async fn who_asked_it_to_stop_is_known_after_a_power_cut() {
        use crate::tasks::{Tasks, drive};
        let dir = std::env::temp_dir().join(format!("oxhive-asked-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tasks.jsonl");
        let done = async |t: &Arc<Tasks>, action: &str| {
            let id = t.spawn(action, Some(100), "a", async { Ok(()) });
            while t.get(id).unwrap().ended.is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let after = || {
            drive::loses_power(&file);
            Arc::new(Tasks::load(file.clone()))
        };
        let asked = |t: &Tasks| stop_asked(100, &t.list(), now());
        let mut t = after();
        for action in ["force stop", "shut down"] {
            done(&t, "start").await;
            t = after();
            assert!(!asked(&t) && t.list()[0].action == "start");
            // Whoever asked for it has their answer, and it has not ended.
            t.spawn(action, Some(100), "a", std::future::pending::<Result<()>>());
            // What does not wait for the drive takes nothing of it away.
            done(&t, "create snapshot").await;
            t = after();
            assert!(asked(&t), "{action} under way: {:?}", t.list());
            done(&t, "start").await;
            done(&t, action).await;
            done(&t, "create snapshot").await;
            t = after();
            assert!(asked(&t) && t.list()[0].action == action, "{action}: {:?}", t.list());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_suspended_one_did_not_stop_by_itself() {
        let asked = |v: Value| machine(&v, &[task(1, "start", Some(1000), TaskState::Ok)])["stop_asked"].clone();
        assert_eq!(asked(json!({ "id": 100, "status": "stopped", "suspended": { "at": 5 } })), true);
        assert_eq!(asked(json!({ "id": 100, "status": "stopped", "suspended": null })), false);
        assert_eq!(asked(json!({ "id": 100, "status": "stopped" })), false);
    }

    #[test]
    fn tells_what_the_alerts_need_of_a_container() {
        let view = serde_json::from_value(json!({
            "id": 100, "identity": "x", "created": 1, "state": "stopped", "started": null, "busy": null, "address": null, "used": 0, "missing": ["KEY"], "pending": false, "snapshots": [],
            "ended": { "at": 5, "code": 3, "signal": null, "out_of_memory": false, "asked": false }, "image": { "name": "a", "digest": "b", "kind": "app", "run": oxhive_box::proto::Recipe::default() },
            "settings": { "name": "web", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "restart": true } })).unwrap();
        let failed = Task { message: Some("KEY has no value".into()), ..task(3, "automatic start", Some(9), TaskState::Error) };
        let mut w = Watched { view, tries: 4, waiting: false, disk: Some((1, 2)), volumes: [("data".to_string(), None), ("logs".to_string(), Some((3, 4)))].into(), crowd: None };
        let told = |tasks: &[Task]| container(&w, tasks);
        let c = told(&[task(4, "back up", Some(10), TaskState::Ok), failed.clone()]);
        assert_eq!((&c["id"], &c["name"], &c["state"], &c["busy"], &c["restart"], &c["tries"], &c["disk"]), (&json!(100), &json!("web"), &json!("stopped"), &json!(false), &json!(true), &json!(4), &json!([1, 2])));
        assert_eq!(c["volumes"], json!({ "data": null, "logs": [3, 4] }));
        assert_eq!((&c["start_failed"], &c["ended"]["code"]), (&json!("KEY has no value"), &json!(3)));
        assert!(told(&[task(5, "force stop", Some(11), TaskState::Ok), failed])["start_failed"].is_null());
        // Its turn has not come.
        w.waiting = true;
        assert_eq!(container(&w, &[])["busy"], true);
    }

    #[test]
    fn a_disk_error_is_not_a_pause() {
        let v = |problem: Value| machine(&json!({ "id": 100, "status": "paused", "problem": problem }), &[])["status"].clone();
        assert_eq!((v(Value::Null), v(json!("no space"))), (json!("paused"), json!("io-error")));
    }

    #[test]
    fn sums_up_the_backups() {
        let b = |vm: u64, created: u64, damaged: Value| json!({ "vm": vm, "of": "own", "created": created, "verified": damaged });
        let v = summary(&json!({ "policy": { "every_hours": 24 }, "unreadable": ["x"], "items": [
            b(1, 9, json!(null)), b(1, 8, json!({ "damaged": 2 })), b(1, 7, json!({ "damaged": 0 })), b(1, 6, json!({ "damaged": 0 })), b(2, 5, json!({ "damaged": 0 })),
            // Of an earlier machine with that number.
            json!({ "vm": 1, "of": "earlier", "created": 20, "verified": { "damaged": 0 } })] }));
        assert_eq!(v["vms"]["1"], json!({ "good": 2, "damaged": 1, "last_good": 7, "last_ok": false }));
        assert_eq!(v["vms"]["2"], json!({ "good": 1, "damaged": 0, "last_good": 5, "last_ok": true }));
        assert_eq!((&v["every_hours"], &v["unreadable"]), (&json!(24), &json!(1)));
        assert_eq!(summary(&json!({ "policy": { "every_hours": 1 }, "longest_wait_hours": 17, "items": [] }))["every_hours"], 17);
    }

    #[test]
    fn nothing_strange_reaches_the_request() {
        assert!(clean("vm_stopped:100").is_ok());
        for bad in ["", "a b", "a\r\nX: y", "../x", "a/b", "a?b", "ñ"] {
            assert!(clean(bad).is_err(), "{bad:?}");
        }
    }
}
