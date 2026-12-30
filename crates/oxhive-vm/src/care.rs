//! The health of the drives of the node, as `oxhive-node` reads it. The design is in docs/DRIVES.md.
//! What was not read is told as not known, with its reason, and never as good.

use crate::api::App;
use crate::manager::Manager;
use axum::{Json, Router, extract::State, routing::get};
use oxhive_node::client;
use oxhive_node::proto::{Ask, Drives, Fault, SOCKET};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(600);
/// While somebody is looking at the page.
const LOOKED_AT: Duration = Duration::from_secs(150);
/// The same if they could not be read: somebody may just have started the service, as the page says.
const SOON: Duration = Duration::from_secs(10);
/// The service waits 20 s for a drive that hangs.
const LIMIT: Duration = Duration::from_secs(30);

pub struct Care {
    socket: RwLock<PathBuf>,
    updater: RwLock<PathBuf>,
    /// The last answer, good or bad, and when it came.
    seen: Mutex<Option<(Result<Value, Fault>, Instant)>>,
    turn: tokio::sync::Mutex<()>,
}

impl Default for Care {
    fn default() -> Self {
        Self { socket: RwLock::new(SOCKET.into()), updater: RwLock::new(oxhive_update::proto::SOCKET.into()), seen: Mutex::default(), turn: Default::default() }
    }
}

/// The numbers of the device where a folder is.
#[cfg(target_os = "linux")]
fn device_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let dev = path.metadata().ok()?.dev();
    Some(format!("{}:{}", rustix::fs::major(dev), rustix::fs::minor(dev)))
}
#[cfg(not(target_os = "linux"))]
fn device_of(_: &Path) -> Option<String> {
    None
}

/// The device of an LVM pool, `group/pool`. Where a ZFS one is, only ZFS knows.
fn device_of_pool(pool: &str) -> Option<String> {
    let (group, name) = pool.split_once('/')?;
    let want = format!("{}-{}", group.replace('-', "--"), name.replace('-', "--"));
    std::fs::read_dir("/sys/block").ok()?.flatten().map(|e| e.path()).find_map(|d| {
        let found = std::fs::read_to_string(d.join("dm/name")).ok()?;
        (found.trim() == want).then(|| std::fs::read_to_string(d.join("dev")).ok())?.map(|t| t.trim().to_string())
    })
}

/// Each drive with the storage locations that are on it, null is the data folder, and whether the containers are.
fn placed(drives: Drives, places: &[(Option<String>, String)], containers: Option<&String>) -> Value {
    let list: Vec<Value> = drives.drives.iter().map(|d| {
        let on: Vec<&Option<String>> = places.iter().filter(|(_, device)| d.devices.contains(device)).map(|(name, _)| name).collect();
        let mut v = json!(d);
        v["locations"] = json!(on);
        v["containers"] = json!(containers.is_some_and(|c| d.devices.contains(c)));
        if let Some(o) = v.as_object_mut() { o.remove("devices"); }
        v
    }).collect();
    json!({ "smartctl": drives.smartctl, "drives": list })
}

impl Manager {
    pub fn use_node_service(&self, socket: PathBuf) {
        *self.care.socket.write().unwrap() = socket;
    }

    pub(crate) fn node_service(&self) -> PathBuf {
        self.care.socket.read().unwrap().clone()
    }

    pub fn use_update_service(&self, socket: PathBuf) {
        *self.care.updater.write().unwrap() = socket;
    }

    pub(crate) fn update_service(&self) -> PathBuf {
        self.care.updater.read().unwrap().clone()
    }

    /// Asks again, one at a time.
    pub async fn read_drives(self: &Arc<Self>) {
        let Ok(_turn) = self.care.turn.try_lock() else { return };
        let (socket, data) = (self.node_service(), self.data.clone());
        // One that does not answer could keep us here for ever.
        let sites: Vec<Value> = self.storage_seen().into_iter().filter(|l| l["problem"].is_null()).collect();
        let work = tokio::task::spawn_blocking(move || {
            let drives: Drives = client::ask(&socket, &Ask::Drives {}, LIMIT)?;
            let mut places: Vec<(Option<String>, String)> = device_of(&data).map(|d| (None, d)).into_iter().collect();
            for l in &sites {
                let (Some(name), Some(path)) = (l["name"].as_str(), l["path"].as_str()) else { continue };
                let device = if l["pool"].is_null() { device_of(Path::new(path)) } else { device_of_pool(path) };
                places.extend(device.map(|d| (Some(name.to_string()), d)));
            }
            Ok(placed(drives, &places, device_of(Path::new(crate::watch::BOXES)).as_ref()))
        });
        let answer = match tokio::time::timeout(LIMIT + Duration::from_secs(5), work).await {
            Ok(Ok(r)) => r,
            _ => Err(Fault::Failed("the drives of the node did not answer in time".into())),
        };
        *self.care.seen.lock().unwrap() = Some((answer, Instant::now()));
    }

    pub async fn follow_drives(self: Arc<Self>) {
        loop {
            self.read_drives().await;
            tokio::time::sleep(EVERY).await;
        }
    }

    /// `state` is `ok`, `absent` (nobody reads them), `error` or `waiting` (not asked yet).
    pub fn node_drives(&self) -> Value {
        match &*self.care.seen.lock().unwrap() {
            None => json!({ "state": "waiting" }),
            // The machines go on, but this answer is no longer news.
            Some((_, at)) if at.elapsed() > 3 * EVERY => json!({ "state": "error", "message": "The drives have not been read for a while" }),
            Some((Ok(v), _)) => json!({ "state": "ok", "data": v }),
            Some((Err(Fault::Absent(m)), _)) => json!({ "state": "absent", "message": m }),
            Some((Err(e), _)) => json!({ "state": "error", "message": e.to_string() }),
        }
    }
}

/// In short, for the alerts; null if they are not known.
pub fn feed(app: &App) -> Value {
    let v = app.manager.node_drives();
    let Some(list) = v.pointer("/data/drives").and_then(Value::as_array) else { return Value::Null };
    list.iter().map(|d| json!({ "id": d["id"], "name": d["name"], "model": d["model"], "health": d["health"], "why": d["why"], "mounts": d["mounts"], "locations": d["locations"], "containers": d["containers"] })).collect()
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/drives", get(drives))
}

async fn drives(State(app): State<App>) -> Json<Value> {
    let old = app.manager.care.seen.lock().unwrap().as_ref().is_none_or(|(r, at)| at.elapsed() > if r.is_ok() { LOOKED_AT } else { SOON });
    if old {
        // Not waited for: the page asks again.
        let m = app.manager.clone();
        tokio::spawn(async move { m.read_drives().await });
    }
    Json(app.manager.node_drives())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_on_each_drive() {
        let drives: Drives = serde_json::from_value(json!({ "smartctl": true, "drives": [
            { "name": "sda", "id": "A", "size": 1, "kind": "hdd", "health": "good", "why": [], "notes": [], "mounts": ["/"], "devices": ["8:0", "8:1"] },
            { "name": "sdb", "id": "B", "size": 1, "kind": "hdd", "health": "unknown", "why": ["x"], "notes": [], "mounts": [], "devices": ["8:16"] }] })).unwrap();
        let v = placed(drives, &[(None, "8:1".into()), (Some("fast".into()), "8:1".into()), (Some("nas".into()), "0:40".into())], Some(&"8:16".into()));
        assert_eq!((&v["drives"][0]["locations"], &v["drives"][1]["locations"]), (&json!([null, "fast"]), &json!([])));
        assert_eq!((&v["drives"][0]["containers"], &v["drives"][1]["containers"]), (&json!(false), &json!(true)));
        assert!(v["drives"][0].get("devices").is_none());
    }
}
