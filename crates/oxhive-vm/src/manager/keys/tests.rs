use super::super::backup::tests::Lab;
use super::super::storage::tests::{Drives, message};
use super::*;
use std::collections::BTreeMap;

const CHEAP: Cost = Cost { memory_kib: 64, passes: 1 };
const LONG: &str = "a long passphrase";

fn words() -> Opens {
    Opens::Passphrase { passphrase: LONG.into() }
}

/// This node opens them with a passphrase. Returns the paper.
pub async fn begin(m: &Arc<Manager>) -> Secret {
    let text = m.offer_recovery("me".into()).unwrap();
    m.begin_encryption("me", &text, words()).await.unwrap();
    Secret::parse(&text).unwrap()
}

/// As the guest would.
pub async fn guest(m: &Manager, id: u32, disk: usize, io: &str) {
    let line = format!("qemu-io disk{disk} \"{io}\"");
    let said = m.entry(id).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap();
    assert_eq!(said, "", "{line}");
}

/// What a stopped disk has in each MiB.
pub async fn holds(m: &Manager, id: u32, disk: usize, wanted: &[(usize, u8)]) {
    use std::io::{Read, Seek, SeekFrom};
    let drive = m.drives(&m.entry(id).unwrap().vm()).await.unwrap().remove(disk);
    assert!(drive.key.is_some());
    let raw = m.data.join(format!("{}.raw", crate::auth::random_hex(4).unwrap()));
    qemu::img_of(&m.tools, &drive, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), drive.path.as_os_str(), raw.as_os_str()]).await.unwrap();
    let mut f = File::open(&raw).unwrap();
    for (at, value) in wanted {
        let mut b = vec![0; 1 << 20];
        f.seek(SeekFrom::Start((at << 20) as u64)).unwrap();
        f.read_exact(&mut b).unwrap();
        assert!(b.iter().all(|x| x == value), "MiB {at} should hold {value}, not {}", b[0]);
    }
    std::fs::remove_file(raw).unwrap();
}

/// In a node that never saw it.
pub fn opens_elsewhere(dir: &Path, at: Place, paper: &Secret, head: tag::Head) {
    let Secret::Recovery(paper) = paper else { panic!() };
    std::fs::create_dir(dir).unwrap();
    let other = RecoveryKey::generate().unwrap();
    let mut ring = Ring::create(dir, How::Passphrase(&Secret::parse(LONG).unwrap(), CHEAP), &other.confirm(&other.reveal()).unwrap(), 1).unwrap();
    let tag = head.tag.unwrap();
    assert!(ring.disk(&tag).is_err());
    ring.adopt(at, paper).unwrap();
    ring.disk(&tag).unwrap();
}

fn disk(location: Option<&str>, encrypted: impl Into<Option<bool>>) -> NewDisk {
    NewDisk { size_gib: 1, location: location.map(Into::into), encrypted: encrypted.into(), ..Default::default() }
}

async fn machine(m: &Arc<Manager>, disks: Vec<NewDisk>) -> Result<u32> {
    let settings = json!({ "name": "locked", "cores": 1, "memory_mib": 64, "networks": [] });
    m.create(None, serde_json::from_value(settings).unwrap(), disks).await
}

fn file(m: &Manager, id: u32, disk: usize) -> PathBuf {
    m.disk_file(&m.entry(id).unwrap().vm(), disk).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_machine_lives_like_any_other() {
    let d = Drives::new().await;
    let m = d.lab.0.clone();
    assert!(message(machine(&m, vec![disk(None, true)])).await.contains("how this node opens"));
    let paper = begin(&m).await;
    assert!(message(machine(&m, vec![disk(None, true), disk(None, None)])).await.contains("Either all"));
    let id = machine(&m, vec![disk(None, true), disk(Some("a"), true)]).await.unwrap();
    m.start(id).await.unwrap();
    let e = m.entry(id).unwrap();
    // Nobody who looks at the processes sees a key.
    let line = std::fs::read(format!("/proc/{}/cmdline", e.runtime().unwrap().pid)).unwrap();
    let line = String::from_utf8_lossy(&line).into_owned();
    assert_eq!(line.matches("file=/dev/fd/").count(), 2, "{line}");
    for i in 0..2 {
        let key = m.drive(i, file(&m, id, i)).await.unwrap().key.unwrap();
        assert!(!line.contains(key.reveal().as_str()));
    }
    guest(&m, id, 0, "write -P 1 0 2M").await;
    guest(&m, id, 1, "write -P 0x5a 0 2M").await;
    m.snapshot_create(id, "on").await.unwrap();
    guest(&m, id, 0, "write -P 2 1M 2M").await;
    m.stop(id).await.unwrap();
    holds(&m, id, 0, &[(0, 1), (1, 2), (2, 2), (3, 0)]).await;
    holds(&m, id, 1, &[(1, 0x5a), (2, 0)]).await;
    // What is in the drive is not what was written.
    let raw = std::fs::read(file(&m, id, 1)).unwrap();
    assert!(raw.len() > 2 << 20 && !raw.windows(64).any(|w| w == [0x5a; 64]));

    m.snapshot_create(id, "off").await.unwrap();
    m.snapshot_rollback(id, "on").await.unwrap();
    holds(&m, id, 0, &[(0, 1), (1, 1), (2, 0)]).await;
    m.snapshot_rollback(id, "off").await.unwrap();
    holds(&m, id, 0, &[(1, 2)]).await;
    m.snapshot_delete(id, "on").await.unwrap();
    m.snapshot_delete(id, "off").await.unwrap();
    m.resize_disk(id, 0, 2).await.unwrap();
    m.start(id).await.unwrap();
    guest(&m, id, 0, "write -P 7 2000M 1M").await;
    m.resize_disk(id, 1, 2).await.unwrap();
    guest(&m, id, 1, "write -P 8 2001M 1M").await;

    // Another one while it runs, encrypted without saying it, and that key does not stay in QEMU either.
    assert!(message(m.add_disk(id, disk(None, false))).await.contains("Either all"));
    m.add_disk(id, disk(Some("b"), None)).await.unwrap();
    assert!(head(&file(&m, id, 2)).unwrap().unwrap().luks);
    guest(&m, id, 2, "write -P 9 0 1M").await;
    let objects = e.qmp("qom-list", Some(json!({ "path": "/objects" }))).await.unwrap().to_string();
    assert!(!objects.contains("key-disk2"), "{objects}");
    m.stop(id).await.unwrap();
    holds(&m, id, 0, &[(2000, 7)]).await;
    holds(&m, id, 1, &[(2001, 8)]).await;
    holds(&m, id, 2, &[(0, 9)]).await;

    // Taken out and put back, and never in a machine that is not encrypted.
    m.detach_disk(id, 2, true).await.unwrap();
    assert!(message(m.attach_disk(id, 2, Some(100))).await.contains("Either all"));
    assert!(message(m.add_disk(100, disk(None, true))).await.contains("Either all"));
    m.attach_disk(id, 2, None).await.unwrap();
    m.start(id).await.unwrap();
    m.stop(id).await.unwrap();

    // Another server opens them, and another node with the paper and the drive.
    m.storage.unlock().await;
    let again = Lab::open(&d.lab.1);
    again.open_encryption(LONG.into()).await.unwrap();
    holds(&again, id, 2, &[(0, 9)]).await;
    again.storage.unlock().await;
    drop(again);
    let own = d.root.0.join("b").join("oxhive-disks").join(m.storage.server_id());
    opens_elsewhere(&d.lab.1.join("elsewhere"), Place::Folder(&own), &paper, head(&file(&m, id, 2)).unwrap().unwrap());
    m.delete(id).await.unwrap();
    assert_eq!((d.count("a").await, d.count("b").await), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_keys_only_stop_what_needs_them() {
    let lab = Lab::new().await;
    begin(&lab.0).await;
    let id = machine(&lab.0, vec![disk(None, true)]).await.unwrap();
    let m = Lab::open(&lab.1);
    for text in [
        message(m.start(id)).await,
        message(m.snapshot_create(id, "x")).await,
        message(m.resize_disk(id, 0, 2)).await,
        message(m.add_disk(id, disk(None, None))).await,
        message(machine(&m, vec![disk(None, true)])).await,
    ] {
        assert!(text.contains("are closed"), "{text}");
    }
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
    // Damaged: the server starts all the same, and nobody makes others over them.
    std::fs::write(lab.1.join("keys/node.json"), "{").unwrap();
    let m = Lab::open(&lab.1);
    assert!(message(m.start(id)).await.contains("cannot be opened"));
    assert!(message(machine(&m, vec![disk(None, true)])).await.contains("cannot be opened"));
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
    m.delete(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_was_changed_for_another_is_not_used() {
    let lab = Lab::new().await;
    let m = &lab.0;
    begin(m).await;
    let id = machine(m, vec![disk(None, true)]).await.unwrap();
    let (locked, open, away) = (file(m, id, 0), file(m, 100, 0), lab.1.join("away"));
    // An open one in its place, where what is written could be read.
    std::fs::rename(&locked, &away).unwrap();
    std::fs::copy(&open, &locked).unwrap();
    assert!(message(m.start(id)).await.contains("should be encrypted"));
    // And the other way round.
    std::fs::copy(&away, &open).unwrap();
    assert!(message(m.start(100)).await.contains("does not say so"));
    // One that somebody else encrypted.
    let mut other = std::fs::read(&away).unwrap();
    let at = other.windows(4).position(|w| w == 0x4f78486bu32.to_be_bytes()).unwrap();
    other[at] ^= 1;
    std::fs::write(&locked, other).unwrap();
    assert!(message(m.start(id)).await.contains("not by Oxhive"));
    std::fs::rename(&away, &locked).unwrap();
    m.start(id).await.unwrap();
    m.stop(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_know_them_yet_says_so() {
    let d = Drives::new().await;
    let m = &d.lab.0;
    begin(m).await;
    let id = machine(m, vec![disk(None, true)]).await.unwrap();
    assert!(message(m.set_template(id, true)).await.contains("are encrypted, and"));
    assert!(m.entry(id).unwrap().vm().require_open("x").is_err() && m.entry(100).unwrap().vm().require_open("x").is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_copy_has_keys_of_its_own() {
    let d = Drives::new().await;
    let m = &d.lab.0;
    begin(m).await;
    let id = machine(m, vec![disk(None, true), disk(Some("a"), true)]).await.unwrap();
    m.start(id).await.unwrap();
    guest(m, id, 0, "write -P 3 0 2M").await;
    guest(m, id, 1, "write -P 4 5M 1M").await;
    m.stop(id).await.unwrap();
    assert!(message(m.clone_vm(id, serde_json::from_value(json!({ "name": "x", "linked": true })).unwrap())).await.contains("full copy"));
    let copy = m.clone_vm(id, serde_json::from_value(json!({ "name": "x", "locations": ["b"] })).unwrap()).await.unwrap();
    holds(m, copy, 0, &[(0, 3), (2, 0)]).await;
    holds(m, copy, 1, &[(4, 0), (5, 4)]).await;
    for i in 0..2 {
        let key = async |id| m.drive(i, file(m, id, i)).await.unwrap().key.unwrap().reveal().to_string();
        assert_ne!(key(id).await, key(copy).await);
    }
    m.start(copy).await.unwrap();
    m.stop(copy).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ways_of_opening_it() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let state = async |m: &Arc<Manager>| m.encryption().await.unwrap();
    assert_eq!(state(m).await["state"], "never");
    // Nobody but who saw the paper, and only with what it says.
    let text = m.offer_recovery("me".into()).unwrap();
    assert!(message(m.begin_encryption("other", &text, words())).await.contains("no longer valid"));
    assert!(m.begin_encryption("me", "oxhive-recovery-x", words()).await.is_err());
    assert!(m.begin_encryption("me", &text, Opens::Passphrase { passphrase: "x".into() }).await.is_err());
    assert_eq!(state(m).await["state"], "never");
    m.begin_encryption("me", &text, words()).await.unwrap();
    assert!(message(m.begin_encryption("me", &text, words())).await.contains("no longer valid"));
    let id = machine(m, vec![disk(None, true)]).await.unwrap();
    let v = state(m).await;
    assert_eq!((&v["state"], &v["by"], &v["machines"]), (&json!("open"), &json!("passphrase"), &json!([id])));
    m.try_recovery(text.clone()).await.unwrap();
    assert!(message(m.try_recovery(RecoveryKey::generate().unwrap().reveal().to_string())).await.contains("not the recovery key"));

    // There is no TPM service here, and what there was goes on.
    m.use_sealer(lab.1.join("none.sock"));
    assert!(message(m.change_opening(Opens::Tpm {})).await.contains("not running"));
    assert!(state(m).await["no_tpm"].as_str().unwrap().contains("not running"));
    // A file in the same drive as the disks.
    let key = lab.1.join("the-key");
    m.change_opening(Opens::File { path: key.clone() }).await.unwrap();
    assert!(message(machine(m, vec![disk(None, true)])).await.contains("protects from nothing"));
    let again = Lab::open(&lab.1);
    let kept = tokio::spawn(again.clone().keep_keys());
    for _ in 0..100 {
        if state(&again).await["state"] == "open" { break }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    kept.abort();
    again.start(id).await.unwrap();
    again.stop(id).await.unwrap();
    // The file is of no use after another change, and goes.
    m.change_opening(words()).await.unwrap();
    assert!(!key.exists());

    let again = Lab::open(&lab.1);
    assert!(again.open_encryption("another passphrase".into()).await.is_err());
    assert_eq!(state(&again).await["state"], "closed");
    again.open_encryption(text.clone()).await.unwrap();
    // Another paper: the one of before opens nothing any more.
    let new = again.offer_recovery("me".into()).unwrap();
    again.renew_recovery("me", &new).await.unwrap();
    assert_eq!(state(&again).await["behind"], json!([]));
    let last = Lab::open(&lab.1);
    assert!(last.open_encryption(text).await.is_err());
    last.open_encryption(new).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_starts_with_the_node_waits_for_its_keys() {
    let lab = Lab::new().await;
    begin(&lab.0).await;
    let id = machine(&lab.0, vec![disk(None, true)]).await.unwrap();
    let mut s = lab.0.entry(id).unwrap().vm().settings;
    s.autostart = serde_json::from_value(json!({})).unwrap();
    lab.0.update(id, s, false).await.unwrap();
    let _ = std::fs::remove_file(lab.1.join("autostart.json"));
    let m = Lab::open(&lab.1);
    let tasks = Arc::new(crate::tasks::Tasks::load(lab.1.join("tasks.jsonl")));
    let all = tokio::spawn(m.clone().autostart(tasks.clone()));
    let on = async |id: u32, seconds: u64| {
        for _ in 0..seconds * 5 {
            if m.entry(id).unwrap().runtime().is_some() { return true }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    };
    assert!(on(100, 60).await, "the others do not wait");
    assert!(!on(id, 3).await && m.is_waiting(id));
    m.open_encryption(LONG.into()).await.unwrap();
    assert!(on(id, 60).await);
    all.abort();
    m.stop(id).await.unwrap();
    m.stop(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_of_another_node_is_opened_with_its_paper() {
    let (d, other) = (Drives::new().await, Lab::new().await);
    let Secret::Recovery(paper) = begin(&d.lab.0).await else { panic!() };
    let paper = paper.reveal().to_string();
    let id = machine(&d.lab.0, vec![disk(Some("a"), true)]).await.unwrap();
    d.lab.0.start(id).await.unwrap();
    guest(&d.lab.0, id, 0, "write -P 6 0 1M").await;
    d.lab.0.stop(id).await.unwrap();
    let from = file(&d.lab.0, id, 0);

    // The drive, in another node that only has the paper.
    let m = &other.0;
    m.add_location("found", d.root.0.join("a").to_str().unwrap()).await.unwrap();
    let import = async || {
        std::fs::copy(&from, m.import_dir().join("found.qcow2")).unwrap();
        m.import_image("found.qcow2".into(), serde_json::from_value(json!({})).unwrap()).await
    };
    assert!(message(import()).await.contains("how this node opens"));
    begin(m).await;
    assert!(message(import()).await.contains("encrypted by another one"));
    let list = from.parent().unwrap().join("keys.json");
    let before = std::fs::read(&list).unwrap();
    assert!(message(m.learn_keys("found", RecoveryKey::generate().unwrap().reveal().to_string())).await.contains("opens nothing here"));
    assert_eq!(m.learn_keys("found", paper).await.unwrap(), 1);
    assert_eq!(std::fs::read(&list).unwrap(), before, "it is still of the other one");
    let id = import().await.unwrap();
    assert!(m.entry(id).unwrap().vm().encrypted() == Some(true));
    holds(m, id, 0, &[(0, 6), (1, 0)]).await;
    m.start(id).await.unwrap();
    m.stop(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn moves_an_encrypted_disk() {
    let d = Drives::new().await;
    let m = &d.lab.0;
    let paper = begin(m).await;
    let id = machine(m, vec![disk(None, true)]).await.unwrap();
    m.start(id).await.unwrap();
    guest(m, id, 0, "write -P 3 0 2M").await;
    m.stop(id).await.unwrap();
    // Stopped: the same key, that the drive where it is now can open by itself.
    let key = async || m.drive(0, file(m, id, 0)).await.unwrap().key.unwrap().reveal().to_string();
    let before = key().await;
    m.move_disk(id, 0, Some("a".into())).await.unwrap();
    assert_eq!(key().await, before);
    let own = d.root.0.join("a").join("oxhive-disks").join(m.storage.server_id());
    opens_elsewhere(&d.lab.1.join("elsewhere"), Place::Folder(&own), &paper, head(&file(m, id, 0)).unwrap().unwrap());
    // Running: another one.
    m.start(id).await.unwrap();
    for place in [Some("b"), None] {
        m.move_disk(id, 0, place.map(Into::into)).await.unwrap();
        guest(m, id, 0, "write -P 4 3M 1M").await;
    }
    assert_ne!(key().await, before);
    m.stop(id).await.unwrap();
    holds(m, id, 0, &[(0, 3), (1, 3), (2, 0), (3, 4)]).await;
    assert_eq!((d.count("a").await, d.count("b").await), (0, 0));
    m.start(id).await.unwrap();
    m.stop(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypts_a_machine_that_exists() {
    for on in [false, true] {
        let d = Drives::new().await;
        let m = &d.lab.0;
        m.start(100).await.unwrap();
        guest(m, 100, 0, "write -P 0x5a 0 2M").await;
        guest(m, 100, 1, "write -P 2 5M 1M").await;
        m.stop(100).await.unwrap();
        m.move_disk(100, 1, Some("a".into())).await.unwrap();
        assert!(message(m.encrypt_disks(100)).await.contains("how this node opens"));
        begin(m).await;
        m.snapshot_create(100, "x").await.unwrap();
        if on {
            m.start(100).await.unwrap();
        }
        assert!(message(m.encrypt_disks(100)).await.contains("has snapshots"));
        m.snapshot_delete(100, "x").await.unwrap();
        let old: Vec<_> = (0..2).map(|i| file(m, 100, i)).collect();
        m.encrypt_disks(100).await.unwrap();
        assert!(old.iter().all(|f| !f.exists()), "the open ones are gone");
        assert!(message(m.encrypt_disks(100)).await.contains("already encrypted"));
        if on {
            guest(m, 100, 0, "write -P 7 9M 1M").await;
            m.stop(100).await.unwrap();
        }
        assert!(m.entry(100).unwrap().vm().disks.iter().all(|d| d.encrypted));
        holds(m, 100, 0, &[(0, 0x5a), (1, 0x5a), (2, 0), (9, if on { 7 } else { 0 })]).await;
        holds(m, 100, 1, &[(5, 2), (6, 0)]).await;
        let raw = std::fs::read(file(m, 100, 0)).unwrap();
        assert!(!raw.windows(64).any(|w| w == [0x5a; 64]));
        assert_eq!(d.count("a").await, 1);
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }
}

/// The server falls when the machine is encrypted already and what it was before is still there.
#[tokio::test(flavor = "multi_thread")]
async fn the_open_copy_is_never_forgotten() {
    for list_lost in [false, true] {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.move_disk(100, 1, Some("a".into())).await.unwrap();
        begin(&m).await;
        let vm = m.entry(100).unwrap().vm();
        let old: Vec<_> = (0..2).map(|i| file(&m, 100, i)).collect();
        // Nobody deletes what is held, so this server gets no further than that.
        std::mem::forget(m.hold(Manager::spots_of(&vm).collect()).unwrap());
        let open = async |m: &Arc<Manager>| m.encryption().await.unwrap()["open_copies"].as_array().unwrap().iter().map(|c| (c["machine"].as_u64().unwrap(), PathBuf::from(c["file"].as_str().unwrap()))).collect::<Vec<_>>();
        assert!(open(&m).await.is_empty(), "it is still the disk");
        assert!(message(m.encrypt_disks(100)).await.contains("could not be deleted yet"));
        assert!(old.iter().all(|f| f.exists()) && m.entry(100).unwrap().vm().encrypted() == Some(true));
        let both: Vec<_> = old.iter().map(|f| (100, f.clone())).collect();
        assert_eq!(open(&m).await, both);
        m.disconnect().await;
        m.storage.unlock().await;
        if list_lost {
            std::fs::write(d.lab.1.join("leftovers.json"), "{").unwrap();
        }

        // One cannot be deleted, and the drive of the other is not there.
        let (aside, a, away) = (d.root.0.join("aside"), d.root.0.join("a"), d.root.0.join("away"));
        std::fs::rename(&old[0], &aside).unwrap();
        std::fs::create_dir(&old[0]).unwrap();
        std::fs::rename(&a, &away).unwrap();
        let second = Lab::open(&d.lab.1);
        assert_eq!(open(&second).await, both, "from the first moment, with the keys closed");
        second.clean_leftovers().await;
        assert_eq!(open(&second).await, both);

        let told = second.encryption().await.unwrap()["open_copies"].clone();
        assert_eq!((&told[0]["location"], &told[1]["location"]), (&Value::Null, &json!("a")));
        let given = second.open_copies_in("a");
        assert_eq!(given.len(), 1);
        second.return_open_copies(given).unwrap();
        assert_eq!(open(&second).await, both, "each one once");

        std::fs::rename(&away, &a).unwrap();
        std::fs::remove_dir(&old[0]).unwrap();
        std::fs::rename(&aside, &old[0]).unwrap();
        // A node tries it again and again: whoever has just let go of a location may still have its lock for an instant.
        let limit = Instant::now() + Duration::from_secs(10);
        second.clean_leftovers().await;
        while old.iter().any(|f| f.exists()) && Instant::now() < limit {
            tokio::time::sleep(Duration::from_millis(100)).await;
            second.clean_leftovers().await;
        }
        let left: Vec<_> = old.iter().filter(|f| f.exists()).collect();
        assert!(left.is_empty(), "deleted as soon as it can be: {left:?}, and its location: {:?}", second.ready(Some("a")).await.err().map(|e| e.message));
        assert!(open(&second).await.is_empty());
        second.open_encryption(LONG.into()).await.unwrap();
        holds(&second, 100, 0, &[(0, 0)]).await;
        holds(&second, 100, 1, &[(0, 0)]).await;
        second.disconnect().await;
        second.storage.unlock().await;
        assert!(open(&Lab::open(&d.lab.1)).await.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_of_encrypted_machines() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let newest = async || lab.newest().await["id"].as_str().unwrap().to_string();
    m.start(100).await.unwrap();
    guest(m, 100, 0, "write -P 1 0 2M").await;
    m.stop(100).await.unwrap();
    m.backup(100, false).await.unwrap();
    let plain = newest().await;
    assert_eq!(lab.newest().await["encrypted_disks"], false);
    begin(m).await;
    m.encrypt_disks(100).await.unwrap();
    assert_eq!(m.encryption().await.unwrap()["open_backups"], json!(["first"]));

    // Off.
    m.backup(100, false).await.unwrap();
    assert_eq!(lab.newest().await["encrypted_disks"], true);
    // On: what the guest had, and it overwrites meanwhile, waits in a file that cannot be read.
    m.start(100).await.unwrap();
    guest(m, 100, 0, "write -P 0x5a 0 4M").await;
    let e = m.entry(100).unwrap();
    let (address, _) = m.tap(&e).await.unwrap();
    guest(m, 100, 0, "write -P 9 0 4M").await;
    assert_eq!(tokio::task::spawn_blocking(move || super::super::backup::tests::read(&address, 0, 1 << 20)).await.unwrap(), 0x5a);
    let aside = crate::reach::aside(&m.vm_dir(100)).join("backup-0.tmp");
    let raw = std::fs::read(&aside).unwrap();
    assert!(raw.len() > 4 << 20 && !raw.windows(64).any(|w| w == [0x5a; 64]), "{}", raw.len());
    m.release(&e).await.unwrap();
    assert!(!aside.exists());
    // Twice, the second one only with what changed.
    m.backup(100, false).await.unwrap();
    guest(m, 100, 0, "write -P 7 8M 1M").await;
    m.backup(100, false).await.unwrap();
    let locked = newest().await;
    m.stop(100).await.unwrap();

    // As a new machine, with keys of its own.
    let id = m.restore_backup(locked.clone(), None, true, vec![]).await.unwrap();
    assert!(m.entry(id).unwrap().vm().disks.iter().all(|d| d.encrypted));
    holds(m, id, 0, &[(0, 9), (3, 9), (4, 0), (8, 7)]).await;
    m.start(id).await.unwrap();
    m.stop(id).await.unwrap();
    assert!(message(m.run_backup(locked.clone(), None, true, vec![], false, false)).await.contains("cannot run from a backup yet"));

    // Over the machine: never open again, even if the backup was.
    m.put_back(plain.clone(), vec![], false).await.unwrap();
    holds(m, 100, 0, &[(0, 1), (2, 0)]).await;
    m.go_back(100).await.unwrap();
    holds(m, 100, 0, &[(0, 9), (8, 7)]).await;
    m.put_back(plain.clone(), vec![0], false).await.unwrap();
    m.keep_restored(100).await.unwrap();
    holds(m, 100, 0, &[(0, 1), (8, 0)]).await;
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();

    // Without the keys it is said, and nothing is left halfway or open.
    let closed = Lab::open(&lab.1);
    let before = std::fs::read_dir(lab.1.join("vms")).unwrap().count();
    for text in [message(closed.backup(100, false)).await, message(closed.restore_backup(locked.clone(), None, true, vec![])).await, message(closed.put_back(plain, vec![], false)).await] {
        assert!(text.contains("are closed"), "{text}");
    }
    assert_eq!(std::fs::read_dir(lab.1.join("vms")).unwrap().count(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_machine_does_not_get_one_encrypted_disk() {
    let lab = Lab::new().await;
    let m = &lab.0;
    begin(m).await;
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
    m.encrypt_disks(100).await.unwrap();
    m.backup(100, false).await.unwrap();
    let b = lab.newest().await["id"].as_str().unwrap().to_string();
    // As if it had been restored from an open backup by hand.
    let mut vm = m.entry(100).unwrap().vm();
    for (i, d) in vm.disks.iter_mut().enumerate() {
        d.encrypted = false;
        m.create_image(&qemu::disk_path(&m.vm_dir(100), i), Some(d.size_gib << 30), None, None).await.unwrap();
    }
    m.save(&m.entry(100).unwrap(), vm).unwrap();
    assert!(message(m.put_back(b.clone(), vec![0], false)).await.contains("encrypt them first"));
    m.put_back(b, vec![], false).await.unwrap();
    assert_eq!(m.entry(100).unwrap().vm().encrypted(), Some(true));
    m.keep_restored(100).await.unwrap();
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
}

/// The code of this crate without its tests, by file.
fn sources() -> Vec<(String, String)> {
    fn look(dir: &Path, out: &mut Vec<PathBuf>) {
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() { look(&f, out) } else if f.extension().is_some_and(|x| x == "rs") && !f.ends_with("tests.rs") { out.push(f) }
        }
    }
    let (root, mut files) = (Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), vec![]);
    look(&root, &mut files);
    files.iter().map(|f| {
        let mut text = std::fs::read_to_string(f).unwrap();
        // The tests of each file are at its end.
        let end = ["mod tests {", "mod fake {"].iter().filter_map(|m| text.find(m)).min().unwrap_or(text.len());
        text.truncate(end);
        (f.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/"), text)
    }).collect()
}

/// What a version that cannot keep the memory of a machine answers. The methods of `Manager` with these names, when there
/// are, come before these, and then the test below tries them.
#[allow(dead_code)]
trait CannotYet {
    async fn suspend(&self, _: u32) -> Result<Option<String>> {
        Err(Error::bad(CANNOT_YET))
    }
    async fn snapshot_with_memory(&self, _: u32, _: &str) -> Result<Option<String>> {
        Err(Error::bad(CANNOT_YET))
    }
}

impl CannotYet for Arc<Manager> {}

const CANNOT_YET: &str = "this version cannot keep the memory of a machine";

/// The memory of a machine has the keys of its open disks: written to a drive that is not encrypted, it gives them away.
#[tokio::test(flavor = "multi_thread")]
async fn the_memory_of_an_encrypted_machine_is_never_kept() {
    let d = Drives::new().await;
    let m = &d.lab.0;
    begin(m).await;
    let id = machine(m, vec![disk(None, true)]).await.unwrap();
    m.start(id).await.unwrap();
    for said in [m.suspend(id).await, m.snapshot_with_memory(id, "one").await] {
        let why = said.expect_err("its memory was kept").message;
        assert!(why == CANNOT_YET || why.contains("are encrypted, and its memory"), "{why}");
    }
    assert!(m.entry(id).unwrap().runtime().is_some());
    // Nor what does not know yet what to do with its disks.
    if cfg!(target_os = "linux") {
        let new = serde_json::from_value(json!({ "name": "copy" })).unwrap();
        assert!(m.copy_running(id, new, false).await.unwrap_err().message.contains("are encrypted"));
    }
    let file = || serde_json::from_value(json!({ "format": "raw" })).unwrap();
    assert!(m.export(id, file()).await.unwrap_err().message.contains("are encrypted"));
    m.stop(id).await.unwrap();
    assert!(m.export(id, file()).await.unwrap_err().message.contains("are encrypted"));

    // Nor is a machine encrypted that has memory kept from when it was open: it would come back to disks that are others.
    for suspended in [true, false] {
        let id = machine(m, vec![disk(None, false)]).await.unwrap();
        m.start(id).await.unwrap();
        match if suspended { m.suspend(id).await } else { m.snapshot_with_memory(id, "one").await } {
            Ok(_) => assert!(m.encrypt_disks(id).await.is_err(), "suspended: {suspended}"),
            Err(e) => assert_eq!(e.message, CANNOT_YET),
        }
        if m.entry(id).unwrap().runtime().is_some() {
            m.stop(id).await.unwrap();
        }
    }
}

/// The same for the places that the test above does not reach: going on with a memory that was kept, or another way of writing it.
#[test]
fn whatever_keeps_memory_asks_whether_the_disks_are_encrypted() {
    const ASKS: &str = "require_memory_not_kept";
    for (file, text) in sources() {
        // Only this one sends it to another node, which is refused by itself.
        let writes = text.lines().any(|l| l.contains("\"migrate\"") && l.contains("\"uri\"")) || ["savevm", "snapshot-save", "dump-guest-memory"].iter().any(|c| text.contains(&format!("\"{c}")));
        assert!(!writes || file == "manager/migrate.rs" || text.contains(ASKS), "{file} writes the memory of a machine down without asking {ASKS}()");
        for name in ["copy_objections", "wake_objections", "return_objections"] {
            if let Some(at) = text.find(&format!("fn {name}(")) {
                let body = &text[at..];
                let body = &body[..body.find("\n    }\n").unwrap_or(body.len())];
                assert!(body.contains(ASKS), "{file}: {name}() has to ask {ASKS}()");
            }
        }
    }
}

/// If nobody says the format of an image, QEMU guesses it by its contents, which somebody else wrote: it would then be read by any of the
/// drivers that it has, also those that nobody uses, or open the files that its header names.
#[test]
fn nobody_lets_qemu_guess_a_format() {
    let (mut tools, mut drives) = (0, 0);
    for (file, text) in sources() {
        let lines: Vec<_> = text.lines().collect();
        for (i, l) in lines.iter().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
            let near = |from: usize, to: usize, words: &[&str]| lines[from..to.min(lines.len())].iter().any(|l| words.iter().any(|w| l.contains(w)));
            if l.contains("Program::new(&") && l.contains("tools.img") {
                tools += 1;
                assert!(near(i, i + 4, &["img_args("]) || near(i.saturating_sub(4), i, &["require_format("]), "{file}: this qemu-img starts without looking whether it was told the formats: {l}");
            }
            if l.contains("Program::new(&") && l.contains("tools.nbd()") {
                tools += 1;
                assert!(near(i, i + 8, &["&image_of("]), "{file}: this qemu-nbd is not told the format: {l}");
            }
            if l.contains("opt(\"drive\"") || l.contains("drive_add ") || l.contains("\"if=") {
                drives += 1;
                assert!(["format=raw", "format=qcow2", "disk_drive(", "disk_drive_live("].iter().any(|w| l.contains(w)), "{file}: this drive does not say its format: {l}");
            }
        }
    }
    assert!(tools >= 6 && drives >= 6, "this no longer looks at what opens the images: {tools}, {drives}");
}

/// Without KVM a QEMU translates, also one that starts no machine, and then it does not begin if it is not told how (docs/CONFINEMENT.md).
#[test]
fn every_qemu_is_told_how_it_may_translate() {
    let mut seen = 0;
    for (file, text) in sources() {
        // That of a machine says how elsewhere, for each way that the node has.
        for l in text.lines().filter(|l| l.contains("\"-nodefaults\"") && !l.contains("a.push(")) {
            seen += 1;
            assert!(l.contains("\"-accel\", qemu::TRANSLATES") || l.contains("accel=kvm"), "{file}: {l}");
        }
    }
    assert!(seen >= 4, "this no longer looks at how the helpers start: {seen}");
}

/// What opens a disk, or asks QEMU to. A line with one of these needs a case in the document.
const OPENS: [&str; 22] = [
    "qemu::img", "img_of(", "img_with(", "tools.img", "\"blockdev-add\"", "\"blockdev-mirror\"", "\"blockdev-backup\"", "\"drive-mirror\"", "\"drive-backup\"", "drive_add",
    "\"nbd-server-start\"", "Program::qemu", "create_image(", "self.drive(", "self.drives(", "self.drives_from(", "self.drive_from(", "open_disk(", "open_volume(", "qemu-nbd", "qcow2::", "template::backing",
];

#[test]
fn every_place_that_opens_a_disk_has_its_case_written() {
    let mut seen = BTreeMap::new();
    for (name, text) in sources() {
        let is_one = |l: &&str| {
            let l = l.trim_start();
            !l.starts_with("//") && !l.contains("fn ") && !l.starts_with("use ") && !l.contains(") use ") && OPENS.iter().any(|o| l.contains(o))
        };
        let count = text.lines().filter(is_one).count();
        if count > 0 {
            seen.insert(name, count);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let doc = std::fs::read_to_string(root.join("../../docs/ENCRYPTION.md")).unwrap();
    let table = doc.split("## Every place that opens a disk").nth(1).expect("the table is gone");
    let written: BTreeMap<String, usize> = table.lines().filter_map(|l| {
        let mut cells = l.split('|').skip(1).map(str::trim);
        Some((cells.next()?.strip_prefix('`')?.strip_suffix('`')?.into(), cells.next()?.parse().ok()?))
    }).collect();
    let differ: Vec<_> = seen.keys().chain(written.keys()).filter(|k| seen.get(*k) != written.get(*k)).map(|k| format!("{k}: {:?} in the code, {:?} written", seen.get(k), written.get(k))).collect();
    assert!(differ.is_empty(), "Something else opens a disk, or no longer does. Make it work with an encrypted one or refuse it, and then write its case in docs/ENCRYPTION.md:\n{}", differ.join("\n"));
}
