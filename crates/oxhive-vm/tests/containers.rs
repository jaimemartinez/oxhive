//! Containers through the whole API, with a module of ours in the place of `oxhive-box` that can fail
//! and die. Those that really run are tested in its own crate.
#![cfg(target_os = "linux")]

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Request, header},
};
use oxhive_box::proto::*;
use oxhive_net::{api as net_api, engine::Engine, host::Simulated, manage::Limits};
use oxhive_vm::{api, auth, manager::{Manager, Places}, modules::Modules, nodes::Peer, qemu::Tools, tasks::{Tasks, now}};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, IoSlice, Write};
use std::net::SocketAddr;
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

const PASSWORD: &str = "only for these tests";
const A: u32 = FIRST_ID;
const B: u32 = FIRST_ID + 1;
const SECRET: &str = "a-secret-that-nobody-reads";

#[derive(Default)]
struct Fake {
    all: BTreeMap<u32, View>,
    /// It stays with its door closed.
    dead: bool,
    /// The copy is not of one instant.
    broken: bool,
    /// Its disks are given after a while.
    slow: bool,
    /// Everything that starts ends at once by itself, and starting takes a while.
    dies: bool,
    /// Backups that began.
    taps: BTreeSet<u32>,
    /// Starts asked for.
    starts: Vec<u32>,
    given: Vec<bool>,
    /// Up to which number they were given before, as it was told.
    last: u32,
    /// Of those starts, the ones without their networks.
    apart: Vec<u32>,
    dir: PathBuf,
    volumes: Vec<Volume>,
    /// Of which node it is, for the identities.
    who: String,
}

fn settings(name: &str) -> Settings {
    serde_json::from_value(json!({ "name": name, "cpu": 100, "memory_mib": 64, "disk_gib": 1 })).unwrap()
}

fn view(id: u32, settings: Settings, who: &str) -> View {
    View { id, identity: format!("{who}-{id}"), has: None, settings, image: Origin { name: "docker.io/library/nginx:latest".into(), digest: "sha256:00".into(), ..Origin::default() }, created: 1, state: State::Stopped, started: None, ended: None, busy: None, address: None, held: vec![], used: 0, snapshots: vec![], missing: vec![], pending: false, replaced: None }
}

impl Fake {
    fn disk(&self, id: u32) -> PathBuf {
        self.dir.join(format!("{id}.disk"))
    }

    fn answer(&mut self, ask: Ask) -> Result<(Value, Option<File>)> {
        let mut file = None;
        let v = match ask {
            Ask::Status {} => json!(Status::default()),
            Ask::List {} => json!(self.all.values().collect::<Vec<_>>()),
            Ask::Given { last } => {
                self.last = last;
                Value::Null
            }
            Ask::Create { mut settings, image } => {
                if image != "sha256:00" {
                    return Err(missing("That image is not on the node"));
                }
                settings.env.iter_mut().filter(|e| e.secret).for_each(|e| e.value = None);
                let id = self.all.keys().max().map_or(A, |i| i + 1);
                self.all.insert(id, view(id, settings, &self.who));
                json!(id)
            }
            Ask::Update { id, settings } => {
                self.all.get_mut(&id).ok_or_else(|| missing("it does not exist"))?.settings = settings;
                Value::Null
            }
            Ask::Delete { id } => {
                self.all.remove(&id);
                Value::Null
            }
            Ask::Start { id, wires, apart } => {
                self.starts.push(id);
                if apart {
                    assert!(wires.is_empty());
                    self.apart.push(id);
                }
                let v = self.all.get_mut(&id).ok_or_else(|| missing("it does not exist"))?;
                (v.state, v.started, v.ended) = if self.dies { (State::Stopped, None, Some(Ended { at: now(), code: Some(1), ..Ended::default() })) } else { (State::Running, Some(now()), None) };
                Value::Null
            }
            Ask::Stop { id, .. } => {
                let v = self.all.get_mut(&id).ok_or_else(|| missing("it does not exist"))?;
                (v.state, v.ended) = (State::Stopped, Some(Ended { at: now(), asked: true, ..Ended::default() }));
                Value::Null
            }
            Ask::BackupBegin { id } => {
                self.taps.insert(id);
                json!(Aside { saved: Saved { settings: self.all[&id].settings.clone(), image: self.all[&id].image.clone() }, sizes: vec![std::fs::metadata(self.disk(id)).unwrap().len()] })
            }
            Ask::BackupDisk { id, .. } | Ask::BackupEnd { id } if !self.taps.contains(&id) => return Err(missing("No backup of that container is being made")),
            Ask::BackupDisk { id, .. } => {
                file = Some(File::open(self.disk(id)).unwrap());
                Value::Null
            }
            Ask::BackupEnd { id } => {
                self.taps.remove(&id);
                json!(!self.broken)
            }
            Ask::RestoreBegin { saved, sizes } => {
                let id = self.all.keys().max().unwrap() + 1;
                File::create(self.disk(id)).unwrap().set_len(sizes[0]).unwrap();
                self.all.insert(id, view(id, saved.settings, &self.who));
                json!(id)
            }
            Ask::RestoreDisk { id, .. } => {
                file = Some(OpenOptions::new().read(true).write(true).open(self.disk(id)).unwrap());
                Value::Null
            }
            Ask::RestoreEnd { id, good } => {
                self.given.push(good);
                json!(id)
            }
            Ask::Logs { .. } => json!(Piece { data: "aGk=".into(), next: 2, ..Piece::default() }),
            Ask::TermOpen { .. } => json!("t1"),
            Ask::Volumes {} => json!(self.volumes),
            Ask::VolumeCreate { name, size_gib } => {
                self.volumes.push(Volume { name, size_gib, used: 0, created: now(), of: None });
                Value::Null
            }
            Ask::VolumeGrow { name, size_gib } => {
                self.volumes.iter_mut().find(|v| v.name == name).ok_or_else(|| missing("it does not exist"))?.size_gib = size_gib;
                Value::Null
            }
            Ask::VolumeDelete { name } => {
                self.volumes.retain(|v| v.name != name);
                Value::Null
            }
            Ask::Snapshot { id, name } => {
                self.all.get_mut(&id).ok_or_else(|| missing("it does not exist"))?.snapshots.push(Snap { name, created: now(), used: 1000 });
                Value::Null
            }
            Ask::Copy { id, name } => {
                let new = self.all.keys().max().unwrap() + 1;
                self.all.insert(new, view(new, Settings { name, ..self.all[&id].settings.clone() }, &self.who));
                json!(new)
            }
            Ask::Images {} | Ask::Systems {} => json!([]),
            Ask::Use {} => json!({}),
            _ => Value::Null,
        };
        Ok((v, file))
    }
}

fn serve(fake: Arc<Mutex<Fake>>, socket: &Path) {
    let l = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (mut s, fake): (UnixStream, _) = (s.unwrap(), fake.clone());
            std::thread::spawn(move || {
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let ask: Ask = serde_json::from_str(&line).unwrap();
                if matches!(ask, Ask::BackupDisk { .. }) && fake.lock().unwrap().slow {
                    std::thread::sleep(Duration::from_secs(4));
                }
                if matches!(ask, Ask::Start { .. }) && fake.lock().unwrap().dies {
                    std::thread::sleep(Duration::from_millis(400));
                }
                let mut f = fake.lock().unwrap();
                if f.dead {
                    return;
                }
                let late = f.dies && matches!(ask, Ask::List {});
                let got = f.answer(ask);
                drop(f);
                if late {
                    // What it says is of a moment ago.
                    std::thread::sleep(Duration::from_millis(400));
                }
                let file = got.as_ref().ok().and_then(|g| g.1.as_ref().map(|f| f.try_clone().unwrap()));
                let text = serde_json::to_vec(&got.map(|g| g.0)).unwrap();
                let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut extra = SendAncillaryBuffer::new(&mut space);
                let fds = file.as_ref().map(|f| [f.as_fd()]);
                if let Some(f) = &fds {
                    extra.push(SendAncillaryMessage::ScmRights(f));
                }
                let _ = sendmsg(&s, &[IoSlice::new(&text[..1])], &mut extra, SendFlags::NOSIGNAL);
                let _ = s.write_all(&text[1..]);
            });
        }
    });
}

struct Server {
    app: Router,
    manager: Arc<Manager>,
    tasks: Arc<Tasks>,
    fake: Arc<Mutex<Fake>>,
    data: PathBuf,
    admin: String,
}

impl Server {
    async fn new() -> Self {
        Self::another("node", None).await
    }

    async fn another(who: &str, backups: Option<PathBuf>) -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-boxes-{}", auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let fake = Arc::new(Mutex::new(Fake { dir: data.clone(), who: who.into(), ..Fake::default() }));
        serve(fake.clone(), &data.join("box.sock"));
        let backups = backups.unwrap_or_else(|| data.join("backups"));
        Self::open_with(data, fake, backups).await
    }

    async fn open(data: PathBuf, fake: Arc<Mutex<Fake>>) -> Self {
        let backups = data.join("backups");
        Self::open_with(data, fake, backups).await
    }

    async fn open_with(data: PathBuf, fake: Arc<Mutex<Fake>>, backups: PathBuf) -> Self {
        let (auth, password) = auth::Auth::load(&data).unwrap();
        let places = Places { first: backups, first_key: None, second: None };
        let manager = Manager::with_backups(data.clone(), places, Tools::find(None).expect("these tests need QEMU installed"), vec!["tcg".into()]).unwrap();
        manager.use_boxes(data.join("box.sock"));
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let app = api::router(api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) });
        let mut s = Self { app, manager, tasks, fake, data, admin: String::new() };
        if let Some(p) = password {
            s.admin = s.login("admin", &p).await;
        }
        s
    }

    async fn call(&self, who: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value, String) {
        let r = Request::builder().method(method).uri(format!("/api{path}")).header("cookie", who).header(api::CSRF_HEADER, "1").header("content-type", "application/json");
        let r = r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let res = self.app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 2], 1)))).oneshot(r).await.unwrap();
        let cookie = res.headers().get(header::SET_COOKIE).map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string()).unwrap_or_default();
        let status = res.status().as_u16();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), cookie)
    }

    async fn login(&self, user: &str, password: &str) -> String {
        let (status, body, cookie) = self.call("", "POST", "/login", Some(json!({ "user": user, "password": password, "code": "" }))).await;
        assert_eq!(status, 200, "{body}");
        cookie
    }

    async fn user(&self, name: &str, role: &str, vms: Value) -> String {
        let body = json!({ "name": name, "password": PASSWORD, "access": { "role": role, "vms": vms } });
        assert_eq!(self.call(&self.admin, "POST", "/users", Some(body)).await.0, 204);
        self.login(name, PASSWORD).await
    }

    /// How the task ended: nothing if well, or why not.
    async fn task(&self, method: &str, path: &str, body: Option<Value>) -> Option<String> {
        let (status, body, _) = self.call(&self.admin, method, path, body).await;
        assert_eq!(status, 202, "{path}: {body}");
        loop {
            let t = self.call(&self.admin, "GET", &format!("/tasks/{}", body["task"]), None).await.1;
            match t["state"].as_str().unwrap() {
                "running" => tokio::time::sleep(Duration::from_millis(20)).await,
                "ok" => return None,
                _ => return Some(t.to_string()),
            }
        }
    }

    async fn two(&self) {
        for name in ["one", "two"] {
            assert_eq!(self.task("POST", "/containers", Some(json!({ "settings": settings(name), "image": "sha256:00" }))).await, None);
        }
    }

    async fn list(&self, who: &str) -> Value {
        let (status, v, _) = self.call(who, "GET", "/containers", None).await;
        assert_eq!(status, 200);
        v
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..600 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it did not happen: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn who_sees_and_changes_what() {
    let s = Server::new().await;
    s.two().await;
    let some = s.user("some", "operator", json!([A])).await;
    let reader = s.user("reader", "viewer", json!([A])).await;
    let own = s.user("own", "administrator", json!([A])).await;
    let l = s.list(&some).await;
    assert_eq!((l["state"].as_str(), l["data"].as_array().unwrap().len(), &l["data"][0]["id"]), (Some("ok"), 1, &json!(A)));
    let at = |id: u32, rest: &str| format!("/containers/{id}{rest}");
    // What cannot be seen is not there, for a user with only some.
    for path in ["", "/logs", "/metrics?range=hour"] {
        assert_eq!(s.call(&some, "GET", &at(B, path), None).await.0, 404, "{path}");
    }
    assert_eq!(s.call(&some, "POST", &at(B, "/power/start"), None).await.0, 404);
    // Machines and containers are in one list of permissions, and one does not give the other.
    let vm = json!({ "name": "machine", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
    assert_eq!(s.task("POST", "/vms", Some(json!({ "id": 100, "settings": vm, "disks": [] }))).await, None);
    let machine = s.user("machine", "administrator", json!([100])).await;
    assert_eq!(s.list(&machine).await["data"], json!([]));
    assert_eq!(s.call(&machine, "GET", &at(A, ""), None).await.0, 404);
    assert_eq!(s.call(&machine, "DELETE", &at(A, ""), None).await.0, 404);
    assert_eq!(s.call(&machine, "GET", "/vms", None).await.1.as_array().unwrap().len(), 1);
    assert_eq!(s.call(&some, "GET", "/vms", None).await.1, json!([]));
    assert_eq!(s.call(&some, "POST", "/vms/100/power/start", None).await.0, 404);
    // Neither its output nor its terminal are for whoever only looks: they may have anything.
    assert_eq!(s.call(&reader, "GET", &at(A, "/logs"), None).await.0, 403);
    assert_eq!(s.call(&reader, "POST", &at(A, "/terminal"), Some(json!({ "rows": 24, "cols": 80 }))).await.0, 403);
    assert_eq!(s.call(&some, "GET", &at(A, "/logs"), None).await.1["data"], "aGk=");
    // Nor does the door take one for the other, whatever the number and whoever asks.
    for (who, path) in [(&machine, "/containers/100"), (&s.admin, "/containers/100"), (&some, &*format!("/vms/{A}")), (&s.admin, &*format!("/vms/{A}"))] {
        for (method, rest) in [("GET", ""), ("DELETE", ""), ("POST", "/power/start")] {
            assert_eq!(s.call(who, method, &format!("{path}{rest}"), None).await.0, 404, "{method} {path}{rest}");
        }
    }
    let bad = json!({ "id": A, "settings": { "name": "taker", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } }, "disks": [] });
    assert!(s.task("POST", "/vms", Some(bad)).await.unwrap().contains("The id must be between"));
    // The number of a machine is not that of a container.
    assert_eq!(s.call(&s.admin, "GET", &at(100, ""), None).await.0, 404);
    // Whoever has only some does not take the volumes or the addresses of others.
    let mut more = json!(settings("one"));
    more["mounts"] = json!([{ "volume": "of-another", "path": "/x" }]);
    assert_eq!(s.call(&own, "PUT", &at(A, ""), Some(more.clone())).await.0, 403);
    assert_eq!(s.call(&own, "PUT", &at(A, ""), Some(json!(settings("one")))).await.0, 202);
    assert_eq!(s.task("PUT", &at(A, ""), Some(more)).await, None);
    assert_eq!(s.call(&own, "POST", "/containers", Some(json!({ "settings": settings("x"), "image": "sha256:00" }))).await.0, 403);
}

/// Roles of one's own: each permission alone, and nothing of the node by the way of a container.
#[tokio::test(flavor = "multi_thread")]
async fn a_role_of_ones_own_does_only_what_it_says() {
    let s = Server::new().await;
    s.two().await;
    let give = async |name: &str, permissions: Value, on: Value| {
        let who = s.user(name, "viewer", json!([])).await;
        assert_eq!(s.call(&s.admin, "PUT", &format!("/access/roles/r-{name}"), Some(json!({ "permissions": permissions }))).await.0, 204);
        let (status, v, _) = s.call(&s.admin, "PUT", &format!("/access/people/{name}"), Some(json!({ "grants": [{ "role": format!("r-{name}"), "on": on }] }))).await;
        assert_eq!(status, 204, "{v}");
        who
    };
    let (one, all) = (json!({ "kind": "machines", "machines": [A] }), json!({ "kind": "all" }));
    let at = |id: u32, rest: &str| format!("/containers/{id}{rest}");
    let size = || Some(json!({ "rows": 24, "cols": 80 }));

    // The console reads its output, and the terminal, which is of its administrator, is another thing.
    let reads = give("reads", json!(["vm-console"]), one.clone()).await;
    assert_eq!(s.call(&reads, "GET", &at(A, "/logs"), None).await.0, 200);
    assert_eq!(s.call(&reads, "POST", &at(A, "/terminal"), size()).await.0, 403);
    assert_eq!(s.call(&reads, "POST", &at(A, "/power/start"), None).await.0, 403);
    assert_eq!(s.call(&reads, "GET", &at(B, "/logs"), None).await.0, 404);
    let types = give("types", json!(["vm-terminal"]), one.clone()).await;
    assert_ne!(s.call(&types, "POST", &at(A, "/terminal"), size()).await.0, 403);
    assert_eq!(s.call(&types, "GET", &at(A, "/logs"), None).await.0, 403);
    assert_eq!(s.call(&types, "POST", &at(B, "/terminal"), size()).await.0, 404);

    // To see the whole node gives neither volumes nor addresses to whoever may change one.
    let edits = give("edits", json!(["vm-configure"]), one).await;
    let v = json!([{ "role": "r-edits", "on": { "kind": "machines", "machines": [A] } }, { "role": "viewer", "on": { "kind": "all" } }]);
    assert_eq!(s.call(&s.admin, "PUT", "/access/people/edits", Some(json!({ "grants": v }))).await.0, 204);
    let with = |key: &str, v: Value| { let mut x = json!(settings("one")); x[key] = v; Some(x) };
    for body in [
        with("mounts", json!([{ "volume": "of-another", "path": "/x" }])),
        with("networks", json!([{ "mode": "nat", "ports": [{ "host": 8080, "guest": 80, "open": true }] }])),
        with("networks", json!([{ "mode": "named", "network": "lan" }])),
    ] {
        assert_eq!(s.call(&edits, "PUT", &at(A, ""), body.clone()).await.0, 403, "{body:?}");
    }
    assert_eq!(s.call(&edits, "PUT", &at(B, ""), with("cpu", json!(50))).await.0, 403);
    assert_eq!(s.task("PUT", &at(A, ""), with("networks", json!([{ "mode": "nat", "ports": [] }]))).await, None);
    // What it already had stays, and it does not open a port with that.
    let mut same = with("networks", json!([{ "mode": "nat", "ports": [] }])).unwrap();
    same["cpu"] = json!(50);
    assert_eq!(s.call(&edits, "PUT", &at(A, ""), Some(same)).await.0, 202);
    assert_eq!(s.call(&edits, "PUT", &at(A, ""), with("networks", json!([{ "mode": "nat", "ports": [{ "host": 8080, "guest": 80 }] }]))).await.0, 403);

    // Whoever creates them on the whole node may use its networks, as with machines, and nothing else of it.
    let makes = give("makes", json!(["vm-create"]), all).await;
    let new = |s: Value| Some(json!({ "settings": s, "image": "sha256:00" }));
    assert_eq!(s.call(&makes, "POST", "/containers", new(with("mounts", json!([{ "volume": "of-another", "path": "/x" }])).unwrap())).await.0, 403);
    assert_eq!(s.call(&makes, "POST", "/containers", new(with("name", json!("three")).unwrap())).await.0, 202);
    for (method, path) in [("POST", "/containers/volumes"), ("POST", "/containers/images"), ("DELETE", "/containers/volumes/x"), ("POST", "/containers/volumes/x/resize"), ("GET", "/containers/systems")] {
        assert_eq!(s.call(&makes, method, path, (method == "POST").then(|| json!({ "name": "x", "size_gib": 1, "reference": "x" }))).await.0, 403, "{method} {path}");
    }
}

/// It would be refused when it starts, and it is better to know it before.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_of_one_that_runs_is_refused_when_it_is_written() {
    let s = Server::new().await;
    s.two().await;
    let at = |id: u32| format!("/containers/{id}");
    let with = |name: &str, ip: &str| {
        let mut x = json!(settings(name));
        x["networks"] = json!([{ "mode": "named", "network": "lan", "address": ip }]);
        x
    };
    let machine = |ip: &str| Some(json!({ "id": 100, "settings": { "name": "m100", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "named", "network": "lan", "addresses": [ip] }] } }));
    assert_eq!(s.task("PUT", &at(A), Some(with("one", "10.1.0.5"))).await, None);
    s.fake.lock().unwrap().all.get_mut(&A).unwrap().state = State::Running;
    assert_eq!(s.call(&s.admin, "GET", &at(A), None).await.1["state"], "running");
    let refused = |(status, body, _): (u16, Value, String)| {
        let e = body["error"].as_str().unwrap_or_default();
        assert!(status == 409 && e.contains(&format!("the address of one ({A}), which is running")), "{status} {body}");
    };
    refused(s.call(&s.admin, "PUT", &at(B), Some(with("two", "10.1.0.5"))).await);
    refused(s.call(&s.admin, "POST", "/containers", Some(json!({ "settings": with("three", "10.1.0.5"), "image": "sha256:00" }))).await);
    refused(s.call(&s.admin, "POST", "/vms", machine("10.1.0.5")).await);
    // Its own, and one that nobody has.
    assert_eq!(s.task("PUT", &at(A), Some(with("one", "10.1.0.5"))).await, None);
    assert_eq!(s.task("PUT", &at(B), Some(with("two", "10.1.0.6"))).await, None);
    assert_eq!(s.task("POST", "/vms", machine("10.1.0.7")).await, None);
    let change = machine("10.1.0.5").unwrap()["settings"].take();
    refused(s.call(&s.admin, "PUT", "/vms/100", Some(change.clone())).await);
    // Two may take turns: with the other one off it can be written.
    s.fake.lock().unwrap().all.get_mut(&A).unwrap().state = State::Stopped;
    assert_eq!(s.call(&s.admin, "GET", &at(A), None).await.1["state"], "stopped");
    assert_eq!(s.task("PUT", "/vms/100", Some(change)).await, None);
    assert_eq!(s.task("PUT", &at(B), Some(with("two", "10.1.0.5"))).await, None);
}

/// Whoever could use one that is gone gets nothing with the next one, even if the module counts again from the beginning.
#[tokio::test(flavor = "multi_thread")]
async fn a_permission_does_not_outlive_its_container() {
    let s = Server::new().await;
    s.two().await;
    let one = s.user("one", "administrator", json!([A, B])).await;
    assert_eq!(s.task("DELETE", &format!("/containers/{B}"), None).await, None);
    let new = || json!({ "settings": settings("new"), "image": "sha256:00" });
    assert_eq!(s.task("POST", "/containers", Some(new())).await, None);
    // It is told which were given before. This one pays no attention, and even so there is no way in.
    let (last, all) = { let f = s.fake.lock().unwrap(); (f.last, f.all.keys().copied().collect::<Vec<_>>()) };
    assert_eq!((last, all), (B, vec![A, B]));
    assert_eq!(s.call(&one, "GET", &format!("/containers/{B}"), None).await.0, 404);
    assert_eq!(s.call(&one, "GET", &format!("/containers/{A}"), None).await.0, 200);
    // Its folder was lost: nobody deleted them here.
    s.fake.lock().unwrap().all.clear();
    assert_eq!(s.task("POST", "/containers", Some(new())).await, None);
    assert_eq!(s.call(&s.admin, "GET", &format!("/containers/{A}"), None).await.0, 200);
    assert_eq!(s.call(&one, "GET", &format!("/containers/{A}"), None).await.0, 404);
    assert_eq!(s.list(&one).await["data"], json!([]));
    assert_eq!(s.fake.lock().unwrap().last, B);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_module_the_rest_goes_on() {
    let s = Server::new().await;
    s.two().await;
    s.fake.lock().unwrap().dead = true;
    let e = s.task("POST", &format!("/containers/{A}/power/start"), None).await.unwrap();
    assert!(e.contains("complete answer"), "{e}");
    let l = s.list(&s.admin).await;
    assert!(l["state"] == "error" && l["message"].as_str().is_some_and(|m| m.contains("oxhive-box")), "{l}");
    assert_eq!(s.call(&s.admin, "GET", "/vms", None).await.0, 200);
    // A server that begins again without it still knows whose names and numbers those are.
    let other = Server::open(s.data.clone(), s.fake.clone()).await;
    assert!(other.manager.has_box(A) && other.manager.has_box(B));
    s.fake.lock().unwrap().dead = false;
    // The first answer of the module, to whatever it is, is enough to know that it is there.
    assert_eq!(s.call(&s.admin, "GET", "/containers/images", None).await.0, 200);
    assert_eq!(s.list(&s.admin).await["state"], "ok");
    assert_eq!(s.task("POST", &format!("/containers/{A}/power/start"), None).await, None);
    assert_eq!(s.list(&s.admin).await["data"][0]["state"], "running");
    // One that runs is not deleted.
    assert!(s.task("DELETE", &format!("/containers/{A}"), None).await.unwrap().contains("Stop the container first"));
}

#[tokio::test(flavor = "multi_thread")]
async fn secrets_do_not_come_out() {
    let s = Server::new().await;
    let mut one = json!(settings("one"));
    one["env"] = json!([{ "name": "KEY", "value": SECRET, "secret": true }]);
    assert_eq!(s.task("POST", "/containers", Some(json!({ "settings": one, "image": "sha256:00" }))).await, None);
    let e = s.task("POST", "/containers/images", Some(json!({ "reference": format!("{SECRET}@@"), "user": "me", "password": SECRET }))).await;
    assert!(e.is_none_or(|e| !e.contains(SECRET)));
    for path in ["/containers", "/tasks", "/audit"] {
        let v = s.call(&s.admin, "GET", path, None).await.1;
        assert!(!v.to_string().contains(SECRET), "{path}");
    }
    fn look(d: &Path) {
        for f in std::fs::read_dir(d).unwrap().flatten() {
            if f.file_type().unwrap().is_dir() {
                look(&f.path());
            } else if f.file_type().unwrap().is_file() {
                assert!(!String::from_utf8_lossy(&std::fs::read(f.path()).unwrap()).contains(SECRET), "{}", f.path().display());
            }
        }
    }
    look(&s.data);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_change_the_same_container() {
    let s = Server::new().await;
    s.two().await;
    let at = format!("/containers/{A}");
    let look = async || s.call(&s.admin, "GET", &at, None).await.1;
    let first = look().await;
    let shown = first["settings"].clone();
    let with = |of: &Value, more: Value| { let mut v = of.clone(); v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); v };
    let secret = json!([{ "name": "KEY", "value": SECRET, "secret": true }]);
    assert_eq!(s.task("PUT", &at, Some(with(&shown, json!({ "memory_mib": 128, "env": [{ "name": "MODE", "value": "a" }], "seen": shown })))).await, None);
    assert_ne!(look().await["revision"], first["revision"]);
    let (status, v, _) = s.call(&s.admin, "PUT", &at, Some(with(&shown, json!({ "cpu": 200, "env": secret, "seen": shown })))).await;
    assert_eq!((status, v["theirs"][0]["field"].as_str(), v["theirs"][0]["by"].as_str(), v["theirs"][1]["of"].as_str()), (202, Some("memory_mib"), Some("admin"), Some("MODE")), "{v}");
    let settings = async || { for _ in 0..200 { let v = look().await; if v["settings"]["cpu"] == 200 { return v["settings"].clone(); } tokio::time::sleep(Duration::from_millis(20)).await } panic!("it is not saved") };
    let both = settings().await;
    assert_eq!((&both["memory_mib"], both["env"].as_array().unwrap().len()), (&json!(128), 2));
    // Both the memory and the same variable: nothing is saved.
    let (status, v, _) = s.call(&s.admin, "PUT", &at, Some(with(&shown, json!({ "memory_mib": 256, "tasks": 100, "env": [{ "name": "MODE", "value": "b" }], "seen": shown })))).await;
    assert_eq!((status, v["clashes"].as_array().unwrap().iter().map(|c| c["field"].as_str().unwrap()).collect::<Vec<_>>()), (409, vec!["memory_mib", "env"]), "{v}");
    assert_eq!((&v["joined"]["tasks"], &v["now"], &look().await["settings"]), (&json!(100), &both, &both));
    // The tags are put and taken away one by one.
    let tags = format!("{at}/tags");
    s.ok("PUT", &tags, json!({ "tags": ["a", "b"], "seen": [] })).await;
    s.ok("PUT", &tags, json!({ "tags": ["c"], "seen": [] })).await;
    s.ok("PUT", &tags, json!({ "tags": ["b"], "seen": ["a", "b"] })).await;
    assert_eq!(look().await["tags"], json!(["b", "c"]));
    s.ok("PUT", &tags, json!({ "tags": ["d"] })).await;
    assert_eq!(look().await["tags"], json!(["d"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_comes_back_as_another() {
    let s = Server::new().await;
    s.two().await;
    let content: Vec<u8> = (0..3_000_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect();
    std::fs::write(s.data.join(format!("{A}.disk")), &content).unwrap();
    s.ok("PUT", &format!("/containers/{A}/tags"), json!({ "tags": ["shop"] })).await;
    // One that is not of one instant does not stay.
    s.fake.lock().unwrap().broken = true;
    let e = s.task("POST", &format!("/containers/{A}/backups"), None).await.unwrap();
    assert!(e.contains("free some space"), "{e}");
    let backups = async || s.call(&s.admin, "GET", "/backups", None).await.1;
    let items = |v: &Value| v["items"].as_array().or(v.as_array()).unwrap().clone();
    assert!(items(&backups().await).is_empty());
    s.fake.lock().unwrap().broken = false;
    assert_eq!(s.task("POST", &format!("/containers/{A}/backups"), None).await, None);
    let b = items(&backups().await);
    assert_eq!((b.len(), &b[0]["vm"], b[0]["container"].is_null()), (1, &json!(A), false), "{b:?}");
    assert_eq!(s.task("POST", &format!("/backups/{}/restore", b[0]["id"].as_str().unwrap()), Some(json!({}))).await, None);
    assert_eq!(std::fs::read(s.data.join(format!("{}.disk", B + 1))).unwrap(), content);
    assert_eq!(s.list(&s.admin).await["data"][2]["tags"], json!(["shop"]));
    let f = s.fake.lock().unwrap();
    assert_eq!((f.given.clone(), f.all.len(), f.all[&A].settings.name.as_str()), (vec![true], 3, "one"));
}

/// The first container of every node has the same number. With one repository for both, the rules of
/// one do not touch the backups of the other, nor does it take them for its own.
#[tokio::test(flavor = "multi_thread")]
async fn two_nodes_with_one_repository_do_not_mix() {
    let a = Server::new().await;
    let b = Server::another("other", Some(a.data.join("backups"))).await;
    for s in [&a, &b] {
        assert_eq!(s.task("POST", "/containers", Some(json!({ "settings": settings("one"), "image": "sha256:00" }))).await, None);
        std::fs::write(s.data.join(format!("{A}.disk")), vec![7; 1 << 20]).unwrap();
        s.manager.set_backup_policy(serde_json::from_value(json!({ "every_hours": 24, "keep": 1 })).unwrap()).unwrap();
        assert_eq!(s.manager.due().await.unwrap(), [A], "one of another node does not count");
        s.manager.backup(A, true).await.unwrap();
        assert!(s.manager.due().await.unwrap().is_empty());
    }
    let count = async || { let v = a.call(&a.admin, "GET", "/backups", None).await.1; v["items"].as_array().or(v.as_array()).unwrap().len() };
    assert_eq!(count().await, 2);
    // Nor does whoever has the one of this node see that of the other.
    let one = a.user("one", "administrator", json!([A])).await;
    let of = async |who: &str| { let v = a.call(who, "GET", "/backups", None).await.1; v["items"].as_array().or(v.as_array()).unwrap().clone() };
    let (seen, all) = (of(&one).await, of(&a.admin).await);
    assert_eq!((seen.len(), &seen[0]["vm"], all.iter().filter(|x| x["of"] == "earlier").count()), (1, &json!(A), 1));
    let strange = all.iter().find(|x| x["of"] == "earlier").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(a.call(&one, "DELETE", &format!("/backups/{strange}"), None).await.0, 404);
    for _ in 0..3 {
        b.manager.backup(A, true).await.unwrap();
        a.manager.backup(A, true).await.unwrap();
    }
    assert_eq!(count().await, 2, "one of each");
    // A mark that stops its rule, whoever put it, counts for a container too.
    let repo = oxhive_backup::Repo::open(&a.data.join("backups")).unwrap();
    repo.hold(&format!("node-{A}"), &json!({ "backup": "", "created": 0, "at": 0, "reasons": ["a test"] })).unwrap();
    a.manager.backup(A, true).await.unwrap();
    b.manager.backup(A, true).await.unwrap();
    assert_eq!(count().await, 3, "only the rule of that one is stopped");
    repo.release_hold(&format!("node-{A}")).unwrap();
    a.manager.backup(A, true).await.unwrap();
    assert_eq!(count().await, 2);
    // The next one with that number is another too.
    a.fake.lock().unwrap().who = "later".into();
    assert_eq!(a.task("DELETE", &format!("/containers/{A}"), None).await, None);
    assert_eq!(a.task("POST", "/containers", Some(json!({ "settings": settings("two"), "image": "sha256:00" }))).await, None);
    a.manager.backup(A, true).await.unwrap();
    a.manager.backup(A, true).await.unwrap();
    assert_eq!(count().await, 3, "that of the one that was deleted is still there");
    assert_eq!(of(&a.admin).await.iter().filter(|x| x["deleted"].is_u64()).count(), 1, "and it says so");
    // The preview counts what the rule does, and nobody deletes what is protected.
    a.manager.backup(A, false).await.unwrap();
    let keep = |n: u32| serde_json::from_value(json!({ "last": n })).unwrap();
    assert_eq!(a.manager.preview_rule(None, keep(1)).await.unwrap()["items"].as_array().unwrap().len(), 2);
    a.manager.set_backup_policy(serde_json::from_value(json!({ "every_hours": 24, "keep": 1, "protect_days": 30 })).unwrap()).unwrap();
    a.manager.backup(A, true).await.unwrap();
    a.manager.backup(A, true).await.unwrap();
    let kept: Vec<_> = of(&a.admin).await.into_iter().filter(|x| x["protected_until"].is_u64()).collect();
    assert_eq!(kept.len(), 2, "also beyond what the rule keeps");
    assert_ne!(a.task("DELETE", &format!("/backups/{}", kept[0]["id"].as_str().unwrap()), None).await, None);
    // It is not a machine, so it does not run from the backup.
    let e = a.manager.run_backup(kept[0]["id"].as_str().unwrap().into(), None, false, vec![], false, false).await.unwrap_err();
    assert!(e.message.contains("backup of a container"), "{}", e.message);
    let v = a.call(&a.admin, "GET", &format!("/containers/{A}"), None).await.1;
    assert!(v["identity"].is_null(), "{v}");
}

/// High availability knows nothing of containers, and they cannot leave: it is said before, and none is stopped.
#[tokio::test(flavor = "multi_thread")]
async fn emptying_a_node_says_which_containers_stay() {
    use axum::{Json, routing::post};
    let s = Server::new().await;
    s.two().await;
    let got = Arc::new(Mutex::new(vec![]));
    let g = got.clone();
    let ha = Router::new()
        .route("/v1/maintenance/plan", post(async || Json(json!({ "id": "abc", "node": 1, "accepted": true, "steps": [], "blockers": [], "risks": [], "warnings": [], "summary": "" }))))
        .route("/v1/maintenance", post(move |Json(v): Json<Value>| { g.lock().unwrap().push(v); async { Json(json!({})) } }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    std::fs::create_dir_all(s.data.join("ha")).unwrap();
    std::fs::write(s.data.join("ha/api.addr"), l.local_addr().unwrap().to_string()).unwrap();
    std::fs::write(s.data.join("ha/api.token"), "secret").unwrap();
    let ha = tokio::spawn(async move { axum::serve(l, ha).await.unwrap() });
    let plan = async || { let (status, v, _) = s.call(&s.admin, "POST", "/ha/plan", None).await; assert_eq!(status, 200, "{v}"); v };
    let begin = async |plan: &Value, accept: bool| s.call(&s.admin, "POST", "/ha/maintenance", Some(json!({ "plan": plan["id"], "accept_risk": accept }))).await;

    // Those that are off lose nothing.
    let before = plan().await;
    assert_eq!((&before["id"], &before["risks"]), (&json!("abc"), &json!([])));
    assert_eq!(s.task("POST", &format!("/containers/{A}/power/start"), None).await, None);
    let (status, v, _) = begin(&before, true).await;
    assert!(status == 409 && v["error"].as_str().unwrap().contains("have changed"), "{v}");
    let now = plan().await;
    let risk = now["risks"][0].as_str().unwrap();
    assert!(risk.contains("The container one cannot move") && risk.contains("goes on running"), "{risk}");
    let (status, v, _) = begin(&now, false).await;
    assert!(status == 409 && v["error"].as_str().unwrap().contains("accept"), "{v}");
    assert!(got.lock().unwrap().is_empty());
    assert_eq!(begin(&now, true).await.0, 204);
    assert_eq!(*got.lock().unwrap(), [json!({ "plan": "abc", "accept_risk": true, "accept_stops": false, "accept_power_cut": [], "leave": [], "stop": [] })]);
    assert_eq!(s.fake.lock().unwrap().all[&A].state, State::Running);
    assert_eq!(s.call(&s.admin, "GET", "/ha", None).await.1["containers"], json!([{ "id": A, "name": "one" }]));
    ha.abort();
}

/// The first time that the module answers, those of a server that died halfway are ended. If it took
/// a while to answer, there may already be one of this server.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_that_has_just_begun_is_not_of_a_dead_server() {
    let s = Server::new().await;
    s.two().await;
    {
        let mut f = s.fake.lock().unwrap();
        File::create(f.disk(A)).unwrap().set_len(4 << 20).unwrap();
        (f.dead, f.slow) = (true, true);
        f.taps.insert(B);
    }
    let follow = tokio::spawn(s.manager.clone().follow_boxes(s.tasks.clone()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    s.fake.lock().unwrap().dead = false;
    assert_eq!(s.task("POST", &format!("/containers/{A}/backups"), None).await, None);
    assert!(s.fake.lock().unwrap().taps.is_empty(), "the one that was left is ended too");
    follow.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn they_start_with_the_node_once_and_again_if_they_end() {
    let s = Server::new().await;
    s.two().await;
    {
        let mut f = s.fake.lock().unwrap();
        f.all.get_mut(&A).unwrap().settings.autostart = Some(BoxAutostart::default());
        f.all.get_mut(&A).unwrap().settings.restart = true;
    }
    let follow = tokio::spawn(s.manager.clone().follow_boxes(s.tasks.clone()));
    until("it starts with the node", || s.fake.lock().unwrap().starts == [A]).await;
    // It ends by itself.
    {
        let mut f = s.fake.lock().unwrap();
        let v = f.all.get_mut(&A).unwrap();
        (v.state, v.ended) = (State::Stopped, Some(Ended { at: now(), code: Some(1), ..Ended::default() }));
    }
    until("it starts again", || s.fake.lock().unwrap().starts == [A, A]).await;
    // But not if somebody stopped it, nor because the server begins again.
    assert_eq!(s.task("POST", &format!("/containers/{A}/power/shutdown"), None).await, None);
    follow.abort();
    let other = Server::open(s.data.clone(), s.fake.clone()).await;
    let follow = tokio::spawn(other.manager.clone().follow_boxes(other.tasks.clone()));
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(s.fake.lock().unwrap().starts, [A, A]);
    follow.abort();
}

/// It ends at once each time and is started again. Whenever it is stopped, it stays stopped.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_dies_again_and_again_can_be_stopped_at_any_moment() {
    let s = Server::new().await;
    s.two().await;
    {
        let mut f = s.fake.lock().unwrap();
        f.dies = true;
        f.all.get_mut(&A).unwrap().settings.restart = true;
    }
    let follow = tokio::spawn(s.manager.clone().follow_boxes(s.tasks.clone()));
    let starts = || s.fake.lock().unwrap().starts.len();
    for (ms, action) in [(0, "stop"), (150, "shutdown"), (450, "stop"), (900, "shutdown"), (1500, "stop"), (2100, "shutdown"), (2600, "stop")] {
        assert_eq!(s.task("POST", &format!("/containers/{A}/power/start"), None).await, None);
        let before = starts();
        until("it is started again by itself", || starts() > before).await;
        tokio::time::sleep(Duration::from_millis(ms)).await;
        assert_eq!(s.task("POST", &format!("/containers/{A}/power/{action}"), None).await, None, "after {ms} ms");
        // One that was under way may still end.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let then = starts();
        tokio::time::sleep(Duration::from_millis(4500)).await;
        assert_eq!(starts(), then, "started again after it was stopped at {ms} ms");
        assert!(s.fake.lock().unwrap().all[&A].ended.as_ref().unwrap().asked);
    }
    // The worst moment: it was already decided to start it, and that has not arrived yet.
    for n in 0..3 {
        assert_eq!(s.task("POST", &format!("/containers/{A}/power/start"), None).await, None);
        while !s.call(&s.admin, "GET", "/tasks", None).await.1.as_array().unwrap().iter().any(|t| t["state"] == "running" && t["action"].as_str().unwrap().starts_with("start again")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(s.task("POST", &format!("/containers/{A}/power/stop"), None).await, None);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let then = starts();
        tokio::time::sleep(Duration::from_millis(4500)).await;
        assert_eq!(starts(), then, "started again after it was stopped, the time {n}");
        assert!(s.fake.lock().unwrap().all[&A].ended.as_ref().unwrap().asked);
    }
    follow.abort();
}

impl Drop for Server {
    fn drop(&mut self) {
        // The one that opened it again leaves the folder to the first.
        if !self.admin.is_empty() {
            let _ = std::fs::remove_dir_all(&self.data);
        }
    }
}

impl Server {
    async fn ok(&self, method: &str, path: &str, body: Value) {
        let (status, body, _) = self.call(&self.admin, method, path, Some(body)).await;
        assert_eq!(status, 204, "{method} {path}: {body}");
    }

    /// Somebody who operates what the tag has, and what the tag has as disk of a project.
    async fn project(&self, name: &str, limits: Value) -> String {
        let who = self.user(name, "viewer", json!([])).await;
        self.ok("PUT", &format!("/access/people/{name}"), json!({ "grants": [{ "role": "administrator", "on": { "kind": "tag", "tag": "shop" } }] })).await;
        self.ok("PUT", "/projects/shop", json!({ "limits": limits })).await;
        who
    }

    async fn shop(&self) -> Value {
        self.call(&self.admin, "GET", "/projects", None).await.1[0].clone()
    }

    async fn access(&self) -> Value {
        self.call(&self.admin, "GET", "/access", None).await.1["tags"][0].clone()
    }
}

/// A project has at least one: without any, it is not a project.
fn one_limit() -> Value {
    json!({ "machines": 20, "cores": null, "memory_mib": null, "disk_gib": null })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tag_gives_a_container_only_when_it_is_accepted() {
    let s = Server::new().await;
    s.two().await;
    let ana = s.project("ana", one_limit()).await;
    let tags = |id: u32| format!("/containers/{id}/tags");
    let sees = async |id: u32| s.call(&ana, "GET", &format!("/containers/{id}"), None).await.0 == 200;
    // Somebody who gives access puts it, and then it does.
    s.ok("PUT", &tags(A), json!({ "tags": ["shop", "blue"] })).await;
    assert!(sees(A).await && !sees(B).await);
    assert_eq!(s.list(&ana).await["data"][0]["tags"], json!(["shop", "blue"]));
    // Somebody who only has that container puts it, and it waits for a person.
    let own = s.user("own", "administrator", json!([B])).await;
    assert_eq!(s.call(&own, "PUT", &tags(B), Some(json!({ "tags": ["shop"] }))).await.0, 204);
    assert!(!sees(B).await);
    assert_eq!((&s.access().await["machines"], &s.access().await["waiting"]), (&json!([A]), &json!([B])));
    s.ok("POST", "/access/tags", json!({ "tag": "shop", "machines": [B] })).await;
    assert!(sees(B).await);
    // Without the tag, nothing, and putting it back by that same person waits again.
    assert_eq!(s.call(&own, "PUT", &tags(B), Some(json!({ "tags": [] }))).await.0, 403, "it is in a project");
    s.ok("PUT", &tags(B), json!({ "tags": [] })).await;
    assert!(!sees(B).await);
    assert_eq!(s.call(&own, "PUT", &tags(B), Some(json!({ "tags": ["shop"] }))).await.0, 204);
    assert!(!sees(B).await);
    // Whoever is in the project does not take it out of what is counted.
    assert_eq!(s.call(&ana, "PUT", &tags(A), Some(json!({ "tags": ["blue"] }))).await.0, 403);
    for bad in [json!(["a/b"]), json!(["x", "X"])] {
        assert_eq!(s.call(&s.admin, "PUT", &tags(A), Some(json!({ "tags": bad }))).await.0, 400);
    }
    // Its settings do not take them away, and a copy has them without giving anything.
    assert_eq!(s.task("PUT", &format!("/containers/{A}"), Some(json!(settings("one")))).await, None);
    assert_eq!(s.task("POST", &format!("/containers/{A}/copy"), Some(json!({ "name": "three" }))).await, None);
    assert!(sees(A).await && !sees(B + 1).await);
    assert_eq!(s.access().await["waiting"], json!([B, B + 1]));
    // All of it is there after starting again.
    let s = Server::open(s.data.clone(), s.fake.clone()).await;
    let ana = s.login("ana", PASSWORD).await;
    assert_eq!(s.call(&ana, "GET", &format!("/containers/{A}"), None).await.0, 200);
    assert_eq!(s.call(&ana, "GET", &format!("/containers/{B}"), None).await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn containers_and_volumes_count_in_their_project() {
    let s = Server::new().await;
    let ana = s.project("ana", json!({ "machines": 3, "cores": 2, "memory_mib": 256, "disk_gib": 10 })).await;
    let mut one = settings("one");
    one.cpu = 150;
    assert_eq!(s.task("POST", "/containers", Some(json!({ "settings": one, "image": "sha256:00", "tags": ["shop"] }))).await, None);
    assert_eq!(s.task("POST", "/containers/volumes", Some(json!({ "name": "facts", "size_gib": 4, "tags": ["shop"] }))).await, None);
    assert_eq!(s.shop().await["used"], json!({ "machines": 1, "cores": 1.5, "memory_mib": 64, "disk_gib": 5 }));
    let put = async |change: &dyn Fn(&mut Settings)| {
        let mut n = one.clone();
        change(&mut n);
        let (status, body, _) = s.call(&ana, "PUT", &format!("/containers/{A}"), Some(json!(n))).await;
        (status, body["error"].as_str().unwrap_or_default().to_string())
    };
    let (status, why) = put(&|n| n.cpu = 250).await;
    assert!(status == 409 && why.contains("2.5 cores, and its limit is 2"), "{status} {why}");
    let (status, why) = put(&|n| n.disk_gib = 7).await;
    assert!(status == 409 && why.contains("11 GiB of disk, and its limit is 10"), "{status} {why}");
    assert_eq!(put(&|n| n.cpu = 200).await.0, 202);
    // While it runs with more than what was written for the next time, it counts as the most.
    s.fake.lock().unwrap().all.get_mut(&A).unwrap().has = Some((300, 128));
    assert_eq!(s.list(&s.admin).await["state"], "ok");
    s.manager.look_at_boxes().await.unwrap();
    assert_eq!(s.shop().await["used"]["memory_mib"], 128);
    s.fake.lock().unwrap().all.get_mut(&A).unwrap().has = None;
    // Another volume with its name is another one.
    assert_eq!(s.task("DELETE", "/containers/volumes/facts", None).await, None);
    assert_eq!(s.shop().await["used"]["disk_gib"], 1);
    // One that is lost is not nothing: nobody grows until a person says so.
    assert_eq!(s.task("POST", "/containers/volumes", Some(json!({ "name": "gone", "size_gib": 2, "tags": ["shop"] }))).await, None);
    s.fake.lock().unwrap().volumes.clear();
    assert_eq!(s.call(&s.admin, "GET", "/containers/volumes", None).await.1, json!([]));
    assert_eq!(s.shop().await["used"], Value::Null);
    let (status, why) = put(&|n| n.memory_mib = 128).await;
    assert!(status == 409 && why.contains("cannot be counted now"), "{status} {why}");
    assert_eq!(put(&|n| n.cpu = 50).await.0, 202, "what gets smaller fits");
    assert_eq!(s.access().await["missing"], json!({ "containers": [], "volumes": ["gone"] }));
    s.ok("POST", "/access/tags/forget", json!({ "tag": "shop" })).await;
    assert_eq!(s.call(&s.admin, "POST", "/access/tags/forget", Some(json!({ "tag": "shop" }))).await.0, 409);
    assert_eq!(s.shop().await["used"]["machines"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_snapshots_of_a_project_have_an_end() {
    let s = Server::new().await;
    s.two().await;
    let ana = s.project("ana", one_limit()).await;
    s.ok("PUT", &format!("/containers/{A}/tags"), json!({ "tags": ["shop"] })).await;
    let take = |who: &str, id: u32, n: u32| { let (s, who) = (&s, who.to_string()); async move { s.call(&who, "POST", &format!("/containers/{id}/snapshots"), Some(json!({ "name": format!("s{n}") }))).await } };
    let full = || s.fake.lock().unwrap().all[&A].snapshots.len();
    for n in 0..8 {
        assert_eq!(take(&ana, A, n).await.0, 202);
        until("it is taken", || full() == n as usize + 1).await;
    }
    s.manager.look_at_boxes().await.unwrap();
    let (status, body, _) = take(&ana, A, 8).await;
    assert!(status == 409 && body["error"].as_str().unwrap().contains("lets each container have 8"), "{body}");
    assert_eq!((&s.shop().await["snapshots"], &s.shop().await["snapshot_bytes"]), (&json!(8), &json!(8000)));
    // An administrator changes it, and is not held by it. Changing the limits alone leaves it as it was.
    s.ok("PUT", "/projects/shop", json!({ "limits": one_limit(), "snapshots": 9 })).await;
    s.ok("PUT", "/projects/shop", json!({ "limits": one_limit() })).await;
    assert_eq!(take(&ana, A, 9).await.0, 202);
    until("there are nine", || full() == 9).await;
    s.manager.look_at_boxes().await.unwrap();
    assert_eq!(take(&ana, A, 10).await.0, 409);
    assert_eq!(s.task("POST", &format!("/containers/{A}/snapshots"), Some(json!({ "name": "mine" }))).await, None);
    assert_eq!(s.call(&s.admin, "PUT", "/projects/shop", Some(json!({ "limits": one_limit(), "snapshots": 1001 }))).await.0, 400);
}

/// A container is an end like any machine, also behind its NAT, which the module of the networks does not know.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_said_where_what_a_container_sends_stops() {
    let s = Server::new().await;
    s.two().await;
    let mut nat = json!(settings("one"));
    nat["networks"] = json!([{ "mode": "nat", "ports": [{ "host": 8080, "guest": 80, "open": true }, { "host": 8022, "guest": 22 }] }]);
    assert_eq!(s.task("PUT", &format!("/containers/{A}"), Some(nat)).await, None);
    let ask = async |from: &str, to: &str, service: &str| {
        let (status, v, _) = s.call(&s.admin, "POST", "/networks/follow", Some(json!({ "from": from, "to": to, "service": service }))).await;
        (status, v["state"].as_str().unwrap_or_default().to_string(), v.to_string())
    };
    let (one, two) = (format!("vm-{A}"), format!("vm-{B}"));
    let is = |got: (u16, String, String), state: &str, says: &str| assert!(got.0 == 200 && got.1 == state && got.2.contains(says), "{state}, {says}: {got:?}");
    is(ask("192.0.2.9", &one, "tcp/80").await, "stops", "The container is off");
    is(ask("192.0.2.9", &two, "tcp/80").await, "stops", "no network card");
    // Changed behind the back of the page: it is asked again, and not what was known.
    let state = |x: State| s.fake.lock().unwrap().all.get_mut(&A).unwrap().state = x;
    state(State::Running);
    is(ask("192.0.2.9", &one, "tcp/80").await, "stops", "at the address of the node, on its port 8080");
    is(ask("192.0.2.9", &one, "tcp/22").await, "stops", "at 127.0.0.1:8022");
    is(ask("192.0.2.9", &one, "udp/80").await, "stops", "where nobody can call it");
    is(ask(&one, "192.0.2.9", "tcp/443").await, "passes", "by NAT");
    state(State::Paused);
    is(ask(&one, "192.0.2.9", "tcp/443").await, "stops", "almost full");
    assert_eq!(ask("192.0.2.9", &format!("vm-{}", B + 5), "tcp/80").await.0, 404);
}

const WEB: &str = "web";
const DB: &str = "db";

/// The real network module on a node that is not there, with one container of ours in its groups.
struct Net {
    module: tokio::task::JoinHandle<()>,
    token: PathBuf,
}

impl Drop for Net {
    fn drop(&mut self) {
        self.module.abort();
    }
}

impl Net {
    async fn of(s: &Server) -> Self {
        let dir = s.data.join("net");
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("token");
        let secret = net_api::load_token(&token).unwrap();
        let host: net_api::DynHost = Box::<Simulated>::default();
        let engine = Arc::new(Engine { host, dir, node: "a".into() });
        let module = net_api::router(net_api::App { engine, token: secret.into(), guard: Arc::new(|_| Ok(())), limits: Limits { owner: 990, uplinks: None, ..Limits::default() }, front: Path::new("/nowhere").into() });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        s.manager.use_net(oxhive_vm::networks::Net::Tcp { addr, token_file: token.clone() });
        let net = Self { module: tokio::spawn(async move { axum::serve(l, module).await.unwrap() }), token };
        net.change(s, |i| i["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["198.51.100.0/24"] }])).await;
        net
    }

    /// It is there and answers nobody: what it is told is not its secret.
    fn answers(&self, yes: bool) {
        let aside = self.token.with_extension("aside");
        if yes { std::fs::rename(aside, &self.token) } else { std::fs::rename(&self.token, aside) }.unwrap();
    }

    async fn change(&self, s: &Server, change: impl FnOnce(&mut Value)) {
        let now = s.call(&s.admin, "GET", "/networks", None).await.1["data"].clone();
        let mut intent = now["intent"].clone();
        change(&mut intent);
        assert_eq!(s.task("PUT", "/networks", Some(json!({ "revision": now["revision"], "intent": intent }))).await, None);
        let pending = s.call(&s.admin, "GET", "/networks", None).await.1["data"]["pending"].clone();
        if !pending.is_null() {
            assert_eq!(s.task("POST", "/networks/confirm", Some(json!({ "id": pending["id"] }))).await, None);
        }
    }

    async fn has(&self, s: &Server, id: u32) -> Vec<String> {
        let v = s.call(&s.admin, "GET", "/networks", None).await.1;
        let me = json!(format!("vm-{id}"));
        v["data"]["intent"]["groups"].as_array().unwrap().iter().filter(|g| g["vms"].as_array().unwrap().contains(&me)).map(|g| g["name"].as_str().unwrap().to_string()).collect()
    }
}

async fn sooner(what: &str, f: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it did not happen: {what}");
}

/// `left_groups` of Networks: the container, its groups, and why.
async fn left(s: &Server) -> Vec<(u64, Value, String)> {
    let v = s.call(&s.admin, "GET", "/networks", None).await.1;
    v["data"]["left_groups"].as_array().unwrap().iter().map(|l| (l["vm"].as_u64().unwrap(), l["groups"].clone(), l["why"].as_str().unwrap().to_string())).collect()
}

/// A container in `web` and `db`, with a backup, and the number of the backup.
async fn member(s: &Server, net: &Net) -> String {
    let card = json!([{ "mode": "named", "network": "lan", "address": "198.51.100.9", "mac": "02:00:00:00:00:09" }]);
    for name in ["one", "two"] {
        let mut new = json!(settings(name));
        if name == "one" {
            new["networks"] = card.clone();
        }
        assert_eq!(s.task("POST", "/containers", Some(json!({ "settings": new, "image": "sha256:00" }))).await, None);
    }
    std::fs::write(s.data.join(format!("{A}.disk")), vec![1; 1 << 20]).unwrap();
    net.change(s, |i| i["groups"] = json!([{ "name": WEB, "vms": [format!("vm-{A}")] }, { "name": DB, "vms": [format!("vm-{A}")] }, { "name": "other", "vms": [] }])).await;
    assert_eq!(s.task("POST", &format!("/containers/{A}/backups"), None).await, None);
    s.call(&s.admin, "GET", "/backups", None).await.1["items"][0]["id"].as_str().unwrap().to_string()
}

/// The new one, and what its task said.
async fn restore(s: &Server, who: &str, backup: &str) -> (u32, String) {
    let (status, body, _) = s.call(who, "POST", &format!("/backups/{backup}/restore"), Some(json!({}))).await;
    assert_eq!(status, 202, "{body}");
    let id = body["task"].as_u64().unwrap();
    s.tasks.finished(id).await;
    let t = s.call(&s.admin, "GET", &format!("/tasks/{id}"), None).await.1;
    assert_eq!(t["state"], "ok", "{t}");
    let new = *s.fake.lock().unwrap().all.keys().max().unwrap();
    (new, t["message"].as_str().unwrap_or_default().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_container_is_in_its_groups_again_once() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    // Beside the original it is only a copy to look at.
    let (twin, said) = restore(&s, &s.admin, &backup).await;
    assert!(net.has(&s, twin).await.is_empty() && said.contains("the original is still on this node"), "{said}");
    assert_eq!(left(&s).await, [(u64::from(twin), json!([DB, WEB]), "the original is still on this node, and this one is a copy of it".to_string())]);
    assert_eq!(s.task("DELETE", &format!("/containers/{twin}"), None).await, None);

    // What counts is where it was when it was deleted, and not when it was copied.
    let me = json!(format!("vm-{A}"));
    net.change(&s, |i| {
        i["groups"][1]["vms"] = json!([]);
        i["groups"][2]["vms"] = json!([me]);
    }).await;
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    net.change(&s, |i| drop(i["groups"].as_array_mut().unwrap().remove(2))).await;
    let (new, said) = restore(&s, &s.admin, &backup).await;
    assert_eq!(net.has(&s, new).await, [WEB]);
    assert_eq!(left(&s).await, [(u64::from(new), json!(["other"]), "this node has none with that name".to_string())]);
    assert!(said.contains("It is in the group web of its networks, as before") && said.contains("It is no longer in the group other of its networks, where it was before: this node has none with that name"), "{said}");
    // Only whoever manages the networks is told which ones.
    let sees = s.user("sees", "viewer", json!([new])).await;
    let view = async |who: &str| s.call(who, "GET", &format!("/containers/{new}"), None).await.1["was_in"].clone();
    assert_eq!((view(&s.admin).await, view(&sees).await), (json!(["other"]), json!([])));
    s.ok("POST", &format!("/networks/groups/{new}/forget"), json!({})).await;
    assert!(left(&s).await.is_empty() && view(&s.admin).await.is_null());

    // Another one from the same backup is another copy: a person decides.
    let (second, said) = restore(&s, &s.admin, &backup).await;
    assert!(net.has(&s, second).await.is_empty() && said.contains("has already been put in them"), "{said}");
    assert_eq!(left(&s).await[0].1, json!(["other", WEB]));
    // Somebody puts it in one of them, and then only the other is left.
    net.change(&s, |i| i["groups"][0]["vms"].as_array_mut().unwrap().push(json!(format!("vm-{second}")))).await;
    s.manager.ports_told().await.unwrap();
    sooner("only the other is left", async || left(&s).await[0].1 == json!(["other"])).await;
}

/// Whoever changes the networks right after it would be told that somebody changed them meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_container_is_out_of_its_groups_when_its_task_ends() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    member(&s, &net).await;
    assert_eq!(net.has(&s, A).await, [WEB, DB]);
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    assert!(net.has(&s, A).await.is_empty());
    // Without the module it is deleted all the same, and it is said. One that was on no network has nothing to say.
    net.answers(false);
    let said = async |id: u32| {
        let task = s.call(&s.admin, "DELETE", &format!("/containers/{id}"), None).await.1["task"].as_u64().unwrap();
        s.tasks.finished(task).await;
        let t = s.call(&s.admin, "GET", &format!("/tasks/{task}"), None).await.1;
        assert_eq!(t["state"], "ok", "{t}");
        t["message"].as_str().unwrap_or_default().to_string()
    };
    assert_eq!(said(B).await, "");
    net.answers(true);
    let mut on = json!(settings("three"));
    on["networks"] = json!([{ "mode": "named", "network": "lan", "address": "198.51.100.10", "mac": "02:00:00:00:00:10" }]);
    assert_eq!(s.task("POST", "/containers", Some(json!({ "settings": on, "image": "sha256:00" }))).await, None);
    let three = *s.fake.lock().unwrap().all.keys().max().unwrap();
    net.answers(false);
    let m = said(three).await;
    assert!(m.contains("the network module does not answer"), "{m}");
    assert!(!s.fake.lock().unwrap().all.contains_key(&three));
}

/// The one of another node would stop being found as soon as this one says that the address is its own.
#[tokio::test(flavor = "multi_thread")]
async fn one_restored_while_its_original_may_be_on_another_node_waits_for_a_person() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    // It is no longer here, and this node did not see it go.
    s.fake.lock().unwrap().all.remove(&A);
    s.manager.look_at_boxes().await.unwrap();
    let silent = Peer { name: "far".into(), fingerprint: "ab".repeat(32), address: Some("127.0.0.1:1".into()) };
    s.manager.nodes.pair(silent.clone()).unwrap();
    let (new, said) = restore(&s, &s.admin, &backup).await;
    assert!(said.contains("It is not connected to its networks") && said.contains("far did not say"), "{said}");
    assert!(net.has(&s, new).await.is_empty());
    let why = async |id: u32| s.call(&s.admin, "GET", &format!("/containers/{id}"), None).await.1["apart"].clone();
    assert!(why(new).await.as_str().unwrap().contains("fixed address"));
    let power = format!("/containers/{new}/power/start");
    assert_eq!(s.task("POST", &power, None).await, None);
    assert_eq!(s.fake.lock().unwrap().apart, [new], "it starts without them");

    // A copy of the copy is no better, and the server remembers both when it starts again.
    assert_eq!(s.task("POST", &format!("/containers/{new}/backups"), None).await, None);
    let all = s.call(&s.admin, "GET", "/backups", None).await.1;
    let own = all["items"].as_array().unwrap().iter().find(|b| b["vm"] == json!(new)).unwrap()["id"].as_str().unwrap().to_string();
    let (second, _) = restore(&s, &s.admin, &own).await;
    assert!(why(second).await.is_string());
    s.manager.use_boxes(s.data.join("box.sock"));
    assert!(why(new).await.is_string() && why(second).await.is_string());
    // What cannot be read keeps it apart too.
    std::fs::write(s.data.join("containers").join(format!("{second}.apart")), "{").unwrap();
    s.manager.use_boxes(s.data.join("box.sock"));
    assert!(why(second).await.as_str().unwrap().contains("cannot be read"));
    assert_eq!(s.task("DELETE", &format!("/containers/{second}"), None).await, None);
    assert!(!s.data.join("containers").join(format!("{second}.apart")).exists());

    // Only a person ends it, and it goes on running, now with its cards.
    let starts = s.fake.lock().unwrap().starts.len();
    let connect = format!("/containers/{new}/connect");
    let ended = s.task("POST", &connect, None).await;
    {
        let f = s.fake.lock().unwrap();
        // The simulated host has no cards to give, so the start may end there: what it must not be is another start apart.
        assert!(f.apart == [new] && (ended.is_none() && f.starts.len() == starts + 1 || ended.is_some()), "{ended:?}");
    }
    assert!(why(new).await.is_null() && !s.data.join("containers").join(format!("{new}.apart")).exists());
    assert_eq!(ended, None);
    assert!(s.task("POST", &connect, None).await.unwrap().contains("not kept out"));

    // With nobody who may have it, nothing is asked.
    s.manager.nodes.unpair(&silent.fingerprint).unwrap();
    let (free, said) = restore(&s, &s.admin, &backup).await;
    assert!(why(free).await.is_null() && !said.contains("not connected"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_does_not_manage_the_networks_puts_a_restored_container_in_no_group() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    let ana = s.user("ana", "viewer", json!([])).await;
    s.ok("PUT", "/access/roles/restores", json!({ "permissions": ["vm-restore"] })).await;
    s.ok("PUT", "/access/people/ana", json!({ "grants": [{ "role": "restores", "on": { "kind": "all" } }] })).await;
    let (new, said) = restore(&s, &ana, &backup).await;
    assert!(net.has(&s, new).await.is_empty() && said.contains("is up to whoever manages the networks"), "{said}");
    assert_eq!(left(&s).await[0].1, json!([DB, WEB]));
    // It did not use up what this node wrote down.
    let (own, _) = restore(&s, &s.admin, &backup).await;
    assert_eq!(net.has(&s, own).await, [WEB, DB]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_only_the_backup_says_puts_a_container_in_no_group() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    // Nobody knew in which ones it was when it was deleted.
    net.answers(false);
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    net.answers(true);
    let (new, said) = restore(&s, &s.admin, &backup).await;
    assert!(net.has(&s, new).await.is_empty() && said.contains("only its backup says so"), "{said}");
    assert_eq!(left(&s).await[0].1, json!([DB, WEB]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_container_goes_into_its_groups_when_the_network_module_is_back() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    net.answers(false);
    let (new, said) = restore(&s, &s.admin, &backup).await;
    assert!(said.contains("It could not be put yet in the groups db, web"), "{said}");
    net.answers(true);
    assert!(net.has(&s, new).await.is_empty());
    assert!(left(&s).await[0].2.contains("has not put it there yet"));
    s.manager.ports_told().await.unwrap();
    sooner("it is in them", async || net.has(&s, new).await == [WEB, DB]).await;
    assert!(left(&s).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_container_that_is_left_out_stays_out() {
    let s = Server::new().await;
    let net = Net::of(&s).await;
    let backup = member(&s, &net).await;
    assert_eq!(s.task("DELETE", &format!("/containers/{A}"), None).await, None);
    net.answers(false);
    let (new, _) = restore(&s, &s.admin, &backup).await;
    // Before the module has taken it.
    s.ok("POST", &format!("/networks/groups/{new}/forget"), json!({})).await;
    net.answers(true);
    s.manager.ports_told().await.unwrap();
    assert!(net.has(&s, new).await.is_empty() && left(&s).await.is_empty());
}
