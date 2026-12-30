//! Backups that nobody can delete for a time: in a storage that locks, with a clock that is moved here, and in a server of ours.

#[path = "../../oxhive-backup/tests/common/mod.rs"]
mod common;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use common::*;
use oxhive_backup::s3::{http_date, iso, unstamp};
use oxhive_backup::{Backup, Bucket, History, Meta, Repo, Secret, Selection, history, try_key, try_lock};
use oxhive_far::{Far, Keys, May, tls};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 86400;

#[derive(Clone)]
struct Kept {
    id: String,
    /// None says that it was deleted.
    data: Option<Vec<u8>>,
    /// Milliseconds.
    at: u64,
    until: u64,
}

/// What a storage does that says that it locks and does not.
#[derive(Clone, Copy, Default, PartialEq)]
enum Lie {
    #[default]
    None,
    NoVersions,
    ForgetsLock,
    Deletes,
    Shortens,
    /// It answers that it was made longer.
    NeverLonger,
}

#[derive(Default)]
struct Storage {
    names: BTreeMap<String, Vec<Kept>>,
    /// Milliseconds since 1970.
    now: u64,
    count: u64,
    lie: Lie,
    /// It only says the second, and time stands still, so all is at once.
    coarse: bool,
    /// How many of each kind of request.
    asked: BTreeMap<&'static str, usize>,
}

fn no() -> Response {
    (StatusCode::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>").into_response()
}

fn none() -> Response {
    (StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response()
}

impl Storage {
    fn date(&mut self) -> u64 {
        // Two never at once, as the order would not be known.
        self.now += u64::from(!self.coarse);
        if self.coarse { self.now / 1000 * 1000 } else { self.now }
    }

    fn put(&mut self, name: &str, data: Option<Vec<u8>>, until: u64) -> String {
        self.count += 1;
        let (id, at) = (format!("v{}", self.count), self.date());
        self.names.entry(name.into()).or_default().insert(0, Kept { id: id.clone(), data, at, until });
        id
    }

    /// As the key with every right can.
    fn delete_version(&mut self, name: &str, id: &str) -> bool {
        let Some(all) = self.names.get_mut(name) else { return true };
        if self.lie != Lie::Deletes && all.iter().any(|v| v.id == id && v.data.is_some() && v.until > self.now / 1000) {
            return false;
        }
        all.retain(|v| v.id != id);
        if all.is_empty() {
            self.names.remove(name);
        }
        true
    }

    /// All that somebody with that key can do: whatever is not locked goes, and the rest is covered or written over.
    fn attack(&mut self) {
        for (name, all) in self.names.clone() {
            for v in &all {
                self.delete_version(&name, &v.id);
            }
        }
        for (n, name) in self.names.keys().cloned().collect::<Vec<_>>().into_iter().enumerate() {
            let rubbish = (n % 3 == 0).then(|| b"rubbish".to_vec());
            self.put(&name, rubbish, 0);
        }
    }

    fn answer(&mut self, method: &Method, name: &str, q: &BTreeMap<String, String>, head: &dyn Fn(&str) -> Option<String>, body: Vec<u8>) -> Response {
        let kind = match method.as_str() {
            _ if q.contains_key("object-lock") => "ours",
            "GET" if q.contains_key("list-type") => "list",
            "GET" if q.contains_key("versions") => "versions",
            "PUT" if q.contains_key("retention") => "retention",
            "GET" => "get", "PUT" => "put", "HEAD" => "head", _ => "delete",
        };
        *self.asked.entry(kind).or_default() += 1;
        let starts = q.get("prefix").cloned().unwrap_or_default();
        let id = q.get("versionId");
        match kind {
            "ours" => (StatusCode::NOT_FOUND, "<Error><Code>ObjectLockConfigurationNotFoundError</Code></Error>").into_response(),
            "list" => {
                let mut out = "<ListBucketResult><IsTruncated>false</IsTruncated>".to_string();
                for (n, v) in self.names.iter().filter(|(n, _)| n.starts_with(&starts)) {
                    if let Some(d) = &v[0].data {
                        out += &format!("<Contents><Key>{n}</Key><LastModified>{}</LastModified><Size>{}</Size></Contents>", iso(v[0].at / 1000), d.len());
                    }
                }
                (out + "</ListBucketResult>").into_response()
            }
            "versions" => {
                let (mut out, mut gone) = (String::new(), String::new());
                for (n, all) in self.names.iter().filter(|(n, _)| n.starts_with(&starts)) {
                    for (i, v) in all.iter().enumerate() {
                        let t = iso(v.at / 1000).replace('Z', &format!(".{:03}Z", v.at % 1000));
                        let same = format!("<Key>{n}</Key><VersionId>{}</VersionId><IsLatest>{}</IsLatest><LastModified>{t}</LastModified>", v.id, i == 0);
                        match &v.data {
                            Some(d) => out += &format!("<Version>{same}<Size>{}</Size></Version>", d.len()),
                            None => gone += &format!("<DeleteMarker>{same}</DeleteMarker>"),
                        }
                    }
                }
                format!("<ListVersionsResult><IsTruncated>false</IsTruncated>{out}{gone}</ListVersionsResult>").into_response()
            }
            "get" | "head" => {
                let v = self.names.get(name).and_then(|all| match id { Some(id) => all.iter().find(|v| v.id == *id), None => all.first() });
                let Some((v, d)) = v.and_then(|v| Some((v, v.data.clone()?))) else { return none() };
                let mut res = Body::from(d).into_response();
                if v.until > 0 {
                    res.headers_mut().insert("x-amz-object-lock-mode", "COMPLIANCE".parse().unwrap());
                    res.headers_mut().insert("x-amz-object-lock-retain-until-date", iso(v.until).parse().unwrap());
                }
                res
            }
            "retention" => {
                let text = String::from_utf8(body).unwrap();
                let part = |tag: &str| text.split(&format!("<{tag}>")).nth(1).unwrap().split('<').next().unwrap().to_string();
                let (until, lie, now) = (unstamp(&part("RetainUntilDate")).unwrap(), self.lie, self.now / 1000);
                let Some(v) = self.names.get_mut(name).and_then(|all| match id { Some(id) => all.iter_mut().find(|v| v.id == *id), None => all.first_mut() }) else { return none() };
                let shorter = until < v.until || part("Mode") != "COMPLIANCE";
                if v.until > now && shorter && lie != Lie::Shortens {
                    return no();
                }
                if lie != Lie::NeverLonger {
                    v.until = until;
                }
                StatusCode::OK.into_response()
            }
            "put" => {
                if head("if-none-match").is_some() && self.names.get(name).is_some_and(|v| v[0].data.is_some()) {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                }
                let until = head("x-amz-object-lock-retain-until-date").filter(|_| self.lie != Lie::ForgetsLock).map_or(0, |d| unstamp(&d).unwrap());
                if self.lie == Lie::NoVersions {
                    self.names.remove(name);
                }
                let id = self.put(name, Some(body), until);
                let mut res = StatusCode::OK.into_response();
                if self.lie != Lie::NoVersions {
                    res.headers_mut().insert("x-amz-version-id", id.parse().unwrap());
                }
                res
            }
            _ => {
                match id {
                    Some(id) if !self.delete_version(name, id) => return no(),
                    Some(_) => {}
                    None => _ = self.put(name, None, 0),
                }
                StatusCode::NO_CONTENT.into_response()
            }
        }
    }
}

type Shared = Arc<Mutex<Storage>>;

async fn handle(State(s): State<Shared>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body = to_bytes(body, 1 << 26).await.unwrap().to_vec();
    let q = parts.uri.query().unwrap_or("").split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (k.to_string(), v.replace("%2F", "/"))).collect();
    let name = parts.uri.path().trim_start_matches("/copies").trim_start_matches('/').to_string();
    let mut s = s.lock().unwrap();
    let mut res = s.answer(&parts.method, &name, &q, &|h| Some(parts.headers.get(h)?.to_str().unwrap().into()), body);
    res.headers_mut().insert("date", http_date(s.now / 1000).parse().unwrap());
    res
}

fn wall() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

struct Lab {
    d: Dir,
    s: Shared,
    file: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Lab {
    fn new(name: &str, days: Option<u32>) -> Self {
        let d = Dir::new(&format!("locks-{name}"));
        std::fs::create_dir_all(&d.0).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let s = Shared::default();
        s.lock().unwrap().now = wall() * 1000;
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let at = l.local_addr().unwrap();
        let app = axum::Router::new().fallback(handle).with_state(s.clone());
        rt.spawn(async move {
            loop {
                let (tcp, _) = l.accept().await.unwrap();
                let app = hyper_util::service::TowerToHyperService::new(app.clone());
                tokio::spawn(async move { hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(tcp), app).await });
            }
        });
        let lab = Self { file: d.0.join("place.json"), d, s, _rt: rt };
        lab.place(&format!("http://{at}"), days);
        lab
    }

    fn place(&self, url: &str, days: Option<u32>) {
        let all = serde_json::json!({ "url": url, "bucket": "copies", "folder": "node", "region": "us-east-1", "key": "k", "secret": "s", "lock_days": days });
        std::fs::write(&self.file, all.to_string()).unwrap();
    }

    fn lock(&self, days: Option<u32>) {
        let url = Bucket::read(&self.file).unwrap().url;
        self.place(&url, days);
    }

    fn pass(&self, days: u64) {
        self.s.lock().unwrap().now += days * DAY * 1000;
    }

    fn open(&self) -> Repo {
        Repo::open_existing(&self.file, Some(&secret("b"))).unwrap()
    }

    fn asked(&self) -> BTreeMap<&'static str, usize> {
        std::mem::take(&mut self.s.lock().unwrap().asked)
    }

    fn seconds(&self, n: u64) {
        self.s.lock().unwrap().now += n * 1000;
    }

    /// A repository with two backups, and the data of the last one.
    fn filled(name: &str) -> (Self, Backup, Vec<u8>) {
        let l = Self::new(name, Some(30));
        let a = encrypted(&l.d.0, "a");
        let (key, text) = recovery();
        std::fs::write(l.d.0.join("recovery.txt"), text).unwrap();
        drop(Repo::create_encrypted(&l.file, &secret("b"), &key, CHEAP).unwrap());
        let mut data = noise(4, 1);
        save(&a, &data);
        sync(&a, &l.open());
        data.extend(noise(1, 2));
        save(&a, &data);
        let last = sync(&a, &l.open());
        (l, last, data)
    }

    fn names(&self, prefix: &str) -> Vec<String> {
        self.s.lock().unwrap().names.keys().filter(|n| n.starts_with(&format!("node/{prefix}"))).cloned().collect()
    }

    /// As whoever has the key can: something over all that start like that, or nothing.
    fn over(&self, prefix: &str, with: Option<&[u8]>) {
        for n in self.names(prefix) {
            self.s.lock().unwrap().put(&n, with.map(<[u8]>::to_vec), 0);
        }
    }

    /// To the newest moment that is offered, which has to bring all of it.
    fn comes_back(&self, how: &str, last: &Backup, data: &[u8]) {
        let point = told(&self.file, how).points.remove(0);
        assert_eq!(point.backups, 2);
        let past = Repo::open_past(&self.file, &secret(how), point.at).unwrap();
        assert_eq!(past.list().unwrap().0.len(), 2);
        let back = Repo::go_back(&self.file, &secret(how), point.at).unwrap();
        assert_eq!(back.backups, 2, "{back:?}");
        let r = Repo::open_existing(&self.file, Some(&secret(how))).unwrap();
        assert_eq!(r.list().unwrap().0.len(), 2);
        is_whole(&r, last, data);
        assert!(r.verify(&last.id, &mut |_| Ok(())).unwrap().damage.is_empty());
        let after = told(&self.file, how).points;
        assert!(after.is_empty(), "nothing is lost any more: {after:?}");
    }

    fn now(&self) -> u64 {
        self.s.lock().unwrap().now / 1000
    }

    /// Of those that start like that, until when the first one and the last one are locked.
    fn until(&self, prefix: &str) -> (u64, u64) {
        let s = self.s.lock().unwrap();
        let all: Vec<u64> = s.names.iter().filter(|(n, v)| {
            // Without the lists of pieces, which are of one backup each.
            n.starts_with(&format!("node/{prefix}")) && v[0].data.as_ref().is_some_and(|d| prefix != "chunks/" || d.len() > 1 << 19)
        }).map(|(_, v)| v[0].until).collect();
        (*all.iter().min().unwrap(), *all.iter().max().unwrap())
    }
}

fn told(at: &Path, how: &str) -> History {
    history(&Bucket::read(at).unwrap(), Some(&secret(how))).unwrap()
}

/// All that there was in that second, in milliseconds.
fn whole(second: u64) -> u64 {
    second * 1000 + 999
}

fn save(r: &Repo, data: &[u8]) -> Backup {
    r.create(Meta { owner: "100".into(), ..meta() }, vec![source(data)], &mut |_| Ok(())).unwrap()
}

fn sync(a: &Repo, b: &Repo) -> Backup {
    let mut s = a.sync(b, &Selection { newest: Some(1), ..Default::default() }, &mut |_| Ok(())).unwrap();
    assert!(s.failed.is_empty(), "{:?}", s.failed);
    s.copied.remove(0)
}

fn is_whole(r: &Repo, b: &Backup, data: &[u8]) {
    let mut out = vec![0; data.len()];
    r.restore(&b.disks[0], &mut |at, d| { out[at as usize..at as usize + d.len()].copy_from_slice(d); Ok(()) }).unwrap();
    assert!(out == data);
}

#[test]
fn a_storage_is_only_believed_after_trying() {
    let l = Lab::new("try", None);
    let b = Bucket::read(&l.file).unwrap();
    let good = try_lock(&b, 30).unwrap();
    assert!(!good.ours && good.days == 30 && good.seen.len() == 4, "{good:?}");
    // What was left of the first time goes when it can.
    l.pass(1);
    try_lock(&b, 30).unwrap();
    assert_eq!(l.s.lock().unwrap().names.len(), 1);
    for (lie, said) in [(Lie::NoVersions, "keeps no versions"), (Lie::ForgetsLock, "does not say that it is locked"), (Lie::Deletes, "was deleted"), (Lie::Shortens, "shorter"), (Lie::NeverLonger, "longer")] {
        l.s.lock().unwrap().lie = lie;
        let e = format!("{:#}", try_lock(&b, 30).unwrap_err());
        assert!(e.contains(said), "{e}");
    }
}

#[test]
fn a_piece_used_again_is_locked_for_longer_without_asking_each_day() {
    let l = Lab::new("daily", Some(30));
    let a = encrypted(&l.d.0, "a");
    drop(Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let mut data = noise(20, 1);
    let (mut renewed, mut sum_of) = (vec![], std::collections::BTreeMap::new());
    for day in 0..60 {
        data.extend(noise(1, 1000 + day));
        save(&a, &data);
        l.asked();
        sync(&a, &l.open());
        let asked = l.asked();
        renewed.push(asked.get("retention").copied().unwrap_or(0));
        asked.iter().for_each(|(k, n)| *sum_of.entry(k.to_string()).or_insert(0) += n);
        // The first day sends all of it.
        assert!(asked["head"] < 25 && asked["put"] < if day == 0 { 40 } else { 20 }, "{asked:?}");
        // Each backup needs all that there is.
        let record = l.until("backups/").1;
        assert!(record >= l.now() + 30 * DAY - 5 && l.until("chunks/").0 >= record && l.until("format").0 >= record, "day {day}");
        l.pass(1);
    }
    println!("asked to lock for longer, each day: {renewed:?}, and everything in 60 days: {sum_of:?}");
    // What there was the first day, once every 15 days: 22 pieces and the two files with the keys.
    let sum: usize = renewed.iter().sum();
    assert!(renewed[..15].iter().sum::<usize>() == 0 && (60..260).contains(&sum), "{sum}");
}

#[test]
fn all_that_the_key_can_delete_is_deleted_and_the_machine_comes_back() {
    let l = Lab::new("attack", Some(30));
    let a = encrypted(&l.d.0, "a");
    drop(Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let mut data = noise(12, 1);
    save(&a, &data);
    sync(&a, &l.open());
    l.pass(20);
    data.extend(noise(3, 2));
    save(&a, &data);
    let last = sync(&a, &l.open());
    // Oxhive itself cannot.
    let e = l.open().delete(&last.id).unwrap_err().to_string();
    assert!(e.contains("cannot be deleted"), "{e}");
    assert!(l.open().list().unwrap().0.iter().all(|b| b.locked.is_some() && b.guard.until >= b.locked));
    l.pass(5);
    let before = whole(l.now() - 1);
    l.s.lock().unwrap().attack();
    assert!(Repo::open_existing(&l.file, Some(&secret("b"))).is_err());
    let h = told(&l.file, "b");
    assert!(matches!(&h.changes[..], [c] if c.keys && c.deleted + c.replaced == 2 && whole(c.from) > before), "{h:?}");
    assert!(matches!(&h.points[..], [p] if p.backups == 2 && p.at > before), "{h:?}");
    // It can be read without touching anything, and with the wrong passphrase nothing happens.
    let past = Repo::open_past(&l.file, &secret("b"), before).unwrap();
    is_whole(&past, &last, &data);
    assert!(past.verify(&last.id, &mut |_| Ok(())).unwrap().damage.is_empty());
    assert!(past.delete(&last.id).is_err());
    assert!(Repo::go_back(&l.file, &secret("x"), before).is_err());
    let back = Repo::go_back(&l.file, &secret("b"), before).unwrap();
    assert!(back.backups == 2 && back.pieces >= 15 && back.hidden == 0, "{back:?}");
    let b = l.open();
    is_whole(&b, &last, &data);
    assert!(b.verify(&last.id, &mut |_| Ok(())).unwrap().damage.is_empty());
    assert_eq!(b.list().unwrap().0.len(), 2);
    // And it goes on as before.
    data.extend(noise(1, 3));
    save(&a, &data);
    is_whole(&b, &sync(&a, &b), &data);
}

#[test]
fn whoever_looks_while_it_is_created_writes_nothing_twice() {
    let l = Lab::new("twice", Some(30));
    std::thread::scope(|s| {
        s.spawn(|| Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).map(drop).unwrap());
        while l.names("format.copy.json").is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // It takes it for one that was cut halfway, and finishes it.
        l.open();
        assert_eq!(l.names("format.json").len(), 1);
    });
    assert!(l.s.lock().unwrap().names.iter().filter(|(n, _)| n.contains("format")).all(|(_, v)| v.len() == 1), "a second version looks like a change");
    assert_eq!(told(&l.file, "b"), History::default());
}

#[test]
fn a_change_that_does_no_harm_shortly_before_does_not_move_the_date() {
    for gap in [5, 300] {
        for how in ["new", "recovery"] {
            let (l, last, data) = Lab::filled(&format!("gap-{gap}-{how}"));
            // The same written again is nothing.
            let (name, same) = { let s = l.s.lock().unwrap(); let n = s.names.keys().find(|n| n.contains("/backups/")).unwrap().clone(); let d = s.names[&n][0].data.clone(); (n, d) };
            l.s.lock().unwrap().put(&name, same, 0);
            assert_eq!(told(&l.file, "b"), History::default());
            l.open().set_passphrase(&secret("new"), CHEAP).unwrap();
            let h = told(&l.file, "new");
            assert!(h.changes.len() == 1 && h.points.is_empty(), "a new passphrase loses nothing: {h:?}");
            l.seconds(gap);
            let start = l.s.lock().unwrap().now;
            l.s.lock().unwrap().attack();
            let text = std::fs::read_to_string(l.d.0.join("recovery.txt")).unwrap();
            let h = if how == "new" { told(&l.file, "new") } else { history(&Bucket::read(&l.file).unwrap(), Some(&Secret::parse(&text).unwrap())).unwrap() };
            assert!(matches!(&h.points[..], [p] if p.at > start && p.backups == 2), "{h:?}");
            // With the one from before, it is to before that change.
            let old = told(&l.file, "b").points;
            assert!(matches!(&old[..], [p] if p.at <= start && p.backups == 2), "{old:?}");
            assert!(told(&l.file, "of nobody").points.is_empty());
            l.comes_back("new", &last, &data);
        }
    }
}

#[test]
fn rubbish_over_the_pieces_and_then_over_the_backups_which_are_deleted_later() {
    let (l, last, data) = Lab::filled("rubbish");
    for (part, wait) in [("format.copy", 400), ("chunks/", 10), ("backups/", 3)] {
        l.over(part, Some(b"rubbish"));
        l.seconds(wait);
    }
    l.over("backups/", None);
    l.over("chunks/0", None);
    l.seconds(2);
    l.over("format", None);
    let h = told(&l.file, "b");
    assert!(h.points.len() == 1 && h.changes.iter().map(|c| c.replaced).sum::<usize>() == 2 && h.changes.iter().all(|c| c.deleted == 0), "each one once: {h:?}");
    l.comes_back("b", &last, &data);
    let s = l.s.lock().unwrap();
    assert!(s.names["node/format.json"][0].data == s.names["node/format.copy.json"][0].data, "the other one comes back too");
}

#[test]
fn an_attacker_with_keys_of_their_own_does_not_hide_what_there_was() {
    for theirs in ["b", "theirs"] {
        let (l, last, data) = Lab::filled(&format!("theirs-{theirs}"));
        let other = Lab::new(&format!("other-{theirs}"), None);
        drop(Repo::create_encrypted(&other.file, &secret(theirs), &recovery().0, CHEAP).unwrap());
        let header = other.s.lock().unwrap().names["node/format.json"][0].data.clone().unwrap();
        l.seconds(60);
        l.over("format", Some(&header));
        // Nothing else is touched, and nothing opens.
        let h = told(&l.file, "b");
        assert!(matches!(&h.points[..], [p] if p.backups == 2), "{h:?}");
        l.seconds(5);
        l.over("backups/", None);
        l.seconds(5);
        l.over("format", Some(b"rubbish"));
        let h = told(&l.file, "b");
        assert!(h.points.len() == 1, "{h:?}");
        l.comes_back("b", &last, &data);
    }
}

#[test]
fn what_comes_and_goes_in_the_same_moment_is_not_lost() {
    // Made and attacked in the same minute, and in a storage that only says the second, in the same one.
    for coarse in [false, true] {
        let l = Lab::new(&format!("same-{coarse}"), Some(30));
        l.s.lock().unwrap().coarse = coarse;
        let a = encrypted(&l.d.0, "a");
        drop(Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).unwrap());
        let mut data = noise(4, 1);
        save(&a, &data);
        sync(&a, &l.open());
        data.extend(noise(1, 2));
        save(&a, &data);
        let last = sync(&a, &l.open());
        l.s.lock().unwrap().attack();
        l.comes_back("b", &last, &data);
    }
}

#[test]
fn of_several_losses_the_newest_goes_first() {
    let (l, last, _) = Lab::filled("several");
    let one = l.names("backups/").into_iter().find(|n| !n.contains(&last.id)).unwrap();
    l.pass(1);
    l.s.lock().unwrap().put(&one, None, 0);
    l.pass(1);
    let a = encrypted(&l.d.0, "a");
    save(&a, &noise(2, 9));
    sync(&a, &l.open());
    l.pass(1);
    l.over("backups/", None);
    let h = told(&l.file, "b");
    assert_eq!((h.changes.len(), h.points.iter().map(|p| p.backups).collect::<Vec<_>>()), (2, vec![2, 2]), "{h:?}");
    assert!(h.points[0].at > h.points[1].at && h.changes[0].from > h.changes[1].from);
}

#[test]
fn what_nobody_uses_is_freed_when_its_time_ends_and_leaves_nothing_below() {
    let l = Lab::new("clean", Some(10));
    let a = encrypted(&l.d.0, "a");
    drop(Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).unwrap());
    save(&a, &noise(5, 1));
    let one = sync(&a, &l.open());
    l.pass(1);
    save(&a, &noise(5, 2));
    let two = sync(&a, &l.open());
    l.pass(11);
    let b = l.open();
    // Its own protection goes by the clock of this node, which has not moved.
    l.s.lock().unwrap().names.retain(|n, _| !n.contains("guards"));
    b.delete(&one.id).unwrap();
    let c = b.clean_told().unwrap().unwrap();
    assert!(c.freed == 0 && c.held > 5 << 20 && c.until.unwrap() > l.now(), "{c:?}");
    l.pass(4);
    let c = l.open().clean_told().unwrap().unwrap();
    assert!(c.freed > 5 << 20 && c.held == 0, "{c:?}");
    assert!(l.s.lock().unwrap().names.values().all(|v| v[0].data.is_some()), "nothing is only covered");
    is_whole(&l.open(), &two, &noise(5, 2));
    // Without the lock, or with an earlier version, it goes on, and nothing is asked for any more.
    l.lock(None);
    l.asked();
    save(&a, &noise(6, 2));
    sync(&a, &l.open());
    assert!(!l.asked().contains_key("retention"));
    // And turned on again, what was sent meanwhile is locked with the next one that needs it.
    l.lock(Some(10));
    save(&a, &noise(7, 2));
    let last = sync(&a, &l.open());
    let s = l.s.lock().unwrap();
    let name = format!("node/backups/{}.json", last.id);
    assert!(s.names[&name][0].until > 0 && s.names.iter().filter(|(n, v)| n.contains("/chunks/") && v[0].until >= s.names[&name][0].until).count() >= 8);
}

#[test]
fn a_copy_that_is_replaced_all_the_time_is_not_locked() {
    let l = Lab::new("loose", Some(30));
    let a = encrypted(&l.d.0, "a");
    drop(Repo::create_encrypted(&l.file, &secret("b"), &recovery().0, CHEAP).unwrap());
    save(&a, &noise(4, 1));
    let b = l.open();
    let one = a.sync(&b, &Selection { loose: Some(|_| true), ..Default::default() }, &mut |_| Ok(())).unwrap().copied.remove(0);
    assert_eq!((l.until("chunks/"), l.until("backups/")), ((0, 0), (0, 0)));
    b.delete(&one.id).unwrap();
    assert!(b.clean().unwrap().unwrap() > 4 << 20);
}

/// The other server is ours.
struct Ours {
    d: Dir,
    dir: PathBuf,
    port: u16,
    _rt: tokio::runtime::Runtime,
}

impl Ours {
    fn new(name: &str) -> Self {
        let d = Dir::new(&format!("locks-{name}"));
        let dir = d.0.join("far");
        std::fs::create_dir_all(&dir).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = l.local_addr().unwrap().port();
        let keys = Keys::open(&dir).unwrap();
        let far = rt.block_on(async { Far::new(keys) });
        rt.spawn(async move { tls::serve(l, far, None).await });
        Self { d, dir, port, _rt: rt }
    }

    fn keys(&self) -> Keys {
        Keys::open(&self.dir).unwrap()
    }

    fn place(&self, may: May) -> PathBuf {
        let k = self.keys().add("copies", may, None).unwrap();
        let file = self.d.0.join(format!("{}.json", k.key));
        let all = serde_json::json!({ "url": format!("http://127.0.0.1:{}", self.port), "bucket": "copies", "folder": "node", "region": "us-east-1", "key": k.key, "secret": k.secret });
        std::fs::write(&file, all.to_string()).unwrap();
        file
    }

    /// As if the node had been on for so long.
    fn pass(&self, days: u64) {
        let file = self.dir.join("clock.json");
        let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        m["now"] = (m["now"].as_u64().unwrap() + days * DAY).into();
        std::fs::write(file, m.to_string()).unwrap();
    }
}

fn open(at: &Path) -> Repo {
    Repo::open_existing(at, Some(&secret("b"))).unwrap()
}

#[test]
fn a_server_of_ours_lets_nobody_delete_before_its_own_clock_says_so() {
    let o = Ours::new("ours");
    let all = o.place(May::All);
    o.keys().lock("copies", 30).unwrap();
    assert!(o.keys().list().unwrap()[0].may == May::All);
    // An earlier version sees a key that only adds.
    assert!(std::fs::read_to_string(o.dir.join("keys.json")).unwrap().contains("\"add\""));
    let said = try_lock(&Bucket::read(&all).unwrap(), 0).unwrap();
    assert!(said.ours && said.days == 30);
    assert!(try_key(&Bucket::read(&all).unwrap()).unwrap().deletes, "what is only a test is not locked");
    let a = encrypted(&o.d.0, "a");
    drop(Repo::create_encrypted(&all, &secret("b"), &recovery().0, CHEAP).unwrap());
    let mut data = noise(8, 1);
    save(&a, &data);
    let one = sync(&a, &open(&all));
    assert!(open(&all).list().unwrap().0[0].locked.unwrap().abs_diff(wall() + 30 * DAY) < 60);
    assert!(open(&all).delete(&one.id).is_err());
    // What the second one uses of the first is needed for longer, and it is said once.
    o.pass(20);
    data.extend(noise(1, 2));
    save(&a, &data);
    let two = sync(&a, &open(&all));
    let terms = || std::fs::read_dir(o.dir.join("copies/node/terms")).map_or(0, |d| d.count());
    assert_eq!(terms(), 1);
    o.pass(1);
    data.extend(noise(1, 3));
    save(&a, &data);
    let three = sync(&a, &open(&all));
    assert_eq!(terms(), 1);
    // The first one ends, by that clock and not by this one. Its pieces are still needed.
    o.pass(28);
    std::fs::remove_dir_all(o.dir.join("copies/node/guards")).unwrap();
    let b = open(&all);
    b.delete(&one.id).unwrap();
    assert!(b.delete(&two.id).is_err());
    let _ = b.clean_told().unwrap().unwrap();
    is_whole(&open(&all), &two, &data[..9 << 20]);
    is_whole(&open(&all), &three, &data);
    // More days count for what is there. Fewer do not.
    o.keys().lock("copies", 90).unwrap();
    o.pass(20);
    assert!(open(&all).delete(&two.id).is_err());
    o.keys().lock("copies", 0).unwrap();
    assert!(open(&all).delete(&two.id).is_err());
    o.pass(60);
    open(&all).delete(&two.id).unwrap();
}

#[test]
fn what_was_written_over_in_a_server_of_ours_comes_back() {
    let o = Ours::new("ours-back");
    let at = o.place(May::Add);
    o.keys().lock("copies", 30).unwrap();
    let a = encrypted(&o.d.0, "a");
    drop(Repo::create_encrypted(&at, &secret("b"), &recovery().0, CHEAP).unwrap());
    let data = noise(4, 1);
    save(&a, &data);
    let one = sync(&a, &open(&at));
    let before = whole(o.keys().now().unwrap());
    o.pass(2);
    // Whoever has the passphrase and the key changes what opens them.
    open(&at).set_passphrase(&secret("other"), CHEAP).unwrap();
    assert!(Repo::open_existing(&at, Some(&secret("b"))).is_err());
    let h = told(&at, "b");
    assert!(matches!(&h.changes[..], [c] if c.keys && c.deleted == 0) && matches!(&h.points[..], [p] if p.backups == 1), "{h:?}");
    assert!(told(&at, "other").points.is_empty(), "with the passphrase of now nothing is lost");
    is_whole(&Repo::open_past(&at, &secret("b"), before).unwrap(), &one, &data);
    Repo::go_back(&at, &secret("b"), before).unwrap();
    is_whole(&open(&at), &one, &data);
    // The other kind of copy is there too, without a lock, and what it left is locked when a backup needs it.
    save(&a, &noise(5, 1));
    let loose = a.sync(&open(&at), &Selection { newest: Some(1), loose: Some(|_| true), ..Default::default() }, &mut |_| Ok(())).unwrap().copied.remove(0);
    let all = open(&at).list().unwrap().0;
    assert!(all.iter().all(|b| b.locked.is_none() == (b.backup.id == loose.id)));
}

/// Against another implementation, with a bucket made with Object Lock: `URL BUCKET KEY SECRET`, and the program `mc` that attacks it.
#[test]
#[ignore = "needs a storage with Object Lock"]
fn another_storage_locks_for_us() {
    let v = std::env::var("OXHIVE_TEST_S3").expect("OXHIVE_TEST_S3 says where it is");
    let [url, bucket, key, secret_key] = v.split(' ').collect::<Vec<_>>()[..] else { panic!("{v}") };
    let mc = std::env::var("OXHIVE_TEST_MC").expect("OXHIVE_TEST_MC says where mc is");
    let d = Dir::new("locks-real");
    std::fs::create_dir_all(&d.0).unwrap();
    let file = d.0.join("place.json");
    let folder = format!("run-{}", std::process::id());
    let place = |days: Option<u32>| serde_json::json!({ "url": url, "bucket": bucket, "folder": folder, "region": "us-east-1", "key": key, "secret": secret_key, "lock_days": days }).to_string();
    std::fs::write(&file, place(Some(2))).unwrap();
    let holds = try_lock(&Bucket::read(&file).unwrap(), 2).unwrap();
    assert_eq!(holds.seen.len(), 4);
    println!("{}", holds.seen.join("\n"));
    let a = encrypted(&d.0, "a");
    drop(Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap());
    let mut data = noise(20, 8);
    save(&a, &data);
    sync(&a, &open(&file));
    // Turned off, a copy goes without a lock, and with the next one what it left is locked: that is to ask for longer.
    std::fs::write(&file, place(None)).unwrap();
    data.extend(noise(4, 9));
    save(&a, &data);
    let start = std::time::Instant::now();
    sync(&a, &open(&file));
    println!("copied without a lock in {:?}", start.elapsed());
    std::fs::write(&file, place(Some(5))).unwrap();
    data.extend(noise(1, 10));
    save(&a, &data);
    let start = std::time::Instant::now();
    let last = sync(&a, &open(&file));
    println!("copied, and 26 pieces locked for longer, in {:?}", start.elapsed());
    std::thread::sleep(std::time::Duration::from_secs(2));
    let before = whole(wall());
    std::thread::sleep(std::time::Duration::from_secs(2));
    let mc = |args: &[&str]| {
        let out = std::process::Command::new(&mc).args(["--config-dir", d.0.join("mc").to_str().unwrap()]).args(args).output().unwrap();
        println!("mc {}: {} {}", args[0], out.status, String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or(""));
    };
    let at = format!("x/{bucket}/{folder}");
    mc(&["alias", "set", "x", url, key, secret_key]);
    mc(&["rm", "--recursive", "--versions", "--force", &at]);
    mc(&["rm", "--recursive", "--versions", "--bypass", "--force", &at]);
    mc(&["rm", "--recursive", "--force", &at]);
    std::fs::write(d.0.join("rubbish"), b"rubbish").unwrap();
    mc(&["cp", d.0.join("rubbish").to_str().unwrap(), &format!("{at}/format.json")]);
    assert!(Repo::open_existing(&file, Some(&secret("b"))).is_err());
    println!("{:?}", told(&file, "b"));
    is_whole(&Repo::open_past(&file, &secret("b"), before).unwrap(), &last, &data);
    println!("{:?}", Repo::go_back(&file, &secret("b"), before).unwrap());
    let b = open(&file);
    is_whole(&b, &last, &data);
    assert!(b.verify(&last.id, &mut |_| Ok(())).unwrap().damage.is_empty());
}

/// Against a storage that does not do it: it is refused.
#[test]
#[ignore = "needs a storage without Object Lock"]
fn another_storage_that_does_not_lock_is_refused() {
    let v = std::env::var("OXHIVE_TEST_S3").expect("OXHIVE_TEST_S3 says where it is");
    let [url, bucket, key, secret_key] = v.split(' ').collect::<Vec<_>>()[..] else { panic!("{v}") };
    let b: Bucket = serde_json::from_value(serde_json::json!({ "url": url, "bucket": bucket, "region": "us-east-1", "key": key, "secret": secret_key })).unwrap();
    println!("{:#}", try_lock(&b, 30).unwrap_err());
}
