//! With real pools, because pretending to be LVM would prove nothing. They run only when
//! they are asked for: `OXHIVE_TEST_VOLUMES` is the socket of an `oxhive-volumes` that serves whoever runs the tests,
//! with pools of at least 1 GiB called `oxt…` whose content does not matter.

use super::super::super::backup::tests::Lab;
use super::super::tests::message;
use super::*;
use oxhive_volumes::proto::Kind;

pub type Volumed = (Lab, Pool);

/// One laboratory for each pool, which is location `p`.
pub async fn labs() -> Vec<Volumed> {
    labs_of(false).await
}

/// The small ones are to be filled: between 200 and 400 MiB.
async fn labs_of(small: bool) -> Vec<Volumed> {
    let socket = std::env::var("OXHIVE_TEST_VOLUMES").expect("OXHIVE_TEST_VOLUMES is the socket of oxhive-volumes");
    let mut all = vec![];
    for pool in client::ask::<Vec<Pool>>(socket.as_ref(), &Ask::Pools {}, PATIENCE).unwrap() {
        if pool.name.starts_with("oxt") && pool.name.contains("small") == small {
            let lab = Lab::new().await;
            lab.0.use_volumes(socket.as_str().into());
            lab.0.add_pool("p", &pool.name).await.unwrap();
            all.push((lab, pool));
        }
    }
    assert!(!all.is_empty());
    all
}

fn reopen(lab: &Lab) -> Arc<Manager> {
    let m = Lab::open(&lab.1);
    m.use_volumes(std::env::var("OXHIVE_TEST_VOLUMES").unwrap().into());
    m
}

/// The volumes of this server, whether a machine has them or not.
async fn volumes(m: &Manager) -> Vec<Volume> {
    m.clean_leftovers().await;
    let seen = m.storage.site(Some("p")).unwrap().probe(&m.storage.server, vec![]).await.unwrap();
    seen.volumes.into_iter().filter(|v| server_of(&v.name) == Some(&m.storage.server)).collect()
}

async fn location(m: &Manager) -> Value {
    m.storage().await.into_iter().find(|l| l["name"] == "p").unwrap()
}

/// What a stopped disk has in each MiB.
async fn holds(m: &Manager, id: u32, disk: usize, wanted: &[(u64, u8)]) {
    let file = m.disk_file(&m.entry(id).unwrap().vm(), disk).unwrap();
    m.storage.site_of(&file).open(&file).await.unwrap();
    for (at, value) in wanted {
        let read = format!("read -P {value} {at}M 1M");
        let out = std::process::Command::new("qemu-io").args(["-r", "-f", "qcow2", "-c", &read]).arg(&file).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success() && text.contains("read 1048576") && !text.contains("failed"), "MiB {at} should hold {value}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}

fn to(p: &str) -> Option<String> {
    Some(p.into())
}

fn new_disk() -> NewDisk {
    NewDisk { size_gib: 1, location: to("p"), ..Default::default() }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn a_disk_on_a_volume_is_a_disk() {
    for (lab, pool) in labs().await {
        let m = &lab.0;
        assert!(message(m.add_pool("q", &pool.name)).await.contains("already location p"));
        assert!(message(m.add_pool("q", "other")).await.contains("allows"));
        m.add_disk(100, new_disk()).await.unwrap();
        let size = volumes(m).await[0].size;
        m.start(100).await.unwrap();
        lab.guest(2, "write -P 1 0 2M").await;
        m.snapshot_create(100, "old").await.unwrap();
        assert!(volumes(m).await[0].size >= 2 * size, "it has room for the snapshot");
        lab.guest(2, "write -P 2 1M 2M").await;
        m.stop(100).await.unwrap();
        holds(m, 100, 2, &[(0, 1), (1, 2), (2, 2), (3, 0)]).await;
        m.snapshot_rollback(100, "old").await.unwrap();
        holds(m, 100, 2, &[(0, 1), (1, 1), (2, 0)]).await;
        m.snapshot_delete(100, "old").await.unwrap();
        m.resize_disk(100, 2, 2).await.unwrap();
        m.start(100).await.unwrap();
        lab.guest(2, "write -P 7 2000M 1M").await;
        m.stop(100).await.unwrap();
        m.resize_disk(100, 2, 3).await.unwrap();
        m.start(100).await.unwrap();
        lab.guest(2, "write -P 8 3000M 1M").await;
        m.stop(100).await.unwrap();
        holds(m, 100, 2, &[(0, 1), (2000, 7), (3000, 8)]).await;
        let l = location(m).await;
        assert_eq!((&l["ready"], &l["disks"], &l["path"]), (&json!(true), &json!(1), &json!(pool.of)));
        assert!(l["written"].as_u64().unwrap() > 0, "{l}");
        m.delete(100).await.unwrap();
        assert_eq!(volumes(m).await, []);
    }
}

/// `qemu-img check` reads it as in a file, and what it repairs is the volume.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn one_that_its_drive_damaged_is_checked_and_repaired() {
    use std::os::unix::fs::FileExt;
    for (lab, _) in labs().await {
        let m = &lab.0;
        m.add_disk(100, new_disk()).await.unwrap();
        m.start(100).await.unwrap();
        lab.guest(2, "write -P 5 0 2M").await;
        m.stop(100).await.unwrap();
        let e = m.entry(100).unwrap();
        let failed = || m.note_failed(&e, &super::super::Fault { text: String::new(), failed: true, unknown: false, away: false, disks: vec![2], moved: vec![] });
        failed();
        m.start(100).await.unwrap();
        assert!(!m.vm_dir(100).join("drive-failed.json").exists(), "a sound one is found sound");
        m.stop(100).await.unwrap();
        failed();
        let file = m.drives(&e.vm()).await.unwrap()[2].path.clone();
        let disk = std::fs::File::options().read(true).write(true).open(file).unwrap();
        let word = |at: u64| { let mut b = [0; 8]; disk.read_exact_at(&mut b, at).unwrap(); u64::from_be_bytes(b) };
        disk.write_all_at(&[0; 512], word(word(48))).unwrap();
        disk.sync_all().unwrap();
        drop(disk);
        assert!(message(m.start(100)).await.contains("Disk 2 is damaged since its drive gave an error"));
        assert!(m.repair_disks(100, to("p"), false).await.is_err(), "there are no files for the copy there");
        m.repair_disks(100, None, false).await.unwrap();
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
        holds(m, 100, 2, &[(0, 5), (2, 0)]).await;
        m.delete(100).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn an_encrypted_disk_on_a_volume() {
    for (lab, _pool) in labs().await {
        let m = &lab.0;
        let paper = keys::tests::begin(m).await;
        let settings = json!({ "name": "locked", "cores": 1, "memory_mib": 64, "networks": [] });
        let disk = NewDisk { encrypted: Some(true), ..new_disk() };
        let id = m.create(None, serde_json::from_value(settings).unwrap(), vec![disk]).await.unwrap();
        // Its disk, and the keys of the location, of which nobody can say that nothing uses them.
        let (keys, disks): (Vec<_>, Vec<_>) = volumes(m).await.into_iter().partition(|v| v.name.ends_with("-keys"));
        assert_eq!((keys.len(), disks.len(), keys[0].size), (1, 1, oxhive_keys::place::VOLUME));
        assert!(location(m).await["unused"].as_array().is_none_or(Vec::is_empty));
        assert!(message(m.delete_unused("p", &keys[0].name)).await.contains("keys of the encrypted disks"));
        m.start(id).await.unwrap();
        keys::tests::guest(m, id, 0, "write -P 1 0 2M").await;
        m.snapshot_create(id, "old").await.unwrap();
        keys::tests::guest(m, id, 0, "write -P 2 1M 2M").await;
        // Another, in the same volume of keys, while it runs.
        m.add_disk(id, new_disk()).await.unwrap();
        m.stop(id).await.unwrap();
        assert_eq!(volumes(m).await.len(), 3);
        keys::tests::holds(m, id, 0, &[(0, 1), (1, 2), (2, 2), (3, 0)]).await;
        m.snapshot_rollback(id, "old").await.unwrap_err();
        m.detach_disk(id, 1, true).await.unwrap();
        m.delete_detached(id, 1).await.unwrap();
        m.snapshot_rollback(id, "old").await.unwrap();
        m.resize_disk(id, 0, 2).await.unwrap();
        keys::tests::holds(m, id, 0, &[(0, 1), (1, 1), (2, 0)]).await;
        // With only the paper and the volume, which is of the other node from then on: it writes its keys there.
        let site = m.storage.site(Some("p")).unwrap();
        let list = open_disk(&site.file(&keys[0].name), true).unwrap();
        keys::tests::opens_elsewhere(&lab.1.join("elsewhere"), oxhive_keys::Place::Volume(&list), &paper, keys::head(&m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap()).unwrap().unwrap());
        m.delete(id).await.unwrap();
        assert_eq!(volumes(m).await.len(), 1, "the keys stay");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn a_new_volume_has_nothing_of_a_deleted_one() {
    for (lab, pool) in labs().await {
        let m = &lab.0;
        for value in [0xa5u8, 0x5a] {
            let site = m.storage.site(Some("p")).unwrap();
            let new = m.allot(&m.vm_dir(100), 5, "secret", 1, Some("p"), false).await.unwrap();
            let path = new.path.clone();
            let left = tokio::task::spawn_blocking(move || {
                use std::io::{Read, Seek, SeekFrom, Write};
                let mut f = File::options().read(true).write(true).open(&path).unwrap();
                let mut buf = vec![0; 1 << 20];
                // One byte in the middle brings a whole block, and the rest of it must be zeros.
                f.seek(SeekFrom::Start((32 << 20) + 12345)).unwrap();
                f.write_all(&[1]).unwrap();
                f.sync_all().unwrap();
                f.seek(SeekFrom::Start(0)).unwrap();
                let mut found = 0;
                for _ in 0..64 {
                    f.read_exact(&mut buf).unwrap();
                    found += buf.iter().filter(|b| **b != 0).count();
                }
                f.seek(SeekFrom::Start(0)).unwrap();
                buf.fill(value);
                (0..64).for_each(|_| f.write_all(&buf).unwrap());
                f.sync_all().unwrap();
                found
            }).await.unwrap();
            assert_eq!(left, 1);
            // ZFS counts a little later, and compresses.
            if pool.kind == Kind::Lvm {
                assert!(site.probe(&m.storage.server, vec![new.path.clone()]).await.unwrap().files[0].unwrap() >= 63 << 20);
            }
            drop(new);
            assert_eq!(volumes(m).await, []);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn moves_to_and_from_folders() {
    for (lab, _) in labs().await {
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 3, 64).await;
        m.snapshot_create(100, "old").await.unwrap();
        lab.fill(0, 4, 32).await;
        m.stop(100).await.unwrap();
        for place in [to("p"), None, to("p")] {
            m.move_disk(100, 0, place).await.unwrap();
            holds(m, 100, 0, &[(0, 4), (31, 4), (32, 3), (63, 3), (64, 0)]).await;
        }
        m.snapshot_rollback(100, "old").await.unwrap();
        holds(m, 100, 0, &[(0, 3), (63, 3), (64, 0)]).await;
        m.snapshot_delete(100, "old").await.unwrap();
        // The same without stopping it, and it goes on writing where it should.
        m.start(100).await.unwrap();
        for (place, value) in [(None, 5), (to("p"), 6), (None, 7), (to("p"), 8)] {
            m.move_disk(100, 0, place).await.unwrap();
            lab.guest(0, &format!("write -P {value} {value}M 1M")).await;
        }
        // And once it has grown, out of the volume and into it.
        for (gib, place) in [(2u64, None), (3, to("p"))] {
            m.resize_disk(100, 0, gib).await.unwrap();
            let last = (gib << 10) - 1;
            lab.guest(0, &format!("write -P {gib} {}M 2M", last - 1024)).await;
            lab.guest(0, &format!("write -P 9 {last}M 1M")).await;
            let writes = async {
                for n in 0..20 {
                    lab.guest_meanwhile(0, 10 + n, (last - 900) as usize + n * 10).await;
                }
            };
            let (moved, ()) = tokio::join!(m.move_disk(100, 0, place), writes);
            moved.unwrap();
            lab.written_meanwhile(0).await;
        }
        m.stop(100).await.unwrap();
        holds(m, 100, 0, &[(0, 3), (5, 5), (6, 6), (7, 7), (8, 8), (63, 3), (64, 0), (1022, 0), (1023, 2), (1024, 2), (1025, 0), (1147, 10), (1337, 29), (1338, 0), (2047, 3), (2048, 3), (2171, 10), (2361, 29), (3070, 0), (3071, 9)]).await;
        assert_eq!(volumes(m).await.len(), 1);
        m.move_disk(100, 0, None).await.unwrap();
        assert_eq!(volumes(m).await, []);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn copies_and_clones() {
    for (lab, _) in labs().await {
        let m = &lab.0;
        m.move_disk(100, 0, to("p")).await.unwrap();
        m.start(100).await.unwrap();
        lab.fill(0, 9, 16).await;
        m.backup(100, false).await.unwrap();
        lab.guest(0, "write -P 1 0 1M").await;
        m.backup(100, false).await.unwrap();
        m.stop(100).await.unwrap();
        let copy = lab.newest().await["id"].as_str().unwrap().to_string();
        let back = m.restore_backup(copy, None, false, vec![to("p")]).await.unwrap();
        holds(m, back, 0, &[(0, 1), (1, 9), (15, 9), (16, 0)]).await;

        m.set_template(100, true).await.unwrap();
        let clone = async |linked: bool| m.clone_vm(100, serde_json::from_value(json!({ "name": "x", "linked": linked, "locations": ["p"] })).unwrap()).await.unwrap();
        let (whole, linked) = (clone(false).await, clone(true).await);
        for id in [whole, linked] {
            holds(m, id, 0, &[(0, 1), (1, 9), (16, 0)]).await;
            m.start(id).await.unwrap();
            m.stop(id).await.unwrap();
        }
        // It goes on finding its template from a folder and back.
        for place in [None, to("p")] {
            m.move_disk(linked, 0, place).await.unwrap();
            assert_eq!(m.links(linked).await.unwrap()["template"], 100);
            holds(m, linked, 0, &[(0, 1), (1, 9), (16, 0)]).await;
        }
        for id in [linked, whole, back, 100] {
            m.delete(id).await.unwrap();
        }
        assert_eq!(volumes(m).await, []);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn nothing_is_lost_or_deleted_by_itself() {
    for (lab, _) in labs().await {
        let m = lab.0.clone();
        m.add_disk(100, new_disk()).await.unwrap();
        // The server dies after creating one that no machine has yet.
        std::mem::forget(m.allot(&m.vm_dir(100), 0, "half", 1, Some("p"), false).await.unwrap());
        assert_eq!(volumes(&m).await.len(), 2);
        assert!(reopen(&lab).storage().await.iter().any(|l| l["name"] == "p" && l["problem"].as_str().is_some_and(|p| p.contains("another Oxhive"))));
        m.disconnect().await;
        let m = reopen(&lab);
        assert_eq!(volumes(&m).await.len(), 1, "it was written down before creating it");
        let kept = volumes(&m).await[0].name.clone();
        assert!(message(m.delete_unused("p", &kept)).await.contains("in use"));

        // One that nobody wrote down stays until a person says so.
        let lost = format!("oxhive-{}-lost0-ff", m.storage.server);
        let pool = m.storage.site(Some("p")).unwrap().spec.pool.clone().unwrap().name;
        ask::<PathBuf>(&m.storage.socket, Ask::Create { pool, volume: lost.clone(), size: 4 * MIB }, CHANGE).await.unwrap();
        assert_eq!(volumes(&m).await.len(), 2);
        let l = location(&m).await;
        let ours: Vec<_> = l["unused"].as_array().unwrap().iter().filter(|v| v["ours"] == true).map(|v| &v["name"]).collect();
        assert_eq!(ours, [&json!(lost)]);
        m.delete_unused("p", &lost).await.unwrap();
        assert_eq!(volumes(&m).await.len(), 1);
        assert!(message(m.delete_unused("p", &lost)).await.contains("no such volume"));

        // Without the module: refused with a reason, at once, and nothing is forgotten.
        let socket = std::env::var("OXHIVE_TEST_VOLUMES").unwrap();
        m.use_volumes("/none".into());
        for text in [message(m.start(100)).await, message(m.add_disk(100, new_disk())).await, message(m.move_disk(100, 0, to("p"))).await] {
            assert!(text.contains("oxhive-volumes"), "{text}");
        }
        m.delete(100).await.unwrap();
        m.clean_leftovers().await;
        m.use_volumes(socket.into());
        assert_eq!(volumes(&m).await, [], "it was deleted when the module came back");
        m.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn goes_with_the_node_without_the_module() {
    for (lab, _) in labs().await {
        lab.0.add_disk(100, new_disk()).await.unwrap();
        lab.0.start(100).await.unwrap();
        lab.guest(2, "write -P 4 0 2M").await;
        lab.0.disconnect().await;
        let m = Lab::open(&lab.1);
        m.use_volumes(PathBuf::new());
        let tasks = Arc::new(crate::tasks::Tasks::load(lab.1.join("tasks.jsonl")));
        m.leave_with_node(&tasks, crate::manager::Limits { each: Duration::from_secs(3), all: Duration::from_secs(9) }).await;
        assert!(m.entry(100).unwrap().runtime().is_none());
        m.disconnect().await;
        let m = reopen(&lab);
        assert_eq!(volumes(&m).await.len(), 1);
        holds(&m, 100, 2, &[(0, 4), (1, 4), (2, 0)]).await;
        m.delete(100).await.unwrap();
        assert_eq!(volumes(&m).await, []);
        m.disconnect().await;
    }
}

/// All the devices belong to the same user, so only the confinement keeps them apart.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn a_confined_machine_reaches_its_volume_and_no_other() {
    use crate::confine::{Mode, sys::check_volume, tests::escape};
    for (lab, pool) in labs().await {
        let m = &lab.0;
        m.add_disk(100, new_disk()).await.unwrap();
        let settings = json!({ "name": "other", "cores": 1, "memory_mib": 64, "networks": [] });
        let other = m.create(None, serde_json::from_value(settings).unwrap(), vec![new_disk()]).await.unwrap();
        let (vm, vm2) = (m.entry(100).unwrap().vm(), m.entry(other).unwrap().vm());
        let (mine, other_disk) = (m.disk_file(&vm, 2).unwrap(), m.disk_file(&vm2, 0).unwrap());
        let real = |p: &Path| std::fs::canonicalize(p).unwrap();
        assert!(check_volume(&mine, &File::open(&mine).unwrap()).is_ok());
        let e = check_volume(&mine, &File::open(&other_disk).unwrap()).unwrap_err();
        assert!(e.to_string().contains("another volume"), "{e}");

        let program = escape();
        let ask = async |mode: Mode, reach: crate::confine::Reach, attempts: Vec<(&str, PathBuf)>| {
            let mut p = Program::new(&program, mode, reach);
            for (what, with) in &attempts {
                p.arg(what).arg(with);
            }
            let out = p.output().await.unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        let every = |p: &Path| ["read", "write", "size"].into_iter().flat_map(|a| [(a, p.to_path_buf()), (a, real(p))]).collect::<Vec<_>>();
        let reach = async || reach::images(&m.tools.templates, vec![mine.clone()], true).await.unwrap();
        let text = ask(Mode::Required, reach().await, every(&mine)).await;
        assert!(text.lines().count() == 6 && text.lines().all(|l| l.ends_with(" done")), "{pool:?}: {text}");
        let link = std::fs::read_link(&other_disk).unwrap();
        let mut foreign = every(&other_disk);
        foreign.extend([("read", link), ("list", "/dev".into()), ("list", mine.parent().unwrap().into()), ("read", "/dev/mapper/control".into())]);
        let text = ask(Mode::Required, reach().await, foreign).await;
        assert!(text.lines().count() == 10 && text.lines().all(|l| !l.ends_with(" done")), "{pool:?}: {text}");
        let text = ask(Mode::Off, reach().await, every(&other_disk)).await;
        assert!(text.lines().all(|l| l.ends_with(" done")), "nothing else stops it: {text}");
        // Only to read, as the disk of a template.
        let read = reach::images(&m.tools.templates, vec![mine.clone()], false).await.unwrap();
        let text = ask(Mode::Required, read, vec![("read", mine.clone()), ("size", mine.clone()), ("write", mine.clone())]).await;
        assert_eq!(text.lines().map(|l| l.ends_with(" done")).collect::<Vec<_>>(), [true, true, false], "{text}");
        // Its own disk says that it was made from the other one.
        qemu::img(&m.tools, ["rebase".as_ref(), "-u".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), "-b".as_ref(), other_disk.as_os_str(), mine.as_os_str()]).await.unwrap();
        assert!(!format!("{:?}", reach().await).contains(other_disk.to_str().unwrap()));

        // One that goes away, and a new one that gets its number while the first is still allowed.
        let make = async |n: &str| m.allot(&m.vm_dir(100), 5, n, 1, Some("p"), false).await.unwrap();
        let old = make("old").await;
        let (tools, dir) = (&m.tools, lab.1.join("apart"));
        std::fs::create_dir_all(&dir).unwrap();
        let qmp = crate::qmp::Endpoint::Unix(dir.join("q").to_str().unwrap().into());
        let mut p = Program::qemu(&Tools { confine: Mode::Required, ..tools.clone() }, reach::images(&tools.templates, vec![old.path.clone()], true).await.unwrap());
        p.args(["-machine", "none", "-accel", qemu::TRANSLATES, "-nodefaults", "-display", "none", "-qmp", &qemu::qmp_option(&qmp)]).kill_on_drop(true);
        let (mut child, _) = p.spawn().await.unwrap();
        let mut c = crate::qmp::Connection::default();
        let open = |p: &Path| json!({ "driver": "host_device", "node-name": "x", "filename": p });
        let was = real(&old.path);
        c.execute(&qmp, "blockdev-add", Some(open(&was))).await.unwrap();
        c.execute(&qmp, "blockdev-del", Some(json!({ "node-name": "x" }))).await.unwrap();
        drop(old);
        m.clean_leftovers().await;
        let mut new = vec![];
        for i in 0..8 {
            new.push(make(&format!("new{i}")).await);
            if real(&new[i].path) == was { break }
        }
        let same = new.iter().find(|n| real(&n.path) == was);
        assert!(same.is_some() || pool.kind == Kind::Zfs, "LVM gives the first free number");
        println!("{pool:?}: number used again: {}", same.is_some());
        for n in &new {
            let e = c.execute(&qmp, "blockdev-add", Some(open(&real(&n.path)))).await.unwrap_err();
            assert!(e.to_string().contains("Permission denied"), "{e}");
        }
        // Handed over, as when a disk is moved: QEMU gets that one and still not its name.
        let there = c.execute(&qmp, "add-fd", Some(json!({ "opaque": "x", "file": new[0].path, "direct": true }))).await.unwrap();
        // Opened as it was handed over, which QEMU looks at since 9.1.
        let mut handed = open(Path::new(there["filename"].as_str().unwrap()));
        handed["cache"] = json!({ "direct": true });
        c.execute(&qmp, "blockdev-add", Some(handed)).await.unwrap();
        let _ = c.execute(&qmp, "quit", None).await;
        child.wait().await.unwrap();
        drop(new);
        m.delete(other).await.unwrap();
        m.delete(100).await.unwrap();
        assert_eq!(volumes(m).await, []);
    }
}

// A guest that does nothing but write, 127 sectors at a time, each piece with its number.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".code16",
    ".globl oxhive_test_writer, oxhive_test_writer_end",
    "oxhive_test_writer:",
    "cli",
    "xorw %ax, %ax",
    "movw %ax, %ds",
    "movw %ax, %ss",
    "movw $0x7c00, %sp",
    "movb %dl, 0x600",
    "movw $0x1000, %ax",
    "movw %ax, %es",
    "cld",
    "xorw %di, %di",
    "movw $0x5a5a, %ax",
    "movw $0x7f80, %cx",
    "rep stosw",
    "movl $0x7f0010, 0x610",
    "movl $0x10000000, 0x614",
    "movl $2048, 0x618",
    "movl $0, 0x61c",
    "sti",
    "1:",
    "movl 0x618, %eax",
    "movl %eax, %es:0",
    "movw $0x610, %si",
    "movw $0x4300, %ax",
    "movb 0x600, %dl",
    "int $0x13",
    "jc 1b",
    "addl $127, 0x618",
    "jmp 1b",
    "oxhive_test_writer_end:",
    ".code64",
    options(att_syntax)
);

/// The machine is paused with nothing lost, goes on when there is room, and the rest of the node
/// knows why.
#[cfg(target_arch = "x86_64")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
async fn a_full_pool_pauses_the_machine() {
    unsafe extern "C" {
        static oxhive_test_writer: u8;
        static oxhive_test_writer_end: u8;
    }
    for (lab, pool) in labs_of(true).await {
        let m = lab.0.clone();
        // SAFETY: both labels are in the block above, in this order.
        let mut sector = unsafe {
            let (a, b) = (&raw const oxhive_test_writer, &raw const oxhive_test_writer_end);
            std::slice::from_raw_parts(a, b.offset_from(a) as usize).to_vec()
        };
        sector.resize(510, 0);
        sector.extend([0x55, 0xaa]);
        let raw = lab.1.join("boot");
        std::fs::write(&raw, sector).unwrap();
        let settings = json!({ "name": "writer", "cores": 1, "memory_mib": 64, "networks": [] });
        let id = m.create(None, serde_json::from_value(settings).unwrap(), vec![new_disk()]).await.unwrap();
        let disk = m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
        let out = std::process::Command::new("qemu-io").args(["-f", "qcow2", "-c", &format!("write -s {} 0 512", raw.display())]).arg(disk).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        // Something else that takes up room, to be deleted later.
        let ballast = m.allot(&m.vm_dir(id), 7, "ballast", 1, Some("p"), false).await.unwrap();
        let path = ballast.path.clone();
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let mut f = File::options().write(true).open(path).unwrap();
            (0..64).for_each(|_| f.write_all(&vec![7; 1 << 20]).unwrap());
            f.sync_all().unwrap();
        }).await.unwrap();

        let status = async || m.entry(id).unwrap().qmp("query-status", None).await.unwrap()["status"].as_str().unwrap().to_string();
        let at = async || {
            let v = m.entry(id).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "xp /1wx 0x618" }))).await.unwrap();
            u32::from_str_radix(v.as_str().unwrap().split("0x").last().unwrap().trim(), 16).unwrap()
        };
        let until_paused = async || {
            // It writes a sector at a time, which is slow in a node that is a machine itself. What cannot be is that it writes nothing and nobody says why.
            let (mut last, mut since) = (at().await, Instant::now());
            while status().await != "io-error" {
                let now = at().await;
                if now != last {
                    (last, since) = (now, Instant::now());
                }
                assert!(since.elapsed() < Duration::from_secs(90), "{pool:?}: it neither writes nor is paused, at {now}");
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        };
        m.start(id).await.unwrap();
        until_paused().await;
        let first = at().await;
        let l = location(&m).await;
        assert!(l["problem"].is_null() && l["warnings"].to_string().contains(" are free. When it fills up"), "{l}");
        let why = fault(&m.entry(id).unwrap().vm(), &m.entry(id).unwrap().qmp("query-block", None).await.unwrap(), &crate::qmp::Errors::new(), vec![], false, &Default::default()).unwrap().text;
        assert!(why.contains("no space left in location p for disk 0"), "{why}");

        drop(ballast);
        m.clean_leftovers().await;
        // ZFS gives the space back a little later.
        tokio::time::sleep(Duration::from_secs(12)).await;
        m.command(id, "cont").await.unwrap();
        until_paused().await;
        let last = at().await;
        assert!(last > first + 2048, "{pool:?}: it went from {first} to {last}");
        println!("{pool:?}: paused at sector {first}, and with more room at {last}");
        // What it had written is there, piece by piece, including the ones cut short.
        let e = m.entry(id).unwrap();
        e.qmp("quit", None).await.ok();
        m.stop(id).await.ok();
        let file = m.disk_file(&e.vm(), 0).unwrap();
        m.length(0, &file).await.unwrap();
        let out = lab.1.join("out.raw");
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), file.as_os_str(), out.as_os_str()]).await.unwrap();
        use std::os::unix::fs::FileExt;
        let f = File::open(&out).unwrap();
        let mut buf = vec![0; 127 * 512];
        for n in (2048..last).step_by(127) {
            f.read_exact_at(&mut buf, u64::from(n) * 512).unwrap();
            assert!(buf[..4] == n.to_le_bytes() && buf[4..].iter().all(|b| *b == 0x5a), "{pool:?}: sector {n} of {last}");
        }
        m.delete(id).await.unwrap();
        assert_eq!(volumes(&m).await, []);
    }
}
