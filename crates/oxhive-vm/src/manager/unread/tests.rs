use super::super::backup::tests::Lab;
use super::super::storage::tests::Drives;
use super::*;

fn no<T>(r: Result<T>) -> String {
    r.err().expect("it had to be refused").message
}

fn config_of(lab: &Lab) -> PathBuf {
    lab.0.vm_dir(100).join("config.json")
}

/// Its configuration with a change.
fn with(good: &[u8], change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut v = serde_json::from_slice(good).unwrap();
    change(&mut v);
    serde_json::to_vec(&v).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_one_that_cannot_be_read_waits() {
    let lab = Lab::new().await;
    let file = config_of(&lab);
    let good = std::fs::read(&file).unwrap();
    let settings = |name: &str| serde_json::from_value::<Settings>(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
    let other = lab.0.create(None, settings("other"), vec![]).await.unwrap();
    let bad = [
        (with(&good, |v| v["settings"]["secret"] = json!("hunter2")), "does not know: secret", "lab", 2),
        (with(&good, |v| v["settings"]["networks"][0]["mode"] = json!("tunnel")), "does not know: tunnel", "lab", 2),
        (with(&good, |v| v["disks"][1]["speed"] = json!(3)), "does not know: speed", "lab", 2),
        (with(&good, |v| v["settings"]["cores"] = json!("hunter2")), "not as this version", "lab", 2),
        (with(&good, |v| v["id"] = json!(200)), "the one of machine 200", "lab", 2),
        (good[..good.len() / 2].to_vec(), "damaged near line", "machine-100", 2),
        (vec![], "damaged near line", "machine-100", 2),
        (b"[]".to_vec(), "config.json", "machine-100", 2),
    ];
    for (bytes, why, name, disks) in bad {
        std::fs::write(&file, &bytes).unwrap();
        let m = Lab::open(&lab.1);
        let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
        let said = v["unread"]["why"].as_str().unwrap();
        assert!(said.contains(why) && !v["unread"].to_string().contains("hunter2"), "{said}");
        assert_eq!((v["settings"]["name"].as_str().unwrap(), v["status"].as_str().unwrap(), v["disks"].as_array().unwrap().len()), (name, "stopped", disks), "{v}");
        // Whatever is asked for, it is refused with the reason and nothing is written.
        for r in [
            no(m.start(100).await), no(m.delete(100).await), no(m.update(100, settings("x"), false).await), no(m.backup(100, false).await),
            no(m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await), no(m.resize_disk(100, 0, 5).await), no(m.add_disk(100, NewDisk { size_gib: 1, ..Default::default() }).await),
        ] {
            assert!(r.contains(why), "{r}");
        }
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        assert!((0..2).all(|i| disk_path(&m.vm_dir(100), i).exists()));
        // Its number is not given to another, and the rest works.
        let new = m.create(None, settings("new"), vec![]).await.unwrap();
        assert!(new != 100 && new != other);
        m.delete(new).await.unwrap();
        m.start(other).await.unwrap();
        m.stop(other).await.unwrap();
        // It comes back by itself, and only once it can be read.
        m.read_again().await;
        assert!(m.entry(100).unwrap().unread().is_some());
        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert!(m.entry(100).unwrap().unread().is_none());
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
        std::fs::write(&file, &good).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_runs_goes_on_and_can_be_switched_off() {
    let lab = Lab::new().await;
    let good = std::fs::read(config_of(&lab)).unwrap();
    lab.0.start(100).await.unwrap();
    let pid = lab.0.entry(100).unwrap().runtime().unwrap().pid;
    std::fs::write(config_of(&lab), with(&good, |v| v["settings"]["later"] = json!(1))).unwrap();
    let m = Lab::open(&lab.1);
    let e = m.entry(100).unwrap();
    m.adopt_one(&e).await;
    m.refresh(&e).await;
    let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
    assert!(v["status"] != "stopped" && v["unread"]["why"].is_string(), "{v}");
    assert_eq!(e.runtime().unwrap().pid, pid);
    assert!(m.probe(pid).is_some());
    m.read_again().await;
    m.stop(100).await.unwrap();
    assert!(m.probe(pid).is_none() && e.runtime().is_none());
    no(m.start(100).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn its_disks_count_as_in_use() {
    let d = Drives::new().await;
    let lab = &d.lab;
    // What was left of creating it, or that server would write its list over this one.
    lab.0.clean_leftovers().await;
    let good = std::fs::read(config_of(lab)).unwrap();
    // A place that cannot be understood may be anywhere.
    std::fs::write(config_of(lab), with(&good, |v| v["disks"][1]["place"] = json!([1]))).unwrap();
    std::fs::write(lab.1.join("leftovers.json"), r#"[{"location":null,"file":"vms/100/disk-0.qcow2"},{"location":null,"file":"vms/100/disk-9.qcow2"}]"#).unwrap();
    std::fs::write(lab.0.vm_dir(100).join("disk-9.qcow2"), b"x").unwrap();
    let m = Lab::open(&lab.1);
    m.clean_leftovers().await;
    assert!(disk_path(&m.vm_dir(100), 0).exists() && m.vm_dir(100).join("disk-9.qcow2").exists());
    assert!(no(m.remove_location("a").await).contains("machine 100 (lab)"));
    let base = m.create(None, serde_json::from_value(json!({ "name": "base", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap(), vec![]).await.unwrap();
    m.entry(base).unwrap().vm.write().unwrap().template = true;
    assert!(no(m.delete(base).await).contains("machine 100 (lab)"));
    std::fs::write(config_of(lab), &good).unwrap();
    m.read_again().await;
    m.remove_location("a").await.unwrap();
    m.delete(base).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn other_damaged_files_only_stop_their_machine() {
    let lab = Lab::new().await;
    let dir = lab.0.vm_dir(100);
    // Or that server would write its list over this one.
    lab.0.clean_leftovers().await;
    std::fs::write(lab.1.join("leftovers.json"), b"{").unwrap();
    assert!(Lab::open(&lab.1).entry(100).unwrap().unread().is_none());
    assert!(lab.1.join("leftovers.json.damaged").exists() && !lab.1.join("leftovers.json").exists());
    // A restore halfway: the new disks are in a folder that would be deleted if nobody asked for it.
    let hidden = lab.1.join("vms").join(format!("{}new", template::HIDDEN));
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("disk-0.qcow2"), b"the only one").unwrap();
    let moving = json!({ "id": "abc", "vm": { "id": 100, "settings": { "name": "lab", "later": 1 }, "disks": [] } }).to_string();
    let files = [
        (dir.join("swap.json"), json!({ "from": format!("{}new", template::HIDDEN), "later": 1 }).to_string()),
        (dir.join("swap.json"), "{".into()),
        (dir.join("runtime.json"), "{".into()),
        (dir.join("before/config.json"), "{".into()),
        (lab.1.join("protected/100.json"), "{".into()),
        (lab.1.join("moves/abc.json"), moving),
    ];
    for (file, bytes) in files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let m = Lab::open(&lab.1);
        let u = m.entry(100).unwrap().unread().unwrap_or_else(|| panic!("{} was passed over", file.display()));
        assert_eq!(u.file, file.display().to_string());
        no(m.start(100).await);
        m.read_again().await;
        assert_eq!(std::fs::read(&file).unwrap(), bytes.as_bytes(), "{}", file.display());
        assert!(hidden.join("disk-0.qcow2").exists() || !file.ends_with("swap.json"));
        if file.ends_with("abc.json") {
            // Neither yes nor no about what the other node asks.
            assert!(m.is_lost("abc"));
            m.read_again().await;
        }
        std::fs::remove_file(&file).unwrap();
        let _ = std::fs::remove_dir(dir.join("before"));
        if !file.ends_with("abc.json") {
            m.read_again().await;
        }
        assert_eq!(m.entry(100).unwrap().unread().is_some(), file.ends_with("abc.json"), "{}", file.display());
        // Those of the hidden folder were kept for as long as the file was there.
        std::fs::create_dir_all(&hidden).unwrap();
        std::fs::write(hidden.join("disk-0.qcow2"), b"the only one").unwrap();
    }
    Lab::open(&lab.1).start(100).await.unwrap();
}

#[tokio::test]
async fn a_migration_that_cannot_be_written_down_only_stops_its_machine() {
    let lab = Lab::new().await;
    let vm: Value = serde_json::from_slice(&std::fs::read(config_of(&lab)).unwrap()).unwrap();
    let file = lab.1.join("moves/abc.json");
    let record = json!({ "id": "abc", "node": "n", "stage": "received", "vm": vm, "live": true, "resume": false, "hooked": false, "runtime": null }).to_string();
    // Nobody can write where the new record goes first.
    std::fs::create_dir_all(lab.1.join("moves/abc.tmp")).unwrap();
    std::fs::write(&file, &record).unwrap();
    let m = Lab::open(&lab.1);
    let u = m.entry(100).unwrap().unread().expect("it waits");
    assert!(u.why.contains("cannot be written") && u.cure.contains("Free space"), "{u}");
    assert!(m.is_lost("abc"), "neither yes nor no to the other node");
    no(m.start(100).await);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), record);
    std::fs::remove_dir(lab.1.join("moves/abc.tmp")).unwrap();
    let m = Lab::open(&lab.1);
    assert!(!m.is_lost("abc"));
    assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap()["stage"], "refused");
}

#[tokio::test]
async fn high_availability_does_not_take_it_for_one_that_is_gone() {
    let lab = Lab::new().await;
    let identity = lab.0.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
    let good = std::fs::read(config_of(&lab)).unwrap();
    for bytes in [with(&good, |v| v["settings"]["later"] = json!(1)), b"{".to_vec()] {
        lab.0.ha.save(100, ha::Record { identity: identity.clone(), ..lab.0.record_of(&lab.0.entry(100).unwrap()) }).unwrap();
        std::fs::write(config_of(&lab), bytes).unwrap();
        let m = Lab::open(&lab.1);
        let v = m.ha_list()["machines"][0].clone();
        assert_eq!((&v["id"], &v["identity"], &v["state"]), (&json!(100), &json!(identity), &json!("moving")), "{v}");
        assert!(v["note"].as_str().unwrap().contains("config.json"), "{v}");
        assert_eq!(m.ha_can_start(100, &identity).await["yes"], false);
    }
}

/// Every file of a folder with what it has.
fn all_of(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.path().is_dir() {
            out.extend(all_of(&f.path()));
        } else {
            out.insert(f.path(), std::fs::read(f.path()).unwrap());
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn the_memory_of_one_that_cannot_be_read_waits_with_it() {
    let lab = Lab::new().await;
    let dir = lab.0.vm_dir(100);
    lab.0.start(100).await.unwrap();
    lab.0.snapshot_with_memory(100, "kept").await.unwrap();
    lab.0.suspend(100).await.unwrap();
    let good = std::fs::read(config_of(&lab)).unwrap();
    std::fs::write(config_of(&lab), with(&good, |v| v["settings"]["later"] = json!(1))).unwrap();
    // What would be cleaned if it could be read.
    std::fs::create_dir_all(dir.join("moments/half")).unwrap();
    std::fs::write(dir.join("moments/half/going.json"), r#"{"ran":true}"#).unwrap();
    std::fs::write(dir.join("memory/going.json"), r#"{"ran":true}"#).unwrap();
    let files = || (all_of(&dir.join("memory")), all_of(&dir.join("moments")));
    let had = files();
    assert!(had.0.len() == 3 && had.1.len() >= 3, "{:?}", had.1.keys());
    let m = Lab::open(&lab.1);
    m.adopt().await;
    let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
    assert!(v["unread"]["why"].is_string() && v["suspended"]["at"].is_u64(), "{v}");
    for r in [
        no(m.start(100).await), no(m.suspend(100).await), no(m.forget_memory(100).await), no(m.memory_check(100).await), no(m.snapshot_return(100, "kept").await),
        no(m.snapshot_with_memory(100, "more").await), no(m.snapshot_create(100, "more").await), no(m.snapshot_rollback(100, "kept").await), no(m.snapshot_delete(100, "kept").await),
    ] {
        assert!(r.contains("does not know: later"), "{r}");
    }
    m.read_again().await;
    assert!(files() == had);
    // Once it can be read it is a suspended machine, and it goes on.
    std::fs::write(config_of(&lab), &good).unwrap();
    m.read_again().await;
    assert!(!dir.join("moments/half").exists() && dir.join("moments/kept/ram").exists());
    assert!(m.entry(100).unwrap().is_suspended());
    m.start(100).await.unwrap();
    assert!(m.entry(100).unwrap().went_on().is_some() && !dir.join("memory").exists());
    // Written, and its QEMU still there: it does not go on by its own.
    m.disconnect().await;
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    for (f, b) in &had.0 {
        std::fs::write(f, b).unwrap();
    }
    std::fs::write(config_of(&lab), with(&good, |v| v["settings"]["later"] = json!(1))).unwrap();
    let m = Lab::open(&lab.1);
    m.adopt().await;
    for cmd in ["cont", "system_reset"] {
        assert!(no(m.command(100, cmd).await).contains("suspended"));
    }
    assert!(m.entry(100).unwrap().runtime().is_some());
    m.stop(100).await.unwrap();
    assert!(all_of(&dir.join("memory")) == had.0);
}

#[test]
fn a_version_says_all_that_it_understands() {
    let all = understood();
    for c in CHOICES {
        assert!(all.iter().filter(|w| w.starts_with(&format!("{c}="))).count() > 1 && all.contains(c), "{c}: {all:?}");
    }
    for w in ["name", "autostart.delay_secs", "networks.mode=user", "networks.mac", "networks.model=vmxnet3", "networks.forwards.guest", "disks.size_gib", "disks.place", "resources.cpu_limit", SERVICES, "folders.name", "folders.write", "suspended", "network-exits"] {
        assert!(all.contains(w), "{w}: {all:?}");
    }
    assert!(all.iter().all(|w| !w.contains(['?', ' ', ',']) && w.is_ascii()), "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_known_which_ones_an_earlier_version_would_not_read() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let now: Vec<String> = understood().into_iter().collect();
    assert_eq!(m.too_new_for(&now), Vec::<Value>::new(), "{}", std::fs::read_to_string(config_of(&lab)).unwrap());
    let s = Settings { resources: Some(serde_json::from_value(json!({ "importance": "critical" })).unwrap()), ..m.entry(100).unwrap().vm().settings };
    m.update(100, s, false).await.unwrap();
    assert!(m.too_new_for(&now).is_empty());
    for lost in ["resources", "resources.importance=critical"] {
        let before: Vec<String> = now.iter().filter(|w| *w != lost).cloned().collect();
        assert_eq!(m.too_new_for(&before), [json!({ "id": 100, "name": "lab" })], "{lost}");
    }
    let before: Vec<String> = now.iter().filter(|w| *w != "resources.importance=background" && !w.starts_with("folders")).cloned().collect();
    assert!(m.too_new_for(&before).is_empty());
    assert_eq!((m.exits_lost_by(&now).await, m.exits_lost_by(&[]).await), (Some(vec![]), Some(vec![])));
    // What is written beside is read, but does not count.
    let r = json!({ "importance": "critical", "network_limit": 100 });
    let s = Settings { resources: Some(serde_json::from_value(r).unwrap()), ..m.entry(100).unwrap().vm().settings };
    m.update(100, s, false).await.unwrap();
    assert!(m.plainer_for(&now).is_empty() && m.held_by(&now).is_empty());
    let few: Vec<String> = now.iter().filter(|w| !["resources.network_limit", "give_back"].contains(&w.as_str())).cloned().collect();
    assert!(m.too_new_for(&few).is_empty() && m.held_by(&few).is_empty());
    assert_eq!(m.plainer_for(&few), [json!({ "id": 100, "name": "lab" })]);

    m.entry(100).unwrap().vm.write().unwrap().settings.folders = Some(vec![crate::model::SharedFolder { name: "media".into(), write: false }]);
    assert!(m.too_new_for(&now).is_empty() && m.too_new_for(&before) == [json!({ "id": 100, "name": "lab" })]);
    // One that knows nothing of suspending would start it from its disks, and of folders would not read it.
    m.entry(100).unwrap().vm.write().unwrap().settings.folders = None;
    assert!(m.lost_by(&[]).is_empty());
    m.start(100).await.unwrap();
    m.suspend(100).await.unwrap();
    let only = |l: &[&str]| now.iter().filter(|w| !l.iter().any(|x| w.starts_with(x))).cloned().collect::<Vec<_>>();
    let one = json!({ "id": 100, "name": "lab" });
    assert_eq!((m.lost_by(&now), m.lost_by(&[]), m.lost_by(&only(&["suspended"]))), (vec![], vec![one.clone()], vec![one]));
    // With folders that wait for its next start, it waits there for both reasons.
    let next = Settings { folders: Some(vec![crate::model::SharedFolder { name: "media".into(), write: false }]), ..m.entry(100).unwrap().vm().settings };
    m.entry(100).unwrap().vm.write().unwrap().next = Some(next);
    let (neither, both) = (only(&["suspended", "folders"]), json!({ "id": 100, "name": "lab", "suspended": true }));
    assert_eq!((m.too_new_for(&neither), m.lost_by(&neither)), (vec![both], vec![]));
    assert_eq!((m.too_new_for(&only(&["folders"])), m.lost_by(&only(&["folders"]))), (vec![json!({ "id": 100, "name": "lab" })], vec![]));
}
