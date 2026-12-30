use super::backup::tests::Lab;
use super::*;
use futures_util::future::{BoxFuture, join_all};
use futures_util::FutureExt;

/// Everything that changes a machine waits for its turn, and meanwhile the machine is deleted and
/// its number given to another one: what was asked was not for that one.
#[tokio::test(flavor = "multi_thread")]
async fn the_node_is_known_from_the_first_moment() {
    let lab = Lab::new().await;
    // Nobody has looked at how much it works yet.
    let n = lab.0.node();
    assert!(n["cores"].as_u64() > Some(0) && n["memory_total"].as_u64() > Some(0), "{n}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_waited_for_an_old_entry_does_not_touch_the_machine_that_has_its_number() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let drive = lab.1.with_extension("drive");
    std::fs::create_dir(&drive).unwrap();
    m.add_location("fast", drive.to_str().unwrap()).await.unwrap();
    let old = m.entry(100).unwrap();
    let settings = |name: &str| serde_json::from_value::<Settings>(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
    let disk = NewDisk { size_gib: 1, ..Default::default() };
    let turn = old.op.lock().await;
    let mut all: Vec<(&str, BoxFuture<Result<()>>)> = vec![
        ("delete", m.delete(100).boxed()),
        ("update", m.update(100, settings("changed"), false).boxed()),
        ("update later", m.update(100, settings("changed"), true).boxed()),
        ("add_disk", m.add_disk(100, disk.clone()).boxed()),
        ("resize_disk", m.resize_disk(100, 0, 2).boxed()),
        ("change_bus", m.change_bus(100, 0, crate::model::Bus::Sata).boxed()),
        ("start", m.start(100).boxed()),
        ("stop", m.stop(100).boxed()),
        ("shutdown", m.shutdown(100).boxed()),
        ("reboot", m.reboot(100).boxed()),
        ("command", m.command(100, "cont").boxed()),
        ("snapshots", m.snapshots(100).map(|r| r.map(drop)).boxed()),
        ("snapshot_create", m.snapshot_create(100, "x").map(|r| r.map(drop)).boxed()),
        ("snapshot_rollback", m.snapshot_rollback(100, "x").boxed()),
        ("snapshot_delete", m.snapshot_delete(100, "x").boxed()),
        ("set_template", m.set_template(100, true).boxed()),
        ("set_guest", m.set_guest(100, None).boxed()),
        ("clone_vm", m.clone_vm(100, serde_json::from_value(json!({ "name": "copy", "linked": true })).unwrap()).map(|r| r.map(drop)).boxed()),
        ("set_security", m.set_security(100, false, false).boxed()),
        ("set_folders", m.set_folders(100, vec![]).boxed()),
        ("move_disk", m.move_disk(100, 0, Some("fast".into())).boxed()),
        ("trim", m.trim(100).map(|r| r.map(drop)).boxed()),
        ("keep_restored", m.keep_restored(100).boxed()),
        ("go_back", m.go_back(100).boxed()),
        ("connect_isolated", m.connect_isolated(100).boxed()),
        ("give_device", m.give_device(100, "usb:0951:1666:serial:A".parse().unwrap(), false).boxed()),
        ("change_device", m.change_device(100, 2, true).boxed()),
        ("take_device", m.take_device(100, 2).boxed()),
        ("claim_backups", m.claim_backups(100).boxed()),
    ];
    for (what, f) in &mut all {
        assert!(f.now_or_never().is_none(), "{what} did not wait");
    }
    // As the first deletion leaves it.
    m.vms.write().unwrap().remove(&100);
    std::fs::remove_dir_all(m.vm_dir(100)).unwrap();
    let new = m.create(Some(100), settings("new"), vec![disk.clone(), disk]).await.unwrap();
    assert_eq!(new, 100);
    let look = || {
        let mut files: Vec<_> = std::fs::read_dir(m.vm_dir(100)).unwrap().map(|f| f.unwrap().file_name()).collect();
        files.sort();
        (std::fs::read(m.vm_dir(100).join("config.json")).unwrap(), files)
    };
    let before = look();
    drop(turn);
    let (names, work): (Vec<_>, Vec<_>) = all.into_iter().unzip();
    for (what, r) in names.iter().zip(join_all(work).await) {
        let e = r.expect_err(what);
        assert_eq!(e.message, "Machine 100 does not exist", "{what}");
        assert!(m.entry(100).is_ok(), "{what}");
    }
    assert!(before == look(), "the new machine changed");
    let e = m.entry(100).unwrap();
    assert!(e.runtime().is_none() && !Arc::ptr_eq(&e, &old) && e.vm().settings.name == "new");
    assert_eq!(m.entries().len(), 1);
    let _ = std::fs::remove_dir_all(drive);
}

/// Each one is heard as done, and what is read meanwhile is always whole.
#[test]
fn those_that_write_a_file_at_once_do_not_break_it() {
    let dir = std::env::temp_dir().join(format!("oxhive-write-{}", crate::auth::random_hex(6).unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("list.json");
    write_atomic(&file, &[0; 9]).unwrap();
    std::thread::scope(|s| {
        for n in 1..=8_u8 {
            let file = &file;
            s.spawn(move || {
                for _ in 0..25 {
                    write_atomic(file, &vec![n; usize::from(n) * 50_000]).unwrap();
                    let b = std::fs::read(file).unwrap();
                    assert!(b.iter().all(|x| *x == b[0]) && b.len() == usize::from(b[0]) * 50_000, "{} bytes", b.len());
                }
            });
        }
    });
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_write_that_hangs_only_stops_its_own_file_and_not_for_ever() {
    let dir = std::env::temp_dir().join(format!("oxhive-hangs-{}", crate::auth::random_hex(6).unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let tmp = dir.join("hangs.tmp");
    let hangs = Writing::new(tmp.clone(), Duration::ZERO).unwrap();
    write_atomic(&dir.join("other.json"), b"x").unwrap();
    assert!(Writing::new(tmp, Duration::from_millis(50)).is_err());
    drop(hangs);
    write_atomic(&dir.join("hangs.json"), b"x").unwrap();
    assert!(!WRITING.0.lock().unwrap().iter().any(|p| p.starts_with(&dir)), "nobody writes there now");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_log_of_a_machine_that_runs_keeps_only_its_end() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("oxhive-log-{}", crate::auth::random_hex(6).unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("qemu.log");
    shorten(&path).expect("one that is not there is nothing");
    std::fs::write(&path, "of the last start").unwrap();
    // Whoever writes has it open all the time.
    let mut log = new_log(&path).unwrap();
    let line = |n: u32| format!("complaint number {n}, and some more so that it fills up\n");
    log.write_all(line(0).as_bytes()).unwrap();
    shorten(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), line(0), "a short one stays as it is");
    let last = 100_000;
    (1..=last).for_each(|n| log.write_all(line(n).as_bytes()).unwrap());
    shorten(&path).unwrap();
    log.write_all(line(last + 1).as_bytes()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.len() < 300 << 10 && text.starts_with("(what it said before") && !text.contains('\0'), "{}", text.len());
    assert!(text.ends_with(&(line(last) + &line(last + 1))) && text.lines().skip(1).all(|l| l.starts_with("complaint")));
    std::fs::remove_dir_all(dir).unwrap();
}
