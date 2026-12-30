// Spec: docs/engine-specs/virtio-9p.md
use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const MODELS: [Model; 4] = [Model::Passthrough, Model::None, Model::Attributes, Model::Folder];

/// A folder that goes away with the test, with the one that is shared inside.
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Not in memory: there not all file systems have attributes of the user.
        let at = std::env::current_dir().unwrap().join(format!(".share-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(at.join("in")).unwrap();
        Dir(at)
    }
    fn shared(&self) -> PathBuf {
        self.0.join("in")
    }
    fn share(&self, model: Model) -> Local {
        Local::new(&self.shared(), Setup { model, ..Setup::default() }, Box::new(|t| panic!("{t}"))).unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn at(t: &str) -> Place {
    t.split('/').filter(|n| !n.is_empty()).try_fold(Place::root(), |p, n| p.with(n.as_bytes())).unwrap()
}
/// Of whoever runs the test, who may give nothing to anybody else.
fn new(dir: &Dir, mode: u32) -> New {
    let m = std::fs::metadata(&dir.0).unwrap();
    New { mode, uid: m.uid(), gid: m.gid() }
}
fn names(s: &Local, place: &str) -> Vec<String> {
    let mut all = Vec::new();
    s.open_folder(&at(place)).unwrap().list(0, &mut |e| (all.push(String::from_utf8_lossy(e.name).into_owned()), true).1).unwrap();
    all.sort();
    all
}
fn mode_on_host(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

#[test]
fn what_a_guest_makes_is_as_it_says() {
    for model in MODELS {
        let dir = Dir::new();
        let (s, host) = (dir.share(model), dir.shared());
        let mapped = model.is_mapped();
        // Whose it is may be anybody in a mapped model, and there it is only written down.
        let mut who = new(&dir, 0o640);
        if mapped {
            (who.uid, who.gid) = (12345, 54321);
        }
        s.make_folder(&at("a"), &New { mode: 0o755, ..who }).unwrap();
        let f = s.make_file(&at("a/file"), flag::BOTH, &who).unwrap();
        assert_eq!(f.write(3, b"hello", &Wanted::default()), Ok(5));
        s.make_link(&at("a/link"), b"../../out", &who).unwrap();
        assert_eq!(s.make_file(&at("a/file"), flag::ONLY_NEW, &who).err(), Some(code::EEXIST));
        assert!(s.make_file(&at("a/file"), 0, &who).is_ok(), "it was there, and it is opened");

        let (folder, file, link) = (s.stat(&at("a")).unwrap(), s.stat(&at("a/file")).unwrap(), s.stat(&at("a/link")).unwrap());
        assert_eq!((folder.mode, file.mode, link.mode), (0o040755, 0o100640, 0o120777), "{model:?}");
        assert_eq!((file.uid, file.gid, file.size), (who.uid, who.gid, 8));
        assert_eq!(f.stat().unwrap(), file);
        assert!(folder.id != file.id && file.id != link.id);
        assert_eq!(s.target(&at("a/link")), Ok(b"../../out".to_vec()));
        assert_eq!(s.target(&at("a/file")), Err(code::EINVAL));
        assert_eq!(names(&s, "a"), [".", "..", "file", "link"], "{model:?}");

        // On the host.
        assert_eq!(std::fs::read(host.join("a/file")).unwrap(), b"\0\0\0hello");
        assert_eq!(mode_on_host(&host.join("a/file")), if mapped { 0o600 } else { 0o640 });
        assert_eq!(mode_on_host(&host.join("a")), if mapped { 0o700 } else { 0o755 });
        assert_eq!(std::fs::symlink_metadata(host.join("a/link")).unwrap().is_symlink(), !mapped);
        if model == Model::Folder {
            let beside = std::fs::read_to_string(host.join("a/.virtfs_metadata/file")).unwrap();
            assert_eq!(beside, "virtfs.uid=12345\nvirtfs.gid=54321\nvirtfs.mode=33184\n");
        }

        // A device is only written down in a mapped model, and nobody opens it on the host.
        if mapped {
            s.make_node(&at("disk"), (8, 1), &New { mode: 0o060600, ..who }).unwrap();
            let disk = s.stat(&at("disk")).unwrap();
            assert_eq!((disk.mode, disk.rdev), (0o060600, rustix::fs::makedev(8, 1) as u64));
            assert!(std::fs::symlink_metadata(host.join("disk")).unwrap().is_file());
        }

        // It is changed, in all the ways.
        let what = Change { mode: Some(0o4711), accessed: Some(When::At((5, 6))), modified: Some(When::At((7, 8))), size: Some(4), ..Change::default() };
        s.change(&at("a/file"), &what).unwrap();
        let now = s.stat(&at("a/file")).unwrap();
        assert_eq!((now.mode, now.accessed, now.size), (0o104711, (5, 6), 4));
        s.change(&at("a/file"), &Change { modified: Some(When::At((7, 8))), ..Change::default() }).unwrap();
        assert_eq!(s.stat(&at("a/file")).unwrap().modified, (7, 8));

        // It is moved and has another name, and all goes with it.
        s.name_too(&at("a/file"), &at("other")).unwrap();
        assert_eq!((s.stat(&at("other")).unwrap().id, s.stat(&at("other")).unwrap().mode, s.stat(&at("other")).unwrap().links), (now.id, now.mode, 2));
        s.rename(&at("a/file"), &at("a/link")).unwrap();
        assert_eq!(s.stat(&at("a/link")).unwrap().mode, now.mode);
        assert_eq!(s.stat(&at("a/file")), Err(code::ENOENT));
        assert_eq!(names(&s, "a"), [".", "..", "link"]);

        assert_eq!(s.remove(&at("a"), true), Err(code::ENOTEMPTY), "{model:?}");
        s.remove(&at("a/link"), false).unwrap();
        s.remove(&at("a"), true).unwrap();
        assert_eq!(s.stat(&at("a")), Err(code::ENOENT));
        // One that is open is still there, and can be changed by it.
        assert_eq!(f.stat().unwrap().size, 4);
        s.remove(&at("other"), false).unwrap();
        f.change(&Change { size: Some(2001), ..Change::default() }).unwrap();
        assert_eq!(f.stat().unwrap().size, 2001);
        assert_eq!(f.read(0, &mut [0; 5000]), Ok(2001));
    }
}

/// Whatever is on the host, a guest sees only what is inside.
#[test]
fn nobody_goes_out_by_a_link() {
    for model in MODELS {
        let dir = Dir::new();
        let (s, host) = (dir.share(model), dir.shared());
        std::fs::write(dir.0.join("secret"), "secret").unwrap();
        let before = mode_on_host(&dir.0.join("secret"));
        std::fs::create_dir(host.join("folder")).unwrap();
        for (name, to) in [("file", "../secret"), ("up", ".."), ("root", "/"), ("inside", "folder"), ("nowhere", "../made")] {
            symlink(to, host.join(name)).unwrap();
        }
        let who = new(&dir, 0o600);
        for name in ["file", "up", "root", "inside", "nowhere"] {
            assert!(s.open(&at(name), 0).is_err(), "{name}");
            assert!(s.open_folder(&at(name)).is_err(), "{name}");
            assert!(s.make_file(&at(name), 0, &who).is_err(), "{name}");
            for inside in ["secret", "in", "new"] {
                let place = at(&format!("{name}/{inside}"));
                assert!(s.stat(&place).is_err() && s.open(&place, 0).is_err() && s.make_file(&place, 1, &who).is_err() && s.make_folder(&place, &who).is_err(), "{place:?}");
                assert!(s.remove(&place, false).is_err() && s.rename(&place, &at("mine")).is_err() && s.name_too(&place, &at("mine")).is_err());
            }
            // What is done to it is done to the link.
            let _ = s.change(&at(name), &Change { mode: Some(0o777), size: Some(0), ..Change::default() });
            let _ = s.set_attribute(&at(name), b"user.a", b"1", 0);
        }
        assert_eq!(std::fs::read(dir.0.join("secret")).unwrap(), b"secret");
        assert_eq!(mode_on_host(&dir.0.join("secret")), before);
        assert!(!dir.0.join("made").exists() && !dir.0.join("new").exists());
        assert!(dir.0.join("in").exists());
    }
}

/// Somebody on the host changes a folder for a link without rest.
#[test]
fn nobody_goes_out_while_a_folder_changes_for_a_link() {
    let dir = Dir::new();
    let (s, host) = (dir.share(Model::Attributes), dir.shared());
    std::fs::create_dir(dir.0.join("out")).unwrap();
    std::fs::write(dir.0.join("out/file"), "secret").unwrap();
    std::fs::create_dir(host.join("real")).unwrap();
    std::fs::write(host.join("real/file"), "mine").unwrap();
    symlink("../out", host.join("false")).unwrap();
    let ends = AtomicBool::new(false);
    let mut seen = 0;
    std::thread::scope(|t| {
        t.spawn(|| {
            while !ends.load(Ordering::Relaxed) {
                for from in ["real", "false"] {
                    let _ = std::fs::rename(host.join(from), host.join("x"));
                    std::thread::yield_now();
                    let _ = std::fs::rename(host.join("x"), host.join(from));
                }
            }
        });
        for n in 0..20_000 {
            let mut b = [0; 6];
            if let Ok(f) = s.open(&at("x/file"), 0) {
                let n = f.read(0, &mut b).unwrap();
                assert_eq!(&b[..n], b"mine");
                seen += 1;
            }
            let _ = s.make_file(&at(&format!("x/new{}", n % 10)), 1, &new(&dir, 0o600));
            let _ = s.remove(&at(&format!("x/new{}", n % 10)), false);
        }
        ends.store(true, Ordering::Relaxed);
    });
    assert!(seen > 0, "it was never there, and nothing was tried");
    assert_eq!(std::fs::read_dir(dir.0.join("out")).unwrap().count(), 1);
}

#[test]
fn what_is_kept_beside_is_not_of_the_guest() {
    let dir = Dir::new();
    let (s, host) = (dir.share(Model::Folder), dir.shared());
    let who = new(&dir, 0o600);
    s.make_folder(&at("a"), &who).unwrap();
    s.make_file(&at("a/b"), 0, &who).unwrap();
    s.change(&Place::root(), &Change { uid: Some(7), ..Change::default() }).unwrap();
    assert_eq!(s.stat(&Place::root()).unwrap().uid, 7);
    assert!(host.join(".virtfs_metadata_root").exists());
    assert_eq!(names(&s, ""), [".", "..", "a"]);
    for name in [".virtfs_metadata", ".virtfs_metadata_root", "a/.virtfs_metadata", "a/.virtfs_metadata/b"] {
        let p = at(name);
        assert_eq!(s.stat(&p), Err(code::EINVAL), "{name}");
        assert_eq!((s.open(&p, 0).err(), s.make_file(&p, 1, &who).err()), (Some(code::EINVAL), Some(code::EINVAL)));
        assert_eq!((s.remove(&p, false), s.rename(&at("a/b"), &p), s.rename(&p, &at("c"))), (Err(code::EINVAL), Err(code::EINVAL), Err(code::EINVAL)));
    }
    // One that somebody wrote badly says nothing.
    std::fs::write(host.join("a/.virtfs_metadata/b"), "virtfs.uid=-1\nvirtfs.gid=99999999999\nnothing\n=\nvirtfs.mode=33188").unwrap();
    let b = s.stat(&at("a/b")).unwrap();
    assert_eq!((b.uid, b.gid, b.mode), (who.uid, who.gid, 33188));
}

#[test]
fn attributes_of_a_file() {
    for model in MODELS {
        let dir = Dir::new();
        let s = dir.share(model);
        s.make_file(&at("a"), 0, &new(&dir, 0o600)).unwrap();
        s.set_attribute(&at("a"), b"user.one", b"1", 1).unwrap();
        assert_eq!(s.set_attribute(&at("a"), b"user.one", b"2", 1), Err(code::EEXIST));
        assert_eq!(s.set_attribute(&at("a"), b"user.two", b"2", 2), Err(code::ENODATA));
        s.set_attribute(&at("a"), b"user.empty", b"", 0).unwrap();
        assert_eq!((s.attribute(&at("a"), b"user.one"), s.attribute(&at("a"), b"user.empty")), (Ok(b"1".to_vec()), Ok(vec![])));
        let all = s.attributes(&at("a")).unwrap();
        let mut all: Vec<&[u8]> = all.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
        all.sort();
        assert_eq!(all, [&b"user.empty"[..], b"user.one"], "{model:?}");
        for name in [&b"trusted.a"[..], b"security.capability", b"a", b""] {
            assert_eq!((s.attribute(&at("a"), name), s.set_attribute(&at("a"), name, b"1", 0)), (Err(code::EOPNOTSUPP), Err(code::EOPNOTSUPP)));
        }
        if model == Model::Attributes {
            for name in [&b"user.virtfs.uid"[..], b"user.virtfs.anything"] {
                assert_eq!(s.attribute(&at("a"), name), Err(code::ENODATA));
                assert_eq!((s.set_attribute(&at("a"), name, b"1", 0), s.remove_attribute(&at("a"), name)), (Err(code::EACCES), Err(code::EACCES)));
            }
            // A list is kept with another name, and seen with its own.
            s.set_attribute(&at("a"), LISTS[0], b"list", 0).unwrap();
            assert_eq!(s.attribute(&at("a"), LISTS[0]), Ok(b"list".to_vec()));
            assert!(s.attributes(&at("a")).unwrap().windows(LISTS[0].len()).any(|w| w == LISTS[0]));
            s.remove_attribute(&at("a"), LISTS[0]).unwrap();
            s.remove_attribute(&at("a"), LISTS[0]).unwrap();
        }
        s.remove_attribute(&at("a"), b"user.one").unwrap();
        assert_eq!(s.remove_attribute(&at("a"), b"user.one"), Err(code::ENODATA));
    }
}

/// Deeper than the system takes in one path.
#[test]
fn a_very_deep_folder() {
    let dir = Dir::new();
    let s = dir.share(Model::Attributes);
    let who = new(&dir, 0o700);
    let mut place = Place::root();
    for _ in 0..340 {
        place = place.with(&[b'd'; 200]).unwrap();
        s.make_folder(&place, &who).unwrap();
    }
    let file = place.with(b"file").unwrap();
    s.make_file(&file, 1, &who).unwrap().write(0, b"deep", &Wanted::default()).unwrap();
    assert_eq!(s.stat(&file).unwrap().size, 4);
    s.remove(&file, false).unwrap();
    while !place.is_root() {
        s.remove(&place, true).unwrap();
        place = place.up();
    }
}

#[test]
fn numbers_of_several_file_systems() {
    let dir = Dir::new();
    let share = |several| {
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        (Local::new(&dir.shared(), Setup { several, ..Setup::default() }, Box::new(move |t| to.lock().unwrap().push(t.to_string()))).unwrap(), told)
    };
    let (s, told) = share(Several::Remap);
    let n = |device, inode| s.0.number(device, inode).unwrap();
    assert_eq!((n(1, 5), n(1, 6)), (5, 6), "those of the first one are as they are");
    let all = [n(2, 5), n(3, 5), n(1, 5 | 1 << 60), n(2, 5 | 1 << 60), n(1, 5)];
    assert!((0..5).all(|i| !all[..i].contains(&all[i])), "{all:?}");
    assert_eq!(n(2, 5), all[0]);
    for device in 10..70_000 {
        let _ = s.0.number(device, 1);
    }
    assert_eq!(s.0.number(80_000, 1), Err(code::ENFILE));
    assert_eq!(n(2, 5), all[0], "those that there were are still there");
    assert_eq!(told.lock().unwrap().len(), 1);
    let (s, told) = share(Several::Warn);
    assert_eq!((s.0.number(1, 5), s.0.number(2, 5), s.0.number(3, 5)), (Ok(5), Ok(5), Ok(5)));
    assert_eq!(told.lock().unwrap().len(), 1);
    let (s, told) = share(Several::Forbid);
    assert_eq!((s.0.number(1, 5), s.0.number(2, 5), s.0.number(1, 6)), (Ok(5), Err(code::ENODEV), Ok(6)));
    assert_eq!(told.lock().unwrap().len(), 1);
}

#[test]
fn a_pipe_of_the_host_stops_nobody() {
    let dir = Dir::new();
    let s = dir.share(Model::Passthrough);
    s.make_node(&at("pipe"), (0, 0), &New { mode: 0o010600, ..new(&dir, 0) }).unwrap();
    assert_eq!(s.stat(&at("pipe")).unwrap().mode, 0o010600);
    assert_eq!(s.open(&at("pipe"), 0).err(), Some(code::EACCES));
}

/// Each kind of thing that the older dialect makes, how it tells of it, and what it changes.
#[test]
fn the_older_dialect_makes_and_changes() {
    use crate::server::{Limits, ask};
    use crate::tests::{Guest, attach};
    use crate::wire::{Saying, Taking};
    let dir = Dir::new();
    let g = Guest::over(Arc::new(dir.share(Model::Attributes)), Limits::default(), Arc::default());
    g.version(32768, "9P2000.u");
    g.does(ask::ATTACH, attach(0)).unwrap();
    let make = |n: u32, name: &str, perm: u32, mode: u8, extension: &str| {
        g.walk(0, n, &[]).unwrap();
        g.does(ask::CREATE, Saying::default().u32(n).text(name.as_bytes()).u32(perm).u8(mode).text(extension.as_bytes())).map(|r| r.len())
    };
    // Its mode, its size, its name and what is only of its kind.
    let stat = |n: u32| {
        let r = g.does(ask::STAT, Saying::default().u32(n)).unwrap();
        let mut r = Taking(&r);
        r.bytes(4 + 6 + 13).unwrap();
        let (mode, _, modified, size) = (r.u32().unwrap(), r.u32().unwrap(), r.u32().unwrap(), r.u64().unwrap());
        let [name, _, _, _, extension] = [(); 5].map(|()| String::from_utf8(r.text().unwrap().to_vec()).unwrap());
        (mode, modified, size, name, extension)
    };
    let known = |n: u32| {
        let (mode, _, _, name, extension) = stat(n);
        (mode, name, extension)
    };
    assert_eq!(make(1, "file", 0o640 | 0x80000 | 0o7000, 1, ""), Ok(17));
    assert_eq!(known(1), (0o640 | 0x80000, "file".into(), "HARDLINKCOUNT 1".into()));
    assert_eq!(g.does(ask::WRITE, Saying::default().u32(1).u64(0).u32(5).bytes(b"hello")), Ok(5u32.to_le_bytes().to_vec()));
    assert_eq!((make(2, "folder", 0x8000_0000 | 0o755, 0, ""), make(3, "link", 0x0200_0000, 0, "../out"), make(4, "name", 0x0100_0000, 0, "1")), (Ok(17), Ok(17), Ok(17)));
    assert_eq!((make(5, "tty", 0x0080_0000 | 0o600, 0, "c 5 1"), make(6, "disk", 0x0080_0000, 0, "b 8 0"), make(7, "pipe", 0x0020_0000, 0, ""), make(8, "socket", 0x0010_0000, 0, "")), (Ok(17), Ok(17), Ok(17), Ok(17)));
    assert_eq!(known(2).0, 0x8000_0000 | 0o755);
    assert_eq!(known(3), (0x0200_0000 | 0o777, "link".into(), "../out".into()));
    assert_eq!(known(4), (0o640 | 0x80000, "name".into(), "HARDLINKCOUNT 2".into()));
    assert_eq!((known(5), known(6)), ((0x0080_0000 | 0o600, "tty".into(), "c 5 1".into()), (0x0080_0000, "disk".into(), "b 8 0".into())));
    assert_eq!((known(7).0, known(8).0), (0x0020_0000, 0x0010_0000));
    assert_eq!((make(9, "file", 0o600, 4, ""), make(10, "x", 0x0100_0000, 0, "99"), make(11, "x", 0x0080_0000, 0, "p 1 1"), make(12, "x", 0x0080_0000, 0, "c 1")), (Err(17), Err(22), Err(5), Err(22)));
    assert_eq!(make(13, "file", 0o600, 0, ""), Ok(17), "one that is there is opened");

    let change = |n: u32, mode: u32, modified: u32, size: u64, name: &str| {
        let head = Saying::default().u32(n).u16(0).u16(0).u16(u16::MAX).u32(u32::MAX).bytes(&[0xff; 13]);
        let some = head.u32(mode).u32(u32::MAX).u32(modified).u64(size).text(name.as_bytes()).text(b"").text(b"").text(b"").text(b"");
        g.does(ask::WSTAT, some.u32(u32::MAX).u32(u32::MAX).u32(u32::MAX)).map(|r| r.len())
    };
    const NOT: u32 = u32::MAX;
    assert_eq!(change(1, 0o600, 1000, 2, "other"), Ok(0));
    let (mode, modified, size, name, _) = stat(1);
    assert_eq!((mode, size, name.as_str()), (0o600, 2, "other"));
    // To change its size is to change it, and that is done the last.
    assert!(modified > 1000);
    assert_eq!((change(1, NOT, 1000, u64::MAX, ""), stat(1).1), (Ok(0), 1000));
    assert_eq!((change(1, 0x8000_0000 | 0o600, NOT, u64::MAX, ""), change(1, NOT, NOT, u64::MAX, "a/b"), change(1, NOT, NOT, u64::MAX, ".."), change(0, NOT, NOT, u64::MAX, "root")), (Err(5), Err(2), Err(21), Err(16)));
    // All as it is: what was written is safe.
    assert_eq!((change(1, NOT, NOT, u64::MAX, ""), change(4, NOT, NOT, u64::MAX, "")), (Ok(0), Err(9)));
    // What is inside of a folder goes with it.
    g.walk(2, 20, &[]).unwrap();
    assert_eq!(g.does(ask::CREATE, Saying::default().u32(20).text(b"inside").u32(0o600).u8(1).text(b"")).map(|r| r.len()), Ok(17));
    assert_eq!((change(2, NOT, NOT, u64::MAX, "moved"), known(20).1.as_str()), (Ok(0), "inside"));
    assert!(dir.shared().join("moved/inside").exists() && dir.shared().join("other").exists());
}
