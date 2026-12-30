//! A repository through the network, with everything that the network does to it.

#[path = "../../oxhive-backup/tests/common/mod.rs"]
mod common;

use common::*;
use oxhive_backup::{Backup, Bucket, CHUNK, Meta, Repo, Selection, Synced, try_key};
use oxhive_far::{Far, Keys, May, tls};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// Cables between here and the storage, which can be cut.
#[derive(Default)]
struct Cable {
    /// Each connection breaks at some point before so many bytes. 0 is never.
    breaks: AtomicU64,
    down: AtomicBool,
    passed: AtomicU64,
    /// Of those, what came from the storage.
    came: AtomicU64,
    broken: AtomicU64,
    /// One byte of each so many that go there changes on the way. 0 is none.
    flips: AtomicU64,
    /// Milliseconds that everything takes in each direction.
    delay: AtomicU64,
}

fn cable(to: SocketAddr) -> (SocketAddr, Arc<Cable>) {
    let (l, c) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(Cable::default()));
    let (at, state) = (l.local_addr().unwrap(), c.clone());
    std::thread::spawn(move || {
        for (n, near) in l.incoming().enumerate() {
            let near = near.unwrap();
            if state.down.load(SeqCst) {
                continue;
            }
            let Ok(far) = TcpStream::connect(to) else { continue };
            // Not always at the same point, and also inside an answer.
            let luck = blake3::hash(&(n as u64).to_le_bytes()).as_bytes()[..8].iter().fold(0u64, |a, b| a << 8 | u64::from(*b));
            let count = Arc::new(AtomicU64::new(0));
            for (back, (mut a, b)) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)].into_iter().enumerate() {
                let (state, count) = (state.clone(), count.clone());
                let _ = b.set_nodelay(true);
                let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
                let mut out = b.try_clone().unwrap();
                std::thread::spawn(move || {
                    for (at, part) in rx {
                        std::thread::sleep(at.saturating_duration_since(Instant::now()));
                        if out.write_all(&part).is_err() {
                            break;
                        }
                    }
                    let _ = out.shutdown(Shutdown::Write);
                });
                std::thread::spawn(move || {
                    // Also those that were open before.
                    let breaks = |sum: u64| match state.breaks.load(SeqCst) { 0 => false, most => sum > luck % most };
                    let mut buf = [0; 16 << 10];
                    while let Ok(n @ 1..) = a.read(&mut buf) {
                        let sum = count.fetch_add(n as u64, SeqCst) + n as u64;
                        state.passed.fetch_add(n as u64, SeqCst);
                        let flips = state.flips.load(SeqCst);
                        if flips > 0 && back == 0 && (sum - n as u64) / flips != sum / flips {
                            buf[n / 2] ^= 4;
                        }
                        state.came.fetch_add(n as u64 * back as u64, SeqCst);
                        if state.down.load(SeqCst) || breaks(sum) {
                            state.broken.fetch_add(1, SeqCst);
                            let _ = (a.shutdown(Shutdown::Both), b.shutdown(Shutdown::Both));
                            return;
                        }
                        if tx.send((Instant::now() + Duration::from_millis(state.delay.load(SeqCst)), buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    (at, c)
}

struct Lab {
    /// Files that say how to get there, and the folder of the storage.
    d: Dir,
    cable: Arc<Cable>,
    at: SocketAddr,
    _rt: tokio::runtime::Runtime,
}

impl Lab {
    fn new(name: &str) -> Self {
        let d = Dir::new(&format!("far-{name}"));
        std::fs::create_dir_all(d.0.join("far")).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let keys = Keys::open(&d.0.join("far")).unwrap();
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let real = l.local_addr().unwrap();
        rt.spawn(async move { tls::serve(l, Far::new(keys), None).await });
        let (at, cable) = cable(real);
        Self { d, cable, at, _rt: rt }
    }

    fn bucket(&self, may: May) -> Bucket {
        let k = Keys::open(&self.d.0.join("far")).unwrap().add("copies", may, None).unwrap();
        Bucket { url: format!("http://{}", self.at), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, limit_back: None, ca: None, lock_days: None }
    }

    /// The file that says how to get there, with a new key.
    fn place(&self, may: May) -> PathBuf {
        let file = self.d.0.join(format!("place-{}.json", self.d.0.read_dir().unwrap().count()));
        std::fs::write(&file, serde_json::to_vec(&self.bucket(may)).unwrap()).unwrap();
        file
    }

    /// The same files, seen from the other side.
    fn there(&self) -> PathBuf {
        self.d.0.join("far/copies/node")
    }
}

fn sync(a: &Repo, b: &Repo) -> anyhow::Result<Synced> {
    let s = a.sync(b, &Selection::default(), &mut |_| Ok(()))?;
    assert!(s.failed.is_empty(), "{:?}", s.failed);
    Ok(s)
}

fn save_as(r: &Repo, owner: &str, data: &[u8]) -> Backup {
    r.create(Meta { owner: owner.into(), ..meta() }, vec![source(data)], &mut |_| Ok(())).unwrap()
}

fn chunks_in(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("chunks")).map_or(0, |d| d.map(|s| std::fs::read_dir(s.unwrap().path()).unwrap().count()).sum())
}

#[test]
fn a_repository_far_away_is_like_any_other() {
    let lab = Lab::new("same");
    let here = Dir::new("far-same-here");
    let (a, place) = (encrypted(&here.0, "a"), lab.place(May::All));
    assert!(error(Repo::open_existing(&place, Some(&secret("b")))).contains("not a backup repository"));
    assert!(error(Repo::open(&place)).contains("must be encrypted"));
    let b = Repo::create_encrypted(&place, &secret("b"), &recovery().0, CHEAP).unwrap();
    assert!(error(Repo::create_encrypted(&place, &secret("c"), &recovery().0, CHEAP)).contains("already"));
    let mut data = noise(12, 1);
    data[CHUNK..3 * CHUNK].fill(0);
    data.extend([7; 1234]);
    save_as(&a, "100", &data);
    let s = sync(&a, &b).unwrap();
    assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);
    assert_eq!(verify(&b, &s.copied[0].id), 0);
    assert_eq!((sync(&a, &b).unwrap().already, sync(&a, &b).unwrap().added), (1, 0));
    // Made there directly, protected, deleted and cleaned.
    let c = save_as(&b, "101", &noise(3, 2));
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 86400;
    b.protect(&c.id, until).unwrap();
    assert!(error(b.delete(&c.id)).contains("cannot be deleted"));
    let e = save_as(&b, "102", &noise(4, 3));
    let before = chunks_in(&lab.there());
    b.delete(&e.id).unwrap();
    // Its locks go away on their own, a moment later.
    let start = Instant::now();
    let freed = loop {
        match b.clean().unwrap() {
            Some(n) => break n,
            None => assert!(start.elapsed() < Duration::from_secs(20)),
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(freed > 4 * CHUNK as u64 && before - chunks_in(&lab.there()) == 5, "{freed}");
    // The other side opens it as a folder, and it is whole.
    for d in ["tmp", "verified", "guards"] {
        let _ = std::fs::remove_dir_all(lab.there().join(d));
    }
    let direct = Repo::open_existing(&lab.there(), Some(&secret("b"))).unwrap();
    for l in direct.list().unwrap().0 {
        assert_eq!(verify(&direct, &l.backup.id), 0);
    }
    assert_eq!(direct.list().unwrap().0.len(), 2);
    // Each side reads what the other writes there.
    direct.put_note("ours-ready", &1).unwrap();
    assert_eq!(b.note::<u32>("ours-ready").unwrap(), Some(1));
}

/// What was damaged there is found, and the next copy repairs it, also with a key that only adds.
#[test]
fn what_is_damaged_there_is_repaired() {
    for may in [May::Add, May::All] {
        let lab = Lab::new("damaged");
        let here = Dir::new("far-damaged-here");
        let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(may), &secret("b"), &recovery().0, CHEAP).unwrap());
        let data = noise(6, 4);
        save_as(&a, "100", &data);
        let copy = sync(&a, &b).unwrap().copied.remove(0);
        let mut large = vec![];
        for s in std::fs::read_dir(lab.there().join("chunks")).unwrap() {
            large.extend(std::fs::read_dir(s.unwrap().path()).unwrap().map(|f| f.unwrap().path()).filter(|p| p.metadata().unwrap().len() > 1 << 19));
        }
        flip(&large[0], 1000);
        std::fs::remove_file(&large[1]).unwrap();
        // Without the network nothing is said of it.
        lab.cable.down.store(true, SeqCst);
        assert!(b.verify(&copy.id, &mut |_| Ok(())).is_err());
        lab.cable.down.store(false, SeqCst);
        assert!(!lab.there().join("damaged").exists());
        assert_eq!(verify(&b, &copy.id), 2);
        let seen = || b.list().unwrap().0[0].verified.as_ref().map(|v| v.damaged);
        assert_eq!(seen(), Some(2));
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(sync(&a, &b).unwrap().repaired, std::slice::from_ref(&copy.id));
        assert_eq!(seen(), None, "nobody has read it since");
        assert_eq!(verify(&b, &copy.id), 0);
        assert_eq!(b.read_all(&copy.disks[0]).unwrap(), data);
        assert_eq!(lab.there().join("kept").exists(), may == May::Add);
    }
}

#[test]
fn with_a_key_that_adds_nobody_deletes() {
    let lab = Lab::new("adds");
    let here = Dir::new("far-adds-here");
    let (adds, all) = (lab.bucket(May::Add), lab.bucket(May::All));
    let p = try_key(&adds).unwrap();
    assert!(!p.deletes && !p.replaces, "{p:?}");
    let p = try_key(&all).unwrap();
    assert!(p.deletes && p.replaces, "{p:?}");
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(May::Add), &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(4, 5);
    save_as(&a, "100", &data);
    let copy = sync(&a, &b).unwrap().copied.remove(0);
    let before = chunks_in(&lab.there());
    assert!(error(b.delete(&copy.id)).contains("cannot delete"));
    let _ = b.clean();
    assert_eq!(chunks_in(&lab.there()), before);
    assert_eq!((b.list().unwrap().0.len(), verify(&b, &copy.id)), (1, 0));
    // A key that is not known, one with another secret, and one that was removed.
    for (i, bad) in [Bucket { key: "NOBODY".into(), ..adds.clone() }, Bucket { secret: "x".into(), ..adds.clone() }, Bucket { bucket: "other".into(), ..adds.clone() }].iter().enumerate() {
        assert!(try_key(bad).is_err(), "{i}");
    }
    Keys::open(&lab.d.0.join("far")).unwrap().remove(&adds.key).unwrap();
    assert!(try_key(&adds).is_err());
}

/// As some storages behave: one looks for what must not be there and says that it is missing, and
/// one ignores the condition without a word.
#[test]
fn storages_without_conditional_writes_serve_too() {
    use axum::{Router, extract::Request, http::{Method, StatusCode}, middleware::{Next, from_fn}, response::IntoResponse};
    for ignores in [false, true] {
        let d = Dir::new("far-odd");
        std::fs::create_dir_all(&d.0).unwrap();
        let keys = Keys::open(&d.0.join("far")).unwrap();
        let k = keys.add("copies", May::All, None).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let (port, root) = (l.local_addr().unwrap().port(), d.0.join("far"));
        let odd = from_fn(move |req: Request, next: Next| {
            let file = root.join(req.uri().path().trim_start_matches('/'));
            async move {
                if req.method() == Method::PUT && req.headers().contains_key("if-none-match") {
                    assert!(req.headers().contains_key("x-amz-checksum-sha256"));
                    if ignores {
                        let _ = std::fs::remove_file(&file);
                    } else if !file.exists() {
                        return (StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response();
                    }
                }
                next.run(req).await
            }
        });
        let app = Router::new().fallback(oxhive_far::handle).with_state(Far::new(keys)).layer(odd);
        rt.spawn(async move { axum::serve(l, app).await });
        let bucket = Bucket { url: format!("http://127.0.0.1:{port}"), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, limit_back: None, ca: None, lock_days: None };
        assert!(try_key(&bucket).unwrap().deletes);
        let place = d.0.join("place.json");
        std::fs::write(&place, serde_json::to_vec(&bucket).unwrap()).unwrap();
        // Two at once: at most one believes that it made it, and what is there is of that one.
        let one = |name: &'static str| {
            let place = place.clone();
            std::thread::spawn(move || Repo::create_encrypted(&place, &secret(name), &recovery().0, CHEAP).is_ok())
        };
        let (x, y) = (one("x"), one("y"));
        let made = [("x", x.join().unwrap()), ("y", y.join().unwrap())];
        assert!(made.iter().filter(|m| m.1).count() <= 1, "{ignores}: {made:?}");
        let who = made.iter().find(|m| m.1).map_or_else(|| ["x", "y"].into_iter().find(|n| Repo::open_existing(&place, Some(&secret(n))).is_ok()).unwrap(), |m| m.0);
        let (a, b) = (encrypted(&d.0.join("here"), "a"), Repo::open_existing(&place, Some(&secret(who))).unwrap());
        let data = noise(5, 15);
        save_as(&a, "100", &data);
        let copy = sync(&a, &b).unwrap().copied.remove(0);
        assert!(verify(&b, &copy.id) == 0 && b.read_all(&copy.disks[0]).unwrap() == data);
        assert_eq!(sync(&a, &b).unwrap().already, 1);
    }
}

/// Somebody has to know that it is the storage that is slow.
#[test]
fn what_had_to_go_again_is_counted() {
    use axum::{Router, extract::Request, http::{Method, StatusCode}, middleware::{Next, from_fn}, response::IntoResponse};
    let d = Dir::new("far-again");
    std::fs::create_dir_all(&d.0).unwrap();
    let keys = Keys::open(&d.0.join("far")).unwrap();
    let k = keys.add("copies", May::All, None).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = l.local_addr().unwrap().port();
    // Three chunks, once each.
    let refused = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
    let busy = from_fn(move |req: Request, next: Next| {
        let refused = refused.clone();
        async move {
            let path = req.uri().path().to_string();
            if req.method() == Method::PUT && path.contains("/chunks/") && { let mut r = refused.lock().unwrap(); r.len() < 3 && r.insert(path) } {
                let _ = axum::body::to_bytes(req.into_body(), 64 << 20).await;
                return (StatusCode::SERVICE_UNAVAILABLE, "<Error><Code>SlowDown</Code></Error>").into_response();
            }
            next.run(req).await
        }
    });
    let app = Router::new().fallback(oxhive_far::handle).with_state(Far::new(keys)).layer(busy);
    rt.spawn(async move { axum::serve(l, app).await });
    let bucket = Bucket { url: format!("http://127.0.0.1:{port}"), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, limit_back: None, ca: None, lock_days: None };
    let place = d.0.join("place.json");
    std::fs::write(&place, serde_json::to_vec(&bucket).unwrap()).unwrap();
    let (a, b) = (encrypted(&d.0.join("here"), "a"), Repo::create_encrypted(&place, &secret("b"), &recovery().0, CHEAP).unwrap());
    save_as(&a, "100", &noise(8, 16));
    let s = sync(&a, &b).unwrap();
    assert_eq!((s.again, s.resent().unwrap().split(':').next().unwrap()), (3, "3 pieces were sent again"));
    save_as(&a, "100", &noise(8, 17));
    let s = sync(&a, &b).unwrap();
    assert!(s.added > 0 && s.again == 0 && s.resent().is_none());
}

/// Connections that break everywhere, many times: in the end everything is there, and at no moment
/// was there a backup that is not whole.
#[test]
fn a_network_that_breaks_all_the_time_loses_nothing() {
    let lab = Lab::new("breaks");
    let here = Dir::new("far-breaks-here");
    let (a, place) = (encrypted(&here.0, "a"), lab.place(May::All));
    let b = Repo::create_encrypted(&place, &secret("b"), &recovery().0, CHEAP).unwrap();
    let all: Vec<_> = (0..4).map(|i| { let data = noise(20, 50 + i); save_as(&a, &format!("10{i}"), &data); data }).collect();
    lab.cable.breaks.store(6 << 20, SeqCst);
    let direct = Repo::open_existing(&lab.there(), Some(&secret("b"))).unwrap();
    let mut tries = 0;
    while sync(&a, &b).is_err() {
        tries += 1;
        assert!(tries < 60);
        for l in direct.list().unwrap().0 {
            assert_eq!(verify(&direct, &l.backup.id), 0, "one that is not whole was listed");
        }
    }
    println!("{tries} failed tries, {} broken cables", lab.cable.broken.load(SeqCst));
    assert!(lab.cable.broken.load(SeqCst) > 10);
    let (list, bad) = b.list().unwrap();
    assert!(list.len() == 4 && bad.is_empty());
    for l in list {
        let i: usize = l.backup.meta.owner[2..].parse().unwrap();
        assert_eq!(b.read_all(&l.backup.disks[0]).unwrap(), all[i]);
    }
}

/// The cable is pulled in the middle. When it is back, only what was missing goes.
#[test]
fn it_goes_on_from_where_it_was() {
    let lab = Lab::new("resume");
    let here = Dir::new("far-resume-here");
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(May::Add), &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(40, 6);
    save_as(&a, "100", &data);
    let e = a.sync(&b, &Selection::default(), &mut |s| { if s.done >= 30 << 20 { lab.cable.down.store(true, SeqCst); } Ok(()) }).unwrap_err();
    assert!(format!("{e:#}").contains("cannot be reached"), "{e:#}");
    let direct = Repo::open_existing(&lab.there(), Some(&secret("b"))).unwrap();
    let there = chunks_in(&lab.there());
    assert!(direct.list().unwrap().0.is_empty() && there >= 20, "{there}");
    lab.cable.down.store(false, SeqCst);
    let before = lab.cable.passed.load(SeqCst);
    let s = sync(&a, &b).unwrap();
    let passed = lab.cable.passed.load(SeqCst) - before;
    // 40 chunks and their index. None that is there goes again: only those that were halfway, which
    // are not counted as being there. The rest is the list of what there is.
    println!("{there} chunks were there, and {} MiB more went", passed >> 20);
    assert!(passed < (41 - there as u64 + 3) << 20, "{passed}");
    assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);
}

/// The program itself, which can be killed, at a port that it keeps.
struct Server(std::process::Child);

impl Server {
    fn new(dir: &Path, port: u16) -> Self {
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_oxhive-far")).arg("--dir").arg(dir).args(["serve", "--plain-http", "--listen", &format!("127.0.0.1:{port}")])
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let start = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(20), "it does not listen");
            std::thread::sleep(Duration::from_millis(10));
        }
        Self(child)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = (self.0.kill(), self.0.wait());
    }
}

/// Not a test: the process that the next one kills. It sends what is missing, and ends.
#[test]
#[ignore = "only run by the one that kills it"]
fn child_that_sends() {
    let Some(dir) = std::env::var_os("OXHIVE_TEST_SENDS").map(PathBuf::from) else { return };
    let to = Repo::open_existing(&dir.join("place.json"), Some(&secret("b"))).unwrap();
    sync(&encrypted(&dir, "a"), &to).unwrap();
}

/// Both sides, by turns, with `kill -9`. At no moment is there a backup that is not whole.
#[test]
fn killed_at_any_moment_on_either_side_it_loses_nothing() {
    let d = Dir::new("far-killed");
    let (here, there) = (d.0.join("here"), d.0.join("there"));
    std::fs::create_dir_all(&here).unwrap();
    let k = Keys::open(&there).unwrap().add("copies", May::Add, None).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut server = Server::new(&there, port);
    let bucket = Bucket { url: format!("http://127.0.0.1:{port}"), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: Some(20 << 10), limit_back: None, ca: None, lock_days: None };
    std::fs::write(here.join("place.json"), serde_json::to_vec(&bucket).unwrap()).unwrap();
    drop(Repo::create_encrypted(&here.join("place.json"), &secret("b"), &recovery().0, CHEAP).unwrap());
    let a = encrypted(&here, "a");
    let far = there.join("copies/node");
    let mut all = vec![];
    let (mut client, mut storage, mut late) = (0, 0, 0);
    for turn in 0..30u64 {
        let data = noise(8, 900 + turn);
        all.push((save_as(&a, &format!("{}", 100 + turn), &data).id, data));
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["child_that_sends", "--exact", "--ignored"]).env("OXHIVE_TEST_SENDS", &here)
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let (before, start) = (chunks_in(&far), Instant::now());
        while chunks_in(&far) == before && child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(turn * 8));
        late += u32::from(child.try_wait().unwrap().is_some());
        if turn % 2 == 0 {
            client += 1;
            let _ = (child.kill(), child.wait());
        } else {
            storage += 1;
            drop(server);
            std::thread::sleep(Duration::from_millis(turn * 20));
            server = Server::new(&there, port);
            // It waited for it, and ends by itself.
            assert!(child.wait().unwrap().success(), "turn {turn}");
            assert_eq!(std::fs::read_dir(there.join("copies/.tmp")).unwrap().count(), 0, "turn {turn}: what was arriving is deleted");
        }
        let direct = Repo::open_existing(&far, Some(&secret("b"))).unwrap();
        let (list, bad) = direct.list().unwrap();
        assert!(bad.is_empty(), "turn {turn}: {bad:?}");
        for l in list.iter().rev().take(3) {
            assert_eq!(verify(&direct, &l.backup.id), 0, "turn {turn}: one that is not whole was listed");
        }
    }
    println!("{client} deaths of who sends, {storage} of who keeps, {late} when all was sent");
    assert!(late < 10, "nearly always in the middle");
    let to = Repo::open_existing(&here.join("place.json"), Some(&secret("b"))).unwrap();
    sync(&a, &to).unwrap();
    let list = to.list().unwrap().0;
    assert_eq!(list.len(), all.len());
    for (id, data) in &all {
        let owner = &a.get(id).unwrap().meta.owner;
        let copy = list.iter().find(|l| l.backup.meta.owner == *owner).unwrap();
        assert_eq!(&to.read_all(&copy.backup.disks[0]).unwrap(), data, "{owner}");
    }
}

/// Without HTTPS, what a bad cable changes is noticed on the other side and sent again.
#[test]
fn what_changes_on_the_way_is_not_kept() {
    let lab = Lab::new("flips");
    let here = Dir::new("far-flips-here");
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(May::Add), &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(40, 12);
    save_as(&a, "100", &data);
    lab.cable.flips.store(3_000_017, SeqCst);
    let mut tries = 0;
    while let Err(e) = sync(&a, &b) {
        tries += 1;
        println!("{e:#}");
        assert!(tries < 40);
    }
    lab.cable.flips.store(0, SeqCst);
    println!("{tries} failed tries");
    let l = b.list().unwrap().0.remove(0).backup;
    assert_eq!((verify(&b, &l.id), b.read_all(&l.disks[0]).unwrap() == data), (0, true));
    assert!(!lab.there().join("damaged").exists());
}

/// Its space ends halfway. That is said, nothing is half there, and it goes on when there is more.
#[test]
fn a_full_storage_says_so_and_goes_on_later() {
    let lab = Lab::new("full");
    let here = Dir::new("far-full-here");
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(May::Add), &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(40, 13);
    save_as(&a, "100", &data);
    let file = lab.d.0.join("far/keys.json");
    let good = std::fs::read(&file).unwrap();
    let mut keys: serde_json::Value = serde_json::from_slice(&good).unwrap();
    keys.as_array_mut().unwrap().iter_mut().for_each(|k| k["most_gib"] = 0.into());
    let e = a.sync(&b, &Selection::default(), &mut |s| { if s.done == 20 << 20 { replace(&file, keys.to_string().as_bytes()); } Ok(()) }).unwrap_err();
    assert!(format!("{e:#}").contains("no space left"), "{e:#}");
    let direct = Repo::open_existing(&lab.there(), Some(&secret("b"))).unwrap();
    let there = chunks_in(&lab.there());
    assert!(direct.list().unwrap().0.is_empty() && there >= 8, "{there}");
    replace(&file, &good);
    let s = sync(&a, &b).unwrap();
    assert!(b.read_all(&s.copied[0].disks[0]).unwrap() == data);
}

/// Whole or not at all, like the program does.
fn replace(file: &Path, data: &[u8]) {
    let new = file.with_extension("new");
    std::fs::write(&new, data).unwrap();
    std::fs::rename(new, file).unwrap();
}

/// What two processes change at once is all there: a removed key does not come back.
#[test]
fn keys_are_changed_by_one_at_a_time() {
    let d = Dir::new("far-at-once");
    let run = |args: &[&str]| std::process::Command::new(env!("CARGO_BIN_EXE_oxhive-far")).arg("--dir").arg(&d.0).args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
    let keys = Keys::open(&d.0).unwrap();
    let (old, stays) = (keys.add("old", May::All, None).unwrap(), keys.add("stays", May::Add, None).unwrap());
    // The bad moment: somebody has read the list and has not written it yet.
    let held = std::fs::File::options().write(true).open(d.0.join("keys.lock")).unwrap();
    held.lock().unwrap();
    let mut all = [run(&["remove-key", &old.key]), run(&["add-key", "new"])];
    std::thread::sleep(Duration::from_millis(1500));
    assert!(all.iter_mut().all(|c| c.try_wait().unwrap().is_none()), "they wait");
    drop(held);
    assert!(all.iter_mut().all(|c| c.wait().unwrap().success()));
    let buckets = || {
        let mut b: Vec<_> = keys.list().unwrap().into_iter().map(|k| k.bucket).collect();
        b.sort();
        b
    };
    assert_eq!(buckets(), ["new", "stays"]);
    // And many without anybody ordering them.
    let gone = run(&["remove-key", &stays.key]);
    let names: Vec<_> = (0..12).map(|n| format!("many{n:02}")).collect();
    let many: Vec<_> = names.iter().map(|n| run(&["add-key", n, "--name", "127.0.0.1"])).chain([gone]).collect();
    assert!(many.into_iter().all(|mut c| c.wait().unwrap().success()));
    assert_eq!(buckets(), [names, vec!["new".into()]].concat());
}

/// The list of keys is empty, half written or gone for a while. That is not a bad key: the copy
/// waits and ends.
#[test]
fn keys_that_cannot_be_read_are_not_bad_keys() {
    let lab = Lab::new("unread");
    let here = Dir::new("far-unread-here");
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&lab.place(May::Add), &secret("b"), &recovery().0, CHEAP).unwrap());
    let file = lab.d.0.join("far/keys.json");
    let good = std::fs::read(&file).unwrap();
    let key = serde_json::from_slice::<serde_json::Value>(&good).unwrap()[0]["key"].as_str().unwrap().to_string();
    // Signed by nobody, but with a key to look for.
    let status = || {
        let mut c = TcpStream::connect(lab.at).unwrap();
        write!(c, "GET /copies HTTP/1.1\r\nhost: x\r\nconnection: close\r\nx-amz-date: 20260101T000000Z\r\nx-amz-content-sha256: 0\r\nauthorization: AWS4-HMAC-SHA256 Credential={key}/20260101/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature=0\r\n\r\n").unwrap();
        let mut all = String::new();
        c.read_to_string(&mut all).unwrap();
        all.split(' ').nth(1).unwrap().to_string()
    };
    for (n, bad) in [Some(&good[..0]), Some(&good[..good.len() / 2]), None].into_iter().enumerate() {
        assert_eq!(status(), "403");
        let data = noise(3, 30 + n as u64);
        save_as(&a, &n.to_string(), &data);
        match bad {
            Some(b) => std::fs::write(&file, b).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        assert_eq!(status(), "503", "case {n}");
        std::thread::scope(|s| {
            let copy = s.spawn(|| sync(&a, &b));
            std::thread::sleep(Duration::from_millis(1500));
            assert!(!copy.is_finished(), "case {n}: it waits");
            replace(&file, &good);
            assert_eq!(copy.join().unwrap().unwrap().copied.len(), 1, "case {n}");
        });
    }
}

/// The first header arrives and the last step does not.
#[test]
fn a_repository_that_was_being_created_is_finished_by_whoever_opens_it() {
    let lab = Lab::new("created");
    let place = lab.place(May::Add);
    drop(Repo::create_encrypted(&place, &secret("b"), &recovery().0, CHEAP).unwrap());
    std::fs::remove_file(lab.there().join("format.json")).unwrap();
    assert!(Repo::open_existing(&place, Some(&secret("other"))).is_err() && !lab.there().join("format.json").exists());
    let b = Repo::open_existing(&place, Some(&secret("b"))).unwrap();
    save_as(&b, "100", &noise(2, 14));
    let direct = Repo::open_existing(&lab.there(), Some(&secret("b"))).unwrap();
    assert_eq!(verify(&direct, &direct.list().unwrap().0[0].backup.id), 0);
}

/// What passes through the cable, against what was asked for: in both directions, near and with
/// 100 ms each way, with whole chunks and with some that compress to a few KiB.
#[test]
fn the_network_is_used_as_much_as_it_was_told() {
    let mut bad = vec![];
    for (name, limit, delay, small, chunks) in [("large, near", 2048, 0, false, 20), ("large, far", 2048, 100, false, 20), ("small, near", 512, 0, true, 450), ("small, far", 512, 100, true, 450)] {
        // A computer that is busy with other things is not the limit's fault: the best of three.
        let mut tries = 0;
        let (there, back) = loop {
            let s = speed_of(limit, delay, small, chunks);
            println!("{name}: {:.0} % there and {:.0} % back of a limit of {limit} KiB/s", s.0, s.1);
            tries += 1;
            if s.0 > 105.0 || s.1 > 105.0 || s.0 >= 85.0 && s.1 >= 85.0 || tries == 3 {
                break s;
            }
        };
        bad.extend([there, back].into_iter().filter(|s| !(85.0..=105.0).contains(s)).map(|s| format!("{name}: {s:.0} %")));
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// In hundredths of the limit, there and back.
fn speed_of(limit: u32, delay: u64, small: bool, chunks: usize) -> (f64, f64) {
    let lab = Lab::new("speed");
    let here = Dir::new("far-speed-here");
    let file = lab.d.0.join("slow.json");
    let bucket = Bucket { limit: Some(limit), limit_back: Some(limit), ..lab.bucket(May::All) };
    bucket.write_beside(&file).unwrap();
    std::fs::write(&file, serde_json::to_vec(&bucket).unwrap()).unwrap();
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let mut data = noise(if small { 3 } else { chunks }, 7);
    if small {
        // 8 KiB of noise and the rest zeros.
        data = data.chunks(8 << 10).take(chunks).flat_map(|c| [c, &[0; CHUNK - (8 << 10)][..]].concat()).collect();
    }
    save_as(&a, "100", &data);
    lab.cable.delay.store(delay, SeqCst);
    // Without the first moments, of locks and lists.
    let counts = || (Instant::now(), lab.cable.passed.load(SeqCst), lab.cable.came.load(SeqCst));
    let speed = |(from, all, came): (Instant, u64, u64), up: bool| {
        let (now, all2, came2) = counts();
        let bytes = if up { all2 - all - (came2 - came) } else { came2 - came };
        bytes as f64 / 1024.0 / (now - from).as_secs_f64() / f64::from(limit) * 100.0
    };
    let (mut first, mut last) = (None, 0.0);
    let copy = a.sync(&b, &Selection::default(), &mut |s| {
        if s.total > 1 && s.done * 4 >= s.total {
            last = speed(*first.get_or_insert_with(counts), true);
        }
        Ok(())
    }).unwrap().copied.remove(0);
    // What waits at the door of whoever is slow has passed the cable already, so only the whole is
    // a true figure: until the last byte is taken.
    let (first, mut got, mut same) = (counts(), 0, true);
    b.restore(&copy.disks[0], &mut |at, part| {
        same &= part == &data[at as usize..at as usize + part.len()];
        got += part.len();
        Ok(())
    }).unwrap();
    let back = speed(first, false);
    assert!(same && got == data.len());
    (last, back)
}

/// The limit is of what goes out. Whoever restores a machine is in a hurry.
#[test]
fn what_is_read_back_goes_as_fast_as_it_can() {
    let lab = Lab::new("back");
    let here = Dir::new("far-back-here");
    let file = lab.d.0.join("slow.json");
    std::fs::write(&file, serde_json::to_vec(&Bucket { limit: Some(1024), ..lab.bucket(May::All) }).unwrap()).unwrap();
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(6, 8);
    save_as(&a, "100", &data);
    let start = Instant::now();
    let copy = sync(&a, &b).unwrap().copied.remove(0);
    let there = start.elapsed();
    let start = Instant::now();
    assert!(b.read_all(&copy.disks[0]).unwrap() == data);
    let back = start.elapsed();
    println!("6 MiB with a limit of 1 MiB/s: {there:?} there and {back:?} back");
    assert!(there > Duration::from_secs(4) && back * 2 < there, "{there:?} there, {back:?} back");
}

/// Two servers write and another cleans, all the time, on the same storage.
#[test]
fn whoever_cleans_never_takes_what_others_need() {
    let lab = Lab::new("two");
    let place = lab.place(May::All);
    drop(Repo::create_encrypted(&place, &secret("b"), &recovery().0, CHEAP).unwrap());
    let open = || Repo::open_existing(&place, Some(&secret("b"))).unwrap();
    let over = AtomicBool::new(false);
    let (made, cleaned) = std::thread::scope(|s| {
        let writer = |own: u64| {
            let open = &open;
            move || {
                let r = open();
                let mut made = vec![];
                while made.len() < 5 {
                    // Half is the same in both, and it was deleted a moment ago.
                    let mut v = noise(2, 70 + made.len() as u64 % 2);
                    v.extend(noise(1, own * 100 + made.len() as u64));
                    match r.create(Meta { owner: own.to_string(), ..meta() }, vec![source(&v)], &mut |_| Ok(())) {
                        Ok(b) => made.push((b.id, v)),
                        Err(e) => assert!(format!("{e:#}").contains("another server"), "{e:#}"),
                    }
                    if made.len() == 3 {
                        r.delete(&made[0].0).unwrap();
                    }
                }
                made.remove(0);
                made
            }
        };
        let (a, b) = (s.spawn(writer(1)), s.spawn(writer(2)));
        let cleaner = s.spawn(|| {
            let (r, mut times) = (open(), 0);
            while !over.load(SeqCst) {
                times += u32::from(r.clean().unwrap().is_some());
                std::thread::sleep(Duration::from_millis(30));
            }
            times
        });
        let made: Vec<_> = a.join().unwrap().into_iter().chain(b.join().unwrap()).collect();
        over.store(true, SeqCst);
        (made, cleaner.join().unwrap())
    });
    println!("cleaned {cleaned} times");
    let r = open();
    for (id, data) in &made {
        assert_eq!(&r.read_all(&r.get(id).unwrap().disks[0]).unwrap(), data, "{id}");
    }
}

#[test]
fn https_with_its_own_certificate() {
    let d = Dir::new("far-tls");
    std::fs::create_dir_all(&d.0).unwrap();
    let pem = tls::certificate(&d.0, &["localhost".into()]).unwrap();
    let k = Keys::open(&d.0).unwrap().add("copies", May::Add, None).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = l.local_addr().unwrap().port();
    let (keys, dir) = (Keys::open(&d.0).unwrap(), d.0.clone());
    rt.spawn(async move { tls::serve(l, Far::new(keys), Some(&dir)).await });
    let good = Bucket { url: format!("https://localhost:{port}"), bucket: k.bucket, folder: String::new(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, limit_back: None, ca: Some(pem), lock_days: None };
    assert!(!try_key(&good).unwrap().deletes);
    // One address that opens all that it can does not get more than its share, and gives it back.
    let mut held: Vec<_> = (0..200).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    let mut shut = |i: usize, wait: u64| {
        held[i].set_read_timeout(Some(Duration::from_millis(wait))).unwrap();
        !matches!(std::io::Read::read(&mut held[i], &mut [0]), Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
    };
    assert!(shut(199, 5000), "all of them came in");
    assert!(!shut(0, 200), "nobody comes in");
    drop(held);
    assert!(!try_key(&good).unwrap().deletes);
    // Another certificate is not accepted, nor none.
    let e = Dir::new("far-tls-other");
    std::fs::create_dir_all(&e.0).unwrap();
    for ca in [None, Some(tls::certificate(&e.0, &["localhost".into()]).unwrap())] {
        assert!(try_key(&Bucket { ca, ..good.clone() }).is_err());
    }
}

/// Against another implementation, given by its address, bucket and key: `URL BUCKET KEY SECRET`.
#[test]
#[ignore = "needs an S3-compatible server"]
fn another_storage_understands_us() {
    let v = std::env::var("OXHIVE_TEST_S3").expect("OXHIVE_TEST_S3 says where it is");
    let [url, bucket, key, secret_key] = v.split(' ').collect::<Vec<_>>()[..] else { panic!("{v}") };
    let (d, here) = (Dir::new("far-s3"), Dir::new("far-s3-here"));
    std::fs::create_dir_all(&d.0).unwrap();
    let folder = format!("run-{}", std::process::id());
    let b = Bucket { url: url.into(), bucket: bucket.into(), folder, region: "us-east-1".into(), key: key.into(), secret: secret_key.into(), limit: None, limit_back: None, ca: None, lock_days: None };
    println!("{:?}", try_key(&b).unwrap());
    let file = d.0.join("place.json");
    std::fs::write(&file, serde_json::to_vec(&b).unwrap()).unwrap();
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(200, 8);
    save_as(&a, "100", &data);
    let start = Instant::now();
    let copy = sync(&a, &b).unwrap().copied.remove(0);
    println!("200 MiB sent in {:?}", start.elapsed());
    let start = Instant::now();
    let (mut sum, mut same) = (0, true);
    b.restore(&copy.disks[0], &mut |at, part| { same &= part == &data[at as usize..at as usize + part.len()]; sum += part.len(); Ok(()) }).unwrap();
    assert!(sum == data.len() && same);
    println!("and read in {:?}", start.elapsed());
    b.delete(&copy.id).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    println!("{:?} freed", b.clean().unwrap());
}

/// Only measures, and only says something with `--release` on a computer that does nothing else.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "only measures"]
fn what_it_costs() {
    const MIB: usize = 1024;
    let used = || {
        let s = std::fs::read_to_string("/proc/self/stat").unwrap();
        let f: Vec<&str> = s.rsplit_once(") ").unwrap().1.split(' ').collect();
        (f[11].parse::<f64>().unwrap() + f[12].parse::<f64>().unwrap()) / 100.0
    };
    let time = |what: &str, f: &mut dyn FnMut()| {
        let (start, cpu) = (Instant::now(), used());
        f();
        let (t, cpu) = (start.elapsed().as_secs_f64(), used() - cpu);
        println!("{what}: {:.0} MiB/s, {:.2} s of processor for each GiB", MIB as f64 / t, cpu * 1024.0 / MIB as f64);
    };
    println!("load {}", std::fs::read_to_string("/proc/loadavg").unwrap().trim());
    let d = Dir::new("far-costs");
    let there = d.0.join("there");
    let data = noise(MIB, 21);
    let plain = Repo::open(&d.0.join("plain")).unwrap();
    time("into a folder, without encrypting", &mut || _ = save_as(&plain, "100", &data));
    let a = encrypted(&d.0.join("here"), "a");
    time("into a folder, encrypted", &mut || _ = save_as(&a, "100", &data));
    for (r, what) in [(&plain, "read back, not encrypted"), (&a, "read back, encrypted")] {
        let b = r.list().unwrap().0.remove(0).backup;
        time(what, &mut || r.restore(&b.disks[0], &mut |_, _| Ok(())).unwrap());
    }
    drop(plain);
    std::fs::remove_dir_all(d.0.join("plain")).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let keys = Keys::open(&there).unwrap();
    for limit in [None, Some(8), Some(40), Some(100)] {
        let copies = format!("copies{}", limit.unwrap_or(0));
        let k = keys.add(&copies, May::All, None).unwrap();
        let _server = Server::new(&there, port);
        let bucket = Bucket { url: format!("http://127.0.0.1:{port}"), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: limit.map(|l| l << 10), limit_back: None, ca: None, lock_days: None };
        let file = d.0.join("place.json");
        std::fs::write(&file, serde_json::to_vec(&bucket).unwrap()).unwrap();
        let b = Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap();
        let name = limit.map_or("without limit".to_string(), |l| format!("with a limit of {l} MiB/s"));
        let mut copy = None;
        time(&format!("to the other server, {name}"), &mut || copy = sync(&a, &b).unwrap().copied.pop());
        let copy = copy.unwrap();
        time(&format!("and back, {name}"), &mut || b.restore(&copy.disks[0], &mut |_, _| Ok(())).unwrap());
        // It may be in memory (TMPDIR), to leave the drive out: 3 GiB are enough.
        std::fs::remove_dir_all(there.join(copies)).unwrap();
    }
}
