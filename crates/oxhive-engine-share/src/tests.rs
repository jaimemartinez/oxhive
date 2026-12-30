// Spec: docs/engine-specs/virtio-9p.md
use crate::server::{HEAD, Limits, Reply, Server, ask};
use crate::synth::Synth;
use crate::tree::{Files, Place};
use crate::wire::{Saying, Taking};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const ROOM: usize = 32768;

pub(crate) struct Guest {
    server: Arc<Server>,
    alive: Arc<AtomicU64>,
    said: Arc<Mutex<Vec<String>>>,
}

fn message(kind: u8, tag: u16, body: Saying) -> Vec<u8> {
    Saying::default().u32(body.0.len() as u32 + 7).u8(kind).u16(tag).bytes(&body.0).0
}

impl Guest {
    fn new(limits: Limits) -> Guest {
        let alive = Arc::new(AtomicU64::new(0));
        Guest::over(Arc::new(Synth::new(alive.clone(), true)), limits, alive)
    }
    pub(crate) fn over(files: Arc<dyn Files>, limits: Limits, alive: Arc<AtomicU64>) -> Guest {
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = said.clone();
        let server = Server::new(files, limits, alive.clone(), Arc::new(move |t| to.lock().unwrap().push(t.into())));
        Guest { server: Arc::new(server), alive, said }
    }
    fn begun() -> Guest {
        let g = Guest::new(Limits::default());
        g.version(32768, "9P2000.L");
        assert!(g.does(ask::ATTACH, attach(0)).is_ok());
        g
    }
    fn raw(&self, bytes: Vec<u8>, room: usize) -> Reply {
        let Some(head) = bytes.first_chunk() else { return Reply::Broken };
        let Ok(job) = self.server.begin(head, bytes.len(), room) else { return Reply::Broken };
        let end = HEAD + job.rest();
        let (say, hears) = mpsc::channel();
        self.server.run(job, &bytes[HEAD..end], Box::new(move |r| say.send(r).unwrap()));
        hears.recv_timeout(Duration::from_secs(20)).unwrap()
    }
    /// What the answer says, or the number of its error.
    pub(crate) fn does(&self, kind: u8, body: Saying) -> Result<Vec<u8>, u32> {
        read(kind, 5, self.raw(message(kind, 5, body), ROOM))
    }
    pub(crate) fn version(&self, longest: u32, name: &str) -> (u32, String) {
        let r = self.does(ask::VERSION, Saying::default().u32(longest).text(name.as_bytes())).unwrap();
        let mut r = Taking(&r);
        (r.u32().unwrap(), String::from_utf8(r.text().unwrap().to_vec()).unwrap())
    }
    pub(crate) fn walk(&self, n: u32, new: u32, names: &[&str]) -> Result<Vec<u64>, u32> {
        let body = names.iter().fold(Saying::default().u32(n).u32(new).u16(names.len() as u16), |s, n| s.text(n.as_bytes()));
        let r = self.does(ask::WALK, body)?;
        let mut r = Taking(&r);
        Ok((0..r.u16().unwrap()).map(|_| (r.u8().unwrap(), r.u32().unwrap(), r.u64().unwrap()).2).collect())
    }
    fn open(&self, n: u32) -> Result<Vec<u8>, u32> {
        self.does(ask::LOPEN, Saying::default().u32(n).u32(2))
    }
    fn clunk(&self, n: u32) -> Result<Vec<u8>, u32> {
        self.does(ask::CLUNK, Saying::default().u32(n))
    }
    /// The names of a folder, asked for so many bytes at a time, and how many times it had to ask.
    fn list(&self, n: u32, count: u32) -> (Vec<String>, u32) {
        let (mut names, mut from, mut times) = (Vec::new(), 0, 0);
        loop {
            let r = self.does(ask::READDIR, Saying::default().u32(n).u64(from).u32(count)).unwrap();
            let mut r = Taking(&r);
            let len = r.u32().unwrap();
            assert!(len <= count && len as usize == r.0.len());
            if len == 0 {
                return (names, times);
            }
            times += 1;
            while !r.0.is_empty() {
                r.bytes(13).unwrap();
                from = r.u64().unwrap();
                r.u8().unwrap();
                names.push(String::from_utf8(r.text().unwrap().to_vec()).unwrap());
            }
        }
    }
}
pub(crate) fn attach(n: u32) -> Saying {
    Saying::default().u32(n).u32(u32::MAX).text(b"").text(b"").u32(0)
}
fn write(n: u32, bytes: &[u8]) -> Saying {
    Saying::default().u32(n).u64(0).u32(bytes.len() as u32).bytes(bytes)
}
fn read(kind: u8, tag: u16, reply: Reply) -> Result<Vec<u8>, u32> {
    let Reply::Bytes(b) = reply else { panic!("{reply:?}") };
    let mut r = Taking(&b);
    assert_eq!(r.u32().unwrap() as usize, b.len());
    let got = r.u8().unwrap();
    assert_eq!(r.u16().unwrap(), tag);
    match got {
        7 => Err(r.u32().unwrap()),
        107 => {
            assert!(!r.text().unwrap().is_empty());
            Err(r.u32().unwrap())
        }
        n => {
            assert_eq!(n, kind + 1);
            Ok(r.0.to_vec())
        }
    }
}

#[test]
fn both_agree_on_what_they_speak() {
    let g = Guest::new(Limits::default());
    assert_eq!(g.version(32768, "9P2000.L"), (32768, "9P2000.L".into()));
    assert_eq!(g.version(32768, "9P2000.u"), (32768, "9P2000.u".into()));
    assert_eq!(g.version(32768, "9P2000"), (32768, "unknown".into()));
    assert_eq!(g.version(u32::MAX, "9P2000.L"), (4186112, "9P2000.L".into()));
    assert_eq!(g.does(ask::VERSION, Saying::default().u32(4095).text(b"9P2000.L")), Err(90));
    g.version(8192, "9P2000.L");
    g.version(8192, "9P2000.L");
    let said = g.said.lock().unwrap();
    assert_eq!(said.len(), 3, "each thing once: {said:?}");
    assert_eq!(said[0], "9p: client msize capped to 4186112 (transport limit)");
}

#[test]
fn what_was_open_is_forgotten_with_a_new_version() {
    let g = Guest::begun();
    assert_eq!(g.does(ask::ATTACH, attach(0)), Err(22), "that number is taken");
    assert!(g.server.is_used());
    g.version(32768, "9P2000.L");
    assert!(!g.server.is_used());
    assert_eq!(g.walk(0, 1, &[]), Err(2));
}

#[test]
fn it_walks_as_far_as_it_can() {
    let g = Guest::begun();
    let all: Vec<String> = (0..16).map(|n| format!("WALK{n}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let ids = g.walk(0, 1, &all).unwrap();
    assert_eq!(ids.len(), 16);
    assert!(ids.iter().enumerate().all(|(n, id)| !ids[..n].contains(id)));
    assert_eq!(g.walk(0, 2, &[&all[..], &["x"]].concat()), Err(22), "17 names");
    assert_eq!(g.walk(0, 1, &[]), Err(22), "that number is taken");
    assert_eq!(g.walk(0, 2, &[]), Ok(vec![]));
    assert_eq!(g.walk(0, 3, &["non-existent"]), Err(2));
    assert_eq!(g.walk(0, 3, &[" /"]), Err(2));
    assert_eq!(g.walk(0, 3, &["", "WALK0"]), Err(2));
    // The first of two: it says which one it was, and there is no new number.
    assert_eq!(g.walk(0, 3, &["WALK0", "non-existent"]), Ok(vec![ids[0]]));
    assert_eq!(g.clunk(3), Err(2));
    // Above the root there is nothing.
    assert_eq!(g.walk(0, 4, &["..", ".."]), Ok(vec![0, 0]));
    assert_eq!(g.walk(1, 5, &[".."]), Ok(vec![ids[14]]));
    // One takes its own place, if it is closed.
    assert_eq!(g.walk(4, 4, &["LOPEN"]).map(|v| v.len()), Ok(1));
    assert!(g.open(4).is_ok());
    assert_eq!(g.walk(4, 4, &[]), Err(22));
    assert_eq!(g.open(4), Err(22), "it is open");
}

#[test]
fn it_writes_and_cancels() {
    let g = Guest::begun();
    g.walk(0, 1, &["WRITE"]).unwrap();
    assert_eq!(g.does(ask::WRITE, write(1, &[7; 100])), Err(22), "it is closed");
    g.open(1).unwrap();
    assert_eq!(g.does(ask::WRITE, write(1, &[7; 16384])), Ok(16384u32.to_le_bytes().to_vec()));

    g.walk(0, 2, &["FLUSH"]).unwrap();
    g.open(2).unwrap();
    let flush = |of: u16| message(ask::FLUSH, 9, Saying::default().u16(of));
    // One that waits until it is cancelled: its room comes back empty, and then the other has its answer.
    let bytes = message(ask::WRITE, 8, write(2, &[1, 0, 0, 0]));
    let job = g.server.begin(bytes.first_chunk().unwrap(), bytes.len(), ROOM).unwrap();
    let flushes = flush(8);
    let cancels = g.server.begin(flushes.first_chunk().unwrap(), flushes.len(), ROOM).unwrap();
    assert!(cancels.cancels() && !job.cancels());
    let (say, hears) = mpsc::channel();
    let (server, to) = (g.server.clone(), say.clone());
    let waits = std::thread::spawn(move || server.run(job, &bytes[HEAD..], Box::new(move |r| to.send((8, r)).unwrap())));
    g.server.run(cancels, &flushes[HEAD..], Box::new(move |r| say.send((9, r)).unwrap()));
    let got: Vec<_> = (0..2).map(|_| hears.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
    waits.join().unwrap();
    assert_eq!(got[0], (8, Reply::Nothing));
    assert_eq!(read(ask::FLUSH, 9, Reply::Bytes(match &got[1] { (9, Reply::Bytes(b)) => b.clone(), other => panic!("{other:?}") })), Ok(vec![]));
    // One that ended before, one that there was not, and itself.
    assert!(g.does(ask::WRITE, write(2, &[0, 0, 0, 0])).is_ok());
    for of in [5, 77, 9] {
        assert_eq!(read(ask::FLUSH, 9, g.raw(flush(of), ROOM)), Ok(vec![]));
    }
    assert_eq!(*g.said.lock().unwrap(), ["the guest sent a self-referencing 9P flush request"]);
}

#[test]
fn a_folder_is_listed_whole_whatever_is_asked_at_once() {
    let g = Guest::begun();
    g.walk(0, 1, &["ReadDirDir"]).unwrap();
    assert_eq!(g.does(ask::READDIR, Saying::default().u32(1).u64(0).u32(100)), Err(22), "it is closed");
    g.open(1).unwrap();
    let wanted: Vec<String> = [".".into(), "..".into()].into_iter().chain((0..100).map(|n| format!("ReadDirFile{n}"))).collect();
    for count in [32000, 512, 256, 128] {
        let (names, times) = g.list(1, count);
        assert_eq!(names, wanted);
        assert_eq!(times == 1, count == 32000);
    }
    g.walk(0, 2, &["LOPEN"]).unwrap();
    g.open(2).unwrap();
    assert_eq!(g.does(ask::READDIR, Saying::default().u32(2).u64(0).u32(100)), Err(20));
}

#[test]
fn so_many_attributes_at_once_and_no_more() {
    let new = |n: u32, size: u64| Saying::default().u32(n).text(b"user.a").u64(size).u32(0);
    for (most, wanted) in [(1024, 1024), (100, 100), (0, 1124)] {
        let mut g = Guest::new(Limits { attributes: most, ..Limits::default() });
        g.version(32768, "9P2000.L");
        g.does(ask::ATTACH, attach(0)).unwrap();
        for n in 1..=1124 {
            g.walk(0, n, &["WRITE"]).unwrap();
            let done = g.does(ask::XATTRCREATE, new(n, 10));
            assert_eq!(done, if n <= wanted { Ok(vec![]) } else { Err(28) }, "{n} of {most}");
        }
        assert_eq!(g.alive.load(Ordering::Relaxed), wanted.into());
        // The guest can look at it too.
        g.walk(0, 2000, &["stat", "xattr_count"]).unwrap();
        g.open(2000).unwrap();
        let r = g.does(ask::READ, Saying::default().u32(2000).u64(0).u32(8)).unwrap();
        assert_eq!(r[4..], u64::from(wanted).to_le_bytes());
        // It is let go when it was written whole, and if not it goes too.
        assert_eq!(g.does(ask::WRITE, write(1, &[1; 11])), Err(28));
        assert!(g.does(ask::WRITE, write(1, &[1; 10])).is_ok());
        assert_eq!((g.clunk(1), g.clunk(2)), (Ok(vec![]), Err(22)));
        assert_eq!(g.alive.load(Ordering::Relaxed), u64::from(wanted) - 2);
        g.server = Arc::new(g.server.another());
        assert_eq!(g.alive.load(Ordering::Relaxed), 0);
    }
    let g = Guest::begun();
    g.walk(0, 1, &["WRITE"]).unwrap();
    assert_eq!(g.does(ask::XATTRCREATE, new(1, 65537)), Err(7));
}

#[test]
fn a_share_that_is_only_read() {
    let g = Guest::new(Limits { read_only: true, ..Limits::default() });
    g.version(32768, "9P2000.L");
    g.does(ask::ATTACH, attach(0)).unwrap();
    g.walk(0, 1, &["WRITE"]).unwrap();
    assert_eq!(g.open(1), Err(30));
    assert!(g.does(ask::LOPEN, Saying::default().u32(1).u32(0)).is_ok());
    assert_eq!(g.does(ask::WRITE, write(1, &[1])), Err(30));
    assert_eq!(g.does(ask::MKDIR, Saying::default().u32(0).text(b"a").u32(0).u32(0)), Err(30));
    assert!(g.does(ask::GETATTR, Saying::default().u32(1).u64(0x7ff)).is_ok());
    assert_eq!(g.does(200, Saying::default()), Err(95));
}

#[test]
fn a_message_that_makes_no_sense_breaks_it() {
    let g = Guest::begun();
    let good = message(ask::WALK, 1, Saying::default().u32(0).u32(1).u16(1).text(b"WALK0"));
    for n in 0..good.len() {
        assert_eq!(g.raw(good[..n].to_vec(), ROOM), Reply::Broken, "of {n} bytes");
        // It says that it is shorter than it is.
        let mut short = good.clone();
        short[..4].copy_from_slice(&(n as u32).to_le_bytes());
        assert_eq!(g.raw(short, ROOM), Reply::Broken, "that says {n}");
    }
    for room in 0..7 + 2 + 13 {
        assert_eq!(g.raw(good.clone(), room), Reply::Broken, "with room for {room}");
        g.clunk(1).ok();
    }
    assert!(matches!(g.raw(good, 22), Reply::Bytes(_)));
    // A write that says more than it brings, and a read of more than there is room for.
    g.walk(0, 2, &["WRITE"]).unwrap();
    g.open(2).unwrap();
    let much = Saying::default().u32(2).u64(0).u32(u32::MAX).bytes(&[1; 4]);
    assert_eq!(g.raw(message(ask::WRITE, 1, much), ROOM), Reply::Broken);
    g.walk(0, 3, &["stat", "xattr_count"]).unwrap();
    g.open(3).unwrap();
    let all = message(ask::READ, 1, Saying::default().u32(3).u64(u64::MAX).u32(u32::MAX));
    assert_eq!(read(ask::READ, 1, g.raw(all, 100)), Ok(vec![0; 4]));
}

/// Any bytes, as each kind of message: nothing fails and nothing grows.
#[test]
fn whatever_is_said_has_an_answer() {
    let g = Guest::begun();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..60_000 {
        let kind = (next() % 130) as u8;
        let mut body = Vec::new();
        for _ in 0..next() % 12 {
            match next() % 5 {
                0 => body.extend(((next() % 6) as u32).to_le_bytes()),
                1 => body.extend(next().to_le_bytes()),
                2 => body.extend(Saying::default().text(["WALK0", "..", "", "/", "LOPEN", "WRITE", "ReadDirDir"][(next() % 7) as usize].as_bytes()).0),
                3 => body.extend(((next() % 3) as u16).to_le_bytes()),
                _ => body.push(next() as u8),
            }
        }
        // This one would wait for ever: nobody cancels it here.
        g.raw(message(kind, (next() % 4) as u16, Saying(body)), (next() % 9000) as usize);
    }
}

#[test]
fn a_place_is_a_value() {
    let deep = (0..60_000).try_fold(Place::root(), |p, _| p.with(b"a")).unwrap();
    assert_eq!(deep.deep(), 60_000);
    let mut other = Place::root();
    for name in deep.names() {
        other = other.with(name).unwrap();
    }
    assert_eq!(deep, other);
    // It goes without filling the stack.
    drop(deep);
    let at = |t: &str| t.split('/').filter(|n| !n.is_empty()).try_fold(Place::root(), |p, n| p.with(n.as_bytes())).unwrap();
    assert_eq!(at("a/b/c").moved(&at("a/b"), &at("d")), Some(Ok(at("d/c"))));
    assert_eq!(at("a/b").moved(&at("a/b"), &at("d/e")), Some(Ok(at("d/e"))));
    assert_eq!(at("a").moved(&at("a/b"), &at("d")), None);
    assert_eq!(at("a/x/c").moved(&at("a/b"), &at("d")), None);
    for name in ["", ".", "..", "a/b", "a\0"] {
        assert!(at("a").with(name.as_bytes()).is_err());
    }
}

#[test]
fn the_older_dialect_reads_what_there_is() {
    let g = Guest::new(Limits::default());
    g.version(32768, "9P2000.u");
    g.does(ask::ATTACH, attach(0)).unwrap();
    // The length twice, the kind, the device, the identifier, the mode, the times, the size, and the texts.
    let stat = g.does(ask::STAT, Saying::default().u32(0)).unwrap();
    let mut r = Taking(&stat);
    assert_eq!((r.u16().unwrap() as usize, r.u16().unwrap() as usize), (stat.len() - 2, stat.len() - 4));
    r.bytes(6 + 13).unwrap();
    assert_eq!((r.u32().unwrap(), r.u32().unwrap(), r.u32().unwrap(), r.u64().unwrap()), (0x8000_0000 | 0o555, 0, 0, 0));
    let texts: Vec<_> = (0..5).map(|_| r.text().unwrap()).collect();
    assert_eq!(texts[..4], [&b"."[..], b"", b"", b""]);
    assert!(texts[4].starts_with(b"HARDLINKCOUNT ") && r.0.len() == 12);

    g.walk(0, 1, &["ReadDirDir"]).unwrap();
    assert_eq!(g.does(ask::READ, Saying::default().u32(1).u64(0).u32(4000)), Err(22), "it is not open");
    let opened = g.does(ask::OPEN, Saying::default().u32(1).u8(0)).unwrap();
    assert_eq!((opened.len(), &opened[13..]), (17, &[0; 4][..]));
    let read = |at: u64, count: u32| {
        let r = g.does(ask::READ, Saying::default().u32(1).u64(at).u32(count))?;
        let mut r = Taking(&r);
        assert_eq!(r.u32().unwrap() as usize, r.0.len());
        let mut names = Vec::new();
        while !r.0.is_empty() {
            let len = r.u16().unwrap();
            let mut one = Taking(r.bytes(len.into()).unwrap());
            one.bytes(6 + 13 + 4 + 4 + 4 + 8).unwrap();
            names.push(String::from_utf8(one.text().unwrap().to_vec()).unwrap());
        }
        Ok::<_, u32>(names)
    };
    for count in [100, 500, 30000] {
        // Another place is not looked at: it goes on.
        let (mut all, mut at) = (Vec::new(), 0);
        loop {
            let some = read(at, count).unwrap();
            if some.is_empty() {
                break;
            }
            all.extend(some);
            at = 12345;
        }
        assert_eq!((all.len(), all[0].as_str(), all[101].as_str()), (102, ".", "ReadDirFile99"), "{count}");
    }
    assert_eq!(read(0, 20), Err(22), "one that does not fit is not the end");
    // Here nothing can be made. A name that is taken goes before.
    let make = |name: &str| g.does(ask::CREATE, Saying::default().u32(9).text(name.as_bytes()).u32(0o644).u8(0).text(b""));
    assert_eq!(make("new"), Err(22), "there is no 9");
    g.walk(0, 9, &[]).unwrap();
    assert_eq!((make("."), make("new")), (Err(17), Err(1)));
}
