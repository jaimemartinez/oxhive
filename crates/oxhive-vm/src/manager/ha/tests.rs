//! Two managers with a data folder each and one location that both see, and real QEMUs with
//! nothing to boot.

use super::*;
use crate::manager::backup::tests::Lab;
use crate::devices::with_a_device;
use crate::manager::backup::{Job, Occupied};
use crate::manager::known::lab::{Cluster, Seat};
use crate::manager::tags::lab::{accept, counts, follow};
use crate::model::{Bus, NewDisk};

struct Pair {
    root: PathBuf,
    a: Arc<Manager>,
    b: Arc<Manager>,
}

const VM: u32 = 100;

/// What a person does on a node once it is known that a machine can start there, and before it does.
type Person = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;
static PEOPLE: Mutex<BTreeMap<PathBuf, Person>> = Mutex::new(BTreeMap::new());

pub(super) async fn meanwhile(data: &Path) {
    let person = PEOPLE.lock().unwrap().remove(data);
    if let Some(p) = person {
        p.await;
    }
}

/// Data folders whose disks count as being on a network drive.
static FAR: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

pub(super) fn is_far(data: &Path) -> bool {
    FAR.lock().unwrap().iter().any(|d| d == data)
}

/// Data folders whose QEMUs do not answer. With `true` they advance. With `false` their drive hangs, and they do not
/// end either when they are told to.
static PRETENDED: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

pub(in crate::manager) fn pretended(data: &Path) -> Option<bool> {
    PRETENDED.lock().unwrap().get(data).copied()
}

fn pretend(m: &Manager, what: Option<bool>) {
    let mut all = PRETENDED.lock().unwrap();
    match what {
        Some(advances) => drop(all.insert(m.data.clone(), advances)),
        None => drop(all.remove(&m.data)),
    }
}

/// Data folders whose guards are asked late to let go of their machines.
static SLOW_TO_LET_GO: Mutex<BTreeMap<PathBuf, Duration>> = Mutex::new(BTreeMap::new());

pub(super) async fn before_letting_go(data: &Path) {
    let wait = SLOW_TO_LET_GO.lock().unwrap().get(data).copied();
    if let Some(w) = wait {
        tokio::time::sleep(w).await;
    }
}

fn lets_go_late(m: &Manager, wait: Option<Duration>) {
    let mut all = SLOW_TO_LET_GO.lock().unwrap();
    match wait {
        Some(w) => drop(all.insert(m.data.clone(), w)),
        None => drop(all.remove(&m.data)),
    }
}

async fn past(when: u64) {
    while guard::now() < when {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

impl Pair {
    /// Machine 100 is on `a`, with its disk in the location that `b` calls by another name.
    async fn new(firmware: &str) -> Self {
        let root = std::env::temp_dir().join(format!("oxhive-pair-{}", crate::auth::random_hex(6).unwrap()));
        for d in ["a", "b", "shared"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let p = Self { a: Lab::open(&root.join("a")), b: Lab::open(&root.join("b")), root };
        let shared = p.root.join("shared");
        p.a.add_location("nas", shared.to_str().unwrap()).await.unwrap();
        p.b.add_location("store", shared.to_str().unwrap()).await.unwrap();
        p.create(json!({ "name": "web", "cores": 1, "memory_mib": 64, "networks": [], "firmware": firmware, "autostart": {} }), Some("nas")).await;
        p
    }

    async fn create(&self, settings: Value, location: Option<&str>) {
        let disk = NewDisk { size_gib: 1, bus: Bus::Virtio, location: location.map(Into::into), encrypted: None };
        self.a.create(None, serde_json::from_value(settings).unwrap(), vec![disk]).await.unwrap();
    }

    fn identity(&self) -> String {
        self.a.ha_list()["machines"][0]["identity"].as_str().unwrap().into()
    }

    /// Protected on `a`, and off: `b` can start it.
    async fn left(&self) -> String {
        let id = self.identity();
        self.a.start(VM).await.unwrap();
        self.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
        self.a.ha_stop(VM, None, 1).await.unwrap();
        id
    }

    async fn io(m: &Manager, line: &str) {
        let line = format!("qemu-io disk0 \"{line}\"");
        m.entry(VM).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap();
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        for m in [&self.a, &self.b] {
            for rt in m.entries().iter().filter_map(|e| e.runtime()) {
                // SAFETY: no pointers; a QEMU of this test.
                unsafe { libc::kill(rt.pid as i32, libc::SIGKILL) };
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn state(m: &Manager) -> Value {
    m.ha_list()["machines"][0].clone()
}

async fn until(what: &str, f: impl AsyncFn() -> bool) {
    for _ in 0..300 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

async fn is_off(m: &Manager) -> bool {
    m.refresh(&m.entry(VM).unwrap()).await;
    m.entry(VM).unwrap().runtime().is_none()
}

fn said<T: std::fmt::Debug>(r: Result<T>) -> String {
    r.unwrap_err().message
}

#[tokio::test(flavor = "multi_thread")]
async fn one_without_memory_is_a_crash_that_says_so() {
    let p = Pair::new("bios").await;
    let (m, id, e) = (&p.a, p.identity(), p.a.entry(VM).unwrap());
    let kill = async || {
        // SAFETY: no pointers; a QEMU of this test.
        unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGKILL) };
        until("it is off", async || is_off(m).await).await;
    };
    m.ha_start(VM, &id, 1, guard::now() + 60_000).await.unwrap();
    kill().await;
    assert!(state(m)["why"] == "crashed" && state(m)["starved"].is_null(), "{}", state(m));
    // The proof comes afterwards.
    m.starved_late(&e, By::Node);
    let s = state(m);
    assert!(s["why"] == "crashed" && s["starved"] == true && s["note"].as_str().unwrap().contains("ran out of memory"), "{s}");
    let saved = std::fs::read_to_string(p.root.join(format!("a/protected/{VM}.json"))).unwrap();
    assert!(saved.contains(r#""starved":true"#) || saved.contains(r#""starved": true"#), "it outlives the server: {saved}");
    // The next one is another matter, and what it is told late does not reach it.
    m.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    m.starved_late(&e, By::Node);
    kill().await;
    assert!(state(m)["why"] == "crashed" && state(m)["starved"].is_null(), "{}", state(m));
}

/// Starts it on `a` with a guest that writes, and its drive gives an error.
async fn fails(p: &Pair) {
    with_a_guest(p).await;
    p.a.ha_start(VM, &p.identity(), 1, guard::now() + 120_000).await.unwrap();
    its_drive_fails(p).await;
}

/// One that writes all the time, in the disk that it has on `a`.
async fn with_a_guest(p: &Pair) {
    use crate::manager::migrate::tests::GUEST;
    use std::os::unix::fs::FileExt;
    let (m, e) = (&p.a, p.a.entry(VM).unwrap());
    let (raw, disk) = (p.root.join("boot.raw"), m.disk_file(&e.vm(), 0).unwrap());
    let f = std::fs::File::create(&raw).unwrap();
    f.write_all_at(&GUEST, 0).unwrap();
    f.write_all_at(&[0x55, 0xaa], 510).unwrap();
    f.set_len(1 << 30).unwrap();
    qemu::img(&m.tools, ["convert".as_ref(), "-n".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
}

async fn its_drive_fails(p: &Pair) {
    let (m, e) = (&p.a, p.a.entry(VM).unwrap());
    e.qmp("stop", None).await.unwrap();
    let device = e.block_devices(1).await.unwrap().remove(0);
    e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "fails", "image": device.node,
        "inject-error": [{ "event": "none", "iotype": "write", "errno": 5, "once": true, "immediately": false }] }))).await.unwrap();
    e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "fails" }))).await.unwrap();
    e.qmp("cont", None).await.unwrap();
    until("its drive fails", async || e.failed_drive().await.unwrap().is_some()).await;
    m.refresh(&e).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_whose_drive_failed_is_ended_and_waits_for_its_order() {
    let p = Pair::new("bios").await;
    let (m, id, e) = (&p.a, p.identity(), p.a.entry(VM).unwrap());
    fails(&p).await;
    assert!(m.view(VM).unwrap().problem.unwrap().contains("started without asking anybody"));
    // While its location does not answer it stays as it is: it would not start anywhere.
    let shared = p.root.join("shared");
    std::fs::rename(&shared, p.root.join("away")).unwrap();
    m.renew_failed();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!is_off(m).await);
    std::fs::rename(p.root.join("away"), &shared).unwrap();
    until("it is ended", async || {
        m.renew_failed();
        is_off(m).await
    })
    .await;
    assert_eq!(state(m)["why"], "crashed", "so it is started again as any other that stops by itself");
    m.ha_start(VM, &id, 2, guard::now() + 120_000).await.unwrap();
    assert!(!m.vm_dir(VM).join("drive-failed.json").exists());
    m.refresh(&e).await;
    assert_eq!(m.view(VM).unwrap().status, "running");
    m.ha_stop(VM, None, 2).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_other_node_looks_at_the_disks_that_failed_on_the_first_one() {
    use std::os::unix::fs::FileExt;
    let p = Pair::new("bios").await;
    let id = p.identity();
    fails(&p).await;
    until("it is ended", async || {
        p.a.renew_failed();
        is_off(&p.a).await
    })
    .await;
    // The drive forgot which places are in use.
    let file = p.a.disk_file(&p.a.entry(VM).unwrap().vm(), 0).unwrap();
    let disk = std::fs::File::options().read(true).write(true).open(file).unwrap();
    let word = |at: u64| { let mut b = [0; 8]; disk.read_exact_at(&mut b, at).unwrap(); u64::from_be_bytes(b) };
    disk.write_all_at(&[0; 512], word(word(48))).unwrap();
    let why = p.b.ha_start(VM, &id, 2, guard::now() + 120_000).await.unwrap_err().message;
    assert!(why.contains("Disk 0 is damaged since its drive gave an error"), "{why}");
    let e = p.b.entry(VM).unwrap();
    assert!(e.runtime().is_none() && e.failed_disks()[0].contains(&0), "and there it can be repaired");
    p.b.repair_disks(VM, None, false).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 120_000).await.unwrap();
    assert!(e.failed.lock().unwrap().is_none());
    // Nor does the next one look at them for nothing.
    p.b.publish(&e, 3).await.unwrap();
    p.b.ha_stop(VM, None, 3).await.unwrap();
    p.a.ha_start(VM, &id, 4, guard::now() + 120_000).await.unwrap();
    assert!(p.a.entry(VM).unwrap().failed.lock().unwrap().is_none());
}

/// What a drive may forget: which places of the disk on `a` are in use.
fn forgets(p: &Pair) {
    use std::os::unix::fs::FileExt;
    let file = p.a.disk_file(&p.a.entry(VM).unwrap().vm(), 0).unwrap();
    let disk = std::fs::File::options().read(true).write(true).open(file).unwrap();
    let word = |at: u64| { let mut b = [0; 8]; disk.read_exact_at(&mut b, at).unwrap(); u64::from_be_bytes(b) };
    disk.write_all_at(&[0; 512], word(word(48))).unwrap();
}

/// No other node would have its keys. Whichever of the two comes first, the other is refused with its reason.
#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_machine_is_not_protected_nor_a_protected_one_encrypted() {
    let p = Pair::new("bios").await;
    let (m, id, e, soon) = (&p.a, p.identity(), p.a.entry(VM).unwrap(), || guard::now() + 60_000);
    crate::manager::keys::tests::begin(m).await;
    m.ha_mark(VM, None, 1).await.unwrap();
    let more = || NewDisk { size_gib: 1, bus: Bus::Virtio, location: Some("nas".into()), encrypted: Some(true) };
    assert!(said(m.encrypt_disks(VM).await).contains("Remove its protection first"));
    assert!(said(m.add_disk(VM, more()).await).contains("Remove its protection first"));
    m.ha_start(VM, &id, 2, soon()).await.unwrap();
    for why in [said(m.encrypt_disks(VM).await), said(m.add_disk(VM, more()).await)] {
        assert!(why.contains("remove its protection"), "while it runs: {why}");
    }
    m.ha_stop(VM, None, 2).await.unwrap();
    assert!(e.vm().encrypted() == Some(false) && e.vm().every_disk().count() == 1);
    m.ha_free(VM, None, 2).await.unwrap();
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;

    m.encrypt_disks(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 3).await).contains("no other node has their keys"));
    m.start(VM).await.unwrap();
    assert!(said(m.ha_extend(VM, None, 4, soon()).await).contains("no other node has their keys"));
    // It goes on as it was, without a deadline that nobody would renew, and nobody else takes it.
    assert!(!e.ha.is_marked() && !e.ha.has_deadline() && !is_off(m).await, "{}", state(m));
    assert!(p.b.ha_start(VM, &id, 5, soon()).await.is_err() && p.b.entry(VM).is_err());
    m.stop(VM).await.unwrap();
}

/// It would end with other disks than those that the other nodes were told of, and encrypted ones if the backup is of such a machine.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_is_not_protected_while_a_backup_is_restored_over_it() {
    let p = Pair::new("bios").await;
    let (m, e) = (&p.a, p.a.entry(VM).unwrap());
    p.identity();
    let (restoring, _) = Occupied::new(&e, Job::Restore);
    assert!(said(m.ha_mark(VM, None, 1).await).contains("being restored over this machine"));
    assert!(said(m.ha_extend(VM, None, 1, guard::now() + 60_000).await).contains("being restored over this machine"));
    assert!(!e.ha.is_marked());
    drop(restoring);
    m.ha_mark(VM, None, 1).await.unwrap();
}

/// Another node would open a disk with holes, whose backup only this one reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_is_not_protected_until_its_disks_have_arrived() {
    let p = Pair::new("bios").await;
    let (m, soon) = (&p.a, || guard::now() + 60_000);
    let lab = Lab(m.clone(), p.root.join("a"));
    m.start(VM).await.unwrap();
    lab.guest(0, "write -P 7 20M 8M").await;
    m.stop(VM).await.unwrap();
    m.backup(VM, false).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    let id = m.run_backup(backup.clone(), None, true, vec![Some("nas".into())], false, false).await.unwrap();
    let e = m.entry(id).unwrap();
    let identity = e.vm().identity.unwrap();
    let refused = |r: Result<()>| {
        let why = said(r);
        assert!(why.contains("still arriving"), "{why}");
        assert!(!e.ha.is_marked() && !e.ha.has_deadline());
    };
    let not_there = async || {
        assert_eq!(p.b.ha_can_start(id, &identity).await["yes"], false);
        assert!(p.b.ha_start(id, &identity, 50, soon()).await.is_err() && p.b.entry(id).is_err());
    };
    refused(m.ha_mark(id, None, 1).await);
    refused(m.ha_start(id, &identity, 1, soon()).await.map(|_| ()));
    assert_eq!(m.ha_can_start(id, &identity).await["yes"], false);
    assert!(e.runtime().is_none(), "that order does not start it");
    not_there().await;
    m.start(id).await.unwrap();
    refused(m.ha_extend(id, None, 2, soon()).await);
    not_there().await;
    m.refresh(&e).await;
    assert!(e.runtime().is_some(), "it goes on as it was");
    // Ended by force and started again, it goes on arriving.
    m.ha_stop(id, None, 3).await.unwrap();
    assert!(e.runtime().is_none() && e.arriving().is_some());
    refused(m.ha_mark(id, None, 4).await);
    m.start(id).await.unwrap();
    until("its disks are here", async || {
        let _ = m.tend(&e).await;
        e.arriving().is_none()
    }).await;
    m.ha_extend(id, None, 5, soon()).await.unwrap();
    assert!(e.ha.is_marked() && e.ha.has_deadline());
    m.ha_stop(id, None, 5).await.unwrap();
    let [one, other] = [VM, id].map(|i| m.disk_file(&m.entry(i).unwrap().vm(), 0).unwrap());
    qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), one.as_os_str(), other.as_os_str()]).await.unwrap();
    // And nothing arrives over one that is protected.
    m.ha_mark(VM, None, 1).await.unwrap();
    assert!(said(m.put_back(backup, vec![], true).await).contains("Remove its protection first"));
    assert!(m.entry(VM).unwrap().arriving().is_none());
}

/// With its key: it neither stays off because the check cannot open it nor starts without the check.
#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_one_whose_drive_failed_is_looked_at_with_its_key() {
    let p = Pair::new("bios").await;
    let (m, id, e, soon) = (&p.a, p.identity(), p.a.entry(VM).unwrap(), || guard::now() + 120_000);
    let noted = || m.vm_dir(VM).join("drive-failed.json").exists();
    with_a_guest(&p).await;
    crate::manager::keys::tests::begin(m).await;
    m.encrypt_disks(VM).await.unwrap();
    m.start(VM).await.unwrap();
    its_drive_fails(&p).await;
    // It is not protected, so a person decides.
    m.renew_failed();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!is_off(m).await);
    m.stop(VM).await.unwrap();
    assert!(e.must_look() && noted());
    // A server that has not been given the passphrase yet does not start it, and does not forget it either.
    m.storage.unlock().await;
    let again = Lab::open(&p.root.join("a"));
    let why = said(again.start(VM).await);
    assert!(why.contains("are closed") && again.entry(VM).unwrap().must_look() && noted(), "{why}");
    again.storage.unlock().await;
    drop(again);
    m.start(VM).await.unwrap();
    assert!(!e.must_look() && !noted());

    its_drive_fails(&p).await;
    m.stop(VM).await.unwrap();
    forgets(&p);
    let why = said(m.start(VM).await);
    assert!(why.contains("Disk 0 is damaged since its drive gave an error"), "{why}");
    m.repair_disks(VM, None, false).await.unwrap();
    m.start(VM).await.unwrap();
    m.stop(VM).await.unwrap();

    // If it were protected all the same, high availability would do the same with it.
    m.change_record(&e, |r| (r.marked, r.epoch) = (true, 1)).unwrap();
    m.ha_start(VM, &id, 2, soon()).await.unwrap();
    its_drive_fails(&p).await;
    until("it is ended", async || {
        m.renew_failed();
        is_off(m).await
    })
    .await;
    assert!(state(m)["why"] == "crashed" && noted(), "{}", state(m));
    m.ha_start(VM, &id, 3, soon()).await.unwrap();
    assert!(!noted() && !is_off(m).await);
    its_drive_fails(&p).await;
    until("it is ended again", async || {
        m.renew_failed();
        is_off(m).await
    })
    .await;
    forgets(&p);
    let why = said(m.ha_start(VM, &id, 4, soon()).await);
    assert!(why.contains("Disk 0 is damaged since its drive gave an error"), "{why}");
    m.repair_disks(VM, None, false).await.unwrap();
    m.ha_start(VM, &id, 5, soon()).await.unwrap();
    m.ha_stop(VM, None, 5).await.unwrap();
}

/// Its first node ended without saying that the drive had failed, and it is in doubt for the one that takes it.
#[tokio::test(flavor = "multi_thread")]
async fn one_whose_location_failed_is_looked_at_in_case_and_starts_if_there_is_no_time() {
    use std::os::unix::fs::FileExt;
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let (shared, away) = (p.root.join("shared"), p.root.join("away"));
    let trouble = async |m: &Manager| {
        std::fs::rename(&shared, &away).unwrap();
        let _ = m.free_in(&m.storage.site(Some("store")).unwrap()).await;
        std::fs::rename(&away, &shared).unwrap();
    };
    let (none, second) = (BTreeSet::new(), Duration::from_millis(1100));
    let doubt = |m: &Manager| m.entry(VM).unwrap().failed_disks()[2].clone();
    // With time, nothing stays in doubt.
    trouble(&p.b).await;
    tokio::time::sleep(second).await;
    p.b.ha_start(VM, &id, 2, guard::now() + 120_000).await.unwrap();
    assert!(doubt(&p.b).is_empty());
    p.b.ha_stop(VM, None, 2).await.unwrap();
    // Without any, it starts and it is said.
    let e = p.b.entry(VM).unwrap();
    let drives = p.b.drives(&e.vm()).await.unwrap();
    p.b.look_in_case(&e, &e.vm(), &drives, Some(guard::now()), &none).await.unwrap();
    assert!(doubt(&p.b).is_empty(), "nothing failed since the last start");
    tokio::time::sleep(second).await;
    trouble(&p.b).await;
    // If it failed in the same second as this look, the next start would look again.
    tokio::time::sleep(second).await;
    p.b.look_in_case(&e, &e.vm(), &drives, Some(guard::now()), &none).await.unwrap();
    assert_eq!(doubt(&p.b), [0].into());
    assert!(!e.must_look() && super::super::failed::read(&p.b.vm_dir(VM)).is_some_and(|f| f.doubtful == [0].into()), "another server knows it");
    p.b.ha_start(VM, &id, 3, guard::now() + 120_000).await.unwrap();
    assert_eq!(doubt(&p.b), [0].into(), "a start does not end it");
    p.b.look_at_doubtful();
    assert_eq!(doubt(&p.b), [0].into(), "not while it runs");
    p.b.ha_stop(VM, None, 3).await.unwrap();
    until("it is looked at when it is off", async || {
        p.b.look_at_doubtful();
        doubt(&p.b).is_empty()
    })
    .await;
    assert!(e.failed.lock().unwrap().is_none());
    // One that is damaged does not start.
    let file = p.b.disk_file(&e.vm(), 0).unwrap();
    let disk = std::fs::File::options().read(true).write(true).open(file).unwrap();
    let word = |at: u64| { let mut b = [0; 8]; disk.read_exact_at(&mut b, at).unwrap(); u64::from_be_bytes(b) };
    disk.write_all_at(&[0; 512], word(word(48))).unwrap();
    tokio::time::sleep(second).await;
    trouble(&p.b).await;
    let why = said(p.b.ha_start(VM, &id, 4, guard::now() + 120_000).await);
    assert!(why.contains("its tables are damaged in disk 0"), "{why}");
    assert!(e.runtime().is_none() && e.must_look());
}

#[tokio::test]
async fn only_an_order_with_a_new_epoch_starts_a_protected_machine() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 3, soon()).await.unwrap();
    assert!(state(m)["marked"] == true && state(m)["until"].is_u64() && state(m)["epoch"] == 3, "{}", state(m));
    assert!(said(m.ha_extend(VM, None, 2, soon()).await).contains("closed"));
    assert!(m.ha_stop(VM, None, 2).await.is_err());
    assert!(m.ha_stop(VM, None, 3).await.unwrap());
    assert_eq!((state(m)["state"].clone(), state(m)["why"].clone()), (json!("off"), json!("ended")));

    // A mark alone is only for what is off, and an older one is not accepted.
    m.ha_free(VM, None, 3).await.unwrap();
    let e = m.entry(VM).unwrap();
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    m.start(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 4).await).contains("running"));
    assert!(state(m)["until"].is_null() && state(m)["marked"] == false && m.entry(VM).unwrap().runtime().is_some());
    m.stop(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 3).await).contains("closed"));
    // Another node does not have its devices.
    let without = m.entry(VM).unwrap().vm();
    m.save(&m.entry(VM).unwrap(), with_a_device(&without)).unwrap();
    assert!(said(m.ha_mark(VM, None, 4).await).contains("DataTraveler (drive)"));
    m.save(&m.entry(VM).unwrap(), without).unwrap();
    m.ha_mark(VM, None, 4).await.unwrap();
    assert!(state(m)["marked"] == true && state(m)["epoch"] == 4 && state(m)["state"] == "off", "{}", state(m));

    // Off and marked, nobody may start it or touch its disks, however they ask.
    assert!(said(m.start(VM).await).contains("protected"));
    let settings = Settings { memory_mib: 128, ..m.entry(VM).unwrap().vm().settings };
    for wait in [false, true] {
        assert!(said(m.update(VM, settings.clone(), wait).await).contains("protected"));
    }
    assert!(said(m.delete(VM).await).contains("protected"));
    assert!(said(m.snapshot_create(VM, "x").await).contains("protected"));
    assert!(said(m.resize_disk(VM, 0, 2).await).contains("protected"));
    assert!(said(m.change_bus(VM, 0, Bus::Sata).await).contains("protected"));
    assert!(m.move_disk(VM, 0, None).await.is_err());
    assert!(m.add_disk(VM, NewDisk { size_gib: 1, ..Default::default() }).await.is_err());

    assert!(said(m.ha_start(VM, &id, 4, soon()).await).contains("closed"));
    assert!(said(m.ha_start(VM, "another", 5, soon()).await).contains("same number"));
    assert!(m.ha_start(VM, &id, 5, guard::now()).await.is_err());
    // Even if it did not start, that epoch was used.
    assert!(said(m.ha_start(VM, &id, 5, soon()).await).contains("closed"));
    m.ha_start(VM, &id, 6, soon()).await.unwrap();
    assert!(said(m.ha_migrate(&Arc::new(Tasks::load(p.root.join("tasks"))), VM, None, 2, "b").await).contains("deadline"));
    let e = m.entry(VM).unwrap();
    assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");

    // Free, it is like any other, and nothing of before comes back.
    m.ha_free(VM, None, 6).await.unwrap();
    assert!(state(m)["until"].is_null() && state(m)["marked"] == false);
    assert!(m.ha_extend(VM, None, 6, soon()).await.is_err());
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    m.stop(VM).await.unwrap();
    m.start(VM).await.unwrap();
    m.stop(VM).await.unwrap();
    m.delete(VM).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_never_starts_a_suspended_machine_without_its_memory() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 1, soon()).await.unwrap();
    assert!(said(m.suspend(VM).await).contains("protected by high availability"));
    m.ha_free(VM, None, 1).await.unwrap();
    m.suspend(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 2).await).contains("suspended"));
    // Even if it were ordered: with a memory that cannot be used it stays off, and nothing is lost.
    let (e, state) = (m.entry(VM).unwrap(), m.vm_dir(VM).join("memory/state.json"));
    let good = std::fs::read(&state).unwrap();
    std::fs::write(&state, "{").unwrap();
    e.know_memory(&m.vm_dir(VM));
    assert!(said(m.ha_start(VM, &id, 3, soon()).await).contains("cannot go on where it was"));
    assert!(e.runtime().is_none() && e.is_suspended() && state.exists());
    std::fs::write(&state, good).unwrap();
    e.know_memory(&m.vm_dir(VM));
    m.ha_start(VM, &id, 4, soon()).await.unwrap();
    assert!(e.went_on().is_some() && !e.is_suspended() && !state.exists());
}

/// What two write at once in its record stays, each thing of its own.
#[tokio::test]
async fn nobody_takes_back_what_another_one_wrote_in_the_record() {
    let p = Pair::new("bios").await;
    let e = p.a.entry(VM).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| for _ in 0..200 { p.a.change_record(&e, |r| r.known += 1).unwrap(); });
        s.spawn(|| for _ in 0..200 { p.a.change_record(&e, |r| r.epoch += 1).unwrap(); });
    });
    let r = p.a.record_of(&e);
    assert_eq!((r.known, r.epoch), (200, 200));
}

/// What makes the alert is still known after beginning again.
#[tokio::test]
async fn how_many_times_it_stopped_by_itself_is_remembered() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    for n in 1..=3 {
        p.a.ha_start(VM, &id, n, guard::now() + 60_000).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        // SAFETY: no pointers; a QEMU of this test.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        until("off", async || is_off(&p.a).await).await;
        assert_eq!(p.a.crashes(VM), n as usize);
    }
    let next = Lab::open(&p.root.join("a"));
    assert_eq!(next.crashes(VM), 3);
    let mut r = next.record_of(&next.entry(VM).unwrap());
    r.crashes.iter_mut().for_each(|t| *t -= 3600);
    next.ha.save(VM, r).unwrap();
    assert_eq!(next.crashes(VM), 0);
}

/// `oxhive-ha` closes the epoch of an order that is still on its way, and this one begins again before it arrives.
#[tokio::test]
async fn an_epoch_that_was_closed_is_closed_after_beginning_again() {
    let p = Pair::new("bios").await;
    let (id, soon) = (p.left().await, || guard::now() + 60_000);
    p.a.ha_mark(VM, Some(&id), 5).await.unwrap();
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    assert!(said(next.ha_start(VM, &id, 4, soon()).await).contains("closed"));
    assert!(!next.ha_stop(VM, Some(&id), 8).await.unwrap());
    let last = Lab::open(&p.root.join("a"));
    last.adopt().await;
    assert!(said(last.ha_start(VM, &id, 7, soon()).await).contains("closed"));
    assert!(is_off(&last).await);
    // One that is not here is closed too.
    assert!(!p.b.ha_stop(VM, Some(&id), 8).await.unwrap());
    let other = Lab::open(&p.root.join("b"));
    other.adopt().await;
    assert!(said(other.ha_start(VM, &id, 7, soon()).await).contains("closed"));
}

/// With the words of a real QEMU: if a new version changes them, this fails.
#[tokio::test]
async fn a_disk_that_another_has_open_is_told_apart() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let e = m.entry(VM).unwrap();
    let file = m.disk_files(&e.vm()).unwrap().remove(0);
    let mut other = tokio::process::Command::new(&m.tools.of(e.vm().settings.arch()).system);
    other.args(["-machine", "pc", "-accel", "tcg", "-S", "-nodefaults", "-display", "none", "-qmp", "stdio", "-drive"]);
    other.arg(format!("file={},format=qcow2,if=virtio", file.display()));
    let mut other = other.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    // It greets once it has opened everything.
    let mut greeting = [0; 7];
    tokio::io::AsyncReadExt::read_exact(other.stdout.as_mut().unwrap(), &mut greeting).await.unwrap();
    let err = m.ha_start(VM, &id, 1, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::CONFLICT && err.message.contains("open in another program of this node"), "{err:?}");
    FAR.lock().unwrap().push(m.data.clone());
    let err = m.ha_start(VM, &id, 2, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains("locked in its network drive"), "{err:?}");
    assert!(e.ha.locked.lock().unwrap().is_some() && m.locked_out(VM).is_none() && is_off(m).await);
    assert_eq!(m.ha_can_start(VM, &id).await["free"], false);
    // As if it had been so for a while.
    e.ha.locked.lock().unwrap().as_mut().unwrap().0 -= LOCK_LONG;
    m.ha_start(VM, &id, 3, soon()).await.unwrap_err();
    assert_eq!(m.locked_out(VM), Some("disk-locked"));
    other.kill().await.unwrap();
    assert_eq!(m.ha_can_start(VM, &id).await["free"], true);
    m.ha_start(VM, &id, 4, soon()).await.unwrap();
    assert!(m.ha_can_start(VM, &id).await["free"].is_null());
    assert!(m.locked_out(VM).is_none() && e.runtime().is_some());
}

/// The one that hangs is not waited for, nor joined by another, and the machine can go to another node.
#[tokio::test]
async fn a_start_that_hangs_on_its_drive_holds_nobody() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    pretend(m, Some(false));
    let begun = Instant::now();
    let err = m.ha_start(VM, &id, 1, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains("does not answer"), "{err:?}");
    assert!(begun.elapsed() < Duration::from_secs(15), "oxhive-ha no longer waits for it");
    let e = m.entry(VM).unwrap();
    let pid = e.ha.stuck.load(Ordering::SeqCst);
    assert!(pid > 0 && e.runtime().is_none());
    // Said at once, without starting another.
    let begun = Instant::now();
    let err = m.ha_start(VM, &id, 2, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains(&pid.to_string()), "{err:?}");
    // So that its lease can go to another node.
    m.ha_stop(VM, None, 2).await.unwrap();
    assert!(begun.elapsed() < Duration::from_secs(5) && e.ha.stuck.load(Ordering::SeqCst) == pid);
    pretend(m, None);
    until("gone", async || e.ha.stuck.load(Ordering::SeqCst) == 0).await;
    m.ha_start(VM, &id, 3, soon()).await.unwrap();
}

/// Until oxhive-ha hears that it goes on.
async fn begin(m: &Arc<Manager>, id: &str, epoch: u64, until: u64) -> tokio::task::JoinHandle<Result<()>> {
    pretend(m, Some(true));
    let (said, heard) = tokio::sync::oneshot::channel();
    let (m, id) = (m.clone(), id.to_owned());
    let start = tokio::spawn(async move { m.ha_begin(VM, &id, epoch, until, Some(said)).await.map(drop) });
    tokio::time::timeout(Duration::from_secs(8), heard).await.expect("oxhive-ha hears nothing").unwrap();
    start
}

/// It takes longer than anybody waits for an answer, and than its first deadline.
#[tokio::test]
async fn a_start_that_advances_is_waited_for() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let first = guard::now() + 9_000;
    let start = begin(m, &id, 1, first).await;
    let s = state(m);
    assert!(s["state"] == "running" && s["starting"] == true && s["until"] == first, "{s}");
    assert!(m.ha_free(VM, None, 1).await.is_err());
    // It ends by itself, so it is not a no. That there is no such node is.
    m.nodes.pair(crate::nodes::Peer { name: "b".into(), fingerprint: p.b.nodes.fingerprint.clone(), address: None }).unwrap();
    let (soon, never) = (m.ha_can_move(VM, "b").await, m.ha_can_move(VM, "nobody").await);
    assert!(soon["yes"] == false && soon["late"] == true && never["yes"] == false && never["late"] == false, "{soon} {never}");
    let later = guard::now() + 60_000;
    m.ha_extend(VM, None, 1, later).await.unwrap();
    while guard::now() < first + 1_000 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!start.is_finished() && state(m)["starting"] == true);
    pretend(m, None);
    start.await.unwrap().unwrap();
    let s = state(m);
    assert!(s["starting"] == false && s["until"] == later && m.entry(VM).unwrap().ha.has_deadline(), "{s}");
    m.ha_stop(VM, None, 1).await.unwrap();

    // It can be ended halfway, and then it is off for good.
    let start = begin(m, &id, 2, guard::now() + 60_000).await;
    m.ha_stop(VM, None, 2).await.unwrap();
    assert!(start.await.unwrap().is_err());
    let s = state(m);
    assert!(s["state"] == "off" && s["why"] == "ended" && s["note"] == "", "{s}");
    let start = begin(m, &id, 3, guard::now() + 60_000).await;
    m.ha_shutdown(VM, None).await.unwrap();
    assert!(start.await.unwrap().is_err() && state(m)["why"] == "ended");

    // Nobody moves its deadline.
    let until = guard::now() + 8_000;
    let start = begin(m, &id, 4, until).await;
    assert_eq!(said(start.await.unwrap()), LATE);
    assert!(guard::now() < until + 3_000 && state(m)["why"] == "ended", "{}", state(m));

    // Its drive hangs when it had begun to advance: it is not a failure of the machine.
    let start = begin(m, &id, 5, guard::now() + 60_000).await;
    pretend(m, Some(false));
    assert_eq!(start.await.unwrap().unwrap_err().status, StatusCode::LOCKED);
    let s = state(m);
    assert!(s["why"] == "ended" && s["note"].as_str().unwrap().contains("does not answer"), "{s}");
    pretend(m, None);
    until_unstuck(m).await;
}

/// Its protection cannot be taken away while it starts, but as soon as that ends, well or badly.
#[tokio::test]
async fn one_that_was_starting_can_be_freed() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let start = begin(m, &id, 1, guard::now() + 60_000).await;
    assert!(said(m.ha_free(VM, None, 1).await.map(drop)).contains(STARTING));
    pretend(m, None);
    start.await.unwrap().unwrap();
    m.ha_free(VM, None, 1).await.unwrap();
    let (s, e) = (state(m), m.entry(VM).unwrap());
    assert!(s["state"] == "running" && s["marked"] == false && s["until"].is_null() && !e.ha.has_deadline(), "{s}");
    m.stop(VM).await.unwrap();

    let start = begin(m, &id, 2, guard::now() + 60_000).await;
    // SAFETY: no pointers; a QEMU of this test.
    unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGKILL) };
    assert!(start.await.unwrap().is_err());
    m.ha_free(VM, None, 2).await.unwrap();
    let s = state(m);
    assert!(s["state"] == "off" && s["marked"] == false, "{s}");
    pretend(m, None);
}

/// Whoever switches it off, or asks its guest to, does not wait for it to start.
#[tokio::test]
async fn a_slow_start_is_switched_off_at_once() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let e = m.entry(VM).unwrap();
    let end = async |gently: bool| {
        until("a QEMU", async || e.runtime().is_some()).await;
        let (pid, begun) = (e.runtime().unwrap().pid, Instant::now());
        if gently { m.shutdown(VM).await } else { m.stop(VM).await }.unwrap();
        assert!(begun.elapsed() < Duration::from_secs(4), "{:?}", begun.elapsed());
        assert!(e.runtime().is_none() && m.probe(pid).is_none());
    };
    pretend(m, Some(true));
    for gently in [false, true] {
        let start = tokio::spawn({
            let m = m.clone();
            async move { m.start(VM).await }
        });
        end(gently).await;
        assert_eq!(said(start.await.unwrap()), crate::manager::patience::CALLED_OFF);
    }
    // Nothing is left of it.
    pretend(m, None);
    m.start(VM).await.unwrap();
    m.stop(VM).await.unwrap();

    pretend(m, Some(true));
    for (epoch, gently, told) in [(1, false, false), (2, true, false), (3, false, true), (4, true, true)] {
        let (said, heard) = tokio::sync::oneshot::channel();
        let start = tokio::spawn({
            let (m, id) = (m.clone(), id.clone());
            async move { m.ha_begin(VM, &id, epoch, guard::now() + 60_000, Some(said)).await }
        });
        if told {
            heard.await.unwrap();
        }
        end(gently).await;
        // `oxhive-ha` does not take it for a failure, and leaves it off.
        start.await.unwrap().unwrap();
        let s = state(m);
        assert!(s["state"] == "off" && s["why"] == "asked" && s["note"] == "" && s["epoch"] == epoch, "{s}");
    }
    pretend(m, None);
    m.ha_start(VM, &id, 5, guard::now() + 60_000).await.unwrap();
}

async fn until_unstuck(m: &Manager) {
    let e = m.entry(VM).unwrap();
    until("gone", async || e.ha.stuck.load(Ordering::SeqCst) == 0).await;
}

#[tokio::test]
async fn why_it_ended_is_told_apart() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let start = async |epoch| m.ha_start(VM, &id, epoch, soon()).await.unwrap();
    start(1).await;
    let e = m.entry(VM).unwrap();
    // As when a guest switches itself off.
    e.qmp("quit", None).await.unwrap();
    until("off", async || is_off(m).await).await;
    until("why", async || state(m)["why"] == "asked").await;
    start(2).await;
    m.stop(VM).await.unwrap();
    assert_eq!(state(m)["why"], "asked");
    start(3).await;
    // SAFETY: no pointers; a QEMU of this test.
    unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGSEGV) };
    until("off", async || is_off(m).await).await;
    assert_eq!(state(m)["why"], "crashed");
    m.ha_start(VM, &id, 4, guard::now() + 4_000).await.unwrap();
    until("off", async || is_off(m).await).await;
    assert_eq!(state(m)["why"], "ended", "its deadline passed");
}

/// To move it, first it has to lose its deadline. If that takes too long it is not moved, and it goes on as it was.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_not_let_go_in_time_goes_on_protected() {
    let p = Pair::new("bios").await;
    let m = &p.a;
    m.start(VM).await.unwrap();
    let first = guard::now() + 8_000;
    m.ha_extend(VM, None, 1, first).await.unwrap();
    lets_go_late(m, Some(Duration::from_secs(12)));
    let freed = m.ha_free(VM, None, 1).await;
    lets_go_late(m, None);
    assert!(!is_off(m).await, "it was only asked to move, and it was ended: {freed:?}");
    assert!(said(freed.map(drop)).contains("protected as before"));
    assert!(guard::now() < first && state(m)["marked"] == true && state(m)["until"] == first, "{}", state(m));
    let later = guard::now() + 60_000;
    m.ha_extend(VM, None, 1, later).await.unwrap();
    past(first + 1_000).await;
    assert!(!is_off(m).await && state(m)["until"] == later, "{}", state(m));
    m.ha_free(VM, None, 1).await.unwrap();
    assert!(state(m)["marked"] == false && state(m)["until"].is_null() && !is_off(m).await);

    // The deadline goes on counting for one that was not let go: if nobody moves it, it ends.
    let last = guard::now() + 6_000;
    m.ha_extend(VM, None, 2, last).await.unwrap();
    lets_go_late(m, Some(Duration::from_secs(12)));
    assert!(m.ha_free(VM, None, 2).await.is_err());
    lets_go_late(m, None);
    past(last + 1_000).await;
    assert!(is_off(m).await && state(m)["why"] == "ended", "{}", state(m));
}

/// Its guard, stopped as on a node with too much to do, or let go on.
#[track_caller]
fn stop_guard(m: &Manager, stop: bool) {
    assert_eq!(signal_guard(m, stop), 1, "guards, to be {}", if stop { "stopped" } else { "let go on" });
}

fn signal_guard(m: &Manager, stop: bool) -> usize {
    let dir = std::fs::canonicalize(m.vm_dir(VM)).unwrap();
    let mut found = 0;
    for p in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let said = std::fs::read(p.path().join("cmdline")).unwrap_or_default();
        if said.split(|b| *b == 0).nth(1) == Some(guard::GUARD.as_bytes()) && std::fs::read_link(p.path().join("cwd")).is_ok_and(|d| d == dir) {
            // SAFETY: no pointers; a guard of this test.
            assert_eq!(unsafe { libc::kill(pid, if stop { libc::SIGSTOP } else { libc::SIGCONT }) }, 0);
            found += 1;
        }
    }
    found
}

/// Whoever asked had gone by then: it is known the next time that its deadline is moved, and it gets another guard.
#[tokio::test(flavor = "multi_thread")]
async fn a_guard_that_lets_go_late_is_replaced() {
    let p = Pair::new("bios").await;
    let m = &p.a;
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    stop_guard(m, true);
    assert!(said(m.ha_free(VM, None, 1).await.map(drop)).contains("protected as before"));
    stop_guard(m, false);
    until("it ends", async || !m.vm_dir(VM).join("guard.sock").exists()).await;
    assert!(state(m)["marked"] == true && !is_off(m).await);
    let last = guard::now() + 8_000;
    m.ha_extend(VM, None, 2, last).await.unwrap();
    assert!(state(m)["until"] == last && state(m)["epoch"] == 2 && !is_off(m).await, "{}", state(m));
    past(last + 1_000).await;
    assert!(is_off(m).await && state(m)["why"] == "ended", "the new one counts: {}", state(m));
}

/// Asked to move its deadline with the order to let go still waiting, also by the next server: it is only said that it has one when it does.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_is_told_of_a_deadline_from_before_the_guard_was_asked_to_let_go() {
    for again in [false, true] {
        let p = Pair::new("bios").await;
        p.a.start(VM).await.unwrap();
        p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
        stop_guard(&p.a, true);
        assert!(p.a.ha_free(VM, None, 1).await.is_err());
        let next;
        let m = if again {
            p.a.disconnect().await;
            next = Lab::open(&p.root.join("a"));
            next.adopt().await;
            assert!(state(&next)["until"].is_null() && state(&next)["marked"] == true, "{}", state(&next));
            &next
        } else {
            &p.a
        };
        assert!(m.ha_extend(VM, None, 2, guard::now() + 60_000).await.is_err());
        assert_eq!(state(m)["epoch"], 1, "whoever reads this must not believe that its guard has answered");
        // It goes on while the next order waits behind the one to let go.
        let (mut last, mut tries) = (0, 0);
        loop {
            last = last.max(guard::now() + 9_000);
            let (moved, ()) = tokio::join!(m.ha_extend(VM, None, 2, last), async {
                if tries == 0 {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    stop_guard(m, false);
                }
            });
            if moved.is_ok() {
                break;
            }
            assert_eq!(state(m)["epoch"], 1, "{moved:?}");
            tries += 1;
            assert!(tries < 10 && !is_off(m).await, "{moved:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let told = guard::ask(&m.vm_dir(VM), guard::Ask::Status).await.unwrap().expect("it is said that it has a deadline, and it has no guard");
        assert!(told.until == last && state(m)["epoch"] == 2 && state(m)["until"] == last, "{}", state(m));
        past(last + 1_000).await;
        assert!(is_off(m).await, "it goes on after its deadline");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_ends_as_the_guard_lets_go_does_not_end_the_machine() {
    let p = Pair::new("bios").await;
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert!(guard::ask(&p.a.vm_dir(VM), guard::Ask::Release).await.unwrap().is_some());
    p.a.disconnect().await;
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    let s = state(&next);
    assert!(s["state"] == "running" && s["marked"] == false && s["until"].is_null() && !is_off(&next).await, "{s}");
    next.ha_free(VM, None, 1).await.unwrap();
    next.ha_extend(VM, None, 2, guard::now() + 60_000).await.unwrap();
    next.stop(VM).await.unwrap();
}

/// Its epoch is closed when it is let go, so what was ordered before says nothing of it any more.
#[tokio::test(flavor = "multi_thread")]
async fn an_order_to_stop_from_before_it_was_let_go_does_not_end_it() {
    let p = Pair::new("bios").await;
    let m = &p.a;
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 3, guard::now() + 60_000).await.unwrap();
    m.ha_free(VM, None, 3).await.unwrap();
    let stopped = m.ha_stop(VM, None, 3).await;
    assert!(!is_off(m).await, "{stopped:?}");
    assert!(said(stopped).contains("closed"));
    // One that knows that it runs like this has a later number.
    assert!(m.ha_stop(VM, None, 4).await.unwrap());
    assert!(is_off(m).await);
}

#[tokio::test]
async fn the_next_server_finds_the_deadline_and_ends_what_has_none() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.ha_start(VM, &id, 1, guard::now() + 60_000).await.unwrap();
    let told = state(&p.a)["until"].clone();
    p.a.disconnect().await;
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    assert_eq!((state(&next)["until"].clone(), state(&next)["marked"].clone()), (told, json!(true)));
    let later = guard::now() + 90_000;
    next.ha_extend(VM, None, 1, later).await.unwrap();
    assert_eq!(state(&next)["until"], later);

    // As if the server had died just before giving it a guard.
    next.ha_free(VM, None, 1).await.unwrap();
    let r = Record { marked: true, epoch: 2, ..next.record_of(&next.entry(VM).unwrap()) };
    next.ha.save(VM, r).unwrap();
    next.disconnect().await;
    let last = Lab::open(&p.root.join("a"));
    last.adopt().await;
    assert_eq!(state(&last)["state"], "off");
    assert!(is_off(&last).await);
}

/// What one process did with a disk, by the clock of the computer: since when it was seen to have its lock to write, and the last
/// time that it was seen to have it open to write. Each is taken on the side where it cannot accuse anybody without a reason.
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    locked: Option<Instant>,
    open: Option<Instant>,
}

/// Looks without rest at which processes of a pair have a disk, until it is asked.
struct Watch {
    began: Instant,
    seen: Arc<Mutex<BTreeMap<u32, Held>>>,
    /// What happened, in ms since it began to look.
    told: Arc<Mutex<Vec<(u128, String)>>>,
    /// The longest time from one look at those with the disk to the next, and from one search of new processes to the next.
    longest: Arc<Mutex<[Duration; 2]>>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    fn new(root: &Path, disk: &Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let began = Instant::now();
        let w = Self { began, seen: Default::default(), told: Default::default(), longest: Default::default(), stop: Default::default() };
        let root = root.to_str().unwrap().to_string();
        let which = |m: std::fs::Metadata| (m.dev(), m.ino());
        let disk = which(std::fs::metadata(disk).unwrap());
        let ours: Arc<Mutex<BTreeSet<u32>>> = Default::default();
        // One searches for processes, which is slow, and the other one looks at those that there are.
        let (all, told, longest, stop) = (ours.clone(), w.told.clone(), w.longest.clone(), w.stop.clone());
        std::thread::spawn(move || {
            let mut others: BTreeMap<u32, u8> = BTreeMap::new();
            while !stop.load(Ordering::SeqCst) {
                let look = Instant::now();
                for pid in std::fs::read_dir("/proc").unwrap().flatten().filter_map(|d| d.file_name().to_str()?.parse::<u32>().ok()) {
                    // One that has just begun may still be about to turn into another program.
                    let times = others.entry(pid).or_default();
                    if *times > 200 || all.lock().unwrap().contains(&pid) {
                        continue;
                    }
                    *times += 1;
                    let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
                    let line = String::from_utf8_lossy(&line).replace('\0', " ");
                    if line.contains(&root) {
                        all.lock().unwrap().insert(pid);
                        told.lock().unwrap().push((began.elapsed().as_millis(), format!("{pid} is there: {}", line.chars().take(160).collect::<String>())));
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
                let mut longest = longest.lock().unwrap();
                longest[1] = look.elapsed().max(longest[1]);
            }
        });
        let (seen, told, longest, stop) = (w.seen.clone(), w.told.clone(), w.longest.clone(), w.stop.clone());
        std::thread::spawn(move || {
            let mut at: BTreeMap<u32, std::ffi::OsString> = BTreeMap::new();
            let tell = |what: String| told.lock().unwrap().push((began.elapsed().as_millis(), what));
            while !stop.load(Ordering::SeqCst) {
                let look = Instant::now();
                let all = ours.lock().unwrap().clone();
                for pid in all {
                    let has = |fd: &std::ffi::OsStr| std::fs::metadata(Path::new(&format!("/proc/{pid}/fd")).join(fd)).is_ok_and(|m| which(m) == disk);
                    // Where it had it the last time, or anywhere.
                    let Some(fd) = at.get(&pid).cloned().filter(|fd| has(fd)).or_else(|| {
                        std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().map(|d| d.file_name()).find(|fd| has(fd))
                    }) else {
                        if at.remove(&pid).is_some() {
                            tell(format!("{pid} has no disk"));
                        }
                        if !Path::new(&format!("/proc/{pid}")).exists() {
                            ours.lock().unwrap().remove(&pid);
                            tell(format!("{pid} is gone"));
                        }
                        continue;
                    };
                    let before = Instant::now();
                    let Ok(info) = std::fs::read_to_string(Path::new(&format!("/proc/{pid}/fdinfo")).join(&fd)) else { continue };
                    let (writes, locked) = Self::read(&info);
                    if at.insert(pid, fd).is_none() {
                        tell(format!("{pid} has the disk, to write: {writes}"));
                    }
                    let mut seen = seen.lock().unwrap();
                    let h = seen.entry(pid).or_default();
                    if writes {
                        h.open = Some(before);
                    }
                    if locked && h.locked.is_none() {
                        h.locked = Some(Instant::now());
                        tell(format!("{pid} has the lock"));
                    }
                }
                std::thread::sleep(Duration::from_micros(200));
                let mut longest = longest.lock().unwrap();
                longest[0] = look.elapsed().max(longest[0]);
            }
        });
        w
    }

    fn tell(&self, what: &str) {
        self.told.lock().unwrap().push((self.began.elapsed().as_millis(), what.into()));
    }

    /// Whether it is open to write, and whether it has the lock with which QEMU says that it writes: byte 101 of the file.
    fn read(info: &str) -> (bool, bool) {
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).and_then(|f| u32::from_str_radix(f.trim(), 8).ok()).unwrap_or(0);
        let locked = info.lines().filter(|l| l.starts_with("lock:")).any(|l| {
            let mut words = l.split_whitespace().rev();
            let (end, start) = (words.next().unwrap_or_default(), words.next().and_then(|w| w.parse::<u64>().ok()));
            start.is_some_and(|s| s <= 101) && (end == "EOF" || end.parse::<u64>().is_ok_and(|e| e >= 101))
        });
        (flags & 3 != 0, locked)
    }

    /// These had it one after the other, and never two at once. One that QEMU refused is not among them: it has the lock for an
    /// instant, while it looks at whether another one has it.
    fn never_two(&self, what: &str, pids: &[u32]) {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && pids.iter().any(|p| self.seen.lock().unwrap().get(p).is_none_or(|h| h.locked.is_none())) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (seen, longest) = (self.seen.lock().unwrap().clone(), *self.longest.lock().unwrap());
        for (at, what) in &*self.told.lock().unwrap() {
            println!("  {at} ms {what}");
        }
        for two in pids.windows(2) {
            let (first, second) = (seen.get(&two[0]).copied().unwrap_or_default(), seen.get(&two[1]).copied().unwrap_or_default());
            let (Some(_), Some(left), Some(took)) = (first.locked, first.open, second.locked) else { panic!("{what}: they were not seen with the disk: {first:?} {second:?}") };
            assert!(left < took, "{what}: TWO AT ONCE with the same disk, for {:?} or more", left - took);
            println!("{what}: the second took the disk {:?} after the first was last seen with it; at most {longest:?} between two looks", took - left);
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[test]
fn the_lock_of_qemu_is_read_from_the_kernel() {
    let of = |flags: &str, range: &str| Watch::read(&format!("pos:\t0\nflags:\t{flags}\nmnt_id:\t29\nlock:\t1: OFDLCK ADVISORY  READ -1 00:1f:77 {range}\n"));
    assert_eq!(of("02100002", "100 101"), (true, true));
    assert_eq!(of("02100002", "100 100"), (true, false));
    assert_eq!(of("02100000", "201 201"), (false, false));
    assert_eq!(of("0100002", "0 EOF"), (true, true));
    assert_eq!(Watch::read("pos:\t0\nflags:\t0100001\n"), (true, false));
}

fn pid(m: &Manager) -> u32 {
    m.entry(VM).unwrap().runtime().unwrap().pid
}

#[tokio::test]
async fn another_node_takes_it_and_the_first_one_lets_go() {
    it_goes_to_another_node(20_000, true).await;
}

/// The same with so little time that on a slow computer the first one may let go before the other one gets to the lock.
#[tokio::test]
async fn two_nodes_never_have_it_at_once_however_little_time_there_is() {
    it_goes_to_another_node(6_000, false).await;
}

async fn it_goes_to_another_node(given: u64, refused: bool) {
    let p = Pair::new("uefi").await;
    let id = p.identity();
    assert!(p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("does not see its configuration"));
    p.a.start(VM).await.unwrap();
    let watch = Watch::new(&p.root, &p.a.disk_file(&p.a.entry(VM).unwrap().vm(), 0).unwrap());
    let first = pid(&p.a);
    Pair::io(&p.a, "write -P 7 0 1M").await;
    Pair::io(&p.a, "flush").await;
    // It has nothing to boot, and looking for it without rest takes a slow computer from everything else: with an AMD and a node that
    // is a machine too, the other one took longer to get to the lock than the time that there is. Stopped, it has its disk all the same.
    p.a.entry(VM).unwrap().qmp("stop", None).await.unwrap();
    let vars = qemu::vars_path(&p.a.vm_dir(VM));
    let deadline = guard::now() + given;
    watch.tell("the first one has a deadline");
    p.a.ha_extend(VM, None, 1, deadline).await.unwrap();
    let told = p.b.ha_can_start(VM, &id).await;
    assert_eq!(told["yes"], true, "{told}");

    // Too early, and with a wrong clock: the lock of QEMU is what is left.
    watch.tell("the second one is asked for");
    FAR.lock().unwrap().push(p.b.data.clone());
    let Err(early) = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await else {
        let left = deadline as i128 - guard::now() as i128;
        watch.tell("the second one started");
        watch.never_two("with little time", &[first, pid(&p.b)]);
        assert!(!refused, "it was not refused: it started when the first one had {left} ms left");
        assert!(is_off(&p.a).await, "the first one has {left} ms left");
        return;
    };
    let e = p.b.entry(VM).unwrap();
    assert!(early.status == StatusCode::LOCKED && e.runtime().is_none(), "{early:?}");
    // QEMU itself refused, because another one has the disk, and not because its drive does not answer.
    let log = std::fs::read_to_string(p.b.vm_dir(VM).join("qemu.log")).unwrap();
    let another = e.ha.locked.lock().unwrap().is_some_and(|(.., another)| another);
    assert!(is_lock_refused(&log) && another && e.ha.stuck.load(Ordering::SeqCst) == 0, "{early:?}: {log}");
    assert!(p.a.entry(VM).unwrap().runtime().is_some(), "it was refused for something else");

    // Nobody renews: `a` loses it by itself.
    until("ended", async || is_off(&p.a).await).await;
    let before = std::fs::read(&vars).unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(std::fs::read(qemu::vars_path(&p.b.vm_dir(VM))).unwrap().len(), before.len());
    let second = pid(&p.b);
    watch.never_two("when it ended", &[first, second]);
    let mine = p.b.entry(VM).unwrap().vm();
    assert_eq!((mine.disks[0].place.as_ref().unwrap().location.as_str(), mine.settings.autostart.is_none()), ("store", true));
    let (address, _) = p.b.tap(&p.b.entry(VM).unwrap()).await.unwrap();
    assert_eq!(tokio::task::spawn_blocking(move || crate::manager::backup::tests::read(&address, 0, 0)).await.unwrap(), 7);

    // The first one cannot have it back with an old order, and finds out that it is not its own.
    assert!(p.a.ha_start(VM, &id, 1, guard::now() + 60_000).await.is_err());
    let e = p.a.entry(VM).unwrap();
    p.a.check_owner(&e).await;
    assert!(p.a.entry(VM).is_err());
    let disk = p.b.disk_file(&mine, 0).unwrap();
    p.a.clean_leftovers().await;
    assert!(disk.exists() && p.b.entry(VM).unwrap().runtime().is_some());

    // And back again.
    p.b.ha_stop(VM, None, 3).await.unwrap();
    p.a.ha_start(VM, &id, 4, guard::now() + 60_000).await.unwrap();
    watch.never_two("and back", &[first, second, pid(&p.a)]);
    p.b.check_owner(&p.b.entry(VM).unwrap()).await;
    assert!(p.b.entry(VM).is_err());
    // Without protection nobody else may start it.
    p.a.ha_free(VM, None, 4).await.unwrap();
    until("withdrawn", async || p.b.ha_can_start(VM, &id).await["yes"] == false).await;
    // Nor because of a copy that was asked for before and is written after.
    let e = p.a.entry(VM).unwrap();
    until("nothing is shared", async || p.a.record_of(&e).shared.is_none()).await;
    p.a.publish_again(&e).await.unwrap();
    assert!(p.a.record_of(&e).shared.is_none() && p.b.ha_can_start(VM, &id).await["yes"] == false);
}

/// One that comes from its number, as those of before, and one of its own.
#[tokio::test]
async fn the_node_that_takes_it_gives_it_the_same_addresses() {
    let p = Pair::new("bios").await;
    let with = |second: Value| Settings { networks: serde_json::from_value(json!([{ "slot": 0, "mode": "user" }, second])).unwrap(), ..p.a.view(VM).unwrap().vm.settings };
    for second in [json!({ "slot": 1, "mode": "bridge", "bridge": "br0" }), json!({ "slot": 1, "mode": "user" })] {
        p.a.update(VM, with(second), false).await.unwrap();
    }
    let macs = p.a.view(VM).unwrap().macs;
    assert!(macs[0].starts_with("52:54:00:") && macs[1].starts_with("56:6f:"), "{macs:?}");
    let id = p.left().await;
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(p.b.view(VM).unwrap().macs, macs);
}

/// Another node started it while it ran here without a deadline. It writes nothing more, it is not ended, and nothing lets it go on
/// but a person, unless the other one has had its disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_copy_is_paused_and_a_person_decides() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert!(said(p.a.ha_hold(VM, None).await).contains("deadline") && !p.a.is_held(VM), "its deadline sees to it");
    p.a.ha_free(VM, None, 1).await.unwrap();
    let e = p.a.entry(VM).unwrap();
    until("withdrawn", async || p.a.record_of(&e).shared.is_none()).await;
    let pid = e.runtime().unwrap().pid;
    let runs = async || Entry::qmp(&e, "query-status", None).await.is_ok_and(|s| s["status"] == "running");
    assert!(runs().await && !is_frozen(pid));

    p.a.ha_hold(VM, Some(&id)).await.unwrap();
    let paused = |m: &Manager| {
        let (s, v) = (state(m), json!(m.view(VM).unwrap()));
        assert_eq!((&s["state"], &s["until"], &s["held"], &s["marked"]), (&json!("running"), &Value::Null, &json!(true), &json!(false)));
        assert_eq!((&v["status"], &v["problem"]), (&json!("paused"), &json!(HELD)));
        assert!(is_frozen(pid));
    };
    paused(&p.a);
    let now = Instant::now();
    assert_eq!(p.a.ha_can_start(VM, &id).await["yes"], false);
    let refused = [
        said(p.a.command(VM, "cont").await),
        said(p.a.command(VM, "system_reset").await),
        said(p.a.shutdown(VM).await),
        said(p.a.suspend(VM).await),
        said(p.a.screen(VM).await),
        said(p.a.ha_extend(VM, None, 2, guard::now() + 60_000).await),
    ];
    assert!(refused.iter().all(|r| r == HELD) && now.elapsed() < Duration::from_secs(5), "{refused:?} {:?}", now.elapsed());
    paused(&p.a);

    // The next server finds it so, also if somebody let its process go on.
    p.a.disconnect().await;
    p.a.signal(pid, sysinfo::Signal::Continue).unwrap();
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    next.refresh(&next.entry(VM).unwrap()).await;
    paused(&next);
    drop(next);

    // Nobody else has had it.
    p.a.let_held_go_on(VM).await.unwrap();
    assert!(runs().await && !p.a.is_held(VM) && state(&p.a)["held"].is_null());
    assert_eq!(p.a.view(VM).unwrap().status, "running");
    assert!(p.a.let_held_go_on(VM).await.is_err());

    // Another one takes it. Here only the lock of its disk keeps it from running.
    p.a.publish(&e, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap_err();
    p.a.ha_hold(VM, None).await.unwrap();
    let why = said(p.a.let_held_go_on(VM).await);
    assert!(why.contains("has written on its disk since"), "{why}");
    paused(&p.a);
    let now = Instant::now();
    p.a.stop(VM).await.unwrap();
    assert!(e.runtime().is_none() && now.elapsed() < Duration::from_secs(4), "{:?}", now.elapsed());
    p.a.check_owner(&e).await;
    assert!(p.a.entry(VM).is_err(), "it is of the other one");
}

/// Nobody can ask a node that died, so its rules are where the others look for the machine.
#[tokio::test]
async fn the_rules_of_a_machine_are_known_when_its_node_has_died() {
    use oxhive_backup::retention::Keep;
    let p = Pair::new("bios").await;
    let id = p.identity();
    let (backups, snapshots) = (OwnRule { keep: Keep::last(9), protect_days: Some(20) }, |h| SnapshotRule { every_hours: Some(h), keep: Keep::last(5) });
    let own = |m: &Manager| json!([m.own_rules().get(&VM), m.snapshot_rules_view().unwrap()["own"][VM.to_string()]]);
    p.a.set_own_rule(VM, Some(backups.clone())).unwrap();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 6_000).await.unwrap();
    // Also what is decided later, while it runs.
    p.a.set_own_snapshot_rule(VM, Some(snapshots(2))).unwrap();
    until("ended", async || is_off(&p.a).await).await;
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(own(&p.b), json!([backups, snapshots(2)]));

    // The first one comes back, and keeps nothing of what is not its own.
    p.a.check_owner(&p.a.entry(VM).unwrap()).await;
    assert!(p.a.entry(VM).is_err());
    for f in ["backup-rules.json", "snapshot-rules.json"] {
        let v: Value = serde_json::from_slice(&std::fs::read(p.a.data.join(f)).unwrap()).unwrap();
        assert_eq!(v["machines"], json!({}), "{f}");
    }
    // What was changed on the other one is what comes back.
    p.b.set_own_rule(VM, None).unwrap();
    p.b.set_own_snapshot_rule(VM, Some(snapshots(3))).unwrap();
    until("told", async || p.b.entry(VM).unwrap().ha.copied.lock().await.as_ref().is_some_and(|s| s.contains("\"every_hours\":3"))).await;
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.a.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(own(&p.a), json!([null, snapshots(3)]));
}

/// The machine is of this node since the first try, and only the one that goes well has somebody to tell it to.
#[tokio::test]
async fn what_came_with_a_machine_is_told_although_its_first_start_failed() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let late = said(p.b.ha_start(VM, &id, 2, guard::now()).await);
    assert!(late.contains(LATE) && p.b.entry(VM).is_ok_and(|e| e.runtime().is_none()), "{late}");
    let brought = p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert!(p.b.tell_brought(VM, brought).await.unwrap().starts_with("From "));
    // Once.
    p.b.ha_stop(VM, None, 3).await.unwrap();
    assert!(p.b.ha_start(VM, &id, 4, guard::now() + 60_000).await.unwrap().is_none());
}

/// With a drive that keeps the locks of the node that died, the others take turns until one can start it.
#[tokio::test]
async fn a_node_that_could_not_start_it_does_not_hide_how_it_was_protected() {
    let p = Pair::new("bios").await;
    let every = |hours: Option<u32>| serde_json::from_value(json!({ "every_hours": hours, "keep": 7 })).unwrap();
    p.a.set_backup_policy(every(Some(24))).unwrap();
    let id = p.left().await;
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now()).await).contains(LATE));
    p.a.set_backup_policy(every(None)).unwrap();
    let brought = p.a.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    let told = p.a.tell_brought(VM, brought).await.unwrap();
    assert!(told.contains("It is less protected here: no automatic backups are made, and it had one every 24 hours"), "{told}");
}

/// Two clusters with the same shared location: the higher number is no proof that the other one is gone.
#[tokio::test]
async fn another_cluster_waits_until_it_is_seen_that_nobody_runs_it() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.ha_is_of("old", 10);
    p.b.ha_is_of("new", 1_000_000);
    p.a.start(VM).await.unwrap();
    let running = {
        let a = p.a.clone();
        tokio::spawn(async move {
            loop {
                a.ha_extend(VM, None, 5, guard::now() + 60_000).await.unwrap();
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        })
    };
    until("shared", async || !p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("does not see its configuration")).await;

    // While its sign changes, however long it waits. Without this, only the lock of the disk would be left.
    for _ in 0..20 {
        let told = p.b.ha_can_start(VM, &id).await;
        assert!(told["yes"] == false && told["why"].as_str().unwrap().contains("in another cluster"), "{told}");
        let early = p.b.ha_start(VM, &id, 1_000_001, guard::now() + 60_000).await.unwrap_err();
        assert!(early.status == StatusCode::LOCKED && early.message.contains("in another cluster"), "{early:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(p.b.entry(VM).is_err(), "it left something of it here");

    // It is gone: the sign stays as it was, and it starts.
    running.abort();
    p.a.ha_stop(VM, None, 5).await.unwrap();
    until("seen that it is gone", async || p.b.ha_can_start(VM, &id).await["yes"] == true).await;
    p.b.ha_start(VM, &id, 1_000_001, guard::now() + 60_000).await.unwrap();

    // The old one sees the number and the sign of the new one, and does not take it back.
    let back = said(p.a.ha_start(VM, &id, 6, guard::now() + 60_000).await);
    assert!(back.contains("another cluster"), "{back}");
}

/// Of its own cluster it waits for nothing.
#[tokio::test]
async fn the_same_cluster_does_not_wait_for_its_own_signs() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    for m in [&p.a, &p.b] {
        m.ha_is_of("one", 100);
    }
    p.a.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    until("signed", async || std::fs::read_dir(p.root.join("shared/oxhive-machines").join(format!("{VM}-{id}"))).unwrap().flatten().any(|f| f.file_name() == "one.sign")).await;
    p.a.ha_stop(VM, None, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
}

/// A cluster that begins again with lower numbers says it, and what it has to go above.
#[tokio::test]
async fn a_cluster_below_the_numbers_of_another_says_it() {
    let p = Pair::new("bios").await;
    p.a.ha_is_of("old", 600);
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 500, guard::now() + 60_000).await.unwrap();
    let id = p.identity();
    p.a.ha_stop(VM, None, 500).await.unwrap();
    p.b.ha_is_of("new", 40);
    until("said", async || p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("number 500 by another cluster, and this one goes by 40")).await;
    assert_eq!(p.b.ha_list()["highest"], 500);
    assert_eq!(p.a.ha_list()["highest"], 0);
    p.b.ha_is_of("new", 501);
    until("above", async || p.b.ha_can_start(VM, &id).await["yes"] == true).await;
}

/// Two nodes of a cluster that know who has access, and machine 100 with a tag that gives it.
async fn known_pair() -> (Pair, Arc<Cluster>, Arc<crate::auth::Auth>, Arc<crate::auth::Auth>, String) {
    known_pair_of(&[("root", None, "administrator", None)]).await
}

/// The same, with these people on both.
async fn known_pair_of(us: &[(&str, Option<&str>, &str, Option<u32>)]) -> (Pair, Arc<Cluster>, Arc<crate::auth::Auth>, Arc<crate::auth::Auth>, String) {
    let p = Pair::new("bios").await;
    [&p.a, &p.b].into_iter().for_each(|m| crate::manager::tags::lab::people(m, us));
    let id = p.identity();
    let (a, b) = (follow(&p.a, Some(&["a", "b"])), follow(&p.b, Some(&["a", "b"])));
    let c = Cluster::new();
    p.a.follow_shelf(Box::new(Seat(c.clone(), "a")));
    p.b.follow_shelf(Box::new(Seat(c.clone(), "b")));
    c.write("ha-vm-100", Some("{}".into()), 0).unwrap();
    let s = crate::model::Settings { tags: vec!["web".into()], ..p.a.entry(VM).unwrap().vm().settings };
    p.a.update(VM, s, false).await.unwrap();
    accept(&p.a, &a, VM, "ana");
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert!(tell(&p.a).await, "{:?}", p.a.access_untold());
    (p, c, a, b, id)
}

async fn tell(m: &Arc<Manager>) -> bool {
    m.tell_cluster(&m.entry(VM).unwrap()).await
}

/// The only copy of the configuration that there is beside the disks.
fn left_file(p: &Pair) -> PathBuf {
    let dir = std::fs::read_dir(p.root.join("shared/oxhive-machines")).unwrap().next().unwrap().unwrap().path();
    std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).find(|f| f.extension().is_some_and(|x| x == "json")).unwrap()
}

/// Whoever has a machine by its tag goes on having it after its node dies, and not if it was taken off.
#[tokio::test]
async fn who_has_a_machine_by_its_tag_keeps_it_when_its_node_has_died() {
    let (p, c, a, b, id) = known_pair().await;
    // The project is full there with one that is only counted.
    b.accept(7, &["web".into()]).unwrap();
    assert_eq!(c.slip(VM)["access"]["tags"]["web"]["by"], "ana");
    assert!(!std::fs::read_to_string(left_file(&p)).unwrap().contains("ana"), "nothing of it is beside the disks");
    p.a.ha_stop(VM, None, 1).await.unwrap();
    // What it reads at first is from before.
    c.behind.store(2, Ordering::SeqCst);
    let brought = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(p.b.entry(VM).unwrap().runtime().is_some());
    assert!(tell(&p.b).await, "{:?}", p.b.access_untold());
    assert!(counts(&b, VM), "a full project keeps nothing out");
    let said = p.b.tell_brought(VM, brought).await.unwrap();
    assert!(said.contains("Its tag web counts here, accepted in ") && said.contains(" by ana"), "{said}");
    assert_eq!(p.b.accepted_tags()["web"][0]["by"], "ana");
    assert_eq!(p.b.known_of(VM), (false, None));
    // A late write of the one before is refused. With nothing new to say it does not even ask.
    *p.a.entry(VM).unwrap().ha.told.file.lock().unwrap() = Some((1, "late".into()));
    assert!(!tell(&p.a).await);
    assert!(p.a.access_untold()[0]["why"].as_str().unwrap().contains("has the machine now"), "{:?}", p.a.access_untold());
    assert_eq!(c.slip(VM)["epoch"], 2);

    // Taken off on the second one: the first one does not bring it back.
    b.untag(VM, &[]).unwrap();
    p.b.sign_tags(Some(VM), "eva");
    assert!(tell(&p.b).await);
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.a.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert!(tell(&p.a).await);
    assert!(p.a.entry(VM).unwrap().vm().settings.tags == ["web"] && !counts(&a, VM));
    assert_eq!(p.a.known_of(VM), (false, None), "it is not lost: somebody took it off");

    // Without protection, nothing is left of it.
    p.a.ha_free(VM, None, 3).await.unwrap();
    until("gone", async || c.slip(VM).is_null()).await;
}

#[tokio::test]
async fn a_changed_configuration_starts_and_gives_nothing() {
    let (p, _c, a, b, id) = known_pair().await;
    let file = left_file(&p);
    p.a.ha_stop(VM, None, 1).await.unwrap();
    a.untag(VM, &[]).unwrap();
    p.a.sign_tags(Some(VM), "ana");
    assert!(tell(&p.a).await);
    // Somebody who writes there says that it is accepted.
    let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v["rules"]["tags"] = json!({ "web": { "rev": 99, "on": true, "by": "root", "node": "a", "at": 1 } });
    v["vm"]["settings"]["name"] = json!("changed");
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(p.b.entry(VM).unwrap().runtime().is_some(), "nobody switches it off like that");
    assert!(tell(&p.b).await);
    assert!(!counts(&b, VM));
    assert!(p.b.known_of(VM).0);
    // It lasts until a person has seen it, also after a restart.
    assert!(p.b.record_of(&p.b.entry(VM).unwrap()).odd);
}

#[tokio::test]
async fn an_old_configuration_put_back_is_noticed_and_the_access_is_the_last_one() {
    let (p, _c, _a, b, id) = known_pair().await;
    let file = left_file(&p);
    let old = std::fs::read(&file).unwrap();
    p.a.ha_extend(VM, None, 5, guard::now() + 60_000).await.unwrap();
    until("told", async || p.a.entry(VM).unwrap().ha.told.file.lock().unwrap().as_ref().is_some_and(|f| f.0 == 5)).await;
    assert!(tell(&p.a).await);
    p.a.ha_stop(VM, None, 5).await.unwrap();
    std::fs::remove_file(left_file(&p)).unwrap();
    std::fs::write(&file, old).unwrap();
    p.b.ha_start(VM, &id, 6, guard::now() + 60_000).await.unwrap();
    assert!(tell(&p.b).await);
    assert!(p.b.known_of(VM).0 && counts(&b, VM));
}

/// The cluster cannot be asked: the machine starts, and its access comes when it can.
#[tokio::test]
async fn a_start_does_not_wait_for_the_cluster() {
    let (p, c, _a, b, id) = known_pair().await;
    p.a.ha_stop(VM, None, 1).await.unwrap();
    c.cut.lock().unwrap().insert("b");
    let brought = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(p.b.entry(VM).unwrap().runtime().is_some() && !tell(&p.b).await && !counts(&b, VM));
    let said = p.b.tell_brought(VM, brought).await.unwrap();
    assert!(said.contains("if the cluster says that it was accepted"), "{said}");
    assert!(p.b.cut_off().await.unwrap().contains("majority"));
    c.cut.lock().unwrap().clear();
    p.b.mind_cluster(false).await;
    assert!(counts(&b, VM) && p.b.access_untold().is_empty() && p.b.cut_off().await.is_none());
}

/// What is taken off on a node that is cut off holds in the end on the one that has the machine.
#[tokio::test]
async fn what_was_taken_off_while_cut_off_wins_when_its_node_is_back() {
    let (p, c, a, b, id) = known_pair().await;
    p.a.ha_stop(VM, None, 1).await.unwrap();
    c.cut.lock().unwrap().insert("a");
    a.untag(VM, &[]).unwrap();
    p.a.sign_tags(Some(VM), "ana");
    p.a.settle_access().await;
    assert!(p.a.access_untold()[0]["why"].as_str().unwrap().contains("majority"), "{:?}", p.a.access_untold());
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(tell(&p.b).await && counts(&b, VM), "nobody could know it");
    // It sees in the shared location that the machine is another one's, and it is still cut off.
    p.a.check_owner(&p.a.entry(VM).unwrap()).await;
    assert!(p.a.entry(VM).is_err());
    p.a.mind_cluster(true).await;
    assert_eq!(p.a.access_untold()[0]["gone"], true, "{:?}", p.a.access_untold());
    c.cut.lock().unwrap().clear();
    p.a.mind_cluster(false).await;
    assert!(p.a.access_untold().is_empty() && c.names().iter().any(|k| k.starts_with("copy-off-100-")), "{:?}", c.names());
    p.b.mind_cluster(false).await;
    assert!(!counts(&b, VM));
    assert_eq!(c.slip(VM)["access"]["tags"]["web"]["on"], false);
    assert!(!c.names().iter().any(|k| k.starts_with("copy-off-")), "{:?}", c.names());
    // Accepted later on purpose, it stays.
    accept(&p.b, &b, VM, "eva");
    p.b.mind_cluster(true).await;
    assert!(counts(&b, VM));
}

#[tokio::test]
async fn an_older_node_or_an_old_cluster_gives_no_access_and_it_is_said() {
    for case in ["nothing", "older", "alone", "other"] {
        let (p, c, _a, b, id) = known_pair().await;
        let file = left_file(&p);
        p.a.ha_stop(VM, None, 1).await.unwrap();
        match case {
            "nothing" => drop(c.look.lock().unwrap().records.remove("copy-100")),
            "alone" => {
                let mut l = c.look.lock().unwrap();
                l.applied += 1_000_000;
                l.alone = l.applied;
            }
            // Its number was of another machine, which nobody swept away.
            "other" => {
                let mut v = c.slip(VM);
                v["identity"] = json!("another");
                c.look.lock().unwrap().records.get_mut("copy-100").unwrap().value = v.to_string();
            }
            _ => {
                c.look.lock().unwrap().older = true;
                let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
                v.as_object_mut().unwrap().remove("tells");
                v["epoch"] = json!(4);
                std::fs::remove_file(&file).unwrap();
                std::fs::write(file.with_file_name("4.json"), serde_json::to_vec(&v).unwrap()).unwrap();
            }
        }
        p.b.ha_start(VM, &id, 5, guard::now() + 60_000).await.unwrap();
        assert!(tell(&p.b).await, "{case}: {:?}", p.b.access_untold());
        let (changed, why) = p.b.known_of(VM);
        assert!(!counts(&b, VM) && !changed && why.is_some(), "{case}: {why:?}");
        assert_eq!(c.slip(VM)["identity"], json!(id), "{case}");
        // Accepted here, there is nothing left to say.
        accept(&p.b, &b, VM, "eva");
        assert!(tell(&p.b).await && p.b.known_of(VM).1.is_none(), "{case}");
    }
}

/// The groups of the networks of each node come from the cluster, and never from what is beside the disks. The machine does
/// not get to run on `b`, because the module there gives no interface.
#[tokio::test]
async fn the_groups_of_its_networks_come_from_the_cluster_and_not_from_the_file() {
    use crate::manager::migrate::tests::groups::module;
    let on = |c: &Cluster, g: &str| c.slip(VM)["access"]["groups"][g]["on"].as_bool();
    for known in [true, false] {
        let (p, c, _a, _b, id) = known_pair().await;
        let (a, b) = (module(&p.a, &["db", "web", "out"]), module(&p.b, &["web", "out", "bad", "more"]));
        // One that had its number.
        b.lock().unwrap().get_mut("out").unwrap().insert(VM);
        for g in ["db", "web", "out"] {
            a.lock().unwrap().get_mut(g).unwrap().insert(VM);
        }
        let e = p.a.entry(VM).unwrap();
        let mut vm = e.vm();
        vm.settings.networks = serde_json::from_value(json!([{ "mode": "named", "network": "red" }])).unwrap();
        p.a.save(&e, vm).unwrap();
        p.a.sync_ports().await.unwrap();
        assert!(tell(&p.a).await && on(&c, "out") == Some(true), "{:?}", p.a.access_untold());
        a.lock().unwrap().get_mut("out").unwrap().remove(&VM);
        p.a.sync_ports().await.unwrap();
        assert!(tell(&p.a).await && on(&c, "out") == Some(false) && on(&c, "db") == Some(true), "{}", c.slip(VM));
        p.a.ha_extend(VM, None, 5, guard::now() + 60_000).await.unwrap();
        until("told", async || p.a.entry(VM).unwrap().ha.told.file.lock().unwrap().as_ref().is_some_and(|f| f.0 == 5)).await;
        assert!(tell(&p.a).await);
        p.a.ha_stop(VM, None, 5).await.unwrap();
        let file = left_file(&p);
        let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        v["rules"]["groups"] = json!(["bad", "web"]);
        std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
        if !known {
            c.look.lock().unwrap().records.remove("copy-100");
        }
        c.cut.lock().unwrap().insert("b");
        let e = p.b.ha_start(VM, &id, 6, guard::now() + 60_000).await.expect_err("without an interface");
        assert!(e.message.contains("there is no interface"), "{}", e.message);
        let has = |g: &str| b.lock().unwrap()[g].contains(&VM);
        // While it waits it is in none, and it is told. Somebody puts it in one without waiting.
        assert!(!tell(&p.b).await && p.b.access_unread(VM));
        assert!(["web", "out", "bad", "more"].iter().all(|g| !has(g)), "{known}");
        b.lock().unwrap().get_mut("more").unwrap().insert(VM);
        p.b.sync_ports().await.unwrap();
        c.cut.lock().unwrap().clear();
        assert!(tell(&p.b).await && !p.b.access_unread(VM), "{:?}", p.b.access_untold());
        assert!(has("more") && on(&c, "more") == Some(true), "{known}: {}", c.slip(VM));
        assert!(has("web") == known && !has("bad") && !has("out"), "{known}");
        let left = p.b.left_groups_view();
        if !known {
            // They are named, and nobody takes them from here for known.
            assert_eq!(left[0]["groups"], json!(["bad", "web"]));
            assert!(tell(&p.b).await && c.slip(VM)["access"]["groups"].as_object().unwrap().len() == 1, "{}", c.slip(VM));
            continue;
        }
        assert_eq!(left[0]["groups"], json!(["db"]));
        assert_eq!((on(&c, "web"), on(&c, "db"), on(&c, "out")), (Some(true), Some(true), Some(false)), "{}", c.slip(VM));

        // It was taken out on `a` while nobody heard it.
        let off = json!({ "identity": id, "name": "a", "tags": {}, "groups": { "web": { "rev": 90, "on": false, "node": "a" } } });
        c.write("copy-off-100-ab12", Some(off.to_string()), 0).unwrap();
        p.b.mind_cluster(false).await;
        assert!(!has("web") && on(&c, "web") == Some(false) && on(&c, "db") == Some(true), "{}", c.slip(VM));
        assert_eq!(p.b.left_groups_view(), left, "it is still told from where it came");
        assert!(!c.names().iter().any(|k| k.starts_with("copy-off-")), "{:?}", c.names());
        // Put in it later on purpose, it stays.
        b.lock().unwrap().get_mut("web").unwrap().insert(VM);
        p.b.sync_ports().await.unwrap();
        assert!(tell(&p.b).await && on(&c, "web") == Some(true));
    }
}

/// After the cluster is made again, each node tells again what it has.
#[tokio::test]
async fn the_records_come_back_and_those_of_nobody_go_away() {
    let (p, c, _a, _b, _id) = known_pair().await;
    c.look.lock().unwrap().records.remove("copy-100");
    p.a.mind_cluster(true).await;
    assert_eq!(c.slip(VM)["access"]["tags"]["web"]["on"], true);
    c.write("copy-7", Some("{}".into()), 0).unwrap();
    p.b.sweep_now().await;
    p.b.sweep_now().await;
    assert!(!c.names().contains(&"copy-7".into()) && c.names().contains(&"copy-100".into()), "{:?}", c.names());
}

/// Who has it by a tag is what the cluster says: not what is beside the disks, in either sense, nor what was accepted there of
/// another machine that had its number.
#[tokio::test]
async fn neither_the_file_nor_an_earlier_machine_with_its_number_say_who_has_it() {
    for says in [true, false] {
        let (p, c, _a, b, id) = known_pair().await;
        b.accept(VM, &["web".into()]).unwrap();
        let file = left_file(&p);
        p.a.ha_stop(VM, None, 1).await.unwrap();
        let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert!(v["rules"]["tags"].is_null() && !v["rules"]["people"].is_null(), "{v}");
        v["rules"]["tags"] = json!({ "web": { "rev": u64::MAX, "on": !says, "by": "root", "node": "a", "at": 1 } });
        std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
        c.cut.lock().unwrap().insert("b");
        p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
        assert!(!tell(&p.b).await && !counts(&b, VM), "nothing counts until the cluster is read");
        let mut slip = c.slip(VM);
        slip["access"]["tags"]["web"]["on"] = json!(says);
        c.look.lock().unwrap().records.get_mut("copy-100").unwrap().value = slip.to_string();
        c.cut.lock().unwrap().clear();
        assert!(tell(&p.b).await, "{:?}", p.b.access_untold());
        assert_eq!(counts(&b, VM), says);
    }
}

/// Nobody is told to be without a machine that they get as soon as the cluster is read, and they are if they do not.
#[tokio::test]
async fn whoever_has_it_by_its_tag_is_not_said_to_be_without_it() {
    let (p, c, a, b, id) = known_pair_of(&[("root", None, "administrator", None), ("eva", Some("e1"), "viewer", Some(0))]).await;
    for auth in [&a, &b] {
        let g = serde_json::from_value(json!({ "person": { "name": "eva", "grants": [{ "role": "operator", "on": { "kind": "tag", "tag": "web" } }] } })).unwrap();
        auth.change_grants(g, &Default::default(), None).unwrap();
    }
    p.a.publish(&p.a.entry(VM).unwrap(), 1).await.unwrap();
    assert!(tell(&p.a).await);
    p.a.ha_stop(VM, None, 1).await.unwrap();
    c.cut.lock().unwrap().insert("b");
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(!counts(&b, VM) && p.b.left_notices().is_empty(), "{:?}", p.b.left_notices());
    c.cut.lock().unwrap().clear();
    assert!(tell(&p.b).await && counts(&b, VM) && p.b.left_notices().is_empty(), "{:?}", p.b.left_notices());
    b.untag(VM, &[]).unwrap();
    let told = p.b.left_notices();
    assert!(told.len() == 1 && told[0]["detail"].as_str().unwrap().contains("it was of eva, who do not"), "{told:?}");
}

/// It is moved all the same, because one that is off serves nobody, and who is without it is told by name.
#[tokio::test]
async fn an_alert_names_who_is_without_the_machine_that_came() {
    use crate::manager::tags::lab::{follow, people};
    let p = Pair::new("bios").await;
    let root = ("root", None, "administrator", None);
    people(&p.a, &[root, ("ana", None, "operator", Some(VM)), ("eva", Some("e1"), "operator", Some(VM)), ("leo", Some("l1"), "operator", Some(VM)), ("off", None, "viewer", Some(VM + 1))]);
    // Leo is somebody else's name here, and he has all the machines. Another ana is not that one.
    people(&p.b, &[root, ("ana", None, "administrator", None), ("eva.b", Some("e1"), "viewer", None), ("l", Some("l1"), "operator", None)]);
    let a = follow(&p.a, None);
    let id = p.left().await;
    follow(&p.b, None);
    let brought = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(p.b.entry(VM).unwrap().runtime().is_some());
    let told = p.b.left_notices();
    let text = told[0]["detail"].as_str().unwrap();
    // The folder has no names. Eva is known here, by another one, and this node was not told who the other is.
    let copy = p.b.entry(VM).unwrap().ha.copied.lock().await.clone();
    assert!(!copy.unwrap_or_default().contains("ana") && !json!(p.b.all_that_came()).to_string().contains("ana"));
    assert!(text.contains("it was of eva.b and 1 person or token whose name is not known here, who do not"), "{text}");
    // It was told when its node lived.
    let names = [(id.clone(), a.holders(VM).people.into_iter().map(|h| h.name).collect::<Vec<_>>())];
    std::fs::write(p.b.data.join("names-of-others.json"), json!({ "ab": BTreeMap::from(names) }).to_string()).unwrap();
    let told = p.b.left_notices();
    let text = told[0]["detail"].as_str().unwrap();
    assert!(text.contains("it was of ana and eva, who do not have all of that here") && !["leo", "root", "off"].iter().any(|n| text.contains(n)), "{text}");
    let said = p.b.tell_brought(VM, brought).await.unwrap();
    assert!(said.contains("also of 2 people") && !said.contains("eva"), "{said}");
    // It is told after starting again too, and not once the machine is gone from here.
    assert!(p.b.data.join("left-behind.json").exists());
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.b.vms.write().unwrap().remove(&VM);
    assert!(p.b.left_notices().is_empty());
}

/// What QEMU says that the processor has, for each thing that Windows looks for.
async fn helps(m: &Manager) -> Vec<Value> {
    let e = m.entry(VM).unwrap();
    let cpu = e.qmp("query-cpus-fast", None).await.unwrap()[0]["qom-path"].take();
    let mut all = vec![];
    for help in qemu::WINDOWS_HELPS {
        let name = help.split('=').next().unwrap();
        all.push(e.qmp("qom-get", Some(json!({ "path": cpu, "property": name }))).await.unwrap());
    }
    all
}

#[tokio::test]
async fn a_machine_for_windows_starts_the_same_on_another_node() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    let settings = p.a.entry(VM).unwrap().vm().settings;
    p.a.start(VM).await.unwrap();
    let without = helps(&p.a).await;
    p.a.stop(VM).await.unwrap();
    p.a.update(VM, crate::model::Settings { system: crate::model::System::Windows, ..settings }, false).await.unwrap();
    let e = p.a.entry(VM).unwrap();
    p.a.save(&e, Vm { clock: Some(-28_800), ..e.vm() }).unwrap();
    p.a.start(VM).await.unwrap();
    let with = helps(&p.a).await;
    if p.a.entry(VM).unwrap().qmp("query-kvm", None).await.unwrap()["enabled"] == true {
        assert!(with.iter().zip(&without).all(|(a, b)| a != b), "{with:?} {without:?}");
    }
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    p.a.ha_stop(VM, None, 1).await.unwrap();
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(helps(&p.b).await, with);
    assert_eq!(p.b.entry(VM).unwrap().vm().settings.system, crate::model::System::Windows);
    // With the clock as its system keeps it.
    assert_eq!(p.b.entry(VM).unwrap().vm().clock, Some(-28_800));
}

/// Without them only the deadline keeps two copies apart: nobody is given that from now on, and nobody loses it either.
#[tokio::test]
async fn one_without_locks_is_not_offered_and_who_had_it_keeps_it() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    let shared = p.root.join("shared");
    let loose = |yes: bool| if yes { std::fs::write(shared.join("is-loose"), "").unwrap() } else { std::fs::remove_file(shared.join("is-loose")).unwrap() };
    let there = async || p.b.ha_can_start(VM, &id).await;

    // It is protected, and only starts again here.
    loose(true);
    p.a.look_at_storage().await;
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert_eq!(there().await["yes"], false);
    let said = p.a.sharing().await["100"].clone();
    assert!(said["alone"].as_str().unwrap().contains("has no locks") && said["risk"].is_null(), "{said}");
    p.a.ha_free(VM, None, 1).await.unwrap();

    // With locks here, and without them on the other one.
    loose(false);
    p.a.look_at_storage().await;
    p.a.ha_extend(VM, None, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(there().await["yes"], true, "{}", there().await);
    assert!(p.a.lock_notices().is_empty());
    loose(true);
    let no = there().await;
    assert!(no["yes"] == false && no["why"].as_str().unwrap().contains("Location store of this node has no locks"), "{no}");

    // Once its own node does not have them either, nobody asks the others for more, and it is told.
    p.a.look_at_storage().await;
    p.a.ha_extend(VM, None, 2, guard::now() + 60_000).await.unwrap();
    until("shared again", async || there().await["yes"] == true).await;
    let said = p.a.sharing().await["100"].clone();
    assert!(said["alone"].is_null() && said["risk"].as_str().unwrap().contains("nas has no locks"), "{said}");
    let told = p.a.lock_notices();
    assert!(told.len() == 1 && told[0]["subject"] == "nas" && told[0]["detail"].as_str().unwrap().contains("disks there: web"), "{told:?}");
    assert!(json!(p.a.storage().await).to_string().contains("Protected by high availability with disks here: web"));

    // One that an earlier version protected, which said nothing of locks, and that goes on to the other node and back.
    let copy = shared.join("oxhive-machines").join(format!("100-{id}")).join("2.json");
    let mut old: Value = serde_json::from_slice(&std::fs::read(&copy).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("needs_locks").unwrap();
    std::fs::write(&copy, old.to_string()).unwrap();
    p.a.ha_stop(VM, None, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    p.a.check_owner(&p.a.entry(VM).unwrap()).await;
    p.b.ha_extend(VM, None, 4, guard::now() + 60_000).await.unwrap();
    p.b.ha_stop(VM, None, 4).await.unwrap();
    assert_eq!(p.a.ha_can_start(VM, &id).await["yes"], true, "{}", p.a.ha_can_start(VM, &id).await);
    p.a.ha_start(VM, &id, 5, guard::now() + 60_000).await.unwrap();
    p.b.check_owner(&p.b.entry(VM).unwrap()).await;

    // Whoever takes the protection away and gives it again is not one that had it.
    p.a.ha_free(VM, None, 5).await.unwrap();
    until("withdrawn", async || there().await["yes"] == false).await;
    p.a.ha_extend(VM, None, 6, guard::now() + 60_000).await.unwrap();
    assert!(p.a.sharing().await["100"]["alone"].as_str().unwrap().contains("has no locks"));
    assert_eq!(there().await["yes"], false);
    p.a.ha_stop(VM, None, 6).await.unwrap();
}

/// No node that could be asked: what is not known is not good.
#[tokio::test]
async fn one_whose_disks_may_have_no_locks_is_not_started_elsewhere() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    let there = async || p.b.ha_can_start(VM, &id).await;
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    until("shared", async || there().await["yes"] == true).await;
    std::fs::write(p.root.join("shared/forgets-locks"), "").unwrap();
    p.a.look_at_storage().await;
    p.a.settle_lapses().await;
    let no = there().await;
    assert!(no["yes"] == false && no["why"].as_str().unwrap().contains("they may have none now"), "{no}");
    assert!(p.a.sharing().await["100"]["risk"].as_str().unwrap().contains("forgot the locks of its disks"));
    // It is still protected, and it is let go once that process is gone.
    assert!(p.a.entry(VM).unwrap().ha.is_marked());
    p.a.ha_stop(VM, None, 1).await.unwrap();
    p.a.settle_lapses().await;
    assert_eq!(there().await["yes"], true, "{}", there().await);
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
}

#[tokio::test]
async fn what_only_exists_on_a_node_is_said() {
    let p = Pair::new("bios").await;
    p.create(json!({ "name": "local", "cores": 1, "memory_mib": 64, "networks": [] }), None).await;
    p.a.ha_list();
    let all = p.a.sharing().await;
    assert!(all["100"]["alone"].is_null(), "{all}");
    assert!(all["101"]["alone"].as_str().unwrap().contains("data folder of this node"), "{all}");
    let id = all["101"]["identity"].as_str().unwrap().to_string();
    // It can be protected, but it only comes back here.
    p.a.ha_start(101, &id, 1, guard::now() + 60_000).await.unwrap();
    assert_eq!(p.b.ha_can_start(101, &id).await["yes"], false);
    p.a.ha_stop(101, None, 1).await.unwrap();
}

#[tokio::test]
async fn a_node_without_its_networks_cannot_start_it() {
    let p = Pair::new("bios").await;
    let e = p.a.entry(VM).unwrap();
    let mut vm = e.vm();
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert_eq!(p.b.ha_can_start(VM, &id).await["yes"], true);
    // On a network between nodes that the other one has not accepted.
    vm.settings.networks = serde_json::from_value(json!([{ "mode": "named", "network": "blue" }])).unwrap();
    let theirs = BTreeMap::from([("blue".to_string(), "1".repeat(32))]);
    assert!(said(p.b.check_networks_again(&vm, Some(&theirs)).await).contains("does not reach this node"));
    // A network that is only of a node has to exist on the other one.
    assert!(p.b.check_networks_again(&vm, Some(&BTreeMap::new())).await.is_err());
}

/// Of a person, with the number of the protected one and its disk in the data folder.
async fn make_mine(m: &Arc<Manager>) -> Result<u32> {
    let settings = serde_json::from_value(json!({ "name": "mine", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
    m.create(Some(VM), settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await
}

/// The name of machine 100, on the list and on disk.
fn whose(m: &Manager) -> String {
    let vm: Vm = serde_json::from_slice(&std::fs::read(m.vm_dir(VM).join("config.json")).unwrap()).unwrap();
    assert_eq!(vm.settings.name, m.entry(VM).unwrap().vm().settings.name);
    assert!(m.disk_files(&vm).unwrap()[0].exists(), "without its disk");
    vm.settings.name
}

#[tokio::test]
async fn a_machine_created_just_before_the_start_is_not_replaced() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let b = p.b.clone();
    PEOPLE.lock().unwrap().insert(p.b.data.clone(), Box::pin(async move { _ = make_mine(&b).await.unwrap() }));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("same number"));
    assert_eq!(whose(&p.b), "mine");
    // Nothing asked about the protected one is done to it, although its epochs are closed.
    p.b.start(VM).await.unwrap();
    let mine = p.b.entry(VM).unwrap();
    assert!(!p.b.ha_stop(VM, Some(&id), 2).await.unwrap());
    p.b.ha_free(VM, Some(&id), 2).await.unwrap();
    assert!(said(p.b.ha_extend(VM, Some(&id), 3, guard::now() + 60_000).await).contains("same number"));
    assert!(said(p.b.ha_mark(VM, Some(&id), 3).await).contains("same number"));
    assert!(said(p.b.ha_shutdown(VM, Some(&id)).await).contains("same number"));
    assert!(said(p.b.ha_migrate(&Arc::new(Tasks::load(p.root.join("tasks"))), VM, Some(&id), 1, "a").await).contains("same number"));
    assert!(mine.runtime().is_some() && !mine.ha.is_marked() && !mine.ha.has_deadline());
    p.b.stop(VM).await.unwrap();
    // It was not marked either, and once it is gone the other one can start.
    p.b.delete(VM).await.unwrap();
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("closed"));
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(whose(&p.b), "web");
}

/// Where it is started for the first time it begins without anybody. Where it already was, it keeps them.
#[tokio::test]
async fn only_a_machine_that_is_new_here_begins_without_anybody() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let began: Arc<Mutex<Vec<&str>>> = Default::default();
    for (m, name) in [(&p.a, "a"), (&p.b, "b")] {
        let began = began.clone();
        m.on_release(Arc::new(move |_| {
            began.lock().unwrap().push(name);
            Ok(())
        }));
    }
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(*began.lock().unwrap(), ["b"]);
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(*began.lock().unwrap(), ["b"]);
}

/// If what was written about its number cannot be taken away, it does not start there and leaves nothing.
#[tokio::test]
async fn without_an_empty_start_it_does_not_come() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    p.b.on_release(Arc::new(|_| Err(Error::conflict("cannot be written"))));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("cannot be written"));
    assert!(p.b.entry(VM).is_err() && !p.b.vm_dir(VM).exists());
}

#[tokio::test]
async fn a_machine_that_is_being_created_keeps_its_folder() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let b = p.b.clone();
    let (told, begun) = tokio::sync::oneshot::channel();
    // As `create` does: first the folder, and the disks once others may go on.
    let person = tokio::spawn(async move {
        let _one = b.create.lock().await;
        told.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::create_dir(b.vm_dir(VM))
    });
    PEOPLE.lock().unwrap().insert(p.b.data.clone(), Box::pin(async move { begun.await.unwrap() }));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("already in use"));
    person.await.unwrap().unwrap();
    assert!(p.b.entry(VM).is_err() && std::fs::read_dir(p.b.vm_dir(VM)).unwrap().count() == 0);
}

/// Whoever comes first, at any moment, one of the two has the number and is whole.
#[tokio::test]
async fn a_person_and_a_start_never_share_a_number() {
    for wait in (0..80).step_by(10) {
        let p = Pair::new("bios").await;
        let id = p.left().await;
        let person = async {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            make_mine(&p.b).await
        };
        let (started, made) = tokio::join!(p.b.ha_start(VM, &id, 2, guard::now() + 60_000), person);
        assert!(started.is_ok() != made.is_ok(), "{wait} ms: {started:?} {made:?}");
        assert_eq!(whose(&p.b), if made.is_ok() { "mine" } else { "web" }, "{wait} ms");
        assert_eq!(p.b.entry(VM).unwrap().runtime().is_some(), started.is_ok(), "{wait} ms");
    }
}

#[tokio::test]
async fn a_disk_is_not_moved_while_its_machine_gets_protected() {
    let p = Pair::new("bios").await;
    let m = &p.a;
    p.identity();
    let other = p.root.join("other");
    std::fs::create_dir(&other).unwrap();
    m.add_location("other", other.to_str().unwrap()).await.unwrap();
    m.start(VM).await.unwrap();
    let e = m.entry(VM).unwrap();
    let (moving, _) = Occupied::new(&e, Job::Move);
    assert!(said(m.ha_extend(VM, None, 1, guard::now() + 60_000).await).contains("A disk of this machine is being moved"));
    assert!(!e.ha.is_marked());
    drop(moving);

    // If it were protected all the same, its disk stays where the other nodes were told.
    let old = e.vm().disks[0].place.clone();
    let this = m.clone();
    let moved = tokio::spawn(async move { this.move_disk(VM, 0, Some("other".into())).await });
    for _ in 0..10_000 {
        if m.has_disk_move(VM) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Whoever moves it has it until the copy has begun, and needs it again to end.
    let op = e.op.lock().await;
    assert!(m.has_disk_move(VM) && e.vm().disks[0].place == old);
    m.change_record(&e, |r| (r.marked, r.epoch, r.shared) = (true, 1, Some("nas".into()))).unwrap();
    drop(op);
    assert!(said(moved.await.unwrap()).contains("remove its protection"));
    assert!(e.vm().disks[0].place == old && e.runtime().is_some());
    m.clean_leftovers().await;
    assert!(m.disk_file(&e.vm(), 0).unwrap().exists());
}

#[tokio::test]
async fn what_the_other_site_may_have_is_not_protected_nor_moved() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let (e, file) = (m.entry(VM).unwrap(), m.data.join("replicas.json"));
    let copied = || std::fs::write(&file, json!({ &id: { "number": VM, "max_lag_minutes": 10, "since": 1 } }).to_string()).unwrap();
    copied();
    assert!(said(m.ha_start(VM, &id, 1, soon()).await).contains("copied to the other site"));
    assert!(said(m.may_leave(&e).await).contains("copied to the other site"));
    assert!(e.runtime().is_none() && state(m)["marked"] == false);
    // A node that does not have the machine asks its own files too.
    std::fs::write(p.b.data.join("replicas.json"), std::fs::read(&file).unwrap()).unwrap();
    assert!(p.b.objection_of(&id).is_some());
    m.start(VM).await.unwrap();
    assert!(said(m.ha_extend(VM, None, 2, soon()).await).contains("copied to the other site"));
    std::fs::write(&file, "{").unwrap();
    assert!(said(m.ha_extend(VM, None, 3, soon()).await).contains("not known"));
    std::fs::remove_file(&file).unwrap();
    m.ha_extend(VM, None, 4, soon()).await.unwrap();
    // Once it is protected, a doubt about those files does not keep it off.
    assert!(m.ha_stop(VM, None, 4).await.unwrap());
    std::fs::write(&file, "{").unwrap();
    m.ha_start(VM, &id, 5, soon()).await.unwrap();
    std::fs::remove_file(&file).unwrap();
    // Without protection for a moment, because maintenance is moving it: no copy can be set.
    m.ha_free(VM, None, 5).await.unwrap();
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    e.ha.departing.store(true, Ordering::SeqCst);
    let rule = || Some(serde_json::from_value(json!({ "max_lag_minutes": 10 })).unwrap());
    assert!(said(m.set_replica(VM, rule()).await).contains("being moved"));
    e.ha.departing.store(false, Ordering::SeqCst);
    assert!(!said(m.set_replica(VM, rule()).await).contains("being moved"));
    m.stop(VM).await.unwrap();
}

/// Its record or its configuration cannot be read after the server restarts: the guard, which would end it at
/// its deadline, goes on being told, and it does not start anywhere else.
#[tokio::test]
async fn one_that_cannot_be_read_goes_on_running() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, Some(&id), 1, guard::now() + 60_000).await.unwrap();
    let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
    let data = p.root.join("a");
    for file in [data.join("protected/100.json"), data.join("vms/100/config.json")] {
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();
        let m = Lab::open(&data);
        let e = m.entry(VM).unwrap();
        m.adopt_one(&e).await;
        m.refresh(&e).await;
        let s = state(&m);
        assert_eq!((&s["state"], &s["identity"]), (&json!("running"), &json!(id)), "{}: {s}", file.display());
        let until = guard::now() + 50_000;
        m.ha_extend(VM, Some(&id), 1, until).await.unwrap();
        let told = guard::ask(&m.vm_dir(VM), guard::Ask::Extend { until }).await.unwrap().unwrap();
        assert!(told.pid == pid && told.until >= until && state(&m)["until"].is_u64(), "{}", file.display());
        assert!(m.ha_extend(VM, Some("another"), 1, until).await.is_err());
        assert!(!is_off(&m).await);
        assert_eq!(std::fs::read(&file).unwrap(), b"{", "nothing is written over it");
        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert!(e.require_read().is_ok());
        m.ha_extend(VM, Some(&id), 1, guard::now() + 60_000).await.unwrap();
        m.disconnect().await;
    }
}

/// Nobody renews it: its guard ends it, and it is told as something for a person, never as off.
#[tokio::test]
async fn one_whose_record_cannot_be_read_ends_with_its_reason() {
    for ordered in [false, true] {
        let p = Pair::new("bios").await;
        let id = p.identity();
        p.a.start(VM).await.unwrap();
        p.a.ha_extend(VM, Some(&id), 1, guard::now() + if ordered { 60_000 } else { 5_000 }).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        let (data, file) = (p.root.join("a"), p.root.join("a/protected/100.json"));
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();
        let m = Lab::open(&data);
        m.adopt_one(&m.entry(VM).unwrap()).await;
        if ordered {
            assert!(said(m.ha_stop(VM, Some("another"), 2).await).contains("cannot be read") && m.probe(pid).is_some());
            // It is not done until its epoch is written, but it does not go on running.
            assert!(said(m.ha_stop(VM, Some(&id), 2).await).contains("cannot be read") && m.probe(pid).is_none());
        }
        until("ended", async || is_off(&m).await).await;
        assert!(m.probe(pid).is_none());
        let s = state(&m);
        assert!(s["state"] == "moving" && s["note"].as_str().unwrap().contains("100.json"), "{s}");
        assert!(m.ha_start(VM, &id, 3, guard::now() + 60_000).await.is_err());
        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert_eq!(state(&m)["state"], "off");
        m.ha_stop(VM, Some(&id), 2).await.unwrap();
        m.disconnect().await;
    }
}

/// It is not known which process it is, but its guard knows.
#[tokio::test]
async fn the_guard_tells_which_process_it_is() {
    for ordered in [false, true] {
        let p = Pair::new("bios").await;
        let id = p.identity();
        p.a.start(VM).await.unwrap();
        p.a.ha_extend(VM, Some(&id), 1, guard::now() + 12_000).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        let (data, file) = (p.root.join("a"), p.root.join("a/vms/100/runtime.json"));
        std::fs::write(&file, b"{").unwrap();
        // As if the clock of the node had been set since.
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000)).unwrap();
        let m = Lab::open(&data);
        let e = m.entry(VM).unwrap();
        // Nobody has asked its guard yet: it is not known, and that is not off.
        let s = state(&m);
        assert!(s["state"] == "moving" && s["note"].as_str().unwrap().contains("runtime.json"), "{s}");
        m.adopt_one(&e).await;
        assert!(e.runtime().is_none() && state(&m)["state"] == "running" && state(&m)["until"].is_u64(), "{}", state(&m));
        let until_when = guard::now() + 25_000;
        m.ha_extend(VM, Some(&id), 1, until_when).await.unwrap();
        assert!(state(&m)["until"].as_u64().unwrap() >= until_when);
        assert!(m.ha_free(VM, Some(&id), 2).await.is_err() && m.ha_extend(VM, Some(&id), 0, until_when).await.is_err());
        tokio::time::sleep(Duration::from_millis(13_000)).await;
        assert!(m.probe(pid).is_some() && state(&m)["state"] == "running", "the first deadline has passed");
        // Its file is gone, and its process is not.
        std::fs::remove_file(&file).unwrap();
        m.read_again().await;
        assert!(e.require_read().is_err() && state(&m)["state"] == "running" && m.start(VM).await.is_err(), "{}", state(&m));
        if ordered {
            assert!(m.ha_stop(VM, Some(&id), 2).await.unwrap() && m.probe(pid).is_none());
        }
        // Once that process is gone, nothing is missing.
        until("read", async || { m.read_again().await; e.require_read().is_ok() }).await;
        let s = state(&m);
        assert!(m.probe(pid).is_none() && s["state"] == "off" && s["why"] == "ended", "{s}");
        m.disconnect().await;
    }
}

/// Its guard does not let it go, and its deadline passes: it is noted as the end of one that was protected.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_its_guard_ends_while_it_is_let_go_says_so() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    m.ha_start(VM, &id, 1, guard::now() + 8_000).await.unwrap();
    stop_guard(m, true);
    assert!(said(m.ha_free(VM, None, 1).await.map(drop)).contains("did not answer in time"));
    until("it is ended", async || is_off(m).await).await;
    // It may have been ended with its machine.
    signal_guard(m, false);
    let s = state(m);
    assert!(s["state"] == "off" && s["why"] == "ended" && s["marked"] == true, "{s}");
}
