use super::*;
use super::net::{encrypted, place};
use crate::api;
use crate::auth::{Auth, random_hex};
use crate::modules::Modules;
use crate::qemu::Tools;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::Request;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tower::ServiceExt;

/// What a request gets: its number, the path and where it wants to begin.
type Plan = Arc<dyn Fn(usize, &str, Option<u64>) -> Reply + Send + Sync>;

#[derive(Default)]
struct Reply {
    head: String,
    body: Vec<u8>,
    /// It goes silent before closing.
    hang: bool,
}

/// A web server that does what each test needs, also badly.
struct Site {
    at: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Site {
    async fn new(plan: Plan) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (at, asked) = (l.local_addr().unwrap(), Arc::new(Mutex::new(vec![])));
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(Self::answer(s, plan.clone(), log.clone()));
            }
        });
        Self { at, asked }
    }

    async fn answer(mut s: TcpStream, plan: Plan, log: Arc<Mutex<Vec<String>>>) {
        let mut buf = vec![];
        while !buf.ends_with(b"\r\n\r\n") {
            let mut b = [0; 1024];
            match s.read(&mut b).await {
                Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                _ => return,
            }
        }
        let text = String::from_utf8(buf).unwrap().to_lowercase();
        let path = text.split(' ').nth(1).unwrap().to_string();
        let from = text.split("range: bytes=").nth(1).and_then(|r| r.split('-').next()?.parse().ok());
        let n = {
            let mut l = log.lock().unwrap();
            l.push(text);
            l.len() - 1
        };
        let r = plan(n, &path, from);
        let _ = s.write_all(format!("HTTP/1.1 {}\r\nconnection: close\r\n\r\n", r.head).as_bytes()).await;
        let _ = s.write_all(&r.body).await;
        let _ = s.flush().await;
        if r.hang {
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.at)
    }

    fn count(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|r| r.split(' ').nth(1) == Some(path)).count()
    }
}

/// As a good server does, from where it is asked, and only the first `most` bytes.
fn part(all: &[u8], from: Option<u64>, most: usize) -> Reply {
    let at = from.unwrap_or(0) as usize;
    let (left, total) = (&all[at.min(all.len())..], all.len());
    let first = if from.is_some() { format!("206 Partial Content\r\ncontent-range: bytes {at}-{}/{total}", total - 1) } else { "200 OK".into() };
    Reply { head: format!("{first}\r\ncontent-length: {}\r\netag: \"v1\"", left.len()), body: left[..left.len().min(most)].to_vec(), ..Default::default() }
}

fn missing() -> Reply {
    Reply { head: "404 Not Found\r\ncontent-length: 0".into(), ..Default::default() }
}

fn disc(len: usize, seed: u8) -> Vec<u8> {
    let mut d: Vec<u8> = (0..len).map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[3] ^ seed).collect();
    d[0x8001..0x8006].copy_from_slice(b"CD001");
    d
}

fn sum_of(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

struct Lab {
    app: Router,
    manager: Arc<Manager>,
    tasks: Arc<Tasks>,
    data: PathBuf,
    cookie: String,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Lab {
    async fn new() -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-downloads-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        Self::on(data).await
    }

    async fn on(data: PathBuf) -> Self {
        let (auth, password) = Auth::load(&data).unwrap();
        let tools = Tools { system: PathBuf::new(), img: PathBuf::new(), uefi: None, secure: None, swtpm: None, arm: Default::default(), confine: Default::default(), templates: Default::default() };
        let manager = Manager::new(data.clone(), data.join("backups"), tools, vec!["tcg".into()]).unwrap();
        manager.downloads.here.store(true, Ordering::Relaxed);
        let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
        let modules = Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) };
        let app = api::router(App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) }).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
        let mut lab = Self { app, manager, tasks, data, cookie: String::new() };
        if let Some(p) = password {
            let r = lab.send("POST", "/login", Some(json!({ "user": "admin", "password": p, "code": "" }))).await;
            lab.cookie = r.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().into();
        }
        lab
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> axum::response::Response {
        let r = Request::builder().method(method).uri(format!("/api{path}")).header("host", "localhost").header(api::CSRF_HEADER, "1").header("cookie", &self.cookie).header("content-type", "application/json");
        self.app.clone().oneshot(r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap()).await.unwrap()
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let r = self.send(method, path, body).await;
        let status = r.status().as_u16();
        let b = to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    async fn begin(&self, body: Value) {
        let (status, said) = self.call("POST", "/downloads", Some(body)).await;
        assert_eq!(status, 202, "{said}");
    }

    async fn item(&self, name: &str) -> Value {
        self.call("GET", "/downloads", None).await.1["items"].as_array().unwrap().iter().find(|i| i["name"] == name).cloned().unwrap_or_default()
    }

    async fn until(&self, name: &str, state: &str) -> Value {
        for _ in 0..1500 {
            let i = self.item(name).await;
            if i["state"] == state {
                return i;
            }
            assert!(state == "stopped" || i["state"] != "stopped", "{i}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{name} never was {state}: {}", self.item(name).await);
    }

    fn iso(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.data.join("iso").join(name)).ok()
    }
}

#[tokio::test]
async fn finds_the_published_sum_and_checks_it() {
    let good = disc(300_000, 1);
    let (body, list) = (good.clone(), format!("{}  other.iso\n{}  x.iso\n", "0".repeat(64), sum_of(&good)));
    let bsd = format!("SHA256 (install80.img) = {}\nSHA256 (install80.iso) = {}\n", "0".repeat(64), sum_of(&good));
    let site = Site::new(Arc::new(move |_, path, from| match path {
        "/x.iso" | "/install80.iso" => part(&body, from, usize::MAX),
        "/sha256" => Reply { head: format!("200 OK\r\ncontent-length: {}", bsd.len()), body: bsd.clone().into(), ..Default::default() },
        "/sha256sums" => Reply { head: format!("200 OK\r\ncontent-length: {}", list.len()), body: list.clone().into(), ..Default::default() },
        "/away" => Reply { head: "302 Found\r\nlocation: /x.iso\r\ncontent-length: 0".into(), ..Default::default() },
        "/round" => Reply { head: "302 Found\r\nlocation: /round\r\ncontent-length: 0".into(), ..Default::default() },
        "/page.iso" => Reply { head: "200 OK\r\ncontent-length: 21".into(), body: b"<!DOCTYPE html><html>".to_vec(), ..Default::default() },
        _ => missing(),
    })).await;
    let lab = Lab::new().await;
    let (status, seen) = lab.call("POST", "/downloads/look", Some(json!({ "url": site.url("/x.iso") }))).await;
    assert_eq!((status, &seen["name"], &seen["size"], &seen["encrypted"], &seen["resumes"]), (200, &json!("x.iso"), &json!(300_000), &json!(false), &json!(true)), "{seen}");
    assert_eq!((&seen["sum"]["sum"], &seen["sums"]), (&json!(sum_of(&good)), &json!(site.url("/SHA256SUMS"))));
    // There are servers that take many at once for an attack.
    let asked = site.asked.lock().unwrap().clone();
    assert!((2..=4).contains(&asked.len()), "the first one had it, and it was still looking: {asked:?}");
    // OpenBSD calls its list only by the kind of sum.
    let seen_bsd = lab.call("POST", "/downloads/look", Some(json!({ "url": site.url("/install80.iso") }))).await.1;
    assert_eq!((&seen_bsd["sum"]["sum"], &seen_bsd["sums"]), (&json!(sum_of(&good)), &json!(site.url("/SHA256"))));
    assert_eq!(lab.call("POST", "/downloads/look", Some(json!({ "url": site.url("/away") }))).await.1["size"], 300_000);
    for (path, said) in [("/round", "too many times"), ("/page.iso", "web page"), ("/none.iso", "no such file")] {
        let (status, e) = lab.call("POST", "/downloads/look", Some(json!({ "url": site.url(path) }))).await;
        assert!(status == 400 && e["error"].as_str().unwrap().contains(said), "{path}: {e}");
    }

    lab.begin(json!({ "url": site.url("/x.iso"), "name": "x.iso", "sums": seen["sums"] })).await;
    let i = lab.until("x.iso", "ready").await;
    assert_eq!((&i["done"], &i["sums"]), (&json!(300_000), &seen["sums"]));
    assert_eq!(lab.iso("x.iso").unwrap(), good);
    // Neither over it, nor without a sum if nobody says so, nor with one that is worth nothing.
    for bad in [json!({ "name": "x.iso", "sum": sum_of(&good) }), json!({ "name": "y.iso" }), json!({ "name": "y.iso", "sum": "a".repeat(32) }), json!({ "name": "../y.iso", "sum": sum_of(&good) }), json!({ "name": "y.iso", "unchecked": true })] {
        let mut b = bad.clone();
        b["url"] = json!(site.url("/x.iso"));
        assert!([400, 409].contains(&lab.call("POST", "/downloads", Some(b)).await.0), "{bad}");
    }
    // Its line goes with the file, and so the name is free.
    assert_eq!(lab.call("DELETE", "/isos/x.iso", None).await.0, 204);
    assert_eq!(lab.item("x.iso").await, Value::Null);
}

#[tokio::test]
async fn goes_on_after_a_cut_and_after_a_restart() {
    let good = disc(3 << 20, 2);
    let body = good.clone();
    // Each answer is cut after 700 kB, and some are errors. From the fifth on it goes silent.
    let open = Arc::new(AtomicBool::new(false));
    let all = open.clone();
    let site = Site::new(Arc::new(move |n, _, from| match n {
        1 => Reply { head: "503 Busy\r\ncontent-length: 0".into(), ..Default::default() },
        _ if all.load(Ordering::Relaxed) => part(&body, from, usize::MAX),
        0..5 => part(&body, from, 700_000),
        _ => Reply { hang: true, ..part(&body, from, 100_000) },
    })).await;
    let lab = Lab::new().await;
    lab.begin(json!({ "url": site.url("/x.iso"), "name": "x.iso", "sum": sum_of(&good) })).await;
    while site.asked.lock().unwrap().len() < 6 {
        assert!(lab.iso("x.iso").is_none(), "it has its name before it is whole");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let safe = lab.manager.downloads.item("x.iso").unwrap().safe;
    assert_eq!(safe, 2_800_000, "each piece goes after the one before");
    assert_eq!(lab.call("GET", "/isos", None).await.1, json!([]));
    assert_eq!(lab.call("PUT", "/isos/x.iso", Some(json!(1))).await.0, 409, "nobody takes its name meanwhile");

    // The server ends in the middle. What it had not written out for sure is not believed.
    let (data, cookie) = (lab.data.clone(), lab.cookie.clone());
    let copy = data.with_extension("again");
    std::fs::create_dir_all(copy.join("iso")).unwrap();
    std::fs::copy(data.join("downloads.json"), copy.join("downloads.json")).unwrap();
    let mut half = std::fs::read(data.join("iso/x.iso.fetch")).unwrap();
    half.truncate(safe as usize);
    half.extend([0; 5000]);
    std::fs::write(copy.join("iso/x.iso.fetch"), half).unwrap();
    std::fs::write(copy.join("iso/left.iso.fetch"), b"of nobody").unwrap();
    drop((lab, cookie));
    open.store(true, Ordering::Relaxed);
    let lab = Lab::on(copy).await;
    assert!(!lab.data.join("iso/left.iso.fetch").exists());
    lab.manager.follow_downloads(&lab.tasks);
    lab.until("x.iso", "ready").await;
    assert_eq!(lab.iso("x.iso").unwrap(), good);
    assert!(site.asked.lock().unwrap().last().unwrap().contains(&format!("range: bytes={safe}-")));
}

#[tokio::test]
async fn a_file_that_is_not_the_published_one_is_not_kept() {
    let (good, other) = (disc(200_000, 3), disc(200_000, 4));
    let (g, o) = (good.clone(), other.clone());
    // The mirror that goes on with it has another version. Then everything comes from the good one.
    let site = Site::new(Arc::new(move |n, path, from| match (path, n) {
        ("/mixed.iso", 0) => part(&g, from, 50_000),
        ("/mixed.iso", 1) => part(&o, from, usize::MAX),
        ("/mixed.iso", _) => part(&g, from, usize::MAX),
        ("/text.iso", _) => part(&[b'a'; 100_000], from, usize::MAX),
        _ => part(&o, from, usize::MAX),
    })).await;
    let lab = Lab::new().await;
    lab.begin(json!({ "url": site.url("/mixed.iso"), "name": "mixed.iso", "sum": sum_of(&good) })).await;
    lab.until("mixed.iso", "ready").await;
    assert_eq!((lab.iso("mixed.iso").unwrap(), site.count("/mixed.iso")), (good.clone(), 3));

    lab.begin(json!({ "url": site.url("/x.iso"), "name": "x.iso", "sum": sum_of(&good) })).await;
    let i = lab.until("x.iso", "stopped").await;
    assert!(i["problem"].as_str().unwrap().contains("not the published one"), "{i}");
    lab.begin(json!({ "url": site.url("/text.iso"), "name": "text.iso", "sum": sum_of(&[b'a'; 100_000]) })).await;
    assert!(lab.until("text.iso", "stopped").await["problem"].as_str().unwrap().contains("not the image of a disc"));
    lab.begin(json!({ "url": site.url("/d.qcow2"), "name": "d.qcow2", "sum": sum_of(&other) })).await;
    assert!(lab.until("d.qcow2", "stopped").await["problem"].as_str().unwrap().contains("not recognised"));
    let left: Vec<_> = ["iso", "import"].iter().flat_map(|d| std::fs::read_dir(lab.data.join(d)).unwrap()).map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["mixed.iso"], "nothing is left of the bad ones");
    // Forgotten, the name is free.
    assert_eq!(lab.call("DELETE", "/downloads/x.iso", None).await.0, 204);
    assert_eq!(lab.item("x.iso").await, Value::Null);
}

#[tokio::test]
async fn an_answer_without_an_end_is_not_taken_for_whole() {
    let good = disc(200_000, 5);
    let body = good.clone();
    let site = Site::new(Arc::new(move |_, _, _| Reply { head: "200 OK".into(), body: body.clone(), ..Default::default() })).await;
    let lab = Lab::new().await;
    // With its sum a cut is noticed; without it, it is refused (as if it came encrypted, which here it cannot).
    lab.begin(json!({ "url": site.url("/x.iso"), "name": "x.iso", "sum": sum_of(&good) })).await;
    lab.until("x.iso", "ready").await;
    lab.manager.downloads.change(|b| {
        let mut i = b.items["x.iso"].clone();
        (i.sum, i.step, i.safe, i.size) = (None, Step::Queued, 0, None);
        b.items.insert("y.iso".into(), i);
        Ok(())
    }).unwrap();
    let e = {
        let m = lab.manager.clone();
        let d = &m.downloads;
        let client = d.client().await.unwrap();
        // Without a sum nothing is asked without encryption.
        client.get(&Url::parse(&site.url("/y.iso")).unwrap(), &d.limits(false), &[]).await.err().unwrap().text()
    };
    assert!(e.contains("without encryption"), "{e}");
    let a = lab.manager.downloads.client().await.unwrap().get(&Url::parse(&site.url("/y.iso")).unwrap(), &lab.manager.downloads.limits(true), &[]).await.unwrap();
    assert!(!a.framed);
}

#[tokio::test]
async fn a_disk_cut_short_is_kept_only_if_it_is_what_was_published() {
    let lab = Lab::new().await;
    // A qcow2 of one cluster: the header, the tables, and what they name.
    let mut disk = vec![0u8; 6 << 16];
    disk[..8].copy_from_slice(b"QFI\xfb\0\0\0\x02");
    disk[20..24].copy_from_slice(&16u32.to_be_bytes());
    disk[24..32].copy_from_slice(&(1u64 << 30).to_be_bytes());
    disk[36..40].copy_from_slice(&2u32.to_be_bytes());
    disk[40..48].copy_from_slice(&(3u64 << 16).to_be_bytes());
    disk[48..56].copy_from_slice(&(1u64 << 16).to_be_bytes());
    disk[56..60].copy_from_slice(&1u32.to_be_bytes());
    disk[1 << 16..(1 << 16) + 8].copy_from_slice(&(2u64 << 16).to_be_bytes());
    disk[3 << 16..(3 << 16) + 8].copy_from_slice(&((1u64 << 63) | (4 << 16)).to_be_bytes());
    disk[4 << 16..(4 << 16) + 8].copy_from_slice(&((1u64 << 63) | (5 << 16)).to_be_bytes());
    let cut = disk[..disk.len() - 4096].to_vec();
    let (whole, short) = (disk.clone(), cut.clone());
    let site = Site::new(Arc::new(move |_, path, from| part(if path == "/whole.qcow2" { &whole } else { &short }, from, usize::MAX))).await;
    for (name, body) in [("whole.qcow2", &disk), ("short.qcow2", &cut)] {
        lab.begin(json!({ "url": site.url(&format!("/{name}")), "name": name, "sum": sum_of(body) })).await;
        lab.until(name, "ready").await;
    }
    // The same two, when nobody knows their sum.
    let m = &lab.manager;
    let mut ends = vec![];
    for (name, from) in [("whole2.qcow2", "whole.qcow2"), ("short2.qcow2", "short.qcow2")] {
        std::fs::copy(m.import_dir().join(from), partial(m, name)).unwrap();
        m.downloads.change(|b| {
            let mut i = b.items[from].clone();
            (i.sum, i.step) = (None, Step::Downloading);
            b.items.insert(name.into(), i);
            Ok(())
        }).unwrap();
        ends.push(m.finish_image(name, &Arc::default()).await.map_err(Fail::text));
    }
    assert!(ends[0].is_ok(), "{ends:?}");
    assert!(ends[1].as_ref().unwrap_err().starts_with("It was not kept: ") && ends[1].as_ref().unwrap_err().contains("4 KiB"), "{ends:?}");
    assert!(m.import_dir().join("whole2.qcow2").exists() && !m.import_dir().join("short2.qcow2").exists() && !partial(m, "short2.qcow2").exists());
}

#[tokio::test]
async fn cancelling_leaves_nothing() {
    let body = disc(200_000, 6);
    let site = Site::new(Arc::new(move |_, _, from| Reply { hang: true, ..part(&body, from, 100_000) })).await;
    let lab = Lab::new().await;
    lab.begin(json!({ "url": site.url("/x.iso"), "name": "x.iso", "sum": "0".repeat(64) })).await;
    while lab.item("x.iso").await["done"] != 100_000 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(lab.call("DELETE", "/downloads/x.iso", None).await.0, 204);
    while lab.item("x.iso").await != Value::Null {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(std::fs::read_dir(lab.data.join("iso")).unwrap().count(), 0);
    assert_eq!(lab.call("DELETE", "/downloads/x.iso", None).await.0, 404);
}

/// Whoever may only bring images must not reach with it what they cannot reach themselves.
#[tokio::test]
async fn never_asks_this_node_nor_the_inside_unless_it_was_allowed() {
    let site = Site::new(Arc::new(|_, _, _| missing())).await;
    let lab = Lab::new().await;
    lab.manager.downloads.here.store(false, Ordering::Relaxed);
    let port = site.at.port();
    let look = async |url: String| lab.call("POST", "/downloads/look", Some(json!({ "url": url }))).await;
    let mut inside = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}"), format!("[::ffff:127.0.0.1]:{port}"), "169.254.169.254:80".into(), "10.255.255.1:80".into(), "0.0.0.0:80".into()];
    // The one that this computer has in its network.
    let own = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr())).map(|a| a.ip());
    if let Ok(ip) = own {
        assert!(net::is_self(ip));
        inside.push(format!("{ip}:{port}"));
    }
    assert!(net::is_self([127, 0, 0, 1].into()) && !net::is_self([192, 0, 2, 1].into()));
    for p in &inside {
        let (status, a) = look(format!("http://{p}/x.iso")).await;
        assert_eq!(status, 200, "{p}: {a}");
        assert!(a["inside"].is_string() && a.as_object().unwrap().keys().all(|k| ["inside", "never"].contains(&k.as_str())), "{p}: {a}");
        if let Ok(ip) = p.rsplit_once(':').unwrap().0.trim_matches(['[', ']']).parse() {
            assert_eq!(a["never"] == true, net::is_self(ip), "{p}: {a}");
        }
    }
    // Allowed or not, never this node nor where clouds keep their credentials.
    let places: Vec<String> = inside.iter().filter(|p| !p.contains("::ffff")).cloned().collect();
    assert_eq!(lab.call("PUT", "/downloads/inside", Some(json!({ "places": places }))).await.0, 204);
    for p in places.iter().filter(|p| !p.starts_with("10.")) {
        assert!(look(format!("http://{p}/x.iso")).await.1["inside"].is_string(), "{p}");
    }
    assert_eq!(site.asked.lock().unwrap().len(), 0, "it was not even called");
    for bad in ["nas", "nas:0", "nas:99999", "http://nas:80", "a b:80", "nas:80/x", "u@nas:80", "NAS:80"] {
        assert_eq!(lab.call("PUT", "/downloads/inside", Some(json!({ "places": [bad] }))).await.0, 400, "{bad}");
    }
    for bad in ["file:///etc/passwd", "https://a:b@example.com/x.iso", "ftp://example.com/x.iso", "x.iso", ""] {
        assert_eq!(look(bad.into()).await.0, 400, "{bad}");
    }
}

/// A public server cannot send it inside with a redirect: each one is looked at like the first.
#[tokio::test]
async fn a_redirect_is_looked_at_like_the_first_address() {
    let inner = Site::new(Arc::new(|_, _, _| part(&disc(100_000, 7), None, usize::MAX))).await;
    let to = inner.url("/secret.iso");
    let outer = Site::new(Arc::new(move |_, _, _| Reply { head: format!("302 Found\r\nlocation: {to}\r\ncontent-length: 0"), ..Default::default() })).await;
    let client = Client::new().unwrap();
    let url = Url::parse(&outer.url("/x.iso")).unwrap();
    // As if the first one were public: only what comes after is refused.
    let mut limits = Limits { plain: true, here: true, ..Default::default() };
    assert_eq!(client.get(&url, &limits, &[]).await.ok().unwrap().url.path(), "/secret.iso");
    limits.only = Some(place(&url));
    let e = client.get(&url, &limits, &[]).await.err().unwrap();
    assert!(matches!(&e, Fail::Itself(p) if *p == place(&Url::parse(&inner.url("/")).unwrap())), "{e:?}");
    assert_eq!(inner.asked.lock().unwrap().len(), 1);
}

#[test]
fn an_address_without_encryption_is_tried_with_it_first() {
    let better = |from: &str, to: &str| encrypted(&Url::parse(from).unwrap(), &Url::parse(to).unwrap()).map(String::from);
    assert_eq!(better("https://a.example/x.iso", "http://b.example/y.iso?z=1").as_deref(), Some("https://b.example/y.iso?z=1"));
    assert_eq!(better("https://a.example/x.iso", "http://b.example:80/y.iso").as_deref(), Some("https://b.example/y.iso"));
    // Whoever wrote it without encryption gets it so, and on a port of its own there may be nothing else.
    for (from, to) in [("http://a.example/x.iso", "http://a.example/y.iso"), ("https://a.example/x.iso", "http://a.example:8080/y.iso"), ("https://a.example/x.iso", "https://a.example/y.iso")] {
        assert_eq!(better(from, to), None, "{from} {to}");
    }
}

#[test]
fn knows_what_it_is_from_its_beginning() {
    assert_eq!(kind(&disc(HEAD, 0)).unwrap(), Some(".iso"));
    assert_eq!(kind(b"QFI\xfb\0\0\0\x03").unwrap(), Some(".qcow2"));
    assert_eq!(kind(b"").unwrap(), None);
    for bad in [&b"  \n<!DOCTYPE html>"[..], b"<HTML>", b"\xfd7zXZ\0", b"PK\x03\x04"] {
        assert!(kind(bad).is_err());
    }
    assert_eq!(tidy(".. a  b/(c).iso"), "a_b_c_.iso");
}
