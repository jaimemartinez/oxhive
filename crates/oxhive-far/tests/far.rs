//! A repository through the network, with everything that the network does to it.

#[path = "../../oxhive-backup/tests/common/mod.rs"]
mod common;

use common::*;
use oxhive_backup::{Backup, Bucket, CHUNK, Meta, Repo, Selection, Synced, try_key};
use oxhive_far::{Far, Keys, May, tls};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// Cables between here and the storage, which can be cut.
#[derive(Default)]
struct Cable {
    /// Each connection breaks at some point before so many bytes. 0 is never.
    breaks: AtomicU64,
    down: AtomicBool,
    passed: AtomicU64,
    broken: AtomicU64,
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
            for (mut a, mut b) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
                let (state, count) = (state.clone(), count.clone());
                std::thread::spawn(move || {
                    // Also those that were open before.
                    let breaks = |sum: u64| match state.breaks.load(SeqCst) { 0 => false, most => sum > luck % most };
                    let mut buf = [0; 16 << 10];
                    while let Ok(n @ 1..) = a.read(&mut buf) {
                        let sum = count.fetch_add(n as u64, SeqCst) + n as u64;
                        state.passed.fetch_add(n as u64, SeqCst);
                        if state.down.load(SeqCst) || breaks(sum) {
                            state.broken.fetch_add(1, SeqCst);
                            let _ = (a.shutdown(Shutdown::Both), b.shutdown(Shutdown::Both));
                            return;
                        }
                        if b.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = b.shutdown(Shutdown::Write);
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
        Bucket { url: format!("http://{}", self.at), bucket: k.bucket, folder: "node".into(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, ca: None }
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
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(sync(&a, &b).unwrap().repaired, std::slice::from_ref(&copy.id));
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
    println!("{there} chunks were there, and {} MiB more went", passed >> 20);
    assert!(passed < (41 - there as u64 + 3) << 20, "{passed}");
    assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);
}

#[test]
fn it_never_goes_faster_than_it_was_told() {
    let lab = Lab::new("slow");
    let here = Dir::new("far-slow-here");
    let file = lab.d.0.join("slow.json");
    std::fs::write(&file, serde_json::to_vec(&Bucket { limit: Some(4096), ..lab.bucket(May::All) }).unwrap()).unwrap();
    let (a, b) = (encrypted(&here.0, "a"), Repo::create_encrypted(&file, &secret("b"), &recovery().0, CHEAP).unwrap());
    save_as(&a, "100", &noise(24, 7));
    let start = Instant::now();
    sync(&a, &b).unwrap();
    let speed = 24.0 / start.elapsed().as_secs_f64();
    println!("{speed:.2} MiB/s with a limit of 4");
    assert!(speed < 4.4, "{speed}");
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
    let good = Bucket { url: format!("https://localhost:{port}"), bucket: k.bucket, folder: String::new(), region: "us-east-1".into(), key: k.key, secret: k.secret, limit: None, ca: Some(pem) };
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
    let Ok(v) = std::env::var("OXHIVE_TEST_S3") else { return };
    let [url, bucket, key, secret_key] = v.split(' ').collect::<Vec<_>>()[..] else { panic!("{v}") };
    let (d, here) = (Dir::new("far-s3"), Dir::new("far-s3-here"));
    std::fs::create_dir_all(&d.0).unwrap();
    let folder = format!("run-{}", std::process::id());
    let b = Bucket { url: url.into(), bucket: bucket.into(), folder, region: "us-east-1".into(), key: key.into(), secret: secret_key.into(), limit: None, ca: None };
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
