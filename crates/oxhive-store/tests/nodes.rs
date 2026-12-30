//! The real service: one process per node, encrypted connections, and disks used through their
//! sockets by a client that, as QEMU does, reconnects and asks again for what was not answered.
#![cfg(unix)]

use oxhive_store::api::{self, Ask, Disk, Member, Pool, PoolState, Safety, Share};
use oxhive_store::{BLOCK, node::fingerprint};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const OPEN: u8 = 0;
const CUT: u8 = 1;
const SLOW: u8 = 2;

/// Stands between a node and those that call it.
fn proxy(to: u16) -> (u16, Arc<AtomicU8>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let mode = Arc::new(AtomicU8::new(OPEN));
    let m = mode.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            if m.load(Ordering::Relaxed) == CUT {
                continue;
            }
            let Ok(t) = TcpStream::connect(("127.0.0.1", to)) else { continue };
            let (_, _) = (s.set_nodelay(true), t.set_nodelay(true));
            for (mut a, mut b) in [(s.try_clone().unwrap(), t.try_clone().unwrap()), (t, s)] {
                let m = m.clone();
                std::thread::spawn(move || {
                    let _ = a.set_read_timeout(Some(Duration::from_millis(50)));
                    let mut buf = vec![0; 64 << 10];
                    loop {
                        match a.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                if m.load(Ordering::Relaxed) == SLOW {
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                if b.write_all(&buf[..n]).is_err() {
                                    break;
                                }
                            }
                            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                            Err(_) => break,
                        }
                        if m.load(Ordering::Relaxed) == CUT {
                            break;
                        }
                    }
                    let _ = (a.shutdown(Shutdown::Both), b.shutdown(Shutdown::Both));
                });
            }
        }
    });
    (port, mode)
}

struct Node {
    exe: PathBuf,
    dir: PathBuf,
    port: u16,
    child: Option<Child>,
    net: Arc<AtomicU8>,
    member: Member,
}

impl Node {
    fn start(&mut self) {
        let log = std::fs::File::options().create(true).append(true).open(self.dir.join("log")).unwrap();
        let mut c = Command::new(&self.exe);
        c.args(["--listen", "127.0.0.1:0", "--supervised", "--scrub", "64", "--nodes", &format!("127.0.0.1:{}", self.port), "--data"]).arg(&self.dir);
        self.child = Some(c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(log).spawn().unwrap());
        wait("the service", || api::ask::<Vec<PoolState>>(&self.dir, &Ask::Status {}, Duration::from_secs(5)).is_ok());
    }

    /// As kill -9.
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            c.kill().unwrap();
            c.wait().unwrap();
        }
    }

    fn signal(&self, s: &str) {
        assert!(Command::new("kill").args([s, &self.child.as_ref().unwrap().id().to_string()]).status().unwrap().success());
    }

    fn ask<T: serde::de::DeserializeOwned>(&self, a: Ask) -> Result<T, String> {
        api::ask(&self.dir, &a, Duration::from_secs(40)).map_err(|e| e.message)
    }

    fn state(&self, disk: u64) -> Option<api::DiskState> {
        let all: Vec<PoolState> = self.ask(Ask::Status {}).ok()?;
        all.into_iter().flat_map(|p| p.disks).find(|d| d.0.id == disk).map(|d| d.1)
    }

    fn socket(&self, disk: u64) -> PathBuf {
        self.dir.join(api::DISKS).join("p1").join(Disk::file(disk))
    }

    fn open(&self, disk: u64, session: &str, force: bool) -> Result<(), String> {
        self.ask::<bool>(Ask::Open { disk, session: session.into(), guard: None, force }).map(|_| ())
    }
}

struct Site(Vec<Node>, PathBuf);

impl Drop for Site {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(Node::kill);
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.1);
            return;
        }
        // Who took each disk and why, among other things.
        for n in &self.0 {
            let log = String::from_utf8_lossy(&std::fs::read(n.dir.join("log")).unwrap_or_default()).into_owned();
            let lines: Vec<&str> = log.lines().collect();
            println!("---- log of {}, its last lines ----\n{}", n.member.name, lines[lines.len().saturating_sub(80)..].join("\n"));
        }
    }
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(60), "too long waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A free port that the system gives to nobody by itself: another test could take one of those before its node begins.
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = std::process::id().wrapping_mul(97).wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        let port = 12_000 + (n % 18_000) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

fn node(root: &std::path::Path, slot: u32) -> Node {
    let dir = root.join(format!("n{slot}"));
    std::fs::create_dir_all(dir.join("space")).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["oxhive-node".into()]).unwrap().self_signed(&key).unwrap();
    std::fs::write(dir.join("node.pem"), format!("{}{}", cert.pem(), key.serialize_pem())).unwrap();
    let port = free_port();
    let (door, net) = proxy(port);
    let member = Member { slot, fingerprint: fingerprint(cert.der()), name: format!("n{slot}"), address: format!("127.0.0.1:{door}"), witness: false, replaced: false, place: String::new() };
    Node { exe: env!("CARGO_BIN_EXE_oxhive-store").into(), dir, port, child: None, net, member }
}

fn pair(nodes: &[Node]) {
    let all: Vec<_> = nodes.iter().map(|n| serde_json::json!({ "name": n.member.name, "fingerprint": n.member.fingerprint })).collect();
    nodes.iter().for_each(|n| std::fs::write(n.dir.join("nodes.json"), serde_json::to_vec(&all).unwrap()).unwrap());
}

fn site(count: u32, capacity_mib: u64) -> Site {
    site_of(count, capacity_mib, false)
}

/// `direct`: with nothing between the nodes, to measure.
fn site_of(count: u32, capacity_mib: u64, direct: bool) -> Site {
    let root = std::env::temp_dir().join(format!("oxhive-nodes-{:x}", oxhive_store::random().unwrap()));
    let mut s = Site((1..=count).map(|i| node(&root, i)).collect(), root);
    if direct {
        s.0.iter_mut().for_each(|n| n.member.address = format!("127.0.0.1:{}", n.port));
    }
    pair(&s.0);
    s.0.iter_mut().for_each(Node::start);
    let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 1, members: s.0.iter().map(|n| n.member.clone()).collect(), failures: 0 };
    for n in &s.0 {
        n.ask::<bool>(Ask::Join { share: Share { pool: pool.clone(), folder: n.dir.join("space"), capacity_mib } }).unwrap();
    }
    let begun = Instant::now();
    wait("the connections", || s.0.iter().all(|n| n.ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| {
        // While it begins nothing is wrong with the others, and nobody has to be told so.
        let wrong = p[0].nodes.iter().find(|n| n.slot != p[0].me && n.problem.is_some());
        assert!(wrong.is_none() || begun.elapsed() > Duration::from_secs(10), "{wrong:?}");
        let empty = p[0].nodes.iter().find(|n| n.slot != p[0].me && n.connected && n.problem.is_none() && n.total == 0);
        assert!(empty.is_none(), "connected, and its space is not known: {empty:?}");
        let all = p[0].nodes.iter().all(|n| n.connected && !n.connecting && n.problem.is_none() && n.free > 0);
        if !all && begun.elapsed() > Duration::from_secs(55) {
            println!("{} sees: {:?}", n.member.name, p[0].nodes);
        }
        all
    })));
    s
}

fn create(n: &Node, copies: u32, failures: u32) -> Disk {
    n.ask(Ask::Create { pool: "p1".into(), label: "test".into(), size_gib: 1, copies, failures }).unwrap()
}

/// A connection with a disk.
struct Client {
    path: PathBuf,
    session: String,
    s: Option<UnixStream>,
}

impl Client {
    fn new(n: &Node, disk: u64, session: &str) -> Self {
        Self { path: n.socket(disk), session: session.into(), s: None }
    }

    fn connect(&self) -> std::io::Result<UnixStream> {
        let mut s = UnixStream::connect(&self.path)?;
        let mut hello = [0; 18];
        s.read_exact(&mut hello)?;
        assert_eq!(&hello[..16], b"NBDMAGICIHAVEOPT");
        let name = self.session.as_bytes();
        let mut out = 3u32.to_be_bytes().to_vec();
        out.extend(b"IHAVEOPT\0\0\0\x07");
        out.extend((name.len() as u32 + 6).to_be_bytes());
        out.extend((name.len() as u32).to_be_bytes());
        out.extend(name);
        out.extend([0, 0]);
        s.write_all(&out)?;
        loop {
            let mut head = [0; 20];
            s.read_exact(&mut head)?;
            let (kind, len) = (u32::from_be_bytes(head[12..16].try_into().unwrap()), u32::from_be_bytes(head[16..].try_into().unwrap()));
            let mut data = vec![0; len as usize];
            s.read_exact(&mut data)?;
            match kind {
                1 => return Ok(s),
                3 => {}
                _ => return Err(std::io::Error::other(String::from_utf8_lossy(&data).to_string())),
            }
        }
    }

    fn once(&mut self, kind: u16, block: u64, data: &[u8], len: usize) -> std::io::Result<Result<Vec<u8>, u32>> {
        if self.s.is_none() {
            self.s = Some(self.connect()?);
        }
        let s = self.s.as_mut().unwrap();
        let mut out = 0x2560_9513u32.to_be_bytes().to_vec();
        out.extend([0, 0]);
        out.extend(kind.to_be_bytes());
        out.extend(7u64.to_be_bytes());
        out.extend((block * BLOCK as u64).to_be_bytes());
        out.extend((len as u32).to_be_bytes());
        out.extend(data);
        s.write_all(&out)?;
        let mut head = [0; 16];
        s.read_exact(&mut head)?;
        let error = u32::from_be_bytes(head[4..8].try_into().unwrap());
        if error != 0 {
            return Ok(Err(error));
        }
        let mut data = vec![0; if kind == 0 { len } else { 0 }];
        s.read_exact(&mut data)?;
        Ok(Ok(data))
    }

    /// Insists until `limit`.
    fn ask(&mut self, kind: u16, block: u64, data: &[u8], len: usize, limit: Duration) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        loop {
            match self.once(kind, block, data, len) {
                Ok(r) => return r.map_err(|e| format!("error {e}")),
                Err(e) => {
                    self.s = None;
                    if start.elapsed() > limit {
                        return Err(e.to_string());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
}

const PATIENT: Duration = Duration::from_secs(60);

/// What is written in a block says which one it is and which version.
fn content(block: u64, version: u64) -> Vec<u8> {
    if version == 0 {
        return vec![0; BLOCK];
    }
    let mut x = block << 32 | version;
    (0..BLOCK / 8).flat_map(|_| { x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(block | 1); (x ^ x >> 29).to_le_bytes() }).collect()
}

const WORKERS: u64 = 6;
const PER_WORKER: u64 = 300;

/// Guests that write, read and check. `versions` is what they know to be confirmed.
struct Load {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicU64>,
    /// The longest that a request took.
    worst: Arc<AtomicU64>,
    versions: Arc<Vec<Mutex<(u64, u64)>>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

fn load(n: &Node, disk: u64, session: &str, versions: Arc<Vec<Mutex<(u64, u64)>>>) -> Load {
    let l = Load { stop: Default::default(), done: Default::default(), worst: Default::default(), versions, threads: Vec::new() };
    let threads = (0..WORKERS).map(|w| {
        let (stop, done, worst, versions) = (l.stop.clone(), l.done.clone(), l.worst.clone(), l.versions.clone());
        let mut c = Client::new(n, disk, session);
        std::thread::spawn(move || {
            let mut x = oxhive_store::random().unwrap() | 1;
            while !stop.load(Ordering::Relaxed) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let count = 1 + (x >> 40) % 40;
                let first = x % (PER_WORKER - count);
                let block = |i: u64| place(w, first + i);
                let start = Instant::now();
                let mut now: Vec<_> = (0..count).map(|i| versions[(w * PER_WORKER + first + i) as usize].lock().unwrap()).collect();
                let kind = if x >> 50 & 1 == 0 { 0 } else if x >> 51 & 15 == 0 { 6 } else { 1 };
                let new: Vec<u64> = now.iter().map(|v| if kind == 6 { 0 } else { v.1 + 1 }).collect();
                let len = count as usize * BLOCK;
                let data = if kind == 1 { new.iter().enumerate().flat_map(|(i, v)| content(block(i as u64), *v)).collect() } else { Vec::new() };
                match c.ask(kind, block(0), &data, len, PATIENT) {
                    Ok(got) if kind == 0 => {
                        for (i, d) in got.chunks(BLOCK).enumerate() {
                            assert!(d == content(block(i as u64), now[i].0), "block {} is not what was written", block(i as u64));
                        }
                    }
                    Ok(_) => now.iter_mut().zip(new).for_each(|(n, v)| **n = (v, n.1.max(v))),
                    Err(e) => panic!("the guest got an error: {e}"),
                }
                worst.fetch_max(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                done.fetch_add(1, Ordering::Relaxed);
            }
        })
    });
    Load { threads: threads.collect(), ..l }
}

/// Spread over all the disk.
fn place(worker: u64, i: u64) -> u64 {
    worker * 40_000 + i
}

fn versions() -> Arc<Vec<Mutex<(u64, u64)>>> {
    Arc::new((0..WORKERS * PER_WORKER).map(|_| Mutex::new((0, 0))).collect())
}

impl Load {
    fn progress(&self, what: &str) {
        let now = self.done.load(Ordering::Relaxed);
        let (start, before) = (Instant::now(), self.worst.swap(0, Ordering::Relaxed));
        wait(what, || self.done.load(Ordering::Relaxed) > now + 30 || self.threads.iter().any(|t| t.is_finished()));
        println!("{what}: 30 in {} ms, the longest {} ms and {before} before", start.elapsed().as_millis(), self.worst.load(Ordering::Relaxed));
    }

    fn end(self) -> Arc<Vec<Mutex<(u64, u64)>>> {
        self.stop.store(true, Ordering::Relaxed);
        self.threads.into_iter().for_each(|t| t.join().unwrap());
        println!("{} requests, the longest took {} ms", self.done.load(Ordering::Relaxed), self.worst.load(Ordering::Relaxed));
        self.versions
    }
}

fn verify(n: &Node, disk: u64, versions: &[Mutex<(u64, u64)>], session: &str) {
    let mut c = Client::new(n, disk, session);
    for w in 0..WORKERS {
        let got = c.ask(0, place(w, 0), &[], PER_WORKER as usize * BLOCK, PATIENT).unwrap();
        for (i, d) in got.chunks(BLOCK).enumerate() {
            let v = versions[w as usize * PER_WORKER as usize + i].lock().unwrap().0;
            assert!(d == content(place(w, i as u64), v), "worker {w}, block {i}: it should have version {v}");
        }
    }
}

fn complete(n: &Node, disk: u64) {
    let mut last = None;
    let start = Instant::now();
    while last.as_ref().is_none_or(|s: &api::DiskState| s.safety != Safety::Complete) {
        assert!(start.elapsed() < Duration::from_secs(60), "not complete: {last:?}");
        std::thread::sleep(Duration::from_millis(100));
        last = n.state(disk);
    }
}

#[test]
fn one_node_dies_at_any_moment() {
    let mut s = site(1, 2048);
    let d = create(&s.0[0], 1, 0);
    s.0[0].open(d.id, "vm", false).unwrap();
    let l = load(&s.0[0], d.id, "vm", versions());
    for i in 0..12 {
        l.progress("requests");
        std::thread::sleep(Duration::from_millis(i * 7));
        s.0[0].kill();
        s.0[0].start();
    }
    let v = l.end();
    verify(&s.0[0], d.id, &v, "vm");
}

#[test]
fn three_nodes_with_two_failing_in_turns() {
    let mut s = site(3, 2048);
    let d = create(&s.0[0], 3, 1);
    s.0[0].open(d.id, "vm", false).unwrap();
    assert!(s.0[1].open(d.id, "other", false).unwrap_err().contains("in use on n1"));
    let l = load(&s.0[0], d.id, "vm", versions());
    for round in 0..3 {
        for i in 1..3 {
            s.0[i].kill();
            l.progress("requests with a node dead");
            wait("the page to say so", || s.0[0].state(d.id).is_some_and(|s| s.safety == Safety::AtRisk && s.words.contains(&format!("n{}", i + 1))));
            s.0[i].start();
            complete(&s.0[0], d.id);
        }
        s.0[2].net.store(SLOW, Ordering::Relaxed);
        l.progress("requests with a slow node");
        s.0[2].net.store(CUT, Ordering::Relaxed);
        l.progress("requests with a node cut off");
        s.0[2].net.store(OPEN, Ordering::Relaxed);
        if round == 1 {
            // The service that serves the disk too.
            s.0[0].kill();
            s.0[0].start();
            l.progress("requests after a restart");
        }
        complete(&s.0[0], d.id);
    }
    // All the others away: the guest waits, and goes on when they are back.
    s.0[1].kill();
    s.0[2].kill();
    wait("it to stop", || s.0[0].state(d.id).is_some_and(|s| s.safety == Safety::Stopped));
    s.0[1].start();
    l.progress("requests after a full stop");
    let v = l.end();
    // It moves with the node that had it dead, first refusing because nobody knows if it is.
    s.0[2].start();
    complete(&s.0[0], d.id);
    let held = Client::new(&s.0[0], d.id, "vm");
    let _held = held.connect().unwrap();
    s.0[0].kill();
    wait("the refusal", || s.0[1].open(d.id, "moved", false).is_err_and(|e| e.contains("may still be running")));
    s.0[1].open(d.id, "moved", true).unwrap();
    verify(&s.0[1], d.id, &v, "moved");
    let l = load(&s.0[1], d.id, "moved", v);
    l.progress("requests in the other node");
    // The first one comes back with old data and a machine that thinks that the disk is its own.
    s.0[0].start();
    wait("the refusal", || Client::new(&s.0[0], d.id, "vm").connect().unwrap_err().to_string().contains("another node"));
    complete(&s.0[1], d.id);
    let v = l.end();
    drop(Client::new(&s.0[1], d.id, "moved").connect());
    wait("the disk to be free", || s.0[0].open(d.id, "again", false).is_ok());
    verify(&s.0[0], d.id, &v, "again");
    assert!(Client::new(&s.0[0], d.id, "vm").connect().is_err(), "the old machine must not get it even if it is free again");
}

#[test]
fn two_copies_and_a_witness() {
    let mut s = site(3, 2048);
    let d = create(&s.0[0], 2, 1);
    assert!(d.at.witness.is_some() && d.at.nodes.contains(&1));
    let (other, vote) = (*d.at.nodes.iter().find(|n| **n != 1).unwrap() as usize - 1, d.at.witness.unwrap() as usize - 1);
    s.0[0].open(d.id, "vm", false).unwrap();
    let mut l = load(&s.0[0], d.id, "vm", versions());
    for who in [other, vote, other] {
        s.0[who].kill();
        l.progress("requests with a node dead");
        s.0[who].start();
        complete(&s.0[0], d.id);
        // Stopped as in a machine that hangs, and then goes on.
        s.0[who].signal("-STOP");
        l.progress("requests with a node hung");
        s.0[who].signal("-CONT");
        complete(&s.0[0], d.id);
    }
    // The copy that stays behind can never pass for the latest, even with the witness.
    s.0[other].kill();
    l.progress("requests that the other copy does not have");
    let v = l.end();
    s.0[0].kill();
    s.0[other].start();
    wait("the refusal", || s.0[other].open(d.id, "moved", true).is_err_and(|e| e.contains("out of date")));
    s.0[0].start();
    wait("the disk", || s.0[other].open(d.id, "moved", true).is_ok());
    verify(&s.0[other], d.id, &v, "moved");
    complete(&s.0[other], d.id);
    // And with both of them up to date, either is enough.
    s.0[0].kill();
    l = load(&s.0[other], d.id, "moved", v);
    l.progress("requests with one copy");
    let v = l.end();
    verify(&s.0[other], d.id, &v, "moved");
}

/// Where a block is in the files of a node, if it is.
fn find(n: &Node, block: &[u8]) -> Option<(PathBuf, usize)> {
    std::fs::read_dir(n.dir.join("space/oxhive-store-p1")).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("seg-")).find_map(|f| {
        let d = std::fs::read(f.path()).unwrap_or_default();
        let at = d.windows(16).enumerate().find(|(i, w)| *w == &block[..16] && d[*i..].starts_with(block))?.0;
        Some((f.path(), at))
    })
}

/// Two copies lost what was confirmed, and the third one has what was written after it, which was cut short. The disk goes
/// on, and that data can be read, byte by byte, from any node until it is discarded.
#[test]
fn what_only_one_node_still_has_is_put_aside() {
    let mut s = site(3, 2048);
    let d = create(&s.0[0], 3, 1);
    s.0[0].open(d.id, "vm", false).unwrap();
    let mut c = Client::new(&s.0[0], d.id, "vm");
    for b in 0..200 {
        c.ask(1, b, &content(b, 1), BLOCK, PATIENT).unwrap();
    }
    complete(&s.0[0], d.id);
    [1, 2].iter().for_each(|n: &usize| s.0[*n].signal("-STOP"));
    std::thread::spawn(move || _ = c.once(1, 70, &content(70, 2), BLOCK));
    wait("the write that nobody confirms", || find(&s.0[0], &content(70, 2)).is_some());
    s.0.iter_mut().for_each(Node::kill);
    for n in &s.0[1..] {
        let (file, at) = find(n, &content(70, 1)).expect("it was confirmed");
        use std::io::{Seek, SeekFrom};
        let mut f = std::fs::File::options().write(true).open(file).unwrap();
        f.seek(SeekFrom::Start(at as u64 + 2000)).unwrap();
        f.write_all(b"silent damage").unwrap();
    }
    s.0[1].start();
    s.0[2].start();
    wait("the disk", || s.0[1].open(d.id, "moved", true).is_ok());
    let mut c = Client::new(&s.0[1], d.id, "moved");
    assert!(c.ask(0, 71, &[], BLOCK, PATIENT).unwrap() == content(71, 1));
    s.0[0].start();
    let count = |n: &Node| n.ask::<Vec<PoolState>>(Ask::Status {}).unwrap()[0].asides.get(&d.id).copied().unwrap_or(0);
    wait("what was put aside to be known everywhere", || s.0.iter().all(|n| count(n) == 1));
    // Also from those that do not use the disk.
    for n in &s.0 {
        let all: Vec<api::PutAside> = n.ask(Ask::Asides { disk: d.id }).unwrap();
        assert!(all.len() == 1 && all[0].at == Some(70 * BLOCK as u64) && all[0].node == Some(1) && all[0].written <= all[0].kept, "{all:?}");
        let data: Vec<u8> = n.ask(Ask::TakeAside { disk: d.id, pieces: vec![(all[0].part, all[0].place)] }).unwrap();
        assert!(data == content(70, 2), "it is not what was written");
    }
    assert!(c.ask(0, 70, &[], BLOCK, PATIENT).is_err(), "what was confirmed is lost, and nobody says otherwise");
    for b in (0..200).filter(|b| *b != 70) {
        assert!(c.ask(0, b, &[], BLOCK, PATIENT).unwrap() == content(b, 1), "block {b}");
    }
    // Nobody uses it, and everything starts again.
    drop(c);
    s.0.iter_mut().for_each(Node::kill);
    s.0.iter_mut().for_each(Node::start);
    let mut all = Vec::new();
    wait("the disk again", || s.0[2].ask::<Vec<api::PutAside>>(Ask::Asides { disk: d.id }).map(|a| all = a).is_ok());
    assert_eq!((all.len(), count(&s.0[2])), (1, 1));
    let pieces = vec![(all[0].part, all[0].place)];
    assert!(s.0[2].ask::<Vec<u8>>(Ask::TakeAside { disk: d.id, pieces: pieces.clone() }).unwrap() == content(70, 2));
    assert!(s.0[2].ask::<bool>(Ask::DiscardAside { disk: d.id, pieces }).unwrap());
    assert_eq!(s.0[2].ask::<Vec<api::PutAside>>(Ask::Asides { disk: d.id }).unwrap(), vec![]);
    wait("that it is discarded to be known", || s.0.iter().all(|n| count(n) == 0));
}

/// Nobody is connected for a while, as when the service of a node starts again before its machine is back,
/// and meanwhile there is something to repair. Repairing is not using: the machine gets its disk again.
#[test]
fn a_repair_does_not_take_a_disk_from_its_machine() {
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    let limit = Duration::from_secs(20);
    s.0[2].open(d, "vm", false).unwrap();
    s.0[1].kill();
    Client::new(&s.0[2], d, "vm").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
    // Longer than a disk stays taken with nobody using it.
    std::thread::sleep(Duration::from_secs(8));
    s.0[1].start();
    complete(&s.0[2], d);
    let mut c = Client::new(&s.0[2], d, "vm");
    assert_eq!(c.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 1));
    // And now its node is away too when the one that was missing comes back, as in an update.
    s.0[1].kill();
    c.ask(1, 0, &content(0, 2), BLOCK, limit).unwrap();
    drop(c);
    std::thread::sleep(Duration::from_secs(8));
    s.0[2].kill();
    s.0[1].start();
    // The repair is left to it for a while, and meanwhile nobody says that everything is there.
    wait("it to be said", || s.0[0].state(d).is_some_and(|x| x.safety == Safety::AtRisk && x.words.contains("up to date")));
    std::thread::sleep(Duration::from_secs(20));
    s.0[2].start();
    let mut c = Client::new(&s.0[2], d, "vm");
    assert_eq!(c.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 2));
    c.ask(1, 0, &content(0, 3), BLOCK, limit).unwrap();
}

/// The node of a machine is cut off, and another one takes the disk and writes. The first one, with its clock an
/// hour ahead, had an attempt that reached only its own replica, whose epoch is now the highest. Back with the
/// others it neither gets the disk again nor seals anything, and what the second one wrote is all there.
#[test]
fn a_machine_does_not_come_back_over_another() {
    use oxhive_store::{disk::FileDisk, engine, export, proto, replica::Replica, writer};
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    let limit = Duration::from_secs(20);
    s.0[0].open(d, "vm", false).unwrap();
    Client::new(&s.0[0], d, "vm").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
    complete(&s.0[0], d);
    s.0[0].kill();
    wait("the second one", || s.0[1].open(d, "other", true).is_ok());
    let mut c = Client::new(&s.0[1], d, "other");
    (0..100).for_each(|b| _ = c.ask(1, b, &content(b, 2), BLOCK, limit).unwrap());

    // What it leaves if it dies after writing down the attempt and before asking the others.
    let replica = |n: &Node| Replica::new(engine::Engine::open(Box::new(FileDisk::open(&n.dir.join("space/oxhive-store-p1")).unwrap()), engine::Config::default()).unwrap());
    let seals = |r: &Replica| -> Vec<u64> { (0..export::SHARDS).map(|i| r.engine.meta(export::volume(d, i)).unwrap().sealed) .collect() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let high = ((now + 3600) << 8 | 1) * writer::EPOCH_STEP;
    let mut r = replica(&s.0[0]);
    let first = seals(&r);
    for i in 0..export::SHARDS {
        let vol = export::volume(d, i);
        let blocks = r.engine.meta(vol).unwrap().blocks;
        let answer = r.handle(proto::Lease { vol, epoch: high, nonce: proto::nonce_of(1, 5 + i) }, proto::Request::Prepare { blocks, guard: None });
        assert!(matches!(answer, proto::Response::Ok(_)), "{answer:?}");
    }
    drop(r);
    let file = s.0[0].dir.join("store/sessions.json");
    let mut all: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    all["all"][0]["after"] = high.into();
    std::fs::write(&file, all.to_string()).unwrap();

    // Away for long enough for the disk to be closed there, and then repaired by whoever had it last.
    c.s = None;
    s.0[0].start();
    let mut machine = Client::new(&s.0[0], d, "vm");
    // It is refused with an error, or is never let in.
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(20) {
        assert!(machine.once(0, 0, &[], BLOCK).is_ok_and(|r| r.is_err()) || machine.s.take().is_none(), "the machine has the disk again");
        std::thread::sleep(Duration::from_millis(200));
    }
    // An attempt that never had it does not take it from whoever has it, nor makes the repair its own.
    (0..100).for_each(|b| assert_eq!(c.ask(0, b, &[], BLOCK, limit).unwrap(), content(b, 2)));
    // Nor does another machine of that node take it from the one that is using it.
    let why = s.0[0].open(d, "another", false).map(|_| ()).expect_err("it took a disk that is in use");
    assert!(why.to_string().contains("in use on"), "{why}");
    s.0.iter_mut().for_each(Node::kill);
    let found: Vec<Vec<u64>> = s.0.iter().map(|n| seals(&replica(n))).collect();
    s.0.iter_mut().for_each(Node::start);
    wait("the disk", || s.0[2].open(d, "third", true).is_ok());
    let mut c = Client::new(&s.0[2], d, "third");
    (0..100).for_each(|b| assert_eq!(c.ask(0, b, &[], BLOCK, limit).unwrap(), content(b, 2)));
    complete(&s.0[2], d);
    assert!(found[0] == first || found[0].iter().all(|e| writer::granted_to(*e) == 2), "it sealed its own replica: {found:?}");
    assert!(found[1..].iter().flatten().all(|e| writer::granted_to(*e) == 2), "it sealed another replica: {found:?}");
}

#[test]
fn a_replaced_node_and_a_damaged_one() {
    let mut s = site(3, 2048);
    let d = create(&s.0[0], 3, 1);
    s.0[0].open(d.id, "vm", false).unwrap();
    let l = load(&s.0[0], d.id, "vm", versions());
    // Silent damage in what node 2 keeps, all over the place.
    let folder = s.0[1].dir.join("space/oxhive-store-p1");
    wait("enough to be written", || std::fs::read_dir(&folder).unwrap().flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum::<u64>() > 30 << 20);
    let mut hit = 0;
    for f in std::fs::read_dir(&folder).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("seg-")) {
        let mut b = std::fs::File::options().read(true).write(true).open(f.path()).unwrap();
        let len = b.metadata().unwrap().len();
        for at in (100_000..len.saturating_sub(2_000_000)).step_by(700_001) {
            use std::io::{Seek, SeekFrom};
            b.seek(SeekFrom::Start(at)).unwrap();
            b.write_all(b"silent damage").unwrap();
            hit += 1;
        }
    }
    assert!(hit > 0);
    wait("the scrub to find it", || s.0[1].ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes[1].damaged > 0));
    l.progress("requests");
    complete(&s.0[0], d.id);
    // A new computer in the place of node 3.
    let gone = s.0[2].member.clone();
    s.0[2].kill();
    let mut new = node(&s.1.join("new"), 3);
    new.member = Member { replaced: true, name: "n3b".into(), ..new.member.clone() };
    assert_ne!(gone.fingerprint, new.member.fingerprint);
    s.0[2] = new;
    pair(&s.0);
    s.0[2].start();
    let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 2, members: s.0.iter().map(|n| n.member.clone()).collect(), failures: 0 };
    let share = |n: &Node| Share { pool: pool.clone(), folder: n.dir.join("space"), capacity_mib: 2048 };
    s.0[2].ask::<bool>(Ask::Join { share: share(&s.0[2]) }).unwrap();
    // One of the others is enough: they tell each other.
    s.0[1].ask::<bool>(Ask::Join { share: share(&s.0[1]) }).unwrap();
    wait("the news", || s.0[0].ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].share.pool.rev == 2));
    wait("the new node to be connected", || s.0[0].ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes[2].connected));
    complete(&s.0[0], d.id);
    let v = l.end();
    // With the node that had it dead, the new one and the repaired one have everything.
    s.0[0].kill();
    s.0[2].open(d.id, "moved", true).unwrap();
    verify(&s.0[2], d.id, &v, "moved");
    // Deleted while node 1 was away: it finds out.
    drop(l_free(&s.0[2], d.id));
    wait("it to be deleted", || s.0[2].ask::<bool>(Ask::Delete { disk: d.id, mine: false }).is_ok());
    s.0[0].start();
    wait("the news", || s.0[0].state(d.id).is_none() && !s.0[0].socket(d.id).exists());
}

/// Connects and leaves, so that a machine that was starting no longer counts.
fn l_free(n: &Node, disk: u64) -> Client {
    let mut c = Client::new(n, disk, "moved");
    c.ask(0, 0, &[], BLOCK, PATIENT).unwrap();
    c
}

#[test]
fn a_full_node_says_so() {
    let s = site(1, 1024);
    let d = create(&s.0[0], 1, 0);
    let mut c = Client::new(&s.0[0], d.id, "");
    let data = content(1, 1).repeat(256);
    let full = (0..2000u64).find_map(|i| c.ask(1, i * 256, &data, data.len(), PATIENT).err());
    assert_eq!(full.as_deref(), Some("error 28"));
    assert!(c.ask(0, 0, &[], BLOCK, PATIENT).unwrap() == content(1, 1));
    // Freeing makes room.
    c.ask(4, 0, &[], 400 * 256 * BLOCK, PATIENT).unwrap();
    let start = Instant::now();
    while c.ask(1, 0, &data, data.len(), PATIENT).is_err() {
        assert!(start.elapsed() < Duration::from_secs(60));
    }
}

#[test]
fn notes_survive_the_loss_of_a_node() {
    use oxhive_store::notes::Note;
    let mut s = site(3, 1024);
    let put = |n: &Node, epoch, turn, text: &str| n.ask::<bool>(Ask::Put { pool: "p1".into(), note: Note { name: "machine-1".into(), epoch, turn, text: text.into() } });
    let get = |n: &Node| n.ask::<Option<Note>>(Ask::Get { pool: "p1".into(), name: "machine-1".into() }).map(|n| n.map(|n| n.text));
    assert_eq!(get(&s.0[1]).unwrap(), None);
    put(&s.0[0], 1, 1, "a").unwrap();
    s.0[2].kill();
    wait("the loss to be noticed", || put(&s.0[0], 1, 2, "b").is_ok());
    s.0[0].kill();
    // The only one left does not know whether there is a newer one.
    wait("the loss to be noticed", || get(&s.0[1]).is_err());
    assert!(put(&s.0[1], 2, 1, "c").is_err());
    s.0[2].start();
    wait("the other one", || get(&s.0[1]).is_ok());
    // What was half kept may stay, but is never undone.
    assert_eq!(get(&s.0[2]).unwrap().unwrap(), "c");
    put(&s.0[2], 3, 1, "d").unwrap();
    s.0[0].start();
    wait("the first one", || get(&s.0[0]).is_ok_and(|t| t.as_deref() == Some("d")));
    assert!(put(&s.0[0], 1, 3, "late").unwrap_err().contains("newer"));
}

/// One whose note is damaged knows that it had one, so it does not keep an older one in its place,
/// nor counts for those that did.
#[test]
fn a_damaged_note_does_not_let_an_older_one_in() {
    use oxhive_store::notes::Note;
    let mut s = site(3, 1024);
    let put = |n: &Node, epoch, text: &str| n.ask::<bool>(Ask::Put { pool: "p1".into(), note: Note { name: "machine-1".into(), epoch, turn: 1, text: text.into() } });
    let get = |n: &Node| n.ask::<Option<Note>>(Ask::Get { pool: "p1".into(), name: "machine-1".into() }).map(|n| n.map(|n| n.text));
    let file = s.0[0].dir.join("store/notes/p1/machine-1.json");
    put(&s.0[0], 3, "old").unwrap();
    s.0[2].kill();
    wait("the loss to be noticed", || put(&s.0[0], 5, "new").is_ok());
    // The first one has it damaged, the second one is away and the third one never knew of it.
    s.0[1].kill();
    std::fs::write(&file, b"{").unwrap();
    s.0[2].start();
    let begun = Instant::now();
    // More than the time in which each one tells the others what it has.
    while begun.elapsed() < Duration::from_secs(25) {
        assert!(put(&s.0[2], 4, "late").is_err() && get(&s.0[0]).is_err() && get(&s.0[2]).is_err());
        std::thread::sleep(Duration::from_millis(500));
    }
    s.0[1].start();
    wait("it to be known again", || get(&s.0[0]).is_ok_and(|t| t.as_deref() == Some("new")));
    assert!(serde_json::from_slice::<Note>(&std::fs::read(&file).unwrap()).unwrap().text == "new");
}

/// A node goes back to an old copy of its folder while the only other one that knows what came later
/// is away. When that one returns the disk stops, says so and waits for a person.
#[test]
fn a_disk_that_was_forgotten_waits_for_a_decision() {
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    let limit = Duration::from_secs(20);
    s.0[0].open(d, "a", false).unwrap();
    Client::new(&s.0[0], d, "a").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
    complete(&s.0[0], d);
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        let _ = std::fs::remove_dir_all(to);
        assert!(Command::new("cp").arg("-a").args([from, to]).status().unwrap().success());
    };
    let (space, old) = (s.0[1].dir.join("space"), s.1.join("old"));
    s.0[1].kill();
    copy(&space, &old);
    s.0[1].start();
    s.0[2].kill();
    wait("the second one", || s.0[0].open(d, "b", true).is_ok());
    Client::new(&s.0[0], d, "b").ask(1, 0, &content(0, 2), BLOCK, limit).unwrap();
    s.0[0].kill();
    s.0[1].kill();
    copy(&old, &space);
    s.0[1].start();
    s.0[2].start();
    wait("those two", || s.0[1].open(d, "c", true).is_ok());
    let mut c = Client::new(&s.0[1], d, "c");
    assert_eq!(c.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 1));

    s.0[0].start();
    wait("it to stop", || s.0[1].state(d).is_some_and(|x| x.forgotten));
    let state = s.0[1].state(d).unwrap();
    assert!(state.safety == api::Safety::Stopped && state.words.contains("n1 holds newer data"), "{state:?}");
    // Since when, and since when it has gone on without that.
    assert!(state.words.matches(" UTC").count() == 2, "{state:?}");
    wait("the others to know", || s.0[0].dir.join(format!("store/notes/p1/stop-{d:012x}.json")).exists() && s.0[2].open(d, "d", true).is_err_and(|e| e.contains("holds newer data")));
    assert!(s.0[1].ask::<bool>(Ask::GoOn { disk: d ^ 1 }).is_err());
    // From another node than the one that uses it.
    s.0[2].ask::<bool>(Ask::GoOn { disk: d }).unwrap();
    assert_eq!(c.ask(0, 0, &[], BLOCK, Duration::from_secs(40)).unwrap(), content(0, 1));
    complete(&s.0[1], d);
    assert!(!s.0[1].state(d).unwrap().forgotten && s.0[1].ask::<bool>(Ask::GoOn { disk: d }).is_err());
    // What was given up does not come back, nor in the node that had it.
    c.ask(1, 1, &content(1, 3), BLOCK, limit).unwrap();
    s.0[0].kill();
    s.0[0].start();
    complete(&s.0[1], d);
    drop(c);
    wait("the one that had it", || s.0[0].open(d, "e", true).is_ok());
    let mut e = Client::new(&s.0[0], d, "e");
    assert_eq!((e.ask(0, 0, &[], BLOCK, limit).unwrap(), e.ask(0, 1, &[], BLOCK, limit).unwrap()), (content(0, 1), content(1, 3)));
}

/// Two of three go back to how they were, and the one that remembers comes later. If nobody has used the disk
/// meanwhile, its data is the good one: the others alone have nothing to repair, and do not take it.
#[test]
fn the_one_that_remembers_can_come_later() {
    let mut s = site(3, 1024);
    let d = create(&s.0[1], 3, 1).id;
    let limit = Duration::from_secs(20);
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        let _ = std::fs::remove_dir_all(to);
        assert!(Command::new("cp").arg("-a").args([from, to]).status().unwrap().success());
    };
    s.0[1].open(d, "a", false).unwrap();
    Client::new(&s.0[1], d, "a").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
    complete(&s.0[1], d);
    // Closed in order, as when the machine is shut down.
    wait("it to be closed", || s.0[1].state(d).is_some_and(|x| x.used_by.is_none() && x.safety == Safety::Complete));
    std::thread::sleep(Duration::from_secs(8));
    s.0.iter_mut().for_each(Node::kill);
    for n in &s.0[1..] {
        copy(&n.dir, &s.1.join(format!("old-{}", n.member.name)));
    }
    s.0.iter_mut().for_each(Node::start);
    wait("the three", || s.0[1].open(d, "b", true).is_ok());
    let mut b = Client::new(&s.0[1], d, "b");
    b.ask(1, 0, &content(0, 2), BLOCK, limit).unwrap();
    complete(&s.0[1], d);
    s.0.iter_mut().for_each(Node::kill);
    for n in &s.0[1..] {
        copy(&s.1.join(format!("old-{}", n.member.name)), &n.dir);
    }
    s.0[1].start();
    s.0[2].start();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        assert!(s.0[1].state(d).is_none_or(|x| x.safety != Safety::Complete), "one is away");
        std::thread::sleep(Duration::from_millis(500));
    }
    s.0[0].start();
    complete(&s.0[1], d);
    wait("the second one", || s.0[1].open(d, "c", true).is_ok());
    assert_eq!(Client::new(&s.0[1], d, "c").ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 2), "what was confirmed is forgotten");
}

/// The same, but the ones that forgot are used and closed before the other comes back: there is nothing under way that
/// could notice it, only what the disk remembers of its uses.
#[test]
fn a_use_that_ended_does_not_hide_what_was_forgotten() {
    let mut s = site(3, 1024);
    let d = create(&s.0[1], 3, 1).id;
    let limit = Duration::from_secs(20);
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        let _ = std::fs::remove_dir_all(to);
        assert!(Command::new("cp").arg("-a").args([from, to]).status().unwrap().success());
    };
    let closed = |n: &Node, safety| wait("it to be closed", || n.state(d).is_some_and(|x| x.used_by.is_none() && x.safety == safety));
    s.0[1].open(d, "a", false).unwrap();
    Client::new(&s.0[1], d, "a").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
    complete(&s.0[1], d);
    closed(&s.0[1], Safety::Complete);
    std::thread::sleep(Duration::from_secs(8));
    s.0.iter_mut().for_each(Node::kill);
    for n in &s.0[1..] {
        copy(&n.dir, &s.1.join(format!("old-{}", n.member.name)));
    }
    s.0.iter_mut().for_each(Node::start);
    wait("the three", || s.0[1].open(d, "b", true).is_ok());
    Client::new(&s.0[1], d, "b").ask(1, 0, &content(0, 2), BLOCK, limit).unwrap();
    complete(&s.0[1], d);
    s.0.iter_mut().for_each(Node::kill);
    for n in &s.0[1..] {
        copy(&s.1.join(format!("old-{}", n.member.name)), &n.dir);
    }
    s.0[1].start();
    s.0[2].start();
    wait("the two that forgot", || s.0[1].open(d, "c", true).is_ok());
    Client::new(&s.0[1], d, "c").ask(1, 0, &content(0, 3), BLOCK, limit).unwrap();
    closed(&s.0[1], Safety::AtRisk);
    std::thread::sleep(Duration::from_secs(8));
    s.0[0].start();
    wait("it to stop", || s.0[1].state(d).is_some_and(|x| x.safety == Safety::Stopped && x.forgotten));
}

/// Two of three go back, and before the other one comes something looks at the disk: a list of its snapshots is enough. To look
/// is to take it, and that must not cost what only the third one remembers. If anything was written, even in another part of
/// the disk, it is a person who decides: what each of them has cannot be mixed.
#[test]
fn to_look_at_a_disk_does_not_give_up_what_another_node_remembers() {
    for writes in [false, true] {
        let mut s = site(3, 1024);
        let d = create(&s.0[1], 3, 1).id;
        let limit = Duration::from_secs(20);
        let copy = |from: &std::path::Path, to: &std::path::Path| {
            let _ = std::fs::remove_dir_all(to);
            assert!(Command::new("cp").arg("-a").args([from, to]).status().unwrap().success());
        };
        s.0[1].open(d, "a", false).unwrap();
        Client::new(&s.0[1], d, "a").ask(1, 0, &content(0, 1), BLOCK, limit).unwrap();
        complete(&s.0[1], d);
        wait("it to be closed", || s.0[1].state(d).is_some_and(|x| x.used_by.is_none() && x.safety == Safety::Complete));
        std::thread::sleep(Duration::from_secs(8));
        s.0.iter_mut().for_each(Node::kill);
        for n in &s.0[1..] {
            copy(&n.dir, &s.1.join(format!("old-{}", n.member.name)));
        }
        s.0.iter_mut().for_each(Node::start);
        wait("the three", || s.0[1].open(d, "b", true).is_ok());
        Client::new(&s.0[1], d, "b").ask(1, 0, &content(0, 2), BLOCK, limit).unwrap();
        complete(&s.0[1], d);
        s.0.iter_mut().for_each(Node::kill);
        for n in &s.0[1..] {
            copy(&s.1.join(format!("old-{}", n.member.name)), &n.dir);
        }
        s.0[1].start();
        s.0[2].start();
        wait("those two", || s.0[1].state(d).is_some_and(|x| x.safety == Safety::AtRisk));
        // Without the name of a session, as `qemu-img` does it.
        let mut tool = Client::new(&s.0[1], d, "");
        assert_eq!(tool.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 1));
        // In another volume than the one where the third one has something.
        let far = 64 * 3;
        if writes {
            tool.ask(1, far, &content(far, 5), BLOCK, limit).unwrap();
        }
        drop(tool);
        // For long enough to be closed, and to be taken again to complete it.
        std::thread::sleep(Duration::from_secs(25));
        assert!(!s.0[1].state(d).unwrap().forgotten);
        s.0[0].start();
        if writes {
            wait("it to stop", || s.0[1].state(d).is_some_and(|x| x.safety == Safety::Stopped && x.forgotten));
            continue;
        }
        complete(&s.0[1], d);
        wait("the second one", || s.0[1].open(d, "c", true).is_ok());
        let mut c = Client::new(&s.0[1], d, "c");
        assert_eq!(c.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, 2), "what was confirmed is forgotten");
        c.ask(1, far, &content(far, 6), BLOCK, limit).unwrap();
        complete(&s.0[1], d);
    }
}

/// How long it takes to open a disk that another node has just used, and its first write and the next one, with this
/// program and, in turns, with that of `OXHIVE_BEFORE` if there is one. It only measures.
#[test]
#[ignore = "only measures"]
fn what_opening_costs() {
    let mut programs = vec![("now", PathBuf::from(env!("CARGO_BIN_EXE_oxhive-store")))];
    programs.extend(std::env::var_os("OXHIVE_BEFORE").map(|p| ("before", p.into())));
    let mut took: [[Vec<f64>; 3]; 2] = Default::default();
    let limit = Duration::from_secs(20);
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    for turn in 0..6 {
        let which = [0, 1, 1, 0][turn % 4] % programs.len();
        for n in &mut s.0 {
            n.kill();
            n.exe = programs[which].1.clone();
            n.start();
        }
        wait("the three", || s.0[0].ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes.iter().all(|n| n.connected)));
        for round in 0..20 {
            let n = &s.0[round % 2];
            let who = format!("{turn}-{round}");
            let t = Instant::now();
            n.open(d, &who, true).unwrap();
            let mut c = Client::new(n, d, &who);
            took[which][0].push(t.elapsed().as_secs_f64() * 1e3);
            for (i, took) in took[which].iter_mut().enumerate().skip(1) {
                let t = Instant::now();
                c.ask(1, 0, &content(0, (turn * 100 + round * 2 + i) as u64), BLOCK, limit).unwrap();
                took.push(t.elapsed().as_secs_f64() * 1e3);
            }
            complete(n, d);
        }
    }
    for (which, all) in programs.iter().map(|p| p.0).zip(&mut took) {
        for (what, t) in ["opening", "first write", "next write"].iter().zip(all) {
            t.sort_by(f64::total_cmp);
            println!("{which}, {what}: median {:.2} ms, nine of ten under {:.2} ms, {} times", t[t.len() / 2], t[t.len() * 9 / 10], t.len());
        }
    }
}

/// Reads with `qemu-img bench`: how many, at once, bytes of each and from the beginning of one to that of the next.
struct Shape(&'static str, u32, u32, u32, u32);

/// How many in each second.
fn bench(target: &str, s: &Shape) -> f64 {
    bench_of(target, s, false)
}

fn bench_of(target: &str, s: &Shape, writes: bool) -> f64 {
    let s = Shape(s.0, s.1 * std::env::var("OXHIVE_TIMES").map_or(1, |t| t.parse::<u32>().unwrap()), s.2, s.3, s.4);
    let n = |n: u32| n.to_string();
    let out = Command::new("qemu-img").arg("bench").args(writes.then_some("-w")).args(["--image-opts", "-c", &n(s.1), "-d", &n(s.2), "-s", &n(s.3), "-S", &n(s.4), target]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let took = text.split("Run completed in ").nth(1).and_then(|t| t.split(' ').next()).and_then(|t| t.parse::<f64>().ok());
    s.1 as f64 / took.unwrap_or_else(|| panic!("{text}{}", String::from_utf8_lossy(&out.stderr)))
}

/// Takes what is in a folder out of the memory of the system, so that the drive has to be read.
fn cool(dir: &std::path::Path) {
    for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
        if f.is_dir() {
            cool(&f);
            continue;
        }
        let f = std::fs::File::open(f).unwrap();
        f.sync_all().unwrap();
        rustix::fs::fadvise(&f, 0, None, rustix::fs::Advice::DontNeed).unwrap();
    }
}

/// How many reads there are in each second, from memory and from the drive, with this program and, in turns, with that of
/// `OXHIVE_BEFORE` if there is one, and from a file. It only measures. `OXHIVE_ROUNDS` of each, 6 by default, `OXHIVE_TIMES`
/// longer, and `OXHIVE_ONLY` one of the lines that it says.
#[test]
#[ignore = "only measures"]
fn what_reading_costs() {
    const SMALL: u32 = BLOCK as u32;
    const BIG: u32 = 1 << 20;
    // Far enough for each one to be in another part of the disk.
    const FAR: u32 = 65 * SMALL;
    let hot = [
        Shape("4 KiB, one at a time", 4000, 1, SMALL, FAR),
        Shape("4 KiB, 32 at once", 40_000, 32, SMALL, FAR),
        Shape("1 MiB, one at a time", 1500, 1, BIG, BIG),
        Shape("1 MiB, 8 at once", 4000, 8, BIG, BIG),
    ];
    let cold = [Shape("4 KiB, 32 at once, from the drive", 6000, 32, SMALL, FAR), Shape("1 MiB, 8 at once, from the drive", 500, 8, BIG, BIG)];
    let busy = Shape("4 KiB, 32 at once, while another disk is written", 10_000, 32, SMALL, FAR);
    let mut programs = vec![("now", PathBuf::from(env!("CARGO_BIN_EXE_oxhive-store")))];
    programs.extend(std::env::var_os("OXHIVE_BEFORE").map(|p| ("before", p.into())));
    let rounds = std::env::var("OXHIVE_ROUNDS").map_or(6, |r| r.parse().unwrap());
    let mut s = site_of(3, 6144, true);
    let disks: Vec<(&str, u64)> = [("1 copy", 1, 0), ("2 copies", 2, 0), ("3 copies", 3, 1)].map(|(what, copies, failures)| (what, create(&s.0[0], copies, failures).id)).into();
    let other = create(&s.0[0], 3, 1).id;
    let mib = |i: u64| (0..256).flat_map(|b| content(i * 256 + b, 1)).collect::<Vec<_>>();
    let file = s.1.join("file");
    std::fs::create_dir(&file).unwrap();
    let mut plain = std::fs::File::create(file.join("raw")).unwrap();
    for (_, d) in &disks {
        s.0[0].open(*d, "fill", true).unwrap();
    }
    let mut fill: Vec<Client> = disks.iter().map(|(_, d)| Client::new(&s.0[0], *d, "fill")).collect();
    for i in 0..1024 {
        let data = mib(i);
        plain.write_all(&data).unwrap();
        for c in &mut fill {
            c.ask(1, i * 256, &data, data.len(), PATIENT).unwrap();
        }
    }
    drop((fill, plain));
    let plain = file.join("raw").display().to_string();
    let only = std::env::var("OXHIVE_ONLY").ok();
    // What the drive gave, for whoever doubts that it was read.
    let given = || std::fs::read_to_string("/proc/vmstat").unwrap().lines().find_map(|l| l.strip_prefix("pgpgin ")?.parse::<u64>().ok()).unwrap() / 1024;
    let mut took: std::collections::BTreeMap<(String, usize), Vec<f64>> = Default::default();
    for turn in 0..rounds * programs.len() {
        let which = [0, 1, 1, 0][turn % 4] % programs.len();
        for n in &mut s.0 {
            n.kill();
            n.exe = programs[which].1.clone();
            n.start();
        }
        wait("the three", || s.0.iter().all(|n| n.ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes.iter().all(|n| n.connected && n.problem.is_none()))));
        let who = format!("turn{turn}");
        let n = &s.0[0];
        // What was written, and not the rest: a disk has more room than its size, and what is empty is not read from anywhere.
        let target = |d: u64| format!("driver=raw,size=1073741824,file.driver=nbd,file.server.type=unix,file.server.path={},file.export={who}", n.socket(d).display());
        let folders: Vec<PathBuf> = s.0.iter().map(|n| n.dir.join("space")).chain([file.clone()]).collect();
        let mut places = vec![("a file", format!("driver=raw,file.driver=file,file.filename={plain}"))];
        for (what, d) in disks.iter().copied().chain([("", other)]) {
            n.open(d, &who, true).unwrap();
            complete(n, d);
            places.push((what, target(d)));
        }
        // Nothing is worth measuring if what is read is not what was written.
        for (_, d) in &disks {
            let mut c = Client::new(n, *d, &who);
            for i in (0..1024).step_by(37) {
                assert!(c.ask(0, i * 256, &[], 1 << 20, PATIENT).unwrap() == mib(i), "it is not what was written");
            }
        }
        places.pop();
        for (what, at) in &places {
            let wanted = |s: &&Shape| only.as_ref().is_none_or(|o| *o == format!("{what}: {}", s.0));
            for shape in hot.iter().filter(wanted) {
                took.entry((format!("{what}: {}", shape.0), which)).or_default().push(bench(at, shape));
            }
            for shape in cold.iter().filter(wanted) {
                folders.iter().for_each(|f| cool(f));
                let before = given();
                took.entry((format!("{what}: {}", shape.0), which)).or_default().push(bench(at, shape));
                let (gave, asked) = (given() - before, (u64::from(shape.1) * u64::from(shape.3)) >> 20);
                println!("{what}: {}, {}: the drive gave {gave} MiB", shape.0, programs[which].0);
                assert!(gave >= asked / 2, "it was read from memory");
            }
            if !wanted(&&busy) {
                continue;
            }
            let mut writing = Command::new("qemu-img").args(["bench", "-w", "--image-opts", "-c", "100000000", "-d", "8", "-s", "4096", "-S", "266240", &target(other)]).stdout(Stdio::null()).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            took.entry((format!("{what}: {}", busy.0), which)).or_default().push(bench(at, &busy));
            assert!(writing.try_wait().unwrap().is_none(), "nothing was being written");
            writing.kill().unwrap();
            writing.wait().unwrap();
        }
    }
    println!("{} processors", std::thread::available_parallelism().unwrap());
    for ((what, which), t) in &mut took {
        t.sort_by(f64::total_cmp);
        println!("{what}, {}: median {:.0} each second, from {:.0} to {:.0}, {} rounds", programs[*which].0, t[t.len() / 2], t[0], t[t.len() - 1], t.len());
    }
}

/// Seconds of processor that something has used: a process, or what this one waited for.
fn used(who: Option<u32>) -> f64 {
    let text = std::fs::read_to_string(who.map_or("/proc/self/stat".into(), |p| format!("/proc/{p}/stat"))).unwrap();
    let f: Vec<&str> = text.rsplit_once(") ").unwrap().1.split(' ').collect();
    // utime and stime, or those of its children.
    let i = if who.is_some() { 11 } else { 13 };
    (f[i].parse::<f64>().unwrap() + f[i + 1].parse::<f64>().unwrap()) / 100.0
}

/// The most that could be had without NBD in between: the same requests from `qemu-img bench` and from inside the service, with each of the
/// programs of `OXHIVE_PROGRAMS` ("name=path name=path"), taking turns. For each, how many a second and the processor of each one.
#[test]
#[ignore = "only measures"]
fn what_nbd_costs() {
    const SMALL: u32 = BLOCK as u32;
    const BIG: u32 = 1 << 20;
    const FAR: u32 = 65 * SMALL;
    // Whether it writes, and whether it is from the drive.
    let shapes = [
        (Shape("read 4 KiB, 1 at once", 5000, 1, SMALL, FAR), false, false),
        (Shape("read 4 KiB, 16 at once", 30_000, 16, SMALL, FAR), false, false),
        (Shape("read 4 KiB, 32 at once", 30_000, 32, SMALL, FAR), false, false),
        (Shape("read 1 MiB, 1 at once", 1200, 1, BIG, BIG), false, false),
        (Shape("read 1 MiB, 8 at once", 2000, 8, BIG, BIG), false, false),
        (Shape("read 1 MiB, 8 at once, from the drive", 800, 8, BIG, BIG), false, true),
        (Shape("write 4 KiB, 32 at once", 8000, 32, SMALL, FAR), true, false),
        (Shape("write 1 MiB, 8 at once", 300, 8, BIG, BIG), true, false),
    ];
    let list = std::env::var("OXHIVE_PROGRAMS").unwrap_or_else(|_| format!("now={}", env!("CARGO_BIN_EXE_oxhive-store")));
    let programs: Vec<(&str, PathBuf)> = list.split(' ').map(|p| p.split_once('=').unwrap()).map(|(n, p)| (n, p.into())).collect();
    let rounds = std::env::var("OXHIVE_ROUNDS").map_or(4, |r| r.parse().unwrap());
    let mut s = site_of(3, 8192, true);
    let disks: Vec<(&str, u64, u64)> = [("1 copy", 1, 0), ("3 copies", 3, 1)].map(|(what, copies, failures)| (what, create(&s.0[0], copies, failures).id, create(&s.0[0], copies, failures).id)).into();
    let mib = |i: u64| (0..256).flat_map(|b| content(i * 256 + b, 1)).collect::<Vec<_>>();
    let file = s.1.join("file");
    std::fs::create_dir(&file).unwrap();
    let mut plain = std::fs::File::create(file.join("raw")).unwrap();
    for d in &disks {
        s.0[0].open(d.1, "fill", true).unwrap();
    }
    let mut fill: Vec<Client> = disks.iter().map(|d| Client::new(&s.0[0], d.1, "fill")).collect();
    for i in 0..1024 {
        let data = mib(i);
        plain.write_all(&data).unwrap();
        for c in &mut fill {
            c.ask(1, i * 256, &data, data.len(), PATIENT).unwrap();
        }
    }
    drop((fill, plain));
    let plain = format!("driver=raw,file.driver=file,file.filename={}", file.join("raw").display());
    let folders: Vec<PathBuf> = s.0.iter().map(|n| n.dir.join("space")).chain([file.clone()]).collect();
    type Took = std::collections::BTreeMap<(usize, usize, usize, usize), Vec<(f64, f64)>>;
    let mut took = Took::new();
    for turn in 0..rounds * programs.len() {
        // The one that goes first is another in each round.
        let (round, which) = (turn / programs.len(), (turn + turn / programs.len()) % programs.len());
        for n in &mut s.0 {
            n.kill();
            n.exe = programs[which].1.clone();
            n.start();
        }
        wait("the three", || s.0.iter().all(|n| n.ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes.iter().all(|n| n.connected && n.problem.is_none()))));
        let (who, n) = (format!("turn{turn}"), &s.0[0]);
        let pids: Vec<u32> = s.0.iter().map(|n| n.child.as_ref().unwrap().id()).collect();
        for (i, (_, d, to_write)) in disks.iter().enumerate() {
            for d in [*d, *to_write] {
                n.open(d, &who, true).unwrap();
                complete(n, d);
            }
            // Nothing is worth measuring if what is read is not what was written.
            let mut c = Client::new(n, *d, &who);
            for m in (0..1024).step_by(37) {
                assert!(c.ask(0, m * 256, &[], 1 << 20, PATIENT).unwrap() == mib(m), "it is not what was written");
            }
            // Both stay connected: the service lets go of a disk that nobody has open.
            let mut other = Client::new(n, *to_write, &who);
            other.ask(0, 0, &[], BLOCK, PATIENT).unwrap();
            // Every one writes over what there was, also the first.
            for i in 0..1024 {
                other.ask(1, i * 256, &mib(i), 1 << 20, PATIENT).unwrap();
            }
            for (j, (shape, writes, cold)) in shapes.iter().enumerate() {
                // 0 is NBD, 1 is without it and 2 the file.
                let mut ways = vec![0, 1];
                if round % 2 == 1 {
                    ways.reverse();
                }
                if i == 0 && which == 0 && !writes {
                    ways.push(2);
                }
                for way in ways {
                    if *cold {
                        folders.iter().for_each(|f| cool(f));
                    }
                    let d = if *writes { *to_write } else { *d };
                    if *writes {
                        // What the one before left to be cleaned is not of this one.
                        std::thread::sleep(Duration::from_secs(3));
                    }
                    let before = pids.iter().map(|p| used(Some(*p))).sum::<f64>() + used(None);
                    let each = match way {
                        1 => {
                            let what = format!("measure:{who}:{},{},{},{},{}", if *writes { "w" } else { "r" }, shape.1, shape.2, shape.3, shape.4);
                            let told = Client::new(n, d, &what).connect().unwrap_err().to_string();
                            shape.1 as f64 / told.strip_prefix("took ").and_then(|t| t.parse::<f64>().ok()).unwrap_or_else(|| panic!("{told}"))
                        }
                        _ => {
                            let at = if way == 2 { plain.clone() } else { format!("driver=raw,size=1073741824,file.driver=nbd,file.server.type=unix,file.server.path={},file.export={who}", n.socket(d).display()) };
                            bench_of(&at, shape, *writes)
                        }
                    };
                    let after = pids.iter().map(|p| used(Some(*p))).sum::<f64>() + used(None);
                    took.entry((j, i, way, which)).or_default().push((each, (after - before) * 1e6 / shape.1 as f64));
                }
            }
        }
    }
    println!("{} processors", std::thread::available_parallelism().unwrap());
    let middle = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        format!("{:.0} ({:.0} to {:.0})", v[v.len() / 2], v[0], v[v.len() - 1])
    };
    for ((j, i, way, which), t) in took {
        let (mut speed, mut processor): (Vec<f64>, Vec<f64>) = t.into_iter().unzip();
        let what = if way == 2 { "a file" } else { disks[i].0 };
        println!("RESULT | {} | {what} | {} | {} | {} | {} us", shapes[j].0.0, ["NBD", "inside", "file"][way], programs[which].0, middle(&mut speed), middle(&mut processor));
    }
}

/// Keeps two disks served while something else measures with them: `OXHIVE_RUN`, which finds in DISKS, SESSION and PIDS what
/// packaging/trial/disk_ways.py asks for.
#[test]
#[ignore = "only measures"]
fn while_another_measures() {
    let mut s = site_of(3, 24_576, true);
    for n in &mut s.0 {
        // The program of a release, and not that of the tests.
        if let Ok(exe) = std::env::var("OXHIVE_PROGRAM") {
            n.kill();
            n.exe = exe.into();
            n.start();
        }
    }
    wait("the three", || s.0.iter().all(|n| n.ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes.iter().all(|n| n.connected && n.problem.is_none()))));
    let n = &s.0[0];
    let disks = [("1 copy", 1, 0), ("3 copies", 3, 1)].map(|(what, copies, failures)| {
        let d: Disk = n.ask(Ask::Create { pool: "p1".into(), label: "test".into(), size_gib: 5, copies, failures }).unwrap();
        n.open(d.id, "ways", true).unwrap();
        // It stays connected: the service lets go of a disk that nobody has open.
        let mut c = Client::new(n, d.id, "ways");
        c.ask(0, 0, &[], BLOCK, PATIENT).unwrap();
        (what, n.socket(d.id), c)
    });
    let list: Vec<String> = disks.iter().map(|(what, at, _)| format!("{what}={}", at.display())).collect();
    let pids: Vec<String> = s.0.iter().map(|n| n.child.as_ref().unwrap().id().to_string()).collect();
    let run = std::env::var("OXHIVE_RUN").expect("OXHIVE_RUN");
    let ok = Command::new("bash").args(["-c", &run]).env("DISKS", list.join(";")).env("SESSION", "ways").env("PIDS", pids.join(" ")).status().unwrap();
    assert!(ok.success(), "{ok}");
}

/// A location that could not be written down was not used either, or its folder would count as one with data and
/// nobody could try again: a power cut while it is created is the same.
#[test]
fn one_that_could_not_be_written_down_can_be_tried_again() {
    let root = std::env::temp_dir().join(format!("oxhive-nodes-{:x}", oxhive_store::random().unwrap()));
    let mut s = Site(vec![node(&root, 1)], root);
    pair(&s.0);
    s.0[0].start();
    let n = &s.0[0];
    let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 1, members: vec![n.member.clone()], failures: 0 };
    let share = Share { pool, folder: n.dir.join("space"), capacity_mib: 2048 };
    let stop = n.dir.join("store/pools.tmp");
    std::fs::create_dir_all(&stop).unwrap();
    let e = n.ask::<bool>(Ask::Join { share: share.clone() }).unwrap_err();
    assert!(e.contains("cannot write down"), "{e}");
    // Time to begin to use it, if it were going to.
    std::thread::sleep(Duration::from_secs(2));
    s.0[0].kill();
    std::fs::remove_dir(&stop).unwrap();
    s.0[0].start();
    let n = &s.0[0];
    n.ask::<bool>(Ask::Join { share }).unwrap();
    wait("its space", || n.ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes[0].problem.is_none() && p[0].nodes[0].total > 0));
}

/// What a node knows is only deleted once it is written down that it is not a member.
#[test]
fn one_that_cannot_leave_forgets_nothing() {
    use oxhive_store::notes::Note;
    let mut s = site(3, 1024);
    let note = Note { name: "machine-1".into(), epoch: 1, turn: 1, text: "a".into() };
    s.0[0].ask::<bool>(Ask::Put { pool: "p1".into(), note }).unwrap();
    let store = s.0[0].dir.join("store");
    std::fs::create_dir(store.join("pools.tmp")).unwrap();
    assert!(s.0[0].ask::<bool>(Ask::Leave { pool: "p1".into() }).is_err());
    assert!(store.join("notes/p1/machine-1.json").exists());
    std::fs::remove_dir(store.join("pools.tmp")).unwrap();
    s.0[0].kill();
    s.0[0].start();
    s.0[0].ask::<bool>(Ask::Leave { pool: "p1".into() }).unwrap();
    assert!(!store.join("notes/p1").exists());
}

/// The others have a part in a disk until they know that it was deleted, and nobody else would tell them.
#[test]
fn one_that_leaves_says_first_what_was_deleted() {
    let mut s = site(3, 1024);
    let leave = |n: &Node| n.ask::<bool>(Ask::Leave { pool: "p1".into() });
    let d = create(&s.0[0], 3, 1).id;
    assert!(leave(&s.0[0]).unwrap_err().contains("still has a part"));
    // It is of the first one, as that of a machine: without that node, nobody else may delete it.
    s.0[0].open(d, "a", false).unwrap();
    s.0[0].kill();
    s.0[0].start();
    wait("it to be deleted", || s.0[0].ask::<bool>(Ask::Delete { disk: d, mine: true }) == Ok(true));
    for n in &s.0 {
        // At once, and the last one has nobody left to tell.
        assert_eq!(leave(n), Ok(true), "{}", n.member.name);
    }
    drop(s);
    // Those that are lost keep nobody in.
    s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    s.0[0].ask::<bool>(Ask::Delete { disk: d, mine: false }).unwrap();
    s.0[1].kill();
    s.0[2].kill();
    assert_eq!(leave(&s.0[0]), Ok(true));
}

/// The other node completes the disk when the one that was missing comes back, and just then a machine starts here.
#[test]
fn a_machine_starts_while_another_node_completes_its_disk() {
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    let limit = Duration::from_secs(20);
    for round in 0..12 {
        let who = format!("there-{round}");
        s.0[2].kill();
        s.0[1].open(d, &who, true).unwrap();
        let mut c = Client::new(&s.0[1], d, &who);
        c.ask(1, 0, &content(0, round + 1), BLOCK, limit).unwrap();
        drop(c);
        wait("it to be let go", || s.0[1].state(d).is_some_and(|x| x.used_by.is_none()));
        s.0[2].start();
        std::thread::sleep(Duration::from_millis(round * 150));
        let who = format!("here-{round}");
        // Half of them ask the others first.
        s.0[0].open(d, &who, round % 2 == 0).unwrap_or_else(|e| panic!("round {round}: {e}"));
        let mut c = Client::new(&s.0[0], d, &who);
        assert_eq!(c.ask(0, 0, &[], BLOCK, limit).unwrap(), content(0, round + 1), "round {round}");
        complete(&s.0[0], d);
        drop(c);
        wait("it to be let go here", || s.0[0].state(d).is_some_and(|x| x.used_by.is_none()));
    }
}

#[test]
fn a_disk_that_comes_back_at_once_works() {
    let s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    s.0[0].open(d, "0", false).unwrap();
    let mut here = Client::new(&s.0[0], d, "0");
    here.ask(1, 0, &content(0, 0), BLOCK, Duration::from_secs(20)).unwrap();
    // Nobody writes between one node and the next, so the one it leaves has no way to notice.
    for i in 1..7 {
        let (n, name) = (&s.0[i % 2], i.to_string());
        n.open(d, &name, true).unwrap();
        here = Client::new(n, d, &name);
        assert_eq!(here.ask(0, 0, &[], BLOCK, Duration::from_secs(20)).unwrap(), content(0, i as u64 - 1), "in the change {i}");
        here.ask(1, 0, &content(0, i as u64), BLOCK, Duration::from_secs(20)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[test]
fn a_disk_in_use_says_how_much_it_takes() {
    let s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    s.0[0].open(d, "vm", false).unwrap();
    let mut c = Client::new(&s.0[0], d, "vm");
    let data = content(1, 1).repeat(256);
    // It never stops being used, so nobody looks at it as at one at rest.
    for i in 1..3 {
        c.ask(1, i * 256, &data, data.len(), PATIENT).unwrap();
        wait("what it takes", || s.0[0].state(d).is_some_and(|s| s.stored >= Some(i * data.len() as u64)));
    }
    // One that hangs does not answer: the others know, and nobody waits for it.
    s.0[1].signal("-STOP");
    c.ask(1, 3 * 256, &data, data.len(), PATIENT).unwrap();
    wait("what it takes without one", || s.0[0].state(d).is_some_and(|s| s.stored >= Some(3 * data.len() as u64)));
    s.0[1].signal("-CONT");
}

#[test]
fn only_who_had_a_disk_last_deletes_it_with_its_machine() {
    let mut s = site(3, 2048);
    let d = create(&s.0[0], 3, 1).id;
    let delete = |n: &Node, mine| n.ask::<bool>(Ask::Delete { disk: d, mine });
    let own = |n: &Node| n.ask::<Option<oxhive_store::notes::Note>>(Ask::Get { pool: "p1".into(), name: format!("disk-{d:012x}") }).ok().flatten().map(|n| n.text);
    s.0[0].open(d, "a", false).unwrap();
    wait("it to be known", || own(&s.0[2]).as_deref() == Some("1"));
    s.0[1].open(d, "b", true).unwrap();
    wait("it to be known", || own(&s.0[2]).as_deref() == Some("2"));
    // The machine of the second one is off, and the first one still has an old description of it.
    s.0[1].kill();
    s.0[1].start();
    wait("it to be back", || own(&s.0[1]).is_some());
    wait("the first one to notice that it does not have it", || delete(&s.0[0], true) == Ok(false));
    s.0[1].kill();
    assert_eq!(delete(&s.0[0], true), Ok(false));
    wait("the loss to be noticed", || delete(&s.0[0], false).is_err_and(|e| e.contains("n2")));
    // Without more than half of the nodes it is not known whose it is, and nothing is deleted.
    s.0[2].kill();
    assert!(delete(&s.0[0], true).is_err() && delete(&s.0[0], false).is_err());
    s.0[2].start();
    s.0[1].start();
    wait("it to be back", || own(&s.0[1]).is_some());
    assert!(s.0[0].state(d).is_some());
    assert_eq!(delete(&s.0[1], true), Ok(true));
    // One that comes back with an old list does not bring it back.
    wait("all to know", || s.0.iter().all(|n| n.state(d).is_none()));
}

/// What changes is told at once, and not when it is the turn of telling everything, each half a minute.
#[test]
fn what_is_deleted_is_soon_known() {
    let s = site(3, 1024);
    // More than one: the first could be deleted just before that turn.
    for _ in 0..3 {
        let d = create(&s.0[0], 3, 1).id;
        s.0[0].ask::<bool>(Ask::Delete { disk: d, mine: false }).unwrap();
        let since = Instant::now();
        wait("all to know", || s.0.iter().all(|n| n.state(d).is_none()));
        assert!(since.elapsed() < Duration::from_secs(10), "{:?}", since.elapsed());
    }
}

#[test]
fn many_disks_created_at_once_are_all_written_down() {
    let mut s = site(3, 2048);
    let made: Vec<u64> = std::thread::scope(|t| {
        let all: Vec<_> = (0..24).map(|i| &s.0[i % 3]).map(|n| t.spawn(move || create(n, 2, 0).id)).collect();
        all.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let knows = |n: &Node| made.iter().all(|d| n.state(*d).is_some());
    wait("all of them everywhere", || s.0.iter().all(knows));
    for n in &mut s.0 {
        n.kill();
    }
    // Each one only has what it wrote.
    for n in &mut s.0 {
        n.start();
        assert!(knows(n), "{} forgot a disk", n.member.name);
        n.kill();
    }
}

#[test]
fn copies_go_to_different_places() {
    let mut s = site(4, 1024);
    for (n, place) in s.0.iter_mut().zip(["a", "a", "b", "c"]) {
        n.member.place = place.into();
    }
    let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 2, members: s.0.iter().map(|n| n.member.clone()).collect(), failures: 1 };
    for n in &s.0 {
        n.ask::<bool>(Ask::Join { share: Share { pool: pool.clone(), folder: n.dir.join("space"), capacity_mib: 1024 } }).unwrap();
    }
    let mut at = create(&s.0[0], 3, 1).at.nodes;
    at.sort();
    assert_eq!(at, [1, 3, 4]);
    let d = create(&s.0[0], 2, 1).at;
    assert!(d.nodes[0] == 1 && d.nodes[1] > 2 && d.witness.unwrap() > 2, "{d:?}");
    assert_eq!(create(&s.0[0], 4, 1).at.nodes.len(), 4, "there are not enough places, but there are nodes");
}

/// What a live move does: the target reads through the node that has the disk, takes it, and the
/// source takes it back if the target gave up.
#[test]
fn a_machine_on_its_way_reads_before_it_writes() {
    let s = site(3, 1024);
    let (a, b) = (&s.0[0], &s.0[1]);
    let d = create(a, 3, 1).id;
    let follow = |n: &Node, session: &str| n.ask::<bool>(Ask::Follow { disk: d, session: session.into() });
    assert!(follow(b, "there").is_err(), "nobody is using it");
    a.open(d, "here", false).unwrap();
    let mut here = Client::new(a, d, "here");
    let all: Vec<u8> = (0..600).flat_map(|i| content(i, 1)).collect();
    here.ask(1, 0, &all, all.len(), PATIENT).unwrap();
    follow(b, "there").unwrap();
    let mut there = Client::new(b, d, "there");
    assert!(there.ask(0, 0, &[], all.len(), PATIENT).unwrap() == all);
    // Its writes wait, and do not disturb whoever has it.
    let early = std::thread::spawn({
        let mut c = Client::new(b, d, "there");
        move || c.ask(1, 700, &content(700, 9), BLOCK, PATIENT)
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(!early.is_finished());
    here.ask(1, 5, &content(5, 2), BLOCK, PATIENT).unwrap();
    let start = Instant::now();
    b.open(d, "there", true).unwrap();
    println!("taking a disk with {} MiB: {} ms", all.len() >> 20, start.elapsed().as_millis());
    early.join().unwrap().unwrap();
    assert!(there.ask(0, 5, &[], BLOCK, PATIENT).unwrap() == content(5, 2));
    there.ask(1, 6, &content(6, 3), BLOCK, PATIENT).unwrap();
    assert!(here.ask(1, 5, &content(5, 4), BLOCK, Duration::from_secs(2)).is_err(), "it is not its disk any more");
    // The same machine goes on here, because the target will never have it.
    a.open(d, "here", true).unwrap();
    assert!(here.ask(0, 5, &[], 2 * BLOCK, PATIENT).unwrap() == [content(5, 2), content(6, 3)].concat());
    assert!(there.ask(1, 5, &content(5, 7), BLOCK, Duration::from_secs(2)).is_err());
}

/// The longest that a guest waits while something happens to the others, in ms.
fn wait_seen(n: &Node, disk: u64, session: &str, then: impl FnOnce()) -> u64 {
    let (stop, worst) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let mut c = Client::new(n, disk, session);
    let (s, w) = (stop.clone(), worst.clone());
    let guest = std::thread::spawn(move || {
        let mut v = 0;
        while !s.load(Ordering::Relaxed) {
            v += 1;
            let start = Instant::now();
            c.ask(1, v % 50, &content(v % 50, v), BLOCK, PATIENT).unwrap();
            assert!(c.ask(0, v % 50, &[], BLOCK, PATIENT).unwrap() == content(v % 50, v));
            w.fetch_max(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
    });
    std::thread::sleep(Duration::from_millis(500));
    worst.store(0, Ordering::Relaxed);
    then();
    // More than it takes to give up the connection.
    std::thread::sleep(Duration::from_secs(5));
    stop.store(true, Ordering::Relaxed);
    guest.join().unwrap();
    worst.load(Ordering::Relaxed)
}

/// A process that is there and does nothing keeps its connections open, so nobody is told.
#[test]
fn a_node_that_hangs_is_as_one_that_dies() {
    for (copies, what) in [(3, "three copies"), (2, "two copies and a witness")] {
        let mut s = site(3, 1024);
        let d = create(&s.0[0], copies, 1);
        s.0[0].open(d.id, "vm", false).unwrap();
        let votes = d.at.witness.map(|w| w as usize - 1);
        for i in [1, 2] {
            if copies == 3 && i == 2 {
                continue;
            }
            complete(&s.0[0], d.id);
            let mut n = std::mem::replace(&mut s.0[i], node(&s.1, 90 + i as u32));
            let dead = wait_seen(&s.0[0], d.id, "vm", || n.kill());
            n.start();
            complete(&s.0[0], d.id);
            let hung = wait_seen(&s.0[0], d.id, "vm", || n.signal("-STOP"));
            wait("the page to say so", || s.0[0].state(d.id).is_some_and(|s| s.safety == Safety::AtRisk));
            let woken = wait_seen(&s.0[0], d.id, "vm", || n.signal("-CONT"));
            println!("{what}, the one that {}: {dead} ms with its service dead, {hung} hung, {woken} when it wakes up", if votes == Some(i) { "votes" } else { "has a copy" });
            assert!(hung.max(woken) < 10_000);
            s.0[i] = n;
        }
    }
}

/// The service with the disk hangs, another node takes it, and the first one goes on as if nothing had happened.
#[test]
fn one_that_wakes_up_is_not_the_owner() {
    for copies in [3, 2] {
        let mut s = site(3, 1024);
        let d = create(&s.0[0], copies, 1);
        let other = (*d.at.nodes.iter().find(|n| **n != 1).unwrap()) as usize - 1;
        for (round, dead, after) in [(0u64, false, 50), (1, true, 50), (2, false, 5000)] {
            let (vm, moved) = (format!("vm{round}"), format!("moved{round}"));
            wait("the disk", || s.0[0].open(d.id, &vm, true).is_ok());
            complete(&s.0[0], d.id);
            let confirmed = Arc::new(AtomicU64::new(0));
            let taken = Arc::new(AtomicBool::new(false));
            let guests: Vec<_> = (0..4u64).map(|w| {
                let (mut c, confirmed, taken) = (Client::new(&s.0[0], d.id, &vm), confirmed.clone(), taken.clone());
                std::thread::spawn(move || {
                    // All of them on one block: whoever is confirmed last is the one that counts, so only the first writes.
                    let mut v = round * 1_000_000;
                    loop {
                        v += 1;
                        let late = taken.load(Ordering::SeqCst);
                        let r = if w == 0 { c.once(1, 7, &content(7, v), BLOCK) } else { c.once(0, 7, &[], BLOCK) };
                        match r {
                            Ok(Ok(_)) if late => panic!("the old node still serves the disk"),
                            Ok(Ok(_)) if w == 0 => confirmed.store(v, Ordering::SeqCst),
                            Ok(Ok(_)) => {}
                            _ => return,
                        }
                    }
                })
            }).collect();
            wait("some writes", || confirmed.load(Ordering::SeqCst) > round * 1_000_000 + 20);
            std::thread::sleep(Duration::from_millis(round * 3));
            if dead { s.0[0].kill() } else { s.0[0].signal("-STOP") }
            std::thread::sleep(Duration::from_millis(after));
            let start = Instant::now();
            wait("the other node to take it", || s.0[other].open(d.id, &moved, true).is_ok());
            let mut c = Client::new(&s.0[other], d.id, &moved);
            let got = c.ask(0, 7, &[], BLOCK, PATIENT).unwrap();
            println!("{copies} copies: taken in {} ms, {after} ms after it {}", start.elapsed().as_millis(), if dead { "died" } else { "hung" });
            let last = confirmed.load(Ordering::SeqCst);
            assert!(got == content(7, last) || got == content(7, last + 1), "a confirmed write was lost");
            let new = content(7, round * 1_000_000 + 500_000);
            c.ask(1, 7, &new, BLOCK, PATIENT).unwrap();
            taken.store(true, Ordering::SeqCst);
            if dead { s.0[0].start() } else { s.0[0].signal("-CONT") }
            guests.into_iter().for_each(|g| g.join().unwrap());
            assert!(c.ask(0, 7, &[], BLOCK, PATIENT).unwrap() == new, "the old node wrote over the new one");
            drop(c);
            assert!(Client::new(&s.0[0], d.id, &vm).connect().is_err());
        }
        s.0.iter_mut().for_each(Node::kill);
    }
}

/// What systemd needs to start another one: it says that it lives, and stops saying it when it hangs.
#[test]
fn it_says_that_it_lives_until_it_hangs() {
    let root = std::env::temp_dir().join(format!("oxhive-nodes-{:x}", oxhive_store::random().unwrap()));
    let mut s = Site(vec![node(&root, 1)], root);
    let at = s.1.join("notify");
    let systemd = std::os::unix::net::UnixDatagram::bind(&at).unwrap();
    let heard = |limit: u64| {
        systemd.set_read_timeout(Some(Duration::from_millis(limit))).unwrap();
        let mut b = [0; 64];
        systemd.recv(&mut b).is_ok_and(|n| &b[..n] == b"WATCHDOG=1")
    };
    let n = &mut s.0[0];
    // It still has no identity: it waits for it, and that is not to be hung.
    let pem = n.dir.join("node.pem");
    std::fs::rename(&pem, n.dir.join("later")).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_oxhive-store"));
    c.args(["--listen", "127.0.0.1:0", "--supervised", "--nodes", &format!("127.0.0.1:{}", n.port), "--data"]).arg(&n.dir);
    c.env("NOTIFY_SOCKET", &at).env("WATCHDOG_USEC", "1000000");
    n.child = Some(c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
    (0..10).for_each(|_| assert!(heard(1000)));
    std::fs::rename(n.dir.join("later"), pem).unwrap();
    wait("the service", || api::ask::<Vec<PoolState>>(&n.dir, &Ask::Status {}, Duration::from_secs(5)).is_ok());
    (0..10).for_each(|_| assert!(heard(1000)));
    n.signal("-STOP");
    while heard(100) {}
    assert!(!heard(1500));
    n.signal("-CONT");
    assert!(heard(1000));
}

/// A QEMU that cannot connect to anything keeps its only connection while the services die.
#[test]
fn the_relay_hides_that_the_service_dies() {
    let mut s = site(3, 1024);
    let d = create(&s.0[0], 3, 1).id;
    s.0[0].open(d, "vm", false).unwrap();
    let (at, disk) = (s.1.join("relay"), s.0[0].socket(d));
    let l = std::os::unix::net::UnixListener::bind(&at).unwrap();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let disk = disk.clone();
            std::thread::spawn(move || oxhive_store::relay::run(&disk, c.unwrap(), Duration::from_secs(300), oxhive_store::relay::Size::Exact));
        }
    });
    let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let guests: Vec<_> = (0..4u64).map(|w| {
        let (stop, done, at) = (stop.clone(), done.clone(), at.clone());
        std::thread::spawn(move || {
            let mut c = Client { path: at, session: "vm".into(), s: None };
            let mut v = 0;
            while !stop.load(Ordering::Relaxed) {
                v += 1;
                let from = w * 1000 + v % 7 * 40;
                let data: Vec<u8> = (from..from + 40).flat_map(|b| content(b, v)).collect();
                // Not once more: neither errors nor a connection that breaks.
                c.once(1, from, &data, data.len()).unwrap().unwrap();
                assert!(c.once(0, from, &[], data.len()).unwrap().unwrap() == data);
                if v > 7 {
                    let old = w * 1000 + (v + 1) % 7 * 40;
                    let data: Vec<u8> = (old..old + 40).flat_map(|b| content(b, v - 6)).collect();
                    assert!(c.once(0, old, &[], data.len()).unwrap().unwrap() == data, "an old write came back");
                }
                done.fetch_add(1, Ordering::Relaxed);
            }
        })
    }).collect();
    for i in 0..6 {
        let before = done.load(Ordering::Relaxed);
        wait("the guests to go on", || done.load(Ordering::Relaxed) > before + 20 || guests.iter().any(|g| g.is_finished()));
        s.0[i % 2].kill();
        std::thread::sleep(Duration::from_millis(300));
        s.0[i % 2].start();
    }
    let before = done.load(Ordering::Relaxed);
    wait("the guests to go on", || done.load(Ordering::Relaxed) > before + 20 || guests.iter().any(|g| g.is_finished()));
    stop.store(true, Ordering::Relaxed);
    guests.into_iter().for_each(|g| g.join().unwrap());
}

/// All the nodes lose power at the same time: they live in a small virtual machine, which is killed
/// with whatever its kernel had not written yet. What was confirmed is noted outside of it.
/// It needs qemu-system-x86_64, busybox, cpio and a readable kernel with virtio and ext4 inside.
/// `OXHIVE_KERNEL=/path/to/vmlinuz cargo test -p oxhive-store --test nodes power -- --ignored --nocapture`
mod power {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::path::Path;

    const BLOCKS: usize = (WORKERS * PER_WORKER) as usize;

    fn at(i: usize) -> u64 {
        place(i as u64 / PER_WORKER, i as u64 % PER_WORKER)
    }

    /// With identities and ports that are the same after each boot.
    fn nodes() -> Vec<Node> {
        let old = Path::new("/data/n1").exists();
        let nodes: Vec<_> = (1..=3u32).map(|slot| {
            if !old {
                node(Path::new("/data"), slot);
            }
            let dir = PathBuf::from(format!("/data/n{slot}"));
            let cert = std::fs::read(dir.join("node.pem")).unwrap();
            use tokio_rustls::rustls::pki_types::{CertificateDer, pem::PemObject};
            let member = Member { slot, fingerprint: fingerprint(&CertificateDer::from_pem_slice(&cert).unwrap()), name: format!("n{slot}"), address: format!("127.0.0.1:{}", 18100 + slot), witness: false, replaced: false, place: String::new() };
            Node { exe: env!("CARGO_BIN_EXE_oxhive-store").into(), dir, port: 18100 + slot as u16, child: None, net: Default::default(), member }
        }).collect();
        if !old {
            pair(&nodes);
        }
        nodes
    }

    /// What runs in the machine.
    #[test]
    #[ignore = "only inside of the machine of the other one"]
    fn inside() {
        let boot: u64 = std::env::var("OXHIVE_BOOT").unwrap().parse().unwrap();
        let mut s = nodes();
        s.iter_mut().for_each(Node::start);
        let made = Path::new("/data/disk");
        let disk = if let Ok(id) = std::fs::read_to_string(made) { id.trim().parse().unwrap() } else {
            let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 1, members: s.iter().map(|n| n.member.clone()).collect(), failures: 1 };
            for n in &s {
                n.ask::<bool>(Ask::Join { share: Share { pool: pool.clone(), folder: n.dir.join("space"), capacity_mib: 1024 } }).unwrap();
            }
            wait("the connections", || s[0].ask::<Vec<PoolState>>(Ask::Status {}).is_ok_and(|p| p[0].nodes.iter().all(|n| n.connected && n.free > 0)));
            let d = create(&s[0], 3, 1);
            std::fs::write(made, d.id.to_string()).unwrap();
            assert!(Command::new("/busybox").arg("sync").status().unwrap().success());
            d.id
        };
        let session = format!("boot{boot}");
        let start = Instant::now();
        // Whichever, not always the one that had it.
        let n = &s[boot as usize % 3];
        wait("enough nodes", || n.open(disk, &session, true).is_ok());
        println!("\nopen {}", start.elapsed().as_millis());
        let mut c = Client::new(n, disk, &session);
        // What it finds. Whether it is right is decided outside.
        let mut found = vec![];
        for w in 0..WORKERS {
            found.extend(c.ask(0, place(w, 0), &[], PER_WORKER as usize * BLOCK, PATIENT).unwrap().chunks(BLOCK).map(<[u8]>::to_vec));
        }
        for (i, d) in found.iter().enumerate() {
            // Each boot has its own versions, and one takes the number of its writes at most.
            let v = (0..=boot).flat_map(|b| (0..20_000).map(move |v| b * 100_000 + v)).filter(|v| v % 100_000 > 0 || *v == 0).find(|v| {
                let first = if *v == 0 { 0 } else { word(at(i), *v) };
                d[..8] == first.to_le_bytes() && *d == content(at(i), *v)
            });
            println!("found {i} {}", v.map_or("damaged".into(), |v| v.to_string()));
        }
        println!("ready");
        let next = Arc::new(AtomicU64::new(boot * 100_000 + 1));
        let threads: Vec<_> = (0..WORKERS).map(|w| {
            let (mut c, next) = (Client::new(n, disk, &session), next.clone());
            std::thread::spawn(move || {
                let mut x = oxhive_store::random().unwrap() | 1;
                loop {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let count = 1 + (x >> 40) % 40;
                    let first = x % (PER_WORKER - count);
                    let v = next.fetch_add(1, Ordering::Relaxed);
                    if v % 100_000 >= 20_000 {
                        return;
                    }
                    let data: Vec<u8> = (0..count).flat_map(|i| content(place(w, first + i), v)).collect();
                    c.ask(1, place(w, first), &data, data.len(), PATIENT).unwrap();
                    println!("wrote {} {count} {v}", w * PER_WORKER + first);
                }
            })
        }).collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        std::thread::sleep(PATIENT);
    }

    /// The first word of the contents.
    fn word(block: u64, version: u64) -> u64 {
        let x = (block << 32 | version).wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(block | 1);
        x ^ x >> 29
    }

    fn sh(text: &str) {
        assert!(Command::new("sh").args(["-ec", text]).status().unwrap().success(), "{text}");
    }

    #[test]
    #[ignore = "needs a kernel"]
    fn every_node_loses_power_at_once() {
        let kernel = std::env::var("OXHIVE_KERNEL").expect("OXHIVE_KERNEL with the path of a kernel");
        let rounds: u64 = std::env::var("OXHIVE_ROUNDS").map_or(20, |r| r.parse().unwrap());
        let root = std::env::temp_dir().join(format!("oxhive-power-{:x}", oxhive_store::random().unwrap()));
        let r = root.display();
        std::fs::create_dir_all(root.join("i")).unwrap();
        std::fs::write(root.join("i/init"), "#!/busybox sh\n/busybox mkdir -p /proc /sys /dev /data /tmp\n/busybox mount -t proc proc /proc\n/busybox mount -t devtmpfs dev /dev\n/busybox mount -t ext4 /dev/vda /data || echo damaged\n/busybox ip link set lo up\nexec </dev/null >/dev/ttyS0 2>&1\n/busybox stty -opost\n/test --ignored --exact power::inside --nocapture\necho over\n/busybox sleep 60\n").unwrap();
        let me = std::env::current_exe().unwrap();
        // The service is where the test expects it.
        sh(&format!("cd {r}/i; chmod +x init; cp $(command -v busybox) busybox; strip -o test {}; mkdir -p .{service}; rmdir .{service}; strip -o .{service} {service}
            for f in busybox test .{service}; do ldd $f 2>/dev/null | grep -o '/[^ ]*' || true; done | sort -u | while read l; do mkdir -p .$(dirname $l); cp -L $l .$l; done
            find . | cpio -o -H newc --quiet > ../initrd; truncate -s 6G ../disk; mkfs.ext4 -q ../disk", me.display(), service = env!("CARGO_BIN_EXE_oxhive-store")));
        let mut confirmed = vec![0u64; BLOCKS];
        let (mut writes, mut slowest) = (0u64, 0u64);
        for boot in 0..=rounds {
            let mut q = Command::new("qemu-system-x86_64").args(["-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1536", "-display", "none", "-monitor", "none", "-no-reboot", "-serial", "stdio", "-kernel", &kernel, "-initrd"]).arg(root.join("initrd"))
                .args(["-append", &format!("console=ttyS0 quiet panic=-1 rdinit=/init OXHIVE_BOOT={boot}"), "-drive", &format!("if=virtio,format=raw,file={r}/disk")])
                .stdin(Stdio::null()).stdout(Stdio::piped()).spawn().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let out = BufReader::new(q.stdout.take().unwrap());
            std::thread::spawn(move || out.split(b'\n').map_while(Result::ok).try_for_each(|l| tx.send(String::from_utf8_lossy(&l).trim().to_string())));
            let dice = oxhive_store::random().unwrap();
            // One of each four cuts comes while it is still recovering from the previous one.
            let early = boot > 0 && boot < rounds && dice.is_multiple_of(4);
            let began = Instant::now();
            let mut until = early.then(|| began + Duration::from_millis(2000 + dice / 4 % 3000));
            let (mut found, mut lines, mut wrong) = (0, vec![], vec![]);
            loop {
                let left = until.map_or(Duration::from_secs(120), |t| t.saturating_duration_since(Instant::now()));
                let line = match rx.recv_timeout(left) {
                    Ok(l) => l,
                    Err(_) if until.is_some() => break,
                    Err(e) => panic!("{e}: {lines:#?}"),
                };
                let w: Vec<_> = line.split(' ').collect();
                match w[..] {
                    ["open", ms] => slowest = slowest.max(ms.parse().unwrap()),
                    ["found", i, v] => {
                        let i: usize = i.parse().unwrap();
                        found += 1;
                        match v.parse::<u64>() {
                            Ok(v) if v >= confirmed[i] => confirmed[i] = v,
                            _ => wrong.push(format!("block {i} has {v} and {} was confirmed", confirmed[i])),
                        }
                    }
                    ["ready"] => {
                        assert!(found == BLOCKS && wrong.is_empty(), "boot {boot}, {found} blocks: {wrong:#?}");
                        until = Some(Instant::now() + Duration::from_millis(if boot == rounds { 0 } else { 200 + dice / 4 % 3000 }));
                    }
                    ["wrote", first, count, v] if v.len() >= 6 || boot == 0 => {
                        let (first, count, v): (usize, usize, u64) = (first.parse().unwrap(), count.parse().unwrap(), v.parse().unwrap());
                        confirmed[first..first + count].iter_mut().for_each(|c| *c = v.max(*c));
                        writes += 1;
                    }
                    ["over"] => panic!("it ended: {lines:#?}"),
                    _ => lines.push(line),
                }
                if until.is_some_and(|t| Instant::now() >= t) {
                    break;
                }
            }
            // At once, without telling its kernel.
            q.kill().unwrap();
            q.wait().unwrap();
            // What it had already said was already confirmed. The last line may be cut in half.
            let rest: Vec<String> = rx.iter().collect();
            for l in rest.iter().take(rest.len().saturating_sub(1)) {
                if let ["wrote", first, count, v] = l.split(' ').collect::<Vec<_>>()[..] {
                    let (first, count, v): (usize, usize, u64) = (first.parse().unwrap(), count.parse().unwrap(), v.parse().unwrap());
                    confirmed[first..first + count].iter_mut().for_each(|c| *c = v.max(*c));
                    writes += 1;
                }
            }
            println!("boot {boot}: {} after {} ms, {writes} writes confirmed so far", if early { "cut while recovering" } else { "cut" }, began.elapsed().as_millis());
        }
        println!("{rounds} cuts, {writes} confirmed writes, the slowest disk was ready in {slowest} ms");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
